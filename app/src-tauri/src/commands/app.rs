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

/// Disk use of the folders under the agent's data folder: the document and code caches, checkpoints, chats and tasks.
#[tauri::command]
pub async fn storage_info(app: AppHandle) -> Result<Vec<StorageArea>, CommandError> {
    let home = app.state::<AppState>().agent_home.clone();
    tokio::task::spawn_blocking(move || {
        ["doc_cache", "code_cache", "checkpoints", "sessions", "tasks"]
            .iter()
            .map(|k| {
                let p = home.join(k);
                let (files, bytes, truncated) = crate::store::usage::dir_usage(&p);
                StorageArea { key: k.to_string(), path: display_path(&p), files, bytes, truncated }
            })
            .collect()
    })
    .await
    .map_err(|e| CommandError::new(ErrorCode::EIo, format!("storage scan failed: {e}")))
}
