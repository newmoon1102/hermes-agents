//! `add_workspace`: the logic behind the folder picker under the chat input.
use hermes_companion_lib::commands::settings::add_workspace;
use hermes_companion_lib::state::AppState;
use std::path::Path;

fn state() -> (tempfile::TempDir, AppState) {
    let t = tempfile::tempdir().unwrap();
    let st = AppState::new(t.path().join("config"), t.path().join("data"));
    (t, st)
}

fn audit_text(t: &tempfile::TempDir) -> String {
    std::fs::read_to_string(t.path().join("data/audit/audit.jsonl")).unwrap_or_default()
}

#[test]
fn a_new_folder_is_saved_audited_and_published_and_a_duplicate_is_not_added_twice() {
    let (t, st) = state();
    let w = t.path().join("work");
    std::fs::create_dir_all(&w).unwrap();
    let stored = add_workspace(&st, &w).unwrap();
    assert_eq!(st.settings().allowed_roots, vec![stored.clone()]);
    let on_disk = std::fs::read_to_string(t.path().join("config/settings.json")).unwrap();
    assert!(on_disk.contains("work"));
    assert!(audit_text(&t).contains("settings"));
    assert_eq!(add_workspace(&st, &w).unwrap(), stored);
    assert_eq!(st.settings().allowed_roots.len(), 1);
}

#[test]
fn a_drive_root_or_the_apps_own_data_is_refused_and_nothing_is_saved() {
    let (t, st) = state();
    assert!(add_workspace(&st, Path::new("/")).is_err());
    assert!(add_workspace(&st, t.path()).is_err(), "a folder containing the app's config/data dir");
    assert!(st.settings().allowed_roots.is_empty());
    assert!(!t.path().join("config/settings.json").exists());
}
