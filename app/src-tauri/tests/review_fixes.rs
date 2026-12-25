//! Review round 2 fixes (F1-F7) against in-process mock servers. No real network.

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use hermes_companion_lib::agent::approval::{Approvals, SessionAllow};
use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use hermes_companion_lib::agent::search::brave_search;
use hermes_companion_lib::agent::{repair_server_blocks, ContextState, run_agent, AgentEnv, AgentEvent, AgentSink, RunKind, RunParams, RunSummary, SessionStore};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::store::sessions::{flatten, SessionFile};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SESSION: &str = "11111111-2222-4333-8444-555555555555";

// ---------------------------------------------------------------- mock Anthropic

fn ev(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

enum B {
    Text(&'static str),
    Tool(&'static str, &'static str, Value),
    Server(&'static str, Value),
    Raw(Value),
}

fn turn_with(blocks: Vec<B>, stop: &str, delta_usage: Value) -> String {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}));
    for (i, b) in blocks.iter().enumerate() {
        match b {
            B::Text(t) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"text","text":""}}));
                s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":t}}));
            }
            B::Tool(id, name, input) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":id,"name":name,"input":{}}}));
                s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}));
            }
            B::Server(id, input) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"server_tool_use","id":id,"name":"web_search","input":{}}}));
                s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}));
            }
            B::Raw(block) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":block}));
            }
        }
        s += &ev("content_block_stop", json!({"type":"content_block_stop","index":i}));
    }
    s += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":delta_usage}));
    s += &ev("message_stop", json!({"type":"message_stop"}));
    s
}

fn turn(blocks: Vec<B>, stop: &str) -> String {
    turn_with(blocks, stop, json!({"output_tokens":5}))
}

fn text_turn(t: &'static str) -> String {
    turn(vec![B::Text(t)], "end_turn")
}

fn result_block(id: &str, n: usize) -> Value {
    let rs: Vec<Value> = (0..n).map(|i| json!({"type":"web_search_result","url":format!("https://e.example/{i}"),"title":format!("T{i}"),"encrypted_content":"x"})).collect();
    json!({"type":"web_search_tool_result","tool_use_id":id,"content":rs})
}

/// (status, body) per request; the last entry repeats.
#[derive(Default)]
struct Mock {
    scripts: Vec<(u16, String)>,
    bodies: Mutex<Vec<Value>>,
}

async fn handler(State(m): State<Arc<Mock>>, body: String) -> Response {
    let mut bodies = m.bodies.lock().unwrap();
    let n = bodies.len();
    bodies.push(serde_json::from_str(&body).unwrap());
    let (status, text) = m.scripts[n.min(m.scripts.len() - 1)].clone();
    let ct = if status == 200 { "text/event-stream" } else { "application/json" };
    Response::builder().status(status).header("content-type", ct).body(Body::from(text)).unwrap()
}

struct Rec {
    events: Mutex<Vec<AgentEvent>>,
}
impl AgentSink for Rec {
    fn emit(&self, e: AgentEvent) {
        self.events.lock().unwrap().push(e);
    }
}

struct Fix {
    _tmp: tempfile::TempDir,
    env: AgentEnv,
    sessions: Arc<MemSessionStore>,
    sink: Arc<Rec>,
    mock: Arc<Mock>,
}

async fn fixture(scripts: Vec<(u16, String)>, tweak: impl FnOnce(&mut AppSettings)) -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize({
        std::fs::create_dir_all(tmp.path().join("ws")).unwrap();
        tmp.path().join("ws")
    })
    .unwrap();
    let home = tmp.path().join("agent");
    std::fs::create_dir_all(&home).unwrap();
    let home = std::fs::canonicalize(&home).unwrap();
    let mock = Arc::new(Mock { scripts, bodies: Mutex::new(vec![]) });
    let app = Router::new().route("/v1/messages", post(handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    tweak(&mut settings);
    let sessions = Arc::new(MemSessionStore::default());
    let env = AgentEnv {
        cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(10) },
        key: "sk-ant-FAKEKEY-0123456789".into(),
        settings,
        agent_home: home,
        sessions: sessions.clone(),
        memory: Arc::new(MemMemoryStore::default()),
        skills: Arc::new(MemSkillStore::default()),
        clock: Arc::new(chrono::Local::now),
        session_allow: Arc::new(SessionAllow::new()),
        audit: Arc::new(hermes_companion_lib::audit::AuditLog::new(tmp.path().join("audit").join("audit.jsonl"))),
        protected: vec![],
        brave_key: None,
        brave_base: None,
        github_key: None,
        github_bases: None,
        proposals: std::sync::Arc::new(hermes_companion_lib::agent::NoProposals),
    };
    Fix { _tmp: tmp, env, sessions, sink: Arc::new(Rec { events: Mutex::new(vec![]) }), mock }
}

async fn run(f: &Fix, text: &str) -> CmdResult<RunSummary> {
    let p = RunParams { attachments: Vec::new(), run_id: "r".into(), session_id: SESSION.into(), kind: RunKind::Interactive, text: text.into(), model: "claude-opus-5-5".into(), invoked_skill: None };
    run_agent(&f.env, &p, f.sink.as_ref(), &Approvals::new()).await
}

fn bodies(f: &Fix) -> Vec<Value> {
    f.mock.bodies.lock().unwrap().clone()
}

fn evs(f: &Fix) -> Vec<AgentEvent> {
    f.sink.events.lock().unwrap().clone()
}

fn has_server_search(b: &Value) -> bool {
    b["tools"].as_array().is_some_and(|t| t.iter().any(|x| x["type"] == "web_search_20250305"))
}

fn ok(scripts: Vec<String>) -> Vec<(u16, String)> {
    scripts.into_iter().map(|s| (200, s)).collect()
}

fn has_server_block(b: &Value) -> bool {
    b["messages"].to_string().contains("server_tool_use")
}

// ================================================================== F1

#[tokio::test]
async fn r2_f1_mixed_turn_stopped_then_new_message_sends_a_valid_history() {
    let mixed = turn(vec![B::Server("srvtoolu_9", json!({"query":"q"})), B::Tool("t1", "list_dir", json!({"path":"."}))], "tool_use");
    let f = fixture(ok(vec![mixed, text_turn("second answer")]), |s| s.max_tool_rounds = 1).await;
    let r = run(&f, "go").await.unwrap();
    assert_eq!(r.stop_reason, "round_limit");
    // The saved history really holds the dangling server block.
    assert!(f.sessions.load(SESSION).unwrap().unwrap().iter().any(|m| m.to_string().contains("srvtoolu_9")));
    let r = run(&f, "second message").await.unwrap();
    assert_eq!(r.final_text, "second answer");
    let b = bodies(&f);
    assert_eq!(b.len(), 2);
    assert!(!has_server_block(&b[1]), "dangling server_tool_use must not be sent: {}", b[1]["messages"]);
    // The client tool call and its result are still paired.
    let s = b[1]["messages"].to_string();
    assert!(s.contains("\"tool_use\"") && s.contains("tool_result"));
    assert!(!f.sessions.load(SESSION).unwrap().unwrap().iter().any(|m| m.to_string().contains("srvtoolu_9")), "the repaired history is saved");
}

#[tokio::test]
async fn r2_f1_pause_turn_at_round_limit_then_new_message_sends_a_valid_history() {
    let paused = turn(vec![B::Server("srvtoolu_8", json!({"query":"q"}))], "pause_turn");
    let f = fixture(ok(vec![paused, text_turn("fresh")]), |s| s.max_tool_rounds = 1).await;
    assert_eq!(run(&f, "go").await.unwrap().stop_reason, "round_limit");
    run(&f, "second message").await.unwrap();
    let b = bodies(&f);
    assert!(!has_server_block(&b[1]));
    let msgs = b[1]["messages"].as_array().unwrap();
    assert_eq!(msgs.last().unwrap()["role"], "user");
    assert!(msgs.iter().all(|m| m["content"] != json!([])), "no empty message");
}

#[test]
fn r2_f1_repair_keeps_answered_server_blocks_and_resume_state_shapes() {
    // Result in the same message, and result in a later assistant message (mixed turn resumed): kept as is.
    let mut m = vec![
        json!({"role":"user","content":"a"}),
        json!({"role":"assistant","content":[{"type":"server_tool_use","id":"s1","name":"web_search","input":{}},result_block("s1",1)]}),
        json!({"role":"assistant","content":[{"type":"server_tool_use","id":"s2","name":"web_search","input":{}},{"type":"tool_use","id":"t","name":"list_dir","input":{}}]}),
        json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"x"}]}),
        json!({"role":"assistant","content":[result_block("s2",2),{"type":"text","text":"done"}]}),
    ];
    let before = m.clone();
    assert!(!repair_server_blocks(&mut m));
    assert_eq!(m, before);
    // Unanswered: dropped; a message left empty goes away, a thinking-only one too.
    let mut m = vec![
        json!({"role":"user","content":"a"}),
        json!({"role":"assistant","content":[{"type":"thinking","thinking":"x","signature":"s"},{"type":"server_tool_use","id":"s3","name":"web_search","input":{}}]}),
        json!({"role":"user","content":"b"}),
    ];
    assert!(repair_server_blocks(&mut m));
    assert_eq!(m.len(), 2);
    assert!(!m.iter().any(|x| x.to_string().contains("s3")));
}

// ================================================================== F2

fn bad_request(msg: &str) -> (u16, String) {
    (400, json!({"type":"error","error":{"type":"invalid_request_error","message":msg}}).to_string())
}

#[tokio::test]
async fn r2_f2_search_not_enabled_400_retries_once_without_the_server_tool() {
    let f = fixture(vec![bad_request("Web search is not enabled for your organization"), (200, text_turn("hello without search"))], |_| {}).await;
    let r = run(&f, "hello").await.unwrap();
    assert_eq!(r.final_text, "hello without search");
    let b = bodies(&f);
    assert_eq!(b.len(), 2);
    assert!(has_server_search(&b[0]) && !has_server_search(&b[1]));
    let all = evs(&f);
    assert!(!all.iter().any(|e| matches!(e, AgentEvent::Error(_))));
    assert!(all.iter().any(|e| matches!(e, AgentEvent::Context { note: Some(n), .. } if n.contains("chưa được bật"))));
    assert!(all.iter().any(|e| matches!(e, AgentEvent::Delta { text, .. } if text.contains("chạy tiếp không có tìm kiếm"))));
}

#[tokio::test]
async fn r2_f2_search_stays_disabled_for_the_rest_of_the_run() {
    let tool = turn(vec![B::Tool("t1", "list_dir", json!({"path":"."}))], "tool_use");
    let f = fixture(vec![bad_request("web_search tool is not available"), (200, tool), (200, text_turn("done"))], |_| {}).await;
    run(&f, "go").await.unwrap();
    let b = bodies(&f);
    assert_eq!(b.len(), 3);
    assert!(has_server_search(&b[0]) && !has_server_search(&b[1]) && !has_server_search(&b[2]));
}

#[tokio::test]
async fn r2_f2_unrelated_400_still_errors_and_is_not_retried() {
    let f = fixture(vec![bad_request("max_tokens: too large for this model")], |_| {}).await;
    let e = run(&f, "hello").await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EHttp);
    assert_eq!(bodies(&f).len(), 1);
    assert!(evs(&f).iter().any(|e| matches!(e, AgentEvent::Error(_))));
    // A history error about a missing search result is not "search unavailable" either.
    let f = fixture(vec![bad_request("`web_search` tool use with id srvtoolu_1 was found without a corresponding `web_search_tool_result` block")], |_| {}).await;
    assert!(run(&f, "hello").await.is_err());
    assert_eq!(bodies(&f).len(), 1);
}

// ================================================================== F3

#[tokio::test]
async fn r2_f3_cumulative_search_usage_is_not_the_context_size() {
    let cumulative = json!({"output_tokens":5,"input_tokens":30000,"cache_read_input_tokens":130000,"server_tool_use":{"web_search_requests":4}});
    let first = turn_with(
        vec![B::Server("srvtoolu_1", json!({"query":"q"})), B::Raw(result_block("srvtoolu_1", 3)), B::Tool("t1", "list_dir", json!({"path":"."}))],
        "tool_use",
        cumulative,
    );
    let f = fixture(ok(vec![first, text_turn("fine")]), |_| {}).await;
    let r = run(&f, "search things").await.unwrap();
    assert_eq!(r.stop_reason, "end_turn");
    assert_eq!(bodies(&f).len(), 2);
    for e in evs(&f) {
        if let AgentEvent::Context { state, used_tokens, .. } = e {
            assert_eq!(state, ContextState::Ok, "no clearing or compaction");
            assert!(used_tokens < 5000, "meter must not show the cumulative figure: {used_tokens}");
        }
    }
}

#[tokio::test]
async fn r2_f3_last_iteration_is_the_context_size_when_listed() {
    let usage = json!({"output_tokens":5,"input_tokens":90000,"iterations":[{"type":"message","input_tokens":1000,"output_tokens":3},{"type":"message","input_tokens":1234,"output_tokens":3}]});
    let first = turn_with(vec![B::Text("a")], "end_turn", usage);
    let f = fixture(ok(vec![first]), |_| {}).await;
    run(&f, "x").await.unwrap();
    let used: Vec<u64> = evs(&f).iter().filter_map(|e| if let AgentEvent::Context { used_tokens, .. } = e { Some(*used_tokens) } else { None }).collect();
    assert!(used.contains(&1234), "{used:?}");
}

// ================================================================== F4

fn tool_events(f: &Fix, id: &str) -> Vec<(ToolPhase, Option<String>, bool, String)> {
    evs(f)
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Tool { call_id, phase, output, is_error, name, .. } if call_id == id => Some((*phase, output.clone(), *is_error, name.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn r2_f4_server_search_emits_requested_then_done_with_result_count() {
    let t = turn(vec![B::Server("srvtoolu_a", json!({"query":"rust"})), B::Raw(result_block("srvtoolu_a", 3)), B::Text("found")], "end_turn");
    let f = fixture(ok(vec![t]), |_| {}).await;
    run(&f, "search").await.unwrap();
    let t = tool_events(&f, "srvtoolu_a");
    assert_eq!(t.len(), 2);
    assert_eq!((t[0].0, t[0].3.as_str()), (ToolPhase::Requested, "web_search"));
    assert_eq!((t[1].0, t[1].1.as_deref(), t[1].2), (ToolPhase::Done, Some("3 results"), false));
}

#[tokio::test]
async fn r2_f4_result_in_a_later_turn_completes_the_card() {
    let first = turn(vec![B::Server("srvtoolu_b", json!({"query":"q"})), B::Tool("t1", "list_dir", json!({"path":"."}))], "tool_use");
    let second = turn(vec![B::Raw(result_block("srvtoolu_b", 1)), B::Text("ok")], "end_turn");
    let f = fixture(ok(vec![first, second]), |_| {}).await;
    run(&f, "go").await.unwrap();
    let t = tool_events(&f, "srvtoolu_b");
    assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![ToolPhase::Requested, ToolPhase::Done]);
    assert_eq!(t[1].1.as_deref(), Some("1 result"));
}

#[tokio::test]
async fn r2_f4_failed_search_result_is_an_error_event() {
    let t = turn(vec![B::Server("srvtoolu_c", json!({"query":"q"})), B::Raw(json!({"type":"web_search_tool_result","tool_use_id":"srvtoolu_c","content":{"type":"web_search_tool_result_error","error_code":"max_uses_exceeded"}})), B::Text("x")], "end_turn");
    let f = fixture(ok(vec![t]), |_| {}).await;
    run(&f, "go").await.unwrap();
    let t = tool_events(&f, "srvtoolu_c");
    assert_eq!((t[1].0, t[1].2), (ToolPhase::Error, true));
    assert!(t[1].1.as_deref().unwrap().contains("max_uses_exceeded"));
}

#[test]
fn r2_f4_reload_attaches_a_later_message_result_to_its_card() {
    let f = SessionFile { title_custom: false, archived: false,
        id: SESSION.into(),
        title: "t".into(),
        created_at: "c".into(),
        updated_at: "u".into(),
        model: "m".into(),
        messages: vec![
            json!({"role":"user","content":"go"}),
            json!({"role":"assistant","content":[{"type":"server_tool_use","id":"s1","name":"web_search","input":{"query":"q"}},{"type":"tool_use","id":"t1","name":"list_dir","input":{}}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"a"}]}),
            json!({"role":"assistant","content":[result_block("s1", 2),{"type":"text","text":"done"}]}),
        ],
        cli_session_id: None,
        todos: vec![],
    };
    let v = flatten(&f);
    let card = &v.items[1].tools[0];
    assert_eq!(card.call_id, "s1");
    let out = card.output.as_deref().expect("output attached");
    assert!(out.contains("https://e.example/0") && out.contains("https://e.example/1"));
    assert!(!card.is_error);
}

// ================================================================== F6 backend

#[tokio::test]
async fn r2_f6_clipped_answer_is_marked_in_the_tool_result() {
    let ask = turn(vec![B::Tool("q1", "ask_user", json!({"question":"long?"}))], "tool_use");
    let f = fixture(ok(vec![ask, text_turn("ok")]), |_| {}).await;
    let approvals = Approvals::new();
    struct Answer<'a>(&'a Approvals, Mutex<Vec<AgentEvent>>);
    impl AgentSink for Answer<'_> {
        fn emit(&self, e: AgentEvent) {
            if let AgentEvent::Question { call_id, .. } = &e {
                assert!(self.0.answers.answer(call_id, &"x".repeat(5000)));
            }
            self.1.lock().unwrap().push(e);
        }
    }
    let sink = Answer(&approvals, Mutex::new(vec![]));
    let p = RunParams { attachments: Vec::new(), run_id: "r".into(), session_id: SESSION.into(), kind: RunKind::Interactive, text: "go".into(), model: "m".into(), invoked_skill: None };
    run_agent(&f.env, &p, &sink, &approvals).await.unwrap();
    let c = bodies(&f)[1]["messages"].as_array().unwrap().last().unwrap()["content"][0]["content"].as_str().unwrap().to_string();
    assert!(c.ends_with("\n[answer truncated]"), "{c}");
    // An answer within the limit has no marker.
    let ask = turn(vec![B::Tool("q2", "ask_user", json!({"question":"short?"}))], "tool_use");
    let f = fixture(ok(vec![ask, text_turn("ok")]), |_| {}).await;
    let approvals = Approvals::new();
    struct Short<'a>(&'a Approvals);
    impl AgentSink for Short<'_> {
        fn emit(&self, e: AgentEvent) {
            if let AgentEvent::Question { call_id, .. } = &e {
                assert!(self.0.answers.answer(call_id, "yes"));
            }
        }
    }
    run_agent(&f.env, &p, &Short(&approvals), &approvals).await.unwrap();
    let c = bodies(&f)[1]["messages"].as_array().unwrap().last().unwrap()["content"][0]["content"].as_str().unwrap().to_string();
    assert_eq!(c, "User answered: yes");
}

// ================================================================== F7

async fn big_mock(chunks: usize, chunk_len: usize, with_len: bool) -> String {
    let app = Router::new().route(
        "/res/v1/web/search",
        get(move || async move {
            let stream = futures_util::stream::iter((0..chunks).map(move |_| Ok::<Bytes, std::io::Error>(Bytes::from(vec![b' '; chunk_len]))));
            let mut r = Response::builder().status(200).header("content-type", "application/json");
            if with_len {
                r = r.header("content-length", (chunks * chunk_len).to_string());
            }
            r.body(Body::from_stream(stream)).unwrap()
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://127.0.0.1:{port}")
}

#[tokio::test]
async fn r2_f7_brave_body_over_the_cap_is_refused_while_streaming() {
    // 3 MiB in 64 KiB chunks, chunked transfer (no content-length): refused once the 2 MiB cap is passed.
    let base = big_mock(48, 64 * 1024, false).await;
    let e = brave_search(&base, "BSA-key", "q", 5).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::ELimit);
    // An announced oversize body is refused before reading it.
    let base = big_mock(48, 64 * 1024, true).await;
    assert_eq!(brave_search(&base, "BSA-key", "q", 5).await.unwrap_err().code, ErrorCode::ELimit);
    // Under the cap the body is still parsed (whitespace is not JSON: protocol error, not limit).
    let base = big_mock(2, 1024, false).await;
    assert_eq!(brave_search(&base, "BSA-key", "q", 5).await.unwrap_err().code, ErrorCode::EProtocol);
}
