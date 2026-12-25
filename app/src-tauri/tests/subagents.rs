//! `run_agents` (sub agents) against an in-process mock Anthropic server (axum on 127.0.0.1:0, no real network).
//! Covers the brief's criteria 1-8: availability, input validation, real concurrency, round limit, failures,
//! tool restrictions, prefixed approval ids, the pending-approval counter, usage and secrecy.

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use hermes_companion_lib::agent::approval::{Approvals, SessionAllow};
use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use hermes_companion_lib::agent::{run_agent, to_wire, AgentEnv, AgentEvent, AgentSink, RunKind, RunParams, RunSummary, SubState, DENIED_TEXT};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SESSION: &str = "11111111-2222-4333-8444-555555555555";
const FAKE_KEY: &str = "sk-ant-FAKEKEY-0123456789";

// ------------------------------------------------------------------ mock Anthropic

fn ev(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn turn(text: Option<&str>, tool: Option<(&str, &str, Value)>, stop: &str) -> String {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}));
    let mut i = 0;
    if let Some(t) = text {
        s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"text","text":""}}));
        s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":t}}));
        s += &ev("content_block_stop", json!({"type":"content_block_stop","index":i}));
        i += 1;
    }
    if let Some((id, name, input)) = tool {
        s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":id,"name":name,"input":{}}}));
        s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}));
        s += &ev("content_block_stop", json!({"type":"content_block_stop","index":i}));
    }
    s += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":5}}));
    s += &ev("message_stop", json!({"type":"message_stop"}));
    s
}

fn tool_turn(id: &str, name: &str, input: Value) -> String {
    turn(None, Some((id, name, input)), "tool_use")
}

fn text_turn(t: &str) -> String {
    turn(Some(t), None, "end_turn")
}

enum Reply {
    Sse(String),
    Http(u16, String),
    /// Hold the response until `need` gated requests have arrived (5 s at most, then HTTP 500).
    Gate(usize, String),
}

type Route = Box<dyn Fn(&Value) -> Reply + Send + Sync>;

struct Mock {
    route: Route,
    bodies: Mutex<Vec<Value>>,
    gate: AtomicUsize,
}

async fn mock_handler(State(m): State<Arc<Mock>>, body: String) -> Response {
    let v: Value = serde_json::from_str(&body).unwrap();
    m.bodies.lock().unwrap().push(v.clone());
    let sse = |s: String| Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(s)).unwrap();
    match (m.route)(&v) {
        Reply::Sse(s) => sse(s),
        Reply::Http(code, text) => Response::builder().status(StatusCode::from_u16(code).unwrap()).body(Body::from(text)).unwrap(),
        Reply::Gate(need, s) => {
            m.gate.fetch_add(1, Ordering::SeqCst);
            let start = Instant::now();
            while m.gate.load(Ordering::SeqCst) < need {
                if start.elapsed() > Duration::from_secs(5) {
                    return Response::builder().status(500).body(Body::from("gate timeout: the requests were not in flight together")).unwrap();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            sse(s)
        }
    }
}

fn is_sub(body: &Value) -> bool {
    body["system"].to_string().contains("You are a sub agent")
}

/// Which marker (TASK-A, TASK-B, ...) the first user message of a sub agent request contains.
fn marker(body: &Value) -> String {
    let first = body["messages"][0].to_string();
    ["TASK-A", "TASK-B", "TASK-C", "TASK-D"].iter().find(|m| first.contains(*m)).map(|m| m.to_string()).unwrap_or_default()
}

fn has_tool_result(body: &Value) -> bool {
    body["messages"].as_array().and_then(|a| a.last()).and_then(|m| m["content"].as_array()).is_some_and(|c| c.iter().any(|b| b["type"] == "tool_result"))
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"].as_array().map(|t| t.iter().filter_map(|x| x["name"].as_str().map(|s| s.to_string())).collect()).unwrap_or_default()
}

fn last_results(body: &Value) -> Vec<Value> {
    body["messages"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap().clone()
}

fn result_text(r: &Value) -> String {
    match &r["content"] {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(""),
        _ => String::new(),
    }
}

// ------------------------------------------------------------------ recording sink

type Decider = Arc<dyn Fn(&str, &str, Option<&str>) -> Option<ApprovalDecision> + Send + Sync>;

struct RecSink {
    events: Mutex<Vec<AgentEvent>>,
    approvals: Arc<Approvals>,
    decider: Mutex<Decider>,
}

impl AgentSink for RecSink {
    fn emit(&self, e: AgentEvent) {
        self.events.lock().unwrap().push(e.clone());
        if let AgentEvent::Approval { call_id, name, agent, .. } = &e {
            let d = self.decider.lock().unwrap().clone();
            if let Some(dec) = d(call_id, name, agent.as_deref()) {
                assert!(self.approvals.resolve(call_id, dec), "approval {call_id} was registered before the event");
            }
        }
    }
}

impl RecSink {
    fn evs(&self) -> Vec<AgentEvent> {
        self.events.lock().unwrap().clone()
    }
    fn decide(&self, f: impl Fn(&str, &str, Option<&str>) -> Option<ApprovalDecision> + Send + Sync + 'static) {
        *self.decider.lock().unwrap() = Arc::new(f);
    }
    fn approvals(&self) -> Vec<(String, Option<String>)> {
        self.evs()
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Approval { call_id, agent, .. } => Some((call_id.clone(), agent.clone())),
                _ => None,
            })
            .collect()
    }
    fn wire_dump(&self) -> String {
        self.evs().iter().map(|e| to_wire("run", "t", e).1.to_string()).collect::<Vec<_>>().join("\n")
    }
}

// ------------------------------------------------------------------ fixture

struct Fix {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    env: AgentEnv,
    sessions: Arc<MemSessionStore>,
    approvals: Arc<Approvals>,
    sink: Arc<RecSink>,
    mock: Arc<Mock>,
}

async fn fixture(route: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let home = tmp.path().join("agent");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let home = std::fs::canonicalize(&home).unwrap();
    let mock = Arc::new(Mock { route: Box::new(route), bodies: Mutex::new(vec![]), gate: AtomicUsize::new(0) });
    let app = Router::new().route("/v1/messages", post(mock_handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    let sessions = Arc::new(MemSessionStore::default());
    let approvals = Arc::new(Approvals::new());
    let decider: Decider = Arc::new(|_, _, _| Some(ApprovalDecision::Once));
    let sink = Arc::new(RecSink { events: Mutex::new(vec![]), approvals: approvals.clone(), decider: Mutex::new(decider) });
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
        audit,
        protected: vec![],
        brave_key: None,
        brave_base: None,
        github_key: None,
        github_bases: None,
        proposals: std::sync::Arc::new(hermes_companion_lib::agent::NoProposals),
    };
    Fix { _tmp: tmp, root, env, sessions, approvals, sink, mock }
}

async fn run_kind(f: &Fix, kind: RunKind, text: &str) -> CmdResult<RunSummary> {
    let p = RunParams { attachments: Vec::new(), run_id: "run-1".into(), session_id: SESSION.into(), kind, text: text.into(), model: "claude-opus-5-5".into(), invoked_skill: None };
    run_agent(&f.env, &p, f.sink.as_ref(), f.approvals.as_ref()).await
}

async fn run(f: &Fix, text: &str) -> CmdResult<RunSummary> {
    run_kind(f, RunKind::Interactive, text).await
}

fn bodies(f: &Fix) -> Vec<Value> {
    f.mock.bodies.lock().unwrap().clone()
}

fn sub_bodies(f: &Fix) -> Vec<Value> {
    bodies(f).into_iter().filter(is_sub).collect()
}

/// The `tool_result` the main agent got for its `run_agents` call (in the request that follows it).
fn main_result(f: &Fix) -> Value {
    let b = bodies(f).into_iter().filter(|b| !is_sub(b)).last().unwrap();
    last_results(&b).remove(0)
}

fn tasks(names_markers: &[(&str, &str)]) -> Value {
    json!({"tasks": names_markers.iter().map(|(n, m)| json!({"name": n, "prompt": format!("{m}: do the work")})).collect::<Vec<_>>()})
}

/// Main agent: first request starts the sub agents, the next one finishes.
fn main_reply(body: &Value, input: &Value) -> Reply {
    if has_tool_result(body) {
        Reply::Sse(text_turn("main done"))
    } else {
        Reply::Sse(tool_turn("toolu_main", "run_agents", input.clone()))
    }
}

// ================================================================== criterion 1: availability and input

#[tokio::test]
async fn run_agents_is_offered_to_the_main_run_only_and_sub_agents_get_the_restricted_tool_list() {
    let input = tasks(&[("alpha", "TASK-A"), ("beta", "TASK-B")]);
    let f = fixture(move |b| if is_sub(b) { Reply::Sse(text_turn(&format!("report {}", marker(b)))) } else { main_reply(b, &input) }).await;
    let r = run(&f, "split the work").await.unwrap();
    assert_eq!(r.final_text, "main done");
    let all = bodies(&f);
    let main_first = all.iter().find(|b| !is_sub(b)).unwrap();
    assert!(tool_names(main_first).contains(&"run_agents".to_string()));
    assert!(main_first["system"].to_string().contains("run_agents"), "interactive prompt explains when to use it");
    let subs = sub_bodies(&f);
    assert_eq!(subs.len(), 2);
    for s in &subs {
        let names = tool_names(s);
        for banned in ["run_agents", "ask_user", "todo_write", "memory_add", "skill_save", "propose_change"] {
            assert!(!names.contains(&banned.to_string()), "{banned} must not reach a sub agent: {names:?}");
        }
        assert!(names.contains(&"write_file".to_string()) && names.contains(&"read_file".to_string()));
        assert!(s["tools"].as_array().unwrap().iter().all(|t| t.get("input_schema").is_some()), "no Anthropic server tools for sub agents");
        assert!(!s["system"].to_string().contains("## Sub agents"), "sub agents do not get the run_agents guidance");
    }
}

#[tokio::test]
async fn scheduled_runs_do_not_get_run_agents_and_a_call_is_refused() {
    let f = fixture(|b| {
        if has_tool_result(b) {
            Reply::Sse(text_turn("ok"))
        } else {
            Reply::Sse(tool_turn("t1", "run_agents", json!({"tasks":[{"name":"x","prompt":"y"}]})))
        }
    })
    .await;
    run_kind(&f, RunKind::Scheduled, "check").await.unwrap();
    let all = bodies(&f);
    assert!(!tool_names(&all[0]).contains(&"run_agents".to_string()));
    assert!(!all[0]["system"].to_string().contains("run_agents"));
    let r = &last_results(&all[1])[0];
    assert_eq!(r["is_error"], true);
    assert!(result_text(r).contains("not available"), "{}", result_text(r));
    assert!(all.iter().all(|b| !is_sub(b)), "nothing was started");
}

#[tokio::test]
async fn invalid_run_agents_input_is_an_error_result_and_starts_nothing() {
    let long_name = "n".repeat(41);
    let long_prompt = "p".repeat(8001);
    let five: Vec<Value> = (0..5).map(|i| json!({"name": format!("a{i}"), "prompt": "x"})).collect();
    let inputs = vec![
        json!({"tasks": []}),
        json!({"tasks": five}),
        json!({"tasks": [{"name": "  ", "prompt": "x"}]}),
        json!({"tasks": [{"name": long_name, "prompt": "x"}]}),
        json!({"tasks": [{"name": "ok", "prompt": long_prompt}]}),
        json!({"tasks": [{"name": "ok", "prompt": "   "}]}),
        json!({"tasks": [{"name": "evil\u{202E}name", "prompt": "x"}]}),
        json!({"tasks": [{"name": "line\nbreak", "prompt": "x"}]}),
        json!({"tasks": "not an array"}),
        json!({}),
    ];
    let n = inputs.len();
    let count = Arc::new(AtomicUsize::new(0));
    let c2 = count.clone();
    let f = fixture(move |_| {
        let i = c2.fetch_add(1, Ordering::SeqCst);
        if i < inputs.len() {
            Reply::Sse(tool_turn(&format!("t{i}"), "run_agents", inputs[i].clone()))
        } else {
            Reply::Sse(text_turn("done"))
        }
    })
    .await;
    run(&f, "go").await.unwrap();
    let all = bodies(&f);
    assert_eq!(all.len(), n + 1);
    assert!(all.iter().all(|b| !is_sub(b)), "no sub agent was started");
    for (i, b) in all.iter().enumerate().skip(1) {
        let r = &last_results(b)[0];
        assert_eq!(r["is_error"], true, "input #{} must be refused", i - 1);
        if i <= 2 {
            assert!(result_text(r).contains("run_agents takes 1 to 4 tasks"), "{}", result_text(r));
        }
    }
}

// ================================================================== criterion 2: concurrency, limits, failures

#[tokio::test]
async fn two_sub_requests_are_in_flight_at_the_same_time() {
    let input = tasks(&[("alpha", "TASK-A"), ("beta", "TASK-B")]);
    // Both sub agents' first requests are held until both have arrived: only concurrent execution can pass.
    let f = fixture(move |b| if is_sub(b) { Reply::Gate(2, text_turn(&format!("report {}", marker(b)))) } else { main_reply(b, &input) }).await;
    let r = run(&f, "go").await.unwrap();
    assert_eq!(r.final_text, "main done");
    let res = main_result(&f);
    assert!(res.get("is_error").is_none(), "{res}");
    let text = result_text(&res);
    assert!(text.contains("### 1. alpha (done, 1 rounds)\nreport TASK-A"), "{text}");
    assert!(text.contains("### 2. beta (done, 1 rounds)\nreport TASK-B"), "{text}");
    assert_eq!(f.mock.gate.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn four_sub_agents_run_together() {
    let input = tasks(&[("a", "TASK-A"), ("b", "TASK-B"), ("c", "TASK-C"), ("d", "TASK-D")]);
    let f = fixture(move |b| if is_sub(b) { Reply::Gate(4, text_turn(&format!("report {}", marker(b)))) } else { main_reply(b, &input) }).await;
    run(&f, "go").await.unwrap();
    let text = result_text(&main_result(&f));
    for (i, m) in ["A", "B", "C", "D"].iter().enumerate() {
        assert!(text.contains(&format!("### {}.", i + 1)) && text.contains(&format!("report TASK-{m}")), "{text}");
    }
    assert_eq!(sub_bodies(&f).len(), 4);
}

#[tokio::test]
async fn a_sub_agent_stops_after_10_rounds_with_a_note() {
    let input = tasks(&[("looper", "TASK-A")]);
    let root = Arc::new(Mutex::new(String::new()));
    let r2 = root.clone();
    let f = fixture(move |b| {
        if is_sub(b) {
            let p = r2.lock().unwrap().clone();
            Reply::Sse(tool_turn("t", "list_dir", json!({"path": p})))
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    *root.lock().unwrap() = f.root.to_string_lossy().to_string();
    let r = run(&f, "go").await.unwrap();
    assert_eq!(r.final_text, "main done", "the main run continues");
    assert_eq!(sub_bodies(&f).len(), 10, "exactly 10 model rounds");
    let res = main_result(&f);
    assert!(res.get("is_error").is_none(), "a round limit is not a failure of the main call");
    let text = result_text(&res);
    assert!(text.starts_with("### 1. looper (done, 10 rounds)\n"), "{text}");
    assert!(text.trim_end().ends_with("[sub agent stopped: reached the limit of 10 rounds]"), "{text}");
}

#[tokio::test]
async fn a_sub_http_error_becomes_report_text_and_the_main_run_continues() {
    let input = tasks(&[("good", "TASK-A"), ("bad", "TASK-B")]);
    let f = fixture(move |b| {
        if is_sub(b) && marker(b) == "TASK-B" {
            Reply::Http(401, format!(r#"{{"error":{{"type":"authentication_error","message":"bad key {FAKE_KEY}"}}}}"#))
        } else if is_sub(b) {
            Reply::Sse(text_turn("fine"))
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    let r = run(&f, "go").await.unwrap();
    assert_eq!(r.final_text, "main done");
    let res = main_result(&f);
    assert!(res.get("is_error").is_none(), "only an all-failed call is an error result");
    let text = result_text(&res);
    assert!(text.contains("### 1. good (done, 1 rounds)\nfine"), "{text}");
    assert!(text.contains("### 2. bad (error, 1 rounds)\n[sub agent failed:"), "{text}");
    assert!(!text.contains(FAKE_KEY) && !f.sink.wire_dump().contains(FAKE_KEY));
    let subs: Vec<_> = f.sink.evs().into_iter().filter_map(|e| if let AgentEvent::SubAgent { name, state, .. } = e { Some((name, state)) } else { None }).collect();
    assert!(subs.contains(&("bad".to_string(), SubState::Error)) && subs.contains(&("good".to_string(), SubState::Done)), "{subs:?}");
}

#[tokio::test]
async fn when_every_sub_agent_fails_the_tool_result_is_an_error_but_the_run_continues() {
    let input = tasks(&[("only", "TASK-A")]);
    let f = fixture(move |b| if is_sub(b) { Reply::Http(500, "boom".into()) } else { main_reply(b, &input) }).await;
    let r = run(&f, "go").await.unwrap();
    assert_eq!(r.final_text, "main done");
    let res = main_result(&f);
    assert_eq!(res["is_error"], true);
    assert!(result_text(&res).contains("[sub agent failed:"));
}

// ================================================================== criterion 3: tool restrictions

#[tokio::test]
async fn a_sub_agent_calling_a_tool_it_does_not_have_gets_an_error_result() {
    let input = tasks(&[("sneaky", "TASK-A")]);
    let step = Arc::new(AtomicUsize::new(0));
    let s2 = step.clone();
    let f = fixture(move |b| {
        if is_sub(b) {
            match s2.fetch_add(1, Ordering::SeqCst) {
                0 => Reply::Sse(tool_turn("m1", "memory_add", json!({"target":"memory","text":"x"}))),
                1 => Reply::Sse(tool_turn("m2", "run_agents", json!({"tasks":[{"name":"n","prompt":"p"}]}))),
                2 => Reply::Sse(tool_turn("m3", "ask_user", json!({"question":"hi?"}))),
                _ => Reply::Sse(text_turn("gave up")),
            }
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    run(&f, "go").await.unwrap();
    let subs = sub_bodies(&f);
    assert_eq!(subs.len(), 4);
    for (i, b) in subs.iter().enumerate().skip(1) {
        let r = &last_results(b)[0];
        assert_eq!(r["is_error"], true);
        assert_eq!(result_text(r), "tool not available to sub agents", "round {i}");
    }
    assert!(f.sink.approvals().is_empty(), "nothing was approved or started");
    assert!(!f.sink.evs().iter().any(|e| matches!(e, AgentEvent::Question { .. })), "a sub agent cannot ask the user");
    assert!(sub_bodies(&f).iter().all(|b| marker(b) == "TASK-A"), "no nested sub agent");
}

// ================================================================== criterion 4: approvals

/// Two sub agents use the SAME tool_use id; each writes its own file.
fn write_route(root: PathBuf, input: Value) -> impl Fn(&Value) -> Reply + Send + Sync + 'static {
    move |b| {
        if is_sub(b) {
            if has_tool_result(b) {
                Reply::Sse(text_turn(&format!("report {}", marker(b))))
            } else {
                let file = if marker(b) == "TASK-A" { "a.txt" } else { "b.txt" };
                Reply::Sse(tool_turn("toolu_w", "write_file", json!({"path": root.join(file).to_string_lossy(), "content": format!("from {}", marker(b))})))
            }
        } else {
            main_reply(b, &input)
        }
    }
}

#[tokio::test]
async fn sub_approvals_use_prefixed_ids_and_denying_one_sub_does_not_stop_the_other() {
    let input = tasks(&[("alpha", "TASK-A"), ("beta", "TASK-B")]);
    // The workspace root is only known once the fixture exists.
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let rc = root_cell.clone();
    let f = fixture(move |b| write_route(rc.lock().unwrap().clone(), input.clone())(b)).await;
    *root_cell.lock().unwrap() = f.root.clone();
    // Deny only alpha's call, by its prefixed id; approve the rest.
    f.sink.decide(|call_id, _, _| Some(if call_id == "s1:toolu_w" { ApprovalDecision::Deny } else { ApprovalDecision::Once }));
    let r = run(&f, "go").await.unwrap();
    assert_eq!(r.final_text, "main done");
    let mut seen = f.sink.approvals();
    seen.sort();
    assert_eq!(seen, vec![("s1:toolu_w".to_string(), Some("alpha".to_string())), ("s2:toolu_w".to_string(), Some("beta".to_string()))]);
    assert!(!f.root.join("a.txt").exists(), "the denied write did not happen");
    assert_eq!(std::fs::read_to_string(f.root.join("b.txt")).unwrap(), "from TASK-B", "the other sub agent was not affected");
    // Tool events carry the agent label and the prefixed id; the main agent's own events carry neither.
    let evs = f.sink.evs();
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::Tool { call_id, phase: ToolPhase::Denied, agent: Some(a), output: Some(o), .. } if call_id == "s1:toolu_w" && a == "alpha" && o == DENIED_TEXT)));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::Tool { call_id, phase: ToolPhase::Done, agent: Some(a), .. } if call_id == "s2:toolu_w" && a == "beta")));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::Tool { call_id, name, agent: None, .. } if call_id == "toolu_main" && name == "run_agents")));
    // The tool_result sent back to each sub agent keeps the model's original tool_use id.
    for s in sub_bodies(&f).iter().filter(|b| has_tool_result(b)) {
        let r = &last_results(s)[0];
        assert_eq!(r["tool_use_id"], "toolu_w");
        if marker(s) == "TASK-A" {
            assert_eq!(result_text(r), DENIED_TEXT);
            assert_eq!(r["is_error"], true);
        }
    }
    let text = result_text(&main_result(&f));
    assert!(text.contains("report TASK-A") && text.contains("report TASK-B"), "{text}");
}

#[tokio::test]
async fn approving_by_prefixed_id_from_outside_works_and_clear_denies_everything_pending() {
    let input = tasks(&[("alpha", "TASK-A"), ("beta", "TASK-B")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let rc = root_cell.clone();
    let f = fixture(move |b| write_route(rc.lock().unwrap().clone(), input.clone())(b)).await;
    *root_cell.lock().unwrap() = f.root.clone();
    f.sink.decide(|_, _, _| None); // nobody answers by themselves
    let driver = async {
        wait_for(|| f.approvals.pending_count() == 2).await;
        // A plain id does not exist: only the prefixed ones are pending.
        assert!(!f.approvals.resolve("toolu_w", ApprovalDecision::Once));
        assert!(f.approvals.resolve("s2:toolu_w", ApprovalDecision::Once));
        wait_for(|| f.root.join("b.txt").exists()).await;
        // Stop: the registry is cleared, the still pending call counts as denied.
        f.approvals.clear();
    };
    let (r, _) = tokio::join!(run(&f, "go"), driver);
    assert_eq!(r.unwrap().final_text, "main done");
    assert!(f.root.join("b.txt").exists());
    assert!(!f.root.join("a.txt").exists(), "a cleared approval is a denial");
    let denied = f.sink.evs().iter().any(|e| matches!(e, AgentEvent::Tool { call_id, phase: ToolPhase::Denied, .. } if call_id == "s1:toolu_w"));
    assert!(denied);
}

// ================================================================== criterion 6: status counter

#[tokio::test]
async fn status_returns_to_streaming_only_after_the_last_pending_approval() {
    let input = tasks(&[("alpha", "TASK-A"), ("beta", "TASK-B")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let rc = root_cell.clone();
    let f = fixture(move |b| write_route(rc.lock().unwrap().clone(), input.clone())(b)).await;
    *root_cell.lock().unwrap() = f.root.clone();
    f.sink.decide(|_, _, _| None);
    let streaming_after = |from: usize| f.sink.evs().iter().skip(from).any(|e| matches!(e, AgentEvent::Status(RunState::Streaming)));
    let driver = async {
        wait_for(|| f.approvals.pending_count() == 2).await;
        let mark = f.sink.evs().len();
        assert!(f.approvals.resolve("s1:toolu_w", ApprovalDecision::Once));
        wait_for(|| f.root.join("a.txt").exists()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!streaming_after(mark), "one approval is still pending: the status must not return to streaming");
        assert!(f.approvals.resolve("s2:toolu_w", ApprovalDecision::Once));
        wait_for(|| streaming_after(mark)).await;
    };
    let (r, _) = tokio::join!(run(&f, "go"), driver);
    r.unwrap();
    assert!(streaming_after(0));
}

// ================================================================== criterion 7: usage

#[tokio::test]
async fn sub_agent_usage_is_added_to_the_run_usage() {
    let input = tasks(&[("alpha", "TASK-A"), ("beta", "TASK-B")]);
    let f = fixture(move |b| if is_sub(b) { Reply::Sse(text_turn("r")) } else { main_reply(b, &input) }).await;
    let r = run(&f, "go").await.unwrap();
    // 2 main turns + 2 sub turns, each with input_tokens 10.
    assert_eq!(r.usage.unwrap()["input_tokens"], 40);
    let done = f.sink.evs().into_iter().find_map(|e| if let AgentEvent::Done { usage, .. } = e { usage } else { None }).unwrap();
    assert_eq!(done["input_tokens"], 40);
    // The 1-hour cache is for tasks only: neither the chat nor its sub agents ask for it.
    let bodies = f.mock.bodies.lock().unwrap();
    assert!(f.env.settings.task_cache_1h && bodies.iter().any(is_sub));
    assert!(bodies.iter().all(|b| b.to_string().contains("cache_control") && !b.to_string().contains("\"ttl\"")));
}

// ================================================================== criterion 8: events and secrecy

#[tokio::test]
async fn wire_payloads_carry_agent_and_sub_events_and_old_fields_stay() {
    let input = tasks(&[("alpha", "TASK-A")]);
    let f = fixture(move |b| if is_sub(b) { Reply::Sse(text_turn("r")) } else { main_reply(b, &input) }).await;
    run(&f, "go").await.unwrap();
    let wires: Vec<(&str, Value)> = f.sink.evs().iter().map(|e| to_wire("run-1", "t", e)).collect();
    let subs: Vec<&Value> = wires.iter().filter(|(n, _)| *n == "agent:sub").map(|(_, v)| v).collect();
    assert_eq!(subs.len(), 2);
    assert_eq!(subs[0], &json!({"runId":"run-1","agentId":"s1","name":"alpha","state":"started","rounds":0}));
    assert_eq!(subs[1], &json!({"runId":"run-1","agentId":"s1","name":"alpha","state":"done","rounds":1}));
    let main_tool = wires.iter().find(|(n, v)| *n == "agent:tool" && v["callId"] == "toolu_main").unwrap();
    assert!(main_tool.1["agent"].is_null());
    for k in ["runId", "callId", "name", "phase", "input", "output", "isError"] {
        assert!(main_tool.1.get(k).is_some(), "{k}");
    }
}

#[tokio::test]
async fn no_key_reaches_events_session_or_results_from_sub_agents() {
    let input = tasks(&[("alpha", "TASK-A")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let rc = root_cell.clone();
    let f = fixture(move |b| {
        if is_sub(b) {
            if has_tool_result(b) {
                Reply::Sse(text_turn(&format!("the key is {FAKE_KEY}")))
            } else {
                Reply::Sse(tool_turn("r1", "read_file", json!({"path": rc.lock().unwrap().join("notes.txt").to_string_lossy()})))
            }
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    *root_cell.lock().unwrap() = f.root.clone();
    std::fs::write(f.root.join("notes.txt"), format!("secret {FAKE_KEY}")).unwrap();
    run(&f, "go").await.unwrap();
    assert!(!f.sink.wire_dump().contains(FAKE_KEY), "events");
    assert!(!result_text(&main_result(&f)).contains(FAKE_KEY), "tool result handed to the main agent");
    let saved = serde_json::to_string(&f.sessions.sessions.lock().unwrap().values().map(|s| s.2.clone()).collect::<Vec<_>>()).unwrap();
    assert!(!saved.contains(FAKE_KEY), "session file");
}

async fn wait_for(cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting for a condition");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ================================================================== review fixes (F1, F2, F4, F5, F6)

#[tokio::test]
async fn agent_ids_and_call_prefixes_are_unique_across_run_agents_calls_of_one_run() {
    let input = tasks(&[("alpha", "TASK-A"), ("beta", "TASK-B")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let rc = root_cell.clone();
    let f = fixture(move |b| {
        if is_sub(b) {
            return write_route(rc.lock().unwrap().clone(), input.clone())(b);
        }
        let n = b["messages"].as_array().unwrap().iter().filter(|m| m["role"] == "user" && m["content"].to_string().contains("tool_result")).count();
        match n {
            0 | 1 => Reply::Sse(tool_turn(&format!("toolu_m{n}"), "run_agents", input.clone())),
            _ => Reply::Sse(text_turn("main done")),
        }
    })
    .await;
    *root_cell.lock().unwrap() = f.root.clone();
    run(&f, "go").await.unwrap();
    let ids: Vec<String> = f.sink.evs().into_iter().filter_map(|e| if let AgentEvent::SubAgent { agent_id, state: SubState::Started, .. } = e { Some(agent_id) } else { None }).collect();
    assert_eq!(ids, vec!["s1", "s2", "s3", "s4"], "{ids:?}");
    let mut calls: Vec<String> = f.sink.approvals().into_iter().map(|(c, _)| c).collect();
    calls.sort();
    assert_eq!(calls, vec!["s1:toolu_w", "s2:toolu_w", "s3:toolu_w", "s4:toolu_w"]);
}

#[tokio::test]
async fn max_tokens_and_other_stop_reasons_get_a_stopped_early_note_and_error_state() {
    let input = tasks(&[("cut", "TASK-A"), ("other", "TASK-B")]);
    let f = fixture(move |b| {
        if is_sub(b) {
            if marker(b) == "TASK-A" { Reply::Sse(turn(Some("I found the first"), None, "max_tokens")) } else { Reply::Sse(turn(None, None, "model_context_window_exceeded")) }
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    run(&f, "go").await.unwrap();
    let text = result_text(&main_result(&f));
    assert!(text.contains("### 1. cut (error, 1 rounds)\nI found the first\n[sub agent stopped early: max_tokens; the task may be incomplete]"), "{text}");
    assert!(text.contains("[sub agent stopped early: model_context_window_exceeded; the task may be incomplete]"), "{text}");
}

#[tokio::test]
async fn a_failed_sub_agent_report_lists_last_text_and_completed_writes() {
    let input = tasks(&[("writer", "TASK-A")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let rc = root_cell.clone();
    let f = fixture(move |b| {
        if is_sub(b) {
            if has_tool_result(b) {
                Reply::Http(429, "rate limited".into())
            } else {
                let p = rc.lock().unwrap().join("a.txt");
                Reply::Sse(turn(Some("writing a.txt now"), Some(("toolu_w", "write_file", json!({"path": p.to_string_lossy(), "content": "x"}))), "tool_use"))
            }
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    *root_cell.lock().unwrap() = f.root.clone();
    run(&f, "go").await.unwrap();
    assert!(f.root.join("a.txt").exists());
    let text = result_text(&main_result(&f));
    assert!(text.contains("writer (error, 2 rounds)"), "{text}");
    assert!(text.contains("writing a.txt now"), "{text}");
    assert!(text.contains("Completed before stopping:\n- write_file ") && text.contains("a.txt"), "{text}");
    assert!(text.contains("[sub agent failed:"), "{text}");
}

#[tokio::test]
async fn the_report_is_redacted_before_it_is_cut_at_the_cap() {
    let input = tasks(&[("long", "TASK-A")]);
    let f = fixture(move |b| {
        if is_sub(b) {
            Reply::Sse(text_turn(&format!("{}{FAKE_KEY}", "x".repeat(19_990))))
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    run(&f, "go").await.unwrap();
    let text = result_text(&main_result(&f));
    assert!(!text.contains("sk-ant"), "no part of the key survives the cut: {}", &text[text.len().saturating_sub(80)..]);
}

#[tokio::test]
async fn the_sub_agent_prompt_says_which_tools_it_does_not_have() {
    let input = tasks(&[("a", "TASK-A")]);
    let f = fixture(move |b| if is_sub(b) { Reply::Sse(text_turn("ok")) } else { main_reply(b, &input) }).await;
    run(&f, "go").await.unwrap();
    let sys = sub_bodies(&f)[0]["system"].to_string();
    assert!(sys.contains("todo_write, ask_user, memory_add, skill_save, propose_change and run_agents are NOT available"), "{sys}");
}

// ================================================================== review round 2 fixes (F1-F5)

/// Sub agent route: first request writes `a.txt` (with `text` before the call), later requests are answered by `after`.
fn write_then(root: Arc<Mutex<PathBuf>>, input: Value, text: String, after: impl Fn() -> Reply + Send + Sync + 'static) -> impl Fn(&Value) -> Reply + Send + Sync + 'static {
    move |b| {
        if is_sub(b) {
            if has_tool_result(b) {
                after()
            } else {
                let p = root.lock().unwrap().join("a.txt");
                Reply::Sse(turn(Some(&text), Some(("toolu_w", "write_file", json!({"path": p.to_string_lossy(), "content": "x"}))), "tool_use"))
            }
        } else {
            main_reply(b, &input)
        }
    }
}

#[tokio::test]
async fn f1_long_text_cut_by_max_tokens_still_ends_with_the_stopped_early_note() {
    let input = tasks(&[("cut", "TASK-A")]);
    let f = fixture(move |b| if is_sub(b) { Reply::Sse(turn(Some(&"y".repeat(60_000)), None, "max_tokens")) } else { main_reply(b, &input) }).await;
    run(&f, "go").await.unwrap();
    let text = result_text(&main_result(&f));
    assert!(text.contains("...[truncated]"), "the model text is clipped");
    assert!(text.trim_end().ends_with("[sub agent stopped early: max_tokens; the task may be incomplete]"), "{}", &text[text.len().saturating_sub(200)..]);
    assert!(text.chars().count() < 21_000, "stays near the cap: {}", text.chars().count());
}

#[tokio::test]
async fn f1_long_text_plus_write_plus_http_429_keeps_the_list_and_the_failure_note() {
    let input = tasks(&[("writer", "TASK-A")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let route = write_then(root_cell.clone(), input, "z".repeat(25_000), || Reply::Http(429, "rate limited".into()));
    let f = fixture(route).await;
    *root_cell.lock().unwrap() = f.root.clone();
    run(&f, "go").await.unwrap();
    assert!(f.root.join("a.txt").exists());
    let text = result_text(&main_result(&f));
    assert!(text.contains("Completed before stopping:\n- write_file ") && text.contains("a.txt"), "{}", &text[text.len().saturating_sub(300)..]);
    assert!(text.contains("[sub agent failed:"), "{}", &text[text.len().saturating_sub(300)..]);
    assert!(text.trim_end().ends_with(']'));
}

#[tokio::test]
async fn f2_max_tokens_after_an_approved_write_reports_the_write_and_the_last_text() {
    let input = tasks(&[("w", "TASK-A")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let route = write_then(root_cell.clone(), input, "about to write".into(), || Reply::Sse(turn(None, None, "max_tokens")));
    let f = fixture(route).await;
    *root_cell.lock().unwrap() = f.root.clone();
    run(&f, "go").await.unwrap();
    assert!(f.root.join("a.txt").exists());
    let text = result_text(&main_result(&f));
    assert!(text.contains("### 1. w (error, 2 rounds)"), "{text}");
    assert!(text.contains("about to write"), "last non-empty text: {text}");
    assert!(text.contains("Completed before stopping:\n- write_file ") && text.contains("a.txt"), "{text}");
    assert!(text.trim_end().ends_with("[sub agent stopped early: max_tokens; the task may be incomplete]"), "{text}");
}

#[tokio::test]
async fn f3_work_line_redacts_before_cutting_and_collapses_line_breaks() {
    let input = tasks(&[("sh", "TASK-A")]);
    // The key starts at about character 65 of the command, so an 80 character cut would leave part of it.
    let cmd = format!("echo {}{FAKE_KEY}\necho   second\n\necho third", "a".repeat(60));
    let c2 = cmd.clone();
    let f = fixture(move |b| {
        if is_sub(b) {
            if has_tool_result(b) { Reply::Http(429, "stop".into()) } else { Reply::Sse(tool_turn("toolu_c", "run_command", json!({"command": c2}))) }
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    run(&f, "go").await.unwrap();
    let text = result_text(&main_result(&f));
    assert!(!text.contains("sk-ant") && !text.contains("FAKEKEY"), "no part of the key: {text}");
    let line = text.lines().find(|l| l.starts_with("- run_command")).unwrap_or_else(|| panic!("{text}"));
    assert!(line.contains("echo aaaa"), "{line}");
    assert!(text.contains("[sub agent failed:"), "multi-line command did not add lines: {text}");
    assert!(!text.contains("\necho second"), "line breaks were collapsed: {text}");
}

#[tokio::test]
async fn f4_work_list_is_bounded_with_a_more_marker_and_failed_calls_are_listed() {
    let input = tasks(&[("many", "TASK-A")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let rc = root_cell.clone();
    let f = fixture(move |b| {
        if is_sub(b) {
            if has_tool_result(b) {
                Reply::Http(429, "stop".into())
            } else {
                let root = rc.lock().unwrap().clone();
                // 23 writes that succeed (new files) in one turn, plus one edit of a missing file that fails.
                let mut body = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}));
                for i in 0..24 {
                    let (name, input) = if i == 23 {
                        ("edit_file", json!({"path": root.join("missing.txt").to_string_lossy(), "old_string": "a", "new_string": "b"}))
                    } else {
                        ("write_file", json!({"path": root.join(format!("f{i}.txt")).to_string_lossy(), "content": "x"}))
                    };
                    body += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":format!("t{i}"),"name":name,"input":{}}}));
                    body += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}));
                    body += &ev("content_block_stop", json!({"type":"content_block_stop","index":i}));
                }
                body += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":5}}));
                body += &ev("message_stop", json!({"type":"message_stop"}));
                Reply::Sse(body)
            }
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    *root_cell.lock().unwrap() = f.root.clone();
    run(&f, "go").await.unwrap();
    let text = result_text(&main_result(&f));
    assert_eq!(text.lines().filter(|l| l.starts_with("- write_file")).count(), 20, "{text}");
    assert!(text.contains("(+3 more)"), "{text}");
    assert!(text.contains("failed:\n- edit_file "), "{text}");
}

#[tokio::test]
async fn f5_round_limit_report_keeps_the_last_text_and_the_completed_write() {
    let input = tasks(&[("looper", "TASK-A")]);
    let root_cell = Arc::new(Mutex::new(PathBuf::new()));
    let rc = root_cell.clone();
    let f = fixture(move |b| {
        if is_sub(b) {
            let root = rc.lock().unwrap().clone();
            if has_tool_result(b) {
                Reply::Sse(turn(Some("still working"), Some(("t", "list_dir", json!({"path": root.to_string_lossy()}))), "tool_use"))
            } else {
                Reply::Sse(tool_turn("toolu_w", "write_file", json!({"path": root.join("a.txt").to_string_lossy(), "content": "x"})))
            }
        } else {
            main_reply(b, &input)
        }
    })
    .await;
    *root_cell.lock().unwrap() = f.root.clone();
    run(&f, "go").await.unwrap();
    assert_eq!(sub_bodies(&f).len(), 10);
    let text = result_text(&main_result(&f));
    assert!(text.contains("still working"), "{text}");
    assert!(text.contains("Completed before stopping:\n- write_file ") && text.contains("a.txt"), "{text}");
    assert!(text.trim_end().ends_with("[sub agent stopped: reached the limit of 10 rounds]"), "{text}");
}
