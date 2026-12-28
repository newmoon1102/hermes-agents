//! What the app lets a CLI run do: a fake `claude` asks through the control protocol, as the real one does.
#![cfg(unix)]

mod common;

use common::{cli_env, fixed_clock, CollectSink};
use hermes_companion_lib::agent::approval::Approvals;
use hermes_companion_lib::agent::{checkpoint, AgentEvent, RunKind};
use hermes_companion_lib::tasks::model::TaskPermission;
use hermes_companion_lib::cli::{run_cli_recorded, CliEnv};
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const SID: &str = "0b1c2d3e-4f50-4a61-8b72-93a4b5c6d7e8";

struct Fx {
    tmp: tempfile::TempDir,
    out: PathBuf,
    work: PathBuf,
    home: PathBuf,
    env: CliEnv,
    settings: AppSettings,
}

/// `calls` is a list of (tool, JSON input). The fake asks the hook first; when the app answers "ask", it sends the
/// permission request, as the CLI does. Every reply is kept in `$OUT/reply.<n>.<stage>`.
fn fx(calls: &[(&str, serde_json::Value)]) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let (work, out, home) = (tmp.path().join("work"), tmp.path().join("out"), tmp.path().join("home"));
    for d in [&work, &out, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let work = std::fs::canonicalize(work).unwrap();
    let mut body = String::from("cat > /dev/null\nprintf '%s\\n' \"$@\" > \"$OUT/argv\"\n");
    for (n, (tool, input)) in calls.iter().enumerate() {
        let input: serde_json::Value = serde_json::from_str(&input.to_string().replace("$WORK", &work.display().to_string())).unwrap();
        let hook = serde_json::json!({"type":"control_request","request_id":format!("h{n}"),"request":{"subtype":"hook_callback","tool_use_id":format!("t{n}"),"input":{"tool_name":tool,"tool_input":input}}});
        let ask = serde_json::json!({"type":"control_request","request_id":format!("p{n}"),"request":{"subtype":"can_use_tool","tool_name":tool,"tool_use_id":format!("t{n}"),"input":input}});
        let file = out.join(format!("req.{n}"));
        std::fs::write(&file, format!("{hook}\n")).unwrap();
        std::fs::write(out.join(format!("ask.{n}")), format!("{ask}\n")).unwrap();
        body.push_str(&format!(
            "cat \"$OUT/req.{n}\"\nIFS= read -r a <&3\nprintf '%s' \"$a\" > \"$OUT/reply.{n}.hook\"\ncase \"$a\" in *'\"permissionDecision\":\"ask\"'*)\n  cat \"$OUT/ask.{n}\"\n  IFS= read -r b <&3\n  printf '%s' \"$b\" > \"$OUT/reply.{n}.ask\";;\nesac\n"
        ));
    }
    body.push_str("echo '{\"type\":\"result\",\"is_error\":false,\"result\":\"ok\"}'\n");
    let claude = tmp.path().join("claude");
    std::fs::write(&claude, common::claude_script(&out, &body)).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = default_settings();
    settings.backend = Backend::ClaudeCode;
    settings.cli_mode = CliMode::AcceptEdits;
    settings.shell_enabled = true;
    settings.allowed_roots = vec![work.display().to_string()];
    settings.cli_path = claude.display().to_string();
    settings.stream_idle_timeout_secs = 20;
    let env = cli_env(&home, &tmp.path().join("audit.jsonl"), fixed_clock());
    Fx { tmp, out, work, home, env, settings }
}

impl Fx {
    /// Runs the fake and answers the cards in order with `decisions`; returns the events.
    async fn run(&self, kind: RunKind, decisions: &[ApprovalDecision]) -> Vec<AgentEvent> {
        let sink = Arc::new(CollectSink::default());
        let approvals = Arc::new(Approvals::new());
        let (s2, a2, decisions) = (sink.clone(), approvals.clone(), decisions.to_vec());
        let answer = tokio::spawn(async move {
            let mut done = 0;
            while done < decisions.len() {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let ids: Vec<String> = s2.events.lock().unwrap().iter().filter_map(|e| if let AgentEvent::Approval { call_id, .. } = e { Some(call_id.clone()) } else { None }).collect();
                if let Some(id) = ids.get(done) {
                    a2.resolve(id, decisions[done]);
                    done += 1;
                }
            }
        });
        let run = run_cli_recorded(&self.env, &self.settings, kind, SID, "go", None, sink.as_ref(), &approvals);
        tokio::time::timeout(Duration::from_secs(30), run).await.expect("the run ended");
        answer.abort();
        let events = sink.events.lock().unwrap().clone();
        events
    }

    fn reply(&self, n: usize, stage: &str) -> String {
        std::fs::read_to_string(self.out.join(format!("reply.{n}.{stage}"))).unwrap_or_default()
    }

    fn asked(&self, n: usize) -> bool {
        self.out.join(format!("reply.{n}.ask")).exists()
    }

    fn audit(&self) -> String {
        std::fs::read_to_string(self.tmp.path().join("audit.jsonl")).unwrap_or_default()
    }
}

fn cards(events: &[AgentEvent]) -> Vec<(String, Option<String>)> {
    events.iter().filter_map(|e| if let AgentEvent::Approval { name, detail, .. } = e { Some((name.clone(), detail.clone())) } else { None }).collect()
}

fn j(v: serde_json::Value) -> serde_json::Value {
    v
}

#[tokio::test]
async fn reads_stay_inside_the_allowed_folders() {
    let f = fx(&[
        ("Read", j(serde_json::json!({"file_path": "$WORK/a.txt"}))),
        ("Read", j(serde_json::json!({"file_path": "/etc/hostname"}))),
        ("Grep", j(serde_json::json!({"pattern": "x"}))),
        ("Glob", j(serde_json::json!({"pattern": "../**"}))),
        ("Read", j(serde_json::json!({"file_path": "$WORK/.env"}))),
        ("WebFetch", j(serde_json::json!({"url": "https://example.com"}))),
    ]);
    std::fs::write(f.work.join("a.txt"), "x").unwrap();
    std::fs::write(f.work.join(".env"), "K=1").unwrap();
    let events = f.run(RunKind::Interactive, &[]).await;
    let allowed = |n| f.reply(n, "hook").contains("\"permissionDecision\":\"allow\"");
    assert_eq!((0..6).map(allowed).collect::<Vec<_>>(), [true, false, true, false, false, false]);
    assert!(cards(&events).is_empty());
    let denied = events.iter().filter(|e| matches!(e, AgentEvent::Tool { phase: ToolPhase::Denied, .. })).count();
    assert_eq!(denied, 4);
}

#[tokio::test]
async fn an_edit_waits_for_the_card_and_is_backed_up() {
    let f = fx(&[("Edit", j(serde_json::json!({"file_path": "$WORK/a.txt", "old_string": "one", "new_string": "two"})))]);
    std::fs::write(f.work.join("a.txt"), "one\n").unwrap();
    let events = f.run(RunKind::Interactive, &[ApprovalDecision::Once]).await;
    let (name, diff) = cards(&events)[0].clone();
    assert_eq!(name, "edit_file");
    assert!(diff.unwrap().contains("+two"));
    assert!(f.reply(0, "ask").contains("\"behavior\":\"allow\""), "{}", f.reply(0, "ask"));
    // The fake does not write the file, so the checkpoint lists no change; the saved copy is on disk.
    let dir = std::fs::read_dir(f.home.join("checkpoints").join(SID)).expect("checkpoint folder").next().unwrap().unwrap().path();
    assert_eq!(std::fs::read_to_string(dir.join("1.snap")).unwrap(), "one\n");
    assert!(checkpoint::list(&f.home, SID).is_empty());
}

#[tokio::test]
async fn a_refused_write_is_told_to_the_cli_and_audited() {
    let f = fx(&[("Write", j(serde_json::json!({"file_path": "$WORK/new.txt", "content": "hi"})))]);
    let events = f.run(RunKind::Interactive, &[ApprovalDecision::Deny]).await;
    assert!(f.reply(0, "ask").contains("\"behavior\":\"deny\""));
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Tool { phase: ToolPhase::Denied, .. })));
    assert!(f.audit().contains("agent_denied"), "{}", f.audit());
}

#[tokio::test]
async fn a_refused_call_is_reported_once_even_when_the_cli_reports_it_too() {
    let f = fx(&[("Read", j(serde_json::json!({"file_path": "/etc/hostname"})))]);
    let mut script = std::fs::read_to_string(&f.settings.cli_path).unwrap();
    let echo = "echo '{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t0\",\"content\":\"hook error\",\"is_error\":true}]}}'\necho '{\"type\":\"result\"";
    script = script.replacen("echo '{\"type\":\"result\"", echo, 1);
    std::fs::write(&f.settings.cli_path, script).unwrap();
    let events = f.run(RunKind::Interactive, &[]).await;
    let ends = events.iter().filter(|e| matches!(e, AgentEvent::Tool { call_id, phase: ToolPhase::Denied | ToolPhase::Error, .. } if call_id == "t0")).count();
    assert_eq!(ends, 1, "{events:?}");
}

#[tokio::test]
async fn a_write_outside_the_folders_gets_no_card() {
    let f = fx(&[("Write", j(serde_json::json!({"file_path": "/tmp/athena-outside.txt", "content": "hi"})))]);
    let events = f.run(RunKind::Interactive, &[]).await;
    assert!(f.reply(0, "hook").contains("\"permissionDecision\":\"deny\""));
    assert!(!f.asked(0) && cards(&events).is_empty());
}

#[tokio::test]
async fn a_command_asks_every_time() {
    let f = fx(&[("Bash", j(serde_json::json!({"command": "ls"}))), ("Bash", j(serde_json::json!({"command": "pwd"})))]);
    let events = f.run(RunKind::Interactive, &[ApprovalDecision::Session, ApprovalDecision::Once]).await;
    assert_eq!(cards(&events).iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["run_command", "run_command"]);
    assert!(f.audit().contains("command: ls"), "{}", f.audit());
    assert!(std::fs::read_to_string(f.out.join("argv")).unwrap().contains("Read,Glob,Grep,Edit,Write,Bash"));
}

#[tokio::test]
async fn allow_for_session_covers_the_next_edit() {
    let f = fx(&[
        ("Write", j(serde_json::json!({"file_path": "$WORK/a.txt", "content": "1"}))),
        ("Write", j(serde_json::json!({"file_path": "$WORK/b.txt", "content": "2"}))),
    ]);
    let events = f.run(RunKind::Interactive, &[ApprovalDecision::Session]).await;
    assert_eq!(cards(&events).len(), 1);
    assert!(f.reply(1, "ask").contains("\"behavior\":\"allow\""));
}

#[tokio::test]
async fn no_commands_with_the_shell_off_or_the_sandbox_on_and_nothing_written_when_read_only() {
    for (shell, sandbox, kind) in [(false, false, RunKind::Interactive), (true, true, RunKind::Interactive), (true, false, RunKind::Task(TaskPermission::Edit))] {
        let mut f = fx(&[("Bash", j(serde_json::json!({"command": "ls"})))]);
        f.settings.shell_enabled = shell;
        f.settings.shell_sandbox = sandbox;
        f.run(kind, &[]).await;
        assert!(f.reply(0, "hook").contains("\"permissionDecision\":\"deny\""), "{shell} {sandbox}");
    }
    let f = fx(&[("Write", j(serde_json::json!({"file_path": "$WORK/a.txt", "content": "1"})))]);
    f.run(RunKind::Scheduled, &[]).await;
    assert!(f.reply(0, "hook").contains("\"permissionDecision\":\"deny\""));
}

/// An older CLI does not know the flags: the run fails with advice and nothing was allowed.
#[tokio::test]
async fn an_old_cli_is_refused_with_advice() {
    let f = fx(&[]);
    std::fs::write(&f.settings.cli_path, "#!/bin/sh\necho \"error: unknown option '--permission-prompt-tool'\" >&2\nexit 1\n").unwrap();
    let events = f.run(RunKind::Interactive, &[]).await;
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Error(x) if x.message.contains("claude update"))), "{events:?}");
}
