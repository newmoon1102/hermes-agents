use crate::hermes::client::{self, Auth, HermesConfig};
use crate::hermes::normalize;
use crate::model::*;
use crate::secrets;
use crate::state::AppState;
use serde_json::Value;
use tauri::State;

const CLI_WARNING: &str = "phiên từ CLI có thể không hiển thị";

/// Whether an API-server failure should fall back to the dashboard (T2 §3.5).
pub fn should_fallback(e: &CommandError) -> bool {
    e.code == ErrorCode::EUnreachable || (e.code == ErrorCode::EHttp && e.message.contains("404"))
}

/// GET from the API server, then the dashboard on unreachable/404.
pub async fn api_then_dashboard(s: &AppSettings, api_path: &str, dash_path: &str, id: Option<&str>) -> Result<(Value, DataSource), CommandError> {
    let cfg = HermesConfig::api_from_settings(s)?;
    let key = secrets::get(SecretSlotName::ApiKey);
    let auth = key.as_deref().map(Auth::Bearer).unwrap_or(Auth::None);
    match client::get_json(&cfg, auth, api_path, id).await {
        Ok(v) => Ok((v, DataSource::ApiServer)),
        Err(e) if should_fallback(&e) => match HermesConfig::dashboard_from_settings(s) {
            Some(Ok(dcfg)) => {
                let token = secrets::get(SecretSlotName::DashboardToken);
                let a = Auth::dashboard(s.dashboard_auth.kind, s.dashboard_auth.name.as_deref(), token.as_deref());
                client::get_json(&dcfg, a, dash_path, id).await.map(|v| (v, DataSource::Dashboard))
            }
            _ => Err(e),
        },
        Err(e) => Err(e),
    }
}

#[tauri::command]
pub async fn sessions_list(state: State<'_, AppState>, query: Option<String>) -> Result<SessionList, CommandError> {
    let s = state.settings();
    let (v, src) = api_then_dashboard(&s, &s.endpoints.sessions, &s.endpoints.dash_sessions, None).await?;
    let mut items = normalize::sessions(&v);
    if let Some(q) = query.map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty()) {
        items.retain(|it| it.id.to_lowercase().contains(&q) || it.title.as_deref().map(|t| t.to_lowercase().contains(&q)).unwrap_or(false));
    }
    Ok(SessionList { items, data_source: src, warnings: vec![CLI_WARNING.to_string()] })
}

#[tauri::command]
pub async fn session_messages(state: State<'_, AppState>, session_id: String) -> Result<SessionMessages, CommandError> {
    let s = state.settings();
    let (v, src) = api_then_dashboard(&s, &s.endpoints.session_messages, &s.endpoints.dash_session_messages, Some(&session_id)).await?;
    Ok(SessionMessages { session_id, items: normalize::messages(&v), data_source: src })
}
