use crate::model::*;
use crate::state::AppState;
use tauri::State;

/// Find the Claude Code CLI and report its version. Never runs a model request.
#[tauri::command]
pub async fn cli_check(state: State<'_, AppState>) -> Result<CliCheck, CommandError> {
    Ok(crate::cli::check(&state.settings()).await)
}
