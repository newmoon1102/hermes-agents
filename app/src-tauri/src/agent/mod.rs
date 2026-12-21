//! Agent runtime: the tool-use loop, the event sink contract, store traits and the run registry handle.
//! Contract: outputs/T1-contract.md sections 4-8.
//!
//! One run = one user message + as many model rounds as needed. Per tool call the events are
//! `tool(requested) -> [approval + tool(awaitingApproval)] -> tool(running) -> tool(done|denied|error)`.
//! Sessions are saved only at consistent points (after the user message and after each completed
//! round), so a stop or crash never leaves a `tool_use` without its `tool_result` on disk.

pub mod approval;
pub mod mem;
pub mod prompt;
pub mod shell;
pub mod tools;

use crate::anthropic::{stream_turn, AnthropicConfig, TurnRequest};
use crate::error::{err, redact, redact_error, CmdResult};
use crate::model::*;
use crate::util::Clock;
use approval::{allow_key, Approvals, SessionAllow};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Tool output sent in `agent:tool` events is cut to this many characters.
pub const EVENT_OUTPUT_CAP: usize = 20_000;
/// Tool output handed back to the model is cut to this many characters.
const RESULT_CAP: usize = 210_000;
pub const DENIED_TEXT: &str = "The user denied this action.";

/// One event of an agent run (contract section 4). The run id is added by the sink that owns the run.
#[derive(Debug, Clone)]
pub enum AgentEvent {
    Status(RunState),
    Delta { seq: u64, text: String },
    Tool { call_id: String, name: String, phase: ToolPhase, input: Value, output: Option<String>, is_error: bool },
    Approval { call_id: String, name: String, summary: String, detail: Option<String>, session_allow_key: String },
    Done { session_id: String, stop_reason: String, rounds: u32, usage: Option<Value> },
    Error(CommandError),
}

pub trait AgentSink: Send + Sync {
    fn emit(&self, ev: AgentEvent);
    /// The Claude Code CLI announced its conversation id (system/init). Default: ignored.
    fn cli_session(&self, _id: &str) {}
}

/// A running agent task, kept in `AppState::runs` so it can be stopped or approved.
pub struct RunHandle {
    pub task: tauri::async_runtime::JoinHandle<()>,
    pub session_id: String,
    pub approvals: Arc<Approvals>,
    pub sink: Arc<dyn AgentSink>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Interactive,
    Scheduled,
}

/// Conversation storage. T5 provides the file-backed implementation; `mem::MemSessionStore` is for tests.
/// `messages` are Anthropic API messages exactly as exchanged.
pub trait SessionStore: Send + Sync {
    fn load(&self, id: &str) -> CmdResult<Option<Vec<Value>>>;
    fn save(&self, id: &str, title: &str, model: &str, messages: &[Value]) -> CmdResult<()>;
}

/// MEMORY.md / USER.md access. `target` is "memory" or "user".
pub trait MemoryStore: Send + Sync {
    fn read(&self, target: &str) -> CmdResult<String>;
    /// Append one `§` entry (cap enforced by the store, ELimit when exceeded). Returns a short confirmation.
    fn add(&self, target: &str, text: &str) -> CmdResult<String>;
}

/// Skill library access.
pub trait SkillStore: Send + Sync {
    /// (name, description) pairs.
    fn list(&self) -> CmdResult<Vec<(String, String)>>;
    /// The SKILL.md text.
    fn view(&self, name: &str) -> CmdResult<String>;
    /// Create or update (backup if it exists). Returns the path or a label for the result message.
    fn save(&self, name: &str, description: &str, body: &str) -> CmdResult<String>;
}

/// S10: session ids are uuid-shaped (`^[0-9a-f-]{36}$`) wherever they touch storage.
pub fn validate_session_id(id: &str) -> CmdResult<()> {
    if id.len() == 36 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-') {
        Ok(())
    } else {
        Err(err(ErrorCode::EParse, "invalid session id"))
    }
}

/// Skill names: `^[a-z0-9][a-z0-9-]{0,63}$`.
pub fn valid_skill_name(name: &str) -> CmdResult<()> {
    let b = name.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
    if ok {
        Ok(())
    } else {
        Err(err(ErrorCode::EParse, "invalid skill name (use a-z, 0-9 and '-', max 64)"))
    }
}

/// Everything a run needs from the outside.
pub struct AgentEnv {
    pub cfg: AnthropicConfig,
    pub key: String,
    pub settings: AppSettings,
    pub agent_home: PathBuf,
    pub sessions: Arc<dyn SessionStore>,
    pub memory: Arc<dyn MemoryStore>,
    pub skills: Arc<dyn SkillStore>,
    pub clock: Clock,
    pub session_allow: Arc<SessionAllow>,
    /// Audit log for every agent side effect (writes, commands, skills, memory, denials).
    pub audit: Arc<crate::audit::AuditLog>,
    /// Config dir, data dir and the settings/audit/inbox paths: the agent's write tools refuse them even
    /// when an allowed root contains them.
    pub protected: Vec<PathBuf>,
}

pub struct RunParams {
    pub run_id: String,
    pub session_id: String,
    pub kind: RunKind,
    pub text: String,
    pub model: String,
}

#[derive(Debug, Clone)]
pub struct RunSummary {
    pub stop_reason: String,
    pub rounds: u32,
    /// Text blocks of the last assistant message (scheduled runs store this).
    pub final_text: String,
    pub usage: Option<Value>,
}

/// Renumbers text deltas so `seq` is continuous over the whole run (each turn restarts at 1).
struct SeqSink<'a> {
    inner: &'a dyn AgentSink,
    seq: AtomicU64,
}

impl AgentSink for SeqSink<'_> {
    fn emit(&self, ev: AgentEvent) {
        match ev {
            AgentEvent::Delta { text, .. } => {
                let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
                self.inner.emit(AgentEvent::Delta { seq, text });
            }
            other => self.inner.emit(other),
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "\n...[truncated]"
    }
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn session_title(messages: &[Value]) -> String {
    let first = messages
        .iter()
        .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("user") && !text_of(&m["content"]).trim().is_empty())
        .map(|m| text_of(&m["content"]))
        .unwrap_or_default();
    let line = first.lines().next().unwrap_or("").trim().to_string();
    let t: String = line.chars().take(60).collect();
    if t.is_empty() { "New chat".to_string() } else { t }
}

/// A saved history may end in an assistant `tool_use` without results (older crash); close it so the API accepts it.
fn repair_dangling(messages: &mut Vec<Value>) {
    let Some(last) = messages.last() else { return };
    if last.get("role").and_then(|r| r.as_str()) != Some("assistant") {
        return;
    }
    let ids: Vec<String> = last["content"]
        .as_array()
        .map(|a| a.iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use")).filter_map(|b| b["id"].as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return;
    }
    let results: Vec<Value> = ids
        .iter()
        .map(|id| json!({"type":"tool_result","tool_use_id":id,"content":"Interrupted: the run was stopped before this tool finished.","is_error":true}))
        .collect();
    messages.push(json!({"role":"user","content":results}));
}

fn add_usage(total: &mut serde_json::Map<String, Value>, u: &Value) {
    if let Some(o) = u.as_object() {
        for (k, v) in o {
            match (v.as_u64(), total.get(k).and_then(|x| x.as_u64())) {
                (Some(n), Some(t)) => {
                    total.insert(k.clone(), json!(t + n));
                }
                _ => {
                    if !v.is_null() {
                        total.insert(k.clone(), v.clone());
                    }
                }
            }
        }
    }
}

fn error_text(e: &CommandError, key: &str) -> String {
    let e = redact_error(e.clone(), Some(key));
    match &e.detail {
        Some(d) if !d.is_empty() => format!("{:?}: {} ({d})", e.code, e.message),
        _ => format!("{:?}: {}", e.code, e.message),
    }
}

struct Rt<'a> {
    env: &'a AgentEnv,
    p: &'a RunParams,
    sink: &'a dyn AgentSink,
    approvals: &'a Approvals,
}

impl Rt<'_> {
    fn tool_event(&self, id: &str, name: &str, phase: ToolPhase, input: &Value, output: Option<&str>, is_error: bool) {
        self.sink.emit(AgentEvent::Tool {
            call_id: id.to_string(),
            name: name.to_string(),
            phase,
            input: input.clone(),
            output: output.map(|o| truncate(&redact(o, Some(&self.env.key)), EVENT_OUTPUT_CAP)),
            is_error,
        });
    }

    /// Run one `tool_use` block and return its `tool_result` block (same `tool_use_id`).
    async fn run_tool(&self, block: &Value) -> Value {
        let id = block.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
        let result = |text: String, is_error: bool| {
            let mut v = json!({"type":"tool_result","tool_use_id":id,"content":truncate(&redact(&text, Some(&self.env.key)), RESULT_CAP)});
            if is_error {
                v["is_error"] = json!(true);
            }
            v
        };
        self.tool_event(&id, &name, ToolPhase::Requested, &input, None, false);
        let tenv = tools::ToolEnv {
            settings: &self.env.settings,
            agent_home: &self.env.agent_home,
            kind: self.p.kind,
            memory: self.env.memory.as_ref(),
            skills: self.env.skills.as_ref(),
            clock: &self.env.clock,
            audit: self.env.audit.as_ref(),
            session_id: &self.p.session_id,
            protected: &self.env.protected,
            key: &self.env.key,
        };
        let prepared = match tools::prepare(&tenv, &name, &input) {
            Ok(p) => p,
            Err(e) => {
                let t = error_text(&e, &self.env.key);
                self.tool_event(&id, &name, ToolPhase::Error, &input, Some(&t), true);
                return result(t, true);
            }
        };
        if let Some(info) = &prepared.approval {
            let key = allow_key(&name, &input);
            if !self.env.session_allow.is_allowed(&self.p.session_id, &key) {
                let rx = self.approvals.register(&id);
                self.sink.emit(AgentEvent::Approval {
                    call_id: id.clone(),
                    name: name.clone(),
                    summary: redact(&info.summary, Some(&self.env.key)),
                    detail: info.detail.as_ref().map(|d| redact(d, Some(&self.env.key))),
                    session_allow_key: key.clone(),
                });
                self.tool_event(&id, &name, ToolPhase::AwaitingApproval, &input, None, false);
                self.sink.emit(AgentEvent::Status(RunState::AwaitingApproval));
                // A dropped sender (stop/abort, registry cleared) counts as a denial.
                let decision = rx.await.unwrap_or(ApprovalDecision::Deny);
                self.approvals.forget(&id);
                self.sink.emit(AgentEvent::Status(RunState::Streaming));
                match decision {
                    ApprovalDecision::Deny => {
                        if let Err(e) = tools::audit_denied(&tenv, &name, &info.summary) {
                            let t = error_text(&e, &self.env.key);
                            self.tool_event(&id, &name, ToolPhase::Error, &input, Some(&t), true);
                            return result(t, true);
                        }
                        self.tool_event(&id, &name, ToolPhase::Denied, &input, Some(DENIED_TEXT), true);
                        return result(DENIED_TEXT.to_string(), true);
                    }
                    ApprovalDecision::Session => self.env.session_allow.allow(&self.p.session_id, &key),
                    ApprovalDecision::Once => {}
                }
            }
        }
        self.tool_event(&id, &name, ToolPhase::Running, &input, None, false);
        match tools::execute(&tenv, prepared.call).await {
            Ok(o) => {
                let phase = if o.is_error { ToolPhase::Error } else { ToolPhase::Done };
                self.tool_event(&id, &name, phase, &input, Some(&o.text), o.is_error);
                result(o.text, o.is_error)
            }
            Err(e) => {
                let t = error_text(&e, &self.env.key);
                self.tool_event(&id, &name, ToolPhase::Error, &input, Some(&t), true);
                result(t, true)
            }
        }
    }
}

/// Run the agent loop for one user message. All progress is reported through `sink`; failures are also
/// returned (already redacted) after `Error` + `Status(Error)` were emitted. Cancellation is dropping
/// this future (the task is aborted): the HTTP stream closes and any child shell is killed.
pub async fn run_agent(env: &AgentEnv, p: &RunParams, sink: &dyn AgentSink, approvals: &Approvals) -> CmdResult<RunSummary> {
    match run_inner(env, p, sink, approvals).await {
        Ok(s) => Ok(s),
        Err(e) => {
            let e = redact_error(e, Some(&env.key));
            sink.emit(AgentEvent::Error(e.clone()));
            sink.emit(AgentEvent::Status(RunState::Error));
            Err(e)
        }
    }
}

async fn run_inner(env: &AgentEnv, p: &RunParams, sink: &dyn AgentSink, approvals: &Approvals) -> CmdResult<RunSummary> {
    validate_session_id(&p.session_id)?;
    if p.text.trim().is_empty() {
        return Err(err(ErrorCode::EConfig, "message is empty"));
    }
    sink.emit(AgentEvent::Status(RunState::Connecting));
    let mut messages = env.sessions.load(&p.session_id)?.unwrap_or_default();
    repair_dangling(&mut messages);
    messages.push(json!({"role":"user","content":p.text}));
    let title = session_title(&messages);
    env.sessions.save(&p.session_id, &title, &p.model, &messages)?;

    let system = prompt::build_system_prompt(p.kind, &env.settings, env.memory.as_ref(), env.skills.as_ref(), (env.clock)());
    let tool_defs = tools::tool_schemas(p.kind, &env.settings);
    let seq_sink = SeqSink { inner: sink, seq: AtomicU64::new(0) };
    let rt = Rt { env, p, sink, approvals };
    let max_rounds = env.settings.max_tool_rounds.max(1);
    let mut rounds = 0u32;
    let mut usage = serde_json::Map::new();
    let mut final_text;
    loop {
        if rounds >= max_rounds {
            let note = format!("\n\n[Stopped: reached the limit of {max_rounds} tool rounds.]");
            seq_sink.emit(AgentEvent::Delta { seq: 0, text: note.clone() });
            final_text = note;
            let u = if usage.is_empty() { None } else { Some(Value::Object(usage)) };
            sink.emit(AgentEvent::Done { session_id: p.session_id.clone(), stop_reason: "round_limit".into(), rounds, usage: u.clone() });
            sink.emit(AgentEvent::Status(RunState::Done));
            return Ok(RunSummary { stop_reason: "round_limit".into(), rounds, final_text: std::mem::take(&mut final_text), usage: u });
        }
        rounds += 1;
        let req = TurnRequest { model: p.model.clone(), system: system.clone(), messages: messages.clone(), tools: tool_defs.clone() };
        let turn = stream_turn(&env.cfg, &env.key, &req, &seq_sink).await?;
        if let Some(u) = &turn.usage {
            add_usage(&mut usage, u);
        }
        final_text = text_of(&Value::Array(turn.content.clone()));
        if !turn.content.is_empty() {
            messages.push(json!({"role":"assistant","content":turn.content.clone()}));
        }
        let uses: Vec<&Value> = turn.content.iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use")).collect();
        match turn.stop_reason.as_str() {
            "tool_use" if !uses.is_empty() => {
                let mut results = Vec::new();
                for b in uses {
                    results.push(rt.run_tool(b).await);
                }
                messages.push(json!({"role":"user","content":results}));
                env.sessions.save(&p.session_id, &title, &p.model, &messages)?;
            }
            "pause_turn" => {
                env.sessions.save(&p.session_id, &title, &p.model, &messages)?;
            }
            other => {
                env.sessions.save(&p.session_id, &title, &p.model, &messages)?;
                let u = if usage.is_empty() { None } else { Some(Value::Object(usage)) };
                sink.emit(AgentEvent::Done { session_id: p.session_id.clone(), stop_reason: other.to_string(), rounds, usage: u.clone() });
                sink.emit(AgentEvent::Status(RunState::Done));
                return Ok(RunSummary { stop_reason: other.to_string(), rounds, final_text, usage: u });
            }
        }
    }
}

/// Wire form of an event: (Tauri event name, camelCase payload). Used by the Tauri sink and tests.
pub fn to_wire(run_id: &str, at: &str, ev: &AgentEvent) -> (&'static str, Value) {
    match ev {
        AgentEvent::Status(s) => ("agent:status", json!({"runId":run_id,"state":s,"at":at})),
        AgentEvent::Delta { seq, text } => ("agent:delta", json!({"runId":run_id,"seq":seq,"text":text})),
        AgentEvent::Tool { call_id, name, phase, input, output, is_error } => (
            "agent:tool",
            json!({"runId":run_id,"callId":call_id,"name":name,"phase":phase,"input":input,"output":output,"isError":is_error}),
        ),
        AgentEvent::Approval { call_id, name, summary, detail, session_allow_key } => (
            "agent:approval",
            json!({"runId":run_id,"callId":call_id,"name":name,"summary":summary,"detail":detail,"sessionAllowKey":session_allow_key}),
        ),
        AgentEvent::Done { session_id, stop_reason, rounds, usage } => (
            "agent:done",
            json!({"runId":run_id,"sessionId":session_id,"stopReason":stop_reason,"rounds":rounds,"usage":usage}),
        ),
        AgentEvent::Error(e) => ("agent:error", json!({"runId":run_id,"error":e})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_validation() {
        assert!(validate_session_id("0a1b2c3d-0000-4000-8000-123456789abc").is_ok());
        for bad in ["", "../../etc/passwd", "0A1B2C3D-0000-4000-8000-123456789ABC", "0a1b2c3d-0000-4000-8000-123456789abc/x", "short"] {
            assert!(validate_session_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn skill_names() {
        assert!(valid_skill_name("my-skill-2").is_ok());
        for bad in ["", "-x", "A", "a/b", "a b", &"a".repeat(65)] {
            assert!(valid_skill_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dangling_tool_use_is_closed() {
        let mut m = vec![json!({"role":"user","content":"x"}), json!({"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"read_file","input":{}}]})];
        repair_dangling(&mut m);
        assert_eq!(m.len(), 3);
        assert_eq!(m[2]["content"][0]["tool_use_id"], "t1");
    }

    #[test]
    fn wire_names_are_camel_case() {
        let (n, v) = to_wire("r", "t", &AgentEvent::Approval { call_id: "c".into(), name: "n".into(), summary: "s".into(), detail: None, session_allow_key: "k".into() });
        assert_eq!(n, "agent:approval");
        assert_eq!(v["sessionAllowKey"], "k");
        let (_, v) = to_wire("r", "t", &AgentEvent::Status(RunState::AwaitingApproval));
        assert_eq!(v["state"], "awaitingApproval");
    }
}
