use crate::audit::AuditLog;
use crate::model::*;
use crate::settings;
use crate::state::AppState;
use tauri::State;

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> Result<AppSettings, CommandError> {
    Ok(state.settings())
}

#[tauri::command]
pub async fn settings_save(state: State<'_, AppState>, settings: AppSettings) -> Result<AppSettings, CommandError> {
    save_settings(&state, settings)
}

/// Validate, persist, publish to the running app and audit.
pub fn save_settings(state: &AppState, settings: AppSettings) -> Result<AppSettings, CommandError> {
    let _gate = state.settings_gate.lock().unwrap_or_else(|p| p.into_inner());
    save_settings_locked(state, settings)
}

fn save_settings_locked(state: &AppState, settings: AppSettings) -> Result<AppSettings, CommandError> {
    settings::validate(&settings)?;
    settings::validate_roots_exclude(&settings, &[state.config_dir.clone(), state.data_dir.clone()])?;
    settings::save(&state.settings_path, &settings)?;
    *state.settings.write().unwrap_or_else(|p| p.into_inner()) = settings.clone();
    let mut e = AuditLog::entry(AuditAction::SettingsChange, crate::util::rfc3339(&(state.clock)()));
    e.message = Some(format!(
        "settings saved (provider={}, model={}, allowedRoots={}, shellEnabled={})",
        match settings.provider {
            Provider::Anthropic => "anthropic".to_string(),
            Provider::Fpt => format!("fpt at {}", settings.fpt_base_url),
        },
        match settings.provider {
            Provider::Anthropic => &settings.anthropic_model,
            Provider::Fpt => &settings.fpt_model,
        },
        settings.allowed_roots.len(),
        settings.shell_enabled
    ));
    state.audit.append(&e)?;
    Ok(settings)
}

/// Adds `path` to the allowed workspace folders through the same validation, save and audit as the Settings screen.
/// Returns the folder as stored (an existing entry is not added twice). Nothing is saved when validation fails.
pub fn add_workspace(state: &AppState, path: &std::path::Path) -> Result<String, CommandError> {
    let _gate = state.settings_gate.lock().unwrap_or_else(|p| p.into_inner());
    let root = crate::fs_guard::display_path(path);
    let mut next = state.settings();
    if !next.allowed_roots.iter().any(|r| r == &root) {
        next.allowed_roots.push(root.clone());
        save_settings_locked(state, next)?;
    }
    Ok(root)
}

/// The git repositories among the allowed folders (the folders themselves and up to two levels below them),
/// with their branch and number of changed files. Read-only.
#[tauri::command]
pub async fn workspace_repos(state: State<'_, AppState>) -> Result<Vec<crate::agent::git::RepoInfo>, CommandError> {
    let roots: Vec<std::path::PathBuf> = state.settings().allowed_roots.iter().map(std::path::PathBuf::from).filter(|p| p.is_dir()).collect();
    Ok(crate::agent::git::list_repos(&roots).await)
}

/// Opens the native folder picker (from Rust, so the webview needs no dialog permission; modal to the main window)
/// and adds the chosen folder with `add_workspace`. Returns the folder as stored, or `None` when the user cancelled.
#[tauri::command]
pub async fn workspace_pick(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<Option<String>, CommandError> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dlg = app.dialog().file();
    if let Some(w) = app.get_webview_window("main") {
        dlg = dlg.set_parent(&w);
    }
    dlg.pick_folder(move |f| {
        let _ = tx.send(f);
    });
    let picked = rx.await.map_err(|_| crate::error::err(ErrorCode::EIo, "folder dialog closed unexpectedly"))?;
    let Some(fp) = picked else { return Ok(None) };
    let path = fp.into_path().map_err(|e| crate::error::err(ErrorCode::EIo, format!("invalid picked path: {e}")))?;
    add_workspace(&state, &path).map(Some)
}
