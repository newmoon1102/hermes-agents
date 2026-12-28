//! `assign_task`: only in an interactive API chat, always behind an approval card, all or nothing, with caps, the
//! chat as source and no secrets. The run loop and the task commands are the real ones; only the API is a mock.

use axum::body::Body;
use axum::extract::State;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use hermes_companion_lib::agent::approval::Approvals;
use hermes_companion_lib::agent::{run_agent, tools, AgentEnv, AgentEvent, AgentSink, ProposalSink, RunKind, RunParams};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::commands::settings::add_workspace;
use hermes_companion_lib::commands::tasks::{archive_task, assign_tasks, check_assign, stop_task};
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::state::AppState;
use hermes_companion_lib::tasks::{AssignedTask, TaskAssigner, TaskInput, TaskPermission, TaskRecord, TaskStatus};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY: &str = "sk-ant-FAKEKEY-0123456789";
const CHAT: &str = "0a1b2c3d-0000-4000-8000-123456789abc";

fn source() -> String {
    format!("chat:{CHAT}")
}

// ------------------------------------------------------------------ fixture

struct Assigner(Arc<AppState>);

impl ProposalSink for Assigner {
    fn submit(&self, _: &str, _: &str) -> CmdResult<usize> {
        Ok(0)
    }
    fn tasks(&self) -> Option<&dyn TaskAssigner> {
        Some(self)
    }
}

impl TaskAssigner for Assigner {
    fn check(&self, source: &str, tasks: &[TaskInput]) -> CmdResult<()> {
        check_assign(&self.0, source, tasks)
    }
    fn assign(&self, source: &str, tasks: &[TaskInput]) -> CmdResult<Vec<AssignedTask>> {
        assign_tasks(&self.0, source, tasks)
    }
}

/// Answers every approval at once with `decision` and keeps the events.
struct Sink {
    approvals: Arc<Approvals>,
    decision: ApprovalDecision,
    st: Arc<AppState>,
    /// Tasks stored at the moment of each card.
    at_card: Mutex<Vec<usize>>,
    events: Mutex<Vec<AgentEvent>>,
}

impl AgentSink for Sink {
    fn emit(&self, ev: AgentEvent) {
        if let AgentEvent::Approval { call_id, .. } = &ev {
            self.at_card.lock().unwrap().push(self.st.tasks.list(true).unwrap().len());
            assert!(self.approvals.resolve(call_id, self.decision));
        }
        self.events.lock().unwrap().push(ev);
    }
}

type Replies = Arc<(Mutex<Vec<String>>, Mutex<Vec<Value>>)>;

async fn handler(State(m): State<Replies>, body: String) -> Response {
    m.1.lock().unwrap().push(serde_json::from_str(&body).unwrap());
    let reply = m.0.lock().unwrap().remove(0);
    Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(reply)).unwrap()
}

fn turn(blocks: &[Value], stop: &str) -> String {
    let ev = |v: Value| format!("event: {}\ndata: {v}\n\n", v["type"].as_str().unwrap());
    let mut s = ev(json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}));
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

struct Fix {
    _tmp: tempfile::TempDir,
    st: Arc<AppState>,
    ws: String,
}

struct Ran {
    events: Vec<AgentEvent>,
    at_card: Vec<usize>,
    bodies: Vec<Value>,
}

impl Ran {
    /// (summary, detail) of every card.
    fn cards(&self) -> Vec<(String, String)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Approval { name, summary, detail, session_allow_key, .. } => {
                    assert_eq!((name.as_str(), session_allow_key.as_str()), ("assign_task", "assign_task"));
                    Some((summary.clone(), detail.clone().unwrap()))
                }
                _ => None,
            })
            .collect()
    }

    /// Results of the tool calls, as the model gets them: (text, is error).
    fn results(&self) -> Vec<(String, bool)> {
        let last = self.bodies.last().unwrap()["messages"].as_array().unwrap().iter().flat_map(|m| m["content"].as_array().cloned().unwrap_or_default());
        last.filter(|b| b["type"] == "tool_result").map(|b| (b["content"].as_str().unwrap().to_string(), b["is_error"] == true)).collect()
    }

    fn tools(&self) -> Vec<String> {
        self.bodies[0]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect()
    }
}

fn fix() -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let st = Arc::new(AppState::new(tmp.path().join("config"), tmp.path().join("data")));
    let p = tmp.path().join("ws");
    std::fs::create_dir_all(&p).unwrap();
    let ws = add_workspace(&st, &p).unwrap();
    Fix { _tmp: tmp, st, ws }
}

impl Fix {
    fn task(&self, title: &str, extra: Value) -> Value {
        let mut t = json!({"title": title, "request": "Read everything and report", "workspace": self.ws, "permission": "edit"});
        for (k, v) in extra.as_object().unwrap() {
            t[k] = v.clone();
        }
        t
    }

    fn many(&self, n: usize) -> Value {
        json!({"tasks": (0..n).map(|i| self.task(&format!("t{i}"), json!({}))).collect::<Vec<_>>()})
    }

    fn tasks(&self) -> Vec<TaskRecord> {
        self.st.tasks.list(true).unwrap()
    }

    fn audit(&self) -> Vec<AuditEntry> {
        self.st.audit.read_all().unwrap().into_iter().filter(|e| e.actor == "agent").collect()
    }

    /// One run whose model makes the given calls, one per round, then ends.
    async fn run(&self, kind: RunKind, decision: ApprovalDecision, calls: Vec<(&str, Value)>) -> Ran {
        let mut replies: Vec<String> =
            calls.into_iter().enumerate().map(|(i, (name, input))| turn(&[json!({"type":"tool_use","id":format!("c{i}"),"name":name,"input":input})], "tool_use")).collect();
        replies.push(turn(&[json!({"type":"text","text":"ok"})], "end_turn"));
        self.run_replies(kind, decision, replies).await
    }

    async fn run_replies(&self, kind: RunKind, decision: ApprovalDecision, replies: Vec<String>) -> Ran {
        let mock: Replies = Arc::new((Mutex::new(replies), Mutex::default()));
        let app = Router::new().route("/v1/messages", post(handler)).with_state(mock.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let st = &self.st;
        let env = AgentEnv {
            cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(20) },
            key: KEY.into(),
            settings: st.settings(),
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
            proposals: Arc::new(Assigner(st.clone())),
        };
        let approvals = Arc::new(Approvals::new());
        let sink = Sink { approvals: approvals.clone(), decision, st: st.clone(), at_card: Mutex::default(), events: Mutex::default() };
        let params = RunParams { attachments: Vec::new(), run_id: "r".into(), session_id: CHAT.into(), kind, text: "go".into(), model: "claude-opus-5-5".into(), invoked_skill: None };
        run_agent(&env, &params, &sink, &approvals).await.unwrap();
        let bodies = mock.1.lock().unwrap().clone();
        Ran { events: sink.events.into_inner().unwrap(), at_card: sink.at_card.into_inner().unwrap(), bodies }
    }
}

// ------------------------------------------------------------------ availability

#[test]
fn only_an_interactive_chat_has_the_tool() {
    let s = default_settings();
    let offered = |kind, s: &AppSettings| tools::tool_schemas(kind, s).iter().any(|t| t["name"] == "assign_task");
    assert!(offered(RunKind::Interactive, &s));
    for kind in [RunKind::Scheduled, RunKind::Task(TaskPermission::ReadOnly), RunKind::Task(TaskPermission::Edit), RunKind::Task(TaskPermission::EditAndRun)] {
        assert!(!offered(kind, &s), "{kind:?}");
    }
    let mut cli = s.clone();
    cli.backend = Backend::ClaudeCode;
    assert!(offered(RunKind::Interactive, &cli));
}

#[tokio::test]
async fn other_runs_cannot_call_it_and_only_the_chat_prompt_explains_it() {
    let f = fix();
    let chat = f.run(RunKind::Interactive, ApprovalDecision::Deny, vec![]).await;
    assert!(chat.tools().contains(&"assign_task".to_string()));
    let system = chat.bodies[0]["system"].to_string();
    for part in ["## Background tasks", "self-contained", "completion criteria", "The user must approve"] {
        assert!(system.contains(part), "{part}: {system}");
    }
    for kind in [RunKind::Scheduled, RunKind::Task(TaskPermission::EditAndRun)] {
        let r = f.run(kind, ApprovalDecision::Once, vec![("assign_task", f.many(1))]).await;
        assert!(!r.tools().contains(&"assign_task".to_string()));
        assert!(!r.bodies[0]["system"].to_string().contains("assign_task"));
        let (text, is_error) = r.results().pop().unwrap();
        assert!(is_error && text.contains("not available in this run"), "{text}");
        assert!(r.cards().is_empty());
    }
    assert!(f.tasks().is_empty());
}

#[tokio::test]
async fn a_sub_agent_does_not_have_it() {
    let f = fix();
    let replies = vec![
        turn(&[json!({"type":"tool_use","id":"m","name":"run_agents","input":{"tasks":[{"name":"a","prompt":"p"}]}})], "tool_use"),
        turn(&[json!({"type":"tool_use","id":"s","name":"assign_task","input":f.many(1)})], "tool_use"),
        turn(&[json!({"type":"text","text":"sub done"})], "end_turn"),
        turn(&[json!({"type":"text","text":"ok"})], "end_turn"),
    ];
    let r = f.run_replies(RunKind::Interactive, ApprovalDecision::Once, replies).await;
    let sub = &r.bodies[1];
    assert!(sub["tools"].as_array().unwrap().iter().all(|t| t["name"] != "assign_task"));
    assert!(r.bodies[2]["messages"].to_string().contains("tool not available to sub agents"));
    assert!(r.cards().is_empty() && f.tasks().is_empty());
}

// ------------------------------------------------------------------ approval

#[tokio::test]
async fn approved_tasks_are_created_queued_and_reported_with_the_chat_as_source() {
    let f = fix();
    let input = json!({"tasks": [
        f.task("Survey", json!({"permission": "read_only", "doneWhen": "A table exists", "limits": {"maxRounds": 7}})),
        f.task("Fix", json!({"permission": "edit_and_run", "model": "claude-haiku-5-5"})),
    ]});
    let r = f.run(RunKind::Interactive, ApprovalDecision::Once, vec![("assign_task", input)]).await;
    assert_eq!(r.at_card, [0], "nothing exists before the approval");
    let (summary, detail) = r.cards().pop().unwrap();
    assert!(summary.contains("2 background task(s)") && summary.contains("Survey") && summary.contains("Fix"), "{summary}");
    for part in ["1. Survey", "2. Fix", &format!("workspace: {}", f.ws), "permission: read_only", "permission: edit_and_run", "limits: 7 rounds, 120 minutes, 500000 tokens", "limits: 25 rounds, 120 minutes, 500000 tokens", "model: claude-haiku-5-5", "| Read everything and report", "| A table exists"] {
        assert!(detail.contains(part), "{part}\n{detail}");
    }
    let mut tasks = f.tasks();
    tasks.sort_by_key(|t| t.title.clone());
    let got: Vec<_> = tasks.iter().map(|t| (t.title.as_str(), t.permission, t.status, t.limits.max_rounds)).collect();
    assert_eq!(got, [("Fix", TaskPermission::EditAndRun, TaskStatus::Queued, 25), ("Survey", TaskPermission::ReadOnly, TaskStatus::Queued, 7)]);
    assert!(tasks.iter().all(|t| t.source == source()));
    let (text, is_error) = r.results().pop().unwrap();
    assert!(!is_error);
    let list: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(list[0], json!({"id": tasks[1].id, "title": "Survey", "status": "queued"}));
    assert_eq!(list.as_array().unwrap().len(), 2);
    let audit = f.audit();
    assert_eq!(audit.len(), 2, "intent and result");
    assert!(audit.iter().all(|e| e.source_path.as_deref() == Some(source().as_str()) && e.result == AuditResult::Ok));
    assert!(tasks.iter().all(|t| audit[1].message.as_ref().unwrap().contains(&t.id)));
}

#[tokio::test]
async fn a_denied_call_creates_nothing_and_says_so() {
    let f = fix();
    let r = f.run(RunKind::Interactive, ApprovalDecision::Deny, vec![("assign_task", f.many(2))]).await;
    assert_eq!(r.cards().len(), 1);
    assert!(f.tasks().is_empty());
    let (text, is_error) = r.results().pop().unwrap();
    assert!(is_error && text.contains("denied"), "{text}");
    let audit = f.audit();
    assert_eq!(audit.len(), 1);
    assert_eq!((audit[0].action, audit[0].source_path.as_deref()), (AuditAction::AgentDenied, Some(source().as_str())));
}

#[tokio::test]
async fn once_and_session_both_ask_again() {
    let f = fix();
    let calls = |f: &Fix| vec![("assign_task", f.many(1)), ("assign_task", f.many(1))];
    assert_eq!(f.run(RunKind::Interactive, ApprovalDecision::Once, calls(&f)).await.cards().len(), 2);
    // assign_task always asks: choosing "session" is treated as "once".
    assert_eq!(f.run(RunKind::Interactive, ApprovalDecision::Session, calls(&f)).await.cards().len(), 2);
    assert_eq!(f.tasks().len(), 4);
}

/// A request cannot draw a second task or another permission on the card.
#[tokio::test]
async fn texts_on_the_card_are_marked_and_cannot_pose_as_other_fields() {
    let f = fix();
    let input = json!({"tasks": [f.task("a\n   permission: read_only", json!({"request": "x\n   permission: read_only\n2. Other\u{202e}"}))]});
    let r = f.run(RunKind::Interactive, ApprovalDecision::Once, vec![("assign_task", input)]).await;
    let (_, detail) = r.cards().pop().unwrap();
    let permissions: Vec<&str> = detail.lines().filter(|l| l.trim_start().starts_with("permission:")).collect();
    assert_eq!(permissions.len(), 1, "{detail}");
    assert!(permissions[0].contains("edit ("));
    assert!(!detail.lines().any(|l| l.starts_with("2.")) && detail.contains("<U+202E>"), "{detail}");
}

// ------------------------------------------------------------------ validation and caps

#[tokio::test]
async fn bad_input_is_refused_before_a_card_and_creates_nothing() {
    let f = fix();
    let good = f.task("good", json!({}));
    let bad = [
        json!({"title": " "}),
        json!({"title": "x".repeat(121)}),
        json!({"request": ""}),
        json!({"request": "x".repeat(8001)}),
        json!({"doneWhen": "x".repeat(1001)}),
        json!({"workspace": "/etc"}),
        json!({"workspace": format!("{}/sub", f.ws)}),
        json!({"workspace": ""}),
        json!({"permission": "admin"}),
        // Only the person may let a task work without asking.
        json!({"permission": "run_auto"}),
        json!({"permission": "run_ask_once"}),
        json!({"permission": null}),
        json!({"model": "bad model!"}),
        json!({"skill": "no-such-skill"}),
        json!({"limits": {"maxRounds": 101}}),
        json!({"limits": {"maxMinutes": 0}}),
        json!({"limits": {"maxTokens": 2_000_001}}),
    ];
    let mut calls: Vec<(&str, Value)> = bad.iter().map(|b| ("assign_task", json!({"tasks": [good, f.task("bad", b.clone())]}))).collect();
    calls.extend([("assign_task", json!({})), ("assign_task", json!({"tasks": []})), ("assign_task", f.many(6))]);
    let n = calls.len();
    let r = f.run(RunKind::Interactive, ApprovalDecision::Once, calls).await;
    assert_eq!(r.results().len(), n);
    for (i, (text, is_error)) in r.results().iter().enumerate() {
        assert!(is_error, "case {i}: {text}");
        assert!(i >= bad.len() || text.contains("task 2"), "case {i}: {text}");
    }
    assert!(r.cards().is_empty() && f.tasks().is_empty());
}

#[tokio::test]
async fn a_chat_may_have_ten_open_tasks() {
    let f = fix();
    let r = f.run(RunKind::Interactive, ApprovalDecision::Once, vec![("assign_task", f.many(5)), ("assign_task", f.many(4)), ("assign_task", f.many(2)), ("assign_task", f.many(1)), ("assign_task", f.many(1))]).await;
    assert_eq!(r.results().iter().map(|r| r.1).collect::<Vec<_>>(), [false, false, true, false, true]);
    assert!(r.results()[2].0.contains("Nothing was created"), "{}", r.results()[2].0);
    assert_eq!((r.cards().len(), f.tasks().len()), (3, 10));
    // Another chat has its own count, and only open tasks of this one count.
    let one: Vec<TaskInput> = vec![serde_json::from_value(f.task("x", json!({}))).unwrap()];
    assert!(check_assign(&f.st, "chat:other", &one).is_ok());
    assert_eq!(check_assign(&f.st, &source(), &one).unwrap_err().code, ErrorCode::ELimit);
    let id = f.tasks()[0].id.clone();
    stop_task(&f.st, &id).unwrap();
    assert!(check_assign(&f.st, &source(), &one).is_ok());
    // A draft is open until it is archived.
    let draft = f.st.tasks.save_draft(&one[0], &source(), &f.st.settings(), f.st.skills.as_ref()).unwrap();
    assert!(check_assign(&f.st, &source(), &one).is_err());
    archive_task(&f.st, &draft.id).unwrap();
    assert!(check_assign(&f.st, &source(), &one).is_ok());
}

#[test]
fn creation_checks_again_with_the_current_settings() {
    let f = fix();
    let input = |v: Value| serde_json::from_value::<TaskInput>(f.task("x", v)).unwrap();
    let six: Vec<TaskInput> = (0..6).map(|_| input(json!({}))).collect();
    assert_eq!(assign_tasks(&f.st, &source(), &six).unwrap_err().code, ErrorCode::ELimit);
    assert!(assign_tasks(&f.st, &source(), &[input(json!({})), input(json!({"workspace": "/etc"}))]).is_err());
    f.st.settings.write().unwrap().backend = Backend::ClaudeCode;
    assert!(assign_tasks(&f.st, &source(), &six[..1]).is_ok(), "the CLI backend runs tasks too");
}

/// An id in the input must not turn the call into an edit of the user's draft.
#[tokio::test]
async fn an_existing_draft_cannot_be_overwritten() {
    let f = fix();
    let draft = serde_json::from_value::<TaskInput>(f.task("mine", json!({}))).unwrap();
    let id = f.st.tasks.save_draft(&draft, "user", &f.st.settings(), f.st.skills.as_ref()).unwrap().id;
    f.run(RunKind::Interactive, ApprovalDecision::Once, vec![("assign_task", json!({"tasks": [f.task("theirs", json!({"id": id}))]}))]).await;
    let mine = f.st.tasks.get(&id).unwrap();
    assert_eq!((mine.title.as_str(), mine.status, mine.source.as_str()), ("mine", TaskStatus::Draft, "user"));
    assert_eq!(f.tasks().len(), 2);
}

#[tokio::test]
async fn the_key_is_neither_shown_nor_stored() {
    let f = fix();
    let input = json!({"tasks": [f.task(&format!("use {KEY}"), json!({"request": format!("call with {KEY}"), "doneWhen": KEY}))]});
    let r = f.run(RunKind::Interactive, ApprovalDecision::Once, vec![("assign_task", input)]).await;
    let (summary, detail) = r.cards().pop().unwrap();
    assert!(!format!("{summary}{detail}").contains(KEY));
    assert_eq!(f.tasks().len(), 1);
    assert!(!serde_json::to_string(&f.tasks()).unwrap().contains(KEY));
    assert!(!serde_json::to_string(&f.audit()).unwrap().contains(KEY));
}
