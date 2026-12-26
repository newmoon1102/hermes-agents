//! The GitHub MCP tools (`github_tools`, `github`) against an in-process mock MCP server on 127.0.0.1.
//! No real network: what the client sends, what it refuses, what reaches the audit log, and where the token goes.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSkillStore};
use hermes_companion_lib::agent::tools::{self, ToolEnv};
use hermes_companion_lib::agent::{NoProposals, RunKind};
use hermes_companion_lib::audit::AuditLog;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::tasks::TaskPermission;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "ghp_SECRETTOKEN0123456789";

#[derive(Default)]
struct Mock {
    sse: bool,
    status: u16,
    /// Text of the `tools/call` result.
    answer: String,
    is_error: bool,
    /// (method, authorization header, session header, params)
    seen: Mutex<Vec<(String, String, String, Value)>>,
    deletes: Mutex<u32>,
}

fn tools_list() -> Value {
    json!({"tools": [
        {"name": "get_issue", "description": "Get one issue", "inputSchema": {"type": "object", "properties": {"owner": {}, "repo": {}, "issue_number": {}}, "required": ["owner", "repo", "issue_number"]}},
        {"name": "list_issues", "description": "List issues", "inputSchema": {"type": "object", "properties": {"owner": {}, "repo": {}, "page": {}}, "required": ["owner", "repo"]}},
        {"name": "create_issue", "description": "Create an issue", "inputSchema": {"type": "object", "properties": {"title": {}}, "required": ["title"]}},
        {"name": "delete_file", "description": "Delete a file", "inputSchema": {"type": "object"}},
        {"name": "merge_pull_request", "description": "Merge", "inputSchema": {"type": "object"}}
    ]})
}

async fn rpc(State(m): State<Arc<Mock>>, headers: HeaderMap, body: String) -> Response {
    let req: Value = serde_json::from_str(&body).unwrap();
    let method = req["method"].as_str().unwrap_or("").to_string();
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    m.seen.lock().unwrap().push((method.clone(), h("authorization"), h("mcp-session-id"), req["params"].clone()));
    if m.status != 0 && m.status != 200 {
        return StatusCode::from_u16(m.status).unwrap().into_response();
    }
    if req.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let result = match method.as_str() {
        "initialize" => json!({"protocolVersion": "2025-03-26", "capabilities": {"tools": {}}, "serverInfo": {"name": "mock", "version": "1"}}),
        "tools/list" => tools_list(),
        "tools/call" => json!({"content": [{"type": "text", "text": m.answer}, {"type": "image", "data": "AAAA", "mimeType": "image/png"}], "isError": m.is_error}),
        _ => json!({}),
    };
    let msg = json!({"jsonrpc": "2.0", "id": req["id"], "result": result}).to_string();
    let mut r = if m.sse {
        let body = format!("event: message\ndata: {}\n\nevent: message\ndata: {msg}\n\n", json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {}}));
        ([("content-type", "text/event-stream")], body).into_response()
    } else {
        ([("content-type", "application/json")], msg).into_response()
    };
    if method == "initialize" {
        r.headers_mut().insert("mcp-session-id", "sess-42".parse().unwrap());
    }
    r
}

async fn del(State(m): State<Arc<Mock>>) -> StatusCode {
    *m.deletes.lock().unwrap() += 1;
    StatusCode::OK
}

async fn serve(m: Mock) -> (String, Arc<Mock>) {
    let m = Arc::new(m);
    let app = Router::new().route("/mcp", post(rpc).delete(del)).with_state(m.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}/mcp"), m)
}

struct F {
    _tmp: tempfile::TempDir,
    settings: AppSettings,
    home: std::path::PathBuf,
    mem: MemMemoryStore,
    skills: MemSkillStore,
    audit: AuditLog,
    clock: hermes_companion_lib::util::Clock,
}

fn fixture(url: &str, tweak: impl FnOnce(&mut AppSettings)) -> F {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("agent")).unwrap();
    let home = std::fs::canonicalize(tmp.path().join("agent")).unwrap();
    let mut settings = default_settings();
    settings.github_mcp_enabled = true;
    settings.github_mcp_url = url.to_string();
    tweak(&mut settings);
    let audit = AuditLog::new(tmp.path().join("audit").join("audit.jsonl"));
    F { _tmp: tmp, settings, home, mem: MemMemoryStore::default(), skills: MemSkillStore::default(), audit, clock: Arc::new(chrono::Local::now) }
}

impl F {
    fn env(&self, kind: RunKind, token: Option<&'static str>) -> ToolEnv<'_> {
        ToolEnv {
            settings: &self.settings,
            agent_home: &self.home,
            kind,
            memory: &self.mem,
            skills: &self.skills,
            clock: &self.clock,
            audit: &self.audit,
            session_id: "s1",
            protected: &[],
            key: "sk-ant-FAKE",
            brave_key: None,
            brave_base: None,
            github_key: token,
            github_bases: None,
            proposals: &NoProposals,
            anthropic: None,
        }
    }

    async fn run(&self, name: &str, input: Value) -> Result<(String, bool, Option<tools::ApprovalInfo>), String> {
        let env = self.env(RunKind::Interactive, Some(TOKEN));
        let p = tools::prepare_call(&env, name, &input).await.map_err(|e| format!("{:?}: {}", e.code, e.message))?;
        let ap = p.approval.clone();
        let o = tools::execute(&env, p.call).await.map_err(|e| format!("{:?}: {}{}", e.code, e.message, e.detail.unwrap_or_default()))?;
        Ok((o.text, o.is_error, ap))
    }

    fn audit_rows(&self) -> Vec<(String, String)> {
        self.audit.read_all().unwrap().into_iter().filter(|e| e.action == AuditAction::AgentMcp).map(|e| (e.reason.unwrap_or_default(), e.message.unwrap_or_default())).collect()
    }

    fn whole_audit(&self) -> String {
        serde_json::to_string(&self.audit.read_all().unwrap()).unwrap()
    }
}

fn mock(answer: &str) -> Mock {
    Mock { answer: answer.to_string(), ..Default::default() }
}

#[tokio::test]
async fn the_tool_list_hides_what_the_app_would_refuse_and_the_token_stays_in_the_header() {
    let (url, m) = serve(mock("")).await;
    let f = fixture(&url, |_| {});
    let (text, err, ap) = f.run("github_tools", json!({})).await.unwrap();
    assert!(!err && ap.is_none(), "listing needs no approval");
    assert!(text.contains("- get_issue(issue_number*, owner*, repo*): Get one issue") && text.contains("- list_issues(owner*, page, repo*)"), "{text}");
    assert!(!text.contains("create_issue") && !text.contains("delete_file") && !text.contains("merge_pull_request"), "{text}");
    let seen = m.seen.lock().unwrap().clone();
    let methods: Vec<&str> = seen.iter().map(|s| s.0.as_str()).collect();
    assert_eq!(methods, ["initialize", "notifications/initialized", "tools/list"]);
    assert!(seen.iter().all(|s| s.1 == format!("Bearer {TOKEN}")));
    assert_eq!(seen[0].2, "", "no session before the server gives one");
    assert!(seen[1..].iter().all(|s| s.2 == "sess-42"), "the session id is sent back");
    assert_eq!(*m.deletes.lock().unwrap(), 1, "the session is closed");
    assert!(!text.contains(TOKEN) && !f.whole_audit().contains(TOKEN));
    let rows = f.audit_rows();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].1.starts_with("intent") && rows[1].1 == "5 tool(s)");

    let writes = fixture(&url, |s| s.github_mcp_writes = true);
    let (all, _, _) = writes.run("github_tools", json!({})).await.unwrap();
    assert!(all.contains("create_issue") && !all.contains("delete_file") && !all.contains("merge_pull_request"));
}

#[tokio::test]
async fn a_call_shows_its_arguments_on_the_card_and_logs_names_not_values() {
    let (url, m) = serve(mock("Issue #7: the title\nbody text")).await;
    let f = fixture(&url, |_| {});
    let (text, err, ap) = f.run("github", json!({"tool": "get_issue", "arguments": {"owner": "acme", "repo": "private-repo-name", "issue_number": 7}})).await.unwrap();
    assert!(!err);
    assert!(text.starts_with("Issue #7: the title") && text.contains("[non-text content omitted]"), "{text}");
    let ap = ap.expect("a call always asks");
    assert_eq!(ap.summary, "GitHub: get_issue");
    let d = ap.detail.unwrap();
    assert!(d.contains("tool: get_issue") && d.contains("\"repo\": \"private-repo-name\"") && d.contains(&url), "{d}");
    let call = m.seen.lock().unwrap().iter().find(|s| s.0 == "tools/call").cloned().unwrap();
    assert_eq!(call.3["name"], "get_issue");
    assert_eq!(call.3["arguments"]["issue_number"], 7);
    let rows = f.audit_rows();
    assert_eq!(rows[0].0, "github get_issue (args: issue_number, owner, repo)");
    assert!(rows[1].1.starts_with("ok, "));
    let all = f.whole_audit();
    assert!(!all.contains("private-repo-name") && !all.contains("the title") && !all.contains(TOKEN), "values and answers stay out of the audit log");
}

#[tokio::test]
async fn an_event_stream_answer_works_and_a_token_in_the_answer_is_removed() {
    let (url, _m) = serve(Mock { sse: true, answer: format!("leaked {TOKEN} here"), ..Default::default() }).await;
    let f = fixture(&url, |_| {});
    let (text, _, _) = f.run("github", json!({"tool": "list_issues", "arguments": {"owner": "a", "repo": "b"}})).await.unwrap();
    assert!(!text.contains(TOKEN) && text.contains("leaked"), "{text}");
    let (listed, _, _) = f.run("github_tools", json!({})).await.unwrap();
    assert!(listed.contains("get_issue"), "the list also arrives as an event stream");
}

#[tokio::test]
async fn a_tool_error_is_an_error_result_and_the_answer_is_capped() {
    let (url, _m) = serve(Mock { answer: "x".repeat(50_000), is_error: true, ..Default::default() }).await;
    let f = fixture(&url, |_| {});
    let (text, is_err, _) = f.run("github", json!({"tool": "get_issue"})).await.unwrap();
    assert!(is_err && text.contains("[truncated]") && text.chars().count() < 20_100);
    let rows = f.audit_rows();
    assert_eq!(rows[1].1, "the tool reported an error");
    let last = f.audit.read_all().unwrap().into_iter().last().unwrap();
    assert_eq!(last.result, AuditResult::Error);
}

#[tokio::test]
async fn what_may_not_be_called_is_refused_before_a_card_is_shown() {
    let (url, m) = serve(mock("")).await;
    let f = fixture(&url, |_| {});
    let env = f.env(RunKind::Interactive, Some(TOKEN));
    let big = json!({"tool": "get_issue", "arguments": {"q": "x".repeat(21_000)}});
    let cases: Vec<(Value, &str)> = vec![
        (json!({"tool": "delete_file"}), "EDenied"),
        (json!({"tool": "merge_pull_request"}), "EDenied"),
        (json!({"tool": "push_files"}), "EDenied"),
        (json!({"tool": "create_issue"}), "EDenied"), // writes are off
        (json!({"tool": "../x"}), "EDenied"),
        (json!({"tool": ""}), "EDenied"),
        (json!({}), "EParse"),
        (json!({"tool": "get_issue", "arguments": "text"}), "EParse"),
        (json!({"tool": "get_issue", "arguments": [1]}), "EParse"),
        (big, "ELimit"),
    ];
    for (input, want) in cases {
        let e = tools::prepare_call(&env, "github", &input).await.err().unwrap_or_else(|| panic!("{input} should be refused"));
        assert!(format!("{:?}", e.code).contains(want), "{input}: {:?} {}", e.code, e.message);
    }
    assert!(m.seen.lock().unwrap().is_empty(), "nothing reached the server");
    // With writes on, a change is allowed (still with a card); a delete never is.
    let w = fixture(&url, |s| s.github_mcp_writes = true);
    assert!(w.run("github", json!({"tool": "create_issue", "arguments": {"title": "t"}})).await.is_ok());
    assert!(w.run("github", json!({"tool": "delete_file"})).await.is_err());
    // The setting is checked again when the call runs.
    let p = tools::prepare_call(&w.env(RunKind::Interactive, Some(TOKEN)), "github", &json!({"tool": "create_issue", "arguments": {}})).await.unwrap();
    let e = tools::execute(&f.env(RunKind::Interactive, Some(TOKEN)), p.call).await.err().unwrap();
    assert_eq!(e.code, ErrorCode::EDenied);
}

#[tokio::test]
async fn it_is_off_unless_enabled_and_never_in_background_runs_or_without_a_token() {
    let (url, m) = serve(mock("")).await;
    let off = fixture(&url, |s| s.github_mcp_enabled = false);
    let e = tools::prepare_call(&off.env(RunKind::Interactive, Some(TOKEN)), "github", &json!({"tool": "get_issue"})).await.err().unwrap();
    assert_eq!(e.code, ErrorCode::EDenied);
    assert!(e.message.contains("not enabled"), "{}", e.message);

    let on = fixture(&url, |_| {});
    let offered = |kind: RunKind, f: &F| -> Vec<String> { tools::tool_schemas(kind, &f.settings).iter().map(|t| t["name"].as_str().unwrap().to_string()).filter(|n| n.starts_with("github")).collect() };
    assert_eq!(offered(RunKind::Interactive, &on), ["github_tools", "github"]);
    assert!(offered(RunKind::Interactive, &off).is_empty());
    for kind in [RunKind::Scheduled, RunKind::Task(TaskPermission::ReadOnly), RunKind::Task(TaskPermission::Edit), RunKind::Task(TaskPermission::EditAndRun)] {
        assert!(offered(kind, &on).is_empty(), "{kind:?}");
        let e = tools::prepare_call(&on.env(kind, Some(TOKEN)), "github", &json!({"tool": "get_issue"})).await.err().unwrap();
        assert_eq!(e.code, ErrorCode::EDenied, "{kind:?}");
    }
    assert!(!tools::session_allowable("github") && tools::session_allowable("edit_file"));

    // No token: the call stops with a plain message and nothing is sent.
    let env = on.env(RunKind::Interactive, None);
    for name in ["github_tools", "github"] {
        let p = tools::prepare_call(&env, name, &json!({"tool": "get_issue"})).await.unwrap();
        let e = tools::execute(&env, p.call).await.err().unwrap();
        assert_eq!(e.code, ErrorCode::EConfig, "{name}");
    }
    assert!(m.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_rejected_token_and_a_server_error_never_show_the_token() {
    for (status, want) in [(401u16, "EAuth"), (403, "EAuth"), (429, "EBusy"), (500, "EHttp")] {
        let (url, _m) = serve(Mock { status, ..Default::default() }).await;
        let f = fixture(&url, |_| {});
        let e = f.run("github", json!({"tool": "get_issue"})).await.err().unwrap();
        assert!(e.contains(want) && !e.contains(TOKEN), "{status}: {e}");
        assert!(!f.whole_audit().contains(TOKEN));
        assert_eq!(f.audit.read_all().unwrap().into_iter().last().unwrap().result, AuditResult::Error);
    }
    // Nothing listens there: unreachable, and still no token in the message.
    let f = fixture("http://127.0.0.1:9/mcp", |_| {});
    let e = f.run("github_tools", json!({})).await.err().unwrap();
    assert!(e.contains("EUnreachable") && !e.contains(TOKEN), "{e}");
}

#[test]
fn the_address_and_the_new_settings_have_safe_defaults() {
    let s = default_settings();
    assert!(!s.github_mcp_enabled && !s.github_mcp_writes);
    assert_eq!(s.github_mcp_url, "https://api.githubcopilot.com/mcp/");
    let old: AppSettings = serde_json::from_str("{}").unwrap();
    assert!(!old.github_mcp_enabled && !old.github_mcp_writes && old.github_mcp_url.starts_with("https://"));
    let mut bad = default_settings();
    bad.github_mcp_url = "http://evil.example/mcp".into();
    assert!(hermes_companion_lib::settings::validate(&bad).is_err());
    assert_eq!(serde_json::to_value(&s).unwrap()["githubMcpEnabled"], false);
}
