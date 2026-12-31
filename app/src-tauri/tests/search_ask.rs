//! `ask_user` and `web_search` (Brave client tool and Anthropic server tool), against in-process mock servers.
//! No real network: Anthropic and Brave are axum servers on 127.0.0.1:0.

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use hermes_companion_lib::agent::approval::{Answers, Approvals, SessionAllow, MAX_ANSWER_CHARS};
use hermes_companion_lib::agent::context;
use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use hermes_companion_lib::agent::search::{brave_search, format_results};
use hermes_companion_lib::agent::tools::{self, parse_question, parse_web_search};
use hermes_companion_lib::agent::{run_agent, to_wire, AgentEnv, AgentEvent, AgentSink, RunKind, RunParams, RunSummary, SessionStore, DENIED_TEXT};
use hermes_companion_lib::anthropic::{build_turn_body, AnthropicConfig, TurnRequest};
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SESSION: &str = "11111111-2222-4333-8444-555555555555";
const FAKE_KEY: &str = "sk-ant-FAKEKEY-0123456789";
const BRAVE_KEY: &str = "BSA-brave-SECRET-0123456789";

// ------------------------------------------------------------------ mock Anthropic

enum B {
    Text(&'static str),
    Tool(&'static str, &'static str, Value),
    /// `server_tool_use` with streamed input.
    Server(&'static str, Value),
    /// A complete block as received (web_search_tool_result).
    Raw(Value),
}

fn ev(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn split_json(i: usize, input: &Value) -> String {
    let j = input.to_string();
    let mid = (j.len() / 2..j.len()).find(|m| j.is_char_boundary(*m)).unwrap_or(j.len());
    let mut s = String::new();
    for part in [&j[..mid], &j[mid..]] {
        s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":part}}));
    }
    s
}

fn turn(blocks: Vec<B>, stop: &str) -> String {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}));
    for (i, b) in blocks.iter().enumerate() {
        match b {
            B::Text(t) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"text","text":"","citations":null}}));
                s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":t}}));
                s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"citations_delta","citation":{"type":"web_search_result_location","url":"https://e.example","title":"E","cited_text":"c","encrypted_index":"ei"}}}));
            }
            B::Tool(id, name, input) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":id,"name":name,"input":{}}}));
                s += &split_json(i, input);
            }
            B::Server(id, input) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"server_tool_use","id":id,"name":"web_search","input":{}}}));
                s += &split_json(i, input);
            }
            B::Raw(block) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":block}));
            }
        }
        s += &ev("content_block_stop", json!({"type":"content_block_stop","index":i}));
    }
    s += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":5}}));
    s += &ev("message_stop", json!({"type":"message_stop"}));
    s
}

fn tool_turn(id: &'static str, name: &'static str, input: Value) -> String {
    turn(vec![B::Tool(id, name, input)], "tool_use")
}

fn text_turn(t: &'static str) -> String {
    turn(vec![B::Text(t)], "end_turn")
}

#[derive(Default)]
struct MockState {
    scripts: Vec<String>,
    bodies: Mutex<Vec<Value>>,
}

async fn mock_handler(State(m): State<Arc<MockState>>, body: String) -> Response {
    let mut bodies = m.bodies.lock().unwrap();
    let n = bodies.len();
    bodies.push(serde_json::from_str(&body).unwrap());
    let idx = n.min(m.scripts.len() - 1);
    Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(m.scripts[idx].clone())).unwrap()
}

// ------------------------------------------------------------------ mock Brave

#[derive(Default)]
struct BraveState {
    status: Mutex<u16>,
    body: Mutex<String>,
    /// (X-Subscription-Token, Accept, raw query) per request.
    seen: Mutex<Vec<(String, String, String)>>,
}

async fn brave_handler(State(b): State<Arc<BraveState>>, headers: axum::http::HeaderMap, uri: axum::http::Uri) -> Response {
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    b.seen.lock().unwrap().push((h("x-subscription-token"), h("accept"), uri.query().unwrap_or("").to_string()));
    let status = *b.status.lock().unwrap();
    let body = b.body.lock().unwrap().clone();
    Response::builder().status(StatusCode::from_u16(status).unwrap()).header("content-type", "application/json").body(Body::from(body)).unwrap()
}

async fn brave_mock(status: u16, body: Value) -> (String, Arc<BraveState>) {
    let st = Arc::new(BraveState { status: Mutex::new(status), body: Mutex::new(body.to_string()), seen: Mutex::new(vec![]) });
    let app = Router::new().route("/res/v1/web/search", get(brave_handler)).with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), st)
}

fn brave_results(n: usize) -> Value {
    let rs: Vec<Value> = (0..n).map(|i| json!({"title":format!("Title {i}"),"url":format!("https://r.example/{i}"),"description":format!("desc <strong>{i}</strong>")})).collect();
    json!({"web":{"results":rs}})
}

// ------------------------------------------------------------------ recording sink

type Reactor = Arc<dyn Fn(&AgentEvent, &Approvals) + Send + Sync>;

struct RecSink {
    events: Mutex<Vec<AgentEvent>>,
    approvals: Arc<Approvals>,
    react: Mutex<Reactor>,
}

impl AgentSink for RecSink {
    fn emit(&self, e: AgentEvent) {
        self.events.lock().unwrap().push(e.clone());
        let r = self.react.lock().unwrap().clone();
        r(&e, &self.approvals);
    }
}

impl RecSink {
    fn evs(&self) -> Vec<AgentEvent> {
        self.events.lock().unwrap().clone()
    }
    fn set(&self, f: impl Fn(&AgentEvent, &Approvals) + Send + Sync + 'static) {
        *self.react.lock().unwrap() = Arc::new(f);
    }
    fn approvals_seen(&self) -> usize {
        self.evs().iter().filter(|e| matches!(e, AgentEvent::Approval { .. })).count()
    }
    fn questions(&self) -> Vec<(String, String, Vec<String>)> {
        self.evs()
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Question { call_id, question, options } => Some((call_id.clone(), question.clone(), options.clone())),
                _ => None,
            })
            .collect()
    }
    fn wire_dump(&self) -> String {
        self.evs().iter().map(|e| to_wire("run", "t", e).1.to_string()).collect::<Vec<_>>().join("\n")
    }
}

/// Approve every approval once.
fn approve_all() -> impl Fn(&AgentEvent, &Approvals) + Send + Sync {
    |e, a| {
        if let AgentEvent::Approval { call_id, .. } = e {
            assert!(a.resolve(call_id, ApprovalDecision::Once));
        }
    }
}

// ------------------------------------------------------------------ fixture

struct Fix {
    _tmp: tempfile::TempDir,
    env: AgentEnv,
    sessions: Arc<MemSessionStore>,
    approvals: Arc<Approvals>,
    sink: Arc<RecSink>,
    mock: Arc<MockState>,
    audit: Arc<hermes_companion_lib::audit::AuditLog>,
}

async fn fixture(scripts: Vec<String>, brave: Option<(&str, &str)>, tweak: impl FnOnce(&mut AppSettings)) -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let home = tmp.path().join("agent");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let home = std::fs::canonicalize(&home).unwrap();
    let mock = Arc::new(MockState { scripts, bodies: Mutex::new(vec![]) });
    let app = Router::new().route("/v1/messages", post(mock_handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    tweak(&mut settings);
    let sessions = Arc::new(MemSessionStore::default());
    let approvals = Arc::new(Approvals::new());
    let sink = Arc::new(RecSink { events: Mutex::new(vec![]), approvals: approvals.clone(), react: Mutex::new(Arc::new(approve_all())) });
    let audit = Arc::new(hermes_companion_lib::audit::AuditLog::new(tmp.path().join("audit").join("audit.jsonl")));
    let env = AgentEnv {
        cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(10) },
        key: FAKE_KEY.to_string(),
        settings,
        agent_home: home,
        sessions: sessions.clone(),
        memory: Arc::new(MemMemoryStore::default()),
        skills: Arc::new(MemSkillStore::default()),
        clock: Arc::new(chrono::Local::now),
        session_allow: Arc::new(SessionAllow::new()),
        audit: audit.clone(),
        protected: vec![],
        brave_key: brave.map(|b| b.0.to_string()),
        brave_base: brave.map(|b| b.1.to_string()),
        github_key: None,
        github_bases: None,
        proposals: std::sync::Arc::new(hermes_companion_lib::agent::NoProposals),
    };
    Fix { _tmp: tmp, env, sessions, approvals, sink, mock, audit }
}

fn params(kind: RunKind, text: &str) -> RunParams {
    RunParams { attachments: Vec::new(), run_id: "run-1".into(), session_id: SESSION.into(), kind, text: text.into(), model: "claude-opus-5-5".into(), invoked_skill: None }
}

async fn run_kind(f: &Fix, kind: RunKind, text: &str) -> CmdResult<RunSummary> {
    run_agent(&f.env, &params(kind, text), f.sink.as_ref(), f.approvals.as_ref()).await
}

async fn run(f: &Fix, text: &str) -> CmdResult<RunSummary> {
    run_kind(f, RunKind::Interactive, text).await
}

fn bodies(f: &Fix) -> Vec<Value> {
    f.mock.bodies.lock().unwrap().clone()
}

fn last_results(body: &Value) -> Vec<Value> {
    body["messages"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap().clone()
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"].as_array().map(|t| t.iter().filter_map(|x| x["name"].as_str().map(|s| s.to_string())).collect()).unwrap_or_default()
}

fn has_server_search(body: &Value) -> bool {
    body["tools"].as_array().map(|t| t.iter().any(|x| x["type"] == "web_search_20250305")).unwrap_or(false)
}

fn has_client_search(body: &Value) -> bool {
    body["tools"].as_array().map(|t| t.iter().any(|x| x["name"] == "web_search" && x.get("input_schema").is_some())).unwrap_or(false)
}

/// Answer every question with `text` as soon as it is announced.
fn answer_with(text: &'static str) -> impl Fn(&AgentEvent, &Approvals) + Send + Sync {
    move |e, a| {
        if let AgentEvent::Question { call_id, .. } = e {
            assert!(a.answers.answer(call_id, text), "the question was registered before the event");
        }
    }
}

// ================================================================== ask_user

#[tokio::test]
async fn ask_user_round_trip_with_mock_anthropic_and_registry_answer() {
    let f = fixture(
        vec![tool_turn("t1", "ask_user", json!({"question":"Which color?","options":["red","blue"]})), text_turn("Blue it is.")],
        None,
        |_| {},
    )
    .await;
    f.sink.set(answer_with("blue"));
    let r = run(&f, "pick one").await.unwrap();
    assert_eq!(r.final_text, "Blue it is.");
    let qs = f.sink.questions();
    assert_eq!(qs, vec![("t1".to_string(), "Which color?".to_string(), vec!["red".to_string(), "blue".to_string()])]);
    // Status: awaitingInput is announced after the question and left again.
    let statuses: Vec<RunState> = f.sink.evs().iter().filter_map(|e| if let AgentEvent::Status(s) = e { Some(*s) } else { None }).collect();
    let i = statuses.iter().position(|s| *s == RunState::AwaitingInput).expect("awaitingInput");
    assert_eq!(statuses[i + 1], RunState::Streaming);
    // The answer is the tool result of the second request.
    let res = last_results(&bodies(&f)[1]);
    assert_eq!(res[0]["tool_use_id"], "t1");
    assert_eq!(res[0]["content"], "User answered: blue");
    assert!(res[0].get("is_error").is_none());
    // No approval, nothing audited for a question.
    assert_eq!(f.sink.approvals_seen(), 0);
    assert!(f.audit.read_all().unwrap().is_empty());
    // Wire shape.
    let (name, v) = to_wire("run-1", "t", &AgentEvent::Question { call_id: "c".into(), question: "q".into(), options: vec!["a".into()] });
    assert_eq!(name, "agent:question");
    assert_eq!(v, json!({"runId":"run-1","callId":"c","question":"q","options":["a"]}));
    let (_, v) = to_wire("r", "t", &AgentEvent::Status(RunState::AwaitingInput));
    assert_eq!(v["state"], "awaitingInput");
}

#[tokio::test]
async fn ask_user_answer_is_clipped_to_4000_chars() {
    let f = fixture(vec![tool_turn("t1", "ask_user", json!({"question":"Say something long"})), text_turn("ok")], None, |_| {}).await;
    f.sink.set(|e, a| {
        if let AgentEvent::Question { call_id, .. } = e {
            assert!(a.answers.answer(call_id, &"é".repeat(10_000)));
        }
    });
    run(&f, "go").await.unwrap();
    let content = last_results(&bodies(&f)[1])[0]["content"].as_str().unwrap().to_string();
    assert_eq!(content, format!("User answered: {}\n[answer truncated]", "é".repeat(MAX_ANSWER_CHARS)));
    // The registry clips too, and a second answer for the same call is refused.
    let a = Answers::new();
    let rx = a.register("x");
    assert!(a.answer("x", &"z".repeat(5000)));
    assert_eq!(rx.await.unwrap().chars().count(), MAX_ANSWER_CHARS);
    assert!(!a.answer("x", "again"));
    assert!(!a.answer("unknown", "x"));
}

#[tokio::test]
async fn stop_while_waiting_wakes_the_loop_with_a_cancelled_result() {
    let f = fixture(vec![tool_turn("t1", "ask_user", json!({"question":"Continue?"})), text_turn("Stopped waiting.")], None, |_| {}).await;
    // Stop = approvals.clear(): the pending question is dropped as soon as it was announced.
    f.sink.set(|e, a| {
        if matches!(e, AgentEvent::Question { .. }) {
            a.clear();
        }
    });
    let r = run(&f, "go").await.unwrap();
    assert_eq!(r.final_text, "Stopped waiting.");
    let res = last_results(&bodies(&f)[1]);
    assert_eq!(res[0]["content"], "No answer (cancelled)");
    assert_eq!(res[0]["is_error"], true);
    assert_eq!(f.approvals.answers.pending_count(), 0);
}

#[tokio::test]
async fn aborting_the_run_task_while_waiting_leaves_nothing_pending() {
    let f = Arc::new(fixture(vec![tool_turn("t1", "ask_user", json!({"question":"Anyone?"}))], None, |_| {}).await);
    f.sink.set(|_, _| {}); // nobody answers
    let f2 = f.clone();
    let task = tokio::spawn(async move { run(&f2, "go").await });
    for _ in 0..200 {
        if !f.sink.questions().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(f.sink.questions().len(), 1, "the run is waiting");
    assert_eq!(f.approvals.answers.pending_count(), 1);
    task.abort();
    let _ = task.await;
    assert_eq!(f.approvals.answers.pending_count(), 0, "dropping the run drops the wait");
}

#[tokio::test]
async fn run_end_drops_any_pending_question() {
    let f = fixture(vec![text_turn("hello")], None, |_| {}).await;
    let rx = f.approvals.answers.register("leftover");
    run(&f, "hi").await.unwrap();
    assert_eq!(f.approvals.answers.pending_count(), 0);
    assert!(rx.await.is_err(), "the sender was dropped when the run ended");
}

#[tokio::test]
async fn scheduled_run_has_no_ask_user_web_search_or_server_tool() {
    // Even with a Brave key and web search enabled.
    let (base, _b) = brave_mock(200, brave_results(1)).await;
    let f = fixture(vec![tool_turn("t1", "ask_user", json!({"question":"hi?"})), text_turn("done")], Some((BRAVE_KEY, &base)), |_| {}).await;
    let r = run_kind(&f, RunKind::Scheduled, "go").await.unwrap();
    assert_eq!(r.final_text, "done");
    let b = bodies(&f);
    let names = tool_names(&b[0]);
    assert!(!names.contains(&"ask_user".to_string()) && !names.contains(&"web_search".to_string()), "{names:?}");
    assert!(!has_server_search(&b[0]));
    // A call to it anyway is refused as an unavailable tool, never a question.
    let res = last_results(&b[1]);
    assert_eq!(res[0]["is_error"], true);
    assert!(res[0]["content"].as_str().unwrap().contains("not available"));
    assert!(f.sink.questions().is_empty());
    // And without a Brave key the Anthropic server tool is not offered either.
    let f = fixture(vec![text_turn("done")], None, |_| {}).await;
    run_kind(&f, RunKind::Scheduled, "go").await.unwrap();
    assert!(!has_server_search(&bodies(&f)[0]));
    assert!(tools::server_tools(RunKind::Scheduled, &default_settings(), false).is_empty());
}

#[test]
fn ask_user_options_validation() {
    let ok = parse_question(&json!({"question":"Q?","options":["a","b","c","d","e","f"]})).unwrap();
    assert_eq!(ok.1.len(), 6);
    assert!(parse_question(&json!({"question":"Q?"})).unwrap().1.is_empty());
    assert!(parse_question(&json!({"question":"Q?","options":null})).unwrap().1.is_empty());
    assert!(parse_question(&json!({"question":"Q?","options":["1","2","3","4","5","6","7"]})).is_err());
    assert!(parse_question(&json!({"question":"Q?","options":["x".repeat(81)]})).is_err());
    assert!(parse_question(&json!({"question":"Q?","options":["x".repeat(80)]})).is_ok());
    assert!(parse_question(&json!({"question":"Q?","options":[""]})).is_err());
    assert!(parse_question(&json!({"question":"Q?","options":[1]})).is_err());
    assert!(parse_question(&json!({"question":"Q?","options":"a"})).is_err());
    assert!(parse_question(&json!({"question":""})).is_err());
    assert!(parse_question(&json!({"question":"   "})).is_err());
    assert!(parse_question(&json!({"question":"q".repeat(1001)})).is_err());
    assert!(parse_question(&json!({"question":"q".repeat(1000)})).is_ok());
    assert!(parse_question(&json!({})).is_err());
}

#[tokio::test]
async fn invalid_ask_user_input_is_a_tool_error_and_the_run_continues() {
    let f = fixture(vec![tool_turn("t1", "ask_user", json!({"question":"Q?","options":["1","2","3","4","5","6","7"]})), text_turn("fine")], None, |_| {}).await;
    run(&f, "go").await.unwrap();
    assert!(f.sink.questions().is_empty());
    assert_eq!(last_results(&bodies(&f)[1])[0]["is_error"], true);
}

// ================================================================== brave_search

#[tokio::test]
async fn brave_search_parses_results_sends_header_and_caps_count() {
    let (base, st) = brave_mock(200, brave_results(15)).await;
    let o = brave_search(&base, BRAVE_KEY, "rust & tauri ünï?", 3).await.unwrap();
    assert_eq!(o.count, 3);
    assert_eq!(o.text, "1. Title 0\n   https://r.example/0\n   desc 0\n2. Title 1\n   https://r.example/1\n   desc 1\n3. Title 2\n   https://r.example/2\n   desc 2");
    assert!(!o.text.contains(BRAVE_KEY));
    let seen = st.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, BRAVE_KEY, "X-Subscription-Token header");
    assert_eq!(seen[0].1, "application/json");
    assert!(seen[0].2.contains("count=3"), "{}", seen[0].2);
    assert!(seen[0].2.contains("q=rust+%26+tauri") || seen[0].2.contains("q=rust%20%26%20tauri"), "query is URL-encoded: {}", seen[0].2);
    // count is clamped to 1..=10 and results are capped even if the server returns more.
    let o = brave_search(&base, BRAVE_KEY, "x", 99).await.unwrap();
    assert_eq!(o.count, 10);
    assert!(st.seen.lock().unwrap()[1].2.contains("count=10"));
}

#[tokio::test]
async fn brave_search_output_is_capped_at_20000_chars() {
    let big = "w".repeat(1000);
    let rs: Vec<Value> = (0..10).map(|i| json!({"title":"t".repeat(300),"url":format!("https://r.example/{i}/{}", "u".repeat(900)),"description":big.clone()})).collect();
    let (base, _s) = brave_mock(200, json!({"web":{"results":rs}})).await;
    let o = brave_search(&base, BRAVE_KEY, "x", 10).await.unwrap();
    assert!(o.text.chars().count() <= 20_000 + 20);
    assert_eq!(format_results(&json!({}), 5).text, "no results");
}

#[tokio::test]
async fn brave_search_maps_401_403_429_and_other_statuses_without_leaking_the_key() {
    for (status, body, needle, code) in [
        (401, format!("{{\"error\":\"bad token {BRAVE_KEY}\"}}"), "Brave key rejected", ErrorCode::EAuth),
        (403, "{}".to_string(), "Brave key rejected", ErrorCode::EAuth),
        (429, "{}".to_string(), "rate limited", ErrorCode::EBusy),
        (500, format!("boom {BRAVE_KEY}"), "HTTP 500", ErrorCode::EHttp),
    ] {
        let (base, _s) = brave_mock(status, Value::String(body)).await;
        let e = brave_search(&base, BRAVE_KEY, "x", 5).await.unwrap_err();
        assert_eq!(e.code, code, "{status}");
        assert!(e.message.contains(needle), "{status}: {}", e.message);
        let all = format!("{} {}", e.message, e.detail.clone().unwrap_or_default());
        assert!(!all.contains(BRAVE_KEY), "{status}: key leaked: {all}");
    }
}

#[tokio::test]
async fn brave_search_does_not_follow_redirects() {
    let app = Router::new().route(
        "/res/v1/web/search",
        get(|| async { Response::builder().status(302).header("location", "http://127.0.0.1:1/steal").body(Body::empty()).unwrap() }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let e = brave_search(&format!("http://127.0.0.1:{port}"), BRAVE_KEY, "x", 5).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EHttp);
    assert!(e.message.contains("302"));
}

#[test]
fn web_search_input_validation() {
    assert_eq!(parse_web_search(&json!({"query":"  hello  "})).unwrap(), ("hello".to_string(), 5));
    assert_eq!(parse_web_search(&json!({"query":"q","count":10})).unwrap().1, 10);
    for bad in [json!({"query":""}), json!({"query":"  "}), json!({"query":"q".repeat(301)}), json!({"query":"q","count":0}), json!({"query":"q","count":11}), json!({"query":"q","count":"3"}), json!({"count":3})] {
        assert!(parse_web_search(&bad).is_err(), "{bad}");
    }
    assert!(parse_web_search(&json!({"query":"q".repeat(300)})).is_ok());
}

// ================================================================== web_search through the loop

fn search_call(id: &'static str, q: &str, count: Option<u32>) -> String {
    let mut input = json!({"query": q});
    if let Some(c) = count {
        input["count"] = json!(c);
    }
    tool_turn(id, "web_search", input)
}

#[tokio::test]
async fn web_search_needs_approval_and_deny_never_reaches_brave() {
    let (base, st) = brave_mock(200, brave_results(2)).await;
    let f = fixture(vec![search_call("t1", "private query", None), text_turn("ok")], Some((BRAVE_KEY, &base)), |_| {}).await;
    f.sink.set(|e, a| {
        if let AgentEvent::Approval { call_id, name, summary, .. } = e {
            assert_eq!(name, "web_search");
            assert_eq!(summary, "Search: private query");
            assert!(a.resolve(call_id, ApprovalDecision::Deny));
        }
    });
    run(&f, "search").await.unwrap();
    assert_eq!(f.sink.approvals_seen(), 1);
    assert!(st.seen.lock().unwrap().is_empty(), "denied: no request to Brave");
    assert_eq!(last_results(&bodies(&f)[1])[0]["content"], DENIED_TEXT);
    let entries = f.audit.read_all().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].action, AuditAction::AgentDenied);
    assert!(entries[0].reason.as_deref().unwrap().contains("web_search private query"));
}

#[tokio::test]
async fn web_search_session_allow_covers_every_query_in_the_session() {
    let (base, st) = brave_mock(200, brave_results(2)).await;
    let f = fixture(
        vec![
            search_call("t1", "alpha", Some(3)),
            search_call("t2", "alpha", Some(7)), // same query, other count: still allowed
            search_call("t3", "alpha beta", None), // other query: also allowed (the allowance is per tool)
            text_turn("done"),
        ],
        Some((BRAVE_KEY, &base)),
        |_| {},
    )
    .await;
    f.sink.set(|e, a| {
        if let AgentEvent::Approval { call_id, .. } = e {
            assert!(a.resolve(call_id, ApprovalDecision::Session));
        }
    });
    run(&f, "search").await.unwrap();
    assert_eq!(f.sink.approvals_seen(), 1, "asked once; later searches of the session are allowed");
    assert_eq!(st.seen.lock().unwrap().len(), 3);
    // Another session id would not share the allowance.
    assert!(!f.env.session_allow.is_allowed("22222222-2222-4333-8444-555555555555", &tools::session_key("web_search", &json!({"query":"alpha"}))));
    assert_eq!(tools::session_key("web_search", &json!({"query":" alpha ","count":9})), tools::session_key("web_search", &json!({"query":"alpha"})));
    assert_eq!(tools::session_key("web_search", &json!({"query":"alpha"})), tools::session_key("web_search", &json!({"query":"alpha beta"})));
}

#[tokio::test]
async fn web_search_audit_has_intent_and_result_and_no_key_anywhere() {
    let (base, st) = brave_mock(200, brave_results(4)).await;
    let long_query: String = format!("what is {}", "x".repeat(400)).chars().take(300).collect();
    let f = fixture(vec![search_call("t1", "weather in Hanoi", Some(4)), search_call("t2", Box::leak(long_query.clone().into_boxed_str()), None), text_turn("done")], Some((BRAVE_KEY, &base)), |_| {}).await;
    run(&f, "search").await.unwrap();
    assert_eq!(st.seen.lock().unwrap().len(), 2);
    let entries = f.audit.read_all().unwrap();
    let search: Vec<_> = entries.iter().filter(|e| e.action == AuditAction::AgentSearch).collect();
    assert_eq!(search.len(), 4, "intent + result for each call");
    assert!(search[0].message.as_deref().unwrap().starts_with("intent"));
    assert_eq!(search[0].reason.as_deref(), Some("web_search weather in Hanoi"));
    assert_eq!(search[1].message.as_deref(), Some("4 result(s)"));
    assert!(search.iter().all(|e| e.actor == "agent" && e.result == AuditResult::Ok));
    let clipped = search[2].reason.as_deref().unwrap();
    assert!(clipped.chars().count() <= "web_search ".len() + 201, "query clipped to 200 chars: {}", clipped.chars().count());
    // The key is nowhere: audit file, events, tool results sent to the model, saved session.
    let audit_file = std::fs::read_to_string(f.audit.path()).unwrap();
    assert!(!audit_file.contains(BRAVE_KEY));
    assert!(!f.sink.wire_dump().contains(BRAVE_KEY));
    assert!(!serde_json::to_string(&bodies(&f)).unwrap().contains(BRAVE_KEY));
    assert!(!serde_json::to_string(&f.sessions.load(SESSION).unwrap().unwrap()).unwrap().contains(BRAVE_KEY));
    // The result text reached the model as an untrusted tool result.
    let res = last_results(&bodies(&f)[1]);
    assert!(res[0]["content"].as_str().unwrap().starts_with("1. Title 0\n   https://r.example/0"));
}

#[tokio::test]
async fn web_search_failure_is_audited_and_the_key_stays_out_of_events() {
    let (base, _st) = brave_mock(401, Value::String(format!("rejected {BRAVE_KEY}"))).await;
    let f = fixture(vec![search_call("t1", "q", None), text_turn("done")], Some((BRAVE_KEY, &base)), |_| {}).await;
    run(&f, "search").await.unwrap();
    let res = last_results(&bodies(&f)[1]);
    assert_eq!(res[0]["is_error"], true);
    assert!(res[0]["content"].as_str().unwrap().contains("Brave key rejected"));
    let entries = f.audit.read_all().unwrap();
    let search: Vec<_> = entries.iter().filter(|e| e.action == AuditAction::AgentSearch).collect();
    assert_eq!(search.len(), 2);
    assert_eq!(search[1].result, AuditResult::Error);
    assert_eq!(search[1].error_code, Some(ErrorCode::EAuth));
    assert!(!std::fs::read_to_string(f.audit.path()).unwrap().contains(BRAVE_KEY));
    assert!(!f.sink.wire_dump().contains(BRAVE_KEY));
}

#[tokio::test]
async fn audit_failure_before_the_search_blocks_the_request() {
    let (base, st) = brave_mock(200, brave_results(1)).await;
    let f = fixture(vec![search_call("t1", "q", None), text_turn("done")], Some((BRAVE_KEY, &base)), |_| {}).await;
    f.audit.set_fail_after(Some(0));
    run(&f, "search").await.unwrap();
    assert!(st.seen.lock().unwrap().is_empty(), "no intent entry, no request");
    assert_eq!(last_results(&bodies(&f)[1])[0]["is_error"], true);
}

// ================================================================== which search tool is offered

#[tokio::test]
async fn brave_key_present_offers_client_tool_and_no_server_tool() {
    let (base, _s) = brave_mock(200, brave_results(1)).await;
    let f = fixture(vec![text_turn("hi")], Some((BRAVE_KEY, &base)), |_| {}).await;
    run(&f, "hi").await.unwrap();
    let b = &bodies(&f)[0];
    assert!(has_client_search(b));
    assert!(!has_server_search(b));
    assert!(tool_names(b).contains(&"ask_user".to_string()));
    assert!(!b.to_string().contains(BRAVE_KEY));
    // A blank key counts as absent.
    let f = fixture(vec![text_turn("hi")], Some(("  ", &base)), |_| {}).await;
    run(&f, "hi").await.unwrap();
    assert!(has_server_search(&bodies(&f)[0]) && !has_client_search(&bodies(&f)[0]));
}

#[tokio::test]
async fn no_brave_key_offers_the_anthropic_server_tool_only() {
    let f = fixture(vec![text_turn("hi")], None, |_| {}).await;
    run(&f, "hi").await.unwrap();
    let b = &bodies(&f)[0];
    assert!(has_server_search(b));
    assert!(!has_client_search(b));
    let server = b["tools"].as_array().unwrap().iter().find(|t| t["type"] == "web_search_20250305").unwrap().clone();
    assert_eq!(server, json!({"type":"web_search_20250305","name":"web_search","max_uses":5}), "no cache_control on the server tool");
    // The cache breakpoint sits on the last client tool.
    let tools = b["tools"].as_array().unwrap();
    assert_eq!(tools.last().unwrap()["cache_control"]["type"], "ephemeral");
    assert!(tools.last().unwrap().get("input_schema").is_some());
    assert_eq!(b.to_string().matches("cache_control").count(), 3);
    for k in ["temperature", "top_p", "top_k", "thinking", "tool_choice"] {
        assert!(b.get(k).is_none());
    }
}

#[tokio::test]
async fn web_search_disabled_offers_neither_tool() {
    let (base, _s) = brave_mock(200, brave_results(1)).await;
    for brave in [None, Some((BRAVE_KEY, base.as_str()))] {
        let f = fixture(vec![search_call("t1", "q", None), text_turn("done")], brave, |s| s.web_search_enabled = false).await;
        run(&f, "hi").await.unwrap();
        let b = bodies(&f);
        assert!(!has_client_search(&b[0]) && !has_server_search(&b[0]));
        // A call anyway is refused with the settings reason.
        let res = last_results(&b[1]);
        assert_eq!(res[0]["is_error"], true);
        assert!(res[0]["content"].as_str().unwrap().contains("disabled in Settings"));
    }
}

// ================================================================== server tool blocks

fn server_blocks() -> Vec<B> {
    vec![
        B::Text("Let me search."),
        B::Server("srvtoolu_01", json!({"query":"tauri 2 release notes"})),
        B::Raw(json!({"type":"web_search_tool_result","tool_use_id":"srvtoolu_01","content":[
            {"type":"web_search_result","url":"https://e.example","title":"E","encrypted_content":"EqgfCioIARgB","page_age":"April 30, 2025"}
        ]})),
        B::Text("Found it."),
        B::Tool("t1", "list_dir", json!({"path": "."})),
    ]
}

fn expected_assistant_blocks() -> Vec<Value> {
    let cite = json!({"type":"web_search_result_location","url":"https://e.example","title":"E","cited_text":"c","encrypted_index":"ei"});
    vec![
        json!({"type":"text","text":"Let me search.","citations":[cite.clone()]}),
        json!({"type":"server_tool_use","id":"srvtoolu_01","name":"web_search","input":{"query":"tauri 2 release notes"}}),
        json!({"type":"web_search_tool_result","tool_use_id":"srvtoolu_01","content":[
            {"type":"web_search_result","url":"https://e.example","title":"E","encrypted_content":"EqgfCioIARgB","page_age":"April 30, 2025"}
        ]}),
        json!({"type":"text","text":"Found it.","citations":[cite]}),
        json!({"type":"tool_use","id":"t1","name":"list_dir","input":{"path":"."}}),
    ]
}

#[tokio::test]
async fn server_blocks_are_kept_replayed_byte_identically_and_never_dispatched() {
    let f = fixture(vec![turn(server_blocks(), "tool_use"), text_turn("all done")], None, |_| {}).await;
    let r = run(&f, "search the web").await.unwrap();
    assert_eq!(r.final_text, "all done");
    let b = bodies(&f);
    assert_eq!(b.len(), 2);
    // Second request: the assistant message carries exactly the blocks as received (cache_control only where allowed).
    let msgs = b[1]["messages"].as_array().unwrap();
    let assistant = &msgs[1];
    assert_eq!(assistant["role"], "assistant");
    let got = assistant["content"].as_array().unwrap();
    assert_eq!(got.as_slice(), expected_assistant_blocks().as_slice());
    assert_eq!(serde_json::to_string(got).unwrap(), serde_json::to_string(&expected_assistant_blocks()).unwrap(), "byte-identical");
    // Only the client tool call got a tool_result; the server_tool_use id never did.
    let results = last_results(&b[1]);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["tool_use_id"], "t1");
    assert!(!serde_json::to_string(&results).unwrap().contains("srvtoolu_01"));
    // The executor never saw the server call: it only shows as display events (requested, then done), with no
    // approval and no audit entry.
    let phases: Vec<ToolPhase> = f.sink.evs().iter().filter_map(|e| match e {
        AgentEvent::Tool { call_id, phase, .. } if call_id == "srvtoolu_01" => Some(*phase),
        _ => None,
    }).collect();
    assert_eq!(phases, vec![ToolPhase::Requested, ToolPhase::Done]);
    assert_eq!(f.sink.approvals_seen(), 0);
    assert!(f.audit.read_all().unwrap().is_empty());
    // The saved session holds the same blocks, so a later message replays them unchanged.
    let saved = f.sessions.load(SESSION).unwrap().unwrap();
    assert_eq!(saved[1]["content"], json!(expected_assistant_blocks()));
}

#[tokio::test]
async fn pause_turn_with_server_blocks_continues_without_a_tool_result() {
    let first = turn(
        vec![B::Server("srvtoolu_02", json!({"query":"q"})), B::Raw(json!({"type":"web_search_tool_result","tool_use_id":"srvtoolu_02","content":[]}))],
        "pause_turn",
    );
    let f = fixture(vec![first, text_turn("resumed")], None, |_| {}).await;
    let r = run(&f, "go").await.unwrap();
    assert_eq!(r.final_text, "resumed");
    let b = bodies(&f);
    let msgs = b[1]["messages"].as_array().unwrap();
    assert_eq!(msgs.last().unwrap()["role"], "assistant", "pause_turn: the history is sent back as is, ending in the assistant turn");
    assert_eq!(msgs.last().unwrap()["content"][0]["type"], "server_tool_use");
    assert!(!msgs.last().unwrap()["content"].to_string().contains("cache_control"), "no cache_control on server blocks");
}

#[test]
fn cache_control_never_lands_on_server_blocks() {
    let body = |last: Value| build_turn_body(&TurnRequest { model: "m".into(), system: "S".into(), messages: vec![json!({"role":"user","content":"hi"}), last], system_tail: String::new(), long_ttl: false, tools: vec![] });
    // Only server blocks in the last message: no message breakpoint at all.
    let b = body(json!({"role":"assistant","content":[
        {"type":"server_tool_use","id":"s","name":"web_search","input":{"query":"q"}},
        {"type":"web_search_tool_result","tool_use_id":"s","content":[]}
    ]}));
    assert!(!b["messages"].to_string().contains("cache_control"));
    // A text block before them takes it.
    let b = body(json!({"role":"assistant","content":[
        {"type":"text","text":"a"},
        {"type":"server_tool_use","id":"s","name":"web_search","input":{}},
        {"type":"web_search_tool_result","tool_use_id":"s","content":[]}
    ]}));
    let c = b["messages"][1]["content"].as_array().unwrap();
    assert!(c[0].get("cache_control").is_some() && c[1].get("cache_control").is_none() && c[2].get("cache_control").is_none());
    // The server tool definition never carries it, even when it is the last tool.
    let b = build_turn_body(&TurnRequest {
        model: "m".into(),
        system: String::new(),
        messages: vec![json!({"role":"user","content":"hi"})],
        system_tail: String::new(), long_ttl: false, tools: vec![json!({"name":"a","input_schema":{}}), json!({"type":"web_search_20250305","name":"web_search","max_uses":5})],
    });
    assert_eq!(b["tools"][0]["cache_control"]["type"], "ephemeral");
    assert!(b["tools"][1].get("cache_control").is_none());
    // Only a server tool: no tool breakpoint.
    let b = build_turn_body(&TurnRequest {
        model: "m".into(),
        system: String::new(),
        messages: vec![json!({"role":"user","content":"hi"})],
        system_tail: String::new(), long_ttl: false, tools: vec![json!({"type":"web_search_20250305","name":"web_search","max_uses":5})],
    });
    assert!(b["tools"][0].get("cache_control").is_none());
}

fn web_search_round(id: &str) -> Value {
    json!({"role":"assistant","content":[
        {"type":"server_tool_use","id":id,"name":"web_search","input":{"query":"rust news"}},
        {"type":"web_search_tool_result","tool_use_id":id,"content":[{"type":"web_search_result","url":"https://e.example/a","title":"Article A","encrypted_content":"x"}]},
        {"type":"text","text":"summary"}
    ]})
}

#[test]
fn context_handling_with_server_blocks() {
    // Clearing leaves web_search_tool_result untouched and still clears client tool results.
    let mut m = vec![
        json!({"role":"user","content":"one"}),
        web_search_round("srv1"),
        json!({"role":"user","content":"two"}),
        json!({"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"read_file","input":{}}]}),
        json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"file text"}]}),
        json!({"role":"assistant","content":[{"type":"text","text":"read it"}]}),
        json!({"role":"user","content":"three"}),
        web_search_round("srv2"),
    ];
    let before = m[1].clone();
    let cleared = context::clear_old_tool_results(&mut m, 0);
    assert_eq!(cleared, 1);
    assert_eq!(m[1], before, "server blocks are not tool results and stay as received");
    assert_eq!(m[4]["content"][0]["content"], context::CLEARED);
    assert_eq!(context::clearable_records(&m, 0).len(), 0);
    // Pairing ignores server blocks (they need no tool_result), also in a trailing assistant message.
    assert!(context::check_pairing(&m));
    let mut with_client = m.clone();
    with_client.push(json!({"role":"user","content":"four"}));
    with_client.push(json!({"role":"assistant","content":[
        {"type":"server_tool_use","id":"srv3","name":"web_search","input":{"query":"q"}},
        {"type":"tool_use","id":"t9","name":"read_file","input":{}}
    ]}));
    assert!(!context::check_pairing(&with_client), "the client tool_use still needs its result");
    with_client.push(json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t9","content":"x"}]}));
    assert!(context::check_pairing(&with_client), "a result for the server id is not required");
    // A compaction cut over server blocks keeps a valid history.
    let cut = context::find_cut_with_fallback(&m).expect("a cut exists");
    let next = context::apply_summary(&m, cut, "summary text");
    assert!(context::check_pairing(&next));
    // The transcript renders them as short text.
    let t = context::render_transcript(&m[..3]);
    assert!(t.contains("[web search: rust news]"), "{t}");
    assert!(t.contains("Article A (https://e.example/a)"), "{t}");
    assert!(!t.contains("encrypted"), "{t}");
    let long = json!({"role":"assistant","content":[{"type":"web_search_tool_result","tool_use_id":"s","content":(0..300).map(|i| json!({"type":"web_search_result","url":format!("https://e.example/{i}"),"title":"T".repeat(50)})).collect::<Vec<_>>()}]});
    assert!(context::render_transcript(&[long]).chars().count() < context::TRANSCRIPT_CLIP + 100);
    let err = json!({"role":"assistant","content":[{"type":"web_search_tool_result","tool_use_id":"s","content":{"type":"web_search_tool_result_error","error_code":"max_uses_exceeded"}}]});
    assert!(context::render_transcript(&[err]).contains("max_uses_exceeded"));
}

#[tokio::test]
async fn context_clearing_in_a_run_keeps_server_blocks_and_pairing() {
    // A run over a stored history that contains server blocks: the request stays valid and the blocks stay identical.
    let f = fixture(vec![text_turn("ok")], None, |_| {}).await;
    f.sessions
        .save(
            SESSION,
            "t",
            "m",
            &[json!({"role":"user","content":"earlier"}), web_search_round("srv9"), json!({"role":"user","content":[{"type":"text","text":"x"}]}), json!({"role":"assistant","content":"y"})],
        )
        .unwrap();
    run(&f, "next").await.unwrap();
    let b = bodies(&f);
    let msgs = b[0]["messages"].as_array().unwrap();
    assert_eq!(msgs[1], web_search_round("srv9"));
}

// ================================================================== secrets, settings, registration

#[test]
fn brave_key_slot_names_env_var_and_status_shape() {
    use hermes_companion_lib::secrets::{account, env_var, legacy_env_var, pick_env, status};
    assert_eq!(account(SecretSlotName::BraveKey), "brave-key");
    assert_eq!(env_var(SecretSlotName::BraveKey), "BRAVE_API_KEY");
    assert_eq!(legacy_env_var(SecretSlotName::BraveKey), None);
    assert_eq!(pick_env(SecretSlotName::BraveKey, |n| (n == "BRAVE_API_KEY").then(|| "k".to_string())).as_deref(), Some("k"));
    assert_eq!(pick_env(SecretSlotName::BraveKey, |n| (n == "HERMES_COMPANION_ANTHROPIC_KEY").then(|| "k".to_string())), None);
    assert_eq!(pick_env(SecretSlotName::BraveKey, |_| Some("  ".to_string())), None);
    // Slot names cross the wire in camelCase; the Anthropic slot is unchanged.
    assert_eq!(serde_json::to_value(SecretSlotName::BraveKey).unwrap(), "braveKey");
    assert_eq!(serde_json::from_value::<SecretSlotName>(json!("anthropicKey")).unwrap(), SecretSlotName::AnthropicKey);
    let v = serde_json::to_value(status()).unwrap();
    assert!(v["anthropicKey"]["present"].is_boolean() && v["braveKey"]["present"].is_boolean(), "{v}");
}

#[test]
fn settings_default_true_and_old_files_still_load() {
    assert!(default_settings().web_search_enabled);
    let old: AppSettings = serde_json::from_str(r#"{"anthropicModel":"claude-opus-5-5"}"#).unwrap();
    assert!(old.web_search_enabled);
    let off: AppSettings = serde_json::from_str(r#"{"webSearchEnabled":false}"#).unwrap();
    assert!(!off.web_search_enabled);
    assert_eq!(serde_json::to_value(default_settings()).unwrap()["webSearchEnabled"], true);
    assert_eq!(serde_json::to_value(AuditAction::AgentSearch).unwrap(), "agent_search");
}

/// The Rust side of the TS commandsContract: every command is in the manifest list, the capability and the handler.
#[test]
fn agent_answer_is_registered_in_all_three_places() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let build = std::fs::read_to_string(dir.join("build.rs")).unwrap();
    let caps = std::fs::read_to_string(dir.join("capabilities/default.json")).unwrap();
    let lib = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    assert!(build.contains("\"agent_answer\""));
    assert!(caps.contains("\"allow-agent-answer\""));
    assert!(lib.contains("agent_answer"));
    let toml = std::fs::read_to_string(dir.join("permissions/autogenerated/agent_answer.toml")).unwrap();
    assert!(toml.contains("allow-agent-answer") && toml.contains("deny-agent-answer") && toml.contains("commands.allow = [\"agent_answer\"]"));
    // Same number of commands in all three lists (65 with the CLI sign-in, skill export, file tree and file save, CLI quota, memory-note, tidy, schedule_archive, storage, task, chat-edit and checkpoint commands).
    let n_build = build.matches("\n            \"").count();
    let n_caps = caps.matches("\"allow-").count();
    let handler = lib.split("generate_handler![").nth(1).unwrap().split(']').next().unwrap();
    let n_lib = handler.split(',').filter(|s| !s.trim().is_empty()).count();
    assert_eq!((n_build, n_caps, n_lib), (65, 65, 65));
}

#[test]
fn session_view_shows_server_search_as_a_web_search_tool_card() {
    use hermes_companion_lib::store::sessions::{flatten, SessionFile};
    let f = SessionFile { title_custom: false, archived: false,
        id: SESSION.into(),
        title: "t".into(),
        created_at: "c".into(),
        updated_at: "u".into(),
        model: "m".into(),
        messages: vec![json!({"role":"user","content":"find"}), web_search_round("srv1")],
        cli_session_id: None,
        todos: vec![],
    };
    let v = flatten(&f);
    let a = &v.items[1];
    assert_eq!(a.text, "summary");
    assert_eq!(a.tools.len(), 1);
    assert_eq!(a.tools[0].name, "web_search");
    assert_eq!(a.tools[0].input, json!({"query":"rust news"}));
    assert_eq!(a.tools[0].output.as_deref(), Some("Article A (https://e.example/a)"));
    assert!(!a.tools[0].is_error);
}

// ================================================================== review r3: F1 keychain seam, F4 matcher

#[tokio::test]
async fn r3_f1_run_starts_with_server_tool_when_secret_store_is_unavailable() {
    use hermes_companion_lib::commands::agent::brave_key_for_run;
    use hermes_companion_lib::secrets::{classify_keychain, resolve_checked};
    // keyring has no default store (a container without a Secret Service) -> "no Brave key", run is allowed.
    let key = brave_key_for_run(true, || resolve_checked(classify_keychain(Err(keyring::Error::NoDefaultStore), SecretSlotName::BraveKey), None)).unwrap();
    assert_eq!(key, None);
    let f = fixture(vec![text_turn("hi")], key.as_deref().map(|k| (k, "http://127.0.0.1:1")), |_| {}).await;
    run(&f, "hi").await.unwrap();
    assert!(has_server_search(&bodies(&f)[0]) && !has_client_search(&bodies(&f)[0]));
    // A store that exists but cannot be read still fails the run with EConfig.
    let boom: Box<dyn std::error::Error + Send + Sync> = "locked".into();
    let e = brave_key_for_run(true, || resolve_checked(classify_keychain(Err(keyring::Error::NoStorageAccess(boom)), SecretSlotName::BraveKey), None)).unwrap_err();
    assert_eq!(e.code, ErrorCode::EConfig);
    // Web search off: the keychain is never read.
    assert_eq!(brave_key_for_run(false, || panic!("must not be read")).unwrap(), None);
}

#[test]
fn r3_f4_search_unavailable_matcher_is_narrow() {
    use hermes_companion_lib::agent::is_search_unavailable;
    let http = |code: u16, msg: &str| hermes_companion_lib::error::err(ErrorCode::EHttp, "api error").with_detail(format!("HTTP {code}: {{\"type\":\"error\",\"error\":{{\"type\":\"invalid_request_error\",\"message\":\"{msg}\"}}}}"));
    for m in [
        "The web_search tool is not enabled for your organization",
        "web_search is not available for this model",
        "Web search is not supported on this model",
        "web_search has been disabled by your administrator",
        "web_search is not permitted for this organization",
        "web_search is not allowed",
    ] {
        assert!(is_search_unavailable(&http(400, m)), "{m}");
    }
    for m in [
        "messages.1.content.1.web_search_tool_result.content.0.encrypted_content: Invalid encrypted_content",
        "web_search max_uses must be a positive integer",
        "tools.0.web_search: malformed tool definition",
        "web_search_tool_result block has no corresponding web_search tool use (not enabled)",
        "prompt is too long",
    ] {
        assert!(!is_search_unavailable(&http(400, m)), "{m}");
    }
    assert!(!is_search_unavailable(&http(500, "web_search is not enabled")));
}
