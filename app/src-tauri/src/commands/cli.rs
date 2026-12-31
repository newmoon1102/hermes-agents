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

/// Sign in to Claude Code in the browser. Returns when the CLI is done; one at a time.
#[tauri::command]
pub async fn cli_login(state: State<'_, AppState>) -> Result<(), CommandError> {
    let cancel = {
        let mut slot = state.cli_login.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_some() {
            return Err(CommandError::new(ErrorCode::EBusy, "a sign-in is already waiting"));
        }
        let n = std::sync::Arc::new(tokio::sync::Notify::new());
        *slot = Some(n.clone());
        n
    };
    let result = crate::cli::login::sign_in(&state.settings(), &cancel).await;
    *state.cli_login.lock().unwrap_or_else(|p| p.into_inner()) = None;
    result
}

/// Stop a sign-in that is waiting for the browser.
#[tauri::command]
pub async fn cli_login_cancel(state: State<'_, AppState>) -> Result<(), CommandError> {
    if let Some(n) = state.cli_login.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        n.notify_one();
    }
    Ok(())
}
