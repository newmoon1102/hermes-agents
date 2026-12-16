use crate::audit::AuditLog;
use crate::hermes::client::{self, Auth, HermesConfig};
use crate::model::*;
use crate::state::AppState;
use crate::{secrets, settings};
use tauri::State;

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> Result<AppSettings, CommandError> {
    Ok(state.settings())
}

#[tauri::command]
pub async fn settings_save(state: State<'_, AppState>, settings: AppSettings) -> Result<AppSettings, CommandError> {
    settings::validate(&settings)?;
    settings::save(&state.settings_path, &settings)?;
    *state.settings.write().unwrap_or_else(|p| p.into_inner()) = settings.clone();
    let mut e = AuditLog::entry(AuditAction::SettingsChange, crate::util::rfc3339(&(state.clock)()));
    e.message = Some(format!("settings saved (apiBaseUrl={}, allowedRoots={})", settings.api_base_url, settings.allowed_roots.len()));
    state.audit.append(&e)?;
    Ok(settings)
}

#[tauri::command]
pub async fn connection_test(state: State<'_, AppState>) -> Result<ConnectionReport, CommandError> {
    let s = state.settings();
    let cfg = HermesConfig::api_from_settings(&s)?;
    let key = secrets::get(SecretSlotName::ApiKey);
    let (health, _) = client::probe(&cfg, Auth::None, &s.endpoints.health).await;
    let (auth, models) = match key.as_deref() {
        Some(k) => {
            let (p, v) = client::probe(&cfg, Auth::Bearer(k), &s.endpoints.models).await;
            (p, v.map(|v| client::model_ids(&v)).unwrap_or_default())
        }
        None => (
            ProbeResult { ok: false, status: None, latency_ms: None, error_code: Some(ErrorCode::EConfig), message: Some("no API key configured".into()) },
            Vec::new(),
        ),
    };
    let dashboard = match HermesConfig::dashboard_from_settings(&s) {
        None => None,
        Some(Err(e)) => Some(ProbeResult { ok: false, status: None, latency_ms: None, error_code: Some(e.code), message: Some(e.message) }),
        Some(Ok(dcfg)) => {
            let token = secrets::get(SecretSlotName::DashboardToken);
            let a = Auth::dashboard(s.dashboard_auth.kind, s.dashboard_auth.name.as_deref(), token.as_deref());
            Some(client::probe(&dcfg, a, &s.endpoints.dash_status).await.0)
        }
    };
    let home = settings::effective_home(&s);
    let found = ["skills", "memories", "cron", "sessions", "logs"]
        .iter()
        .filter(|d| home.join(d).exists())
        .map(|d| d.to_string())
        .collect();
    Ok(ConnectionReport {
        health,
        auth,
        models,
        dashboard,
        hermes_home: HermesHomeProbe { path: crate::fs_guard::display_path(&home), exists: home.is_dir(), found },
        checked_at: crate::util::now_rfc3339(),
    })
}
