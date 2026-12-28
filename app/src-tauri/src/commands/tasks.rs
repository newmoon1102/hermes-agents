//! Background task commands. The `*_task` functions hold the logic over `AppState`, so tests need no Tauri.

use super::agent::{api_env, api_key_for, session_busy, InboxSink, TauriSink};
use crate::agent::{AgentEnv, AgentSink};
use crate::cli::CliEnv;
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::state::AppState;
use crate::tasks::assign::{is_open, MAX_ASSIGN, MAX_OPEN_PER_CHAT};
use crate::tasks::{
    notify, validate_input, AssignedTask, Notifier, TaskAssigner, TaskHost, TaskInput, TaskNotifier, TaskNotifyCheck, TaskRecord, TaskRunner, TaskStatus, TaskUpdate, SOURCE_USER, STOP_USER,
};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_notification::NotificationExt;

/// What the task runner needs from the app.
struct AppTaskHost(AppHandle, TaskNotifier);

impl TaskHost for AppTaskHost {
    fn settings(&self) -> AppSettings {
        self.0.state::<AppState>().settings()
    }

    fn quota_wait(&self) -> Option<std::time::Duration> {
        let st = self.0.state::<AppState>();
        if st.settings().backend != Backend::ClaudeCode {
            return None;
        }
        let now = (st.clock)().timestamp();
        crate::cli::quota::blocked_until(&st.agent_home, &st.clock).map(|at| std::time::Duration::from_secs((at - now).max(0) as u64 + 30))
    }

    fn env(&self, settings: AppSettings) -> CmdResult<AgentEnv> {
        let key = api_key_for(&settings)?;
        Ok(api_env(&self.0, settings, key, None))
    }

    fn cli_env(&self) -> CmdResult<CliEnv> {
        let st = self.0.state::<AppState>();
        Ok(CliEnv { proposals: Arc::new(InboxSink(self.0.clone())), on_limit: Some(limit_notice(self.0.clone())), ..CliEnv::of(&st) })
    }

    fn sink(&self, run_id: &str) -> Arc<dyn AgentSink> {
        Arc::new(TauriSink { app: self.0.clone(), run_id: run_id.to_string() })
    }

    fn updated(&self, update: &TaskUpdate) {
        let _ = self.0.emit("task:update", update);
    }

    fn branch_started(&self, t: &TaskRecord, branch: &str, outcome: Result<(), &CommandError>) {
        let st = self.0.state::<AppState>();
        let mut e = crate::audit::AuditLog::entry(AuditAction::AgentGit, crate::util::rfc3339(&(st.clock)()));
        e.reason = Some(format!("task branch {branch} in {}", crate::fs_guard::display_path(std::path::Path::new(&t.workspace))));
        e.source_path = Some(format!("task:{}", t.id));
        match outcome {
            Ok(()) => e.message = Some("created the branch for the task's first run and switched to it".to_string()),
            Err(er) => {
                e.result = AuditResult::Error;
                e.error_code = Some(er.code);
                e.message = Some(format!("failed: {}", er.message));
            }
        }
        let _ = st.audit.append(&e);
    }

    fn worktree_started(&self, t: &TaskRecord, branch: &str, path: &str, outcome: Result<(), &CommandError>) {
        let st = self.0.state::<AppState>();
        let mut e = crate::audit::AuditLog::entry(AuditAction::AgentGit, crate::util::rfc3339(&(st.clock)()));
        e.reason = Some(format!("task worktree {} on branch {branch}", crate::fs_guard::display_path(std::path::Path::new(path))));
        e.source_path = Some(format!("task:{}", t.id));
        match outcome {
            Ok(()) => e.message = Some("created a worktree and a new branch for the task's first run; the user's own folder is unchanged".to_string()),
            Err(er) => {
                e.result = AuditResult::Error;
                e.error_code = Some(er.code);
                e.message = Some(format!("failed: {}", er.message));
            }
        }
        let _ = st.audit.append(&e);
    }

    fn status_changed(&self, t: &TaskRecord) {
        // Off the run: asking the window for its focus waits for the main thread.
        let (notifier, t) = (self.1.clone(), t.clone());
        tauri::async_runtime::spawn_blocking(move || notifier.changed(&t));
    }
}

/// OS notifications through the notification plugin. The app's name is the title.
struct OsNotifier(AppHandle);

impl Notifier for OsNotifier {
    fn enabled(&self) -> bool {
        self.0.state::<AppState>().settings().notify_tasks
    }

    fn window_focused(&self) -> bool {
        self.0.get_webview_window("main").is_some_and(|w| w.is_focused().unwrap_or(false))
    }

    fn show(&self, body: &str) {
        let _ = self.0.notification().builder().body(body).show();
    }
}

/// An OS notification that the plan quota ran out, under the same rules as the task ones.
pub fn limit_notice(app: AppHandle) -> Arc<dyn Fn(i64) + Send + Sync> {
    Arc::new(move |at| {
        let os = OsNotifier(app.clone());
        if os.enabled() && !os.window_focused() {
            let when = chrono::DateTime::from_timestamp(at, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M %d/%m").to_string());
            os.show(&format!("Đã hết hạn mức gói Claude. Dùng lại được lúc {}.", when.unwrap_or_default()));
        }
    })
}

/// Startup: from here on submitted tasks run in the background.
pub fn install_runner(app: &AppHandle) {
    let state = app.state::<AppState>();
    let notifier = TaskNotifier::new(state.tasks.clone(), Arc::new(OsNotifier(app.clone())));
    let runner = TaskRunner::new(state.tasks.clone(), state.runs.clone(), Arc::new(AppTaskHost(app.clone(), notifier)));
    let _ = state.task_control.set(Arc::new(runner));
}

/// Tell the UI about a change made by a command.
fn changed(state: &AppState, t: &TaskRecord) {
    if let Some(c) = state.task_control.get() {
        c.changed(t);
    }
}

#[tauri::command]
pub async fn task_list(state: State<'_, AppState>, include_archived: Option<bool>) -> Result<Vec<TaskRecord>, CommandError> {
    state.tasks.list(include_archived.unwrap_or(false))
}

#[tauri::command]
pub async fn task_get(state: State<'_, AppState>, id: String) -> Result<TaskRecord, CommandError> {
    state.tasks.get(&id)
}

#[tauri::command]
pub async fn task_save(state: State<'_, AppState>, input: TaskInput) -> Result<TaskRecord, CommandError> {
    let t = state.tasks.save_draft(&input, SOURCE_USER, &state.settings(), state.skills.as_ref())?;
    changed(&state, &t);
    Ok(t)
}

/// Queue a draft or a finished task. The record is checked again against the current settings: the folder may have
/// been removed from the allowed ones, the skill may be gone, or the backend may have changed since it was saved.
pub fn submit_task(state: &AppState, id: &str) -> CmdResult<TaskRecord> {
    let settings = state.settings();
    let t = state.tasks.get(id)?;
    if session_busy(&state.runs.lock().unwrap_or_else(|p| p.into_inner()), &t.session_id) {
        return Err(err(ErrorCode::EBusy, "this task's session already has a run in progress"));
    }
    let input = TaskInput {
        branch_mode: Default::default(),
        id: Some(t.id),
        title: t.title,
        request: t.request,
        done_when: t.done_when,
        workspace: t.workspace,
        model: t.model,
        skill: t.skill,
        permission: t.permission,
        limits: Some(t.limits),
    };
    validate_input(&input, &settings, state.skills.as_ref())?;
    let t = state.tasks.transition(id, TaskStatus::Queued, |_| {})?;
    changed(state, &t);
    if let Some(c) = state.task_control.get() {
        c.queued(id);
    }
    Ok(t)
}

#[tauri::command]
pub async fn task_submit(state: State<'_, AppState>, id: String) -> Result<TaskRecord, CommandError> {
    submit_task(&state, &id)
}

/// Stop a queued, running or waiting task (`EInvalidState` for any other).
pub fn stop_task(state: &AppState, id: &str) -> CmdResult<TaskRecord> {
    if state.tasks.get(id)?.status.is_active() {
        if let Some(c) = state.task_control.get() {
            c.abort(id);
        }
    }
    let t = state.tasks.transition(id, TaskStatus::Stopped, |t| t.stop_reason = Some(STOP_USER.into()))?;
    changed(state, &t);
    Ok(t)
}

#[tauri::command]
pub async fn task_stop(state: State<'_, AppState>, id: String) -> Result<TaskRecord, CommandError> {
    stop_task(&state, &id)
}

/// Stop every active task and return how many were stopped. Queued tasks go first, so a slot freed by a stopped run
/// is not given to one of them. Every task is tried; the first real failure is then returned.
pub fn stop_all_tasks(state: &AppState) -> CmdResult<u32> {
    let mut active = state.tasks.list(true)?;
    active.retain(|t| t.status.is_active());
    active.sort_by_key(|t| t.status != TaskStatus::Queued);
    let mut n = 0;
    let mut first_error = None;
    for t in active {
        match stop_task(state, &t.id) {
            Ok(_) => n += 1,
            Err(e) if e.code == ErrorCode::EInvalidState => {} // it ended by itself in the meantime
            Err(e) => first_error = first_error.or(Some(e)),
        }
    }
    first_error.map_or(Ok(n), Err)
}

#[tauri::command]
pub async fn task_stop_all(state: State<'_, AppState>) -> Result<u32, CommandError> {
    stop_all_tasks(&state)
}

pub fn archive_task(state: &AppState, id: &str) -> CmdResult<TaskRecord> {
    let t = state.tasks.archive(id)?;
    changed(state, &t);
    Ok(t)
}

/// Branch, changed files and recent commits of a task's working folder (read-only git). A folder that is no
/// longer one of the allowed folders is refused; a folder that is not a repository, or no git, is an answer.
pub async fn git_overview_of_task(state: &AppState, id: &str) -> CmdResult<crate::agent::git::GitOverview> {
    let t = state.tasks.get(id)?;
    let settings = super::agent::settings_for_workspace(state.settings(), Some(&t.workspace))?;
    let roots: Vec<std::path::PathBuf> = settings.allowed_roots.iter().map(std::path::PathBuf::from).collect();
    let dir = crate::fs_guard::guard_read(std::path::Path::new(&t.workspace), &roots)?;
    // A task with a worktree shows what happens there. It lies inside the (allowed) working folder.
    let dir = match &t.worktree {
        Some(w) => crate::fs_guard::guard_read(std::path::Path::new(w), std::slice::from_ref(&dir)).unwrap_or(dir),
        None => dir,
    };
    crate::agent::git::overview(&dir).await
}

#[tauri::command]
pub async fn task_git(state: State<'_, AppState>, id: String) -> Result<crate::agent::git::GitOverview, CommandError> {
    git_overview_of_task(&state, &id).await
}

#[tauri::command]
pub async fn task_archive(state: State<'_, AppState>, id: String) -> Result<TaskRecord, CommandError> {
    archive_task(&state, &id)
}

/// Whether `assign_tasks` would accept these tasks now, by the current settings (a chat run has its own copy).
pub fn check_assign(state: &AppState, source: &str, tasks: &[TaskInput]) -> CmdResult<()> {
    let settings = state.settings();
    if tasks.is_empty() || tasks.len() > MAX_ASSIGN {
        return Err(err(ErrorCode::ELimit, format!("assign 1 to {MAX_ASSIGN} tasks at a time")));
    }
    let open = state.tasks.list(false)?.iter().filter(|t| t.source == source && is_open(t)).count();
    if open + tasks.len() > MAX_OPEN_PER_CHAT {
        return Err(err(
            ErrorCode::ELimit,
            format!("this chat already has {open} open task(s); at most {MAX_OPEN_PER_CHAT} may be open at once. Nothing was created."),
        ));
    }
    tasks.iter().try_for_each(|t| validate_input(t, &settings, state.skills.as_ref()).map(|_| ()))
}

/// Create and queue the tasks the user approved on an `assign_task` card.
pub fn assign_tasks(state: &AppState, source: &str, tasks: &[TaskInput]) -> CmdResult<Vec<AssignedTask>> {
    check_assign(state, source, tasks)?;
    let settings = state.settings();
    let mut drafts = Vec::with_capacity(tasks.len());
    for t in tasks {
        match state.tasks.save_draft(t, source, &settings, state.skills.as_ref()) {
            Ok(d) => drafts.push(d),
            Err(e) => {
                // All or nothing: put away the ones already written (records are never deleted).
                for d in &drafts {
                    let _ = archive_task(state, &d.id);
                }
                return Err(e);
            }
        }
    }
    Ok(drafts
        .into_iter()
        .map(|d| match submit_task(state, &d.id) {
            Ok(task) => AssignedTask { task, not_started: None },
            Err(e) => {
                changed(state, &d);
                AssignedTask { task: d, not_started: Some(e.message) }
            }
        })
        .collect())
}

impl TaskAssigner for InboxSink {
    fn check(&self, source: &str, tasks: &[TaskInput]) -> CmdResult<()> {
        check_assign(&self.0.state::<AppState>(), source, tasks)
    }

    fn assign(&self, source: &str, tasks: &[TaskInput]) -> CmdResult<Vec<AssignedTask>> {
        assign_tasks(&self.0.state::<AppState>(), source, tasks)
    }
}

/// Whether the OS lets the app show notifications. Asks for the permission when it is still open and the setting is
/// on. `unknown`: the OS gave no answer.
#[tauri::command]
pub async fn task_notify_check(app: AppHandle, state: State<'_, AppState>) -> Result<TaskNotifyCheck, CommandError> {
    let n = app.notification();
    let permission = notify::permission(state.settings().notify_tasks, n.permission_state().ok(), || n.request_permission().ok());
    Ok(TaskNotifyCheck { permission })
}
