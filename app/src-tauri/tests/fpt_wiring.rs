//! The FPT Smart Cloud provider from the settings to the wire: key and model resolution, then chat, sub agents, the
//! context summary and background tasks against an in-process mock that speaks OpenAI Chat Completions.

mod common;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use axum::Router;
use common::CollectSink;
use hermes_companion_lib::agent::approval::Approvals;
use hermes_companion_lib::agent::tools::server_tools;
use hermes_companion_lib::agent::{run_agent, AgentEnv, AgentSink, NoProposals, RunKind, RunParams, RunSummary, SessionStore};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::commands::agent::{api_key_for, api_key_with, run_model};
use hermes_companion_lib::commands::settings::{add_workspace, save_settings};
use hermes_companion_lib::commands::tasks::submit_task;
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::model::*;
use hermes_companion_lib::secrets;
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::state::AppState;
use hermes_companion_lib::tasks::{TaskHost, TaskInput, TaskPermission, TaskRecord, TaskRunner, TaskStatus, TaskUpdate};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SESSION: &str = "11111111-2222-4333-8444-555555555555";
const FPT_KEY: &str = "fpt-FAKEKEY-0123456789";
const FPT_MODEL: &str = "Qwen2.5-Coder-32B-Instruct";

fn fpt_settings() -> AppSettings {
    let mut s = default_settings();
    (s.provider, s.fpt_model) = (Provider::Fpt, FPT_MODEL.into());
    s
}

/// Only the FPT key exists.
fn only_fpt(slot: SecretSlotName) -> Option<String> {
    (slot == SecretSlotName::FptKey).then(|| FPT_KEY.to_string())
}

// ================================================================== resolution

#[test]
fn the_key_of_a_run_is_the_key_of_the_selected_provider_and_no_other() {
    let only_anthropic = |slot| (slot == SecretSlotName::AnthropicKey).then(|| "ant".to_string());
    assert_eq!(api_key_with(&fpt_settings(), only_fpt).unwrap(), FPT_KEY);
    assert_eq!(api_key_with(&default_settings(), only_anthropic).unwrap(), "ant");
    let e = api_key_with(&fpt_settings(), only_anthropic).unwrap_err();
    assert_eq!((e.code, e.message.as_str()), (ErrorCode::EConfig, "No FPT Smart Cloud API key. Add one in Settings or set FPT_API_KEY."));
    let e = api_key_with(&default_settings(), only_fpt).unwrap_err();
    assert_eq!((e.code, e.message.as_str()), (ErrorCode::EConfig, "No Anthropic API key. Add one in Settings or set ANTHROPIC_API_KEY."));
}

/// A settings file edited by hand is not validated on load, so the address is checked before the key is read.
#[test]
fn the_fpt_key_is_not_read_for_an_unsafe_address() {
    let mut s = fpt_settings();
    s.fpt_base_url = "http://evil.example".into();
    let e = api_key_with(&s, |_| panic!("the key was read")).unwrap_err();
    assert!(e.code == ErrorCode::EConfig && e.message.starts_with("fptBaseUrl"), "{}", e.message);
}

#[test]
fn the_default_model_follows_the_provider_and_an_explicit_model_wins() {
    let (fpt, ant) = (fpt_settings(), default_settings());
    assert_eq!(run_model(&fpt, None).unwrap(), FPT_MODEL);
    assert_eq!(run_model(&fpt, Some("  ")).unwrap(), FPT_MODEL);
    // A Claude id saved before a provider switch is not sent to FPT; it still works for Anthropic.
    assert_eq!(run_model(&fpt, Some("claude-opus-5-5")).unwrap(), FPT_MODEL);
    assert_eq!(run_model(&fpt, Some(" Claude-Haiku-5-5")).unwrap(), FPT_MODEL);
    assert_eq!(run_model(&ant, None).unwrap(), ant.anthropic_model);
    assert_eq!(run_model(&ant, Some("claude-haiku-5-5")).unwrap(), "claude-haiku-5-5");
    for m in ["DeepSeek-R1", "FPT.AI-e5-large", "Vietnamese_Embedding", "vendor/Model-1:free@x"] {
        assert_eq!(run_model(&fpt, Some(m)).unwrap(), m);
    }
    assert!(run_model(&ant, Some("vendor/model")).is_err());
    let long = "a".repeat(101);
    for bad in ["a b", "a;b", "a\nb", "mô", long.as_str()] {
        assert_eq!(run_model(&fpt, Some(bad)).unwrap_err().code, ErrorCode::EConfig, "{bad:?}");
    }
}

#[test]
fn the_fpt_slot_has_its_names_and_reports_the_environment_key() {
    let slot = SecretSlotName::FptKey;
    assert_eq!((secrets::account(slot), secrets::env_var(slot), secrets::legacy_env_var(slot)), ("fpt-key", "FPT_API_KEY", None));
    // The argument of `secret_set` / `secret_clear`.
    assert_eq!(serde_json::from_value::<SecretSlotName>(json!("fptKey")).unwrap(), slot);
    assert_eq!(secrets::set(slot, "  ").unwrap_err().code, ErrorCode::EConfig);
    assert_eq!(secrets::set(slot, "a\nb").unwrap_err().code, ErrorCode::EConfig);
    std::env::set_var("FPT_API_KEY", FPT_KEY);
    let status = serde_json::to_value(secrets::status()).unwrap();
    assert_eq!(status["fptKey"]["present"], true);
    assert!(!status.to_string().contains(FPT_KEY));
    // A developer's own keychain entry wins over the variable.
    if status["fptKey"]["storage"] == "env" {
        assert_eq!(api_key_for(&fpt_settings()).unwrap(), FPT_KEY);
    }
}

#[test]
fn saving_a_bad_fpt_address_changes_nothing_and_the_audit_names_the_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let st = AppState::new(tmp.path().join("config"), tmp.path().join("data"));
    let mut s = fpt_settings();
    s.fpt_base_url = "https://user:pw@h.vn".into();
    assert_eq!(save_settings(&st, s.clone()).unwrap_err().code, ErrorCode::EConfig);
    assert_eq!(st.settings().provider, Provider::Anthropic);
    assert!(!st.settings_path.exists());
    s.fpt_base_url = "https://h.vn/v1".into();
    save_settings(&st, s).unwrap();
    let m = st.audit.read_all().unwrap().pop().unwrap().message.unwrap();
    assert!(m.contains("provider=fpt at https://h.vn/v1") && m.contains(FPT_MODEL), "{m}");
}

#[test]
fn the_anthropic_search_tool_is_not_offered_with_fpt() {
    assert_eq!(server_tools(RunKind::Interactive, &default_settings(), false).len(), 1);
    assert!(server_tools(RunKind::Interactive, &fpt_settings(), false).is_empty());
}

// ================================================================== mock FPT gateway

fn chunk(delta: Value, finish: Option<&str>) -> String {
    format!("data: {}\n\n", json!({"id":"c","object":"chat.completion.chunk","choices":[{"index":0,"delta":delta,"finish_reason":finish}]}))
}

fn end() -> String {
    format!("data: {}\n\ndata: [DONE]\n\n", json!({"id":"c","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":100,"completion_tokens":7,"total_tokens":107}}))
}

fn say(text: &str) -> String {
    chunk(json!({"role":"assistant","content":text}), None) + &chunk(json!({}), Some("stop")) + &end()
}

fn call(id: &str, name: &str, args: Value) -> String {
    let args = args.to_string();
    let (a, b) = args.split_at(args.len() / 2);
    chunk(json!({"role":"assistant","content":null,"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":a}}]}), None)
        + &chunk(json!({"tool_calls":[{"index":0,"function":{"arguments":b}}]}), None)
        + &chunk(json!({}), Some("tool_calls"))
        + &end()
}

type Route = Box<dyn Fn(&Value) -> String + Send + Sync>;

struct Mock {
    route: Route,
    /// Path, Authorization header, x-api-key present, body.
    seen: Mutex<Vec<(String, String, bool, Value)>>,
}

async fn handler(State(m): State<Arc<Mock>>, uri: Uri, headers: HeaderMap, body: String) -> Response {
    let v: Value = serde_json::from_str(&body).unwrap();
    let auth = headers.get("authorization").map(|h| h.to_str().unwrap().to_string()).unwrap_or_default();
    m.seen.lock().unwrap().push((uri.path().to_string(), auth, headers.contains_key("x-api-key"), v.clone()));
    let reply = (m.route)(&v);
    if v["stream"] == true {
        return Response::builder().header("content-type", "text/event-stream").body(Body::from(reply)).unwrap();
    }
    // A plain JSON completion, for a request that did not ask for a stream (the text is the reply itself).
    let full = json!({"id":"c","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":reply},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":7}});
    Response::builder().header("content-type", "application/json").body(Body::from(full.to_string())).unwrap()
}

fn last(body: &Value) -> &Value {
    body["messages"].as_array().unwrap().last().unwrap()
}

fn system(body: &Value) -> &str {
    assert_eq!(body["messages"][0]["role"], "system");
    body["messages"][0]["content"].as_str().unwrap()
}

fn is_sub(body: &Value) -> bool {
    system(body).contains("You are a sub agent")
}

// ------------------------------------------------------------------ fixture

struct Host {
    st: Arc<AppState>,
    port: u16,
    has_key: bool,
}

/// Built like `api_env`: configuration and key come from the run's settings.
fn env_of(st: &AppState, port: u16, settings: AppSettings, lookup: impl FnOnce(SecretSlotName) -> Option<String>) -> CmdResult<AgentEnv> {
    let key = api_key_with(&settings, lookup)?;
    let mut cfg = AnthropicConfig::from_settings(&settings);
    // A request that wrongly takes the Anthropic path lands in the mock and is seen there.
    cfg.base = format!("http://127.0.0.1:{port}");
    Ok(AgentEnv {
        cfg,
        key,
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

impl TaskHost for Host {
    fn settings(&self) -> AppSettings {
        self.st.settings()
    }
    fn env(&self, settings: AppSettings) -> CmdResult<AgentEnv> {
        env_of(&self.st, self.port, settings, |slot| only_fpt(slot).filter(|_| self.has_key))
    }
    fn sink(&self, _: &str) -> Arc<dyn AgentSink> {
        Arc::<CollectSink>::default()
    }
    fn updated(&self, _: &TaskUpdate) {}
}

struct Fix {
    _tmp: tempfile::TempDir,
    st: Arc<AppState>,
    mock: Arc<Mock>,
    port: u16,
    ws: String,
}

/// The app state with FPT selected in the saved settings and the gateway at `http://127.0.0.1:<port>/v1`.
async fn fixture(route: impl Fn(&Value) -> String + Send + Sync + 'static) -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let st = Arc::new(AppState::new(tmp.path().join("config"), tmp.path().join("data")));
    let mock = Arc::new(Mock { route: Box::new(route), seen: Mutex::default() });
    let app = Router::new().fallback(handler).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut s = fpt_settings();
    s.fpt_base_url = format!("http://127.0.0.1:{port}/v1");
    save_settings(&st, s).unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let ws = add_workspace(&st, &ws).unwrap();
    std::fs::write(PathBuf::from(&ws).join("note.txt"), "MARK-IN-FILE\n").unwrap();
    Fix { _tmp: tmp, st, mock, port, ws }
}

impl Fix {
    async fn chat(&self, text: &str, edit: impl FnOnce(&mut AppSettings)) -> (RunSummary, CollectSink) {
        let mut settings = self.st.settings();
        edit(&mut settings);
        let model = run_model(&settings, None).unwrap();
        let env = env_of(&self.st, self.port, settings, only_fpt).unwrap();
        let p = RunParams { attachments: Vec::new(), run_id: "r".into(), session_id: SESSION.into(), kind: RunKind::Interactive, text: text.into(), model, invoked_skill: None };
        let sink = CollectSink::default();
        (run_agent(&env, &p, &sink, &Approvals::new()).await.unwrap(), sink)
    }

    /// Every request so far; each one went to the FPT endpoint with the FPT key and model.
    fn bodies(&self) -> Vec<Value> {
        let seen = self.mock.seen.lock().unwrap();
        for (path, auth, x_api_key, body) in seen.iter() {
            assert_eq!((path.as_str(), auth.as_str(), *x_api_key), ("/v1/chat/completions", format!("Bearer {FPT_KEY}").as_str(), false));
            assert_eq!(body["model"], FPT_MODEL);
            let text = body.to_string();
            assert!(!text.contains(FPT_KEY) && !text.contains("cache_control") && !text.contains("web_search_20250305"), "{text}");
        }
        seen.iter().map(|(_, _, _, b)| b.clone()).collect()
    }

    async fn task(&self, has_key: bool) -> TaskRecord {
        let host = Host { st: self.st.clone(), port: self.port, has_key };
        assert!(self.st.task_control.set(Arc::new(TaskRunner::new(self.st.tasks.clone(), self.st.runs.clone(), Arc::new(host)))).is_ok());
        let i = TaskInput {
            branch_mode: Default::default(),
            id: None,
            title: "Read".into(),
            request: "Read the note".into(),
            done_when: None,
            workspace: self.ws.clone(),
            model: None,
            skill: None,
            permission: TaskPermission::ReadOnly,
            limits: None,
        };
        let id = self.st.tasks.save_draft(&i, "user", &self.st.settings(), self.st.skills.as_ref()).unwrap().id;
        assert_eq!(submit_task(&self.st, &id).unwrap().status, TaskStatus::Queued);
        let limit = Instant::now() + Duration::from_secs(15);
        loop {
            let t = self.st.tasks.get(&id).unwrap();
            if !t.status.is_active() {
                return t;
            }
            assert!(Instant::now() < limit, "the task did not end: {:?}", t.status);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// Reads the note, then answers.
fn read_then_answer(body: &Value) -> String {
    if last(body)["role"] == "tool" {
        say("The note says hi.")
    } else {
        call("call_1", "read_file", json!({"path":"note.txt"}))
    }
}

/// The tool result reached the model as a `tool` message right after the assistant message with its call.
fn assert_round_trip(body: &Value) {
    let m = body["messages"].as_array().unwrap();
    let (a, t) = (&m[m.len() - 2], &m[m.len() - 1]);
    assert_eq!((&a["role"], &a["tool_calls"][0]["id"], &a["tool_calls"][0]["function"]["name"]), (&json!("assistant"), &json!("call_1"), &json!("read_file")));
    assert_eq!((&t["role"], &t["tool_call_id"]), (&json!("tool"), &json!("call_1")));
    assert!(t["content"].as_str().unwrap().contains("MARK-IN-FILE"), "{t}");
}

// ================================================================== end to end

#[tokio::test]
async fn a_chat_run_makes_a_tool_round_trip_on_fpt() {
    let f = fixture(read_then_answer).await;
    let (r, sink) = f.chat("What does the note say?", |_| {}).await;
    assert_eq!((r.final_text.as_str(), r.stop_reason.as_str(), r.rounds), ("The note says hi.", "end_turn", 2));
    assert_eq!(sink.deltas().concat(), "The note says hi.");
    assert!(sink.has_done());
    let usage = r.usage.unwrap();
    assert_eq!((&usage["input_tokens"], &usage["output_tokens"]), (&json!(200), &json!(14)));
    let b = f.bodies();
    assert_eq!(b.len(), 2);
    assert!(b[0]["tools"].as_array().unwrap().iter().any(|t| t["type"] == "function" && t["function"]["name"] == "read_file"));
    assert_round_trip(&b[1]);
    // The next message continues the stored session.
    f.chat("And now?", |_| {}).await;
    assert!(f.bodies()[2]["messages"].to_string().contains("MARK-IN-FILE"));
}

#[tokio::test]
async fn sub_agents_use_the_provider_of_the_run() {
    let f = fixture(|b| {
        if is_sub(b) {
            read_then_answer(b)
        } else if last(b)["role"] == "tool" {
            say("main done")
        } else {
            call("call_m", "run_agents", json!({"tasks":[{"name":"reader","prompt":"read the note"}]}))
        }
    })
    .await;
    let (r, _) = f.chat("Split the work", |_| {}).await;
    assert_eq!(r.final_text, "main done");
    let b = f.bodies();
    let subs: Vec<&Value> = b.iter().filter(|b| is_sub(b)).collect();
    assert_eq!((b.len(), subs.len()), (4, 2));
    assert_round_trip(subs[1]);
    assert!(last(&b[3])["content"].as_str().unwrap().contains("The note says hi."), "the report reached the main agent");
}

#[tokio::test]
async fn the_context_summary_is_written_by_fpt() {
    let f = fixture(|b| if b["stream"] == true { say("SUMMARY-OR-ANSWER") } else { "SUMMARY-OR-ANSWER".into() }).await;
    let history: Vec<Value> = (0..8)
        .flat_map(|i| [json!({"role":"user","content":format!("question {i} {}", "x".repeat(20_000))}), json!({"role":"assistant","content":[{"type":"text","text":"answer"}]})])
        .collect();
    f.st.sessions.save(SESSION, "seed", FPT_MODEL, &history).unwrap();
    f.chat("continue", |s| s.context_budget_tokens = 20_000).await;
    let b = f.bodies();
    assert_eq!(b.len(), 2, "one summary request and one turn");
    assert!(b[0].to_string().contains("question 0") && b[0].get("tools").is_none());
    let turn = b[1]["messages"].to_string();
    assert!(turn.contains("SUMMARY-OR-ANSWER") && !turn.contains("question 0"));
}

#[tokio::test]
async fn a_task_runs_on_fpt_with_its_key_and_default_model() {
    let f = fixture(read_then_answer).await;
    let t = f.task(true).await;
    assert_eq!((t.status, t.final_text.as_deref()), (TaskStatus::Done, Some("The note says hi.")));
    let b = f.bodies();
    assert_eq!(b.len(), 2);
    assert_round_trip(&b[1]);
}

#[tokio::test]
async fn a_task_without_the_fpt_key_fails_before_any_request() {
    let f = fixture(read_then_answer).await;
    let t = f.task(false).await;
    assert_eq!(t.status, TaskStatus::Failed);
    assert!(f.bodies().is_empty());
}
