//! Records a Claude Code CLI run: saves the app session (API-shaped messages synthesized from the observed
//! events plus the CLI conversation id for `--resume`) and audits observed Edit/Write tool calls.
//! Contract: outputs/T1-contract.md section 5.

use super::gate::Gate;
use super::spawn::{app_note, is_valid_cli_session_id, run_cli, CliOutcome, CliRun};
use crate::agent::approval::{Approvals, SessionAllow};
use crate::agent::{NoProposals, ProposalSink, SkillStore, AgentEvent, AgentSink, MemoryStore, RunKind, TASK_SESSION_PREFIX};
use crate::audit::AuditLog;
use crate::model::Attachment;
use crate::model::*;
use crate::store::memory::FileMemoryStore;
use crate::state::AppState;
use crate::store::sessions::SqliteSessionStore;
use crate::store::skills::FileSkillStore;
use crate::util::Clock;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const AUDIT_ACTOR: &str = "claude-code-cli";
/// Shown after a failed `--resume` (the stored CLI conversation id was dropped).
pub const RESUME_NOTE: &str =
    "\n[The previous Claude Code CLI conversation could not be resumed. The next message starts a new CLI conversation; this chat history stays visible.]\n";
/// Sorts after the deltas of the failed run.
const RESUME_NOTE_SEQ: u64 = 1 << 40;
pub const AUDIT_REASON: &str = "run by Claude Code CLI after the app allowed it";
/// The CLI reported a change it never asked about.
pub const UNGATED_REASON: &str = "observed from Claude Code CLI; not gated by the app";

/// What the recorder needs from the app.
#[derive(Clone)]
pub struct CliEnv {
    pub sessions: Arc<SqliteSessionStore>,
    pub audit: Arc<AuditLog>,
    pub memory: Arc<FileMemoryStore>,
    pub skills: Arc<FileSkillStore>,
    pub session_allow: Arc<SessionAllow>,
    /// Inbox and background tasks, for `propose_change` and `assign_task`.
    pub proposals: Arc<dyn ProposalSink>,
    /// Told the reset time once when the plan quota runs out.
    pub on_limit: Option<Arc<dyn Fn(i64) + Send + Sync>>,
    pub agent_home: PathBuf,
    /// The app's own folders: never readable as workspace files, never writable.
    pub protected: Vec<PathBuf>,
    pub clock: Clock,
}

impl CliEnv {
    pub fn of(st: &AppState) -> Self {
        CliEnv {
            sessions: st.sessions.clone(),
            audit: st.audit.clone(),
            memory: st.memory.clone(),
            skills: st.skills.clone(),
            session_allow: st.session_allow.clone(),
            proposals: Arc::new(NoProposals),
            on_limit: None,
            agent_home: st.agent_home.clone(),
            protected: st.protected_paths(),
            clock: st.clock.clone(),
        }
    }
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
    calls: std::collections::HashSet<String>,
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
            AgentEvent::Tool { call_id, name, phase: ToolPhase::Requested | ToolPhase::Running, input, .. } => {
                if !self.calls.insert(call_id.clone()) {
                    return;
                }
                if !self.results.is_empty() {
                    self.flush_round();
                }
                self.flush_text();
                self.assistant.push(json!({"type":"tool_use","id":call_id,"name":name,"input":input}));
            }
            AgentEvent::Tool { call_id, phase: p @ (ToolPhase::Done | ToolPhase::Error | ToolPhase::Denied), output, is_error, .. } => {
                self.flush_assistant();
                let mut b = json!({"type":"tool_result","tool_use_id":call_id,"content":output.clone().unwrap_or_default()});
                if *is_error || *p != ToolPhase::Done {
                    b["is_error"] = json!(true);
                }
                self.results.push(b);
            }
            AgentEvent::Error(e) => self.error = Some(e.clone()),
            _ => {}
        }
    }
}

/// Forwards every event to the real sink, records it, and audits edits and commands as the app allows them
/// (so a Stop mid-run keeps the entries). One that reports success without having been asked is audited too. An audit failure never touches the run.
struct RecSink<'a> {
    inner: &'a dyn AgentSink,
    rec: Arc<Mutex<Recorder>>,
    /// CLI conversation id, stored the moment `system/init` arrives so a Stop keeps it.
    cli_id: Arc<Mutex<Option<String>>>,
    env: &'a CliEnv,
    audited: Mutex<std::collections::HashSet<String>>,
    /// Audit source: `task:<id>` for a background task, none for chat and scheduled runs.
    source: Option<String>,
    /// `Done` is held back until the session is saved, so the UI never reloads a stale session on `agent:done`.
    done: Mutex<Option<AgentEvent>>,
}

impl RecSink<'_> {
    /// A web request: the address without its query, or the masked search words, as the API backend records them.
    fn audit_web(&self, name: &str, input: &Value, reason: &str) {
        let text = |k: &str| input.get(k).and_then(|v| v.as_str()).unwrap_or("");
        let what = match name {
            "WebFetch" => format!("web_fetch {}", crate::agent::web::audit_url(text("url"))),
            _ => format!("web_search {}", crate::agent::search::audit_query(text("query"))),
        };
        let mut e = AuditLog::entry(AuditAction::AgentFetch, crate::util::rfc3339(&(self.env.clock)()));
        e.actor = AUDIT_ACTOR.to_string();
        e.reason = Some(what);
        e.message = Some(reason.to_string());
        let _ = self.env.audit.append(&e);
    }

    fn audit_edit(&self, name: &str, input: &Value, reason: &str) {
        let mut e = AuditLog::entry(AuditAction::AgentWrite, crate::util::rfc3339(&(self.env.clock)()));
        e.actor = AUDIT_ACTOR.to_string();
        e.reason = Some(reason.to_string());
        e.source_path = self.source.clone();
        e.target_path = input.get("file_path").and_then(|p| p.as_str()).map(super::stream::mask_secrets);
        let what = match input.get("command").and_then(|c| c.as_str()) {
            Some(c) if name == "Bash" => format!("command: {}", c.chars().take(500).collect::<String>()),
            _ => format!("tool {name} (no content recorded)"),
        };
        if name == "Bash" {
            e.action = AuditAction::AgentCommand;
        }
        e.message = Some(super::stream::mask_secrets(&what));
        let _ = self.env.audit.append(&e);
    }
}

impl AgentSink for RecSink<'_> {
    fn cli_session(&self, id: &str) {
        *self.cli_id.lock().unwrap_or_else(|p| p.into_inner()) = Some(id.to_string());
    }
    fn rate_limit(&self, info: &Value) {
        if let Some(at) = super::quota::record(&self.env.agent_home, info, &self.env.clock) {
            if let Some(tell) = &self.env.on_limit {
                tell(at);
            }
        }
    }
    fn emit(&self, ev: AgentEvent) {
        if let AgentEvent::Tool { call_id, name, phase: phase @ (ToolPhase::Running | ToolPhase::Done), input, .. } = &ev {
            if (name == "Edit" || name == "Write" || name == "Bash") && self.audited.lock().unwrap_or_else(|p| p.into_inner()).insert(call_id.clone()) {
                self.audit_edit(name, input, if *phase == ToolPhase::Running { AUDIT_REASON } else { UNGATED_REASON });
            }
            if (name == "WebFetch" || name == "WebSearch") && self.audited.lock().unwrap_or_else(|p| p.into_inner()).insert(call_id.clone()) {
                self.audit_web(name, input, if *phase == ToolPhase::Running { AUDIT_REASON } else { UNGATED_REASON });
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
    env: CliEnv,
    session_id: String,
    model: String,
    base: Vec<Value>,
    rec: Arc<Mutex<Recorder>>,
    cli_id: Arc<Mutex<Option<String>>>,
}

impl Drop for SaveOnDrop {
    fn drop(&mut self) {
        let mut rec = self.rec.lock().unwrap_or_else(|p| p.into_inner());
        rec.flush_round();
        let mut msgs = self.base.clone();
        msgs.extend(rec.messages.iter().cloned());
        let cli = self.cli_id.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let _ = self.env.sessions.save_with_cli(&self.session_id, "", &self.model, &msgs, cli.as_deref());
    }
}

/// What one chat message or task run sends to the CLI.
#[derive(Default)]
pub struct CliMessage<'a> {
    pub text: &'a str,
    /// Sent with `/<skill>` (or named by a task): the skill goes to the CLI with the message, not into the saved chat.
    pub skill: Option<&'a str>,
    pub attachments: &'a [Attachment],
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
}

/// Run one CLI turn for app session `session_id`: resume the stored CLI conversation, stream to `sink`,
/// then save the session and audit observed edits.
#[allow(clippy::too_many_arguments)]
pub async fn run_cli_recorded(
    env: &CliEnv,
    settings: &AppSettings,
    kind: RunKind,
    session_id: &str,
    text: &str,
    model: Option<&str>,
    sink: &dyn AgentSink,
    approvals: &Approvals,
) -> RecordedRun {
    run_cli_message(env, settings, kind, session_id, CliMessage { text, model, ..Default::default() }, sink, approvals).await
}

/// [`run_cli_recorded`] with everything a message can carry.
pub async fn run_cli_message(
    env: &CliEnv,
    settings: &AppSettings,
    kind: RunKind,
    session_id: &str,
    message: CliMessage<'_>,
    sink: &dyn AgentSink,
    approvals: &Approvals,
) -> RecordedRun {
    let CliMessage { text, skill, attachments, model, effort } = message;
    let stored = match env.sessions.get(session_id) {
        Ok(f) => f,
        Err(e) => {
            sink.emit(AgentEvent::Error(e.clone()));
            return RecordedRun { outcome: CliOutcome::default(), error: Some(e) };
        }
    };
    // An invalid stored id (not UUID-shaped) is never passed to `--resume`: start a fresh CLI conversation.
    let resume = stored.as_ref().and_then(|f| f.cli_session_id.clone()).filter(|id| is_valid_cli_session_id(id));
    let mut base = stored.map(|f| f.messages).unwrap_or_default();
    // The chat keeps the files as the API backend saves them, so they show again when it is reopened.
    let content = match crate::agent::attachments::build_content(text, attachments) {
        Ok(Value::String(t)) => json!([{"type":"text","text":t}]),
        Ok(blocks) => blocks,
        Err(e) => {
            sink.emit(AgentEvent::Error(e.clone()));
            return RecordedRun { outcome: CliOutcome::default(), error: Some(e) };
        }
    };
    base.push(json!({"role":"user","content":content}));
    let rec = Arc::new(Mutex::new(Recorder::default()));
    let cli_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let guard = SaveOnDrop {
        env: env.clone(),
        session_id: session_id.to_string(),
        model: model.unwrap_or("claude-code").to_string(),
        base,
        rec: rec.clone(),
        cli_id: cli_id.clone(),
    };
    let source = matches!(kind, RunKind::Task(_)).then(|| format!("task:{}", session_id.strip_prefix(TASK_SESSION_PREFIX).unwrap_or(session_id)));
    let rsink = RecSink { inner: sink, rec: rec.clone(), cli_id: cli_id.clone(), env, audited: Default::default(), source, done: Mutex::new(None) };
    // Memory notes, as the API backend gets them. The CLI keeps the system prompt of a conversation's first
    // request, so a resumed chat sees the notes it started with. A file that cannot be written only costs the notes.
    let notes = crate::agent::prompt::memory_section(settings, env.memory.as_ref(), kind, true);
    let gate = Gate::new(env, settings, kind, session_id, text, approvals);
    let note = app_note(gate.may_run_commands());
    let tools_note = super::athena::note(kind, settings, gate.may_write(), env.skills.as_ref());
    let prompt_file = (!notes.is_empty() || !tools_note.is_empty()).then(|| env.memory.cli_prompt_file(&format!("{note}{tools_note}{notes}\n")).ok()).flatten();
    let mut sent = text.to_string();
    if let Some((name, (body, files))) = skill.and_then(|n| env.skills.view_parts(n).ok().map(|s| (n, s))) {
        crate::agent::prompt::append_invoked_skill_parts(&mut sent, name, &body, files.as_deref());
    }
    let run = CliRun { gate: &gate, app_session_id: session_id, text: &sent, attachments, model, effort, resume: resume.as_deref(), prompt_file: prompt_file.as_deref() };
    let outcome = run_cli(&run, &rsink).await;
    if let Some(id) = outcome.cli_session_id.clone() {
        *cli_id.lock().unwrap_or_else(|p| p.into_inner()) = Some(id);
    }
    let error = rec.lock().unwrap_or_else(|p| p.into_inner()).error.clone();
    if kind == RunKind::Interactive && outcome.ok {
        let _ = env.memory.used(&crate::store::notes::used_refs(&outcome.final_text));
    }
    // A resumed run that failed before `system/init` (no conversation id came back) means the stored CLI
    // conversation cannot be resumed: forget it so the next message starts a new one instead of failing forever.
    // The CLI also answers a resume of a conversation it does not know with a `result` that carries the old id.
    let unknown = |e: &CommandError| e.message.to_ascii_lowercase().contains("no conversation found");
    let resume_failed = resume.is_some() && error.as_ref().is_some_and(|e| unknown(e) || cli_id.lock().unwrap_or_else(|p| p.into_inner()).is_none());
    drop(guard);
    if resume_failed {
        let _ = env.sessions.clear_cli_session_id(session_id);
        sink.emit(AgentEvent::Delta { seq: RESUME_NOTE_SEQ, text: RESUME_NOTE.to_string() });
    }
    if let Some(done) = rsink.done.lock().unwrap_or_else(|p| p.into_inner()).take() {
        sink.emit(done);
    }
    RecordedRun { outcome, error }
}
