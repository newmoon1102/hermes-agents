//! Hooks and checkpoints around the agent loop (mock Anthropic server, real shell, real files).

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use hermes_companion_lib::agent::approval::{Approvals, SessionAllow};
use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use hermes_companion_lib::agent::{run_agent, to_wire, AgentEnv, AgentEvent, AgentSink, RunKind, RunParams, RunSummary};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SESSION: &str = "11111111-2222-4333-8444-555555555555";
const FAKE_KEY: &str = "sk-ant-FAKEKEY-0123456789";

// ------------------------------------------------------------------ mock Anthropic

enum B {
    Text(&'static str),
    Tool(&'static str, &'static str, Value),
}

fn ev(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn turn(blocks: Vec<B>, stop: &str) -> String {
    let mut s = ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}));
    for (i, b) in blocks.iter().enumerate() {
        match b {
            B::Text(t) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"text","text":""}}));
                s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":t}}));
            }
            B::Tool(id, name, input) => {
                s += &ev("content_block_start", json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":id,"name":name,"input":{}}}));
                let j = input.to_string();
                let mid = j.len() / 2;
                let mid = (mid..j.len()).find(|m| j.is_char_boundary(*m)).unwrap_or(j.len());
                for part in [&j[..mid], &j[mid..]] {
                    s += &ev("content_block_delta", json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":part}}));
                }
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
    repeat_last: bool,
    bodies: Mutex<Vec<Value>>,
    status: Option<u16>,
}

async fn mock_handler(State(m): State<Arc<MockState>>, headers: axum::http::HeaderMap, body: String) -> Response {
    let mut bodies = m.bodies.lock().unwrap();
    let n = bodies.len();
    bodies.push(serde_json::from_str(&body).unwrap());
    if let Some(code) = m.status {
        let key = headers.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or("");
        return Response::builder()
            .status(StatusCode::from_u16(code).unwrap())
            .body(Body::from(format!(r#"{{"error":{{"type":"authentication_error","message":"bad key {key}"}}}}"#)))
            .unwrap();
    }
    let idx = if n < m.scripts.len() { n } else if m.repeat_last { m.scripts.len() - 1 } else { m.scripts.len() - 1 };
    Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(m.scripts[idx].clone())).unwrap()
}

// ------------------------------------------------------------------ recording sink

type Decider = Arc<dyn Fn(&str, Option<&str>) -> Option<ApprovalDecision> + Send + Sync>;

struct RecSink {
    events: Mutex<Vec<AgentEvent>>,
    approvals: Arc<Approvals>,
    decider: Mutex<Decider>,
}

impl AgentSink for RecSink {
    fn emit(&self, e: AgentEvent) {
        self.events.lock().unwrap().push(e.clone());
        if let AgentEvent::Approval { call_id, name, detail, .. } = &e {
            let d = self.decider.lock().unwrap().clone();
            if let Some(dec) = d(name, detail.as_deref()) {
                assert!(self.approvals.resolve(call_id, dec), "approval was registered before the event");
            }
        }
    }
}

impl RecSink {
    fn evs(&self) -> Vec<AgentEvent> {
        self.events.lock().unwrap().clone()
    }

    /// Ordered markers for one call: `tool:Requested`, `approval`, ...
    fn call_trace(&self, call_id: &str) -> Vec<String> {
        self.evs()
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Tool { call_id: c, phase, .. } if c == call_id => Some(format!("tool:{phase:?}")),
                AgentEvent::Approval { call_id: c, .. } if c == call_id => Some("approval".to_string()),
                _ => None,
            })
            .collect()
    }

    fn tool_output(&self, call_id: &str, phase: ToolPhase) -> Option<String> {
        self.evs().iter().find_map(|e| match e {
            AgentEvent::Tool { call_id: c, phase: p, output, .. } if c == call_id && *p == phase => output.clone(),
            _ => None,
        })
    }

    fn approvals_seen(&self) -> usize {
        self.evs().iter().filter(|e| matches!(e, AgentEvent::Approval { .. })).count()
    }

    fn set_decider(&self, f: impl Fn(&str, Option<&str>) -> Option<ApprovalDecision> + Send + Sync + 'static) {
        *self.decider.lock().unwrap() = Arc::new(f);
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
    memory: Arc<MemMemoryStore>,
    skills: Arc<MemSkillStore>,
    approvals: Arc<Approvals>,
    sink: Arc<RecSink>,
    mock: Arc<MockState>,
    audit: Arc<hermes_companion_lib::audit::AuditLog>,
}

async fn fixture(scripts: Vec<String>, repeat_last: bool, tweak: impl FnOnce(&mut AppSettings)) -> Fix {
    fixture_status(scripts, repeat_last, None, tweak).await
}

async fn fixture_status(scripts: Vec<String>, repeat_last: bool, status: Option<u16>, tweak: impl FnOnce(&mut AppSettings)) -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let home = tmp.path().join("agent");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let home = std::fs::canonicalize(&home).unwrap();
    let mock = Arc::new(MockState { scripts, repeat_last, bodies: Mutex::new(vec![]), status });
    let app = Router::new().route("/v1/messages", post(mock_handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    tweak(&mut settings);
    let sessions = Arc::new(MemSessionStore::default());
    let memory = Arc::new(MemMemoryStore::default());
    let skills = Arc::new(MemSkillStore::default());
    let approvals = Arc::new(Approvals::new());
    let sink = Arc::new(RecSink {
        events: Mutex::new(vec![]),
        approvals: approvals.clone(),
        decider: Mutex::new(Arc::new(|_, _| Some(ApprovalDecision::Once))),
    });
    let audit = Arc::new(hermes_companion_lib::audit::AuditLog::new(tmp.path().join("audit").join("audit.jsonl")));
    let env = AgentEnv {
        cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(10) },
        key: FAKE_KEY.to_string(),
        settings,
        agent_home: home,
        sessions: sessions.clone(),
        memory: memory.clone(),
        skills: skills.clone(),
        clock: Arc::new(chrono::Local::now),
        session_allow: Arc::new(SessionAllow::new()),
        audit: audit.clone(),
        protected: vec![],
        brave_key: None,
        brave_base: None,
        github_key: None,
        github_bases: None,
        proposals: std::sync::Arc::new(hermes_companion_lib::agent::NoProposals),
    };
    Fix { _tmp: tmp, root, env, sessions, memory, skills, approvals, sink, mock, audit }
}

fn params(kind: RunKind, text: &str) -> RunParams {
    RunParams { attachments: Vec::new(), run_id: "run-1".into(), session_id: SESSION.into(), kind, text: text.into(), model: "claude-opus-5-5".into(), invoked_skill: None }
}

async fn run(f: &Fix, text: &str) -> CmdResult<RunSummary> {
    run_agent(&f.env, &params(RunKind::Interactive, text), f.sink.as_ref(), f.approvals.as_ref()).await
}


fn put(p: &std::path::Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

fn hook(event: HookEvent, matcher: &str, command: &str) -> HookRule {
    HookRule { name: String::new(), event, matcher: matcher.into(), command: command.into(), timeout_secs: 20, enabled: true }
}

fn rewind_ctx<'a>(f: &'a Fix, roots: &'a [PathBuf], clock: &'a hermes_companion_lib::util::Clock) -> hermes_companion_lib::agent::checkpoint::RewindCtx<'a> {
    hermes_companion_lib::agent::checkpoint::RewindCtx { agent_home: &f.env.agent_home, roots, protected: &[], clock, audit: &f.audit }
}

fn tool_results(f: &Fix) -> Vec<String> {
    let b = f.mock.bodies.lock().unwrap().clone();
    let last = b.last().unwrap();
    last["messages"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap().iter().filter(|c| c["type"] == "tool_result").map(|c| c["content"].to_string()).collect()
}

fn audit_actions(f: &Fix) -> Vec<AuditAction> {
    f.audit.read_all().unwrap().iter().map(|e| e.action).collect()
}

#[cfg(unix)]
#[tokio::test]
async fn pre_hook_that_fails_blocks_the_tool_and_says_why() {
    let f = fixture(
        vec![turn(vec![B::Tool("t1", "write_file", json!({"path":"a.txt","content":"x"}))], "tool_use"), text_turn("done")],
        false,
        |s| s.hooks = vec![hook(HookEvent::PreToolUse, "write_file", "echo protected-branch; exit 3")],
    )
    .await;
    run(&f, "write a").await.unwrap();
    assert!(!f.root.join("a.txt").exists(), "the blocked write must not happen");
    let r = tool_results(&f).join("\n");
    assert!(r.contains("Blocked by hook") && r.contains("protected-branch"), "{r}");
    assert!(audit_actions(&f).contains(&AuditAction::AgentHook));
    // The user was never asked: the hook ran before the approval card.
    assert!(!f.sink.events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::Approval { .. })));
}

#[cfg(unix)]
#[tokio::test]
async fn hook_that_passes_lets_the_tool_run_and_gets_the_tool_and_file() {
    let f = fixture(
        vec![turn(vec![B::Tool("t1", "write_file", json!({"path":"a.txt","content":"x"}))], "tool_use"), text_turn("done")],
        false,
        |s| {
            s.hooks = vec![
                hook(HookEvent::PreToolUse, "*", "true"),
                hook(HookEvent::PostToolUse, "write_file|edit_file", "printf '%s|%s|%s' \"$ATHENA_EVENT\" \"$ATHENA_TOOL\" \"$ATHENA_FILE\" > hook.out; env > env.out; test -f a.txt"),
            ]
        },
    )
    .await;
    run(&f, "write a").await.unwrap();
    assert_eq!(std::fs::read_to_string(f.root.join("a.txt")).unwrap(), "x");
    assert_eq!(std::fs::read_to_string(f.root.join("hook.out")).unwrap(), "postToolUse|write_file|a.txt");
    let env = std::fs::read_to_string(f.root.join("env.out")).unwrap();
    assert!(!env.contains("sk-ant") && !env.contains("ANTHROPIC"), "a hook gets the same filtered environment as run_command");
    assert!(!tool_results(&f).join(" ").contains("hook"), "a passing hook adds nothing to the result");
}

#[cfg(unix)]
#[tokio::test]
async fn post_hook_failure_is_told_to_the_model_but_the_change_stays() {
    let f = fixture(
        vec![turn(vec![B::Tool("t1", "write_file", json!({"path":"a.txt","content":"x"}))], "tool_use"), text_turn("done")],
        false,
        |s| s.hooks = vec![HookRule { name: "lint".into(), ..hook(HookEvent::PostToolUse, "write_file", "echo 'a.txt:1 bad style' >&2; exit 1") }],
    )
    .await;
    run(&f, "write a").await.unwrap();
    assert_eq!(std::fs::read_to_string(f.root.join("a.txt")).unwrap(), "x");
    let r = tool_results(&f).join("\n");
    assert!(r.contains("hook 'lint' failed") && r.contains("bad style"), "{r}");
}

#[cfg(unix)]
#[tokio::test]
async fn disabled_and_non_matching_hooks_do_not_run() {
    let f = fixture(
        vec![turn(vec![B::Tool("t1", "write_file", json!({"path":"a.txt","content":"x"}))], "tool_use"), text_turn("done")],
        false,
        |s| {
            let mut off = hook(HookEvent::PreToolUse, "write_file", "exit 1");
            off.enabled = false;
            s.hooks = vec![off, hook(HookEvent::PreToolUse, "run_command", "exit 1")];
        },
    )
    .await;
    run(&f, "write a").await.unwrap();
    assert!(f.root.join("a.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_hook_that_times_out_blocks() {
    let f = fixture(
        vec![turn(vec![B::Tool("t1", "write_file", json!({"path":"a.txt","content":"x"}))], "tool_use"), text_turn("done")],
        false,
        |s| s.hooks = vec![HookRule { timeout_secs: 1, ..hook(HookEvent::PreToolUse, "write_file", "sleep 30") }],
    )
    .await;
    run(&f, "write a").await.unwrap();
    assert!(!f.root.join("a.txt").exists());
    assert!(tool_results(&f).join(" ").contains("timed out"));
}

#[tokio::test]
async fn a_run_leaves_a_checkpoint_that_rewinds_edits_and_created_files() {
    let f = fixture(
        vec![
            turn(
                vec![
                    B::Tool("t1", "write_file", json!({"path":"new.txt","content":"fresh"})),
                    B::Tool("t2", "edit_file", json!({"path":"old.txt","old":"one","new":"ONE"})),
                ],
                "tool_use",
            ),
            text_turn("done"),
        ],
        false,
        |_| {},
    )
    .await;
    put(&f.root.join("old.txt"), "one two\n");
    put(&f.root.join("untouched.txt"), "same\n");
    run(&f, "change things please").await.unwrap();
    assert_eq!(std::fs::read_to_string(f.root.join("old.txt")).unwrap(), "ONE two\n");

    use hermes_companion_lib::agent::checkpoint;
    let cps = checkpoint::list(&f.env.agent_home, SESSION);
    assert_eq!(cps.len(), 1);
    let cp = &cps[0].checkpoint;
    assert_eq!(cp.label, "change things please");
    assert_eq!(cp.files.len(), 2);
    assert_eq!(cps[0].states, ["ready", "ready"]);

    let roots = vec![f.root.clone()];
    let clock: hermes_companion_lib::util::Clock = Arc::new(chrono::Local::now);
    let r = checkpoint::rewind(&rewind_ctx(&f, &roots, &clock), SESSION, &cp.id).unwrap();
    assert_eq!((r.restored, r.skipped), (2, 0), "{:?}", r.notes);
    assert_eq!(std::fs::read_to_string(f.root.join("old.txt")).unwrap(), "one two\n");
    assert!(!f.root.join("new.txt").exists(), "a created file is moved aside");
    let names: Vec<String> = std::fs::read_dir(&f.root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert!(names.iter().any(|n| n.starts_with("new.txt.rewound.")), "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("old.txt.rewound.")), "the agent's version is kept: {names:?}");
    assert_eq!(std::fs::read_to_string(f.root.join("untouched.txt")).unwrap(), "same\n");
    assert_eq!(audit_actions(&f).iter().filter(|a| **a == AuditAction::AgentRewind).count(), 2);

    // Doing it again changes nothing.
    let again = checkpoint::rewind(&rewind_ctx(&f, &roots, &clock), SESSION, &cp.id).unwrap();
    assert_eq!((again.restored, again.skipped), (0, 0));
    assert_eq!(checkpoint::list(&f.env.agent_home, SESSION)[0].states, ["done", "done"]);
}

#[tokio::test]
async fn rewind_puts_back_an_excel_file_changed_by_sheet_edit() {
    let f = fixture(
        vec![turn(vec![B::Tool("t1", "sheet_edit", json!({"path":"expenses.xlsx","sheet":"Chi phí","cells":[{"cell":"C2","value":1}]}))], "tool_use"), text_turn("done")],
        false,
        |_| {},
    )
    .await;
    let original = std::fs::read("../eval/fixtures/office/expenses.xlsx").unwrap();
    std::fs::write(f.root.join("expenses.xlsx"), &original).unwrap();
    run(&f, "change the amount").await.unwrap();
    assert_ne!(std::fs::read(f.root.join("expenses.xlsx")).unwrap(), original, "{:?}", tool_results(&f));

    use hermes_companion_lib::agent::checkpoint;
    let cp = checkpoint::list(&f.env.agent_home, SESSION)[0].checkpoint.clone();
    let roots = vec![f.root.clone()];
    let clock: hermes_companion_lib::util::Clock = Arc::new(chrono::Local::now);
    let r = checkpoint::rewind(&rewind_ctx(&f, &roots, &clock), SESSION, &cp.id).unwrap();
    assert_eq!((r.restored, r.skipped), (1, 0), "{:?}", r.notes);
    assert_eq!(std::fs::read(f.root.join("expenses.xlsx")).unwrap(), original);
}

#[tokio::test]
async fn a_file_edited_after_the_run_is_left_alone() {
    let f = fixture(vec![turn(vec![B::Tool("t1", "write_file", json!({"path":"a.txt","content":"agent"}))], "tool_use"), text_turn("done")], false, |_| {}).await;
    put(&f.root.join("a.txt"), "mine\n");
    run(&f, "overwrite a").await.unwrap();
    std::fs::write(f.root.join("a.txt"), "edited by me afterwards").unwrap();
    use hermes_companion_lib::agent::checkpoint;
    let cp = checkpoint::list(&f.env.agent_home, SESSION).remove(0);
    assert_eq!(cp.states, ["changed"]);
    let roots = vec![f.root.clone()];
    let clock: hermes_companion_lib::util::Clock = Arc::new(chrono::Local::now);
    let r = checkpoint::rewind(&rewind_ctx(&f, &roots, &clock), SESSION, &cp.checkpoint.id).unwrap();
    assert_eq!((r.restored, r.skipped), (0, 1));
    assert!(r.notes[0].contains("edited after"), "{:?}", r.notes);
    assert_eq!(std::fs::read_to_string(f.root.join("a.txt")).unwrap(), "edited by me afterwards");
}

#[tokio::test]
async fn rewind_refuses_bad_ids_and_other_sessions_and_paths_outside_the_folders() {
    let f = fixture(vec![turn(vec![B::Tool("t1", "write_file", json!({"path":"a.txt","content":"agent"}))], "tool_use"), text_turn("done")], false, |_| {}).await;
    run(&f, "write a").await.unwrap();
    use hermes_companion_lib::agent::checkpoint;
    let id = checkpoint::list(&f.env.agent_home, SESSION)[0].checkpoint.id.clone();
    let roots = vec![f.root.clone()];
    let clock: hermes_companion_lib::util::Clock = Arc::new(chrono::Local::now);
    let ctx = rewind_ctx(&f, &roots, &clock);
    assert!(checkpoint::rewind(&ctx, SESSION, "../../etc").is_err());
    assert!(checkpoint::rewind(&ctx, SESSION, "").is_err());
    assert!(checkpoint::rewind(&ctx, "aaaaaaaa-2222-4333-8444-555555555555", &id).is_err());
    // The folder was removed from the settings since the run: nothing is touched.
    let none: Vec<PathBuf> = vec![f.root.join("elsewhere")];
    let r = checkpoint::rewind(&rewind_ctx(&f, &none, &clock), SESSION, &id).unwrap();
    assert_eq!((r.restored, r.skipped), (0, 1), "{:?}", r.notes);
    assert!(f.root.join("a.txt").exists());
}

#[test]
fn hook_settings_are_validated() {
    use hermes_companion_lib::settings::{default_settings, validate};
    let mut s = default_settings();
    s.hooks = vec![hook(HookEvent::PostToolUse, "write_file|edit_file", "npm test")];
    assert!(validate(&s).is_ok());
    for bad in [
        hook(HookEvent::PostToolUse, "write_file", "  "),
        hook(HookEvent::PostToolUse, "write_file", "a\nb"),
        hook(HookEvent::PostToolUse, "", "x"),
        hook(HookEvent::PostToolUse, "write file", "x"),
        HookRule { timeout_secs: 0, ..hook(HookEvent::PostToolUse, "*", "x") },
        HookRule { timeout_secs: 301, ..hook(HookEvent::PostToolUse, "*", "x") },
    ] {
        s.hooks = vec![bad.clone()];
        assert!(validate(&s).is_err(), "{bad:?}");
    }
    s.hooks = (0..21).map(|_| hook(HookEvent::PreToolUse, "*", "x")).collect();
    assert!(validate(&s).is_err());
    // An old settings.json without the field still loads.
    let old: AppSettings = serde_json::from_str("{}").unwrap();
    assert!(old.hooks.is_empty());
}
