use crate::model::*;
use crate::state::AppState;
use tauri::State;

#[tauri::command]
pub async fn audit_list(state: State<'_, AppState>, limit: u32, before_id: Option<String>) -> Result<AuditPage, CommandError> {
    state.audit.list(limit, before_id.as_deref())
}
