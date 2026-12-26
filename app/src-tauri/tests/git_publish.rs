//! `git_init` and `git_publish`: a first repository and one first push, against a mock GitHub API and local
//! remotes. Real git, no real network; skipped when git is missing.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSkillStore};
use hermes_companion_lib::agent::tools::{self, ToolEnv};
use hermes_companion_lib::agent::{NoProposals, RunKind};
use hermes_companion_lib::audit::AuditLog;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::tasks::TaskPermission;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

const TOKEN: &str = "ghp_PUBLISHSECRET0123456789";

macro_rules! need_git {
    () => {
        if !Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false) {
            eprintln!("git is not installed: test skipped");
            return;
        }
    };
}

fn g(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(["-c", "commit.gpgsign=false"]).args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[derive(Default)]
struct Api {
    user_status: Mutex<u16>,
    create_status: Mutex<u16>,
    /// Bodies of `POST /user/repos`.
    created: Mutex<Vec<Value>>,
    /// Authorization headers of the git requests that arrive over http.
    git_auth: Mutex<Vec<String>>,
}

async fn user(State(a): State<Arc<Api>>) -> Response {
    match *a.user_status.lock().unwrap() {
        0 | 200 => Json(json!({"login": "octo-cat"})).into_response(),
        s => StatusCode::from_u16(s).unwrap().into_response(),
    }
}

async fn create(State(a): State<Arc<Api>>, Json(b): Json<Value>) -> Response {
    a.created.lock().unwrap().push(b);
    match *a.create_status.lock().unwrap() {
        0 | 201 => (StatusCode::CREATED, Json(json!({"owner": {"login": "octo-cat"}}))).into_response(),
        s => (StatusCode::from_u16(s).unwrap(), Json(json!({"message": "name already exists on this account"}))).into_response(),
    }
}

async fn git_http(State(a): State<Arc<Api>>, headers: HeaderMap) -> Response {
    a.git_auth.lock().unwrap().push(headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string());
    StatusCode::UNAUTHORIZED.into_response()
}

async fn serve() -> (String, Arc<Api>) {
    let a = Arc::new(Api::default());
    let app = Router::new().route("/user", get(user)).route("/user/repos", post(create)).fallback(any(git_http)).with_state(a.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), a)
}

struct F {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    /// Folder that holds the "GitHub" side: `<remotes>/octo-cat/<name>.git`.
    remotes: PathBuf,
    home: PathBuf,
    settings: AppSettings,
    mem: MemMemoryStore,
    skills: MemSkillStore,
    audit: AuditLog,
    clock: hermes_companion_lib::util::Clock,
    api: String,
    git_base: String,
}

fn fixture(api: &str) -> F {
    let tmp = tempfile::tempdir().unwrap();
    for d in ["ws", "agent", "remotes/octo-cat"] {
        std::fs::create_dir_all(tmp.path().join(d)).unwrap();
    }
    let root = std::fs::canonicalize(tmp.path().join("ws")).unwrap();
    let remotes = std::fs::canonicalize(tmp.path().join("remotes")).unwrap();
    let home = std::fs::canonicalize(tmp.path().join("agent")).unwrap();
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    settings.github_mcp_enabled = true;
    let audit = AuditLog::new(tmp.path().join("audit").join("audit.jsonl"));
    let git_base = format!("file://{}", remotes.display());
    F { _tmp: tmp, root, remotes, home, settings, mem: MemMemoryStore::default(), skills: MemSkillStore::default(), audit, clock: Arc::new(chrono::Local::now), api: api.to_string(), git_base }
}

impl F {
    fn w(&self, rel: &str, s: &str) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    /// A repository with one commit and the author identity git needs.
    fn repo(&self) {
        g(&self.root, &["init", "-q", "-b", "main"]);
        g(&self.root, &["config", "user.name", "Tester"]);
        g(&self.root, &["config", "user.email", "t@example.invalid"]);
        self.w("a.txt", "one\n");
        self.w("src/b.rs", "fn b() {}\n");
        g(&self.root, &["add", "."]);
        g(&self.root, &["commit", "-q", "-m", "first"]);
    }

    /// The empty repository the mock "GitHub" would have made.
    fn bare(&self, name: &str) -> PathBuf {
        let p = self.remotes.join("octo-cat").join(format!("{name}.git"));
        g(&self.remotes, &["init", "-q", "--bare", p.to_str().unwrap()]);
        p
    }

    fn env(&self, kind: RunKind, token: Option<&'static str>, git_base: &'static str) -> ToolEnv<'_> {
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
            github_bases: Some((self.api.as_str(), git_base)),
            proposals: &NoProposals,
            anthropic: None,
        }
    }

    async fn plan(&self, name: &str, input: Value) -> Result<tools::Prepared, String> {
        let base: &'static str = Box::leak(self.git_base.clone().into_boxed_str());
        tools::prepare_call(&self.env(RunKind::Interactive, Some(TOKEN), base), name, &input).await.map_err(|e| format!("{:?}: {}", e.code, e.message))
    }

    async fn run(&self, name: &str, input: Value) -> Result<(String, bool, String), String> {
        let base: &'static str = Box::leak(self.git_base.clone().into_boxed_str());
        let env = self.env(RunKind::Interactive, Some(TOKEN), base);
        let p = tools::prepare_call(&env, name, &input).await.map_err(|e| format!("{:?}: {}", e.code, e.message))?;
        let a = p.approval.clone().expect("always asks");
        let card = format!("{}\n{}", a.summary, a.detail.unwrap_or_default());
        let o = tools::execute(&env, p.call).await.map_err(|e| format!("{:?}: {}", e.code, e.message))?;
        Ok((o.text, o.is_error, card))
    }

    fn whole_audit(&self) -> String {
        serde_json::to_string(&self.audit.read_all().unwrap()).unwrap()
    }

    fn git_audit(&self) -> Vec<(String, String)> {
        self.audit.read_all().unwrap().into_iter().filter(|e| e.action == AuditAction::AgentGit).map(|e| (e.reason.unwrap_or_default(), e.message.unwrap_or_default())).collect()
    }
}

#[tokio::test]
async fn init_makes_an_empty_repository_on_main_and_never_inside_another() {
    need_git!();
    let (api, _a) = serve().await;
    let f = fixture(&api);
    let (text, err, card) = f.run("git_init", json!({})).await.unwrap();
    assert!(!err && text.contains("(branch main)"), "{text}");
    assert!(card.contains("Creates a new, empty git repository") && card.contains("Nothing is sent anywhere"));
    assert_eq!(g(&f.root, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(g(&f.root, &["rev-parse", "--is-inside-work-tree"]), "true");
    assert!(std::fs::read_dir(f.root.join(".git/hooks")).map(|d| d.count()).unwrap_or(0) == 0, "no sample hooks from a template");
    // Already a repository, and a folder inside one: refused.
    assert!(f.plan("git_init", json!({})).await.err().unwrap().contains("already inside a git repository"));
    std::fs::create_dir_all(f.root.join("sub")).unwrap();
    assert!(f.plan("git_init", json!({"path": "sub"})).await.err().unwrap().contains("already inside"));
    let rows = f.git_audit();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].1.starts_with("intent") && rows[1].1.starts_with("created an empty git repository"));
    // Outside the working folders: refused.
    let out = tempfile::tempdir().unwrap();
    assert!(f.plan("git_init", json!({"path": out.path().to_string_lossy()})).await.err().unwrap().contains("EPathDenied"));
}

#[tokio::test]
async fn a_private_repository_is_created_and_the_branch_is_pushed_once() {
    need_git!();
    let (api, a) = serve().await;
    let f = fixture(&api);
    f.repo();
    let bare = f.bare("demo");
    let (text, err, card) = f.run("git_publish", json!({"name": "demo", "description": "A demo\nrepo"})).await.unwrap();
    assert!(!err && text.starts_with("published branch main to "), "{text}");
    for want in ["new repository: octo-cat/demo", "PRIVATE (only you)", "description: A demo repo", "branch pushed: main", "1 commit(s), 2 file(s)", "a.txt", "src/b.rs", "no force", "never touches an existing repository"] {
        assert!(card.contains(want), "{want} missing from the card:\n{card}");
    }
    let body = a.created.lock().unwrap()[0].clone();
    assert_eq!((body["name"].as_str(), body["private"].as_bool(), body["auto_init"].as_bool()), (Some("demo"), Some(true), Some(false)));
    assert_eq!(g(&bare, &["rev-parse", "refs/heads/main"]), g(&f.root, &["rev-parse", "HEAD"]), "the commit is on the remote");
    assert!(g(&f.root, &["remote", "-v"]).contains(&format!("origin\t{}/octo-cat/demo.git", f.git_base)));
    assert_eq!(g(&f.root, &["rev-parse", "--abbrev-ref", "main@{upstream}"]), "origin/main", "upstream is set");
    let cfg = std::fs::read_to_string(f.root.join(".git/config")).unwrap();
    assert!(!cfg.contains(TOKEN) && !cfg.contains("extraheader") && !cfg.contains("Authorization"), "the token is not left in the repository settings:\n{cfg}");
    let rows = f.git_audit();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "git_publish octo-cat/demo (private)");
    assert!(rows[1].1.starts_with("published branch main") && !f.whole_audit().contains(TOKEN));
    // It is only for a first push: a second publication finds the remote.
    let again = f.plan("git_publish", json!({"name": "demo2"})).await.err().unwrap();
    assert!(again.contains("already has a remote (origin)"), "{again}");
}

#[tokio::test]
async fn public_is_only_on_explicit_request_and_the_card_says_so() {
    need_git!();
    let (api, a) = serve().await;
    let f = fixture(&api);
    f.repo();
    f.bare("open");
    let (text, _, card) = f.run("git_publish", json!({"name": "open", "visibility": "public"})).await.unwrap();
    assert!(card.contains("PUBLIC: ANYONE on the internet can read it") && card.contains("Create PUBLIC repository octo-cat/open"), "{card}");
    assert!(text.contains("(PUBLIC)"));
    assert_eq!(a.created.lock().unwrap()[0]["private"], false);
    let bad = f.plan("git_publish", json!({"name": "x", "visibility": "internal"})).await.err().unwrap();
    assert!(bad.contains("EParse"), "{bad}");
}

#[tokio::test]
async fn what_cannot_be_published_is_refused_before_a_card_and_before_anything_is_created() {
    need_git!();
    let (api, a) = serve().await;
    let f = fixture(&api);
    // Not a repository, then no commit.
    assert!(f.plan("git_publish", json!({"name": "x"})).await.err().unwrap().contains("not inside a git repository"));
    g(&f.root, &["init", "-q", "-b", "main"]);
    assert!(f.plan("git_publish", json!({"name": "x"})).await.err().unwrap().contains("no commits yet"));
    f.repo();
    for bad in ["", " ", ".x", "a/b", "x.git", "a b", &"n".repeat(101)] {
        let e = f.plan("git_publish", json!({"name": bad})).await.err().unwrap();
        assert!(e.contains("EParse"), "{bad:?}: {e}");
    }
    assert!(f.plan("git_publish", json!({"name": "x", "description": "d".repeat(351)})).await.err().unwrap().contains("EParse"));
    assert!(f.plan("git_publish", json!({})).await.err().unwrap().contains("EParse"));
    // A secret in the last commit.
    f.w(".env", "KEY=1\n");
    g(&f.root, &["add", "-f", ".env"]);
    g(&f.root, &["commit", "-q", "-m", "oops"]);
    let e = f.plan("git_publish", json!({"name": "x"})).await.err().unwrap();
    assert!(e.contains("EDenied") && e.contains(".env") && e.contains("look like secrets"), "{e}");
    g(&f.root, &["rm", "-q", "--cached", ".env"]);
    g(&f.root, &["commit", "-q", "-m", "fix"]);
    // Still in the history, but the last commit is clean: the plan passes (the history is the user's to rewrite).
    // Detached HEAD.
    g(&f.root, &["checkout", "-q", "--detach"]);
    assert!(f.plan("git_publish", json!({"name": "x"})).await.err().unwrap().contains("detached"));
    g(&f.root, &["checkout", "-q", "main"]);
    // A merge in progress.
    std::fs::write(f.root.join(".git/MERGE_HEAD"), g(&f.root, &["rev-parse", "HEAD"])).unwrap();
    assert!(f.plan("git_publish", json!({"name": "x"})).await.err().unwrap().contains("merge is in progress"));
    std::fs::remove_file(f.root.join(".git/MERGE_HEAD")).unwrap();
    assert!(a.created.lock().unwrap().is_empty(), "nothing was created on GitHub");
}

#[tokio::test]
async fn a_bad_token_stops_before_the_card_and_a_missing_one_before_anything() {
    need_git!();
    let (api, a) = serve().await;
    let f = fixture(&api);
    f.repo();
    *a.user_status.lock().unwrap() = 401;
    let e = f.plan("git_publish", json!({"name": "x"})).await.err().unwrap();
    assert!(e.contains("EAuth") && !e.contains(TOKEN), "{e}");
    let base: &'static str = Box::leak(f.git_base.clone().into_boxed_str());
    let env = f.env(RunKind::Interactive, None, base);
    let e = tools::prepare_call(&env, "git_publish", &json!({"name": "x"})).await.err().unwrap();
    assert_eq!(e.code, ErrorCode::EConfig);
    assert!(a.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_name_that_exists_changes_nothing_locally() {
    need_git!();
    let (api, a) = serve().await;
    let f = fixture(&api);
    f.repo();
    *a.create_status.lock().unwrap() = 422;
    let e = f.run("git_publish", json!({"name": "taken"})).await.err().unwrap();
    assert!(e.contains("EInvalidState") && e.contains("may already exist"), "{e}");
    assert_eq!(g(&f.root, &["remote"]), "", "no remote was added");
    let last = f.audit.read_all().unwrap().into_iter().last().unwrap();
    assert_eq!((last.action, last.result), (AuditAction::AgentGit, AuditResult::Error));
}

#[tokio::test]
async fn a_repository_that_changed_after_the_approval_is_not_published() {
    need_git!();
    let (api, a) = serve().await;
    let f = fixture(&api);
    f.repo();
    f.bare("late");
    let p = f.plan("git_publish", json!({"name": "late"})).await.unwrap();
    f.w("a.txt", "two\n");
    g(&f.root, &["commit", "-q", "-am", "after the card was shown"]);
    let base: &'static str = Box::leak(f.git_base.clone().into_boxed_str());
    let o = tools::execute(&f.env(RunKind::Interactive, Some(TOKEN), base), p.call).await.unwrap();
    assert!(o.is_error && o.text.contains("changed since"), "{}", o.text);
    assert!(a.created.lock().unwrap().is_empty());
    assert_eq!(g(&f.root, &["remote"]), "");
    // A call that was never planned does not run either.
    let np = tools::prepare(&f.env(RunKind::Interactive, Some(TOKEN), base), "git_publish", &json!({"name": "x"})).unwrap();
    let e = tools::execute(&f.env(RunKind::Interactive, Some(TOKEN), base), np.call).await.err().unwrap();
    assert_eq!(e.code, ErrorCode::EInvalidState);
    assert!(a.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_token_reaches_git_only_as_an_http_header_of_that_one_push_and_never_in_messages() {
    need_git!();
    let (api, a) = serve().await;
    let mut f = fixture(&api);
    f.repo();
    f.git_base = api.clone(); // the "remote" is the mock http server, which answers every git request with 401
    let e = f.run("git_publish", json!({"name": "web"})).await.err().unwrap();
    assert!(e.contains("was created on GitHub, but the push failed") && e.contains("git push -u origin main"), "{e}");
    assert!(!e.contains(TOKEN), "{e}");
    let creds = "eC1hY2Nlc3MtdG9rZW46R"; // base64 of "x-access-token:" and the start of the token
    let seen = a.git_auth.lock().unwrap().clone();
    assert!(!seen.is_empty(), "git did contact the remote");
    assert!(seen.iter().all(|h| h.starts_with("Basic ") && h.contains(&creds[..16])), "{seen:?}");
    let full = seen[0].clone();
    assert!(!e.contains(full.trim_start_matches("Basic ")), "the credentials are not in the message");
    assert!(!f.whole_audit().contains(TOKEN) && !f.whole_audit().contains(full.trim_start_matches("Basic ")));
    // The repository exists remotely and the remote is set, so the user can finish by hand.
    assert_eq!(a.created.lock().unwrap().len(), 1);
    assert!(g(&f.root, &["remote", "-v"]).contains("origin"));
    let cfg = std::fs::read_to_string(f.root.join(".git/config")).unwrap();
    assert!(!cfg.contains(TOKEN) && !cfg.contains("Authorization"));
}

#[tokio::test]
async fn hooks_of_the_repository_do_not_run_on_the_push() {
    need_git!();
    let (api, _a) = serve().await;
    let f = fixture(&api);
    f.repo();
    f.bare("hooky");
    let marker = f.root.parent().unwrap().join("pre-push-ran");
    let hook = f.root.join(".git/hooks/pre-push");
    std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    f.run("git_publish", json!({"name": "hooky"})).await.unwrap();
    assert!(!marker.exists(), "a hook ran");
}

#[tokio::test]
async fn availability_follows_the_kind_of_run_and_the_github_switch() {
    let (api, _a) = serve().await;
    let f = fixture(&api);
    let names = |kind: RunKind, s: &AppSettings| -> Vec<String> { tools::tool_schemas(kind, s).iter().map(|t| t["name"].as_str().unwrap().to_string()).filter(|n| n.starts_with("git_")).collect() };
    let on = &f.settings;
    assert_eq!(names(RunKind::Interactive, on), ["git_info", "git_commit", "git_init", "git_publish", "git_branch"]);
    let mut off = default_settings();
    off.github_mcp_enabled = false;
    assert_eq!(names(RunKind::Interactive, &off), ["git_info", "git_commit", "git_init", "git_branch"], "no GitHub switch, no publishing");
    assert_eq!(names(RunKind::Scheduled, on), ["git_info"]);
    assert_eq!(names(RunKind::Task(TaskPermission::ReadOnly), on), ["git_info"]);
    assert_eq!(names(RunKind::Task(TaskPermission::Edit), on), ["git_info", "git_commit", "git_init", "git_branch"], "a background task may init but not publish");
    assert!(!tools::session_allowable("git_init") && !tools::session_allowable("git_publish"));
    let base: &'static str = "file:///nowhere";
    let e = tools::prepare_call(&f.env(RunKind::Task(TaskPermission::EditAndRun), Some(TOKEN), base), "git_publish", &json!({"name": "x"})).await.err().unwrap();
    assert_eq!(e.code, ErrorCode::EDenied);
}
