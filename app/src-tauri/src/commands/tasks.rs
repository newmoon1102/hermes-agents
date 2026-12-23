//! Background task commands. The `*_task` functions hold the logic over `AppState`, so tests need no Tauri.

use crate::error::{err, CmdResult};
use crate::model::*;
use crate::state::AppState;
use crate::tasks::{validate_input, NotifyPermission, TaskInput, TaskNotifyCheck, TaskRecord, TaskStatus, SOURCE_USER, STOP_USER};
use tauri::State;

/// Stable marker in `CommandError.detail`: tasks need the API backend.
pub const TASK_BACKEND_CLI: &str = "task_backend_cli";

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
    state.tasks.save_draft(&input, SOURCE_USER, &state.settings(), state.skills.as_ref())
}

/// Queue a draft or a finished task. The record is checked again against the current settings: the folder may have
/// been removed from the allowed ones, or the skill may be gone, since it was saved.
pub fn submit_task(state: &AppState, id: &str) -> CmdResult<TaskRecord> {
    let settings = state.settings();
    if settings.backend == Backend::ClaudeCode {
        return Err(err(ErrorCode::EConfig, "tasks need the Anthropic API backend; change it in Settings").with_detail(TASK_BACKEND_CLI));
    }
    let t = state.tasks.get(id)?;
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
    state.tasks.transition(id, TaskStatus::Stopped, |t| t.stop_reason = Some(STOP_USER.into()))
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

#[tauri::command]
pub async fn task_archive(state: State<'_, AppState>, id: String) -> Result<TaskRecord, CommandError> {
    state.tasks.archive(&id)
}

/// Whether the OS lets the app show notifications. `unknown`: the app has no notification support to ask.
#[tauri::command]
pub async fn task_notify_check() -> Result<TaskNotifyCheck, CommandError> {
    Ok(TaskNotifyCheck { permission: NotifyPermission::Unknown })
}
