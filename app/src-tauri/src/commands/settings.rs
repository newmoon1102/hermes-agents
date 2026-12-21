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
    settings::validate(&settings)?;
    settings::validate_roots_exclude(&settings, &[state.config_dir.clone(), state.data_dir.clone()])?;
    settings::save(&state.settings_path, &settings)?;
    *state.settings.write().unwrap_or_else(|p| p.into_inner()) = settings.clone();
    let mut e = AuditLog::entry(AuditAction::SettingsChange, crate::util::rfc3339(&(state.clock)()));
    e.message = Some(format!(
        "settings saved (model={}, allowedRoots={}, shellEnabled={})",
        settings.anthropic_model,
        settings.allowed_roots.len(),
        settings.shell_enabled
    ));
    state.audit.append(&e)?;
    Ok(settings)
}
