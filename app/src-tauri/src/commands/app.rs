use crate::fs_guard::display_path;
use crate::model::*;
use crate::state::AppState;
use tauri::{AppHandle, Manager};

#[tauri::command]
pub async fn app_info(app: AppHandle) -> Result<AppInfo, CommandError> {
    let state = app.state::<AppState>();
    let proposals = state.proposals();
    Ok(AppInfo {
        version: app.package_info().version.to_string(),
        config_dir: display_path(&state.config_dir),
        data_dir: display_path(&state.data_dir),
        agent_home: display_path(&state.agent_home),
        audit_path: display_path(state.audit.path()),
        inbox_path: display_path(&proposals.inbox.path()),
    })
}
