use crate::model::*;
use crate::state::AppState;
use tauri::State;

/// Find the Claude Code CLI and report its version. Never runs a model request.
#[tauri::command]
pub async fn cli_check(state: State<'_, AppState>) -> Result<CliCheck, CommandError> {
    Ok(crate::cli::check(&state.settings()).await)
}

/// The plan quota as the CLI last reported it; `None` before the first CLI run.
#[tauri::command]
pub async fn cli_quota(state: State<'_, AppState>) -> Result<Option<crate::cli::quota::CliQuota>, CommandError> {
    Ok(crate::cli::quota::load(&state.agent_home))
}
