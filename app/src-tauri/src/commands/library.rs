use crate::hermes::client::{self, Auth, HermesConfig};
use crate::hermes::normalize;
use crate::library::{files, memory, skills};
use crate::model::*;
use crate::secrets;
use crate::settings::effective_home;
use crate::state::AppState;
use std::path::PathBuf;
use tauri::State;

#[tauri::command]
pub async fn skills_list(state: State<'_, AppState>) -> Result<SkillList, CommandError> {
    let s = state.settings();
    let home = effective_home(&s);
    let mut list = skills::scan(&home);
    match HermesConfig::api_from_settings(&s) {
        Ok(cfg) => {
            let key = secrets::get(SecretSlotName::ApiKey);
            let auth = key.as_deref().map(Auth::Bearer).unwrap_or(Auth::None);
            match client::get_json(&cfg, auth, &s.endpoints.skills, None).await {
                Ok(v) => skills::merge_api(&mut list, normalize::skill_names(&v)),
                Err(e) => list.warnings.push(format!("API skills không khả dụng: {}", e.message)),
            }
        }
        Err(e) => list.warnings.push(format!("API skills không khả dụng: {}", e.message)),
    }
    Ok(list)
}

#[tauri::command]
pub async fn memory_read(state: State<'_, AppState>) -> Result<MemoryView, CommandError> {
    Ok(memory::read(&effective_home(&state.settings())))
}

#[tauri::command]
pub async fn hermes_file_read(state: State<'_, AppState>, rel_path: String) -> Result<TextFile, CommandError> {
    let s = state.settings();
    let roots: Vec<PathBuf> = s.allowed_roots.iter().map(PathBuf::from).collect();
    files::read_text(&effective_home(&s), &rel_path, &roots)
}
