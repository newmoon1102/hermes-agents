//! File-backed stores (T5): roundtrips, caps, id/name validation incl. traversal, corrupt files, backups,
//! session flattening, and the agent loop running on the file stores.

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use chrono::{Local, TimeZone};
use hermes_companion_lib::agent::approval::{Approvals, SessionAllow};
use hermes_companion_lib::agent::{run_agent, AgentEnv, AgentEvent, AgentSink, MemoryStore, RunKind, RunParams, SessionStore, SkillStore};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::store::memory::{FileMemoryStore, MEMORY_CAP, USER_CAP};
use hermes_companion_lib::store::schedules::ScheduleStore;
use hermes_companion_lib::store::sessions::{flatten, SqliteSessionStore, SessionFile};
use hermes_companion_lib::store::skills::{FileSkillStore, BODY_MAX_BYTES};
use hermes_companion_lib::util::Clock;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SID: &str = "11111111-2222-4333-8444-555555555555";

/// Clock that advances one second per call, so backups/timestamps never collide inside a test.
fn ticking_clock() -> Clock {
    let n = Arc::new(AtomicI64::new(0));
    Arc::new(move || Local.with_ymd_and_hms(2026, 3, 1, 10, 0, 0).unwrap() + chrono::Duration::seconds(n.fetch_add(1, Ordering::SeqCst)))
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn code<T: std::fmt::Debug>(r: Result<T, CommandError>) -> ErrorCode {
    r.expect_err("expected an error").code
}

const BAD_IDS: &[&str] = &["../x", "..", "/etc/passwd", "a/b", "a\\b", "", "11111111-2222-4333-8444-55555555555/", "C:\\x", "11111111-2222-4333-8444-5555555555ZZ"];

// ---------------------------------------------------------------- sessions

/// All system blocks joined: the stable text first, then the tail (memory, date, todo list, a skill run with `/`).
fn sys_text(system: &serde_json::Value) -> String {
    system.as_array().map(|a| a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n\n")).unwrap_or_default()
}

#[test]
fn session_roundtrip_keeps_created_at_and_derives_the_title() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), ticking_clock());
    assert!(s.load(SID).unwrap().is_none());
    let long = "x".repeat(200);
    let m1 = vec![json!({"role":"user","content":format!("{long}\nsecond line")})];
    s.save(SID, "ignored", "m1", &m1).unwrap();
    let f1 = s.get(SID).unwrap().unwrap();
    assert_eq!(f1.title.chars().count(), 80);
    assert_eq!(s.load(SID).unwrap().unwrap(), m1);
    let mut m2 = m1.clone();
    m2.push(json!({"role":"assistant","content":[{"type":"text","text":"hi"}]}));
    s.save(SID, "other", "m2", &m2).unwrap();
    let f2 = s.get(SID).unwrap().unwrap();
    assert_eq!(f2.created_at, f1.created_at);
    assert_ne!(f2.updated_at, f1.updated_at);
    assert_eq!(f2.model, "m2");
    assert_eq!(f2.title, f1.title);
    assert_eq!(f2.messages.len(), 2);
    // a title falls back to the given one, then to "New chat", when no user text exists
    let other = "22222222-2222-4333-8444-555555555555";
    s.save(other, "given", "m", &[]).unwrap();
    assert_eq!(s.get(other).unwrap().unwrap().title, "given");
    let list = s.list().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, other, "newest first");
    assert_eq!(list[1].message_count, 2);
}

#[test]
fn session_ids_reject_traversal_on_every_entry_point() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), ticking_clock());
    for bad in BAD_IDS {
        assert_eq!(code(s.load(bad)), ErrorCode::EParse, "load {bad}");
        assert_eq!(code(s.save(bad, "t", "m", &[])), ErrorCode::EParse, "save {bad}");
        assert_eq!(code(s.get(bad)), ErrorCode::EParse, "get {bad}");
    }
    assert!(!tmp.path().join("sessions").exists() || files_in(&tmp.path().join("sessions")).is_empty());
    assert!(files_in(tmp.path()).iter().all(|n| n != "x" && n != "x.json"));
}

#[test]
fn a_corrupt_old_session_file_is_skipped_left_untouched_and_does_not_block_the_chat() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("sessions");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("{SID}.json"));
    std::fs::write(&p, "{ not json").unwrap();
    let s = SqliteSessionStore::new(tmp.path(), ticking_clock());
    assert!(s.load(SID).unwrap().is_none(), "not imported");
    assert!(s.list().unwrap().is_empty());
    s.save(SID, "t", "m", &[json!({"role":"user","content":"x"})]).unwrap();
    assert_eq!(s.load(SID).unwrap().unwrap().len(), 1);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "{ not json", "the old file is never touched");
    assert_eq!(files_in(&dir), vec![format!("{SID}.json")], "no rename-aside, no backup");
}

#[test]
fn messages_keep_every_block_verbatim_through_the_database() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), ticking_clock());
    let msgs = vec![
        json!({"role":"user","content":"hi"}),
        json!({"role":"assistant","content":[{"type":"thinking","thinking":"hm","signature":"sig=="},{"type":"tool_use","id":"t1","name":"list_dir","input":{"path":"."}}]}),
        json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"a\nb","is_error":false}]}),
    ];
    s.save(SID, "t", "m", &msgs).unwrap();
    assert_eq!(s.load(SID).unwrap().unwrap(), msgs);
    let f = s.get(SID).unwrap().unwrap();
    assert!(!f.created_at.is_empty() && !f.updated_at.is_empty());
    assert_eq!(serde_json::to_value(&f).unwrap()["createdAt"], json!(f.created_at), "the view of a session is still camelCase");
}

fn fixture_session() -> SessionFile {
    SessionFile { title_custom: false, archived: false,
        id: SID.into(),
        title: "t".into(),
        created_at: "c".into(),
        updated_at: "u".into(),
        model: "m".into(),
        messages: vec![
            json!({"role":"user","content":"list files"}),
            json!({"role":"assistant","content":[
                {"type":"thinking","thinking":"secret thoughts","signature":"s"},
                {"type":"redacted_thinking","data":"zz"},
                {"type":"text","text":"Looking"},
                {"type":"text","text":" now."},
                {"type":"tool_use","id":"t1","name":"list_dir","input":{"path":"."}},
                {"type":"tool_use","id":"t2","name":"read_file","input":{"path":"nope"}}]}),
            json!({"role":"user","content":[
                {"type":"tool_result","tool_use_id":"t2","content":"boom","is_error":true},
                {"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a.txt"},{"type":"text","text":"b.txt"}]},
                {"type":"tool_result","tool_use_id":"ghost","content":"orphan"}]}),
            json!({"role":"assistant","content":[{"type":"thinking","thinking":"only thinking","signature":"s"}]}),
            json!({"role":"assistant","content":[{"type":"text","text":"Done."}]}),
            json!({"role":"user","content":[{"type":"text","text":"thanks"}]}),
        ],
        cli_session_id: None,
        todos: vec![],
    }
}

#[test]
fn session_get_flattens_messages_and_pairs_tool_results_by_id() {
    let v = flatten(&fixture_session());
    assert_eq!(v.items.len(), 4, "user, assistant(tools), assistant(text), user");
    assert_eq!((v.items[0].role.as_str(), v.items[0].text.as_str()), ("user", "list files"));
    let a = &v.items[1];
    assert_eq!(a.text, "Looking now.", "text blocks joined, thinking skipped");
    assert_eq!(a.tools.len(), 2);
    assert_eq!((a.tools[0].call_id.as_str(), a.tools[0].name.as_str()), ("t1", "list_dir"));
    assert_eq!(a.tools[0].output.as_deref(), Some("a.txt\nb.txt"));
    assert!(!a.tools[0].is_error);
    assert_eq!(a.tools[0].input, json!({"path":"."}));
    assert_eq!(a.tools[1].output.as_deref(), Some("boom"));
    assert!(a.tools[1].is_error);
    assert_eq!(v.items[2].text, "Done.");
    assert_eq!((v.items[3].role.as_str(), v.items[3].text.as_str()), ("user", "thanks"));
    assert!(!serde_json::to_string(&v).unwrap().contains("secret thoughts"));
}

#[test]
fn tool_use_without_result_keeps_output_none() {
    let mut f = fixture_session();
    f.messages.truncate(2);
    let v = flatten(&f);
    assert!(v.items[1].tools.iter().all(|t| t.output.is_none()));
}

// ---------------------------------------------------------------- memory

#[test]
fn memory_add_appends_entries_and_enforces_caps() {
    let tmp = tempfile::tempdir().unwrap();
    let m = FileMemoryStore::new(tmp.path(), ticking_clock());
    assert_eq!(m.read("memory").unwrap(), "");
    m.add("memory", "first").unwrap();
    m.add("memory", "  second  ").unwrap();
    assert_eq!(std::fs::read_to_string(tmp.path().join("memories/MEMORY.md")).unwrap(), "first\n§\nsecond");
    assert_eq!(m.read("memory").unwrap(), "first\n§\nsecond");
    assert_eq!(code(m.add("memory", "bad § entry")), ErrorCode::EParse);
    assert_eq!(code(m.add("memory", "   ")), ErrorCode::EParse);
    assert_eq!(code(m.add("nope", "x")), ErrorCode::EParse);
    // caps are separate: MEMORY 8000, USER 4000
    let mut mem = FileMemoryStore::new(tmp.path().join("b"), ticking_clock());
    for _ in 0..4 {
        mem.add("memory", &"a".repeat(1900)).unwrap();
    }
    assert_eq!(code(mem.add("memory", &"a".repeat(1900))), ErrorCode::ELimit);
    mem = FileMemoryStore::new(tmp.path().join("c"), ticking_clock());
    mem.add("user", &"u".repeat(1900)).unwrap();
    mem.add("user", &"u".repeat(1900)).unwrap();
    assert_eq!(code(mem.add("user", &"u".repeat(1900))), ErrorCode::ELimit);
    assert!(mem.read("user").unwrap().chars().count() <= USER_CAP);
}

#[test]
fn memory_save_caps_backs_up_and_returns_docs() {
    let tmp = tempfile::tempdir().unwrap();
    let m = FileMemoryStore::new(tmp.path(), ticking_clock());
    let docs = m.docs().unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!((docs[0].name.as_str(), docs[0].char_limit, docs[0].exists), ("MEMORY", MEMORY_CAP as u32, false));
    assert_eq!((docs[1].name.as_str(), docs[1].char_limit), ("USER", USER_CAP as u32));
    let d = m.save("MEMORY", "日本語 one").unwrap();
    assert!(d.exists);
    assert_eq!(d.char_count, 7, "characters, not bytes");
    assert_eq!(files_in(&tmp.path().join("memories")), vec!["MEMORY.md"], "no backup on first write");
    m.save("MEMORY", "two").unwrap();
    let files = files_in(&tmp.path().join("memories"));
    assert_eq!(files.len(), 2);
    let bak = files.iter().find(|f| f.starts_with("MEMORY.md.bak.")).expect("backup");
    assert_eq!(std::fs::read_to_string(tmp.path().join("memories").join(bak)).unwrap(), "日本語 one");
    assert_eq!(std::fs::read_to_string(tmp.path().join("memories/MEMORY.md")).unwrap(), "two");
    // cap -> ELimit, file untouched
    assert_eq!(code(m.save("MEMORY", &"a".repeat(MEMORY_CAP + 1))), ErrorCode::ELimit);
    assert_eq!(code(m.save("USER", &"a".repeat(USER_CAP + 1))), ErrorCode::ELimit);
    m.save("MEMORY", &"a".repeat(MEMORY_CAP)).unwrap();
    assert_eq!(code(m.save("OTHER", "x")), ErrorCode::EParse);
    assert_eq!(code(m.save("../MEMORY", "x")), ErrorCode::EParse);
}

// ---------------------------------------------------------------- skills

#[test]
fn skill_roundtrip_backup_and_sorted_list() {
    let tmp = tempfile::tempdir().unwrap();
    let s = FileSkillStore::new(tmp.path(), ticking_clock());
    assert!(s.list().unwrap().is_empty());
    s.save_doc("zeta", "Last one", "body z").unwrap();
    let d = s.save_doc("alpha-2", "First\none  line", "# Title\n\nSteps:\n---\nnot frontmatter\n").unwrap();
    assert_eq!(d.description, "First one line");
    assert_eq!(d.body, "# Title\n\nSteps:\n---\nnot frontmatter\n");
    let text = s.view("alpha-2").unwrap();
    assert!(text.starts_with("---\nname: alpha-2\ndescription: \"First one line\"\n---\n"));
    let names: Vec<String> = s.list().unwrap().into_iter().map(|p| p.0).collect();
    assert_eq!(names, ["alpha-2", "zeta"]);
    assert!(s.infos().unwrap()[0].size_bytes > 0);
    // overwrite -> backup of the previous SKILL.md
    s.save_doc("zeta", "Changed", "body z2").unwrap();
    let files = files_in(&tmp.path().join("skills/zeta"));
    assert_eq!(files.len(), 2, "{files:?}");
    let bak = files.iter().find(|f| f.starts_with("SKILL.md.bak.")).unwrap();
    assert!(std::fs::read_to_string(tmp.path().join("skills/zeta").join(bak)).unwrap().contains("body z\n".trim_end()));
    assert_eq!(s.doc("zeta").unwrap().body, "body z2");
    assert_eq!(code(s.doc("missing")), ErrorCode::ENotFound);
}

#[test]
fn skill_names_reject_traversal_and_limits_apply() {
    let tmp = tempfile::tempdir().unwrap();
    let s = FileSkillStore::new(tmp.path().join("agent"), ticking_clock());
    for bad in ["../x", "..", "/abs", "a/b", "a\\b", "", "-lead", "UPPER", "has space", "dot.dot", &"a".repeat(65)] {
        assert_eq!(code(s.save_doc(bad, "d", "b")), ErrorCode::EParse, "save {bad}");
        assert_eq!(code(s.doc(bad)), ErrorCode::EParse, "doc {bad}");
        assert_eq!(code(s.view(bad)), ErrorCode::EParse, "view {bad}");
        assert_eq!(code(SkillStore::save(&s, bad, "d", "b")), ErrorCode::EParse, "trait save {bad}");
    }
    assert!(!tmp.path().join("agent").exists() || files_in(&tmp.path().join("agent")).is_empty(), "nothing was created");
    assert!(!tmp.path().join("x").exists());
    assert_eq!(code(s.save_doc("ok", "   ", "b")), ErrorCode::EParse, "empty description");
    assert_eq!(code(s.save_doc("ok", &"d".repeat(1025), "b")), ErrorCode::EParse);
    assert_eq!(code(s.save_doc("ok", "d", &"b".repeat(BODY_MAX_BYTES + 1))), ErrorCode::ELimit);
    s.save_doc("ok", "d", &"b".repeat(BODY_MAX_BYTES)).unwrap();
    s.save_doc(&"a".repeat(64), "d", "b").unwrap();
}

#[test]
fn list_skips_directories_that_are_not_valid_skills() {
    let tmp = tempfile::tempdir().unwrap();
    let s = FileSkillStore::new(tmp.path(), ticking_clock());
    s.save_doc("good", "d", "b").unwrap();
    std::fs::create_dir_all(tmp.path().join("skills/Bad Name")).unwrap();
    std::fs::write(tmp.path().join("skills/Bad Name/SKILL.md"), "x").unwrap();
    std::fs::create_dir_all(tmp.path().join("skills/empty-dir")).unwrap();
    std::fs::write(tmp.path().join("skills/loose.txt"), "x").unwrap();
    assert_eq!(s.list().unwrap().len(), 1);
}

#[test]
fn hand_written_skill_files_parse() {
    let tmp = tempfile::tempdir().unwrap();
    let s = FileSkillStore::new(tmp.path(), ticking_clock());
    std::fs::create_dir_all(tmp.path().join("skills/hand")).unwrap();
    std::fs::write(tmp.path().join("skills/hand/SKILL.md"), "---\r\nname: hand\r\ndescription: \"Quoted desc\"\r\n---\r\nBody here\r\n").unwrap();
    let d = s.doc("hand").unwrap();
    assert_eq!((d.description.as_str(), d.body.as_str()), ("Quoted desc", "Body here\n"));
}

// ---------------------------------------------------------------- schedules

fn input(kind: ScheduleKind, every: Option<u32>, at: Option<&str>) -> ScheduleInput {
    ScheduleInput { id: None, name: "Report".into(), prompt: "Summarise the folder".into(), kind, every_minutes: every, daily_at: at.map(String::from), enabled: true }
}

#[test]
fn schedule_save_validates_and_computes_next_run() {
    let tmp = tempfile::tempdir().unwrap();
    let st = ScheduleStore::new(tmp.path(), ticking_clock());
    assert!(st.list().unwrap().is_empty());
    let a = st.save(&input(ScheduleKind::Interval, Some(30), Some("ignored"))).unwrap();
    assert!(a.daily_at.is_none() && a.next_run_at.is_some());
    assert!(uuid_ok(&a.id));
    let b = st.save(&input(ScheduleKind::Daily, Some(30), Some("08:15"))).unwrap();
    assert!(b.every_minutes.is_none());
    assert!(b.next_run_at.as_deref().unwrap().contains("08:15:00"));
    for bad in [
        input(ScheduleKind::Interval, Some(4), None),
        input(ScheduleKind::Interval, Some(10081), None),
        input(ScheduleKind::Interval, None, None),
        input(ScheduleKind::Daily, None, Some("24:00")),
        input(ScheduleKind::Daily, None, Some("8:15")),
        input(ScheduleKind::Daily, None, None),
    ] {
        assert_eq!(code(st.save(&bad)), ErrorCode::EParse);
    }
    let mut i = input(ScheduleKind::Interval, Some(5), None);
    i.name = " ".into();
    assert_eq!(code(st.save(&i)), ErrorCode::EParse);
    i.name = "n".repeat(81);
    assert_eq!(code(st.save(&i)), ErrorCode::EParse);
    i.name = "n".repeat(80);
    st.save(&i).unwrap();
    i.prompt = "p".repeat(4001);
    assert_eq!(code(st.save(&i)), ErrorCode::EParse);
    i.prompt = "".into();
    assert_eq!(code(st.save(&i)), ErrorCode::EParse);
    assert_eq!(st.list().unwrap().len(), 3);
    for ok in [5, 10080] {
        st.save(&input(ScheduleKind::Interval, Some(ok), None)).unwrap();
    }
}

fn uuid_ok(s: &str) -> bool {
    s.len() == 36 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

#[test]
fn schedule_update_keeps_run_fields_and_disabled_has_no_next_run() {
    let tmp = tempfile::tempdir().unwrap();
    let clock = ticking_clock();
    let st = ScheduleStore::new(tmp.path(), clock.clone());
    let s = st.save(&input(ScheduleKind::Interval, Some(60), None)).unwrap();
    let at = (clock)();
    let rec = st.record_run(&s.id, &at, ScheduleStatus::Error, Some("boom".into()), None).unwrap();
    assert_eq!(rec.last_status, Some(ScheduleStatus::Error));
    assert!(rec.next_run_at.is_none());
    let mut i = input(ScheduleKind::Interval, Some(15), None);
    i.id = Some(s.id.clone());
    i.enabled = false;
    let u = st.save(&i).unwrap();
    assert_eq!(u.id, s.id);
    assert_eq!(u.every_minutes, Some(15));
    assert_eq!(u.last_error.as_deref(), Some("boom"));
    assert!(u.last_run_at.is_some());
    assert!(u.next_run_at.is_none(), "disabled");
    assert_eq!(st.list().unwrap().len(), 1);
    i.id = Some("33333333-2222-4333-8444-555555555555".into());
    assert_eq!(code(st.save(&i)), ErrorCode::ENotFound);
    i.id = Some("../x".into());
    assert_eq!(code(st.save(&i)), ErrorCode::EParse);
    assert_eq!(code(st.record_run("../x", &at, ScheduleStatus::Ok, None, None)), ErrorCode::EParse);
    // schedules are rows of the database now: an edit changes the row, no schedules.json copy is made
    assert!(!files_in(tmp.path()).iter().any(|f| f.starts_with("schedules.json")));
}

#[test]
fn corrupt_schedules_file_is_eparse_and_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let st = ScheduleStore::new(tmp.path(), ticking_clock());
    let p = tmp.path().join("schedules.json");
    std::fs::write(&p, "[{broken").unwrap();
    assert_eq!(code(st.list()), ErrorCode::EParse);
    assert_eq!(code(st.save(&input(ScheduleKind::Interval, Some(5), None))), ErrorCode::EParse);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "[{broken");
    assert!(files_in(tmp.path()).iter().all(|f| f == "schedules.json" || f.starts_with("hermes.db")), "no backup, no rename-aside: {:?}", files_in(tmp.path()));
}

#[test]
fn schedule_runs_write_list_read_and_reject_bad_names() {
    let tmp = tempfile::tempdir().unwrap();
    let st = ScheduleStore::new(tmp.path(), ticking_clock());
    let s = st.save(&input(ScheduleKind::Interval, Some(5), None)).unwrap();
    assert!(st.list_runs(&s.id).unwrap().is_empty());
    let f1 = st.write_run(&s.id, "first").unwrap();
    let f2 = st.write_run(&s.id, "second result").unwrap();
    assert_ne!(f1, f2, "never overwrites");
    assert_eq!(f1.len(), 18);
    let runs = st.list_runs(&s.id).unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].file, f2.max(f1.clone()), "newest first");
    assert_eq!(runs[1].size_bytes.min(runs[0].size_bytes), 5);
    assert!(runs[0].started_at.starts_with("2026-03-01T10:00:"));
    assert_eq!(st.read_run(&s.id, &f1).unwrap(), "first");
    for bad in ["../x.md", "../../schedules.json", "/etc/passwd", "a/b.md", "20260301T0830.md", "20260301T083000.txt", "..", "", "20260301T083000.md\0"] {
        assert_eq!(code(st.read_run(&s.id, bad)), ErrorCode::EParse, "file {bad:?}");
    }
    for bad in BAD_IDS {
        assert_eq!(code(st.read_run(bad, &f1)), ErrorCode::EParse, "id {bad}");
        assert_eq!(code(st.write_run(bad, "x")), ErrorCode::EParse, "id {bad}");
        assert_eq!(code(st.list_runs(bad)), ErrorCode::EParse, "id {bad}");
    }
    assert_eq!(code(st.read_run(&s.id, "20260301T000000.md")), ErrorCode::ENotFound);
    assert!(!tmp.path().join("schedule_runs/x.md").exists());
}

// ---------------------------------------------------------------- agent loop on the file stores

fn ev(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn turn(blocks: Vec<(&str, Value)>, stop: &str) -> String {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}));
    for (i, (kind, v)) in blocks.iter().enumerate() {
        if *kind == "text" {
            s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"text","text":""}}));
            s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":v}}));
        } else {
            s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":format!("tu{i}"),"name":kind,"input":{}}}));
            s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":v.to_string()}}));
        }
        s += &ev("content_block_stop", json!({"type":"content_block_stop","index":i}));
    }
    s += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":5}}));
    s += &ev("message_stop", json!({"type":"message_stop"}));
    s
}

struct Mock {
    scripts: Vec<String>,
    bodies: Mutex<Vec<Value>>,
}

async fn handler(State(m): State<Arc<Mock>>, body: String) -> Response {
    let mut b = m.bodies.lock().unwrap();
    let n = b.len();
    b.push(serde_json::from_str(&body).unwrap());
    let idx = n.min(m.scripts.len() - 1);
    Response::builder().status(StatusCode::OK).header("content-type", "text/event-stream").body(Body::from(m.scripts[idx].clone())).unwrap()
}

/// Approves every approval card once (memory_add now needs approval in interactive runs).
struct Quiet(Arc<Approvals>);
impl AgentSink for Quiet {
    fn emit(&self, e: AgentEvent) {
        if let AgentEvent::Approval { call_id, .. } = e {
            self.0.resolve(&call_id, hermes_companion_lib::model::ApprovalDecision::Once);
        }
    }
}

#[tokio::test]
async fn agent_loop_on_file_stores_persists_reloads_and_injects() {
    let tmp = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(tmp.path()).unwrap().join("agent");
    std::fs::create_dir_all(&home).unwrap();
    let clock = ticking_clock();
    let sessions = Arc::new(SqliteSessionStore::new(&home, clock.clone()));
    let memory = Arc::new(FileMemoryStore::new(&home, clock.clone()));
    let skills = Arc::new(FileSkillStore::new(&home, clock.clone()));
    skills.save_doc("deploy-app", "How to deploy", "Step 1").unwrap();
    memory.add("user", "Prefers Vietnamese").unwrap();

    let mock = Arc::new(Mock {
        scripts: vec![
            turn(vec![("memory_add", json!({"target":"memory","text":"project uses tabs"}))], "tool_use"),
            turn(vec![("text", json!("Noted."))], "end_turn"),
            turn(vec![("text", json!("Second answer."))], "end_turn"),
        ],
        bodies: Mutex::new(vec![]),
    });
    let app = Router::new().route("/v1/messages", post(handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let env = AgentEnv {
        cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(10) },
        key: "sk-ant-FAKEKEY-store-test".into(),
        settings: default_settings(),
        agent_home: home.clone(),
        sessions: sessions.clone(),
        memory: memory.clone(),
        skills: skills.clone(),
        clock: clock.clone(),
        session_allow: Arc::new(SessionAllow::new()),
        audit: Arc::new(hermes_companion_lib::audit::AuditLog::new(tmp.path().join("audit.jsonl"))),
        protected: vec![],
        brave_key: None,
        brave_base: None,
        github_key: None,
        github_bases: None,
        proposals: std::sync::Arc::new(hermes_companion_lib::agent::NoProposals),
    };
    let approvals = Arc::new(Approvals::new());
    let quiet = Quiet(approvals.clone());
    let p = |text: &str| RunParams { attachments: Vec::new(), run_id: "r".into(), session_id: SID.into(), kind: RunKind::Interactive, text: text.into(), model: "claude-opus-5-5".into(), invoked_skill: None };

    run_agent(&env, &p("please remember tabs"), &quiet, &approvals).await.unwrap();
    // memory_add persisted to MEMORY.md; session saved with the exchanged blocks
    assert_eq!(std::fs::read_to_string(home.join("memories/MEMORY.md")).unwrap(), "project uses tabs");
    let saved = sessions.get(SID).unwrap().unwrap();
    assert_eq!(saved.title, "please remember tabs");
    assert_eq!(saved.messages.len(), 4, "user, assistant(tool_use), user(tool_result), assistant");
    assert_eq!(saved.messages[1]["content"][0]["type"], "tool_use");

    // second run in the same session: the saved history is reloaded and continued
    run_agent(&env, &p("and now?"), &quiet, &approvals).await.unwrap();
    let after = sessions.get(SID).unwrap().unwrap();
    assert_eq!(after.messages.len(), 6);
    assert_eq!(after.created_at, saved.created_at);
    let bodies = mock.bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 3);
    assert_eq!(bodies[2]["messages"].as_array().unwrap().len(), 5, "history + new user message");
    assert_eq!(bodies[2]["messages"][0]["content"], "please remember tabs");
    let sys = sys_text(&bodies[2]["system"]);
    assert!(sys.contains("deploy-app: How to deploy"), "skill list in the system prompt");
    assert!(sys.contains("project uses tabs") && sys.contains("Prefers Vietnamese"), "memory injected");
    let mem_part = &sys[sys.find("## Memory").unwrap()..];
    let mem_part = &mem_part[..mem_part.find("## Skills").unwrap_or(mem_part.len())];
    assert!(mem_part.chars().count() <= 8100, "memory section stays within the cap");
}

#[tokio::test]
async fn memory_injection_is_capped_with_full_stores() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("agent");
    let clock = ticking_clock();
    let memory = Arc::new(FileMemoryStore::new(&home, clock.clone()));
    for _ in 0..4 {
        memory.add("memory", &"m".repeat(1990)).unwrap();
        memory.add("user", &"u".repeat(990)).unwrap();
    }
    let sys = hermes_companion_lib::agent::prompt::build_system_prompt(RunKind::Interactive, &default_settings(), memory.as_ref(), &FileSkillStore::new(&home, clock.clone()), (clock)());
    let part = &sys[sys.find("## Memory").unwrap()..];
    let part = &part[..part.find("\n\n## ").map(|i| i + 1).unwrap_or(part.len()).max(1)];
    let letters = part.chars().filter(|c| *c == 'm' || *c == 'u').count();
    assert!(letters <= 8000, "{letters} memory chars injected");
}

// ---------------------------------------------------------------- todos

#[test]
fn todos_round_trip_survive_plain_saves_and_reach_the_session_view() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), ticking_clock());
    let msgs = vec![json!({"role":"user","content":"hi"})];
    assert!(s.save_todos(SID, &[]).is_err(), "no todos for a session that does not exist");
    s.save(SID, "t", "m", &msgs).unwrap();
    assert!(s.load_todos(SID).unwrap().is_empty());
    let todos = vec![
        TodoItem { id: "a".into(), content: "one".into(), status: TodoStatus::InProgress },
        TodoItem { id: "b".into(), content: "two".into(), status: TodoStatus::Pending },
    ];
    s.save_todos(SID, &todos).unwrap();
    assert_eq!(s.load_todos(SID).unwrap(), todos);
    // a normal save (every loop round) and a CLI-id save keep them
    let mut m2 = msgs.clone();
    m2.push(json!({"role":"assistant","content":[{"type":"text","text":"ok"}]}));
    s.save(SID, "t", "m", &m2).unwrap();
    s.save_with_cli(SID, "t", "m", &m2, Some("cli-1")).unwrap();
    assert_eq!(s.load_todos(SID).unwrap(), todos);
    assert_eq!(s.load(SID).unwrap().unwrap(), m2, "messages untouched by save_todos");
    let f = s.get(SID).unwrap().unwrap();
    assert_eq!(f.cli_session_id.as_deref(), Some("cli-1"));
    assert_eq!(flatten(&f).todos, todos);
    assert_eq!(serde_json::to_value(&f.todos[0]).unwrap(), json!({"id":"a","content":"one","status":"inProgress"}));
    // clearing
    s.save_todos(SID, &[]).unwrap();
    assert!(s.load_todos(SID).unwrap().is_empty());
}

#[test]
fn session_files_written_before_todos_existed_still_load() {
    let tmp = tempfile::tempdir().unwrap();
    let s = SqliteSessionStore::new(tmp.path(), ticking_clock());
    std::fs::create_dir_all(tmp.path().join("sessions")).unwrap();
    let old = json!({"id":SID,"title":"old","createdAt":"c","updatedAt":"u","model":"m","messages":[{"role":"user","content":"hi"}]});
    std::fs::write(tmp.path().join("sessions").join(format!("{SID}.json")), old.to_string()).unwrap();
    let f = s.get(SID).unwrap().unwrap();
    assert!(f.todos.is_empty());
    assert!(flatten(&f).todos.is_empty());
    assert!(s.load_todos(SID).unwrap().is_empty());
    s.save(SID, "old", "m", &[json!({"role":"user","content":"hi"})]).unwrap();
    assert!(s.load_todos(SID).unwrap().is_empty());
}

#[test]
fn r2_f5_summary_and_ack_are_marked_or_hidden_in_the_session_view() {
    let mut f = fixture_session();
    f.messages = vec![
        json!({"role":"user","content":"[Summary of the earlier conversation]\nThe user wanted X; done Y."}),
        json!({"role":"assistant","content":"Understood. Continuing."}),
        json!({"role":"user","content":"next question"}),
        json!({"role":"assistant","content":[{"type":"text","text":"Understood. Continuing."}]}),
    ];
    let v = flatten(&f);
    assert_eq!(v.items.len(), 3, "the synthetic ack right after the summary is hidden");
    assert_eq!(v.items[0].kind.as_deref(), Some("summary"));
    assert_eq!(v.items[0].text, "The user wanted X; done Y.", "prefix stripped");
    assert_eq!(v.items[1].role, "user");
    assert_eq!(v.items[1].kind, None);
    assert_eq!(v.items[2].text, "Understood. Continuing.", "a real later answer with the same words is kept");
    // wire shape: no `kind` key for ordinary messages, `kind` for the summary
    let j = serde_json::to_value(&v).unwrap();
    assert_eq!(j["items"][0]["kind"], "summary");
    assert!(j["items"][1].get("kind").is_none());
    // an old payload without `kind` still deserialises
    let old: ViewMessage = serde_json::from_value(json!({"role":"user","text":"hi","tools":[]})).unwrap();
    assert_eq!(old.kind, None);
}

#[test]
fn the_system_prompt_tells_the_model_about_the_shell_sandbox_only_when_it_is_on() {
    use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSkillStore};
    let off = default_settings();
    let mut on = default_settings();
    on.shell_sandbox = true;
    on.sandbox_image = "python:3.12-slim".into();
    let clock = ticking_clock();
    let build = |s: &AppSettings| {
        hermes_companion_lib::agent::prompt::build_system_prompt(RunKind::Interactive, s, &MemMemoryStore::default(), &MemSkillStore::default(), (clock)())
    };
    assert!(!build(&off).contains("Shell sandbox"));
    let sys = build(&on);
    assert!(sys.contains("Shell sandbox") && sys.contains("python:3.12-slim") && sys.contains("/work") && sys.contains("Network is off"));
    on.sandbox_network = true;
    assert!(build(&on).contains("Network is on"));
}
