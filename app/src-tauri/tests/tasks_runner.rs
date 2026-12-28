//! Background task runner against an in-process mock Anthropic server: queue, folder lock, limits, waiting for the
//! user, stopping, permissions, audit and events. The runner is the real one; only the host (API address, key and
//! event recorder) is a test double.

mod common;

use axum::body::Body;
use axum::extract::State;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use common::CollectSink;
use hermes_companion_lib::agent::{to_wire, AgentEnv, AgentEvent, AgentSink, NoProposals, SessionStore};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::commands::agent::stop_any_run;
use hermes_companion_lib::commands::settings::add_workspace;
use hermes_companion_lib::commands::tasks::{archive_task, stop_all_tasks, stop_task, submit_task};
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::model::*;
use hermes_companion_lib::state::AppState;
use hermes_companion_lib::tasks::{BranchMode, TaskHost, TaskInput, TaskLimits, TaskPermission, TaskRecord, TaskRunner, TaskStatus, TaskUpdate, TaskWaitingKind};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use TaskPermission::*;
use TaskStatus::*;

const FAKE_KEY: &str = "sk-ant-FAKEKEY-0123456789";
const BODY_MARK: &str = "RESPONSE-BODY-MARK";

// ------------------------------------------------------------------ mock Anthropic

fn turn_with(blocks: &[Value], stop: &str, input_tokens: u64) -> String {
    let ev = |v: Value| format!("event: {}\ndata: {v}\n\n", v["type"].as_str().unwrap());
    let mut s = ev(json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":input_tokens,"output_tokens":1}}}));
    for (i, b) in blocks.iter().enumerate() {
        let (start, delta) = if b["type"] == "text" {
            (json!({"type":"text","text":""}), json!({"type":"text_delta","text":b["text"]}))
        } else {
            (json!({"type":"tool_use","id":b["id"],"name":b["name"],"input":{}}), json!({"type":"input_json_delta","partial_json":b["input"].to_string()}))
        };
        s += &ev(json!({"type":"content_block_start","index":i,"content_block":start}));
        s += &ev(json!({"type":"content_block_delta","index":i,"delta":delta}));
        s += &ev(json!({"type":"content_block_stop","index":i}));
    }
    s += &ev(json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":5}}));
    s + &ev(json!({"type":"message_stop"}))
}

fn say(text: &str) -> String {
    turn_with(&[json!({"type":"text","text":text})], "end_turn", 10)
}

fn call(id: &str, name: &str, input: Value) -> String {
    turn_with(&[json!({"type":"tool_use","id":id,"name":name,"input":input})], "tool_use", 10)
}

fn write(id: &str, path: &str) -> String {
    call(id, "write_file", json!({"path":path,"content":"hello\n"}))
}

/// Replies per task title (the first line of the session); the last one repeats. No script = "done".
#[derive(Default)]
struct Mock {
    scripts: Mutex<HashMap<String, Vec<String>>>,
    /// Requests that get no reply yet: every one of a title, or only the n-th (from 0) as `title#n`.
    held: Mutex<HashSet<String>>,
    bodies: Mutex<Vec<(String, Value)>>,
    unauthorized: Mutex<bool>,
}

async fn handler(State(m): State<Arc<Mock>>, body: String) -> Response {
    let body: Value = serde_json::from_str(&body).unwrap();
    let first = &body["messages"][0]["content"];
    let title = first.as_str().or(first[0]["text"].as_str()).unwrap().lines().next().unwrap().to_string();
    let n = {
        let mut b = m.bodies.lock().unwrap();
        b.push((title.clone(), body));
        b.iter().filter(|(t, _)| *t == title).count() - 1
    };
    let this_request = format!("{title}#{n}");
    while m.held.lock().unwrap().iter().any(|h| *h == title || *h == this_request) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    if *m.unauthorized.lock().unwrap() {
        return Response::builder().status(401).body(Body::from(json!({"error":{"type":"authentication_error","message":format!("{BODY_MARK} {FAKE_KEY}")}}).to_string())).unwrap();
    }
    let reply = m.scripts.lock().unwrap().get(&title).map(|s| s[n.min(s.len() - 1)].clone()).unwrap_or_else(|| say("done"));
    Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(reply)).unwrap()
}

// ------------------------------------------------------------------ fixture

struct Host {
    st: Arc<AppState>,
    port: u16,
    events: Arc<CollectSink>,
    wires: Arc<Mutex<Vec<(&'static str, Value)>>>,
    updates: Arc<Mutex<Vec<(Instant, TaskUpdate)>>>,
}

struct WireSink {
    run_id: String,
    events: Arc<CollectSink>,
    wires: Arc<Mutex<Vec<(&'static str, Value)>>>,
}

impl AgentSink for WireSink {
    fn emit(&self, ev: AgentEvent) {
        self.wires.lock().unwrap().push(to_wire(&self.run_id, "t", &ev));
        self.events.emit(ev);
    }
}

impl TaskHost for Host {
    fn settings(&self) -> AppSettings {
        self.st.settings()
    }

    fn env(&self, settings: AppSettings) -> CmdResult<AgentEnv> {
        let st = &self.st;
        Ok(AgentEnv {
            cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{}", self.port), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(20) },
            key: FAKE_KEY.into(),
            settings,
            agent_home: st.agent_home.clone(),
            sessions: st.sessions.clone(),
            memory: st.memory.clone(),
            skills: st.skills.clone(),
            clock: st.clock.clone(),
            session_allow: st.session_allow.clone(),
            audit: st.audit.clone(),
            protected: st.protected_paths(),
            brave_key: None,
            brave_base: None,
            github_key: None,
            github_bases: None,
            proposals: Arc::new(NoProposals),
        })
    }

    fn sink(&self, run_id: &str) -> Arc<dyn AgentSink> {
        Arc::new(WireSink { run_id: run_id.into(), events: self.events.clone(), wires: self.wires.clone() })
    }

    fn updated(&self, u: &TaskUpdate) {
        self.updates.lock().unwrap().push((Instant::now(), u.clone()));
    }
}

struct Fix {
    tmp: tempfile::TempDir,
    st: Arc<AppState>,
    mock: Arc<Mock>,
    ws: String,
    wires: Arc<Mutex<Vec<(&'static str, Value)>>>,
    updates: Arc<Mutex<Vec<(Instant, TaskUpdate)>>>,
}

async fn fixture() -> Fix {
    fixture_with_minute(Duration::from_secs(60)).await
}

async fn fixture_with_minute(minute: Duration) -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let st = Arc::new(AppState::new(tmp.path().join("config"), tmp.path().join("data")));
    let mock = Arc::new(Mock::default());
    let app = Router::new().route("/v1/messages", post(handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (wires, updates) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
    let host = Host { st: st.clone(), port, events: Arc::default(), wires: wires.clone(), updates: updates.clone() };
    let runner = TaskRunner::with_minute(st.tasks.clone(), st.runs.clone(), Arc::new(host), minute);
    assert!(st.task_control.set(Arc::new(runner)).is_ok());
    let mut f = Fix { tmp, st, mock, ws: String::new(), wires, updates };
    f.ws = f.folder("ws");
    f
}

impl Fix {
    /// A new allowed folder.
    fn folder(&self, rel: &str) -> String {
        let p = self.tmp.path().join(rel);
        std::fs::create_dir_all(&p).unwrap();
        add_workspace(&self.st, &p).unwrap()
    }

    fn file(&self, name: &str) -> PathBuf {
        Path::new(&self.ws).join(name)
    }

    fn save(&self, title: &str, permission: TaskPermission, edit: impl FnOnce(&mut TaskInput)) -> String {
        let mut i = TaskInput {
            branch_mode: Default::default(),
            id: None,
            title: title.into(),
            request: "Do it".into(),
            done_when: None,
            workspace: self.ws.clone(),
            model: None,
            skill: None,
            permission,
            limits: None,
        };
        edit(&mut i);
        self.st.tasks.save_draft(&i, "user", &self.st.settings(), self.st.skills.as_ref()).unwrap().id
    }

    fn submit(&self, id: &str) {
        assert_eq!(submit_task(&self.st, id).unwrap().status, Queued);
    }

    fn start(&self, title: &str, permission: TaskPermission, script: Vec<String>) -> String {
        self.script(title, script);
        let id = self.save(title, permission, |_| {});
        self.submit(&id);
        id
    }

    fn script(&self, title: &str, script: Vec<String>) {
        if !script.is_empty() {
            self.mock.scripts.lock().unwrap().insert(title.into(), script);
        }
    }

    fn hold(&self, titles: &[&str]) {
        self.mock.held.lock().unwrap().extend(titles.iter().map(|t| t.to_string()));
    }

    fn release(&self, title: &str) {
        self.mock.held.lock().unwrap().remove(title);
    }

    fn get(&self, id: &str) -> TaskRecord {
        self.st.tasks.get(id).unwrap()
    }

    fn status(&self, id: &str) -> TaskStatus {
        self.get(id).status
    }

    async fn until(&self, what: &str, ok: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(15);
        while !ok() {
            assert!(Instant::now() < end, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn reach(&self, id: &str, s: TaskStatus) -> TaskRecord {
        // The event follows the stored record; wait for both.
        self.until(&format!("task to be {s:?}, was {:?}", self.get(id)), || self.status(id) == s && self.statuses(id).last() == Some(&s)).await;
        self.get(id)
    }

    fn decide(&self, id: &str, d: ApprovalDecision) {
        let t = self.get(id);
        let a = self.st.runs.lock().unwrap()[t.run_id.as_deref().unwrap()].approvals.clone();
        assert!(a.resolve(&t.waiting.unwrap().call_id, d));
    }

    fn bodies(&self, title: &str) -> Vec<Value> {
        self.mock.bodies.lock().unwrap().iter().filter(|(t, _)| t == title).map(|(_, b)| b.clone()).collect()
    }

    fn tools(&self, title: &str) -> Vec<String> {
        self.bodies(title)[0]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
    }

    fn statuses(&self, id: &str) -> Vec<TaskStatus> {
        let mut v: Vec<TaskStatus> = self.updates.lock().unwrap().iter().filter(|(_, u)| u.id == id).map(|(_, u)| u.status).collect();
        v.dedup();
        v
    }

    fn audit(&self) -> Vec<AuditEntry> {
        self.st.audit.read_all().unwrap().into_iter().filter(|e| e.actor == "agent").collect()
    }
}

/// The text of the last user message of a request (tool results included).
fn last_message(body: &Value) -> String {
    body["messages"].as_array().unwrap().last().unwrap()["content"].to_string()
}

// ------------------------------------------------------------------ queue and folder lock

#[tokio::test(flavor = "multi_thread")]
async fn two_tasks_run_and_the_third_waits_for_a_slot() {
    let f = fixture().await;
    f.hold(&["a", "b", "c"]);
    let ids: Vec<String> = ["a", "b", "c"].iter().map(|t| f.start(t, ReadOnly, vec![])).collect();
    f.reach(&ids[0], Running).await;
    f.reach(&ids[1], Running).await;
    f.until("both requests", || f.bodies("a").len() + f.bodies("b").len() == 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!((f.status(&ids[2]), f.bodies("c").len()), (Queued, 0));
    f.release("a");
    f.reach(&ids[0], Done).await;
    f.reach(&ids[2], Running).await;
    assert_eq!(f.status(&ids[1]), Running);
    f.release("b");
    f.release("c");
    f.reach(&ids[1], Done).await;
    f.reach(&ids[2], Done).await;
    f.until("runs to be unregistered", || f.st.runs.lock().unwrap().is_empty()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn write_tasks_of_one_folder_run_one_by_one_while_read_only_ones_do_not_wait() {
    let f = fixture().await;
    f.hold(&["w1"]);
    let w1 = f.start("w1", Edit, vec![]);
    f.reach(&w1, Running).await;
    let w2 = f.start("w2", EditAndRun, vec![]);
    let r = f.start("r", ReadOnly, vec![]);
    f.reach(&r, Done).await;
    // The folder inside the locked one is locked too; an unrelated folder is not.
    let inner = f.folder("ws/inner");
    let other = f.folder("other");
    let nested = f.save("nested", Edit, |i| i.workspace = inner);
    let free = f.save("free", Edit, |i| i.workspace = other);
    f.submit(&nested);
    f.submit(&free);
    f.reach(&free, Done).await;
    assert_eq!((f.status(&w1), f.status(&w2), f.status(&nested)), (Running, Queued, Queued));
    f.release("w1");
    let w1 = f.reach(&w1, Done).await;
    let w2 = f.reach(&w2, Done).await;
    let nested = f.reach(&nested, Done).await;
    assert!(w1.finished_at <= w2.started_at && w2.finished_at <= nested.started_at, "one after the other, oldest first");
}

// ------------------------------------------------------------------ results and limits

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_task_stores_its_report_totals_and_a_session() {
    let f = fixture().await;
    let id = f.save("Check docs", ReadOnly, |i| i.done_when = Some("A list exists".into()));
    f.script("Check docs", vec![call("t1", "list_dir", json!({"path":"."})), say(&"é".repeat(20_001))]);
    f.submit(&id);
    let t = f.reach(&id, Done).await;
    assert_eq!((t.stop_reason.as_deref(), t.rounds, t.tokens_in, t.tokens_out), (Some("end_turn"), 2, 20, 10));
    assert_eq!(t.final_text.unwrap().chars().count(), 20_000);
    assert!(t.started_at.is_some() && t.finished_at.is_some());
    let s = f.st.sessions.get(&format!("task-{id}")).unwrap().unwrap();
    assert_eq!((s.title.as_str(), s.messages[0]["content"].as_str()), ("Check docs", Some("Check docs\n\nDo it\n\nDone when: A list exists")));
    assert_eq!(f.statuses(&id), [Queued, Running, Done]);
}

/// Replace the usage of a mock turn's `message_start`.
fn with_usage(turn: String, usage: Value) -> String {
    let old = r#""usage":{"input_tokens":10,"output_tokens":1}"#;
    assert!(turn.contains(old));
    turn.replace(old, &format!(r#""usage":{usage}"#))
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_counters_are_summed_into_the_record_and_the_updates() {
    let f = fixture().await;
    let first = with_usage(call("t1", "list_dir", json!({"path":"."})), json!({"input_tokens":10,"cache_creation_input_tokens":900,"output_tokens":1}));
    let second = with_usage(say("done"), json!({"input_tokens":20,"cache_read_input_tokens":900,"cache_creation_input_tokens":70,"output_tokens":1}));
    let id = f.start("cached", ReadOnly, vec![first, second]);
    let t = f.reach(&id, Done).await;
    assert_eq!((t.tokens_in, t.cache_read, t.cache_created), (1_900, 900, 970));
    let last = f.updates.lock().unwrap().last().unwrap().1.clone();
    let wire = serde_json::to_value(&last).unwrap();
    assert_eq!((&wire["tokensIn"], &wire["cacheRead"], &wire["cacheCreated"]), (&json!(1_900), &json!(900), &json!(970)));
    // Counters also reach the record while the task is still running.
    f.script("live", vec![with_usage(call("t1", "list_dir", json!({"path":"."})), json!({"input_tokens":1,"cache_read_input_tokens":5,"output_tokens":1})), say("done")]);
    f.hold(&["live#1"]);
    let live = f.start("live", ReadOnly, vec![]);
    f.until("the second request", || f.bodies("live").len() == 2).await;
    let t = f.get(&live);
    assert_eq!((t.status, t.tokens_in, t.cache_read, t.cache_created), (Running, 6, 5, 0));
    f.release("live#1");
    f.reach(&live, Done).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_asks_for_the_one_hour_cache_only_while_the_setting_is_on() {
    let f = fixture().await;
    let script = || vec![call("t1", "list_dir", json!({"path":"."})), say("done")];
    let on = f.start("on", ReadOnly, script());
    f.reach(&on, Done).await;
    f.st.settings.write().unwrap().task_cache_1h = false;
    let off = f.start("off", ReadOnly, script());
    f.reach(&off, Done).await;

    let hour = json!({"type":"ephemeral","ttl":"1h"});
    let five_min = json!({"type":"ephemeral"});
    for (title, prefix) in [("on", &hour), ("off", &five_min)] {
        let bodies = f.bodies(title);
        assert_eq!(bodies.len(), 2);
        for b in bodies {
            let marked = b["tools"].as_array().unwrap().iter().filter_map(|t| t.get("cache_control")).collect::<Vec<_>>();
            assert_eq!(marked, [prefix], "{title}");
            assert_eq!(&b["system"][0]["cache_control"], prefix, "{title}");
            let last = b["messages"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap().last().unwrap();
            assert_eq!(last["cache_control"], five_min, "{title}: messages stay at 5 minutes");
            assert_eq!(b.to_string().matches("cache_control").count(), 3, "{title}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_limit_stops_the_task_with_its_reason() {
    let f = fixture_with_minute(Duration::from_millis(300)).await;
    let limits = |r, m, k| Some(TaskLimits { max_rounds: r, max_minutes: m, max_tokens: k });
    let look = |tokens| turn_with(&[json!({"type":"tool_use","id":"t","name":"list_dir","input":{"path":"."}})], "tool_use", tokens);
    f.script("rounds", vec![look(10)]);
    f.script("tokens", vec![look(4_000)]);
    f.hold(&["minutes"]);
    let rounds = f.save("rounds", ReadOnly, |i| i.limits = limits(3, 480, 500_000));
    let tokens = f.save("tokens", ReadOnly, |i| i.limits = limits(100, 480, 10_000));
    let minutes = f.save("minutes", ReadOnly, |i| i.limits = limits(25, 1, 500_000));
    for id in [&rounds, &tokens, &minutes] {
        f.submit(id);
    }
    let t = f.reach(&rounds, Stopped).await;
    assert_eq!((t.stop_reason.as_deref(), t.rounds), (Some("max_rounds"), 3));
    let t = f.reach(&tokens, Stopped).await;
    assert_eq!((t.stop_reason.as_deref(), t.rounds, t.tokens_in, t.tokens_out), (Some("max_tokens"), 3, 12_000, 15));
    assert_eq!(f.bodies("tokens").len(), 3, "no request after the limit");
    let t = f.reach(&minutes, Stopped).await;
    assert_eq!(t.stop_reason.as_deref(), Some("max_minutes"));
    f.until("runs to be unregistered", || f.st.runs.lock().unwrap().is_empty()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_time_limit_also_ends_a_task_that_waits_for_the_user() {
    let f = fixture_with_minute(Duration::from_millis(500)).await;
    f.script("w", vec![write("t1", "a.txt")]);
    let id = f.save("w", Edit, |i| i.limits = Some(TaskLimits { max_minutes: 1, ..Default::default() }));
    f.submit(&id);
    f.reach(&id, Waiting).await;
    let t = f.reach(&id, Stopped).await;
    assert_eq!((t.stop_reason.as_deref(), t.waiting), (Some("max_minutes"), None));
    assert!(!f.file("a.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_off_reply_is_a_failure_not_the_token_limit() {
    let f = fixture().await;
    let id = f.start("cut", ReadOnly, vec![turn_with(&[json!({"type":"text","text":"half"})], "max_tokens", 10)]);
    let t = f.reach(&id, Failed).await;
    assert_eq!((t.stop_reason.as_deref(), t.final_text.as_deref()), (Some("error:max_tokens"), Some("half")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rerun_continues_the_session_and_says_why_the_last_run_stopped() {
    let f = fixture().await;
    f.script("again", vec![call("t", "list_dir", json!({"path":"."})), say("ok")]);
    let id = f.save("again", ReadOnly, |i| i.limits = Some(TaskLimits { max_rounds: 1, ..Default::default() }));
    f.submit(&id);
    let first = f.reach(&id, Stopped).await;
    f.submit(&id);
    let second = f.reach(&id, Done).await;
    assert_ne!(first.run_id, second.run_id);
    let body = &f.bodies("again")[1];
    assert!(last_message(body).contains("Continue: previous run stopped because max_rounds"), "{body}");
    assert!(body["messages"].as_array().unwrap().len() > 2, "the earlier rounds are still there");
}

// ------------------------------------------------------------------ waiting for the user

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_puts_the_task_on_waiting_and_the_decision_resumes_it() {
    let f = fixture().await;
    let id = f.start("edit", Edit, vec![write("t1", "a.txt"), write("t2", "b.txt"), say("ok")]);
    let t = f.reach(&id, Waiting).await;
    let w = t.waiting.clone().unwrap();
    assert_eq!((w.kind, w.call_id.as_str()), (TaskWaitingKind::Approval, "t1"));
    f.until("the approval event", || f.wires.lock().unwrap().iter().any(|(n, _)| *n == "agent:approval")).await;
    let sent = f.wires.lock().unwrap().iter().find(|(n, _)| *n == "agent:approval").unwrap().1.clone();
    assert_eq!(w.event.as_ref(), Some(&sent), "the record carries the whole event");
    assert_eq!((sent["name"].as_str(), sent["runId"].as_str()), (Some("write_file"), t.run_id.as_deref()));
    assert!(sent["detail"].as_str().unwrap().contains("+hello"));
    assert!(!f.file("a.txt").exists(), "nothing happens before the approval");

    f.decide(&id, ApprovalDecision::Once);
    f.until("the second card", || f.get(&id).waiting.is_some_and(|w| w.call_id == "t2")).await;
    assert!(f.file("a.txt").exists());
    f.decide(&id, ApprovalDecision::Deny);
    let t = f.reach(&id, Done).await;
    assert_eq!(t.waiting, None);
    assert!(!f.file("b.txt").exists());
    assert_eq!(f.statuses(&id), [Queued, Running, Waiting, Running, Waiting, Running, Done]);

    let source = format!("task:{id}");
    let audit = f.audit();
    assert_eq!(audit.iter().map(|e| e.action).collect::<Vec<_>>(), [AuditAction::AgentWrite, AuditAction::AgentWrite, AuditAction::AgentDenied]);
    assert!(audit.iter().all(|e| e.source_path.as_deref() == Some(&source)), "{audit:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_puts_the_task_on_waiting_and_the_answer_reaches_the_model() {
    let f = fixture().await;
    let id = f.start("ask", ReadOnly, vec![call("q1", "ask_user", json!({"question":"Which one?","options":["A","B"]})), say("ok")]);
    let t = f.reach(&id, Waiting).await;
    let w = t.waiting.unwrap();
    assert_eq!((w.kind, w.summary.as_str()), (TaskWaitingKind::Question, "Which one?"));
    assert_eq!(w.event.unwrap(), json!({"runId":t.run_id,"callId":"q1","question":"Which one?","options":["A","B"]}));
    let a = f.st.runs.lock().unwrap()[t.run_id.as_deref().unwrap()].approvals.clone();
    assert!(a.answers.answer("q1", "B please"));
    f.reach(&id, Done).await;
    assert!(last_message(&f.bodies("ask")[1]).contains("User answered: B please"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_event_is_left_out_of_the_record() {
    let f = fixture().await;
    let id = f.start("big", Edit, vec![call("t1", "write_file", json!({"path":"a.txt","content":"😀".repeat(17_000)}))]);
    let w = f.reach(&id, Waiting).await.waiting.unwrap();
    assert_eq!((w.call_id.as_str(), w.event), ("t1", None));
    assert!(w.summary.starts_with("Create"));
    stop_task(&f.st, &id).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn allow_for_this_session_ends_with_the_run() {
    let f = fixture().await;
    let id = f.start("allow", Edit, vec![write("t1", "a.txt"), write("t2", "b.txt"), say("ok"), write("t3", "c.txt"), say("ok")]);
    f.reach(&id, Waiting).await;
    f.decide(&id, ApprovalDecision::Session);
    f.reach(&id, Done).await;
    assert!(f.file("b.txt").exists(), "the second write did not ask");
    assert!(!f.st.session_allow.is_allowed(&format!("task-{id}"), "write_file"), "chats do not inherit it");
    f.submit(&id);
    let t = f.reach(&id, Waiting).await;
    assert_eq!(t.waiting.unwrap().call_id, "t3", "the next run asks again");
    stop_task(&f.st, &id).unwrap();
}

// ------------------------------------------------------------------ stopping

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_waiting_task_leaves_nothing_pending_and_is_not_a_failure() {
    let f = fixture().await;
    let id = f.start("w1", Edit, vec![write("t1", "a.txt")]);
    let next = f.start("w2", Edit, vec![]);
    let t = f.reach(&id, Waiting).await;
    let approvals = f.st.runs.lock().unwrap()[t.run_id.as_deref().unwrap()].approvals.clone();
    assert_eq!((approvals.pending_count(), f.status(&next)), (1, Queued));
    let t = stop_task(&f.st, &id).unwrap();
    assert_eq!((t.status, t.stop_reason.as_deref(), t.waiting), (Stopped, Some("user"), None));
    assert_eq!(approvals.pending_count(), 0);
    f.reach(&next, Done).await; // the slot and the folder are free again
    let t = f.get(&id);
    assert_eq!((t.status, t.stop_reason.as_deref()), (Stopped, Some("user")), "the aborted run did not touch the record");
    assert_eq!(f.statuses(&id), [Queued, Running, Waiting, Stopped]);
    assert!(f.st.runs.lock().unwrap().is_empty() && f.audit().is_empty() && !f.file("a.txt").exists());

    // `agent_stop` with the task's run id means the same.
    f.submit(&id);
    let t = f.reach(&id, Waiting).await;
    assert!(stop_any_run(&f.st, t.run_id.as_deref().unwrap()).unwrap());
    assert_eq!((f.status(&id), f.get(&id).stop_reason.as_deref()), (Stopped, Some("user")));
}

/// `abort` stops the task future, but code already running on another thread can still reach the sink. The test plays
/// that late caller through the sink the run was registered with.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_event_after_abort_does_not_touch_the_record() {
    let f = fixture().await;
    f.hold(&["late"]);
    let id = f.start("late", Edit, vec![]);
    let running = f.reach(&id, Running).await;
    let sink = f.st.runs.lock().unwrap()[running.run_id.as_deref().unwrap()].sink.clone();
    let updates = f.updates.lock().unwrap().len();

    f.st.task_control.get().unwrap().abort(&id);
    let usage = json!({"input_tokens":70,"output_tokens":7});
    sink.progress(9, usage.as_object().unwrap());
    assert_eq!(f.get(&id), running, "late counters");
    // A status change goes through the same gate as the end of a run.
    sink.emit(AgentEvent::Question { call_id: "q".into(), question: "late?".into(), options: vec![] });
    assert_eq!(f.get(&id), running, "late status change");
    assert_eq!(f.updates.lock().unwrap().len(), updates, "no task:update either");

    let t = stop_task(&f.st, &id).unwrap();
    assert_eq!((t.status, t.stop_reason.as_deref(), t.rounds, t.waiting), (Stopped, Some("user"), 0, None));
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_all_empties_the_queue_and_the_slots() {
    let f = fixture().await;
    f.hold(&["a", "b", "c", "d"]);
    let ids: Vec<String> = ["a", "b", "c", "d"].iter().map(|t| f.start(t, ReadOnly, vec![])).collect();
    f.reach(&ids[0], Running).await;
    f.reach(&ids[1], Running).await;
    assert_eq!(stop_all_tasks(&f.st).unwrap(), 4);
    tokio::time::sleep(Duration::from_millis(150)).await;
    for id in &ids {
        assert_eq!((f.status(id), f.get(id).stop_reason.as_deref()), (Stopped, Some("user")));
    }
    assert!(f.bodies("c").is_empty() && f.bodies("d").is_empty(), "queued tasks never started");
    let again = f.start("e", ReadOnly, vec![]);
    f.reach(&again, Done).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn stopping_kills_a_running_command() {
    let f = fixture().await;
    let id = f.start("sh", EditAndRun, vec![call("t1", "run_command", json!({"command":"echo x > started; sleep 1; echo x > late"}))]);
    f.reach(&id, Waiting).await;
    f.decide(&id, ApprovalDecision::Once);
    f.until("the command to start", || f.file("started").exists()).await;
    stop_task(&f.st, &id).unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!f.file("late").exists());
    let source = format!("task:{id}");
    assert!(f.audit().iter().any(|e| e.action == AuditAction::AgentCommand && e.source_path.as_deref() == Some(&source)));
}

// ------------------------------------------------------------------ permissions

#[tokio::test(flavor = "multi_thread")]
async fn the_permission_decides_the_tools() {
    let f = fixture().await;
    let read = ["list_dir", "read_file", "search_files", "glob_files", "skill_view", "todo_write", "git_info", "doc_outline", "doc_read", "doc_search", "sheet_query", "code_map", "code_symbols", "code_refs", "code_impact", "code_calls", "code_trace", "ask_user", "propose_change"];
    let edit = ["write_file", "edit_file", "multi_edit", "doc_edit", "sheet_edit", "pptx_edit", "git_commit", "git_init", "git_branch"];
    let cases: [(&str, TaskPermission, Vec<&str>); 3] =
        [("ro", ReadOnly, read.to_vec()), ("ed", Edit, [&read[..], &edit].concat()), ("er", EditAndRun, [&read[..], &edit, &["run_command"]].concat())];
    for (title, permission, expected) in cases {
        let id = f.start(title, permission, vec![]);
        f.reach(&id, Done).await;
        assert_eq!(f.tools(title).into_iter().collect::<HashSet<_>>(), expected.iter().map(|s| s.to_string()).collect(), "{title}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_outside_the_permission_is_refused_even_if_the_model_calls_it() {
    let f = fixture().await;
    let run = |id| call(id, "run_command", json!({"command":"echo x > a.txt"}));
    let agents = call("t3", "run_agents", json!({"tasks":[{"name":"n","prompt":"p"}]}));
    let ro = f.start("ro", ReadOnly, vec![write("t1", "a.txt"), run("t2"), agents, say("ok")]);
    let ed = f.start("ed", Edit, vec![run("t1"), say("ok")]);
    f.reach(&ro, Done).await;
    f.reach(&ed, Done).await;
    for body in f.bodies("ro")[1..].iter().chain(&f.bodies("ed")[1..]) {
        assert!(last_message(body).contains("is not available in this run"), "{}", last_message(body));
    }
    assert!(!f.file("a.txt").exists());
    assert!(!f.statuses(&ro).contains(&Waiting) && !f.statuses(&ed).contains(&Waiting));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_written_outside_the_task_folder() {
    let f = fixture().await;
    // `other` is an allowed folder of the app, but not of this task.
    let other = Path::new(&f.folder("other")).join("x.txt");
    let config = f.tmp.path().join("config").join("settings.json");
    let before = std::fs::read(&config).ok();
    let id = f.start("out", Edit, vec![write("t1", other.to_str().unwrap()), write("t2", "../up.txt"), write("t3", config.to_str().unwrap()), say("ok")]);
    f.reach(&id, Done).await;
    let bodies = f.bodies("out");
    assert_eq!(bodies.len(), 4);
    for b in &bodies[1..] {
        assert!(last_message(b).contains("\"is_error\":true"), "{}", last_message(b));
    }
    assert!(!other.exists() && !f.tmp.path().join("up.txt").exists());
    assert_eq!(std::fs::read(&config).ok(), before);
    assert!(!f.statuses(&id).contains(&Waiting), "refused before any card");
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_that_changed_while_queued_fail_the_task() {
    let f = fixture().await;
    f.hold(&["w1"]);
    let w1 = f.start("w1", Edit, vec![]);
    let w2 = f.start("w2", Edit, vec![]);
    f.reach(&w1, Running).await;
    f.st.settings.write().unwrap().allowed_roots.clear();
    f.release("w1");
    let t = f.reach(&w2, Failed).await;
    assert_eq!(t.stop_reason.as_deref(), Some("error:E_CONFIG"));
    assert!(f.bodies("w2").is_empty());
}

// ------------------------------------------------------------------ secrets and events

fn all_text(dir: &Path, out: &mut String) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            all_text(&e.path(), out);
        } else {
            out.push_str(&String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_key_and_response_bodies_never_reach_files_or_events() {
    let f = fixture().await;
    let leak = call("t1", "write_file", json!({"path":FAKE_KEY,"content":FAKE_KEY}));
    // The model's own words are stored as they came, so only the tool path is checked with the key in it.
    let id = f.start("leak", Edit, vec![leak]);
    let t = f.reach(&id, Waiting).await;
    assert!(!serde_json::to_string(&t).unwrap().contains(FAKE_KEY));
    f.decide(&id, ApprovalDecision::Deny);
    f.until("the next card", || f.audit().len() == 1).await;
    stop_task(&f.st, &id).unwrap();
    assert!(!std::fs::read_to_string(f.st.audit.path()).unwrap().contains(FAKE_KEY));

    let f = fixture().await;
    *f.mock.unauthorized.lock().unwrap() = true;
    let id = f.start("auth", ReadOnly, vec![]);
    let t = f.reach(&id, Failed).await;
    assert_eq!((t.stop_reason.as_deref(), t.final_text), (Some("error:E_AUTH"), None));
    let mut files = String::new();
    all_text(f.tmp.path(), &mut files);
    assert!(files.contains(&id) && !files.contains(FAKE_KEY) && !files.contains(BODY_MARK));
    let events = format!("{:?}{:?}", f.wires.lock().unwrap(), f.updates.lock().unwrap());
    assert!(events.contains("agent:error") && !events.contains(FAKE_KEY));
}

#[tokio::test(flavor = "multi_thread")]
async fn counter_updates_are_throttled_and_status_changes_are_not() {
    let f = fixture().await;
    let look = call("t", "list_dir", json!({"path":"."}));
    let mut script = vec![look; 30];
    script.push(write("w", "a.txt"));
    f.script("fast", script);
    let id = f.save("fast", Edit, |i| i.limits = Some(TaskLimits { max_rounds: 100, ..Default::default() }));
    f.submit(&id);
    f.reach(&id, Waiting).await;
    assert_eq!(f.get(&id).rounds, 31);
    let sent = f.updates.lock().unwrap().clone();
    assert_eq!(sent.last().map(|(_, u)| (u.status, u.rounds)), Some((Waiting, 31)), "the status change carries the newest counters");
    let counters: Vec<_> = sent.windows(2).filter(|w| w[0].1.status == w[1].1.status).collect();
    for w in &counters {
        assert!(w[1].0 - w[0].0 >= Duration::from_millis(490), "two counter updates in {:?}", w[1].0 - w[0].0);
    }
    stop_task(&f.st, &id).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_counter_update_is_sent_without_another_event() {
    let f = fixture().await;
    f.script("one", vec![call("t", "list_dir", json!({"path":"."})), say("ok")]);
    // Round 1 ends right after the change to `running`, so its counters are held back. The model then never answers
    // the second request: nothing else happens that could push them out.
    f.hold(&["one#1"]);
    let id = f.start("one", ReadOnly, vec![]);
    f.until("the second request", || f.bodies("one").len() == 2).await;
    f.until("round 1 on the wire", || f.updates.lock().unwrap().iter().any(|(_, u)| u.rounds == 1)).await;
    let sent: Vec<_> = f.updates.lock().unwrap().iter().map(|(_, u)| (u.status, u.rounds)).collect();
    assert_eq!(sent, [(Queued, 0), (Running, 0), (Running, 1)]);
    stop_task(&f.st, &id).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_emit_updates_and_a_busy_session_is_refused() {
    let f = fixture().await;
    f.hold(&["a"]);
    let id = f.start("a", ReadOnly, vec![]);
    f.reach(&id, Running).await;
    stop_task(&f.st, &id).unwrap();
    archive_task(&f.st, &id).unwrap();
    assert_eq!(f.statuses(&id), [Queued, Running, Stopped]);
    assert_eq!(f.updates.lock().unwrap().len(), 4);

    // A chat run on the task's session blocks a re-run.
    let id = f.save("b", ReadOnly, |_| {});
    let sink: Arc<dyn AgentSink> = Arc::new(CollectSink::default());
    let task = tauri::async_runtime::spawn(std::future::pending::<()>());
    f.st.runs.lock().unwrap().insert("chat".into(), hermes_companion_lib::agent::RunHandle { task, session_id: format!("task-{id}"), approvals: Arc::default(), sink });
    assert_eq!(submit_task(&f.st, &id).unwrap_err().code, ErrorCode::EBusy);
    assert!(stop_any_run(&f.st, "chat").unwrap(), "a chat run on a task session is stopped as a chat run");
    assert_eq!(f.status(&id), Draft);
    f.submit(&id);
    f.reach(&id, Done).await;
}

#[test]
fn a_task_session_can_be_stored_and_listed() {
    let t = tempfile::tempdir().unwrap();
    let st = AppState::new(t.path().join("c"), t.path().join("d"));
    let id = "task-0a1b2c3d-0000-4000-8000-123456789abc";
    st.sessions.save(id, "x", "m", &[json!({"role":"user","content":"hi"})]).unwrap();
    assert_eq!(st.sessions.list().unwrap()[0].id, id);
    assert!(st.sessions.load("task-../../x").is_err());
}

// ------------------------------------------------------------------ a task's own branch

fn git_in(dir: &str, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(["-c", "commit.gpgsign=false"]).args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn git_present() -> bool {
    std::process::Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn repo_in(f: &Fix) {
    git_in(&f.ws, &["init", "-q", "-b", "main"]);
    git_in(&f.ws, &["config", "user.name", "Tester"]);
    git_in(&f.ws, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(f.file("a.txt"), "one\n").unwrap();
    git_in(&f.ws, &["add", "."]);
    git_in(&f.ws, &["commit", "-q", "-m", "first"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_with_its_own_branch_gets_it_on_the_first_run_only() {
    if !git_present() {
        return;
    }
    let f = fixture().await;
    repo_in(&f);
    std::fs::write(f.file("a.txt"), "work in progress\n").unwrap();
    f.script("Fix the parser, now!", vec![say("done")]);
    let id = f.save("Fix the parser, now!", Edit, |i| i.branch_mode = BranchMode::New);
    f.submit(&id);
    let t = f.reach(&id, Done).await;
    let name = format!("hermes/fix-the-parser-now-{}", &id[..8]);
    assert_eq!(t.branch.as_deref(), Some(name.as_str()));
    assert_eq!(git_in(&f.ws, &["symbolic-ref", "--short", "HEAD"]), name);
    assert_eq!(std::fs::read_to_string(f.file("a.txt")).unwrap(), "work in progress\n", "uncommitted work comes along");
    let first = f.st.sessions.get(&format!("task-{id}")).unwrap().unwrap().messages[0]["content"].as_str().unwrap().to_string();
    assert!(first.contains(&format!("You are working on the new git branch {name}")), "{first}");
    // A second run does not make another branch.
    git_in(&f.ws, &["checkout", "-q", "main"]);
    f.script("Fix the parser, now!", vec![say("again")]);
    f.submit(&id);
    f.until("second run", || f.get(&id).rounds >= 1 && f.status(&id) == Done && f.updates.lock().unwrap().iter().filter(|(_, u)| u.id == id && u.status == Done).count() >= 2).await;
    assert_eq!(git_in(&f.ws, &["branch", "--list", "hermes/*"]).lines().count(), 1);
    assert_eq!(git_in(&f.ws, &["symbolic-ref", "--short", "HEAD"]), "main", "later runs use whatever is checked out");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_current_branch_mode_and_read_only_tasks_never_branch() {
    if !git_present() {
        return;
    }
    let f = fixture().await;
    repo_in(&f);
    let id = f.start("Plain", Edit, vec![say("ok")]);
    let t = f.reach(&id, Done).await;
    assert!(t.branch.is_none() && t.branch_mode == BranchMode::Current);
    assert_eq!(git_in(&f.ws, &["symbolic-ref", "--short", "HEAD"]), "main");
    // A read-only task cannot ask for a branch.
    let mut i = TaskInput { branch_mode: BranchMode::New, id: None, title: "R".into(), request: "x".into(), done_when: None, workspace: f.ws.clone(), model: None, skill: None, permission: ReadOnly, limits: None };
    let e = f.st.tasks.save_draft(&i, "user", &f.st.settings(), f.st.skills.as_ref()).err().unwrap();
    assert!(e.message.contains("may edit files"), "{}", e.message);
    i.permission = Edit;
    assert!(f.st.tasks.save_draft(&i, "user", &f.st.settings(), f.st.skills.as_ref()).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_cannot_get_its_branch_fails_before_the_agent_starts() {
    if !git_present() {
        return;
    }
    let f = fixture().await; // the folder is not a repository
    f.script("No repo", vec![say("should not run")]);
    let id = f.save("No repo", Edit, |i| i.branch_mode = BranchMode::New);
    f.submit(&id);
    let t = f.reach(&id, Failed).await;
    assert!(t.branch.is_none());
    assert!(f.bodies("No repo").is_empty(), "the model was never called");
}

// ------------------------------------------------------------------ a worktree of its own

#[tokio::test(flavor = "multi_thread")]
async fn a_task_with_a_worktree_works_there_and_leaves_the_users_folder_alone() {
    if !git_present() {
        return;
    }
    let f = fixture().await;
    repo_in(&f);
    std::fs::write(f.file("a.txt"), "work in progress\n").unwrap();
    f.script("Own folder", vec![write("t1", "a.txt"), say("done")]);
    let id = f.save("Own folder", Edit, |i| i.branch_mode = BranchMode::Worktree);
    f.submit(&id);
    f.reach(&id, Waiting).await;
    f.decide(&id, ApprovalDecision::Once);
    let t = f.reach(&id, Done).await;

    let name = format!("hermes/own-folder-{}", &id[..8]);
    assert_eq!(t.branch.as_deref(), Some(name.as_str()));
    let wt = std::path::Path::new(&f.ws).join(".athena").join("worktrees").join(format!("own-folder-{}", &id[..8]));
    assert_eq!(t.worktree.as_deref().map(std::path::Path::new), Some(wt.as_path()));
    assert!(wt.join(".git").exists());
    // The write landed in the worktree (which starts from the last commit); the user's folder is as it was.
    assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "hello\n");
    assert_eq!(std::fs::read_to_string(f.file("a.txt")).unwrap(), "work in progress\n");
    assert_eq!(git_in(&f.ws, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(git_in(&wt.to_string_lossy(), &["symbolic-ref", "--short", "HEAD"]), name);
    // Athena's folder does not show up as a change of the repository, and the user's .gitignore is untouched.
    assert_eq!(git_in(&f.ws, &["status", "--porcelain"]).trim(), "M a.txt");
    assert!(!f.file(".gitignore").exists());
    let first = f.st.sessions.get(&format!("task-{id}")).unwrap().unwrap().messages[0]["content"].as_str().unwrap().to_string();
    assert!(first.contains("in your own git worktree") && first.contains(&name), "{first}");
    // A second run reuses it: no second branch or worktree.
    f.script("Own folder", vec![say("again")]);
    f.submit(&id);
    f.until("second run", || f.status(&id) == Done && f.updates.lock().unwrap().iter().filter(|(_, u)| u.id == id && u.status == Done).count() >= 2).await;
    assert_eq!(git_in(&f.ws, &["branch", "--list", "hermes/*"]).lines().count(), 1);
    assert_eq!(git_in(&f.ws, &["worktree", "list"]).lines().count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn tasks_with_their_own_worktrees_in_one_repository_run_at_the_same_time() {
    if !git_present() {
        return;
    }
    let f = fixture().await;
    repo_in(&f);
    f.hold(&["Slow one"]);
    let a = f.save("Slow one", Edit, |i| i.branch_mode = BranchMode::Worktree);
    let b = f.save("Quick one", Edit, |i| i.branch_mode = BranchMode::Worktree);
    f.submit(&a);
    f.until("A is running", || f.status(&a) == Running && f.get(&a).worktree.is_some()).await;
    f.submit(&b);
    f.reach(&b, Done).await;
    assert_eq!(f.status(&a), Running, "B did not wait for A");
    assert_ne!(f.get(&a).worktree, f.get(&b).worktree);
    f.release("Slow one");
    f.reach(&a, Done).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_needs_the_top_folder_of_a_repository_and_a_task_that_may_edit() {
    if !git_present() {
        return;
    }
    let f = fixture().await;
    repo_in(&f);
    // The working folder is a folder inside the repository, not its top.
    let sub = std::path::Path::new(&f.ws).join("pkg");
    std::fs::create_dir(&sub).unwrap();
    f.st.settings.write().unwrap().allowed_roots.push(sub.to_string_lossy().into_owned());
    f.script("In a subfolder", vec![say("should not run")]);
    let id = f.save("In a subfolder", Edit, |i| {
        i.branch_mode = BranchMode::Worktree;
        i.workspace = sub.to_string_lossy().into_owned();
    });
    f.submit(&id);
    let t = f.reach(&id, Failed).await;
    assert!(t.worktree.is_none() && t.branch.is_none());
    assert!(f.bodies("In a subfolder").is_empty(), "the model was never called");
    assert!(!sub.join(".athena").exists());
    // Read-only tasks cannot ask for one.
    let i = TaskInput { branch_mode: BranchMode::Worktree, id: None, title: "R".into(), request: "x".into(), done_when: None, workspace: f.ws.clone(), model: None, skill: None, permission: TaskPermission::ReadOnly, limits: None };
    assert!(f.st.tasks.save_draft(&i, "user", &f.st.settings(), f.st.skills.as_ref()).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_runs_on_its_own_stops_only_at_the_risky_call() {
    let f = fixture().await;
    let cmd = |id: &str, c: &str| call(id, "run_command", json!({"command": c}));
    let id = f.start("auto", TaskPermission::RunAuto, vec![write("t1", "a.txt"), cmd("t2", "ls"), cmd("t3", "rm a.txt"), say("ok")]);
    let t = f.reach(&id, Waiting).await;
    assert_eq!(t.waiting.unwrap().call_id, "t3");
    f.decide(&id, ApprovalDecision::Deny);
    f.reach(&id, Done).await;
    assert!(f.file("a.txt").exists());
}
