use super::sessions::api_then_dashboard;
use crate::hermes::normalize;
use crate::library::cron;
use crate::model::*;
use crate::settings::effective_home;
use crate::state::AppState;
use tauri::State;

#[tauri::command]
pub async fn cron_list(state: State<'_, AppState>) -> Result<CronList, CommandError> {
    let s = state.settings();
    let mut warnings = Vec::new();
    match api_then_dashboard(&s, &s.endpoints.jobs, &s.endpoints.dash_cron, None).await {
        Ok((v, src)) => return Ok(CronList { items: normalize::jobs(&v), data_source: src, warnings }),
        Err(e) => warnings.push(format!("API không khả dụng ({}), đọc từ đĩa", e.message)),
    }
    let items = cron::read_jobs(&effective_home(&s))?;
    Ok(CronList { items, data_source: DataSource::Disk, warnings })
}

#[tauri::command]
pub async fn cron_outputs(state: State<'_, AppState>, job_id: String) -> Result<Vec<FileEntry>, CommandError> {
    cron::outputs(&effective_home(&state.settings()), &job_id)
}
