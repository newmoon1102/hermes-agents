//! Renaming and "deleting" chats: a typed title survives later saves, an archived chat leaves the lists
//! but its file stays on disk, and neither edit touches the messages.

use hermes_companion_lib::agent::SessionStore;
use hermes_companion_lib::model::ErrorCode;
use hermes_companion_lib::store::sessions::FileSessionStore;
use hermes_companion_lib::util::Clock;
use serde_json::json;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

const A: &str = "11111111-2222-4333-8444-555555555555";
const B: &str = "aaaaaaaa-2222-4333-8444-555555555555";

fn clock() -> Clock {
    let n = Arc::new(AtomicI64::new(1_700_000_000));
    Arc::new(move || chrono::TimeZone::timestamp_opt(&chrono::Local, n.fetch_add(1, Ordering::SeqCst), 0).unwrap())
}

fn msgs(text: &str) -> Vec<serde_json::Value> {
    vec![json!({"role":"user","content":text}), json!({"role":"assistant","content":[{"type":"text","text":"ok"}]})]
}

fn store() -> (tempfile::TempDir, FileSessionStore) {
    let tmp = tempfile::tempdir().unwrap();
    let s = FileSessionStore::new(tmp.path(), clock());
    s.save(A, "t", "m", &msgs("first question")).unwrap();
    s.save(B, "t", "m", &msgs("other chat")).unwrap();
    (tmp, s)
}

#[test]
fn rename_changes_the_title_only_and_keeps_the_order() {
    let (_t, s) = store();
    let before = s.get(A).unwrap().unwrap();
    let out = s.rename(A, "  Kế hoạch tuần  ").unwrap();
    assert_eq!(out.title, "Kế hoạch tuần");
    let after = s.get(A).unwrap().unwrap();
    assert_eq!(after.title, "Kế hoạch tuần");
    assert_eq!(after.messages, before.messages);
    assert_eq!(after.updated_at, before.updated_at, "a rename is not activity: the chat keeps its place in the list");
    assert_eq!(s.list().unwrap()[0].id, B, "B was saved last and stays first");
}

#[test]
fn a_typed_title_survives_later_saves_and_compaction() {
    let (_t, s) = store();
    s.rename(A, "Tên của tôi").unwrap();
    s.save(A, "t", "m", &msgs("a completely different first message")).unwrap();
    assert_eq!(s.get(A).unwrap().unwrap().title, "Tên của tôi");
    let mut longer = msgs("first question");
    longer.push(json!({"role":"user","content":"follow-up"}));
    s.save(A, "t", "m", &longer).unwrap();
    assert_eq!(s.get(A).unwrap().unwrap().title, "Tên của tôi");
    // an untouched chat still follows its first message
    s.save(B, "t", "m", &msgs("changed start")).unwrap();
    assert_eq!(s.get(B).unwrap().unwrap().title, "changed start");
}

#[test]
fn bad_titles_are_refused_and_change_nothing() {
    let (_t, s) = store();
    for bad in ["", "   ", "line one\nline two", "tab\there", &"x".repeat(81)] {
        let e = s.rename(A, bad).unwrap_err();
        assert_eq!(e.code, ErrorCode::EInvalidState, "{bad:?}");
    }
    assert_eq!(s.get(A).unwrap().unwrap().title, "first question");
    assert!(s.rename(A, &"x".repeat(80)).is_ok(), "80 characters is the limit, inclusive");
    assert_eq!(s.rename(B, "ok").unwrap().title, "ok");
    assert_eq!(s.rename("22222222-2222-4333-8444-555555555555", "x").unwrap_err().code, ErrorCode::ENotFound);
    assert!(s.rename("../evil", "x").is_err(), "ids are validated like everywhere else");
}

#[test]
fn archiving_hides_the_chat_but_keeps_its_file_and_messages() {
    let (tmp, s) = store();
    let file = tmp.path().join("sessions").join(format!("{A}.json"));
    s.archive(A).unwrap();
    let ids: Vec<String> = s.list().unwrap().into_iter().map(|x| x.id).collect();
    assert_eq!(ids, vec![B.to_string()]);
    assert!(file.exists(), "the file is never deleted");
    let f = s.get(A).unwrap().expect("still readable by id (a task or a link may point to it)");
    assert_eq!(f.messages, msgs("first question"));
    // a later save (e.g. the chat is continued from a task) keeps it archived and keeps the file
    s.save(A, "t", "m", &msgs("first question")).unwrap();
    assert_eq!(s.list().unwrap().len(), 1);
    assert_eq!(s.archive("33333333-2222-4333-8444-555555555555").unwrap_err().code, ErrorCode::ENotFound);
}

#[test]
fn a_message_with_files_reopens_as_text_plus_chips_and_never_shows_file_contents() {
    use hermes_companion_lib::model::ViewAttachment;
    let (_t, s) = store();
    let content = json!([
        {"type":"text","text":"<attachment name=\"shot.png\" kind=\"image\"/>"},
        {"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}},
        {"type":"text","text":"what is this?"},
        {"type":"text","text":"<attachment name=\"n.txt\" kind=\"text\">\nsecret body\n</attachment>"}
    ]);
    s.save(A, "t", "m", &[json!({"role":"user","content":content}), json!({"role":"assistant","content":[{"type":"text","text":"a cat"}]})]).unwrap();
    let view = hermes_companion_lib::store::sessions::flatten(&s.get(A).unwrap().unwrap());
    assert_eq!(view.items[0].text, "what is this?");
    assert_eq!(view.items[0].attachments, vec![ViewAttachment { name: "shot.png".into(), kind: "image".into() }, ViewAttachment { name: "n.txt".into(), kind: "text".into() }]);
    assert!(!serde_json::to_string(&view).unwrap().contains("secret body"));
    assert!(!serde_json::to_string(&view).unwrap().contains("AAAA"));
}
