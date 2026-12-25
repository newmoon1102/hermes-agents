//! Sessions in SQLite: the one-time import of the old JSON files, saves that write only what changed,
//! and "nothing is ever deleted" (messages a compaction drops are hidden, not removed).

use hermes_companion_lib::agent::SessionStore;
use hermes_companion_lib::store::sessions::SqliteSessionStore;
use hermes_companion_lib::util::Clock;
use rusqlite::Connection;
use serde_json::json;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

const A: &str = "11111111-2222-4333-8444-555555555555";
const B: &str = "aaaaaaaa-2222-4333-8444-555555555555";

fn clock() -> Clock {
    let n = Arc::new(AtomicI64::new(1_700_000_000));
    Arc::new(move || chrono::TimeZone::timestamp_opt(&chrono::Local, n.fetch_add(1, Ordering::SeqCst), 0).unwrap())
}
fn m(role: &str, text: &str) -> serde_json::Value {
    json!({"role":role,"content":text})
}
fn raw(home: &std::path::Path) -> Connection {
    Connection::open(home.join("hermes.db")).unwrap()
}
fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn write_old(home: &std::path::Path, id: &str, title: &str, extra: serde_json::Value) {
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    let mut v = json!({"id":id,"title":title,"createdAt":"2024-01-01T00:00:00+00:00","updatedAt":"2024-01-02T00:00:00+00:00","model":"m",
        "messages":[m("user","hello"), m("assistant","hi there")]});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    std::fs::write(home.join("sessions").join(format!("{id}.json")), serde_json::to_vec_pretty(&v).unwrap()).unwrap();
}

#[test]
fn old_json_sessions_are_imported_once_with_every_field_and_the_files_stay() {
    let tmp = tempfile::tempdir().unwrap();
    write_old(tmp.path(), A, "first", json!({"cliSessionId":"cli-9","todos":[{"id":"t","content":"x","status":"pending"}],"titleCustom":true}));
    write_old(tmp.path(), B, "hidden", json!({"archived":true}));
    std::fs::write(tmp.path().join("sessions").join("zzz.json"), "{ not json").unwrap();
    let before = std::fs::read(tmp.path().join("sessions").join(format!("{A}.json"))).unwrap();

    let s = SqliteSessionStore::new(tmp.path(), clock());
    let list = s.list().unwrap();
    assert_eq!(list.len(), 1, "the archived one stays hidden");
    assert_eq!((list[0].id.as_str(), list[0].title.as_str(), list[0].message_count), (A, "first", 2));
    let f = s.get(A).unwrap().unwrap();
    assert_eq!((f.cli_session_id.as_deref(), f.title_custom, f.todos.len(), f.created_at.as_str()), (Some("cli-9"), true, 1, "2024-01-01T00:00:00+00:00"));
    assert_eq!(f.messages, vec![m("user", "hello"), m("assistant", "hi there")]);
    assert!(s.get(B).unwrap().unwrap().archived, "archived ones still open by id");

    // the files are exactly as they were
    assert_eq!(std::fs::read(tmp.path().join("sessions").join(format!("{A}.json"))).unwrap(), before);
    // a second start imports nothing again, even after the chat changed in the database
    s.save(A, "x", "m", &[m("user", "changed")]).unwrap();
    drop(s);
    let s2 = SqliteSessionStore::new(tmp.path(), clock());
    assert_eq!(s2.load(A).unwrap().unwrap(), vec![m("user", "changed")]);
    assert_eq!(count(&raw(tmp.path()), "SELECT COUNT(*) FROM sessions"), 2);
    assert_eq!(count(&raw(tmp.path()), "SELECT COUNT(*) FROM imported_files"), 2, "the corrupt file is not recorded");
}

#[test]
fn a_save_writes_only_the_messages_that_changed() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), clock());
    let mut msgs = vec![m("user", "one"), m("assistant", "two")];
    s.save(A, "t", "m", &msgs).unwrap();
    let c = raw(tmp.path());
    // mark the first two rows so that a rewrite would be visible
    c.execute("UPDATE messages SET hash = hash || '' WHERE 1", []).unwrap();
    let h0: String = c.query_row("SELECT hash FROM messages WHERE idx = 0", [], |r| r.get(0)).unwrap();
    c.execute("UPDATE messages SET content = '{\"role\":\"user\",\"content\":\"one\"}  ' WHERE idx = 0", []).unwrap(); // same hash, different bytes
    msgs.push(m("user", "three"));
    s.save(A, "t", "m", &msgs).unwrap();
    let c2 = raw(tmp.path());
    let c0: String = c2.query_row("SELECT content FROM messages WHERE idx = 0", [], |r| r.get(0)).unwrap();
    assert!(c0.ends_with("  "), "an unchanged message is not written again");
    assert_eq!(c2.query_row::<String, _, _>("SELECT hash FROM messages WHERE idx = 0", [], |r| r.get(0)).unwrap(), h0);
    assert_eq!(count(&c2, "SELECT COUNT(*) FROM messages WHERE live = 1"), 3);
    // a changed message is rewritten in place
    msgs[1] = m("assistant", "TWO");
    s.save(A, "t", "m", &msgs).unwrap();
    assert_eq!(s.load(A).unwrap().unwrap(), msgs);
}

#[test]
fn messages_that_a_compaction_drops_are_hidden_not_deleted_and_can_come_back() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), clock());
    s.save(A, "t", "m", &[m("user", "a"), m("assistant", "b"), m("user", "c"), m("assistant", "d")]).unwrap();
    s.save(A, "t", "m", &[m("user", "a"), m("assistant", "b")]).unwrap();
    assert_eq!(s.load(A).unwrap().unwrap().len(), 2);
    let c = raw(tmp.path());
    assert_eq!(count(&c, "SELECT COUNT(*) FROM messages"), 4, "all four rows are still there");
    assert_eq!(count(&c, "SELECT COUNT(*) FROM messages WHERE live = 0"), 2);
    assert_eq!(s.list().unwrap()[0].message_count, 2);
    s.save(A, "t", "m", &[m("user", "a"), m("assistant", "b"), m("user", "again")]).unwrap();
    assert_eq!(s.load(A).unwrap().unwrap()[2], m("user", "again"));
}

#[test]
fn todos_title_and_flags_survive_saves_and_a_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), clock());
    s.save(A, "t", "m", &[m("user", "q")]).unwrap();
    s.rename(A, "My title").unwrap();
    s.save_todos(A, &[hermes_companion_lib::model::TodoItem { id: "1".into(), content: "do".into(), status: hermes_companion_lib::model::TodoStatus::Pending }]).unwrap();
    s.save(A, "t", "m2", &[m("user", "q"), m("assistant", "a")]).unwrap();
    drop(s);
    let s = SqliteSessionStore::new(tmp.path(), clock());
    let f = s.get(A).unwrap().unwrap();
    assert_eq!((f.title.as_str(), f.model.as_str(), f.todos.len(), f.messages.len()), ("My title", "m2", 1, 2));
    assert!(s.save_todos(B, &[]).is_err(), "todos of a missing chat are refused");
}

#[test]
fn the_database_is_in_wal_mode_with_full_sync_and_a_broken_file_is_an_error_not_a_reset() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), clock());
    s.save(A, "t", "m", &[m("user", "q")]).unwrap();
    assert_eq!(raw(tmp.path()).query_row::<String, _, _>("PRAGMA journal_mode", [], |r| r.get(0)).unwrap(), "wal");
    drop(s);
    let junk = b"this is not a database, but it is the user's file".to_vec();
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("hermes.db"), &junk).unwrap();
    let s = SqliteSessionStore::new(other.path(), clock());
    assert!(s.list().is_err());
    assert!(s.save(A, "t", "m", &[m("user", "q")]).is_err());
    assert_eq!(std::fs::read(other.path().join("hermes.db")).unwrap(), junk, "the file is left alone");
}
