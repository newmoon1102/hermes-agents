use crate::error::err;
use crate::hermes::client::HermesConfig;
use crate::hermes::runs::{self, TaskSink};
use crate::model::*;
use crate::secrets;
use crate::state::AppState;
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};

struct TauriTaskSink {
    app: AppHandle,
    run_id: String,
}

impl TaskSink for TauriTaskSink {
    fn emit(&self, ev: TaskEventPayload) {
        let _ = self.app.emit("task:event", ev);
    }
    fn end(&self, error: Option<CommandError>) {
        let _ = self.app.emit("task:end", TaskEndPayload { run_id: self.run_id.clone(), error });
    }
}

fn hermes_only(state: &AppState) -> Result<(HermesConfig, Option<String>), CommandError> {
    let s = state.settings();
    if s.chat_provider == ChatProvider::Anthropic {
        return Err(err(ErrorCode::EConfig, "Tasks run on Hermes; set chat provider to Hermes in Settings"));
    }
    Ok((HermesConfig::api_from_settings(&s)?, secrets::get(SecretSlotName::ApiKey)))
}

#[tauri::command]
pub async fn task_start(app: AppHandle, state: State<'_, AppState>, input: String, model: Option<String>) -> Result<TaskStarted, CommandError> {
    let (cfg, key) = hermes_only(&state)?;
    let model = model.or(state.settings().model);
    let started = runs::start_run(&cfg, key.as_deref(), &input, model.as_deref()).await?;
    let run_id = started.run_id.clone();
    tauri::async_runtime::spawn(async move {
        let sink = TauriTaskSink { app, run_id: run_id.clone() };
        runs::follow_run(&cfg, key.as_deref(), &run_id, &sink).await;
    });
    Ok(started)
}

#[tauri::command]
pub async fn task_status(state: State<'_, AppState>, run_id: String) -> Result<Value, CommandError> {
    let (cfg, key) = hermes_only(&state)?;
    runs::run_status(&cfg, key.as_deref(), &run_id).await
}

#[tauri::command]
pub async fn task_stop(state: State<'_, AppState>, run_id: String) -> Result<Value, CommandError> {
    let (cfg, key) = hermes_only(&state)?;
    runs::stop_run(&cfg, key.as_deref(), &run_id).await
}

#[tauri::command]
pub async fn task_approve(state: State<'_, AppState>, run_id: String, choice: String, request_id: Option<String>) -> Result<Value, CommandError> {
    let (cfg, key) = hermes_only(&state)?;
    runs::approve_run(&cfg, key.as_deref(), &run_id, &choice, request_id.as_deref()).await
}
