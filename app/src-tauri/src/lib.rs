pub mod agent;
pub mod anthropic;
pub mod audit;
pub mod cli;
pub mod codeintel;
pub mod docs;
pub mod commands;
pub mod error;
pub mod eval;
pub mod fold;
pub mod fpt;
pub mod fs_guard;
pub mod library;
pub mod model;
pub mod office;
pub mod proposals;
pub mod scheduler;
pub mod secrets;
pub mod settings;
pub mod sse;
pub mod state;
pub mod store;
pub mod tasks;
pub mod util;

use commands::*;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            std::fs::create_dir_all(&data_dir)?;
            std::fs::create_dir_all(data_dir.join("agent"))?;
            app.manage(state::AppState::new(config_dir, data_dir));
            commands::tasks::install_runner(app.handle());
            scheduler::spawn(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info, storage_info, settings_get, settings_save, workspace_pick, workspace_repos, checkpoint_list, checkpoint_rewind, secret_status, secret_set, secret_clear,
            proposals_import, proposals_list, proposal_doc_get, proposal_preview, proposal_approve,
            proposal_reject, apply_undo, audit_list, agent_send, agent_stop, agent_approve, agent_answer,
            sessions_list, session_get, session_rename, session_archive, memory_get, memory_save, memory_notes, memory_note_save, memory_note_archive, memory_decide, memory_suggestion, memory_tidy, memory_tidy_dismiss, skills_list, skill_get, skills_search, skill_archive, skill_save, skill_import, skill_export, skill_files, skill_file, skill_file_save,
            schedules_list, schedule_save, schedule_archive, schedule_run_now, schedule_runs, schedule_run_read, cli_check, cli_quota, cli_login, cli_login_cancel,
            task_list, task_get, task_save, task_submit, task_stop, task_stop_all, task_archive, task_notify_check, task_git
        ])
        .run(tauri::generate_context!())
        .expect("error while running Athena");
}
