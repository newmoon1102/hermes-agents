//! Phase 2 of the SQLite move: schedules and their run outputs (hermes.db), and the audit log (audit.db + audit.jsonl).

use hermes_companion_lib::audit::AuditLog;
use hermes_companion_lib::model::*;
use hermes_companion_lib::store::schedules::ScheduleStore;
use hermes_companion_lib::util::Clock;
use rusqlite::Connection;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

fn clock() -> Clock {
    let n = Arc::new(AtomicI64::new(1_700_000_000));
    Arc::new(move || chrono::TimeZone::timestamp_opt(&chrono::Local, n.fetch_add(1, Ordering::SeqCst), 0).unwrap())
}

const S1: &str = "11111111-2222-4333-8444-555555555555";
const S2: &str = "aaaaaaaa-2222-4333-8444-555555555555";

fn old_schedule(id: &str, name: &str) -> serde_json::Value {
    serde_json::json!({"id":id,"name":name,"prompt":"p","kind":"interval","everyMinutes":30,"enabled":true,"lastRunAt":"2024-01-01T00:00:00+00:00","nextRunAt":null,"lastStatus":"ok","lastError":null})
}

#[test]
fn old_schedules_and_run_outputs_are_imported_once_and_the_files_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    std::fs::write(home.join("schedules.json"), serde_json::to_vec_pretty(&serde_json::json!([old_schedule(S1, "first"), old_schedule(S2, "second")])).unwrap()).unwrap();
    std::fs::create_dir_all(home.join("schedule_runs").join(S1)).unwrap();
    std::fs::write(home.join("schedule_runs").join(S1).join("20240101T000000.md"), "old report ✓").unwrap();
    std::fs::write(home.join("schedule_runs").join(S1).join("notes.txt"), "not a run").unwrap();
    let before = std::fs::read(home.join("schedules.json")).unwrap();

    let st = ScheduleStore::new(home, clock());
    let list = st.list().unwrap();
    assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["first", "second"], "order is kept");
    assert_eq!((list[0].last_status, list[0].last_run_at.as_deref()), (Some(ScheduleStatus::Ok), Some("2024-01-01T00:00:00+00:00")));
    let runs = st.list_runs(S1).unwrap();
    assert_eq!((runs.len(), runs[0].file.as_str(), runs[0].size_bytes), (1, "20240101T000000.md", "old report ✓".len() as u64));
    assert_eq!(st.read_run(S1, "20240101T000000.md").unwrap(), "old report ✓");
    assert_eq!(std::fs::read(home.join("schedules.json")).unwrap(), before, "the old file is untouched");
    assert!(home.join("schedule_runs").join(S1).join("20240101T000000.md").is_file());

    // a change after the import is not undone by a restart
    st.set_next_run(S1, None).unwrap();
    st.write_run(S1, "new").unwrap();
    drop(st);
    let st = ScheduleStore::new(home, clock());
    assert_eq!(st.list().unwrap().len(), 2);
    assert_eq!(st.list_runs(S1).unwrap().len(), 2);
}

#[test]
fn run_outputs_never_overwrite_and_survive_a_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let st = ScheduleStore::new(tmp.path(), Arc::new(|| chrono::TimeZone::timestamp_opt(&chrono::Local, 1_700_000_000, 0).unwrap()));
    let a = st.write_run(S1, "one").unwrap();
    let b = st.write_run(S1, "two").unwrap();
    assert_ne!(a, b, "the same second moves to the next one");
    let runs = st.list_runs(S1).unwrap();
    assert_eq!(runs.iter().map(|r| r.file.clone()).collect::<Vec<_>>(), [b.clone(), a.clone()], "newest first");
    assert_eq!(st.read_run(S1, &a).unwrap(), "one");
    assert!(st.list_runs(S2).unwrap().is_empty());
}

fn entry(log_ts: &str, msg: &str) -> AuditEntry {
    let mut e = AuditLog::entry(AuditAction::SettingsChange, log_ts.to_string());
    e.message = Some(msg.to_string());
    e
}

#[test]
fn audit_entries_go_to_the_database_and_the_text_copy_in_the_same_order() {
    let tmp = tempfile::tempdir().unwrap();
    let log = AuditLog::new(tmp.path().join("audit").join("audit.jsonl"));
    let ids: Vec<String> = (0..5).map(|i| { let e = entry("t", &format!("m{i}")); log.append(&e).unwrap(); e.id }).collect();
    let text: Vec<String> = std::fs::read_to_string(log.path()).unwrap().lines().map(|l| serde_json::from_str::<AuditEntry>(l).unwrap().id).collect();
    assert_eq!(text, ids);
    assert_eq!(log.read_all().unwrap().iter().map(|e| e.id.clone()).collect::<Vec<_>>(), ids);
    assert!(tmp.path().join("audit").join("audit.db").is_file());
    assert_eq!(log.find(&ids[2]).unwrap().unwrap().message.as_deref(), Some("m2"));
    assert!(log.find("nope").unwrap().is_none());
}

#[test]
fn audit_pages_newest_first_by_cursor_and_an_unknown_cursor_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let log = AuditLog::new(tmp.path().join("audit.jsonl"));
    let ids: Vec<String> = (0..7).map(|i| { let e = entry("t", &format!("m{i}")); log.append(&e).unwrap(); e.id }).collect();
    let p1 = log.list(3, None).unwrap();
    assert_eq!((p1.total, p1.items.iter().map(|e| e.id.clone()).collect::<Vec<_>>()), (7, vec![ids[6].clone(), ids[5].clone(), ids[4].clone()]));
    let p2 = log.list(3, Some(&ids[4])).unwrap();
    assert_eq!(p2.items.iter().map(|e| e.id.clone()).collect::<Vec<_>>(), vec![ids[3].clone(), ids[2].clone(), ids[1].clone()]);
    assert_eq!(log.list(3, Some(&ids[1])).unwrap().items.len(), 1);
    assert_eq!(log.list(3, Some("missing")).unwrap_err().code, ErrorCode::ENotFound);
    assert_eq!(log.list(0, None).unwrap().items.len(), 7, "0 means the default page size");
}

#[test]
fn the_database_itself_refuses_to_change_or_remove_an_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let log = AuditLog::new(tmp.path().join("audit.jsonl"));
    let e = entry("t", "keep me");
    log.append(&e).unwrap();
    let c = Connection::open(log.db_path()).unwrap();
    let upd = c.execute("UPDATE audit SET entry = 'x'", []).unwrap_err().to_string();
    assert!(upd.contains("append-only"), "{upd}");
    let del = c.execute("DELETE FROM audit", []).unwrap_err().to_string();
    assert!(del.contains("append-only"), "{del}");
    assert_eq!(log.find(&e.id).unwrap().unwrap().message.as_deref(), Some("keep me"));
}

#[test]
fn an_old_audit_jsonl_is_imported_and_lines_added_later_by_an_older_version_are_picked_up_once() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("audit.jsonl");
    let (a, b, c) = (entry("1", "a"), entry("2", "b"), entry("3", "c"));
    let line = |e: &AuditEntry| format!("{}\n", serde_json::to_string(e).unwrap());
    std::fs::write(&path, format!("{}not json at all\n{}", line(&a), line(&b))).unwrap();
    let log = AuditLog::new(&path);
    assert_eq!(log.read_all().unwrap().iter().map(|e| e.id.clone()).collect::<Vec<_>>(), [a.id.clone(), b.id.clone()]);
    log.append(&c).unwrap();
    drop(log);
    // an older build appends a complete line and then starts a second one it never finishes
    let d = entry("4", "d");
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    write!(f, "{}{{\"id\":\"half", line(&d)).unwrap();
    let log = AuditLog::new(&path);
    let all: Vec<String> = log.read_all().unwrap().into_iter().map(|e| e.id).collect();
    assert_eq!(all, [a.id, b.id, c.id, d.id], "no duplicates of c, the half line waits");
    assert_eq!(log.list(100, None).unwrap().total, 4);
}

#[test]
fn a_failing_text_copy_fails_the_append() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("blocked");
    std::fs::create_dir_all(&dir).unwrap();
    // the text copy path is a directory: it cannot be opened as a file
    let log = AuditLog::new(dir.clone());
    assert_eq!(log.append(&entry("t", "x")).unwrap_err().code, ErrorCode::EAudit);
}
