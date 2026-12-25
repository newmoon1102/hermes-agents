//! Records a Claude Code CLI run: saves the app session (API-shaped messages synthesized from the observed
//! events plus the CLI conversation id for `--resume`) and audits observed Edit/Write tool calls.
//! Contract: outputs/T1-contract.md section 5.

use super::spawn::{is_valid_cli_session_id, run_cli, CliOutcome, CliRun};
use crate::agent::{AgentEvent, AgentSink, RunKind, TASK_SESSION_PREFIX};
use crate::audit::AuditLog;
use crate::model::*;
use crate::store::sessions::SqliteSessionStore;
use crate::util::Clock;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub const AUDIT_ACTOR: &str = "claude-code-cli";
/// Shown after a failed `--resume` (the stored CLI conversation id was dropped).
pub const RESUME_NOTE: &str =
    "\n[The previous Claude Code CLI conversation could not be resumed. The next message starts a new CLI conversation; this chat history stays visible.]\n";
/// Shown when a chat message was answered by a new CLI conversation because the stored one was gone.
pub const RETRY_NOTE: &str =
    "\n[The earlier Claude Code CLI conversation was not found, so this answer comes from a new one that does not remember the earlier messages. This chat history stays visible.]\n";
/// Sorts after the deltas of the failed run.
const RESUME_NOTE_SEQ: u64 = 1 << 40;
pub const AUDIT_REASON: &str = "observed from Claude Code CLI; not gated by the app";

/// What the recorder needs from the app.
#[derive(Clone)]
pub struct CliEnv {
    pub sessions: Arc<SqliteSessionStore>,
    pub audit: Arc<AuditLog>,
    pub clock: Clock,
}

pub struct RecordedRun {
    pub outcome: CliOutcome,
    /// The error the run ended with (also emitted as an `agent:error` event), if any.
    pub error: Option<CommandError>,
}

/// Builds API-shaped messages from the event stream.
#[derive(Default)]
struct Recorder {
    messages: Vec<Value>,
    text: String,
    assistant: Vec<Value>,
    results: Vec<Value>,
    error: Option<CommandError>,
}

impl Recorder {
    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            let t = std::mem::take(&mut self.text);
            self.assistant.push(json!({"type":"text","text":t}));
        }
    }
    fn flush_assistant(&mut self) {
        self.flush_text();
        if !self.assistant.is_empty() {
            let c = std::mem::take(&mut self.assistant);
            self.messages.push(json!({"role":"assistant","content":c}));
        }
    }
    fn flush_results(&mut self) {
        if !self.results.is_empty() {
            let c = std::mem::take(&mut self.results);
            self.messages.push(json!({"role":"user","content":c}));
        }
    }
    fn flush_round(&mut self) {
        self.flush_assistant();
        self.flush_results();
    }
    fn observe(&mut self, ev: &AgentEvent) {
        match ev {
            AgentEvent::Delta { text, .. } => {
                if !self.results.is_empty() {
                    self.flush_round();
                }
                self.text.push_str(text);
            }
            AgentEvent::Tool { call_id, name, phase: ToolPhase::Running, input, .. } => {
                if !self.results.is_empty() {
                    self.flush_round();
                }
                self.flush_text();
                self.assistant.push(json!({"type":"tool_use","id":call_id,"name":name,"input":input}));
            }
            AgentEvent::Tool { call_id, phase: p @ (ToolPhase::Done | ToolPhase::Error), output, is_error, .. } => {
                self.flush_assistant();
                let mut b = json!({"type":"tool_result","tool_use_id":call_id,"content":output.clone().unwrap_or_default()});
                if *is_error || *p == ToolPhase::Error {
                    b["is_error"] = json!(true);
                }
                self.results.push(b);
            }
            AgentEvent::Error(e) => self.error = Some(e.clone()),
            _ => {}
        }
    }
}

/// Forwards every event to the real sink, records it, and audits observed Edit/Write calls as they happen
/// (so a Stop mid-run keeps the entries). An audit failure never touches the run.
struct RecSink<'a> {
    inner: &'a dyn AgentSink,
    rec: Arc<Mutex<Recorder>>,
    /// CLI conversation id, stored the moment `system/init` arrives so a Stop keeps it.
    cli_id: Arc<Mutex<Option<String>>>,
    env: &'a CliEnv,
    /// Audit source: `task:<id>` for a background task, none for chat and scheduled runs.
    source: Option<String>,
    /// `Done` is held back until the session is saved, so the UI never reloads a stale session on `agent:done`.
    done: Mutex<Option<AgentEvent>>,
}

impl RecSink<'_> {
    fn audit_edit(&self, name: &str, input: &Value) {
        let mut e = AuditLog::entry(AuditAction::AgentWrite, crate::util::rfc3339(&(self.env.clock)()));
        e.actor = AUDIT_ACTOR.to_string();
        e.reason = Some(AUDIT_REASON.to_string());
        e.source_path = self.source.clone();
        e.target_path = input.get("file_path").and_then(|p| p.as_str()).map(super::stream::mask_secrets);
        e.message = Some(super::stream::mask_secrets(&format!("tool {name} (no content recorded)")));
        let _ = self.env.audit.append(&e);
    }
}

impl AgentSink for RecSink<'_> {
    fn cli_session(&self, id: &str) {
        *self.cli_id.lock().unwrap_or_else(|p| p.into_inner()) = Some(id.to_string());
    }
    fn emit(&self, ev: AgentEvent) {
        if let AgentEvent::Tool { name, phase: ToolPhase::Running, input, .. } = &ev {
            if name == "Edit" || name == "Write" {
                self.audit_edit(name, input);
            }
        }
        self.rec.lock().unwrap_or_else(|p| p.into_inner()).observe(&ev);
        if matches!(ev, AgentEvent::Done { .. }) {
            *self.done.lock().unwrap_or_else(|p| p.into_inner()) = Some(ev);
            return;
        }
        self.inner.emit(ev);
    }
}

/// Saves the session when dropped, so a finished, failed and stopped (future dropped) run all keep the
/// user message and whatever was streamed so far.
struct SaveOnDrop {
    /// Off for an attempt that is thrown away and repeated: nothing of it is kept.
    armed: bool,
    env: CliEnv,
    session_id: String,
    model: String,
    base: Vec<Value>,
    rec: Arc<Mutex<Recorder>>,
    cli_id: Arc<Mutex<Option<String>>>,
}

impl Drop for SaveOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut rec = self.rec.lock().unwrap_or_else(|p| p.into_inner());
        rec.flush_round();
        let mut msgs = self.base.clone();
        msgs.extend(rec.messages.iter().cloned());
        let cli = self.cli_id.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let _ = self.env.sessions.save_with_cli(&self.session_id, "", &self.model, &msgs, cli.as_deref());
    }
}

/// Holds back the errors of a resumed run: if the CLI does not know the conversation, the run is repeated on a new
/// one and the user never sees the first error.
struct HoldErrors<'a> {
    inner: &'a dyn AgentSink,
    held: Mutex<Vec<AgentEvent>>,
}

impl AgentSink for HoldErrors<'_> {
    fn emit(&self, ev: AgentEvent) {
        if matches!(ev, AgentEvent::Error(_)) {
            self.held.lock().unwrap_or_else(|p| p.into_inner()).push(ev);
        } else {
            self.inner.emit(ev);
        }
    }
    fn cli_session(&self, id: &str) {
        self.inner.cli_session(id);
    }
    fn progress(&self, rounds: u32, usage: &serde_json::Map<String, Value>) -> bool {
        self.inner.progress(rounds, usage)
    }
}

fn is_unknown_conversation(e: &CommandError) -> bool {
    e.message.to_ascii_lowercase().contains("no conversation found")
}

enum Attempt {
    Done(RecordedRun),
    /// The CLI did not know the stored conversation: nothing was kept or shown, and the stored id is gone.
    Again,
}

/// Run one CLI turn for app session `session_id`: resume the stored CLI conversation, stream to `sink`,
/// then save the session and audit observed edits. A chat or scheduled run whose stored CLI conversation the CLI
/// no longer knows is repeated once on a new conversation (a task is not: its text assumes the conversation).
pub async fn run_cli_recorded(
    env: &CliEnv,
    settings: &AppSettings,
    kind: RunKind,
    session_id: &str,
    text: &str,
    model: Option<&str>,
    sink: &dyn AgentSink,
) -> RecordedRun {
    let may_repeat = !matches!(kind, RunKind::Task(_));
    match run_attempt(env, settings, kind, session_id, text, model, sink, false, may_repeat).await {
        Attempt::Done(r) => r,
        Attempt::Again => match run_attempt(env, settings, kind, session_id, text, model, sink, true, false).await {
            Attempt::Done(r) => r,
            Attempt::Again => unreachable!("a fresh attempt is never repeated"),
        },
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_attempt(
    env: &CliEnv,
    settings: &AppSettings,
    kind: RunKind,
    session_id: &str,
    text: &str,
    model: Option<&str>,
    real_sink: &dyn AgentSink,
    fresh: bool,
    may_repeat: bool,
) -> Attempt {
    let hold = HoldErrors { inner: real_sink, held: Mutex::new(Vec::new()) };
    let stored = match env.sessions.get(session_id) {
        Ok(f) => f,
        Err(e) => {
            real_sink.emit(AgentEvent::Error(e.clone()));
            return Attempt::Done(RecordedRun { outcome: CliOutcome::default(), error: Some(e) });
        }
    };
    // An invalid stored id (not UUID-shaped) is never passed to `--resume`: start a fresh CLI conversation.
    let resume = stored.as_ref().and_then(|f| f.cli_session_id.clone()).filter(|id| is_valid_cli_session_id(id)).filter(|_| !fresh);
    // Only a resumed run can meet an unknown conversation; its errors wait until we know.
    let sink: &dyn AgentSink = if may_repeat && resume.is_some() { &hold } else { real_sink };
    let mut base = stored.map(|f| f.messages).unwrap_or_default();
    base.push(json!({"role":"user","content":[{"type":"text","text":text}]}));
    let rec = Arc::new(Mutex::new(Recorder::default()));
    let cli_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let mut guard = SaveOnDrop {
        armed: true,
        env: env.clone(),
        session_id: session_id.to_string(),
        model: model.unwrap_or("claude-code").to_string(),
        base,
        rec: rec.clone(),
        cli_id: cli_id.clone(),
    };
    let source = matches!(kind, RunKind::Task(_)).then(|| format!("task:{}", session_id.strip_prefix(TASK_SESSION_PREFIX).unwrap_or(session_id)));
    let rsink = RecSink { inner: sink, rec: rec.clone(), cli_id: cli_id.clone(), env, source, done: Mutex::new(None) };
    let run = CliRun { settings, kind, app_session_id: session_id, text, model, resume: resume.as_deref() };
    let outcome = run_cli(&run, &rsink).await;
    if let Some(id) = outcome.cli_session_id.clone() {
        *cli_id.lock().unwrap_or_else(|p| p.into_inner()) = Some(id);
    }
    let error = rec.lock().unwrap_or_else(|p| p.into_inner()).error.clone();
    // A resumed run that failed before `system/init` (no conversation id came back) means the stored CLI
    // conversation cannot be resumed: forget it so the next message starts a new one instead of failing forever.
    // The CLI also answers a resume of a conversation it does not know with a `result` that carries the old id.
    let resume_failed = resume.is_some() && error.as_ref().is_some_and(|e| is_unknown_conversation(e) || cli_id.lock().unwrap_or_else(|p| p.into_inner()).is_none());
    if may_repeat && resume.is_some() && error.as_ref().is_some_and(is_unknown_conversation) {
        // Keep nothing of this attempt (the repeat saves the message), forget the id, and go again.
        guard.armed = false;
        drop(guard);
        let _ = env.sessions.clear_cli_session_id(session_id);
        return Attempt::Again;
    }
    drop(guard);
    for ev in std::mem::take(&mut *hold.held.lock().unwrap_or_else(|p| p.into_inner())) {
        real_sink.emit(ev);
    }
    if resume_failed {
        let _ = env.sessions.clear_cli_session_id(session_id);
        real_sink.emit(AgentEvent::Delta { seq: RESUME_NOTE_SEQ, text: RESUME_NOTE.to_string() });
    }
    if fresh {
        real_sink.emit(AgentEvent::Delta { seq: RESUME_NOTE_SEQ, text: RETRY_NOTE.to_string() });
    }
    if let Some(done) = rsink.done.lock().unwrap_or_else(|p| p.into_inner()).take() {
        real_sink.emit(done);
    }
    Attempt::Done(RecordedRun { outcome, error })
}
