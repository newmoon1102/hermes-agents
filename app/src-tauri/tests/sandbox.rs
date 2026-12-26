//! `run_command` in the container sandbox, against a fake `docker` script (no real engine is used).
//! PATH of this test process holds only the fake and a few linked tools, so `podman` is always missing
//! while a wrong fallback to the host `sh` would work and be noticed.
#![cfg(unix)]

use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSkillStore};
use hermes_companion_lib::agent::tools::{self, ToolEnv};
use hermes_companion_lib::agent::{NoProposals, RunKind};
use hermes_companion_lib::audit::AuditLog;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::tasks::TaskPermission;
use serde_json::json;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Logs arguments and environment per container name. The "container" is a separate session, so (as with
/// a real engine) killing the client does not stop it: only `kill <name>` does.
const FAKE: &str = r#"#!/bin/sh
dir=${0%/*}
if [ "$1" = run ]; then
  name=$4
  printf '%s\n' "$@" > "$dir/$name.args"
  env > "$dir/$name.env"
  while [ $# -gt 0 ]; do
    case "$1" in
      --mount) src=${2#type=bind,source=}; src=${src%,target=/work}; shift 2;;
      -w) wd=${2#/work}; image=$3; command=$6; break;;
      *) shift;;
    esac
  done
  case "$image" in
    down) echo "docker: Cannot connect to https://user:hunter2@host sk-ant-LEAK" >&2; echo more >&2; exit 125;;
    nosh) echo 'docker: Error response from daemon: exec: "sh": executable file not found in $PATH' >&2; exit 127;;
  esac
  cd "$src$wd" || exit 125
  env -i PATH="$PATH" setsid sh -c "$command" &
  echo $! > "$dir/$name.pid"
  wait $!
  exit $?
fi
for name; do :; done
echo "$*" >> "$dir/$name.calls"
if [ "$1" = kill ]; then kill -KILL "-$(cat "$dir/$name.pid")"; fi
"#;

/// Install the fake engine once and make it the whole PATH.
fn engine_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fake-engine");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for tool in ["sh", "env", "cat", "sleep", "setsid", "kill", "head", "tr"] {
            let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists()).unwrap_or_else(|| panic!("{tool} is needed"));
            symlink(real, dir.join(tool)).unwrap();
        }
        let docker = dir.join("docker");
        std::fs::write(&docker, FAKE).unwrap();
        std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", &dir);
        std::env::set_var("ANTHROPIC_API_KEY", "sk-ant-LEAK");
        std::env::set_var("SANDBOX_TEST_TOKEN", "leak-token");
        std::env::set_var("SANDBOX_TEST_PLAIN", "leak-plain");
        dir
    })
}

struct T {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    settings: AppSettings,
    audit: AuditLog,
}

fn fix(image: &str) -> T {
    engine_dir();
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap().join("ws");
    std::fs::create_dir_all(root.join("sub/dir")).unwrap();
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    settings.shell_sandbox = true;
    settings.sandbox_image = image.into();
    let audit = AuditLog::new(tmp.path().join("audit/audit.jsonl"));
    T { _tmp: tmp, root, settings, audit }
}

struct Ran {
    card: String,
    result: Result<(String, bool), (ErrorCode, String)>,
}

impl T {
    /// prepare + execute, as after an approval.
    async fn call(&self, kind: RunKind, input: serde_json::Value) -> Ran {
        let (memory, skills) = (MemMemoryStore::default(), MemSkillStore::default());
        let clock: hermes_companion_lib::util::Clock = Arc::new(chrono::Local::now);
        let home = self.root.parent().unwrap().join("agent");
        let env = ToolEnv {
            settings: &self.settings,
            agent_home: &home,
            kind,
            memory: &memory,
            skills: &skills,
            clock: &clock,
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
        };
        let p = match tools::prepare(&env, "run_command", &input) {
            Ok(p) => p,
            Err(e) => return Ran { card: String::new(), result: Err((e.code, e.message)) },
        };
        let card = p.approval.expect("run_command always needs approval").detail.unwrap();
        let result = tools::execute(&env, p.call).await.map(|o| (o.text, o.is_error)).map_err(|e| (e.code, e.message));
        Ran { card, result }
    }

    async fn sh(&self, command: &str) -> Ran {
        self.call(RunKind::Interactive, json!({ "command": command })).await
    }

    /// Name of the only container started for this workspace.
    fn container(&self) -> Option<String> {
        let mount = format!("type=bind,source={},target=/work", self.root.display());
        let mut names: Vec<String> = std::fs::read_dir(engine_dir())
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_suffix(".args").map(str::to_string))
            .filter(|n| log(n, "args").lines().any(|l| l == mount))
            .collect();
        assert!(names.len() <= 1, "{names:?}");
        names.pop()
    }
}

fn log(name: &str, kind: &str) -> String {
    std::fs::read_to_string(engine_dir().join(format!("{name}.{kind}"))).unwrap_or_default()
}

fn alive(pid: &str) -> bool {
    // A killed process may stay as a zombie until it is reaped.
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.rsplit(") ").next().unwrap_or("").starts_with('Z'))
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out: {what}");
}

#[tokio::test]
async fn output_exit_code_header_card_and_audit() {
    let t = fix("img:1");
    let r = t.call(RunKind::Interactive, json!({"command": "echo out; echo err >&2; echo x > made; exit 3", "cwd": "sub/dir"})).await;
    let (text, is_error) = r.result.unwrap();
    assert_eq!(text, "exit code: 3\nsandbox: docker img:1, network off, memory 1024 MB\n--- stdout ---\nout\n\n--- stderr ---\nerr\n");
    assert!(is_error && t.root.join("sub/dir/made").exists());
    let first = format!("sandbox: docker img:1; network off; memory 1024 MB; mounts {} as /work\ncwd: ", t.root.display());
    assert!(r.card.starts_with(&first), "{}", r.card);
    let args = log(&t.container().unwrap(), "args");
    assert!(args.contains("\n--network\nnone\n") && args.contains("\n-w\n/work/sub/dir\nimg:1\nsh\n-c\n"), "{args}");
    let audit = t.audit.read_all().unwrap();
    assert!(audit.len() == 2 && audit.iter().all(|e| e.reason.as_deref().unwrap().starts_with("sandbox: docker img:1")));
}

#[tokio::test]
async fn a_task_that_may_run_commands_uses_the_sandbox_too() {
    let mut t = fix("img");
    t.settings.sandbox_network = true;
    let r = t.call(RunKind::Task(TaskPermission::EditAndRun), json!({"command": "echo hi"})).await;
    assert!(r.card.starts_with("sandbox: docker img; network on; "), "{}", r.card);
    let (text, is_error) = r.result.unwrap();
    assert!(!is_error && text.starts_with("exit code: 0\nsandbox: docker img, network on") && text.contains("hi"), "{text}");
    assert!(!log(&t.container().unwrap(), "args").contains("--network"));
}

#[tokio::test]
async fn an_unknown_program_in_the_container_is_an_ordinary_result() {
    let (text, is_error) = fix("img").sh("no-such-program").await.result.unwrap();
    assert!(is_error && text.starts_with("exit code: 127\n"), "{text}");
}

#[tokio::test]
async fn output_is_capped() {
    let (text, _) = fix("img").sh("head -c 300000 /dev/zero | tr '\\0' a").await.result.unwrap();
    assert!(text.ends_with("...[truncated]") && text.chars().count() < 20_100);
}

#[tokio::test]
async fn timeout_kills_and_removes_the_container() {
    let t = fix("img");
    let r = t.call(RunKind::Interactive, json!({"command": "echo partial; sleep 31; echo x > late", "timeout_secs": 2})).await;
    let (text, is_error) = r.result.unwrap();
    assert!(is_error && text.starts_with("timed out after 2s and was killed\nsandbox: ") && text.contains("partial"), "{text}");
    let name = t.container().unwrap();
    assert_eq!(log(&name, "calls"), format!("kill {name}\nrm -f {name}\n"));
    let pid = log(&name, "pid").trim().to_string();
    until("the container to die", || !alive(&pid)).await;
}

#[tokio::test]
async fn stopping_the_run_kills_and_removes_the_container() {
    let t = Arc::new(fix("img"));
    let t2 = t.clone();
    let task = tokio::spawn(async move { t2.sh("echo x > started; sleep 31").await.card });
    until("the command to start", || t.root.join("started").exists() && !log(&t.container().unwrap(), "pid").is_empty()).await;
    let name = t.container().unwrap();
    let pid = log(&name, "pid").trim().to_string();
    assert!(alive(&pid));
    task.abort();
    let _ = task.await;
    until("kill and rm", || log(&name, "calls") == format!("kill {name}\nrm -f {name}\n")).await;
    until("the container to die", || !alive(&pid)).await;
}

#[tokio::test]
async fn no_engine_or_a_failing_engine_never_runs_the_command_on_the_host() {
    let mut missing = fix("img");
    missing.settings.sandbox_engine = "podman".into();
    for (t, why) in [(missing, "could not start podman"), (fix("down"), "docker: Cannot connect"), (fix("nosh"), "docker: Error response")] {
        let (code, msg) = t.sh("echo x > marker").await.result.unwrap_err();
        assert_eq!(code, ErrorCode::EShell);
        assert!(msg.starts_with(&format!("sandbox unavailable: {why}")), "{msg}");
        assert!(!msg.contains("hunter2") && !msg.contains("sk-ant") && !msg.contains("more"), "{msg}");
        assert!(!t.root.join("marker").exists(), "the command ran on the host: {msg}");
        assert_eq!(t.audit.read_all().unwrap().last().unwrap().result, AuditResult::Error);
    }
}

#[tokio::test]
async fn bad_sandbox_settings_or_paths_are_refused_before_approval() {
    let mut t = fix("--privileged");
    let r = t.sh("echo x > marker").await;
    assert!(r.card.is_empty() && r.result.unwrap_err().1.starts_with("sandbox unavailable: sandboxImage"));
    t.settings.sandbox_image = "img".into();
    let comma = t.root.join("a,readonly=false");
    std::fs::create_dir(&comma).unwrap();
    t.settings.allowed_roots = vec![comma.to_string_lossy().to_string()];
    let r = t.sh("echo x > marker").await;
    assert!(r.card.is_empty() && r.result.unwrap_err().1.contains("comma"));
    assert!(!comma.join("marker").exists() && !t.root.join("marker").exists() && t.container().is_none());
}

#[tokio::test]
async fn host_environment_does_not_reach_the_engine() {
    let t = fix("img");
    let (text, _) = t.sh("env").await.result.unwrap();
    let name = t.container().unwrap();
    let env = log(&name, "env");
    assert!(env.contains("PATH="), "{env}");
    // PWD, OLDPWD, SHLVL and _ are set by the fake's own shell.
    let allowed = ["PATH", "SYSTEMROOT", "TEMP", "TMP", "HOME", "USERPROFILE", "LANG", "PWD", "OLDPWD", "SHLVL", "_"];
    for line in env.lines() {
        assert!(allowed.contains(&line.split('=').next().unwrap()), "{line}");
    }
    let args = log(&name, "args");
    for leak in ["sk-ant-LEAK", "leak-token", "leak-plain"] {
        assert!(!env.contains(leak) && !args.contains(leak) && !text.contains(leak), "{leak}");
    }
    assert!(!args.lines().any(|a| a == "-e" || a.starts_with("--env")));
}

#[tokio::test]
async fn sandbox_off_uses_the_host_shell_as_before() {
    let mut t = fix("img");
    t.settings.shell_sandbox = false;
    let r = t.sh("echo hi").await;
    assert!(r.card.starts_with("cwd: "), "{}", r.card);
    assert_eq!(r.result.unwrap(), ("exit code: 0\n--- stdout ---\nhi\n\n--- stderr ---\n".to_string(), false));
    assert!(t.container().is_none());
}
