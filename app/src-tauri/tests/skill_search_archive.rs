//! Skills tab: searching by name or text, and "deleting" a skill by moving its folder to skills-archive/.

use chrono::TimeZone;
use hermes_companion_lib::model::{ErrorCode, SkillHit};
use hermes_companion_lib::store::skills::FileSkillStore;
use hermes_companion_lib::util::Clock;
use std::path::PathBuf;
use std::sync::Arc;

fn clock() -> Clock {
    Arc::new(|| chrono::Local.timestamp_opt(1_700_000_000, 0).unwrap())
}

fn store() -> (tempfile::TempDir, FileSkillStore, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(tmp.path()).unwrap().join("agent");
    std::fs::create_dir_all(&home).unwrap();
    let s = FileSkillStore::new(&home, clock());
    s.save_doc("report-writer", "Writes weekly status reports", "Open with the headline.\nThen list BLOCKERS in a table.\nEnd with next steps.").unwrap();
    s.save_doc("code-review", "Reviews a pull request", "Check tests first. Hãy đọc kỹ phần Bảo mật trước khi duyệt.").unwrap();
    (tmp, s, home)
}

fn names(h: &[SkillHit]) -> Vec<(&str, &str)> {
    h.iter().map(|x| (x.name.as_str(), x.field.as_str())).collect()
}

#[test]
fn search_finds_name_description_and_body_ignoring_case_and_marks_where() {
    let (_t, s, _) = store();
    assert_eq!(names(&s.search("REPORT").unwrap()), [("report-writer", "name")], "name wins; the description also has 'reports'");
    assert_eq!(names(&s.search("pull request").unwrap()), [("code-review", "description")]);
    let hits = s.search("blockers").unwrap();
    assert_eq!(names(&hits), [("report-writer", "body")]);
    let snip = hits[0].snippet.as_deref().unwrap();
    assert!(snip.contains("BLOCKERS in a table") && !snip.contains('\n'), "{snip}");
    // Vietnamese text, matched without case, and no cut inside a character
    let vi = s.search("bảo mật").unwrap();
    assert_eq!(names(&vi), [("code-review", "body")]);
    assert!(s.search("không có chữ này").unwrap().is_empty());
}

#[test]
fn an_empty_search_returns_nothing_and_a_huge_one_is_refused() {
    let (_t, s, _) = store();
    assert!(s.search("   ").unwrap().is_empty());
    assert_eq!(s.search(&"a".repeat(201)).unwrap_err().code, ErrorCode::ELimit);
}

#[test]
fn delete_moves_the_whole_folder_to_the_archive_and_nothing_is_lost() {
    let (_t, s, home) = store();
    let dir = home.join("skills").join("report-writer");
    std::fs::create_dir_all(dir.join("refs")).unwrap();
    std::fs::write(dir.join("refs/extra.md"), "kept").unwrap();
    let dest = s.archive("report-writer").unwrap();
    assert!(!dir.exists());
    assert_eq!(dest.parent().unwrap(), home.join("skills-archive"));
    assert!(dest.file_name().unwrap().to_string_lossy().starts_with("report-writer."));
    assert!(dest.join("SKILL.md").is_file());
    assert_eq!(std::fs::read_to_string(dest.join("refs/extra.md")).unwrap(), "kept");
    let left: Vec<String> = s.infos().unwrap().into_iter().map(|i| i.name).collect();
    assert_eq!(left, ["code-review"], "it leaves the list");
    assert!(s.search("blockers").unwrap().is_empty(), "and the search");
}

#[test]
fn deleting_twice_or_an_unknown_or_bad_name_is_refused_and_a_recreated_skill_archives_again() {
    let (_t, s, home) = store();
    s.archive("code-review").unwrap();
    assert_eq!(s.archive("code-review").unwrap_err().code, ErrorCode::ENotFound);
    assert_eq!(s.archive("nope").unwrap_err().code, ErrorCode::ENotFound);
    assert!(s.archive("../skills").is_err());
    assert!(s.archive("").is_err());
    // the same name again (same second): a second archive entry, the first one is not overwritten
    s.save_doc("code-review", "again", "x").unwrap();
    s.archive("code-review").unwrap();
    assert_eq!(std::fs::read_dir(home.join("skills-archive")).unwrap().count(), 2);
}
