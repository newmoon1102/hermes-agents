use crate::model::*;
use crate::secrets;
use crate::state::AppState;
use tauri::State;

#[tauri::command]
pub async fn secret_status(_state: State<'_, AppState>) -> Result<SecretStatus, CommandError> {
    Ok(secrets::status())
}

#[tauri::command]
pub async fn secret_set(_state: State<'_, AppState>, slot: SecretSlotName, value: String) -> Result<SecretStatus, CommandError> {
    secrets::set(slot, &value)?;
    Ok(secrets::status())
}

#[tauri::command]
pub async fn secret_clear(_state: State<'_, AppState>, slot: SecretSlotName) -> Result<SecretStatus, CommandError> {
    secrets::clear(slot)?;
    Ok(secrets::status())
}
