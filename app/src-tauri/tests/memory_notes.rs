//! Memory notes: headers, archive instead of delete, suggestions, and what a chat is given.

use hermes_companion_lib::agent::{MemoryStore, NewSuggestion, SessionStore};
use hermes_companion_lib::store::sessions::SqliteSessionStore;
use serde_json::json;
use hermes_companion_lib::store::memory::FileMemoryStore;
use hermes_companion_lib::store::notes::{self, NoteKind, SENT_CAP};
use hermes_companion_lib::store::tidy;
use hermes_companion_lib::util::Clock;
use std::sync::Arc;

fn store() -> (tempfile::TempDir, FileMemoryStore) {
    let dir = tempfile::tempdir().unwrap();
    let clock: Clock = Arc::new(|| chrono::DateTime::parse_from_rfc3339("2026-12-28T09:00:00+00:00").unwrap().into());
    let s = FileMemoryStore::new(dir.path(), clock);
    (dir, s)
}

fn suggestion(text: &str, replaces: Option<&str>) -> NewSuggestion {
    NewSuggestion { kind: NoteKind::Lesson, scope: Some("/w/app".into()), text: text.into(), why: "you said so".into(), replaces: replaces.map(str::to_string), also_replaces: Vec::new(), from: None }
}

#[test]
fn hand_written_entries_are_global_notes_and_headers_round_trip() {
    let (_d, s) = store();
    s.save("MEMORY", "old fact\n§\nsecond fact").unwrap();
    s.create_note(NoteKind::Preference, None, "answer in Vietnamese", "user", None).unwrap();
    s.create_note(NoteKind::Lesson, Some("C:\\w\\a --> §".replace('§', "x")), "use py -3", "user", Some("chat -->".into())).unwrap();
    let n = s.active_notes().unwrap();
    assert_eq!(n.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["old fact", "second fact", "use py -3", "answer in Vietnamese"]);
    assert_eq!((n[0].kind, n[0].scope.clone(), n[0].added.clone()), (NoteKind::Project, None, None));
    assert_eq!(n[2].scope.as_deref(), Some("C:\\w\\a --> x"));
    assert_eq!(n[2].from.as_deref(), Some("chat -->"));
    assert_eq!((n[3].file.as_str(), n[3].added.as_deref()), ("USER", Some("2026-12-28")));
}

#[test]
fn archive_and_restore_move_a_note_without_losing_it() {
    let (d, s) = store();
    s.save("MEMORY", "keep\n§\nold fact").unwrap();
    let id = s.active_notes().unwrap()[1].id.clone();
    s.archive_note(&id).unwrap();
    assert_eq!(s.active_notes().unwrap().len(), 1);
    let a = s.archived_notes().unwrap();
    assert_eq!((a[0].text.as_str(), a[0].file.as_str()), ("old fact", "MEMORY"));
    s.restore_note(&a[0].id).unwrap();
    assert_eq!(s.active_notes().unwrap().len(), 2);
    assert!(s.archived_notes().unwrap().is_empty());
    // Both rewrites of an existing file left a backup behind.
    let backups = std::fs::read_dir(d.path().join("memories")).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".bak.")).count();
    assert!(backups >= 1);
    assert!(s.archive_note("nope").is_err());
}

#[test]
fn a_suggestion_is_used_only_after_the_user_saves_it() {
    let (_d, s) = store();
    s.save("MEMORY", "the app is called Hermes").unwrap();
    let id = s.suggest(suggestion("the app is called Athena", Some("the app is called Hermes"))).unwrap();
    assert_eq!(s.active_notes().unwrap().len(), 1, "nothing changes before the user saves");
    assert!(s.suggest(suggestion("the app is called Athena", None)).is_err(), "asked once");
    assert!(s.suggest(suggestion("x", Some("not a note"))).is_err());
    s.decide(&id, true, None, Some("Rename".into())).unwrap();
    let n = s.active_notes().unwrap();
    assert_eq!(n.len(), 1);
    assert_eq!((n[0].text.as_str(), n[0].source.as_deref(), n[0].from.as_deref()), ("the app is called Athena", Some("suggestion"), Some("Rename")));
    assert_eq!(s.archived_notes().unwrap()[0].text, "the app is called Hermes");
    assert!(s.decide(&id, false, None, None).is_err(), "decided once");

    let no = s.suggest(suggestion("run tests offline", None)).unwrap();
    s.decide(&no, false, None, None).unwrap();
    assert_eq!(s.suggestions().unwrap().iter().filter(|x| x.status == "rejected").count(), 1);
    assert!(s.suggest(suggestion("run tests offline", None)).is_err(), "a rejected note is not asked again");
}

#[test]
fn a_chat_gets_its_folders_notes_and_the_newest_within_the_budget() {
    let (_d, s) = store();
    s.create_note(NoteKind::Project, None, "global", "user", None).unwrap();
    s.create_note(NoteKind::Project, Some("/w/app/".into()), "here", "user", None).unwrap();
    s.create_note(NoteKind::Project, Some("/w/other".into()), "elsewhere", "user", None).unwrap();
    let n = s.active_notes().unwrap();
    assert_eq!(notes::select(&n, &["/w/app".to_string()]), [6, 4, 0]);

    let (_d, s) = store();
    s.save("MEMORY", &vec!["o".repeat(1900); 5].join("\n§\n")).unwrap();
    s.create_note(NoteKind::Project, None, &"n".repeat(1900), "user", None).unwrap();
    let n = s.active_notes().unwrap();
    let sent = notes::select(&n, &[]);
    assert_eq!(sent[5], 1900, "the newest note is always kept");
    assert_eq!(sent[0], 0, "the oldest is left out");
    assert!(sent.iter().sum::<usize>() <= SENT_CAP);
}

#[test]
fn secrets_are_recognised() {
    for t in ["key sk-ant-REDACTED", "password: hunter2222", "token=ghp_abcdefghijklmnopqrstuvwx"] {
        assert!(notes::looks_secret(t), "{t}");
    }
    assert!(!notes::looks_secret("the token budget is 8000 characters"));
}

#[test]
fn an_answers_last_line_counts_the_notes_it_used() {
    let (_d, s) = store();
    s.save("MEMORY", "use py -3").unwrap();
    let r = s.active_notes().unwrap()[0].reference.clone();
    assert_eq!(notes::used_refs(&format!("Done.\n[[memory:{r}, #{r},zzzzzzzz]]\n")), [r.clone()]);
    assert!(notes::used_refs(&format!("[[memory:{r}]]\nmore text")).is_empty());
    s.used(&[r.clone(), "00000000".into()]).unwrap();
    s.used(&[r.clone()]).unwrap();
    assert_eq!(s.usage().unwrap().into_iter().collect::<Vec<_>>(), [(r.clone(), 2)]);
    // The ref follows the text, so archiving and restoring keeps the count.
    let id = s.active_notes().unwrap()[0].id.clone();
    s.archive_note(&id).unwrap();
    assert_eq!(s.archived_notes().unwrap()[0].reference, r);
}

#[test]
fn earlier_chats_are_searched_without_tool_output_or_the_current_chat() {
    let dir = tempfile::tempdir().unwrap();
    let clock: Clock = Arc::new(|| chrono::DateTime::parse_from_rfc3339("2026-12-28T09:00:00+00:00").unwrap().into());
    let s = SqliteSessionStore::new(dir.path(), clock);
    let old = "11111111-1111-4111-8111-111111111111";
    let now = "22222222-2222-4222-8222-222222222222";
    let messages = vec![
        json!({"role":"user","content":"Đổi tên ứng dụng thành Athena"}),
        json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"athena secret from a file"}]}),
        json!({"role":"assistant","content":[{"type":"text","text":"Đã đổi.\n[[memory:abcdef12]]"}]}),
    ];
    s.save(old, "x", "m", &messages).unwrap();
    s.save(now, "y", "m", &messages).unwrap();
    let hits = s.search("doi ten", now, 8).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].role.as_str(), hits[0].line.as_str()), ("user", "Đổi tên ứng dụng thành Athena"));
    assert!(s.search("secret", now, 8).unwrap().is_empty());
    assert!(s.search("abcdef12", now, 8).unwrap().is_empty());
}

#[test]
fn hints_find_near_duplicates_orphans_and_old_unused_notes() {
    let (_d, s) = store();
    s.save("MEMORY", "run the tests with cargo test offline\n§\nrun tests with cargo test offline\n§\nthe app lives in the app folder").unwrap();
    s.create_note(NoteKind::Project, Some("/gone".into()), "old folder note", "user", None).unwrap();
    s.save("MEMORY", &format!("{}\n§\n<!--note {{\"added\":\"2026-01-01\"}}-->\nnobody reads this one", s.read("memory").unwrap())).unwrap();
    let notes = s.active_notes().unwrap();
    let hints = tidy::note_hints(&notes, &["/w/app".to_string()], &Default::default(), "2026-12-28");
    let kinds: Vec<String> = hints.iter().map(|h| serde_json::to_value(h).unwrap()["type"].as_str().unwrap().to_string()).collect();
    assert_eq!(kinds, ["duplicate", "orphan", "unused"]);
    s.dismiss(hints[0].key()).unwrap();
    assert_eq!(tidy::visible(hints, &s.dismissed().unwrap()).len(), 2);
}

#[test]
fn a_request_made_three_times_is_noticed_unless_already_scheduled() {
    let o: Vec<String> = ["tổng hợp lỗi trong log hôm nay giúp tôi", "Tong hop loi trong log hom nay giup toi nhe", "tổng hợp lỗi trong log hôm nay giúp tôi", "một việc khác hẳn chỉ hỏi một lần"]
        .map(String::from)
        .to_vec();
    let h = tidy::repeat_hints(&o, &[]);
    assert_eq!(h.len(), 1);
    assert!(matches!(&h[0], tidy::Hint::Repeat { count: 3, .. }));
    assert!(tidy::repeat_hints(&o, &[o[0].clone()]).is_empty());
    assert!(tidy::repeat_hints(&o[..2], &[]).is_empty());
}

#[test]
fn a_merge_archives_every_note_it_replaces() {
    let (_d, s) = store();
    s.save("MEMORY", "one\n§\ntwo\n§\nthree").unwrap();
    let mut new = suggestion("one and two", Some("one"));
    new.also_replaces = vec!["two".into()];
    let id = s.suggest(new).unwrap();
    s.decide(&id, true, None, None).unwrap();
    assert_eq!(s.active_notes().unwrap().iter().map(|n| n.text.clone()).collect::<Vec<_>>(), ["three", "one and two"]);
    assert_eq!(s.archived_notes().unwrap().len(), 2);
}
