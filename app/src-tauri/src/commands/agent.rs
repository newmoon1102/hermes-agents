//! Agent run commands: start (`agent_send`), stop and approve. The run itself lives in `crate::agent`.

use crate::agent::approval::Approvals;
use crate::agent::{run_agent, to_wire, AgentEnv, AgentEvent, AgentSink, RunHandle, RunKind, RunParams, TASK_SESSION_PREFIX};
use crate::anthropic::AnthropicConfig;
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::secrets;
use crate::state::AppState;
use crate::util::now_rfc3339;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

/// Emits the contract's `agent:*` events to the webview.
pub struct TauriSink {
    pub app: AppHandle,
    pub run_id: String,
}

impl AgentSink for TauriSink {
    fn emit(&self, ev: AgentEvent) {
        let (name, payload) = to_wire(&self.run_id, &now_rfc3339(), &ev);
        let _ = self.app.emit(name, payload);
    }
}

/// `propose_change` target in the app: the Inbox service (parse, store, audit `import`). `assign_task` goes to the
/// task commands.
pub(super) struct InboxSink(pub(super) AppHandle);

impl crate::agent::ProposalSink for InboxSink {
    fn submit(&self, source: &str, markdown: &str) -> CmdResult<usize> {
        let state = self.0.state::<AppState>();
        let doc = state.proposals().import_bytes(source, markdown.as_bytes())?;
        Ok(doc.blocks.len())
    }

    fn tasks(&self) -> Option<&dyn crate::tasks::TaskAssigner> {
        Some(self)
    }
}

pub fn model_ok(m: &str) -> bool {
    !m.is_empty() && m.len() <= 100 && m.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '@'))
}

/// Model names accepted for a run with these settings. FPT's gateway also uses names with a `/` (`vendor/model`).
pub fn model_ok_for(settings: &AppSettings, m: &str) -> bool {
    if settings.backend == Backend::Api && settings.provider == Provider::Fpt {
        model_ok(&m.replace('/', "_"))
    } else {
        model_ok(m)
    }
}

/// The model of an API run: the explicit one when given, else the default of the selected provider.
pub fn run_model(settings: &AppSettings, explicit: Option<&str>) -> CmdResult<String> {
    let default = match settings.provider {
        Provider::Anthropic => &settings.anthropic_model,
        Provider::Fpt => &settings.fpt_model,
    };
    // A Claude id saved (in a task, say) before the provider was switched is not an FPT model: use the default.
    let explicit = explicit.filter(|m| !m.trim().is_empty()).filter(|m| settings.provider == Provider::Anthropic || !m.trim().to_ascii_lowercase().starts_with("claude-"));
    let model = explicit.unwrap_or(default);
    if !model_ok_for(settings, model) {
        return Err(err(ErrorCode::EConfig, "model name is empty or has invalid characters"));
    }
    Ok(model.to_string())
}

/// Brave key for a run. Only a keychain that exists but cannot be read fails the run; an absent key or a platform
/// without a secret store means "no Brave key" (the run falls back to Anthropic's server search tool).
pub fn brave_key_for_run(web_search: bool, lookup: impl FnOnce() -> CmdResult<Option<String>>) -> CmdResult<Option<String>> {
    if !web_search {
        return Ok(None);
    }
    lookup().map_err(|e| {
        err(ErrorCode::EConfig, "Cannot read the Brave Search key from the OS keychain. Set BRAVE_API_KEY, fix the keychain, or turn off web search in Settings.")
            .with_detail(e.detail.unwrap_or(e.message))
    })
}

/// Stable marker in `CommandError.detail` for a refused working folder; the UI maps it to its own message.
pub const WORKSPACE_NOT_ALLOWED: &str = "workspace_not_allowed";

/// The run's settings with the workspace the user picked under the input box: it must be one of the allowed folders
/// (so the picker can never widen access) and becomes the only folder of the run, first for relative paths and
/// `run_command`. No pick keeps every configured folder.
pub fn settings_for_workspace(mut settings: AppSettings, workspace: Option<&str>) -> CmdResult<AppSettings> {
    let Some(w) = workspace.filter(|w| !w.trim().is_empty()) else { return Ok(settings) };
    match settings.allowed_roots.iter().find(|r| r.as_str() == w) {
        Some(r) => {
            settings.allowed_roots = vec![r.clone()];
            Ok(settings)
        }
        None => Err(err(ErrorCode::EConfig, "the chosen working folder is not one of the allowed folders in Settings").with_detail(WORKSPACE_NOT_ALLOWED)),
    }
}

/// The environment of an API run on the app's stores. `settings` are the run's own (already narrowed) settings.
pub fn api_env(app: &AppHandle, settings: AppSettings, key: String, brave_key: Option<String>) -> AgentEnv {
    let state = app.state::<AppState>();
    AgentEnv {
        cfg: AnthropicConfig::from_settings(&settings),
        key,
        agent_home: state.agent_home.clone(),
        settings,
        sessions: state.sessions.clone(),
        memory: state.memory.clone(),
        skills: state.skills.clone(),
        clock: state.clock.clone(),
        session_allow: state.session_allow.clone(),
        audit: state.audit.clone(),
        protected: state.protected_paths(),
        brave_key,
        brave_base: None,
        github_key: None,
        github_bases: None,
        proposals: Arc::new(InboxSink(app.clone())),
    }
}

/// The API key of a run: the key of the selected provider (the other provider's key is never read), or the error
/// that tells the user to add one.
pub fn api_key_for(settings: &AppSettings) -> CmdResult<String> {
    api_key_with(settings, secrets::get)
}

/// [`api_key_for`] over any key lookup (test seam).
pub fn api_key_with(settings: &AppSettings, lookup: impl FnOnce(SecretSlotName) -> Option<String>) -> CmdResult<String> {
    let (slot, missing) = match settings.provider {
        Provider::Anthropic => (SecretSlotName::AnthropicKey, "No Anthropic API key. Add one in Settings or set ANTHROPIC_API_KEY."),
        Provider::Fpt => {
            // A settings file edited by hand skips the check on save; the key must not go to a plain http address.
            crate::settings::validate_fpt_base(&settings.fpt_base_url)?;
            (SecretSlotName::FptKey, "No FPT Smart Cloud API key. Add one in Settings or set FPT_API_KEY.")
        }
    };
    lookup(slot).ok_or_else(|| err(ErrorCode::EConfig, missing))
}

/// Whether a live run (chat or task) uses `session_id`.
pub fn session_busy(runs: &HashMap<String, RunHandle>, session_id: &str) -> bool {
    runs.values().any(|r| r.session_id == session_id && !r.task.inner().is_finished())
}

/// Abort a registered run: its HTTP stream closes, any child shell is killed (kill_on_drop) and pending approvals
/// are dropped. Aborted first, so a call waiting for approval cannot go on as "denied by the user". False when the
/// run is not registered (any more).
pub fn stop_run(runs: &Mutex<HashMap<String, RunHandle>>, run_id: &str) -> bool {
    let Some(h) = runs.lock().unwrap_or_else(|p| p.into_inner()).remove(run_id) else { return false };
    h.task.abort();
    h.approvals.clear();
    h.sink.emit(AgentEvent::Status(RunState::Stopped));
    true
}

/// Shared by `agent_send` and (T5) the scheduler: validate, resolve the key, register the run, start it.
pub fn start_run(app: &AppHandle, kind: RunKind, req: AgentSendRequest) -> CmdResult<AgentStarted> {
    let state = app.state::<AppState>();
    if req.text.trim().is_empty() {
        return Err(err(ErrorCode::EConfig, "message is empty"));
    }
    let settings = state.settings();
    let settings = if kind == RunKind::Interactive { settings_for_workspace(settings, req.workspace.as_deref())? } else { settings };
    if settings.backend == Backend::ClaudeCode {
        return start_cli_run(app, kind, req, settings);
    }
    // A bad file is refused here, before any session or run exists. FPT has no image or PDF input.
    if settings.provider == Provider::Fpt && crate::agent::attachments::has_media(&req.attachments)? {
        return Err(err(ErrorCode::EInvalidState, "FPT Smart Cloud does not take images or PDFs; attach text files instead"));
    }
    crate::agent::attachments::validate(&req.attachments)?;
    let key = api_key_for(&settings)?;
    let model = run_model(&settings, req.model.as_deref())?;
    // Validate the invoked skill before any session or run exists; an empty field means "no skill".
    let invoked_skill = match req.skill.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) if kind == RunKind::Interactive => {
            crate::agent::check_invoked_skill(state.skills.as_ref(), name)?;
            Some(name.to_string())
        }
        _ => None,
    };
    let session_id = match &req.session_id {
        Some(s) => {
            crate::agent::validate_session_id(s)?;
            s.clone()
        }
        None => uuid::Uuid::new_v4().to_string(),
    };
    let run_id = uuid::Uuid::new_v4().to_string();
    {
        let runs = state.runs.lock().unwrap_or_else(|p| p.into_inner());
        if session_busy(&runs, &session_id) {
            return Err(err(ErrorCode::EBusy, "this session already has a run in progress"));
        }
    }
    let settings_web_search = settings.web_search_enabled && kind == RunKind::Interactive;
    // An unreadable keychain must not silently switch from Brave (approval) to Anthropic's search (none):
    // the run does not start and the message says what to fix.
    let brave_key = brave_key_for_run(settings_web_search, || secrets::get_checked(SecretSlotName::BraveKey))?;
    // The GitHub token is read only for an interactive run that has the GitHub tools on; a missing or unreadable
    // token is reported by the tool when it is used, not here.
    let github_key = (settings.github_mcp_enabled && kind == RunKind::Interactive).then(|| secrets::get(SecretSlotName::GithubKey)).flatten();
    let mut env = api_env(app, settings, key, brave_key);
    env.github_key = github_key;
    let params = RunParams { attachments: req.attachments, run_id: run_id.clone(), session_id: session_id.clone(), kind, text: req.text, model, invoked_skill };
    let sink: Arc<dyn AgentSink> = Arc::new(TauriSink { app: app.clone(), run_id: run_id.clone() });
    let approvals = Arc::new(Approvals::new());

    // Start gate: the task waits until its handle is registered, so it can never finish (and try to
    // unregister itself) before it is in the registry.
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();
    let task = {
        let (app2, sink2, approvals2, run_id2) = (app.clone(), sink.clone(), approvals.clone(), run_id.clone());
        tauri::async_runtime::spawn(async move {
            let _ = gate_rx.await;
            let _ = run_agent(&env, &params, sink2.as_ref(), approvals2.as_ref()).await;
            let st = app2.state::<AppState>();
            st.runs.lock().unwrap_or_else(|p| p.into_inner()).remove(&run_id2);
        })
    };
    state
        .runs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(run_id.clone(), RunHandle { task, session_id: session_id.clone(), approvals, sink });
    let _ = gate_tx.send(());
    Ok(AgentStarted { run_id, session_id })
}

/// Claude Code CLI path: no API key, no approvals registry use; same run registry and `agent:*` events.
fn start_cli_run(app: &AppHandle, kind: RunKind, req: AgentSendRequest, settings: AppSettings) -> CmdResult<AgentStarted> {
    use crate::cli::{run_cli_message, CliEnv, CliMessage};
    let state = app.state::<AppState>();
    // The CLI picks its own default model; only an explicit request model is forwarded.
    let model = req.model.clone().filter(|m| !m.trim().is_empty());
    if model.as_deref().is_some_and(|m| !model_ok(m)) {
        return Err(err(ErrorCode::EConfig, "model name is empty or has invalid characters"));
    }
    let effort = req.effort.clone().filter(|e| !e.is_empty());
    if effort.as_deref().is_some_and(|e| !crate::model::EFFORTS.contains(&e)) {
        return Err(err(ErrorCode::EConfig, "unknown effort level"));
    }
    // A bad file is refused here, before any session or run exists.
    crate::agent::attachments::validate(&req.attachments)?;
    let attachments = req.attachments.clone();
    let session_id = match &req.session_id {
        Some(s) => {
            crate::agent::validate_session_id(s)?;
            s.clone()
        }
        None => uuid::Uuid::new_v4().to_string(),
    };
    let run_id = uuid::Uuid::new_v4().to_string();
    {
        let runs = state.runs.lock().unwrap_or_else(|p| p.into_inner());
        if session_busy(&runs, &session_id) {
            return Err(err(ErrorCode::EBusy, "this session already has a run in progress"));
        }
    }
    let sink: Arc<dyn AgentSink> = Arc::new(TauriSink { app: app.clone(), run_id: run_id.clone() });
    let approvals = Arc::new(Approvals::new());
    let skill = req.skill.clone().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && kind == RunKind::Interactive);
    if let Some(name) = &skill {
        crate::agent::check_invoked_skill(state.skills.as_ref(), name)?;
    }
    let text = req.text;
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();
    let task = {
        let (app2, sink2, run_id2, session2, approvals2) = (app.clone(), sink.clone(), run_id.clone(), session_id.clone(), approvals.clone());
        tauri::async_runtime::spawn(async move {
            let _ = gate_rx.await;
            let st = app2.state::<AppState>();
            let env = CliEnv { proposals: Arc::new(InboxSink(app2.clone())), on_limit: Some(crate::commands::tasks::limit_notice(app2.clone())), ..CliEnv::of(&st) };
            let message = CliMessage { text: &text, skill: skill.as_deref(), attachments: &attachments, model: model.as_deref(), effort: effort.as_deref() };
            let _ = run_cli_message(&env, &settings, kind, &session2, message, sink2.as_ref(), &approvals2).await;
            st.runs.lock().unwrap_or_else(|p| p.into_inner()).remove(&run_id2);
        })
    };
    state
        .runs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(run_id.clone(), RunHandle { task, session_id: session_id.clone(), approvals, sink });
    let _ = gate_tx.send(());
    Ok(AgentStarted { run_id, session_id })
}

#[tauri::command]
pub async fn agent_send(app: AppHandle, req: AgentSendRequest) -> Result<AgentStarted, CommandError> {
    start_run(&app, RunKind::Interactive, req)
}

/// Stop a run (see [`stop_run`]). The live run of a task is stopped as that task, so its record becomes `stopped`.
#[tauri::command]
pub async fn agent_stop(state: State<'_, AppState>, run_id: String) -> Result<bool, CommandError> {
    stop_any_run(&state, &run_id)
}

pub fn stop_any_run(state: &AppState, run_id: &str) -> CmdResult<bool> {
    let session = state.runs.lock().unwrap_or_else(|p| p.into_inner()).get(run_id).map(|h| h.session_id.clone());
    if let Some(id) = session.as_deref().and_then(|s| s.strip_prefix(TASK_SESSION_PREFIX)) {
        // A chat that continues a finished task uses the same session but is not the task's run.
        if state.tasks.get(id).is_ok_and(|t| t.status.is_active() && t.run_id.as_deref() == Some(run_id)) {
            return match super::tasks::stop_task(state, id) {
                Ok(_) => Ok(true),
                Err(e) if e.code == ErrorCode::EInvalidState => Ok(false), // it ended by itself in the meantime
                Err(e) => Err(e),
            };
        }
    }
    Ok(stop_run(&state.runs, run_id))
}

#[tauri::command]
pub async fn agent_approve(state: State<'_, AppState>, run_id: String, call_id: String, decision: ApprovalDecision) -> Result<bool, CommandError> {
    let approvals = state.runs.lock().unwrap_or_else(|p| p.into_inner()).get(&run_id).map(|h| h.approvals.clone());
    Ok(approvals.map(|a| a.resolve(&call_id, decision)).unwrap_or(false))
}

/// Deliver the user's answer to a pending `ask_user` question of a run (clipped to 4000 characters).
/// False when the run or the question no longer exists.
#[tauri::command]
pub async fn agent_answer(state: State<'_, AppState>, run_id: String, call_id: String, answer: String) -> Result<bool, CommandError> {
    let approvals = state.runs.lock().unwrap_or_else(|p| p.into_inner()).get(&run_id).map(|h| h.approvals.clone());
    Ok(approvals.map(|a| a.answers.answer(&call_id, &answer)).unwrap_or(false))
}

/// The checkpoints of a chat session (what each agent run changed), newest first.
#[tauri::command]
pub async fn checkpoint_list(state: State<'_, AppState>, session_id: String) -> Result<Vec<CheckpointView>, CommandError> {
    crate::agent::validate_session_id(&session_id)?;
    Ok(crate::agent::checkpoint::list(&state.agent_home, &session_id))
}

/// Put the files of one checkpoint back (see `agent::checkpoint`). Refused while the session has a run in progress.
#[tauri::command]
pub async fn checkpoint_rewind(state: State<'_, AppState>, session_id: String, checkpoint_id: String) -> Result<RewindResult, CommandError> {
    crate::agent::validate_session_id(&session_id)?;
    let busy = state.runs.lock().unwrap_or_else(|p| p.into_inner()).values().any(|h| h.session_id == session_id);
    if busy {
        return Err(err(ErrorCode::EInvalidState, "the session has a run in progress; stop it or wait before going back"));
    }
    let roots: Vec<std::path::PathBuf> = state.settings().allowed_roots.iter().map(std::path::PathBuf::from).collect();
    let protected = state.protected_paths();
    let ctx = crate::agent::checkpoint::RewindCtx { agent_home: &state.agent_home, roots: &roots, protected: &protected, clock: &state.clock, audit: &state.audit };
    crate::agent::checkpoint::rewind(&ctx, &session_id, &checkpoint_id)
}

#[cfg(test)]
mod workspace_tests {
    use super::*;

    fn s(roots: &[&str]) -> AppSettings {
        let mut st = crate::settings::default_settings();
        st.allowed_roots = roots.iter().map(|r| r.to_string()).collect();
        st
    }

    #[test]
    fn no_pick_keeps_every_folder_and_a_pick_narrows_the_run_to_it() {
        assert_eq!(settings_for_workspace(s(&["/a", "/b"]), None).unwrap().allowed_roots, ["/a", "/b"]);
        assert_eq!(settings_for_workspace(s(&["/a", "/b"]), Some("  ")).unwrap().allowed_roots, ["/a", "/b"]);
        assert_eq!(settings_for_workspace(s(&["/a", "/b"]), Some("/b")).unwrap().allowed_roots, ["/b"]);
    }

    #[test]
    fn a_folder_that_is_not_allowed_is_refused_so_the_picker_cannot_widen_access() {
        assert!(settings_for_workspace(s(&["/a"]), Some("/etc")).is_err());
        assert!(settings_for_workspace(s(&[]), Some("/a")).is_err());
        assert!(settings_for_workspace(s(&["/a"]), Some("/a/sub")).is_err(), "only an exact allowed folder");
        let e = settings_for_workspace(s(&["/a"]), Some("/etc")).unwrap_err();
        assert_eq!(e.detail.as_deref(), Some(WORKSPACE_NOT_ALLOWED));
        assert!(settings_for_workspace(s(&[" /a "]), Some(" /a ")).is_ok(), "compared as stored, not trimmed");
    }
}
