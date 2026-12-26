//! Git writes the agent may ask for (`git_commit`, `git_branch`): approval card, what is committed, what is
//! refused, hooks and signing, audit. Real repositories in temporary folders; skipped without git.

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
use std::sync::Arc;

macro_rules! need_git {
    () => {
        if !Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false) {
            eprintln!("git is not installed: test skipped");
            return;
        }
    };
}

fn g(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(["-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"]).args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

struct F {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    settings: AppSettings,
    mem: MemMemoryStore,
    skills: MemSkillStore,
    audit: AuditLog,
    clock: hermes_companion_lib::util::Clock,
}

fn fixture() -> F {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("ws")).unwrap();
    std::fs::create_dir_all(tmp.path().join("agent")).unwrap();
    let root = std::fs::canonicalize(tmp.path().join("ws")).unwrap();
    let home = std::fs::canonicalize(tmp.path().join("agent")).unwrap();
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    let audit = AuditLog::new(tmp.path().join("audit").join("audit.jsonl"));
    F { _tmp: tmp, root, home, settings, mem: MemMemoryStore::default(), skills: MemSkillStore::default(), audit, clock: Arc::new(chrono::Local::now) }
}

impl F {
    fn w(&self, rel: &str, s: &str) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn r(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }

    /// A repository with one commit (`a.txt`, `b.txt`, `src/c.rs`) and its own author identity.
    fn repo(&self) {
        g(&self.root, &["init", "-q"]);
        g(&self.root, &["config", "user.name", "Tester"]);
        g(&self.root, &["config", "user.email", "t@example.invalid"]);
        self.w("a.txt", "one\n");
        self.w("b.txt", "bee\n");
        self.w("src/c.rs", "fn c() {}\n");
        g(&self.root, &["add", "."]);
        g(&self.root, &["commit", "-q", "-m", "first commit"]);
    }

    fn env(&self, kind: RunKind) -> ToolEnv<'_> {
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
            github_key: None,
            github_bases: None,
            proposals: &NoProposals,
            anthropic: None,
        }
    }

    /// What the user would see: the approval, or the refusal.
    async fn plan(&self, name: &str, input: Value) -> Result<tools::Prepared, String> {
        tools::prepare_call(&self.env(RunKind::Interactive), name, &input).await.map_err(|e| format!("{:?}: {}", e.code, e.message))
    }

    /// Plan, then run as if approved. Ok((text, is_error)) or the refusal.
    async fn run(&self, name: &str, input: Value) -> Result<(String, bool), String> {
        let p = self.plan(name, input).await?;
        assert!(p.approval.is_some(), "{name} always asks");
        let o = tools::execute(&self.env(RunKind::Interactive), p.call).await.map_err(|e| format!("{:?}: {}", e.code, e.message))?;
        Ok((o.text, o.is_error))
    }

    fn audit_texts(&self) -> Vec<(String, String)> {
        self.audit.read_all().unwrap().into_iter().filter(|e| e.action == AuditAction::AgentGit).map(|e| (e.reason.unwrap_or_default(), e.message.unwrap_or_default())).collect()
    }
}

fn card(p: &tools::Prepared) -> String {
    let a = p.approval.as_ref().unwrap();
    format!("{}\n{}", a.summary, a.detail.clone().unwrap_or_default())
}

#[tokio::test]
async fn a_commit_shows_every_change_and_commits_only_the_named_files() {
    need_git!();
    let f = fixture();
    f.repo();
    f.w("a.txt", "one\ntwo\n"); // modified, named
    f.w("new.txt", "brand new\n"); // untracked, named
    std::fs::remove_file(f.root.join("src/c.rs")).unwrap(); // deleted, named
    f.w("b.txt", "bee changed\n"); // modified, NOT named
    f.w("other.txt", "stays untracked\n");
    let input = json!({"files": ["a.txt", "new.txt", "src/c.rs"], "message": "Update a, add new, drop c\n\nLonger text."});

    let p = f.plan("git_commit", input.clone()).await.unwrap();
    let c = card(&p);
    for want in ["branch: main", "files (3):", "Update a, add new, drop c", "Longer text.", "+two", "+brand new", "-fn c() {}", "Hooks are skipped", "not signed", "nothing is pushed"] {
        assert!(c.contains(want), "{want} missing from the card:\n{c}");
    }
    assert!(!c.contains("bee changed") && !c.contains("stays untracked"), "files that are not named are not on the card");
    assert!(f.audit_texts().is_empty(), "planning writes nothing");
    assert_eq!(g(&f.root, &["rev-list", "--count", "HEAD"]), "1", "planning commits nothing");
    assert_eq!(g(&f.root, &["diff", "--cached", "--name-only"]), "", "planning stages nothing");

    let (text, err) = f.run("git_commit", input).await.unwrap();
    assert!(!err && text.starts_with("committed ") && text.contains("on main") && text.contains("3 file(s)"), "{text}");
    assert_eq!(g(&f.root, &["rev-list", "--count", "HEAD"]), "2");
    assert_eq!(g(&f.root, &["log", "-1", "--format=%B"]), "Update a, add new, drop c\n\nLonger text.");
    assert_eq!(g(&f.root, &["log", "-1", "--format=%an <%ae>"]), "Tester <t@example.invalid>", "the configured identity, not an invented one");
    let mut files: Vec<String> = g(&f.root, &["show", "--name-status", "--format=", "HEAD"]).lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    files.sort();
    assert_eq!(files, ["A new.txt", "D src/c.rs", "M a.txt"]);
    // The rest of the work is untouched.
    assert_eq!(g(&f.root, &["status", "--porcelain"]).lines().map(str::to_string).collect::<Vec<_>>(), ["M b.txt", "?? other.txt"]);
    assert_eq!(f.r("b.txt"), "bee changed\n");

    let log = f.audit_texts();
    assert_eq!(log.len(), 2, "intent, then result: {log:?}");
    assert!(log[0].0.starts_with("git_commit 3 file(s)") && log[0].1.starts_with("intent"));
    assert!(log[1].1.starts_with("committed ") && log[1].1.contains("Update a, add new, drop c"));
    assert!(!log.iter().any(|(r, m)| r.contains("Longer text") || m.contains("Longer text") || m.contains("brand new")), "the audit holds the subject, not the content");
}

#[tokio::test]
async fn other_staged_changes_stay_staged_and_out_of_the_commit() {
    need_git!();
    let f = fixture();
    f.repo();
    f.w("b.txt", "staged by the user\n");
    g(&f.root, &["add", "b.txt"]);
    f.w("a.txt", "changed\n");
    f.run("git_commit", json!({"files": ["a.txt"], "message": "only a"})).await.unwrap();
    assert_eq!(g(&f.root, &["show", "--name-only", "--format=", "HEAD"]), "a.txt");
    assert_eq!(g(&f.root, &["diff", "--cached", "--name-only"]), "b.txt", "still staged for the user");
}

#[tokio::test]
async fn hooks_and_signing_settings_of_the_repository_do_not_run() {
    need_git!();
    let f = fixture();
    f.repo();
    let marker = f.root.parent().unwrap().join("hook-ran");
    for hook in ["pre-commit", "commit-msg", "post-commit", "post-checkout", "prepare-commit-msg"] {
        let path = f.root.join(".git/hooks").join(hook);
        std::fs::write(&path, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    // Signing is demanded by the repository's configuration, with a program that would fail (and leave a mark).
    g(&f.root, &["config", "commit.gpgsign", "true"]);
    g(&f.root, &["config", "gpg.program", &format!("touch {}", marker.display())]);
    f.w("a.txt", "changed\n");
    f.run("git_commit", json!({"files": ["a.txt"], "message": "m"})).await.unwrap();
    f.run("git_branch", json!({"name": "topic"})).await.unwrap();
    assert!(!marker.exists(), "a hook or the signing program ran");
    assert_eq!(g(&f.root, &["rev-list", "--count", "HEAD"]), "2");
    assert_eq!(g(&f.root, &["log", "-1", "--format=%G?"]), "N", "not signed");
}

#[tokio::test]
async fn files_that_changed_after_the_approval_are_not_committed() {
    need_git!();
    let f = fixture();
    f.repo();
    f.w("a.txt", "approved text\n");
    let p = f.plan("git_commit", json!({"files": ["a.txt"], "message": "m"})).await.unwrap();
    f.w("a.txt", "something else, written after the card was shown\n");
    let o = tools::execute(&f.env(RunKind::Interactive), p.call).await.unwrap();
    assert!(o.is_error && o.text.contains("changed since"), "{}", o.text);
    assert_eq!(g(&f.root, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(g(&f.root, &["diff", "--cached", "--name-only"]), "", "nothing was staged either");
    let last = f.audit.read_all().unwrap().into_iter().last().unwrap();
    assert_eq!((last.action, last.result), (AuditAction::AgentGit, AuditResult::Error));
}

#[tokio::test]
async fn a_call_that_was_not_planned_never_commits() {
    need_git!();
    let f = fixture();
    f.repo();
    f.w("a.txt", "changed\n");
    // The synchronous `prepare` has no plan, so its call carries no fingerprint and refuses to run.
    let p = tools::prepare(&f.env(RunKind::Interactive), "git_commit", &json!({"files": ["a.txt"], "message": "m"})).unwrap();
    let o = tools::execute(&f.env(RunKind::Interactive), p.call).await.unwrap();
    assert!(o.is_error);
    assert_eq!(g(&f.root, &["rev-list", "--count", "HEAD"]), "1");
}

#[tokio::test]
async fn what_cannot_be_committed_is_refused_before_a_card_is_shown() {
    need_git!();
    let f = fixture();
    f.repo();
    f.w("a.txt", "changed\n");
    f.w(".env", "KEY=1\n");
    f.w("keys/id_rsa", "x\n");
    f.w("big.txt", &"x".repeat(25_000));
    let many: Vec<String> = (0..51).map(|i| format!("f{i}.txt")).collect();
    let cases: Vec<(Value, &str)> = vec![
        (json!({"files": [".env"], "message": "m"}), "EPathDenied"),
        (json!({"files": ["keys/id_rsa"], "message": "m"}), "EPathDenied"),
        (json!({"files": [".git/config"], "message": "m"}), "EPathDenied"),
        (json!({"files": ["../x"], "message": "m"}), "EParse"),
        (json!({"files": ["/etc/passwd"], "message": "m"}), "EParse"),
        (json!({"files": ["src"], "message": "m"}), "EParse"),
        (json!({"files": ["."], "message": "m"}), "EParse"),
        (json!({"files": [], "message": "m"}), "EParse"),
        (json!({"files": many, "message": "m"}), "EParse"),
        (json!({"files": ["a.txt"], "message": "   "}), "EParse"),
        (json!({"files": ["a.txt"], "message": "x".repeat(2001)}), "EParse"),
        (json!({"files": ["a.txt"]}), "EParse"),
        (json!({"message": "m"}), "EParse"),
        (json!({"files": [5], "message": "m"}), "EParse"),
        (json!({"files": ["b.txt"], "message": "m"}), "EInvalidState"), // nothing to commit
        (json!({"files": ["big.txt"], "message": "m"}), "ELimit"), // too large to read before approving
        (json!({"files": ["a.txt"], "message": "m", "path": "/"}), "EPathDenied"),
    ];
    for (input, want) in cases {
        let e = f.plan("git_commit", input.clone()).await.err().unwrap_or_else(|| panic!("{input} should be refused"));
        assert!(e.contains(want), "{input}: {e}");
    }
    assert_eq!(g(&f.root, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(g(&f.root, &["diff", "--cached", "--name-only"]), "");
}

#[tokio::test]
async fn detached_head_and_half_done_operations_are_refused() {
    need_git!();
    let f = fixture();
    f.repo();
    f.w("a.txt", "changed\n");
    std::fs::write(f.root.join(".git/MERGE_HEAD"), g(&f.root, &["rev-parse", "HEAD"])).unwrap();
    let busy = f.plan("git_commit", json!({"files": ["a.txt"], "message": "m"})).await.err().unwrap();
    assert!(busy.contains("EInvalidState") && busy.contains("merge is in progress"), "{busy}");
    assert!(f.plan("git_branch", json!({"name": "x"})).await.err().unwrap().contains("merge is in progress"));
    std::fs::remove_file(f.root.join(".git/MERGE_HEAD")).unwrap();
    g(&f.root, &["checkout", "-q", "--detach"]);
    let det = f.plan("git_commit", json!({"files": ["a.txt"], "message": "m"})).await.err().unwrap();
    assert!(det.contains("detached"), "{det}");
    // ...and from a detached HEAD a branch can be made, which is the way out.
    let (t, _) = f.run("git_branch", json!({"name": "rescue"})).await.unwrap();
    assert!(t.contains("created branch rescue"));
    assert_eq!(g(&f.root, &["symbolic-ref", "--short", "HEAD"]), "rescue");
    f.run("git_commit", json!({"files": ["a.txt"], "message": "now on a branch"})).await.unwrap();
}

#[tokio::test]
async fn a_repository_with_its_own_filters_is_not_committed_to() {
    need_git!();
    let f = fixture();
    f.repo();
    let marker = f.root.parent().unwrap().join("filter-ran");
    g(&f.root, &["config", "filter.evil.clean", &format!("touch {}; cat", marker.display())]);
    f.w(".gitattributes", "*.txt filter=evil\n");
    f.w("a.txt", "changed\n");
    let e = f.plan("git_commit", json!({"files": ["a.txt"], "message": "m"})).await.err().unwrap();
    assert!(e.contains("EDenied") && e.contains("filters"), "{e}");
    assert!(!marker.exists(), "the filter program ran");
}

#[tokio::test]
async fn a_missing_identity_is_reported_not_invented() {
    need_git!();
    let f = fixture();
    f.repo();
    g(&f.root, &["config", "user.name", ""]);
    g(&f.root, &["config", "user.email", ""]);
    f.w("a.txt", "changed\n");
    let e = f.run("git_commit", json!({"files": ["a.txt"], "message": "m"})).await.err().unwrap();
    assert!(e.contains("user.name") && e.contains("never invents"), "{e}");
    assert_eq!(g(&f.root, &["rev-list", "--count", "HEAD"]), "1");
    let last = f.audit.read_all().unwrap().into_iter().last().unwrap();
    assert_eq!(last.result, AuditResult::Error);
}

#[tokio::test]
async fn the_first_commit_of_a_new_repository_works() {
    need_git!();
    let f = fixture();
    g(&f.root, &["init", "-q"]);
    g(&f.root, &["config", "user.name", "Tester"]);
    g(&f.root, &["config", "user.email", "t@example.invalid"]);
    f.w("readme.md", "hello\n");
    let p = f.plan("git_commit", json!({"files": ["readme.md"], "message": "initial"})).await.unwrap();
    assert!(card(&p).contains("no commits yet") && card(&p).contains("+hello"));
    let o = tools::execute(&f.env(RunKind::Interactive), p.call).await.unwrap();
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(g(&f.root, &["log", "--format=%s"]), "initial");
}

#[tokio::test]
async fn a_new_branch_changes_no_file_and_asks_first() {
    need_git!();
    let f = fixture();
    f.repo();
    f.w("a.txt", "work in progress\n");
    let p = f.plan("git_branch", json!({"name": "feature/x"})).await.unwrap();
    let c = card(&p);
    assert!(c.contains("new branch: feature/x") && c.contains("branch main") && c.contains("then switches to it") && c.contains("No file changes"), "{c}");
    assert_eq!(g(&f.root, &["branch", "--list", "feature/x"]), "", "planning creates nothing");
    let o = tools::execute(&f.env(RunKind::Interactive), p.call).await.unwrap();
    assert!(!o.is_error && o.text == "created branch feature/x and switched to it", "{}", o.text);
    assert_eq!(g(&f.root, &["symbolic-ref", "--short", "HEAD"]), "feature/x");
    assert_eq!(f.r("a.txt"), "work in progress\n", "the work in progress is untouched");
    // Without switching: the branch exists and HEAD stays.
    let (t, _) = f.run("git_branch", json!({"name": "later", "switch": false})).await.unwrap();
    assert_eq!(t, "created branch later");
    assert_eq!(g(&f.root, &["symbolic-ref", "--short", "HEAD"]), "feature/x");
    assert!(!g(&f.root, &["branch", "--list", "later"]).is_empty());
    let log = f.audit_texts();
    assert_eq!(log.len(), 4);
    assert!(log[0].0.starts_with("git_branch feature/x"));
}

#[tokio::test]
async fn bad_branch_names_and_states_are_refused() {
    need_git!();
    let f = fixture();
    let fresh = f.plan("git_branch", json!({"name": "x"})).await.err().unwrap();
    assert!(fresh.contains("not inside a git repository"), "{fresh}");
    g(&f.root, &["init", "-q"]);
    let none = f.plan("git_branch", json!({"name": "x"})).await.err().unwrap();
    assert!(none.contains("no commits yet"), "{none}");
    f.repo();
    for bad in ["", "  ", "-x", "--force", "a..b", "with space", "end.lock", "a~b", "x\ny", "/lead", "HEAD", &"n".repeat(101)] {
        let e = f.plan("git_branch", json!({"name": bad})).await.err().unwrap_or_else(|| panic!("{bad:?} should be refused"));
        assert!(e.contains("EParse"), "{bad:?}: {e}");
    }
    let e = f.plan("git_branch", json!({"name": "main"})).await.err().unwrap();
    assert!(e.contains("already exists"), "{e}");
    assert!(f.plan("git_branch", json!({})).await.err().unwrap().contains("EParse"));
}

#[tokio::test]
async fn availability_follows_the_kind_of_run_and_the_task_permission() {
    let s = default_settings();
    let offered = |kind: RunKind| -> Vec<String> { tools::tool_schemas(kind, &s).iter().map(|t| t["name"].as_str().unwrap().to_string()).filter(|n| n.starts_with("git_")).collect() };
    assert_eq!(offered(RunKind::Interactive), ["git_info", "git_commit", "git_init", "git_branch"]);
    assert_eq!(offered(RunKind::Scheduled), ["git_info"], "a scheduled run has nobody to approve");
    assert_eq!(offered(RunKind::Task(TaskPermission::ReadOnly)), ["git_info"]);
    assert_eq!(offered(RunKind::Task(TaskPermission::Edit)), ["git_info", "git_commit", "git_init", "git_branch"]);
    assert_eq!(offered(RunKind::Task(TaskPermission::EditAndRun)), ["git_info", "git_commit", "git_init", "git_branch"]);
    for kind in [RunKind::Scheduled, RunKind::Task(TaskPermission::ReadOnly)] {
        let f = fixture();
        let e = tools::prepare_call(&f.env(kind), "git_commit", &json!({"files": ["a"], "message": "m"})).await.err().unwrap();
        assert_eq!(e.code, ErrorCode::EDenied, "{kind:?}");
    }
    // The card of a git write never offers "allow for this session".
    assert!(!tools::session_allowable("git_commit") && !tools::session_allowable("git_branch") && tools::session_allowable("edit_file"));
}

#[tokio::test]
async fn the_folder_must_be_a_working_folder_and_not_the_apps_own() {
    need_git!();
    let f = fixture();
    f.repo();
    f.w("a.txt", "changed\n");
    let outside = tempfile::tempdir().unwrap();
    g(outside.path(), &["init", "-q"]);
    let e = f.plan("git_commit", json!({"files": ["a.txt"], "message": "m", "path": outside.path().to_string_lossy()})).await.err().unwrap();
    assert!(e.contains("EPathDenied"), "{e}");
    // The agent's own folder is never a place to commit from.
    let e = f.plan("git_branch", json!({"name": "x", "path": f.home.to_string_lossy()})).await.err().unwrap();
    assert!(e.contains("EPathDenied"), "{e}");
}
