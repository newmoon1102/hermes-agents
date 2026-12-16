pub mod anthropic;
pub mod audit;
pub mod commands;
pub mod error;
pub mod fs_guard;
pub mod hermes;
pub mod library;
pub mod model;
pub mod proposals;
pub mod secrets;
pub mod settings;
pub mod state;
pub mod util;

use commands::*;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            std::fs::create_dir_all(&data_dir)?;
            app.manage(state::AppState::new(config_dir, data_dir));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info, settings_get, settings_save, secret_status, secret_set, secret_clear,
            connection_test, chat_send, chat_stop, sessions_list, session_messages, skills_list,
            memory_read, cron_list, cron_outputs, hermes_file_read, proposals_import,
            proposals_list, proposal_doc_get, proposal_preview, proposal_approve,
            proposal_reject, apply_undo, audit_list, task_start, task_status, task_stop, task_approve
        ])
        .run(tauri::generate_context!())
        .expect("error while running Hermes Companion");
}
