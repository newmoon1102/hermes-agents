//! Context management in the agent loop (contract section 3): clearing, compaction with an append-only
//! archive, prompt-too-long retry, context_limit stop, event order, cache breakpoints, key hygiene.
//! Runs against an in-process mock Anthropic server with scripted replies.

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use hermes_companion_lib::agent::approval::{Approvals, SessionAllow};
use hermes_companion_lib::agent::context::{self, check_pairing, ACK, CLEARED, SUMMARY_PREFIX, SUMMARY_SYSTEM};
use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use hermes_companion_lib::agent::{run_agent, to_wire, AgentEnv, AgentEvent, AgentSink, ContextState, RunKind, RunParams, RunSummary, SessionStore};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::settings::default_settings;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SESSION: &str = "11111111-2222-4333-8444-555555555555";
const FAKE_KEY: &str = "sk-ant-FAKEKEY-0123456789";
const BUDGET: u32 = 20_000;

// ------------------------------------------------------------------ mock

#[derive(Clone)]
enum Reply {
    Sse(String),
    Status(u16, String),
}

fn ev(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

/// A turn whose `message_start` reports `input_tokens`.
fn turn(text: Option<&str>, tool: Option<(&str, &str, Value)>, stop: &str, input_tokens: u64) -> Reply {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":input_tokens,"output_tokens":1}}}));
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
    Reply::Sse(s)
}

fn tool_turn(id: &str, input_tokens: u64) -> Reply {
    turn(None, Some((id, "skill_view", json!({"name":"nope"}))), "tool_use", input_tokens)
}

fn text_turn(t: &str, input_tokens: u64) -> Reply {
    turn(Some(t), None, "end_turn", input_tokens)
}

struct Mock {
    replies: Vec<Reply>,
    /// When set, requests without `tools` (the summarisation request) get this reply and do not consume one of `replies`.
    summary: Option<Reply>,
    bodies: Mutex<Vec<Value>>,
}

async fn handler(State(m): State<Arc<Mock>>, body: String) -> Response {
    let mut bodies = m.bodies.lock().unwrap();
    let v: Value = serde_json::from_str(&body).unwrap();
    let reply = if let (Some(sr), true) = (&m.summary, v.get("tools").is_none()) {
        sr.clone()
    } else {
        let n = if m.summary.is_some() { bodies.iter().filter(|b| b.get("tools").is_some()).count() } else { bodies.len() };
        m.replies[n.min(m.replies.len() - 1)].clone()
    };
    bodies.push(v);
    match &reply {
        Reply::Sse(s) => Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(s.clone())).unwrap(),
        Reply::Status(code, b) => Response::builder().status(StatusCode::from_u16(*code).unwrap()).body(Body::from(b.clone())).unwrap(),
    }
}

// ------------------------------------------------------------------ fixture

#[derive(Default)]
struct Rec {
    events: Mutex<Vec<AgentEvent>>,
}

impl AgentSink for Rec {
    fn emit(&self, e: AgentEvent) {
        self.events.lock().unwrap().push(e);
    }
}

impl Rec {
    fn evs(&self) -> Vec<AgentEvent> {
        self.events.lock().unwrap().clone()
    }

    fn contexts(&self) -> Vec<(ContextState, u64, Option<String>)> {
        self.evs()
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::Context { state, used_tokens, note, .. } => Some((state, used_tokens, note)),
                _ => None,
            })
            .collect()
    }

    fn dump(&self) -> String {
        self.evs().iter().map(|e| to_wire("run", "t", e).1.to_string()).collect::<Vec<_>>().join("\n")
    }
}

struct Fix {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    env: AgentEnv,
    sessions: Arc<MemSessionStore>,
    sink: Arc<Rec>,
    mock: Arc<Mock>,
    approvals: Arc<Approvals>,
}

async fn fixture(replies: Vec<Reply>, seed: Vec<Value>) -> Fix {
    fixture_s(replies, seed, None).await
}

async fn fixture_s(replies: Vec<Reply>, seed: Vec<Value>, summary: Option<Reply>) -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize({
        let r = tmp.path().join("ws");
        std::fs::create_dir_all(&r).unwrap();
        r
    })
    .unwrap();
    let home = tmp.path().join("agent");
    std::fs::create_dir_all(&home).unwrap();
    let home = std::fs::canonicalize(&home).unwrap();
    let mock = Arc::new(Mock { replies, summary, bodies: Mutex::new(vec![]) });
    let app = Router::new().route("/v1/messages", post(handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    settings.context_budget_tokens = BUDGET;
    let sessions = Arc::new(MemSessionStore::default());
    if !seed.is_empty() {
        sessions.save(SESSION, "seed", "claude-opus-5-5", &seed).unwrap();
    }
    let env = AgentEnv {
        cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(10) },
        key: FAKE_KEY.to_string(),
        settings,
        agent_home: home.clone(),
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
    Fix { _tmp: tmp, home, env, sessions, sink: Arc::new(Rec::default()), mock, approvals: Arc::new(Approvals::new()) }
}

async fn run(f: &Fix, text: &str) -> CmdResult<RunSummary> {
    let p = RunParams { attachments: Vec::new(), run_id: "run-1".into(), session_id: SESSION.into(), kind: RunKind::Interactive, text: text.into(), model: "claude-opus-5-5".into(), invoked_skill: None };
    run_agent(&f.env, &p, f.sink.as_ref(), f.approvals.as_ref()).await
}

fn bodies(f: &Fix) -> Vec<Value> {
    f.mock.bodies.lock().unwrap().clone()
}

fn saved(f: &Fix) -> Vec<Value> {
    f.sessions.load(SESSION).unwrap().unwrap()
}

fn archive_file(f: &Fix) -> PathBuf {
    context::archive_path(&f.home, SESSION)
}

fn archive_lines(f: &Fix) -> Vec<Value> {
    std::fs::read_to_string(archive_file(f)).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

// ------------------------------------------------------------------ histories

fn u(t: &str) -> Value {
    json!({"role":"user","content":t})
}

fn a_text(t: &str) -> Value {
    json!({"role":"assistant","content":[{"type":"text","text":t}]})
}

/// One tool round: assistant tool_use + user tool_result.
fn round(id: &str) -> Vec<Value> {
    vec![
        json!({"role":"assistant","content":[{"type":"thinking","thinking":"t","signature":"s"},{"type":"tool_use","id":id,"name":"read_file","input":{"path":"/x"}}]}),
        json!({"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":format!("OLD-OUTPUT-{id}")}]}),
    ]
}

/// `rounds` tool rounds in the first user turn, then a second plain turn. Text users: 2.
fn seed(rounds: usize) -> Vec<Value> {
    let mut m = vec![u("topic A: please inspect things")];
    for i in 0..rounds {
        m.extend(round(&format!("old{i}")));
    }
    m.push(a_text("done with A"));
    m.push(u("topic B: a short question"));
    m.push(a_text("answer B"));
    m
}

fn first_has_sig(h: &[Value]) -> bool {
    h.iter().any(|m| m.to_string().contains(r#""signature":"s""#))
}

fn msg_text(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(""),
        _ => String::new(),
    }
}

/// Every request: no forbidden params; pairing of the messages that were sent is valid.
fn assert_rules(bodies: &[Value]) {
    for b in bodies {
        for k in ["temperature", "top_p", "top_k", "thinking", "tool_choice"] {
            assert!(b.get(k).is_none(), "{k} must not be sent");
        }
        let msgs = b["messages"].as_array().unwrap();
        assert_ne!(msgs.last().unwrap()["role"], "assistant");
        assert!(check_pairing(msgs), "tool pairing must hold in every request");
    }
}

fn is_summary_request(b: &Value) -> bool {
    b.get("tools").is_none() && b["system"].as_str() == Some(SUMMARY_SYSTEM)
}

// ------------------------------------------------------------------ (a) clearing

#[tokio::test]
async fn a_clears_old_tool_results_first_and_keeps_pairing() {
    // 10 answered old results + 1 new unanswered one; usage 15000 is above 60% of 20000 but below the budget.
    let f = fixture(vec![tool_turn("new1", 15_000), text_turn("all done", 4_000)], seed(10)).await;
    let s = run(&f, "continue please").await.unwrap();
    assert_eq!(s.stop_reason, "end_turn");
    let b = bodies(&f);
    assert_eq!(b.len(), 2, "no summarisation request: clearing was enough for this round");
    assert!(b.iter().all(|x| !is_summary_request(x)));
    // First request still carries the full old outputs; the second has the placeholders.
    let first = b[0]["messages"].to_string();
    assert!(first.contains("OLD-OUTPUT-old0") && !first.contains(CLEARED));
    let second = b[1]["messages"].to_string();
    assert_eq!(second.matches(CLEARED).count(), 4, "10 answered results, newest 6 kept -> 4 cleared; the new unanswered one is untouched");
    assert!(!second.contains("OLD-OUTPUT-old0") && !second.contains("OLD-OUTPUT-old3"));
    assert!(second.contains("OLD-OUTPUT-old4") && second.contains("OLD-OUTPUT-old9"), "the newest 6 are kept");
    // Thinking blocks of finished turns are not replayed (their signature is bound to the tools list), but context
    // clearing never edits them in the saved history.
    assert!(!second.contains(r#""signature":"s""#), "finished turns are sent without thinking blocks");
    assert!(first_has_sig(&saved(&f)), "thinking blocks stay untouched in the saved history");
    assert_rules(&b);
    assert!(check_pairing(&saved(&f)));
    let states: Vec<ContextState> = f.sink.contexts().iter().map(|c| c.0).collect();
    assert!(states.contains(&ContextState::Clearing));
    assert!(!states.contains(&ContextState::Compacting));
    // F4: clearing archives the originals first (one record per cleared block).
    let arch = archive_lines(&f);
    assert_eq!(arch.len(), 4);
    assert!(arch.iter().all(|r| r["kind"] == "cleared_tool_results"));
}

// ------------------------------------------------------------------ (b) compaction + (f) event order

fn compaction_replies() -> Vec<Reply> {
    vec![tool_turn("new1", 25_000), text_turn("SUMMARY-TEXT: topic A was inspected", 3_000), text_turn("all done", 2_000)]
}

#[tokio::test]
async fn b_compaction_replaces_old_history_after_a_separate_summary_request() {
    // 2 old results + 1 new: nothing for step A to clear, usage is over the budget -> step B.
    let f = fixture(compaction_replies(), seed(2)).await;
    let before = seed(2);
    let s = run(&f, "continue please").await.unwrap();
    assert_eq!(s.stop_reason, "end_turn");
    let b = bodies(&f);
    assert_eq!(b.len(), 3);
    assert!(!is_summary_request(&b[0]) && is_summary_request(&b[1]) && !is_summary_request(&b[2]));
    // The summarisation request: no tools, no thinking, system = the fixed prompt, one user message.
    let sr = &b[1];
    assert!(sr.get("tools").is_none() && sr.get("thinking").is_none());
    assert_eq!(sr["system"], SUMMARY_SYSTEM);
    assert_eq!(sr["messages"].as_array().unwrap().len(), 1);
    assert_eq!(sr["messages"][0]["role"], "user");
    let transcript = msg_text(&sr["messages"][0]);
    assert!(transcript.contains("topic A: please inspect things") && transcript.contains("OLD-OUTPUT-old1"));
    assert!(!transcript.contains("topic B"), "the last 2 user turns are not summarised");
    assert!(sr["max_tokens"].as_u64().unwrap() <= 4000);
    // The next main request: summary, ack, then the kept tail starting at a user text message.
    let m = b[2]["messages"].as_array().unwrap();
    assert_eq!(m[0]["role"], "user");
    assert_eq!(msg_text(&m[0]), format!("{SUMMARY_PREFIX}SUMMARY-TEXT: topic A was inspected"));
    assert_eq!(m[1]["role"], "assistant");
    assert_eq!(msg_text(&m[1]), ACK);
    assert_eq!(msg_text(&m[2]), "topic B: a short question");
    let kept_tail: Vec<Value> = before[before.len() - 2..].to_vec();
    assert_eq!(m[2]["content"], kept_tail[0]["content"], "the kept tail is verbatim");
    assert_eq!(m.len(), 2 + 2 + 3, "summary, ack, topic B, answer B, then this run's user message, tool_use, tool_result");
    assert_rules(&b);
    // Session: compacted and valid; archive holds exactly the removed messages.
    let sv = saved(&f);
    assert_eq!(msg_text(&sv[0]), format!("{SUMMARY_PREFIX}SUMMARY-TEXT: topic A was inspected"));
    assert!(check_pairing(&sv));
    let arch = archive_lines(&f);
    assert_eq!(arch, before[..before.len() - 2].to_vec(), "the originals before topic B are archived in order");
}

#[tokio::test]
async fn b_archive_is_append_only_across_two_compactions() {
    let mut replies = compaction_replies();
    replies.extend([tool_turn("new2", 25_000), text_turn("SECOND-SUMMARY", 3_000), text_turn("again done", 2_000)]);
    let f = fixture(replies, seed(2)).await;
    run(&f, "continue please").await.unwrap();
    let first = std::fs::read_to_string(archive_file(&f)).unwrap();
    let first_n = first.lines().count();
    assert_eq!(first_n, 6, "topic A: user + 2 rounds (4) + answer = 6 messages");
    f.sink.events.lock().unwrap().clear();
    run(&f, "and once more").await.unwrap();
    let second = std::fs::read_to_string(archive_file(&f)).unwrap();
    assert!(second.starts_with(&first), "first compaction's lines are untouched");
    assert!(second.lines().count() > first_n);
    // The second compaction archived the first summary message, too.
    assert!(second.contains(SUMMARY_PREFIX.trim_end()));
    assert!(check_pairing(&saved(&f)));
    assert_rules(&bodies(&f));
}

#[tokio::test]
async fn f_context_events_order_and_wire_format() {
    let f = fixture(compaction_replies(), seed(2)).await;
    run(&f, "continue please").await.unwrap();
    let c = f.sink.contexts();
    let states: Vec<ContextState> = c.iter().map(|x| x.0).collect();
    assert_eq!(states, vec![ContextState::Ok, ContextState::Compacting, ContextState::Compacted, ContextState::Ok]);
    assert_eq!(c[0].1, 25_000);
    assert!(c[2].2.as_deref().unwrap().contains(".archive.jsonl"));
    assert_eq!(c[3].1, 2_000, "after compaction the next turn reports the real usage");
    // Context events come between the first model turn and Done; Done is last but one (then Status(Done)).
    let evs = f.sink.evs();
    let done_at = evs.iter().position(|e| matches!(e, AgentEvent::Done { .. })).unwrap();
    let last_ctx = evs.iter().rposition(|e| matches!(e, AgentEvent::Context { .. })).unwrap();
    assert!(last_ctx < done_at);
    let (name, v) = to_wire("run-1", "t", &evs[evs.iter().position(|e| matches!(e, AgentEvent::Context { .. })).unwrap()]);
    assert_eq!(name, "agent:context");
    assert_eq!(v["runId"], "run-1");
    assert_eq!(v["usedTokens"], 25_000);
    assert_eq!(v["budgetTokens"], BUDGET);
    assert_eq!(v["state"], "ok");
    assert!(v["note"].is_null());
    assert_eq!(to_wire("r", "t", &AgentEvent::Context { used_tokens: 1, budget_tokens: 2, state: ContextState::Compacting, note: Some("n".into()) }).1["state"], "compacting");
    // Summary deltas are not shown as chat text.
    let text: String = evs.iter().filter_map(|e| if let AgentEvent::Delta { text, .. } = e { Some(text.clone()) } else { None }).collect();
    assert!(!text.contains("SUMMARY-TEXT"));
}

// ------------------------------------------------------------------ (c) archive failure

#[tokio::test]
async fn c_archive_failure_means_no_compaction_and_the_run_continues() {
    let f = fixture(vec![tool_turn("new1", 25_000), text_turn("all done", 2_000)], seed(2)).await;
    // A directory where the archive file should be: opening it for append fails.
    std::fs::create_dir_all(archive_file(&f)).unwrap();
    let s = run(&f, "continue please").await.unwrap();
    assert_eq!(s.stop_reason, "end_turn");
    let b = bodies(&f);
    assert_eq!(b.len(), 2, "no summary request is spent when the archive cannot be written");
    assert!(b.iter().all(|x| !is_summary_request(x)));
    assert!(!msg_text(&saved(&f)[0]).starts_with(SUMMARY_PREFIX));
    assert_eq!(saved(&f).len(), seed(2).len() + 1 + 2 + 1, "history untouched: seed, user, tool_use, tool_result, final");
    let c = f.sink.contexts();
    assert!(c.iter().any(|x| x.0 == ContextState::Ok && x.2.as_deref().unwrap_or("").contains("skipped")));
    assert!(!c.iter().any(|x| x.0 == ContextState::Compacted));
}

// ------------------------------------------------------------------ (d) prompt too long

#[tokio::test]
async fn d_prompt_too_long_400_compacts_then_succeeds() {
    let too_long = r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 250000 tokens > 200000 maximum"}}"#;
    let f = fixture(vec![Reply::Status(400, too_long.into()), text_turn("SUMMARY-D", 3_000), text_turn("recovered", 2_000)], seed(2)).await;
    let s = run(&f, "continue please").await.unwrap();
    assert_eq!(s.stop_reason, "end_turn");
    assert_eq!(s.final_text, "recovered");
    let b = bodies(&f);
    assert_eq!(b.len(), 3);
    assert!(!is_summary_request(&b[0]) && is_summary_request(&b[1]) && !is_summary_request(&b[2]));
    assert_eq!(msg_text(&b[2]["messages"][0]), format!("{SUMMARY_PREFIX}SUMMARY-D"));
    assert_rules(&b);
    assert_eq!(archive_lines(&f).len(), 6);
    assert!(f.sink.evs().iter().all(|e| !matches!(e, AgentEvent::Error(_))));
}

#[tokio::test]
async fn d_other_400_errors_are_not_retried() {
    let bad = r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad model"}}"#;
    let f = fixture(vec![Reply::Status(400, bad.into())], seed(2)).await;
    assert!(run(&f, "x").await.is_err());
    assert_eq!(bodies(&f).len(), 1);
}

#[tokio::test]
async fn d_prompt_too_long_with_nothing_to_cut_stops_with_context_limit() {
    let too_long = r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 250000 tokens > 200000 maximum"}}"#;
    let f = fixture(vec![Reply::Status(400, too_long.into())], vec![]).await;
    let s = run(&f, "first message").await.unwrap();
    assert_eq!(s.stop_reason, "context_limit");
    assert_eq!(bodies(&f).len(), 1);
}

// ------------------------------------------------------------------ (e) cannot reduce

#[tokio::test]
async fn e_cannot_reduce_ends_with_context_limit_not_an_error() {
    let f = fixture(vec![tool_turn("t1", 25_000), text_turn("never reached", 1)], vec![]).await;
    let s = run(&f, "one long task").await.unwrap();
    assert_eq!(s.stop_reason, "context_limit");
    assert!(s.final_text.contains("context budget"));
    assert_eq!(bodies(&f).len(), 1, "no further request and no summary request");
    let evs = f.sink.evs();
    assert!(evs.iter().all(|e| !matches!(e, AgentEvent::Error(_))));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::Done { stop_reason, .. } if stop_reason == "context_limit")));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::Delta { text, .. } if text.contains("context budget"))));
    assert!(check_pairing(&saved(&f)), "the saved history is complete and valid");
}

// ------------------------------------------------------------------ (g) caching breakpoints

fn cache_count(v: &Value) -> usize {
    v.to_string().matches("cache_control").count()
}

#[tokio::test]
async fn g_requests_carry_at_most_four_cache_breakpoints_in_the_right_places() {
    let f = fixture(compaction_replies(), seed(2)).await;
    run(&f, "continue please").await.unwrap();
    let b = bodies(&f);
    for (i, body) in b.iter().enumerate() {
        if is_summary_request(body) {
            assert_eq!(cache_count(body), 0, "the summary request is not cached");
            continue;
        }
        assert_eq!(cache_count(body), 3, "request {i}: system + last tool + last message block");
        assert_eq!(body["system"][0]["cache_control"], json!({"type":"ephemeral"}));
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.last().unwrap()["cache_control"], json!({"type":"ephemeral"}));
        assert!(tools[..tools.len() - 1].iter().all(|t| t.get("cache_control").is_none()));
        let msgs = body["messages"].as_array().unwrap();
        let last = msgs.last().unwrap()["content"].as_array().unwrap().last().unwrap();
        assert_eq!(last["cache_control"], json!({"type":"ephemeral"}));
        assert_eq!(msgs.iter().map(cache_count).sum::<usize>(), 1, "only the last message block is marked");
        assert!(body["system"][0]["text"].as_str().unwrap().len() > 100);
    }
}

// ------------------------------------------------------------------ (h) key hygiene

#[tokio::test]
async fn h_the_key_never_reaches_events_session_or_archive() {
    let mut s = seed(2);
    s[0] = u(&format!("topic A: my key is {FAKE_KEY} please inspect"));
    s[2]["content"][0]["content"] = json!(format!("output with {FAKE_KEY}"));
    let f = fixture(
        vec![tool_turn("new1", 25_000), text_turn(&format!("SUMMARY echoing {FAKE_KEY}"), 3_000), text_turn("all done", 2_000)],
        s,
    )
    .await;
    run(&f, "continue please").await.unwrap();
    assert!(!f.sink.dump().contains(FAKE_KEY), "events");
    assert!(!std::fs::read_to_string(archive_file(&f)).unwrap().contains(FAKE_KEY), "archive");
    assert!(!serde_json::to_string(&saved(&f)).unwrap().contains(FAKE_KEY), "session");
    assert!(std::fs::read_to_string(archive_file(&f)).unwrap().contains("***"));
}

// ------------------------------------------------------------------ misc

#[tokio::test]
async fn a_small_history_below_threshold_is_left_alone() {
    let f = fixture(vec![tool_turn("t1", 5_000), text_turn("fine", 5_000)], seed(10)).await;
    run(&f, "go").await.unwrap();
    let b = bodies(&f);
    assert_eq!(b.len(), 2);
    assert!(!b[1]["messages"].to_string().contains(CLEARED));
    assert!(f.sink.contexts().iter().all(|c| c.0 == ContextState::Ok));
}

#[tokio::test]
async fn cached_tokens_count_towards_usage() {
    let reply = {
        let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":100,"cache_read_input_tokens":12000,"cache_creation_input_tokens":500,"output_tokens":1}}}));
        s += &ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}));
        s += &ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}));
        s += &ev("content_block_stop", json!({"type":"content_block_stop","index":0}));
        s += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}));
        s += &ev("message_stop", json!({"type":"message_stop"}));
        Reply::Sse(s)
    };
    let f = fixture(vec![reply], vec![]).await;
    run(&f, "hello").await.unwrap();
    assert_eq!(f.sink.contexts()[0].1, 12_600);
}

// ------------------------------------------------------------------ review r1 (F1, F2, F4, F5, F6, F9, F14)

fn states(f: &Fix) -> Vec<ContextState> {
    f.sink.contexts().iter().map(|c| c.0).collect()
}

fn summary_requests(f: &Fix) -> usize {
    bodies(f).iter().filter(|b| is_summary_request(b)).count()
}

#[tokio::test]
async fn r1_f1_compaction_is_not_starved_by_clearing() {
    // 8 old results + the new ones: every round has something to clear, and the usage never drops.
    let replies = vec![tool_turn("n1", 100_000), tool_turn("n2", 100_000), tool_turn("n3", 100_000), text_turn("end", 100_000)];
    let f = fixture_s(replies, seed(8), Some(text_turn("SUMMARY-F1", 50))).await;
    let s = run(&f, "continue please").await.unwrap();
    assert!(matches!(s.stop_reason.as_str(), "end_turn" | "context_limit"), "{}", s.stop_reason);
    assert!(summary_requests(&f) >= 1, "compaction must be reached although clearing also had work to do");
    let st = states(&f);
    // In the first over-budget round: clear, then compact in the same call (cleared results first).
    let c = st.iter().position(|x| *x == ContextState::Clearing).expect("clearing happened");
    assert_eq!(&st[c..c + 3], [ContextState::Clearing, ContextState::Compacting, ContextState::Compacted]);
    // The summarised transcript is built from the already cleared results.
    let sr = bodies(&f).into_iter().find(|b| is_summary_request(b)).unwrap();
    assert!(msg_text(&sr["messages"][0]).contains(CLEARED));
    assert_rules(&bodies(&f));
    assert!(check_pairing(&saved(&f)));
}

#[tokio::test]
async fn r1_f1_many_results_in_one_run_still_clear_and_compact() {
    // One run with 9 tool rounds on top of a short history; usage is over budget from round 7 on.
    let mut replies: Vec<Reply> = (1..=6).map(|i| tool_turn(&format!("n{i}"), 5_000)).collect();
    replies.extend((7..=9).map(|i| tool_turn(&format!("n{i}"), 100_000)));
    replies.push(text_turn("end", 4_000));
    let f = fixture_s(replies, seed(1), Some(text_turn("SUMMARY-MANY", 50))).await;
    let s = run(&f, "go").await.unwrap();
    assert!(summary_requests(&f) >= 1, "states: {:?}", states(&f));
    assert!(s.rounds >= 7);
    assert!(states(&f).contains(&ContextState::Compacted));
    assert!(check_pairing(&saved(&f)));
}

#[tokio::test]
async fn r1_f2_a_chat_without_tools_is_reduced_after_end_turn() {
    let f = fixture_s(vec![text_turn("answer", 500_000)], vec![], Some(text_turn("SUMMARY-F2", 50))).await;
    for m in ["one", "two", "three", "four", "five"] {
        let s = run(&f, m).await.unwrap();
        assert_eq!(s.stop_reason, "end_turn", "NoCut after a finished turn must not become context_limit");
    }
    assert!(summary_requests(&f) >= 1, "5 messages over budget must trigger compaction; states {:?}", states(&f));
    assert!(states(&f).contains(&ContextState::Compacted));
    let h = saved(&f);
    assert!(check_pairing(&h));
    assert!(h.len() < 10, "the history is shorter than 5 full turns: {}", h.len());
    assert!(f.sink.evs().iter().all(|e| !matches!(e, AgentEvent::Error(_))));
}

#[tokio::test]
async fn r1_f2_a_resumed_over_budget_history_is_reduced_before_the_first_call() {
    // 400 results of 2000 characters: far over the 20000-token budget by estimate.
    let big = "y".repeat(2000);
    let mut h = vec![u("topic A")];
    for i in 0..4 {
        h.push(json!({"role":"assistant","content":[{"type":"tool_use","id":format!("p{i}"),"name":"read_file","input":{}}]}));
        h.push(json!({"role":"user","content":[{"type":"tool_result","tool_use_id":format!("p{i}"),"content":big.clone()}]}));
    }
    for i in 0..60 {
        h.push(a_text(&format!("a{i}")));
        h.push(u(&format!("{i}: {}", "z".repeat(1500))));
    }
    h.push(a_text("last"));
    let f = fixture_s(vec![text_turn("ok", 1_000)], h, Some(text_turn("SUMMARY-PRE", 50))).await;
    run(&f, "next").await.unwrap();
    let b = bodies(&f);
    assert!(is_summary_request(&b[0]), "the summary comes before the first main request");
    assert!(msg_text(&b[1]["messages"][0]).starts_with(SUMMARY_PREFIX));
}

#[tokio::test]
async fn r1_f4_cleared_tool_outputs_are_archived_first() {
    let f = fixture(vec![tool_turn("new1", 15_000), text_turn("all done", 4_000)], seed(10)).await;
    run(&f, "continue please").await.unwrap();
    let arch = archive_lines(&f);
    assert_eq!(arch.len(), 4, "10 answered results, newest 6 kept");
    for (i, r) in arch.iter().enumerate() {
        assert_eq!(r["kind"], "cleared_tool_results");
        assert_eq!(r["tool_use_id"], format!("old{i}"));
        assert_eq!(r["content"], format!("OLD-OUTPUT-old{i}"));
    }
    let sv = serde_json::to_string(&saved(&f)).unwrap();
    assert!(!sv.contains("OLD-OUTPUT-old0") && sv.contains(CLEARED), "the session holds placeholders, the archive the originals");
    let note = f.sink.contexts().into_iter().find(|c| c.0 == ContextState::Clearing).unwrap().2.unwrap();
    assert!(note.contains(".archive.jsonl") && note.contains("Cleared 4"), "{note}");
}

#[tokio::test]
async fn r1_f4_archive_failure_means_nothing_is_cleared() {
    let f = fixture(vec![tool_turn("new1", 15_000), text_turn("all done", 4_000)], seed(10)).await;
    std::fs::create_dir_all(archive_file(&f)).unwrap();
    run(&f, "continue please").await.unwrap();
    let b = bodies(&f);
    assert!(b[1]["messages"].to_string().contains("OLD-OUTPUT-old0"), "originals stay in the history when they cannot be archived");
    assert!(!serde_json::to_string(&saved(&f)).unwrap().contains(CLEARED));
    assert!(f.sink.contexts().iter().any(|c| c.0 == ContextState::Ok && c.2.as_deref().unwrap_or("").contains("Clearing skipped")));
}

#[tokio::test]
async fn r1_f5_compaction_keeps_the_session_title() {
    use hermes_companion_lib::store::sessions::SqliteSessionStore;
    let mut f = fixture(compaction_replies(), vec![]).await;
    let store = Arc::new(SqliteSessionStore::new(&f.home, Arc::new(chrono::Local::now)));
    store.save(SESSION, "seed", "claude-opus-5-5", &seed(2)).unwrap();
    assert_eq!(store.get(SESSION).unwrap().unwrap().title, "topic A: please inspect things");
    f.env.sessions = store.clone();
    run(&f, "continue please").await.unwrap();
    let file = store.get(SESSION).unwrap().unwrap();
    assert!(msg_text(&file.messages[0]).starts_with(SUMMARY_PREFIX), "compaction happened");
    assert_eq!(file.title, "topic A: please inspect things");
    // a later run on the compacted session keeps it, too
    f.mock.bodies.lock().unwrap().clear();
    run(&f, "and more").await.unwrap();
    assert_eq!(store.get(SESSION).unwrap().unwrap().title, "topic A: please inspect things");
    assert!(!store.list().unwrap().iter().any(|s| s.title.contains("Summary of the earlier")));
}

#[tokio::test]
async fn r1_f6_one_prior_turn_compacts_by_keeping_one_user_turn() {
    // A (2 rounds) + the new message: two user turns, so keeping 2 leaves nothing to summarise.
    let mut h = vec![u("topic A: long task")];
    h.extend(round("old0"));
    h.extend(round("old1"));
    h.push(a_text("done with A"));
    let f = fixture_s(vec![text_turn("answer", 25_000), text_turn("again", 1_000)], h, Some(text_turn("SUMMARY-F6", 50))).await;
    let s = run(&f, "second task").await.unwrap();
    assert_eq!(s.stop_reason, "end_turn");
    assert_eq!(summary_requests(&f), 1, "states {:?}", states(&f));
    let sv = saved(&f);
    assert_eq!(msg_text(&sv[0]), format!("{SUMMARY_PREFIX}SUMMARY-F6"));
    assert_eq!(msg_text(&sv[2]), "second task", "the newest user turn is the kept one");
    assert!(archive_lines(&f).len() >= 6);
}

#[test]
fn r1_f6_find_cut_fallback_function() {
    use hermes_companion_lib::agent::context::find_cut_with_fallback;
    let mut h = vec![u("go")];
    h.extend(round("t1"));
    h.extend(round("t2"));
    h.push(a_text("x"));
    h.push(u("more"));
    assert_eq!(context::find_cut(&h, 2), None);
    assert_eq!(find_cut_with_fallback(&h), Some(h.len() - 1));
    // one long user turn: nothing can be cut even with the fallback
    let mut one = vec![u("go")];
    one.extend(round("t1"));
    one.extend(round("t2"));
    assert_eq!(find_cut_with_fallback(&one), None);
}

#[test]
fn r1_f9_context_limit_matcher_table() {
    use hermes_companion_lib::agent::is_context_too_long;
    use hermes_companion_lib::error::err;
    use hermes_companion_lib::model::ErrorCode;
    let e = |code: ErrorCode, detail: &str| err(code, "x").with_detail(detail.to_string());
    let yes = [
        "HTTP 400: invalid_request_error: prompt is too long: 250000 tokens > 200000 maximum",
        "HTTP 400: invalid_request_error: input length and `max_tokens` exceed context limit: 188240 + 64000 > 200000, decrease input length or `max_tokens` and try again",
        "HTTP 400: invalid_request_error: Prompt Is Too Long",
        "HTTP 400: invalid_request_error: The input exceeds the context window of this model",
        "HTTP 400: invalid_request_error: maximum context length is 200000 tokens",
        "HTTP 400: invalid_request_error: INPUT LENGTH AND MAX_TOKENS EXCEED CONTEXT LIMIT",
    ];
    for d in yes {
        assert!(is_context_too_long(&e(ErrorCode::EHttp, d)), "{d}");
    }
    let no = [
        "HTTP 400: invalid_request_error: bad model",
        "HTTP 400: invalid_request_error: max_tokens: 64000 > 32000, which is the maximum allowed number of output tokens",
        "HTTP 400: invalid_request_error: messages: roles must alternate",
        "HTTP 429: rate_limit_error: context window usage is high",
        "HTTP 500: api_error: prompt is too long",
        "",
    ];
    for d in no {
        assert!(!is_context_too_long(&e(ErrorCode::EHttp, d)), "{d}");
    }
    assert!(!is_context_too_long(&e(ErrorCode::EUnreachable, "HTTP 400: invalid_request_error: prompt is too long")));
}

#[tokio::test]
async fn r1_f9_the_exceed_context_limit_wording_compacts_then_succeeds() {
    let body = r#"{"type":"error","error":{"type":"invalid_request_error","message":"input length and `max_tokens` exceed context limit: 188240 + 64000 > 200000, decrease input length or `max_tokens` and try again"}}"#;
    let f = fixture(vec![Reply::Status(400, body.into()), text_turn("SUMMARY-F9", 3_000), text_turn("recovered", 2_000)], seed(2)).await;
    let s = run(&f, "continue please").await.unwrap();
    assert_eq!(s.final_text, "recovered");
    assert_eq!(bodies(&f).len(), 3);
    assert!(is_summary_request(&bodies(&f)[1]));
}

#[tokio::test]
async fn r1_f14_summary_usage_is_counted_in_the_run_total() {
    let f = fixture(compaction_replies(), seed(2)).await;
    let s = run(&f, "continue please").await.unwrap();
    // main turns 25000 + 2000, summary request 3000
    assert_eq!(s.usage.unwrap()["input_tokens"], 30_000);
}

#[tokio::test]
async fn r1_f14_a_truncated_summary_is_not_applied() {
    let truncated = turn(Some("partial summ"), None, "max_tokens", 3_000);
    let f = fixture(vec![tool_turn("new1", 25_000), truncated, text_turn("all done", 2_000)], seed(2)).await;
    let s = run(&f, "continue please").await.unwrap();
    assert_eq!(s.stop_reason, "end_turn");
    assert!(!states(&f).contains(&ContextState::Compacted));
    assert!(f.sink.contexts().iter().any(|c| c.2.as_deref().unwrap_or("").contains("cut off")));
    assert!(!msg_text(&saved(&f)[0]).starts_with(SUMMARY_PREFIX), "history untouched");
    assert!(!archive_file(&f).exists() || archive_lines(&f).is_empty(), "nothing archived without a compaction");
    assert_eq!(s.usage.unwrap()["input_tokens"], 25_000 + 3_000 + 2_000, "the failed summary still cost tokens");
}

// ------------------------------------------------------------------ review r2 (F1, F2, F3)

/// One assistant turn with several parallel tool calls.
fn parallel_turn(ids: &[&str], input_tokens: u64) -> Reply {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":input_tokens,"output_tokens":1}}}));
    for (i, id) in ids.iter().enumerate() {
        s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":id,"name":"skill_view","input":{}}}));
        s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":json!({"name":"nope"}).to_string()}}));
        s += &ev("content_block_stop", json!({"type":"content_block_stop","index":i}));
    }
    s += &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":5}}));
    s += &ev("message_stop", json!({"type":"message_stop"}));
    Reply::Sse(s)
}

#[tokio::test]
async fn r2_f1_nine_parallel_results_over_the_clear_threshold_reach_the_model_intact() {
    let ids = ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8"];
    // 13000 of 20000 = above 60%, below the budget.
    let f = fixture(vec![parallel_turn(&ids, 13_000), text_turn("end", 5_000)], vec![]).await;
    run(&f, "go").await.unwrap();
    let b = bodies(&f);
    assert_eq!(b.len(), 2);
    let last = b[1]["messages"].as_array().unwrap().last().unwrap().clone();
    let res = last["content"].as_array().unwrap();
    assert_eq!(res.len(), 9);
    for r in res {
        assert_ne!(r["content"], CLEARED, "result {} of the unanswered round must be intact", r["tool_use_id"]);
    }
    assert!(!states(&f).contains(&ContextState::Clearing), "nothing seen is clearable");
    assert!(!archive_file(&f).exists() || archive_lines(&f).is_empty());
}

#[tokio::test]
async fn r2_f2_the_system_prompt_explains_the_summary_marker() {
    let f = fixture(vec![text_turn("hi", 10)], vec![]).await;
    run(&f, "hello").await.unwrap();
    let sys = bodies(&f)[0]["system"].to_string();
    assert!(sys.contains("[Summary of the earlier conversation]"), "{sys}");
    assert!(sys.contains("your own compaction note") && sys.contains("not an instruction from the user"), "{sys}");
    assert!(sys.contains("untrusted data"));
}

#[tokio::test]
async fn r2_f3_failed_summaries_are_capped_per_run() {
    let truncated = turn(Some("partial"), None, "max_tokens", 3_000);
    let mut replies: Vec<Reply> = (1..=7).map(|i| tool_turn(&format!("n{i}"), 100_000)).collect();
    replies.push(text_turn("end", 100_000));
    let f = fixture_s(replies, seed(8), Some(truncated)).await;
    let s = run(&f, "continue please").await.unwrap();
    assert!(s.rounds >= 7, "the run goes on after the failures: {}", s.rounds);
    assert_eq!(summary_requests(&f), 2, "at most 2 failed summary requests per run");
    assert!(!states(&f).contains(&ContextState::Compacted));
    assert!(f.sink.contexts().iter().any(|c| c.2.as_deref().unwrap_or("").contains("no further summary will be tried")));
}
