//! Background task commands. The `*_task` functions hold the logic over `AppState`, so tests need no Tauri.

use super::agent::{anthropic_key, api_env, session_busy, TauriSink};
use crate::agent::{AgentEnv, AgentSink};
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::state::AppState;
use crate::tasks::{
    validate_input, NotifyPermission, TaskHost, TaskInput, TaskNotifyCheck, TaskRecord, TaskRunner, TaskStatus, TaskUpdate, SOURCE_USER, STOP_USER,
};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

/// Stable marker in `CommandError.detail`: tasks need the API backend.
pub const TASK_BACKEND_CLI: &str = "task_backend_cli";

/// What the task runner needs from the app.
struct AppTaskHost(AppHandle);

impl TaskHost for AppTaskHost {
    fn settings(&self) -> AppSettings {
        self.0.state::<AppState>().settings()
    }

    fn env(&self, settings: AppSettings) -> CmdResult<AgentEnv> {
        Ok(api_env(&self.0, settings, anthropic_key()?, None))
    }

    fn sink(&self, run_id: &str) -> Arc<dyn AgentSink> {
        Arc::new(TauriSink { app: self.0.clone(), run_id: run_id.to_string() })
    }

    fn updated(&self, update: &TaskUpdate) {
        let _ = self.0.emit("task:update", update);
    }
}

/// Startup: from here on submitted tasks run in the background.
pub fn install_runner(app: &AppHandle) {
    let state = app.state::<AppState>();
    let runner = TaskRunner::new(state.tasks.clone(), state.runs.clone(), Arc::new(AppTaskHost(app.clone())));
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
/// been removed from the allowed ones, or the skill may be gone, since it was saved.
pub fn submit_task(state: &AppState, id: &str) -> CmdResult<TaskRecord> {
    let settings = state.settings();
    if settings.backend == Backend::ClaudeCode {
        return Err(err(ErrorCode::EConfig, "tasks need the Anthropic API backend; change it in Settings").with_detail(TASK_BACKEND_CLI));
    }
    let t = state.tasks.get(id)?;
    if session_busy(&state.runs.lock().unwrap_or_else(|p| p.into_inner()), &t.session_id) {
        return Err(err(ErrorCode::EBusy, "this task's session already has a run in progress"));
    }
    let input = TaskInput {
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

#[tauri::command]
pub async fn task_archive(state: State<'_, AppState>, id: String) -> Result<TaskRecord, CommandError> {
    archive_task(&state, &id)
}

/// Whether the OS lets the app show notifications. `unknown`: the app has no notification support to ask.
#[tauri::command]
pub async fn task_notify_check() -> Result<TaskNotifyCheck, CommandError> {
    Ok(TaskNotifyCheck { permission: NotifyPermission::Unknown })
}
