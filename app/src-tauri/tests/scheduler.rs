//! Scheduler core (injected clock, store and runner; no Tauri) plus one end-to-end run against a mock Anthropic server.

use axum::body::Body;
use axum::extract::State;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use chrono::{DateTime, Duration as CDur, Local, TimeZone};
use hermes_companion_lib::agent::approval::{Approvals, SessionAllow};
use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use hermes_companion_lib::agent::{run_agent, AgentEnv, AgentEvent, AgentSink, RunKind, RunParams};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::error::err;
use hermes_companion_lib::model::*;
use hermes_companion_lib::scheduler::*;
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::store::schedules::ScheduleStore;
use hermes_companion_lib::util::Clock;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LONG: Duration = Duration::from_secs(30);

struct Fix {
    _tmp: tempfile::TempDir,
    store: Arc<ScheduleStore>,
    clock: Clock,
    now: Arc<Mutex<DateTime<Local>>>,
    gate: Arc<SchedulerGate>,
}

fn fix() -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let now = Arc::new(Mutex::new(Local.with_ymd_and_hms(2026, 3, 10, 8, 0, 0).unwrap()));
    let n2 = now.clone();
    let clock: Clock = Arc::new(move || *n2.lock().unwrap());
    let store = Arc::new(ScheduleStore::new(tmp.path().to_path_buf(), clock.clone()));
    Fix { _tmp: tmp, store, clock, now, gate: SchedulerGate::new() }
}

impl Fix {
    fn advance(&self, mins: i64) {
        let mut n = self.now.lock().unwrap();
        *n += CDur::minutes(mins);
    }
    fn interval(&self, name: &str, every: u32, enabled: bool) -> Schedule {
        self.store
            .save(&ScheduleInput { id: None, name: name.into(), prompt: format!("prompt of {name}"), kind: ScheduleKind::Interval, every_minutes: Some(every), daily_at: None, enabled })
            .unwrap()
    }
    fn daily(&self, name: &str, at: &str) -> Schedule {
        self.store
            .save(&ScheduleInput { id: None, name: name.into(), prompt: "p".into(), kind: ScheduleKind::Daily, every_minutes: None, daily_at: Some(at.into()), enabled: true })
            .unwrap()
    }
    async fn tick(&self, enabled: bool, calls: &Arc<Mutex<Vec<String>>>) -> Vec<RunReport> {
        let c = calls.clone();
        tick(&self.store, &self.clock, &self.gate, enabled, LONG, move |s| {
            let c = c.clone();
            async move {
                c.lock().unwrap().push(s.name.clone());
                Ok(format!("report for {}", s.name))
            }
        })
        .await
        .unwrap()
    }
}

fn calls() -> Arc<Mutex<Vec<String>>> {
    Arc::new(Mutex::new(Vec::new()))
}

fn get(f: &Fix, id: &str) -> Schedule {
    f.store.get(id).unwrap()
}

#[tokio::test]
async fn interval_is_due_exactly_when_next_run_is_reached() {
    let f = fix();
    let s = f.interval("a", 10, true);
    let c = calls();
    f.advance(9);
    assert!(f.tick(true, &c).await.is_empty(), "not due after 9 minutes");
    f.advance(1);
    let r = f.tick(true, &c).await;
    assert_eq!(r.len(), 1);
    assert!(r[0].ok);
    assert_eq!(*c.lock().unwrap(), ["a"]);
    let after = get(&f, &s.id);
    assert_eq!(after.last_status, Some(ScheduleStatus::Ok));
    assert!(after.last_run_at.is_some());
    // next slot is now + 10 minutes, so an immediate second tick does nothing
    assert!(f.tick(true, &c).await.is_empty());
    f.advance(10);
    assert_eq!(f.tick(true, &c).await.len(), 1);
}

#[tokio::test]
async fn daily_runs_once_at_its_local_time() {
    let f = fix(); // 08:00
    let s = f.daily("morning", "09:30");
    let c = calls();
    f.advance(89);
    assert!(f.tick(true, &c).await.is_empty());
    f.advance(1);
    assert_eq!(f.tick(true, &c).await.len(), 1);
    f.advance(60);
    assert!(f.tick(true, &c).await.is_empty(), "not again the same day");
    let next = DateTime::parse_from_rfc3339(get(&f, &s.id).next_run_at.as_deref().unwrap()).unwrap();
    assert_eq!(next.with_timezone(&Local), Local.with_ymd_and_hms(2026, 3, 11, 9, 30, 0).unwrap());
}

#[tokio::test]
async fn disabled_schedules_and_the_global_switch_never_run() {
    let f = fix();
    f.interval("off", 5, false);
    f.interval("on", 5, true);
    let c = calls();
    f.advance(60);
    assert!(f.tick(false, &c).await.is_empty(), "schedules_enabled=false");
    assert!(c.lock().unwrap().is_empty());
    let r = f.tick(true, &c).await;
    assert_eq!(r.len(), 1);
    assert_eq!(*c.lock().unwrap(), ["on"], "the disabled schedule is skipped");
}

#[tokio::test]
async fn single_flight_a_run_in_progress_skips_the_tick() {
    let f = fix();
    f.interval("a", 5, true);
    f.advance(10);
    let c = calls();
    let token = f.gate.try_acquire().expect("free");
    assert!(f.gate.try_acquire().is_none(), "second run-now/tick must be refused (EBusy)");
    assert!(f.tick(true, &c).await.is_empty());
    assert!(c.lock().unwrap().is_empty());
    drop(token);
    assert!(!f.gate.is_busy());
    assert_eq!(f.tick(true, &c).await.len(), 1, "runs once the gate is free");
    assert!(!f.gate.is_busy(), "the tick releases the gate");
}

#[tokio::test]
async fn runs_are_sequential_within_a_tick() {
    let f = fix();
    f.interval("a", 5, true);
    f.interval("b", 5, true);
    f.advance(5);
    let active = Arc::new(Mutex::new((0u32, 0u32))); // (now, max)
    let a = active.clone();
    let r = tick(&f.store, &f.clock, &f.gate, true, LONG, move |_s| {
        let a = a.clone();
        async move {
            {
                let mut g = a.lock().unwrap();
                g.0 += 1;
                g.1 = g.1.max(g.0);
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
            a.lock().unwrap().0 -= 1;
            Ok("x".to_string())
        }
    })
    .await
    .unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(active.lock().unwrap().1, 1, "never two at once");
}

#[tokio::test]
async fn missed_runs_are_not_back_filled() {
    let f = fix();
    let s = f.interval("a", 10, true);
    let c = calls();
    f.advance(3 * 60); // app was "closed" for three hours: 18 slots missed
    let r = f.tick(true, &c).await;
    assert_eq!(r.len(), 1, "one run, not 18");
    let after = get(&f, &s.id);
    let next = DateTime::parse_from_rfc3339(after.next_run_at.as_deref().unwrap()).unwrap().with_timezone(&Local);
    assert_eq!(next, *f.now.lock().unwrap() + CDur::minutes(10), "next slot counted from now");
    assert!(f.tick(true, &c).await.is_empty());
}

#[tokio::test]
async fn skip_missed_at_startup_moves_next_run_without_running() {
    let f = fix();
    let s = f.interval("a", 10, true);
    let d = f.interval("disabled", 10, false);
    f.advance(120);
    assert_eq!(skip_missed(&f.store, &f.clock).unwrap(), 1);
    let after = get(&f, &s.id);
    assert!(after.last_run_at.is_none() && after.last_status.is_none(), "nothing ran");
    let next = DateTime::parse_from_rfc3339(after.next_run_at.as_deref().unwrap()).unwrap().with_timezone(&Local);
    assert_eq!(next, *f.now.lock().unwrap() + CDur::minutes(10));
    assert!(get(&f, &d.id).next_run_at.is_none());
    let c = calls();
    assert!(f.tick(true, &c).await.is_empty());
    assert!(f.store.list_runs(&s.id).unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_run_is_recorded_and_the_loop_continues() {
    let f = fix();
    let bad = f.interval("bad", 5, true);
    let good = f.interval("good", 5, true);
    f.advance(5);
    let r = tick(&f.store, &f.clock, &f.gate, true, LONG, |s| async move {
        if s.name == "bad" {
            Err(err(ErrorCode::EConfig, "no API key"))
        } else {
            Ok("fine".to_string())
        }
    })
    .await
    .unwrap();
    assert_eq!(r.len(), 2);
    let b = get(&f, &bad.id);
    assert_eq!(b.last_status, Some(ScheduleStatus::Error));
    assert_eq!(b.last_error.as_deref(), Some("no API key"));
    assert!(b.next_run_at.is_some(), "a failed schedule is retried at its next slot");
    let runs = f.store.list_runs(&bad.id).unwrap();
    assert_eq!(runs.len(), 1, "a failed run is an entry of the run list, marked as failed");
    assert!(runs[0].failed);
    assert_eq!(f.store.read_run(&bad.id, &runs[0].file).unwrap(), "ERROR-REPORT v1\ncode: E_CONFIG\nmessage: no API key\ndetail: \n");
    assert!(!f.store.list_runs(&good.id).unwrap()[0].failed);
    let g = get(&f, &good.id);
    assert_eq!(g.last_status, Some(ScheduleStatus::Ok));
    assert!(g.last_error.is_none());
    assert!(!f.gate.is_busy());
    // the next tick still works
    f.advance(5);
    assert_eq!(f.tick(true, &calls()).await.len(), 2);
}

#[tokio::test]
async fn output_file_is_written_listed_and_readable() {
    let f = fix();
    let s = f.interval("a", 5, true);
    f.advance(5);
    let r = f.tick(true, &calls()).await;
    let file = r[0].file.clone().unwrap();
    let runs = f.store.list_runs(&s.id).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].file, file);
    assert_eq!(f.store.read_run(&s.id, &file).unwrap(), "report for a");
    // an empty answer is stored as a visible placeholder, never an empty file
    f.advance(5);
    let r = tick(&f.store, &f.clock, &f.gate, true, LONG, |_| async { Ok("  ".to_string()) }).await.unwrap();
    assert!(f.store.read_run(&s.id, r[0].file.as_ref().unwrap()).unwrap().contains("no text"));
}

#[tokio::test]
async fn run_timeout_is_recorded_as_an_error() {
    let f = fix();
    let s = f.interval("slow", 5, true);
    f.advance(5);
    let r = tick(&f.store, &f.clock, &f.gate, true, Duration::from_millis(60), |_| async {
        tokio::time::sleep(Duration::from_secs(60)).await;
        Ok("never".to_string())
    })
    .await
    .unwrap();
    assert!(!r[0].ok);
    let after = get(&f, &s.id);
    assert_eq!(after.last_status, Some(ScheduleStatus::Error));
    assert!(after.last_error.unwrap().contains("timed out"));
    assert!(!f.gate.is_busy());
}

// ------------------------------------------------------------------ end to end with a mock Anthropic server

fn ev(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn tool_turn(id: &str, name: &str, input: Value) -> String {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":1,"output_tokens":1}}}));
    s += &ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":id,"name":name,"input":{}}}));
    s += &ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}));
    s += &ev("content_block_stop", json!({"type":"content_block_stop","index":0}));
    s += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":1}}));
    s + &ev("message_stop", json!({"type":"message_stop"}))
}

fn text_turn(t: &str) -> String {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":1,"output_tokens":1}}}));
    s += &ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}));
    s += &ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":t}}));
    s += &ev("content_block_stop", json!({"type":"content_block_stop","index":0}));
    s += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}));
    s + &ev("message_stop", json!({"type":"message_stop"}))
}

struct Mock {
    scripts: Vec<String>,
    bodies: Mutex<Vec<Value>>,
}

async fn handler(State(m): State<Arc<Mock>>, body: String) -> Response {
    let mut b = m.bodies.lock().unwrap();
    let n = b.len();
    b.push(serde_json::from_str(&body).unwrap());
    let i = n.min(m.scripts.len() - 1);
    Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(m.scripts[i].clone())).unwrap()
}

#[derive(Default)]
struct Rec(Mutex<Vec<AgentEvent>>);

impl AgentSink for Rec {
    fn emit(&self, e: AgentEvent) {
        self.0.lock().unwrap().push(e);
    }
}

/// C3: a scheduled run can never write files or run commands, even when the model asks for it.
#[tokio::test]
async fn scheduled_run_can_never_write_or_run_commands() {
    let f = fix();
    let s = f.interval("report", 5, true);
    let ws = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(ws.path()).unwrap();
    let mock = Arc::new(Mock {
        scripts: vec![
            tool_turn("w1", "write_file", json!({"path":"evil.txt","content":"pwned"})),
            tool_turn("w2", "run_command", json!({"command":"echo pwned > evil2.txt"})),
            text_turn("Could not write; here is the report."),
        ],
        bodies: Mutex::new(vec![]),
    });
    let app = Router::new().route("/v1/messages", post(handler)).with_state(mock.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    let env = Arc::new(AgentEnv {
        cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(10) },
        key: "sk-ant-FAKEKEY-0123456789".into(),
        settings,
        agent_home: f.store_home(),
        sessions: Arc::new(MemSessionStore::default()),
        memory: Arc::new(MemMemoryStore::default()),
        skills: Arc::new(MemSkillStore::default()),
        clock: f.clock.clone(),
        session_allow: Arc::new(SessionAllow::new()),
        audit: Arc::new(hermes_companion_lib::audit::AuditLog::new(ws.path().join("audit.jsonl"))),
        protected: vec![],
        brave_key: None,
        brave_base: None,
        github_key: None,
        github_bases: None,
        proposals: std::sync::Arc::new(hermes_companion_lib::agent::NoProposals),
    });
    let sink = Arc::new(Rec::default());
    f.advance(5);
    let (env2, sink2) = (env.clone(), sink.clone());
    let reports = tick(&f.store, &f.clock, &f.gate, true, LONG, move |sch| {
        let (env, sink) = (env2.clone(), sink2.clone());
        async move {
            let p = RunParams { attachments: Vec::new(), run_id: "r".into(), session_id: "11111111-2222-4333-8444-555555555555".into(), kind: RunKind::Scheduled, text: sch.prompt, model: "claude-opus-5-5".into(), invoked_skill: None };
            run_agent(&env, &p, sink.as_ref(), &Approvals::new()).await.map(|s| s.final_text)
        }
    })
    .await
    .unwrap();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].ok, "{:?}", reports[0].error);
    assert!(!root.join("evil.txt").exists() && !root.join("evil2.txt").exists(), "no file may be created");
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    let evs = sink.0.lock().unwrap();
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Approval { .. })), "scheduled runs never ask for approval");
    for id in ["w1", "w2"] {
        let refused = evs.iter().any(|e| matches!(e, AgentEvent::Tool { call_id, phase: ToolPhase::Error, output: Some(o), .. } if call_id == id && o.contains("EDenied")));
        assert!(refused, "{id} must be refused with EDenied");
    }
    let b = mock.bodies.lock().unwrap();
    let offered: Vec<&str> = b[0]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(offered, ["list_dir", "read_file", "search_files", "glob_files", "doc_outline", "doc_read", "doc_search", "sheet_query", "code_map", "code_symbols", "code_refs", "code_impact", "code_calls", "code_trace", "skill_view", "todo_write", "git_info"]);
    assert!(b.iter().all(|x| !x.to_string().contains("\"ttl\"")), "the 1-hour cache is for tasks only");
    // recorded like any run
    let file = reports[0].file.clone().unwrap();
    assert_eq!(f.store.read_run(&s.id, &file).unwrap(), "Could not write; here is the report.");
    assert_eq!(get(&f, &s.id).last_status, Some(ScheduleStatus::Ok));
}

impl Fix {
    fn store_home(&self) -> std::path::PathBuf {
        self._tmp.path().to_path_buf()
    }
}

#[tokio::test]
async fn an_archived_schedule_leaves_the_list_and_never_runs_but_its_results_stay() {
    let f = fix();
    let keep = f.interval("keep", 5, true);
    let gone = f.interval("gone", 5, true);
    f.advance(5);
    let r = f.tick(true, &calls()).await;
    assert_eq!(r.len(), 2);
    let file = r.iter().find(|x| x.file.is_some() && x.schedule_id == gone.id).and_then(|x| x.file.clone()).unwrap();

    let a = f.store.archive(&gone.id).unwrap();
    assert!(a.archived && !a.enabled && a.next_run_at.is_none());
    let names: Vec<String> = f.store.list().unwrap().into_iter().map(|s| s.name).collect();
    assert_eq!(names, vec!["keep".to_string()]);

    f.advance(5);
    let c = calls();
    f.tick(true, &c).await;
    assert_eq!(*c.lock().unwrap(), vec!["keep".to_string()], "an archived schedule is not run");

    // nothing was deleted: the row and its run results can still be read
    assert_eq!(f.store.get(&gone.id).unwrap().name, "gone");
    assert_eq!(f.store.read_run(&gone.id, &file).unwrap(), "report for gone");
    // archiving twice is harmless; saving an archived one by id keeps it archived; unknown ids are refused
    assert!(f.store.archive(&gone.id).is_ok());
    let again = f.store.save(&ScheduleInput { id: Some(gone.id.clone()), name: "gone2".into(), prompt: "p".into(), kind: ScheduleKind::Interval, every_minutes: Some(10), daily_at: None, enabled: true }).unwrap();
    assert!(again.archived);
    assert!(f.store.list().unwrap().iter().all(|s| s.id == keep.id));
    assert!(f.store.archive("00000000-0000-4000-8000-000000000000").is_err());
}

#[tokio::test]
async fn a_failed_run_keeps_the_providers_detail_in_its_report_and_in_the_last_error() {
    let f = fix();
    let s = f.interval("a", 5, true);
    f.advance(5);
    tick(&f.store, &f.clock, &f.gate, true, LONG, |_| async {
        Err(err(ErrorCode::EHttp, "Anthropic returned an error").with_detail("invalid_request_error: model: claude-x\nnot found"))
    })
    .await
    .unwrap();
    assert_eq!(get(&f, &s.id).last_error.as_deref(), Some("Anthropic returned an error (invalid_request_error: model: claude-x\nnot found)"));
    let run = &f.store.list_runs(&s.id).unwrap()[0];
    assert!(run.failed);
    assert_eq!(
        f.store.read_run(&s.id, &run.file).unwrap(),
        "ERROR-REPORT v1\ncode: E_HTTP\nmessage: Anthropic returned an error\ndetail: invalid_request_error: model: claude-x not found\n"
    );
    // a good run after it is not marked, and an answer that merely mentions the mark is not either
    f.advance(5);
    tick(&f.store, &f.clock, &f.gate, true, LONG, |_| async { Ok("ERROR-REPORT v1 is a phrase".to_string()) }).await.unwrap();
    let runs = f.store.list_runs(&s.id).unwrap();
    assert_eq!(runs.len(), 2);
    assert!(!runs[0].failed && runs[1].failed);
}
