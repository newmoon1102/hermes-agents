//! What a Claude Code CLI run may do. The app registers a `PreToolUse` hook over stdin, so it sees every tool call
//! whatever the person's own allow rules say: paths are checked with the API backend's guard, and each file change
//! and command waits for an approval card (the CLI's `can_use_tool` request). A changed file is saved first.

use super::athena;
use super::record::CliEnv;
use crate::agent::risk;
use crate::agent::approval::Approvals;
use crate::agent::hooks;
use crate::agent::checkpoint::Recorder;
use crate::agent::tools::{self, Call, Prepared, ToolEnv};
use crate::agent::{truncate, AgentEvent, AgentSink, RunKind, SessionStore, DENIED_TEXT, RESULT_CAP};
use crate::model::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub enum Screen {
    Allow,
    /// Needs the person's approval (a change or a command).
    Ask,
    Deny(String),
}

pub struct Gate<'a> {
    pub env: &'a CliEnv,
    pub settings: &'a AppSettings,
    pub kind: RunKind,
    pub session_id: &'a str,
    approvals: &'a Approvals,
    checkpoint: Recorder,
    written: Mutex<Vec<PathBuf>>,
    /// App tool calls the gate let through and the CLI has not run yet, by tool-use id.
    calls: Mutex<HashMap<String, (&'static str, Call)>>,
    label: String,
}

fn text<'v>(input: &'v Value, key: &str) -> &'v str {
    input.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

impl<'a> Gate<'a> {
    pub fn new(env: &'a CliEnv, settings: &'a AppSettings, kind: RunKind, session_id: &'a str, label: &str, approvals: &'a Approvals) -> Self {
        let checkpoint = Recorder::new(&env.agent_home, session_id, label, crate::util::rfc3339(&(env.clock)()));
        Gate { env, settings, kind, session_id, approvals, checkpoint, written: Mutex::new(Vec::new()), calls: Default::default(), label: label.to_string() }
    }

    pub fn may_write(&self) -> bool {
        super::spawn::effective_mode(self.kind, self.settings.cli_mode) == CliMode::AcceptEdits
    }

    /// Commands: a chat that may edit, or an "edit and run" task, with the shell on. Not with the sandbox on: the
    /// CLI runs on the host.
    pub fn may_run_commands(&self) -> bool {
        (self.kind == RunKind::Interactive || matches!(self.kind, RunKind::Task(p) if p.runs_commands())) && self.may_write() && self.settings.shell_enabled && !self.settings.shell_sandbox
    }

    fn tool_env(&self) -> ToolEnv<'_> {
        ToolEnv {
            settings: self.settings,
            agent_home: &self.env.agent_home,
            kind: self.kind,
            memory: self.env.memory.as_ref(),
            skills: self.env.skills.as_ref(),
            clock: &self.env.clock,
            audit: self.env.audit.as_ref(),
            session_id: self.session_id,
            protected: &self.env.protected,
            key: "",
            brave_key: None,
            brave_base: None,
            github_key: None,
            github_bases: None,
            proposals: self.env.proposals.as_ref(),
            anthropic: None,
        }
    }

    fn prepare(&self, name: &str, input: &Value) -> Result<Prepared, String> {
        tools::prepare(&self.tool_env(), name, input).map_err(|e| e.message)
    }

    /// The CLI's web tools this run gets, as the Settings switches allow. Chat only, as on the API backend.
    pub fn web_tools(&self) -> Vec<&'static str> {
        if self.kind != RunKind::Interactive {
            return Vec::new();
        }
        [(self.settings.web_search_enabled, "WebSearch"), (self.settings.web_fetch_enabled, "WebFetch")].into_iter().filter_map(|(on, t)| on.then_some(t)).collect()
    }

    pub fn tool_list(&self) -> Vec<Value> {
        athena::tool_list(self.kind, self.settings, self.may_write())
    }

    fn keep(&self, id: &str, name: &'static str, call: Call) {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).insert(id.to_string(), (name, call));
    }

    /// The app's own name and arguments for a CLI tool that changes something.
    fn as_app_call(&self, name: &str, input: &Value) -> Result<(&'static str, Value), String> {
        if let Some(n) = athena::app_tool(name) {
            if !self.may_write() && matches!(n, "doc_edit" | "sheet_edit" | "pptx_edit") {
                return Err("this run is read-only".into());
            }
            return Ok((n, input.clone()));
        }
        let path = text(input, "file_path");
        match name {
            "WebFetch" if self.web_tools().contains(&"WebFetch") => Ok(("web_fetch", json!({"url": text(input, "url")}))),
            "Write" => Ok(("write_file", json!({"path": path, "content": text(input, "content")}))),
            "Edit" => {
                let (old, new) = (text(input, "old_string"), text(input, "new_string"));
                let all = input.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
                if !all && !old.is_empty() {
                    return Ok(("edit_file", json!({"path": path, "old": old, "new": new})));
                }
                // Replace all (or create): shown and guarded as the whole new content.
                self.prepare("read_file", &json!({"path": path})).map(drop).or_else(|e| if old.is_empty() { Ok(()) } else { Err(e) })?;
                let content = if old.is_empty() {
                    new.to_string()
                } else {
                    let base = self.settings.allowed_roots.first().map(PathBuf::from).unwrap_or_default();
                    let before = std::fs::read_to_string(base.join(path)).map_err(|e| format!("cannot read the file: {e}"))?;
                    let crlf = before.contains("\r\n") && !before.contains(old);
                    let fix = |s: &str| if crlf { s.replace("\r\n", "\n").replace('\n', "\r\n") } else { s.to_string() };
                    before.replace(&fix(old), &fix(new))
                };
                Ok(("write_file", json!({"path": path, "content": content})))
            }
            "Bash" => Ok(("run_command", json!({"command": text(input, "command")}))),
            other => Err(format!("the app does not allow the tool {other}")),
        }
    }

    /// The `preToolUse` hooks of Settings, under the app's tool names. `Some` is why the call is blocked. Reading
    /// tools of the CLI are not covered.
    pub async fn blocked_by_hook(&self, name: &str, input: &Value) -> Option<String> {
        let (app_name, app_input) = self.as_app_call(name, input).ok()?;
        let now = || crate::util::rfc3339(&(self.env.clock)());
        let runs = hooks::run_all(self.settings, self.env.audit.as_ref(), &now, self.session_id, HookEvent::PreToolUse, app_name, &app_input).await;
        runs.iter().find(|r| !r.ok).map(hooks::blocked_text)
    }

    pub fn screen(&self, id: &str, name: &str, input: &Value) -> Screen {
        // Anthropic's own search, as on the API backend without a Brave key: no card.
        if name == "WebSearch" && self.web_tools().contains(&"WebSearch") {
            return Screen::Allow;
        }
        if athena::app_tool(name).is_some() {
            return match self.as_app_call(name, input).and_then(|(n, i)| self.prepare(n, &i).map(|p| (n, p))) {
                Ok((_, p)) if p.approval.is_some() => Screen::Ask,
                Ok((n, p)) => {
                    self.keep(id, n, p.call);
                    Screen::Allow
                }
                Err(m) => Screen::Deny(m),
            };
        }
        let checked = |r: Result<Prepared, String>, ok: Screen| match r {
            Ok(_) => ok,
            Err(m) => Screen::Deny(m),
        };
        match name {
            "Read" => checked(self.prepare("read_file", &json!({"path": text(input, "file_path")})), Screen::Allow),
            "Glob" | "Grep" => {
                let pattern = if name == "Glob" { text(input, "pattern") } else { text(input, "glob") };
                if std::path::Path::new(pattern).is_absolute() || pattern.contains("..") {
                    return Screen::Deny("the file pattern must stay inside the searched folder".into());
                }
                let path = Some(text(input, "path")).filter(|p| !p.is_empty()).unwrap_or(".");
                checked(self.prepare("read_file", &json!({"path": path})), Screen::Allow)
            }
            "Edit" | "Write" if !self.may_write() => Screen::Deny("this run is read-only".into()),
            "Bash" if !self.may_run_commands() => {
                Screen::Deny("commands are not available in this run (shell off, sandbox on, or the run may not)".into())
            }
            "Bash" if input.get("run_in_background").and_then(|v| v.as_bool()).unwrap_or(false) => {
                Screen::Deny("background commands are not available here; run it in the foreground".into())
            }
            "Edit" | "Write" | "Bash" | "WebFetch" => match self.as_app_call(name, input) {
                Ok((n, i)) => checked(self.prepare(n, &i), Screen::Ask),
                Err(m) => Screen::Deny(m),
            },
            other => Screen::Deny(format!("the app does not allow the tool {other}")),
        }
    }

    /// Ask the person about a change or a command, then save the file it is about to change.
    pub async fn approve(&self, call_id: &str, name: &str, input: &Value, sink: &dyn AgentSink) -> Result<(), String> {
        let (app_name, app_input) = self.as_app_call(name, input)?;
        let prepared = self.prepare(app_name, &app_input)?;
        let key = tools::session_key(app_name, &app_input);
        let allowable = tools::session_allowable(app_name);
        let allowed = || allowable && self.env.session_allow.is_allowed(self.session_id, &key);
        let free = risk::without_asking(self.kind, self.approvals);
        if let Some(info) = prepared.approval.as_ref().filter(|_| !allowed() && !free) {
            let rx = self.approvals.register_tool(call_id, app_name);
            sink.emit(AgentEvent::Approval {
                call_id: call_id.to_string(),
                name: app_name.to_string(),
                summary: info.summary.clone(),
                detail: info.detail.clone(),
                session_allow_key: key.clone(),
                agent: None,
            });
            sink.emit(AgentEvent::Tool { call_id: call_id.to_string(), name: athena::shown(name).to_string(), phase: ToolPhase::AwaitingApproval, input: input.clone(), output: None, is_error: false, agent: None });
            sink.emit(AgentEvent::Status(RunState::AwaitingApproval));
            let decision = rx.await.unwrap_or(ApprovalDecision::Deny);
            self.approvals.forget(call_id);
            sink.emit(AgentEvent::Status(RunState::Streaming));
            match decision {
                ApprovalDecision::Deny => {
                    let mut e = crate::audit::AuditLog::entry(AuditAction::AgentDenied, crate::util::rfc3339(&(self.env.clock)()));
                    e.actor = super::record::AUDIT_ACTOR.to_string();
                    e.reason = Some(super::stream::mask_secrets(&info.summary));
                    e.message = Some(format!("{app_name} denied by the user (session {})", self.session_id));
                    let _ = self.env.audit.append(&e);
                    return Err(DENIED_TEXT.to_string());
                }
                ApprovalDecision::Session if allowable => self.env.session_allow.allow(self.session_id, &key),
                ApprovalDecision::Session | ApprovalDecision::Once => {}
            }
            risk::allowed_by_user(self.kind, self.approvals);
        }
        // An app tool runs exactly what was on the card (it refuses a file that changed since).
        if athena::app_tool(name).is_some() {
            self.keep(call_id, app_name, prepared.call);
            return Ok(());
        }
        // Checked again after the wait: the file may have changed or become a link meanwhile.
        let again = self.prepare(app_name, &app_input)?;
        if let Call::Write { path, .. } | Call::Edit { path, .. } = &again.call {
            let base = self.settings.allowed_roots.first().map(PathBuf::from).unwrap_or_default();
            let full = base.join(path);
            let canon = std::fs::canonicalize(&full).or_else(|_| {
                let dir = full.parent().ok_or(std::io::ErrorKind::NotFound)?;
                Ok::<_, std::io::Error>(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()).join(full.file_name().unwrap_or_default()))
            });
            let canon = canon.map_err(|e| format!("cannot resolve the file: {e}"))?;
            self.checkpoint.before(&canon, canon.exists()).map_err(|e| e.message)?;
            self.written.lock().unwrap_or_else(|p| p.into_inner()).push(canon);
        }
        Ok(())
    }
}

impl Gate<'_> {
    /// Run an app tool the CLI calls. Only a call that passed `screen` (and `approve`) runs, once.
    pub async fn call(&self, id: &str, name: &str, sink: &dyn AgentSink) -> (String, bool) {
        let kept = self.calls.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
        let Some((_, call)) = kept.filter(|(n, _)| *n == name) else {
            return ("the app did not approve this call".into(), true);
        };
        let env = self.tool_env();
        match &call {
            Call::Ask { question, options } => return self.ask(id, question, options, sink).await,
            Call::TodoWrite { items } => {
                if let Err(e) = self.save_todos(items) {
                    return (e, true);
                }
                sink.emit(AgentEvent::Todos { items: items.clone() });
            }
            _ => {}
        }
        // The file a write tool is about to change is saved first; when it cannot be saved the write does not happen.
        let target = tools::write_target(&env, &call).and_then(|t| t.ok());
        if let Some((canon, exists)) = &target {
            if let Err(e) = self.checkpoint.before(canon, *exists) {
                return (e.message, true);
            }
            self.written.lock().unwrap_or_else(|p| p.into_inner()).push(canon.clone());
        }
        match tools::execute(&env, call).await {
            Ok(o) => (truncate(&o.text, RESULT_CAP), o.is_error),
            Err(e) => (e.message, true),
        }
    }

    async fn ask(&self, id: &str, question: &str, options: &[String], sink: &dyn AgentSink) -> (String, bool) {
        let rx = self.approvals.answers.register(id);
        sink.emit(AgentEvent::Question { call_id: id.to_string(), question: question.to_string(), options: options.to_vec() });
        sink.emit(AgentEvent::Status(RunState::AwaitingInput));
        let answer = rx.await.ok().filter(|a| !a.trim().is_empty());
        let clipped = self.approvals.answers.take_truncated(id);
        self.approvals.answers.forget(id);
        sink.emit(AgentEvent::Status(RunState::Streaming));
        match answer {
            Some(a) if clipped => (format!("User answered: {a}\n[answer truncated]"), false),
            Some(a) => (format!("User answered: {a}"), false),
            None => ("No answer (cancelled)".into(), true),
        }
    }

    /// The chat is saved when the run ends; a list written before that needs the session to exist.
    fn save_todos(&self, items: &[TodoItem]) -> Result<(), String> {
        let store = &self.env.sessions;
        if store.get(self.session_id).map_err(|e| e.message)?.is_none() {
            store.save_with_cli(self.session_id, &self.label, "claude-code", &[], None).map_err(|e| e.message)?;
        }
        store.save_todos(self.session_id, items).map_err(|e| e.message)
    }
}

/// Note what the changed files look like now (also after a stop), for the rewind.
impl Drop for Gate<'_> {
    fn drop(&mut self) {
        for f in self.written.lock().unwrap_or_else(|p| p.into_inner()).iter() {
            self.checkpoint.after(f);
        }
    }
}
