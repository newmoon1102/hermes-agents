//! Agent runtime: the tool-use loop, the event sink contract, store traits and the run registry handle.
//! Contract: outputs/T1-contract.md sections 4-8.
//!
//! One run = one user message + as many model rounds as needed. Per tool call the events are
//! `tool(requested) -> [approval + tool(awaitingApproval)] -> tool(running) -> tool(done|denied|error)`.
//! Sessions are saved only at consistent points (after the user message and after each completed
//! round), so a stop or crash never leaves a `tool_use` without its `tool_result` on disk.

pub mod approval;
pub mod attachments;
pub mod checkpoint;
pub mod context;
pub mod git;
pub mod hooks;
pub mod github;
pub mod mcp;
pub mod mem;
pub mod prompt;
pub mod risk;
pub mod sandbox;
pub mod search;
pub mod shell;
pub(crate) mod sub;
pub mod tools;
pub mod web;

use crate::store::notes::{Note, NoteKind};
use crate::anthropic::{is_server_tool, stream_turn, summarize, AnthropicConfig, TurnRequest};
use crate::error::{err, redact, redact_error, CmdResult};
use crate::model::*;
use crate::tasks::TaskPermission;
use crate::util::Clock;
use approval::{Approvals, SessionAllow};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

/// Tool output sent in `agent:tool` events is cut to this many characters.
pub const EVENT_OUTPUT_CAP: usize = 20_000;
/// Tool output handed back to the model is cut to this many characters.
pub(crate) const RESULT_CAP: usize = 210_000;
pub const DENIED_TEXT: &str = "The user denied this action.";

/// One event of an agent run (contract section 4). The run id is added by the sink that owns the run.
#[derive(Debug, Clone)]
pub enum AgentEvent {
    Status(RunState),
    Delta { seq: u64, text: String },
    /// `agent` is the label of the sub agent that made the call (None for the main agent).
    Tool { call_id: String, name: String, phase: ToolPhase, input: Value, output: Option<String>, is_error: bool, agent: Option<String> },
    Approval { call_id: String, name: String, summary: String, detail: Option<String>, session_allow_key: String, agent: Option<String> },
    Done { session_id: String, stop_reason: String, rounds: u32, usage: Option<Value> },
    Error(CommandError),
    /// Context meter and context-management progress (contract section 2, `agent:context`).
    Context { used_tokens: u64, budget_tokens: u64, state: ContextState, note: Option<String> },
    /// The model replaced its todo list (`agent:todos`).
    Todos { items: Vec<TodoItem> },
    /// `ask_user`: the run waits for `agent_answer` (`agent:question`).
    Question { call_id: String, question: String, options: Vec<String> },
    /// Progress of one sub agent started by `run_agents` (`agent:sub`).
    SubAgent { agent_id: String, name: String, state: SubState, rounds: u32 },
}

/// State of a sub agent as shown to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SubState {
    Started,
    Done,
    Error,
}

/// Who a tool call belongs to when a sub agent makes it: the label shown to the user and the prefix of its call ids.
pub(crate) struct SubTag {
    pub label: String,
    pub prefix: String,
}

/// State of the context manager as shown to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContextState {
    Ok,
    Clearing,
    Compacting,
    Compacted,
}

pub trait AgentSink: Send + Sync {
    fn emit(&self, ev: AgentEvent);
    /// The Claude Code CLI announced its conversation id (system/init). Default: ignored.
    fn cli_session(&self, _id: &str) {}
    /// The CLI reported the plan quota (`rate_limit_info`). Default: ignored.
    fn rate_limit(&self, _info: &Value) {}
    /// Running totals of the main loop, reported after every model reply and again before the next round starts.
    /// `false` before a round ends the run there with stop reason `token_limit`. Default: no limit.
    fn progress(&self, _rounds: u32, _usage: &serde_json::Map<String, Value>) -> bool {
        true
    }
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
    /// A background task with the permission level the user gave it.
    Task(TaskPermission),
}

/// Conversation storage. T5 provides the file-backed implementation; `mem::MemSessionStore` is for tests.
/// `messages` are Anthropic API messages exactly as exchanged.
pub trait SessionStore: Send + Sync {
    fn load(&self, id: &str) -> CmdResult<Option<Vec<Value>>>;
    fn save(&self, id: &str, title: &str, model: &str, messages: &[Value]) -> CmdResult<()>;
    /// The last todo list of the session (empty when none). Default: stores without todo support.
    fn load_todos(&self, _id: &str) -> CmdResult<Vec<TodoItem>> {
        Ok(Vec::new())
    }
    /// Replace the todo list of an existing session. Plain `save` calls must keep it.
    fn save_todos(&self, _id: &str, _todos: &[TodoItem]) -> CmdResult<()> {
        Ok(())
    }
}

/// MEMORY.md / USER.md access. `target` is "memory" or "user".
pub trait MemoryStore: Send + Sync {
    fn read(&self, target: &str) -> CmdResult<String>;
    /// Append one `§` entry (cap enforced by the store, ELimit when exceeded). Returns a short confirmation.
    fn add(&self, target: &str, text: &str) -> CmdResult<String>;
    /// The notes in use, read from both documents.
    fn notes(&self) -> CmdResult<Vec<Note>> {
        let mut v = crate::store::notes::parse("MEMORY", &self.read("memory")?);
        v.extend(crate::store::notes::parse("USER", &self.read("user")?));
        Ok(v)
    }
    /// An answer said it relied on these notes (their refs).
    fn used(&self, _refs: &[String]) -> CmdResult<()> {
        Ok(())
    }
    /// Keep a proposed memory until the user decides; returns its id.
    fn suggest(&self, _new: NewSuggestion) -> CmdResult<String> {
        Err(crate::error::err(crate::model::ErrorCode::EInvalidState, "memory suggestions are not available here"))
    }
}

/// What the agent proposes to remember.
#[derive(Debug, Clone)]
pub struct NewSuggestion {
    pub kind: NoteKind,
    pub scope: Option<String>,
    pub text: String,
    pub why: String,
    pub replaces: Option<String>,
    pub also_replaces: Vec<String>,
    pub from: Option<String>,
}

/// Skill library access.
pub trait SkillStore: Send + Sync {
    /// (name, description) pairs.
    fn list(&self) -> CmdResult<Vec<(String, String)>>;
    /// The SKILL.md text.
    fn view(&self, name: &str) -> CmdResult<String>;
    /// The skill text and, separately, the "Supporting files: ..." line the store builds (None when there are none).
    /// `view_with(name, None)` is these two joined; callers that cap the text use the parts so a body cannot pose as the list.
    fn view_parts(&self, name: &str) -> CmdResult<(String, Option<String>)> {
        Ok((self.view(name)?, None))
    }
    /// `skill_view` with the optional supporting `file` (relative path inside the skill, text only).
    /// Without `file` this is `view`; stores without supporting files reject a `file`.
    fn view_with(&self, name: &str, file: Option<&str>) -> CmdResult<String> {
        match file {
            None => self.view(name),
            Some(_) => Err(err(ErrorCode::EParse, "this skill store has no supporting files")),
        }
    }
    /// Create or update (backup if it exists). Returns the path or a label for the result message.
    fn save(&self, name: &str, description: &str, body: &str) -> CmdResult<String>;
}

/// Prefix of the session id of a background task: `task-<task id>`.
pub const TASK_SESSION_PREFIX: &str = "task-";

/// S10: session ids are uuid-shaped (`^(task-)?[0-9a-f-]{36}$`) wherever they touch storage.
pub fn validate_session_id(id: &str) -> CmdResult<()> {
    if crate::store::valid_uuid_like(id.strip_prefix(TASK_SESSION_PREFIX).unwrap_or(id)) {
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

/// The skill named by the user must be well-formed and exist; otherwise EParse (before any session or run exists).
pub fn check_invoked_skill(skills: &dyn SkillStore, name: &str) -> CmdResult<()> {
    let missing = || err(ErrorCode::EParse, format!("skill '{}' not found", name.chars().take(64).collect::<String>()));
    if valid_skill_name(name).is_err() {
        return Err(missing());
    }
    skills.view(name).map(|_| ()).map_err(|_| missing())
}

/// Everything a run needs from the outside.
/// Where `propose_change` hands a finished proposal document (the Inbox in the app). Returns the number of blocks stored.
pub trait ProposalSink: Send + Sync {
    fn submit(&self, source: &str, markdown: &str) -> crate::error::CmdResult<usize>;
    /// Where `assign_task` creates its tasks. Default: this run cannot assign tasks.
    fn tasks(&self) -> Option<&dyn crate::tasks::TaskAssigner> {
        None
    }
}

/// A sink for runs that have no Inbox (the tool then reports that proposals are unavailable).
pub struct NoProposals;
impl ProposalSink for NoProposals {
    fn submit(&self, _: &str, _: &str) -> crate::error::CmdResult<usize> {
        Err(crate::error::err(crate::model::ErrorCode::EDenied, "the proposals inbox is not available in this run"))
    }
}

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
    /// Brave Search key (keychain or BRAVE_API_KEY). `Some` => the `web_search` client tool is offered instead
    /// of Anthropic's server tool. Never logged, audited, evented or stored.
    pub brave_key: Option<String>,
    /// Test seam for the Brave base URL; always `None` in production.
    pub brave_base: Option<String>,
    /// GitHub token for the GitHub MCP tools (`None` when they are off or there is no token).
    pub github_key: Option<String>,
    /// Test seam: (GitHub API base, git remote base); always `None` in production.
    pub github_bases: Option<(String, String)>,
    /// Inbox for `propose_change`, and the way to the task store for `assign_task`.
    pub proposals: Arc<dyn ProposalSink>,
}

pub struct RunParams {
    pub run_id: String,
    pub session_id: String,
    pub kind: RunKind,
    pub text: String,
    pub model: String,
    /// Validated name of the skill the user invoked for this message (interactive runs and tasks only).
    pub invoked_skill: Option<String>,
    /// Files attached to the message (API backend, interactive runs; empty for tasks and schedules).
    pub attachments: Vec<crate::model::Attachment>,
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

pub(crate) fn truncate(s: &str, max: usize) -> String {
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
            .filter(|t| attachments::marker(t).is_none()) // a title is what the user typed, not a file's name or content
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn session_title(messages: &[Value]) -> String {
    let first = messages
        .iter()
        .filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
        .map(|m| text_of(&m["content"]))
        .find(|t| !t.trim().is_empty() && !t.starts_with(context::SUMMARY_PREFIX.trim_end()))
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

/// A `server_tool_use` (Anthropic-run search) whose `*_tool_result` is not in the same or any later message
/// makes the API answer 400 ("found without a corresponding ... result"). That is what a stop, an error or
/// the round limit leaves behind after a mixed or `pause_turn` turn. Drop such blocks (and a message that
/// becomes empty). Returns true when the history changed. Not used while a run is resuming its own turn.
pub fn repair_server_blocks(messages: &mut Vec<Value>) -> bool {
    let btype = |b: &Value| b.get("type").and_then(|t| t.as_str()).unwrap_or("").to_string();
    let mut drops: Vec<(usize, usize)> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if m.get("role").and_then(|r| r.as_str()) != Some("assistant") {
            continue;
        }
        let Some(blocks) = m.get("content").and_then(|c| c.as_array()) else { continue };
        for (j, b) in blocks.iter().enumerate() {
            if btype(b) != "server_tool_use" {
                continue;
            }
            let id = b.get("id").and_then(|x| x.as_str()).unwrap_or("");
            let answered = messages[i..].iter().filter_map(|m| m.get("content").and_then(|c| c.as_array())).flatten().any(|r| {
                btype(r).ends_with("_tool_result") && r.get("tool_use_id").and_then(|x| x.as_str()) == Some(id) && !id.is_empty()
            });
            if !answered {
                drops.push((i, j));
            }
        }
    }
    if drops.is_empty() {
        return false;
    }
    for (i, j) in drops.iter().rev() {
        if let Some(a) = messages[*i].get_mut("content").and_then(|c| c.as_array_mut()) {
            a.remove(*j);
        }
    }
    let mut idx = 0usize;
    messages.retain(|m| {
        let keep = !(m.get("role").and_then(|r| r.as_str()) == Some("assistant")
            && m.get("content").and_then(|c| c.as_array()).is_some_and(|a| drops_touch(idx, &drops) && a.iter().all(|b| matches!(b.get("type").and_then(|t| t.as_str()), Some("thinking" | "redacted_thinking")) || b.is_null())));
        idx += 1;
        keep
    });
    true
}

fn drops_touch(i: usize, drops: &[(usize, usize)]) -> bool {
    drops.iter().any(|(d, _)| *d == i)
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

pub(crate) struct Rt<'a> {
    env: &'a AgentEnv,
    p: &'a RunParams,
    sink: &'a dyn AgentSink,
    approvals: &'a Approvals,
    /// Approvals waiting in the main loop and in every sub agent; the status returns to streaming only at zero.
    pending_approvals: &'a AtomicUsize,
    /// Held around the file-writing tools of sub agents so two of them never write at the same moment.
    write_lock: &'a tokio::sync::Mutex<()>,
    /// Sub agents started so far in this run; agent ids and call-id prefixes (`s<n>`) never repeat within a run.
    sub_counter: &'a AtomicU32,
    /// Token usage of finished sub agents, added to the run's usage by the loop.
    sub_usage: &'a std::sync::Mutex<serde_json::Map<String, Value>>,
    /// The files this run changes, kept so the user can rewind the run.
    checkpoint: &'a checkpoint::Recorder,
}

impl Rt<'_> {
    /// Run the hooks of `event` for this tool call, in order. Every run is audited. Stops at the first failure.
    async fn run_hooks(&self, event: HookEvent, name: &str, input: &Value) -> Vec<hooks::HookRun> {
        let rules = hooks::select(&self.env.settings.hooks, event, name);
        let mut runs = Vec::new();
        if rules.is_empty() {
            return runs;
        }
        let cwd = self.env.settings.allowed_roots.first().map(PathBuf::from);
        for rule in rules {
            let index = self.env.settings.hooks.iter().position(|h| std::ptr::eq(h, rule)).unwrap_or(0);
            let run = match &cwd {
                Some(dir) => hooks::run_one(rule, index, event, name, input, &self.p.session_id, dir).await,
                None => hooks::HookRun { label: hooks::label_of(rule, index), ok: false, text: "no allowed folder to run the hook in".into(), millis: 0 },
            };
            let mut e = crate::audit::AuditLog::entry(AuditAction::AgentHook, crate::util::rfc3339(&(self.env.clock)()));
            e.actor = "agent".to_string();
            e.reason = Some(format!("{} {} {}", hooks::event_name(event), name, run.label));
            e.message = Some(format!("{} in {} ms (session {})", if run.ok { "ok" } else { "failed" }, run.millis, self.p.session_id));
            if !run.ok {
                e.result = AuditResult::Error;
            }
            let mut run = run;
            if let Err(er) = self.env.audit.append(&e) {
                run.ok = false;
                run.text = format!("the hook's audit entry could not be written: {}", er.message);
            }
            let failed = !run.ok;
            runs.push(run);
            if failed {
                break;
            }
        }
        runs
    }
}

impl Rt<'_> {
    /// Remove the Anthropic key and the Brave key from text that leaves the loop.
    fn red(&self, s: &str) -> String {
        redact(&redact(&redact(s, Some(&self.env.key)), self.env.brave_key.as_deref()), self.env.github_key.as_deref())
    }

    fn tool_event(&self, id: &str, name: &str, phase: ToolPhase, input: &Value, output: Option<&str>, is_error: bool) {
        self.tool_event_a(None, id, name, phase, input, output, is_error);
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_event_a(&self, agent: Option<&str>, id: &str, name: &str, phase: ToolPhase, input: &Value, output: Option<&str>, is_error: bool) {
        self.sink.emit(AgentEvent::Tool {
            call_id: id.to_string(),
            name: name.to_string(),
            phase,
            input: input.clone(),
            output: output.map(|o| truncate(&self.red(o), EVENT_OUTPUT_CAP)),
            is_error,
            agent: agent.map(|a| a.to_string()),
        });
    }

    /// `ask_user`: show the question, wait for `agent_answer`. A dropped wait (Stop, registry cleared) is a
    /// cancelled call, not an error of the run.
    async fn ask_user(&self, id: &str, name: &str, input: &Value, question: &str, options: &[String]) -> Value {
        struct Forget<'a>(&'a Approvals, &'a str);
        impl Drop for Forget<'_> {
            fn drop(&mut self) {
                self.0.answers.forget(self.1);
            }
        }
        let rx = self.approvals.answers.register(id);
        let _forget = Forget(self.approvals, id);
        self.sink.emit(AgentEvent::Question {
            call_id: id.to_string(),
            question: self.red(question),
            options: options.iter().map(|o| self.red(o)).collect(),
        });
        self.sink.emit(AgentEvent::Status(RunState::AwaitingInput));
        let answer = rx.await.ok().filter(|a| !a.trim().is_empty());
        let clipped = self.approvals.answers.take_truncated(id);
        self.sink.emit(AgentEvent::Status(RunState::Streaming));
        let (text, is_error) = match answer {
            Some(a) if clipped => (format!("User answered: {a}\n[answer truncated]"), false),
            Some(a) => (format!("User answered: {a}"), false),
            None => ("No answer (cancelled)".to_string(), true),
        };
        let phase = if is_error { ToolPhase::Error } else { ToolPhase::Done };
        self.tool_event(id, name, phase, input, Some(&text), is_error);
        let mut v = json!({"type":"tool_result","tool_use_id":id,"content":truncate(&self.red(&text), RESULT_CAP)});
        if is_error {
            v["is_error"] = json!(true);
        }
        v
    }

    /// Display-only events for Anthropic-run searches: requested when the block arrives, done (or error) when
    /// its result arrives, which may be in a later turn. Nothing is dispatched, approved or audited.
    fn server_events(&self, content: &[Value], pending: &mut HashMap<String, (String, Value)>) {
        for b in content {
            let ty = b.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if ty == "server_tool_use" {
                let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("web_search").to_string();
                let input = b.get("input").cloned().unwrap_or_else(|| json!({}));
                self.tool_event(&id, &name, ToolPhase::Requested, &input, None, false);
                pending.insert(id, (name, input));
            } else if ty == "web_search_tool_result" {
                let id = b.get("tool_use_id").and_then(|v| v.as_str()).unwrap_or("");
                if let Some((name, input)) = pending.remove(id) {
                    let (text, is_error) = match &b["content"] {
                        Value::Array(a) => (format!("{} result{}", a.len(), if a.len() == 1 { "" } else { "s" }), false),
                        other => (format!("search failed: {}", other.get("error_code").and_then(|e| e.as_str()).unwrap_or("unknown")), true),
                    };
                    self.tool_event(id, &name, if is_error { ToolPhase::Error } else { ToolPhase::Done }, &input, Some(&text), is_error);
                }
            }
        }
    }

    /// Run one `tool_use` block of the main agent and return its `tool_result` block (same `tool_use_id`).
    async fn run_tool(&self, block: &Value) -> Value {
        self.run_tool_tagged(block, None).await
    }

    /// A tool call that is refused before it starts (a sub agent asked for a tool it does not have).
    fn refuse_tool(&self, block: &Value, tag: &SubTag, text: &str) -> Value {
        let id = block.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
        let cid = format!("{}{id}", tag.prefix);
        self.tool_event_a(Some(&tag.label), &cid, name, ToolPhase::Requested, &input, None, false);
        self.tool_event_a(Some(&tag.label), &cid, name, ToolPhase::Error, &input, Some(text), true);
        json!({"type":"tool_result","tool_use_id":id,"content":text,"is_error":true})
    }

    /// Run one `tool_use` block. With a tag the events and the approval registry use `prefix + id` as call id
    /// and carry the agent label; the returned `tool_result` always keeps the original `tool_use_id`.
    async fn run_tool_tagged(&self, block: &Value, tag: Option<&SubTag>) -> Value {
        let id = block.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
        let cid = format!("{}{id}", tag.map(|t| t.prefix.as_str()).unwrap_or(""));
        let agent = tag.map(|t| t.label.as_str());
        let ev = |phase: ToolPhase, output: Option<&str>, is_error: bool| self.tool_event_a(agent, &cid, &name, phase, &input, output, is_error);
        let result = |text: String, is_error: bool| {
            let mut v = json!({"type":"tool_result","tool_use_id":id,"content":truncate(&self.red(&text), RESULT_CAP)});
            if is_error {
                v["is_error"] = json!(true);
            }
            v
        };
        ev(ToolPhase::Requested, None, false);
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
            brave_key: self.env.brave_key.as_deref(),
            brave_base: self.env.brave_base.as_deref(),
            github_key: self.env.github_key.as_deref(),
            github_bases: self.env.github_bases.as_ref().map(|(a, g)| (a.as_str(), g.as_str())),
            proposals: self.env.proposals.as_ref(),
            anthropic: Some(&self.env.cfg),
        };
        let prepared = match tools::prepare_call(&tenv, &name, &input).await {
            Ok(p) => p,
            Err(e) => {
                let t = error_text(&e, &self.env.key);
                ev(ToolPhase::Error, Some(&t), true);
                return result(t, true);
            }
        };
        if tag.is_some() && matches!(prepared.call, tools::Call::Ask { .. } | tools::Call::TodoWrite { .. } | tools::Call::RunAgents { .. } | tools::Call::AssignTasks { .. }) {
            let t = sub::NOT_AVAILABLE.to_string();
            ev(ToolPhase::Error, Some(&t), true);
            return result(t, true);
        }
        // Hooks before the tool (and before its approval card): a failing command blocks the call.
        if let Some(bad) = self.run_hooks(HookEvent::PreToolUse, &name, &input).await.into_iter().find(|r| !r.ok) {
            let t = hooks::blocked_text(&bad);
            ev(ToolPhase::Error, Some(&t), true);
            return result(t, true);
        }
        let root = self.env.settings.allowed_roots.first().map(String::as_str).unwrap_or("");
        let free = risk::without_asking(self.p.kind, &name, &input, root, self.approvals);
        if let Some(info) = prepared.approval.as_ref().filter(|_| !free) {
            let key = tools::session_key(&name, &input);
            let allowable = tools::session_allowable(&name);
            if !(allowable && self.env.session_allow.is_allowed(&self.p.session_id, &key)) {
                let rx = self.approvals.register_tool(&cid, &name);
                // Allowed meanwhile (another card of this tool was just settled with "session"): do not ask.
                if allowable && self.env.session_allow.is_allowed(&self.p.session_id, &key) {
                    self.approvals.forget(&cid);
                } else {
                    self.pending_approvals.fetch_add(1, Ordering::SeqCst);
                    self.sink.emit(AgentEvent::Approval {
                        call_id: cid.clone(),
                        name: name.clone(),
                        summary: self.red(&info.summary),
                        detail: info.detail.as_ref().map(|d| self.red(d)),
                        session_allow_key: key.clone(),
                        agent: agent.map(|a| a.to_string()),
                    });
                    ev(ToolPhase::AwaitingApproval, None, false);
                    self.sink.emit(AgentEvent::Status(RunState::AwaitingApproval));
                    // A dropped sender (stop/abort, registry cleared) counts as a denial.
                    let decision = rx.await.unwrap_or(ApprovalDecision::Deny);
                    self.approvals.forget(&cid);
                    // Streaming again only when no other call (main or sub agent) is still waiting.
                    if self.pending_approvals.fetch_sub(1, Ordering::SeqCst) == 1 {
                        self.sink.emit(AgentEvent::Status(RunState::Streaming));
                    }
                    match decision {
                        ApprovalDecision::Deny => {
                            if let Err(e) = tools::audit_denied(&tenv, &name, &info.summary) {
                                let t = error_text(&e, &self.env.key);
                                ev(ToolPhase::Error, Some(&t), true);
                                return result(t, true);
                            }
                            ev(ToolPhase::Denied, Some(DENIED_TEXT), true);
                            return result(DENIED_TEXT.to_string(), true);
                        }
                        // `run_command` and `assign_task` always ask: "session" is treated as "once" for them.
                        ApprovalDecision::Session if allowable => {
                            self.env.session_allow.allow(&self.p.session_id, &key);
                            self.approvals.resolve_tool_session(&name, &cid);
                        }
                        ApprovalDecision::Session | ApprovalDecision::Once => {}
                    }
                    risk::allowed_by_user(self.p.kind, &name, &input, root, self.approvals);
                }
            }
        }
        if let tools::Call::Ask { question, options } = &prepared.call {
            return self.ask_user(&id, &name, &input, question, options).await;
        }
        ev(ToolPhase::Running, None, false);
        if let tools::Call::TodoWrite { items } = &prepared.call {
            // Store first, announce second: the list the UI shows is always the persisted one.
            if let Err(e) = self.env.sessions.save_todos(&self.p.session_id, items) {
                let t = error_text(&e, &self.env.key);
                ev(ToolPhase::Error, Some(&t), true);
                return result(t, true);
            }
            self.sink.emit(AgentEvent::Todos { items: items.clone() });
        }
        if let tools::Call::RunAgents { tasks } = &prepared.call {
            let (text, is_error, usage) = sub::run_subagents(self, &cid, tasks).await;
            {
                let mut total = self.sub_usage.lock().unwrap_or_else(|p| p.into_inner());
                add_usage(&mut total, &Value::Object(usage));
            }
            ev(if is_error { ToolPhase::Error } else { ToolPhase::Done }, Some(&text), is_error);
            return result(text, is_error);
        }
        // Sub agents never write files at the same moment (the approval is checked against the file state at write time).
        let _write_guard = if tag.is_some() && matches!(prepared.call, tools::Call::Write { .. } | tools::Call::Edit { .. } | tools::Call::MultiEdit { .. } | tools::Call::Office { .. }) {
            Some(self.write_lock.lock().await)
        } else {
            None
        };
        // The file a write tool is about to change is saved first; when it cannot be saved the write does not happen.
        let target = tools::write_target(&tenv, &prepared.call).and_then(|t| t.ok());
        if let Some((canon, exists)) = &target {
            if let Err(e) = self.checkpoint.before(canon, *exists) {
                let t = error_text(&e, &self.env.key);
                ev(ToolPhase::Error, Some(&t), true);
                return result(t, true);
            }
        }
        match tools::execute(&tenv, prepared.call).await {
            Ok(mut o) => {
                if let Some((canon, _)) = &target {
                    self.checkpoint.after(canon);
                }
                if !o.is_error {
                    if let Some(bad) = self.run_hooks(HookEvent::PostToolUse, &name, &input).await.into_iter().find(|r| !r.ok) {
                        o.text.push_str(&hooks::failed_note(&bad));
                    }
                }
                let phase = if o.is_error { ToolPhase::Error } else { ToolPhase::Done };
                ev(phase, Some(&o.text), o.is_error);
                result(o.text, o.is_error)
            }
            Err(e) => {
                let t = error_text(&e, &self.env.key);
                ev(ToolPhase::Error, Some(&t), true);
                result(t, true)
            }
        }
    }
}

/// Input tokens of the last turn including cached ones (contract section 3).
fn used_tokens(u: &Value) -> u64 {
    u.as_object().map(input_tokens).unwrap_or(0)
}

/// Input tokens of a usage object, cached ones included.
pub(crate) fn input_tokens(u: &serde_json::Map<String, Value>) -> u64 {
    ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"].iter().map(|k| u.get(*k).and_then(|v| v.as_u64()).unwrap_or(0)).sum()
}

/// Context size after a turn. The usage of a turn with Anthropic-run searches is cumulative over its internal
/// iterations (the prompt is re-read per search), so it is not the context size: use the last iteration when
/// the API lists them, else an estimate of the history.
fn turn_context_tokens(content: &[Value], usage: Option<&Value>, messages: &[Value]) -> u64 {
    let Some(u) = usage else { return 0 };
    let server_blocks = content.iter().any(|b| b.get("type").and_then(|t| t.as_str()) == Some("server_tool_use"));
    let searches = u.pointer("/server_tool_use/web_search_requests").and_then(|v| v.as_u64()).unwrap_or(0) > 0;
    let iters = u.get("iterations").and_then(|i| i.as_array());
    let multi = iters.is_some_and(|a| a.len() > 1);
    if !(server_blocks || searches || multi) {
        return used_tokens(u);
    }
    let last = iters.and_then(|a| a.last()).map(used_tokens).unwrap_or(0);
    if last > 0 { last } else { context::estimate_tokens(messages) }
}

/// The API refused the request because the Anthropic web search tool is not enabled for the organisation:
/// HTTP 400 `invalid_request_error` whose message says web search is not enabled/available/supported/permitted.
/// Other 400s that merely mention web_search (bad encrypted_content, max_uses, malformed blocks) are real errors.
pub fn is_search_unavailable(e: &CommandError) -> bool {
    if e.code != ErrorCode::EHttp {
        return false;
    }
    let d = e.detail.as_deref().unwrap_or("").to_lowercase();
    const REFUSALS: &[&str] = &["not enabled", "not available", "not supported", "disabled", "not permitted", "not allowed"];
    d.contains("http 400")
        && d.contains("invalid_request_error")
        && (d.contains("web_search") || d.contains("web search"))
        && !d.contains("web_search_tool_result")
        && !d.contains("encrypted_content")
        && !d.contains("corresponding")
        && REFUSALS.iter().any(|p| d.contains(p))
}

/// Phrases the API uses when the request does not fit the model's window (checked case-insensitively):
/// "prompt is too long: N tokens > M maximum" and "input length and `max_tokens` exceed context limit: ...".
const CONTEXT_PHRASES: &[&str] = &[
    "prompt is too long",
    "context window",
    "context length",
    "maximum context",
    "context limit",
    "exceed context",
    "exceeds context",
    "exceed the context",
    "exceeds the context",
];

/// The API refused the request because the prompt exceeds the model's window: an `invalid_request_error`
/// (HTTP 400) whose message uses one of [`CONTEXT_PHRASES`]. Any other 400 is a real error.
pub fn is_context_too_long(e: &CommandError) -> bool {
    if e.code != ErrorCode::EHttp {
        return false;
    }
    let d = e.detail.as_deref().unwrap_or("").to_lowercase();
    d.contains("invalid_request_error") && CONTEXT_PHRASES.iter().any(|k| d.contains(k))
}

/// Compactions per run are capped so a bad estimate can never loop forever.
const MAX_COMPACTIONS: u32 = 4;
/// Failed summary requests (cut off, empty, error) per run; after this many no further summary is tried.
/// Counted separately from [`MAX_COMPACTIONS`], which only counts successes.
const MAX_SUMMARY_FAILURES: u32 = 2;

#[derive(Debug, PartialEq, Eq)]
enum Reduce {
    /// Something was cleared or compacted: the messages changed and must be saved.
    Changed,
    /// Over budget but there is nothing left that can be cleared or summarised.
    NoCut,
    /// Compaction was possible but not done (archive or summary failed); the run continues unchanged.
    Skipped,
}

struct Ctx<'a> {
    env: &'a AgentEnv,
    p: &'a RunParams,
    sink: &'a dyn AgentSink,
    budget: u64,
    compactions: u32,
    summary_failures: u32,
}

impl Ctx<'_> {
    fn emit(&self, state: ContextState, used: u64, note: Option<String>) {
        self.sink.emit(AgentEvent::Context { used_tokens: used, budget_tokens: self.budget, state, note });
    }

    fn note_summary_failure(&mut self, used: u64) {
        self.summary_failures += 1;
        if self.summary_failures >= MAX_SUMMARY_FAILURES {
            self.emit(ContextState::Ok, used, Some(format!("Compaction failed {} times in this run; no further summary will be tried.", self.summary_failures)));
        }
    }

    /// Step A above 60% of the budget: archive the original outputs, then clear all but the newest few.
    /// Step B (summary) when, after step A's estimated saving, the usage figure is still above the budget;
    /// in that case both steps happen in the same call (cleared results first). `used` is the input size
    /// of the last model call, or an estimate before the first call. The summary request's usage is added
    /// to `usage`.
    async fn reduce(&mut self, messages: &mut Vec<Value>, used: u64, usage: &mut serde_json::Map<String, Value>) -> Reduce {
        let key = self.env.key.as_str();
        let redact_key = |t: &str| redact(t, Some(key));
        let archive = context::archive_path(&self.env.agent_home, &self.p.session_id);
        let archived = archive.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut changed = false;
        let mut current = used;
        if used * 10 > self.budget * 6 {
            let records = context::clearable_records(messages, context::KEEP_TOOL_RESULTS);
            if !records.is_empty() {
                // The originals go to the append-only archive first; if that fails nothing is cleared.
                match context::append_archive(&archive, &records, &redact_key) {
                    Ok(()) => {
                        let n = context::clear_old_tool_results(messages, context::KEEP_TOOL_RESULTS);
                        current = used.saturating_sub(context::records_tokens(&records));
                        self.emit(ContextState::Clearing, used, Some(format!("Cleared {n} old tool output(s) to save context; the originals are kept in {archived}.")));
                        changed = true;
                    }
                    Err(e) => self.emit(ContextState::Ok, used, Some(format!("Clearing skipped: cannot write the archive ({e})."))),
                }
            }
        }
        let unchanged = if changed { Reduce::Changed } else { Reduce::Skipped };
        if current <= self.budget {
            return unchanged;
        }
        if self.compactions >= MAX_COMPACTIONS {
            return if changed { Reduce::Changed } else { Reduce::NoCut };
        }
        if self.summary_failures >= MAX_SUMMARY_FAILURES {
            return unchanged;
        }
        let Some(cut) = context::find_cut_with_fallback(messages) else { return if changed { Reduce::Changed } else { Reduce::NoCut } };
        // Probe first (creates the file, appends nothing) so a broken archive costs no summary request.
        if let Err(e) = context::append_archive(&archive, &[], &redact_key) {
            self.emit(ContextState::Ok, used, Some(format!("Compaction skipped: cannot write the archive ({e}).")));
            return unchanged;
        }
        self.emit(ContextState::Compacting, used, Some("Summarising the earlier conversation...".into()));
        let full = context::render_transcript(&messages[..cut]);
        let omitted = full.chars().count() > context::TRANSCRIPT_MAX_CHARS;
        let transcript = context::cap_transcript(full, context::TRANSCRIPT_MAX_CHARS);
        let summary = match summarize(&self.env.cfg, key, &self.p.model, context::SUMMARY_SYSTEM, &transcript, context::SUMMARY_MAX_TOKENS).await {
            Ok(r) => {
                if let Some(u) = &r.usage {
                    add_usage(usage, u);
                }
                if r.stop_reason == "max_tokens" {
                    self.note_summary_failure(used);
                    self.emit(ContextState::Ok, used, Some("Compaction skipped: the summary was cut off (too long).".into()));
                    return unchanged;
                }
                if r.text.trim().is_empty() {
                    self.note_summary_failure(used);
                    self.emit(ContextState::Ok, used, Some("Compaction skipped: the summary was empty.".into()));
                    return unchanged;
                }
                r.text
            }
            Err(e) => {
                self.note_summary_failure(used);
                self.emit(ContextState::Ok, used, Some(format!("Compaction skipped: {}", error_text(&e, key))));
                return unchanged;
            }
        };
        if let Err(e) = context::append_archive(&archive, &messages[..cut], &redact_key) {
            self.emit(ContextState::Ok, used, Some(format!("Compaction skipped: cannot write the archive ({e}).")));
            return unchanged;
        }
        let next = context::apply_summary(messages, cut, &redact_key(&summary));
        if !context::check_pairing(&next) || next.len() >= messages.len() {
            self.emit(ContextState::Ok, used, Some("Compaction skipped: the result would not be a valid history.".into()));
            return unchanged;
        }
        let mut note = format!("Summarised {cut} earlier message(s); the originals are kept in {archived}.");
        if omitted {
            note.push_str(" The oldest part was too long to summarise in full.");
        }
        *messages = next;
        self.compactions += 1;
        self.emit(ContextState::Compacted, context::estimate_tokens(messages), Some(note));
        Reduce::Changed
    }
}

/// Run the agent loop for one user message. All progress is reported through `sink`; failures are also
/// returned (already redacted) after `Error` + `Status(Error)` were emitted. Cancellation is dropping
/// this future (the task is aborted): the HTTP stream closes and any child shell is killed.
pub async fn run_agent(env: &AgentEnv, p: &RunParams, sink: &dyn AgentSink, approvals: &Approvals) -> CmdResult<RunSummary> {
    let r = run_inner(env, p, sink, approvals).await;
    // Whatever ends the run, no question stays waiting.
    approvals.answers.clear();
    match r {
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
    repair_server_blocks(&mut messages);
    repair_dangling(&mut messages);
    messages.push(json!({"role":"user","content":attachments::build_content(&p.text, &p.attachments)?}));
    let title = session_title(&messages);
    env.sessions.save(&p.session_id, &title, &p.model, &messages)?;

    let mut parts = prompt::build_system_parts(p.kind, &env.settings, env.memory.as_ref(), env.skills.as_ref(), (env.clock)());
    prompt::append_todos(&mut parts.tail, &env.sessions.load_todos(&p.session_id).unwrap_or_default());
    if p.kind == RunKind::Interactive {
        prompt::append_subagent_guidance(&mut parts.stable);
        prompt::append_assign_guidance(&mut parts.stable);
    }
    if let (Some(name), RunKind::Interactive | RunKind::Task(_)) = (p.invoked_skill.as_deref(), p.kind) {
        if valid_skill_name(name).is_ok() {
            if let Ok((text, files)) = env.skills.view_parts(name) {
                prompt::append_invoked_skill_parts(&mut parts.tail, name, &text, files.as_deref());
            }
        }
    }
    let brave = env.brave_key.as_deref().is_some_and(|k| !k.trim().is_empty());
    // The server tool goes first so the last tool stays a client tool, which carries the cache breakpoint.
    let mut tool_defs = tools::server_tools(p.kind, &env.settings, brave);
    tool_defs.extend(tools::tool_schemas_with(p.kind, &env.settings, brave));
    let seq_sink = SeqSink { inner: sink, seq: AtomicU64::new(0) };
    let pending_approvals = AtomicUsize::new(0);
    let write_lock = tokio::sync::Mutex::new(());
    let sub_usage = std::sync::Mutex::new(serde_json::Map::new());
    let sub_counter = AtomicU32::new(0);
    let recorder = checkpoint::Recorder::new(&env.agent_home, &p.session_id, &p.text, crate::util::rfc3339(&(env.clock)()));
    let rt = Rt { env, p, sink, approvals, pending_approvals: &pending_approvals, write_lock: &write_lock, sub_counter: &sub_counter, sub_usage: &sub_usage, checkpoint: &recorder };
    let max_rounds = env.settings.max_tool_rounds.max(1);
    // A task that waits for an approval or an answer easily outlives the 5-minute cache.
    let long_ttl = matches!(p.kind, RunKind::Task(_)) && env.settings.task_cache_1h;
    let mut rounds = 0u32;
    let mut usage = serde_json::Map::new();
    let mut server_pending: HashMap<String, (String, Value)> = HashMap::new();
    let mut final_text;
    let mut ctx = Ctx { env, p, sink, budget: env.settings.context_budget_tokens as u64, compactions: 0, summary_failures: 0 };
    // Before the first model call there is no usage figure yet: use an estimate so a long resumed chat is
    // reduced before it is sent. Nothing to cut is not an error here; the API's own limit still applies.
    let estimate = context::estimate_tokens(&messages);
    if ctx.reduce(&mut messages, estimate, &mut usage).await == Reduce::Changed {
        env.sessions.save(&p.session_id, &title, &p.model, &messages)?;
    }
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
        // The session was saved at the end of the last round, so ending here loses nothing.
        if !sink.progress(rounds, &usage) {
            let note = "\n\n[Stopped: reached the token limit.]".to_string();
            seq_sink.emit(AgentEvent::Delta { seq: 0, text: note.clone() });
            let u = if usage.is_empty() { None } else { Some(Value::Object(usage)) };
            sink.emit(AgentEvent::Done { session_id: p.session_id.clone(), stop_reason: "token_limit".into(), rounds, usage: u.clone() });
            sink.emit(AgentEvent::Status(RunState::Done));
            return Ok(RunSummary { stop_reason: "token_limit".into(), rounds, final_text: note, usage: u });
        }
        rounds += 1;
        let mut attempts = 0u32;
        let turn = loop {
            let req = TurnRequest { model: p.model.clone(), system: parts.stable.clone(), system_tail: parts.tail.clone(), long_ttl, messages: messages.clone(), tools: tool_defs.clone() };
            match stream_turn(&env.cfg, &env.key, &req, &seq_sink).await {
                Ok(t) => break t,
                Err(e) if is_search_unavailable(&e) && tool_defs.iter().any(is_server_tool) => {
                    // Anthropic web search is not enabled for the organisation: retry once without it and
                    // run on without search. Not an error; any other 400 is unaffected.
                    tool_defs.retain(|t| !is_server_tool(t));
                    let note = "Tìm kiếm của Anthropic chưa được bật cho tổ chức; chạy tiếp không có tìm kiếm";
                    ctx.emit(ContextState::Ok, context::estimate_tokens(&messages), Some(note.to_string()));
                    seq_sink.emit(AgentEvent::Delta { seq: 0, text: format!("[{note}]\n\n") });
                }
                Err(e) if attempts < 3 && is_context_too_long(&e) => {
                    attempts += 1;
                    // The API says the prompt is too long: treat it as over budget and retry.
                    match ctx.reduce(&mut messages, ctx.budget + 1, &mut usage).await {
                        Reduce::Changed => env.sessions.save(&p.session_id, &title, &p.model, &messages)?,
                        Reduce::NoCut => return finish_context_limit(env, p, sink, &seq_sink, &title, &messages, rounds, &usage),
                        Reduce::Skipped => return Err(e),
                    }
                }
                Err(e) => return Err(e),
            }
        };
        if let Some(u) = &turn.usage {
            add_usage(&mut usage, u);
        }
        let _ = sink.progress(rounds, &usage);
        final_text = text_of(&Value::Array(turn.content.clone()));
        if p.kind == RunKind::Interactive && turn.stop_reason == "end_turn" {
            let refs = crate::store::notes::used_refs(&final_text);
            if !refs.is_empty() {
                // A count only: the run does not fail over it.
                let _ = env.memory.used(&refs);
            }
        }
        if !turn.content.is_empty() {
            messages.push(json!({"role":"assistant","content":turn.content.clone()}));
        }
        let used = turn_context_tokens(&turn.content, turn.usage.as_ref(), &messages);
        ctx.emit(ContextState::Ok, used, None);
        rt.server_events(&turn.content, &mut server_pending);
        let uses: Vec<&Value> = turn.content.iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use")).collect();
        match turn.stop_reason.as_str() {
            "tool_use" if !uses.is_empty() => {
                let mut results = Vec::new();
                for b in uses {
                    results.push(rt.run_tool(b).await);
                }
                {
                    let mut su = sub_usage.lock().unwrap_or_else(|p| p.into_inner());
                    if !su.is_empty() {
                        add_usage(&mut usage, &Value::Object(std::mem::take(&mut *su)));
                    }
                }
                messages.push(json!({"role":"user","content":results}));
                env.sessions.save(&p.session_id, &title, &p.model, &messages)?;
                match ctx.reduce(&mut messages, used, &mut usage).await {
                    Reduce::Changed => env.sessions.save(&p.session_id, &title, &p.model, &messages)?,
                    Reduce::NoCut => return finish_context_limit(env, p, sink, &seq_sink, &title, &messages, rounds, &usage),
                    Reduce::Skipped => {}
                }
            }
            "pause_turn" => {
                env.sessions.save(&p.session_id, &title, &p.model, &messages)?;
                match ctx.reduce(&mut messages, used, &mut usage).await {
                    Reduce::Changed => env.sessions.save(&p.session_id, &title, &p.model, &messages)?,
                    Reduce::NoCut => return finish_context_limit(env, p, sink, &seq_sink, &title, &messages, rounds, &usage),
                    Reduce::Skipped => {}
                }
            }
            other => {
                env.sessions.save(&p.session_id, &title, &p.model, &messages)?;
                // A finished turn is checked too, so the next message does not resend an over-budget history.
                // Nothing to cut must not turn a finished run into context_limit.
                if ctx.reduce(&mut messages, used, &mut usage).await == Reduce::Changed {
                    env.sessions.save(&p.session_id, &title, &p.model, &messages)?;
                }
                let u = if usage.is_empty() { None } else { Some(Value::Object(usage)) };
                sink.emit(AgentEvent::Done { session_id: p.session_id.clone(), stop_reason: other.to_string(), rounds, usage: u.clone() });
                sink.emit(AgentEvent::Status(RunState::Done));
                return Ok(RunSummary { stop_reason: other.to_string(), rounds, final_text, usage: u });
            }
        }
    }
}

/// The history cannot be shortened any further: end the run cleanly (not an error) with a note.
#[allow(clippy::too_many_arguments)]
fn finish_context_limit(
    env: &AgentEnv,
    p: &RunParams,
    sink: &dyn AgentSink,
    seq_sink: &SeqSink<'_>,
    title: &str,
    messages: &[Value],
    rounds: u32,
    usage: &serde_json::Map<String, Value>,
) -> CmdResult<RunSummary> {
    let note = "\n\n[Stopped: the conversation is over the context budget and cannot be shortened further. Start a new chat or raise the context budget in Settings.]".to_string();
    seq_sink.emit(AgentEvent::Delta { seq: 0, text: note.clone() });
    env.sessions.save(&p.session_id, title, &p.model, messages)?;
    let u = if usage.is_empty() { None } else { Some(Value::Object(usage.clone())) };
    sink.emit(AgentEvent::Done { session_id: p.session_id.clone(), stop_reason: "context_limit".into(), rounds, usage: u.clone() });
    sink.emit(AgentEvent::Status(RunState::Done));
    Ok(RunSummary { stop_reason: "context_limit".into(), rounds, final_text: note, usage: u })
}

/// Wire form of an event: (Tauri event name, camelCase payload). Used by the Tauri sink and tests.
pub fn to_wire(run_id: &str, at: &str, ev: &AgentEvent) -> (&'static str, Value) {
    match ev {
        AgentEvent::Status(s) => ("agent:status", json!({"runId":run_id,"state":s,"at":at})),
        AgentEvent::Delta { seq, text } => ("agent:delta", json!({"runId":run_id,"seq":seq,"text":text})),
        AgentEvent::Tool { call_id, name, phase, input, output, is_error, agent } => (
            "agent:tool",
            json!({"runId":run_id,"callId":call_id,"name":name,"phase":phase,"input":input,"output":output,"isError":is_error,"agent":agent}),
        ),
        AgentEvent::Approval { call_id, name, summary, detail, session_allow_key, agent } => (
            "agent:approval",
            json!({"runId":run_id,"callId":call_id,"name":name,"summary":summary,"detail":detail,"sessionAllowKey":session_allow_key,"agent":agent}),
        ),
        AgentEvent::SubAgent { agent_id, name, state, rounds } => (
            "agent:sub",
            json!({"runId":run_id,"agentId":agent_id,"name":name,"state":state,"rounds":rounds}),
        ),
        AgentEvent::Done { session_id, stop_reason, rounds, usage } => (
            "agent:done",
            json!({"runId":run_id,"sessionId":session_id,"stopReason":stop_reason,"rounds":rounds,"usage":usage}),
        ),
        AgentEvent::Error(e) => ("agent:error", json!({"runId":run_id,"error":e})),
        AgentEvent::Todos { items } => ("agent:todos", json!({"runId":run_id,"items":items})),
        AgentEvent::Question { call_id, question, options } => (
            "agent:question",
            json!({"runId":run_id,"callId":call_id,"question":question,"options":options}),
        ),
        AgentEvent::Context { used_tokens, budget_tokens, state, note } => (
            "agent:context",
            json!({"runId":run_id,"usedTokens":used_tokens,"budgetTokens":budget_tokens,"state":state,"note":note}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_validation() {
        assert!(validate_session_id("0a1b2c3d-0000-4000-8000-123456789abc").is_ok());
        assert!(validate_session_id("task-0a1b2c3d-0000-4000-8000-123456789abc").is_ok());
        for bad in ["", "task-", "task-task-0a1b2c3d-0000-4000-8000-123456789abc", "task-../../../../../../../../etc/passwd/xx", "task_0a1b2c3d-0000-4000-8000-123456789abc",  "../../etc/passwd", "0A1B2C3D-0000-4000-8000-123456789ABC", "0a1b2c3d-0000-4000-8000-123456789abc/x", "short"] {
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
        let (n, v) = to_wire("r", "t", &AgentEvent::Approval { call_id: "c".into(), name: "n".into(), summary: "s".into(), detail: None, session_allow_key: "k".into(), agent: None });
        assert_eq!(n, "agent:approval");
        assert_eq!(v["sessionAllowKey"], "k");
        let (_, v) = to_wire("r", "t", &AgentEvent::Status(RunState::AwaitingApproval));
        assert_eq!(v["state"], "awaitingApproval");
    }
}
