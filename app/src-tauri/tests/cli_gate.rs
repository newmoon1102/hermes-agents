//! What the app lets a CLI run do: a fake `claude` asks through the control protocol, as the real one does.
#![cfg(unix)]

mod common;

use common::{cli_env, fixed_clock, CollectSink};
use hermes_companion_lib::agent::approval::Approvals;
use hermes_companion_lib::agent::{checkpoint, AgentEvent, MemoryStore, RunKind, SessionStore};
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
    let mut body = String::from("cat > \"$OUT/stdin\"\nprintf '%s\\n' \"$@\" > \"$OUT/argv\"\nprintf '%s' \"$msg\" > \"$OUT/msg\"\n");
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
        if tool.starts_with("mcp__athena__") {
            // The CLI calls the tool; the fake does so even after a refusal, as a faulty one could.
            let call = serde_json::json!({"type":"control_request","request_id":format!("m{n}"),"request":{"subtype":"mcp_message","server_name":"athena","message":{"jsonrpc":"2.0","id":n,"method":"tools/call","params":{"name":tool.trim_start_matches("mcp__athena__"),"arguments":input,"_meta":{"claudecode/toolUseId":format!("t{n}")}}}}});
            std::fs::write(out.join(format!("mcp.{n}")), format!("{call}\n")).unwrap();
            body.push_str(&format!("cat \"$OUT/mcp.{n}\"\nIFS= read -r c <&3\nprintf '%s' \"$c\" > \"$OUT/reply.{n}.mcp\"\n"));
        }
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
        ("NotebookEdit", j(serde_json::json!({"notebook_path": "a.ipynb"}))),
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

/// The tools/list answer, asked the way the CLI does.
async fn listed(mode: CliMode) -> String {
    let mut f = fx(&[]);
    f.settings.cli_mode = mode;
    let script = std::fs::read_to_string(&f.settings.cli_path).unwrap();
    let ask = r#"echo '{"type":"control_request","request_id":"l","request":{"subtype":"mcp_message","server_name":"athena","message":{"jsonrpc":"2.0","id":1,"method":"tools/list"}}}'
IFS= read -r c <&3
printf '%s' "$c" > "$OUT/list"
"#;
    std::fs::write(&f.settings.cli_path, script.replace("echo '{\"type\":\"result\"", &format!("{ask}echo '{{\"type\":\"result\""))).unwrap();
    f.run(RunKind::Interactive, &[]).await;
    std::fs::read_to_string(f.out.join("list")).unwrap()
}

#[tokio::test]
async fn the_app_tools_are_listed_and_file_changes_only_when_editing() {
    let edit = listed(CliMode::AcceptEdits).await;
    for name in ["memory_suggest", "chat_search", "doc_read", "doc_edit", "sheet_edit", "pptx_edit", "skill_view", "ask_user", "assign_task", "todo_write"] {
        assert!(edit.contains(&format!("\"name\":\"{name}\"")), "{name}: {edit}");
    }
    for name in ["read_file", "write_file", "run_command", "web_fetch", "run_agents", "git_commit"] {
        assert!(!edit.contains(&format!("\"name\":\"{name}\"")), "{name}");
    }
    let read = listed(CliMode::ReadOnly).await;
    assert!(read.contains("\"name\":\"doc_read\"") && !read.contains("\"name\":\"doc_edit\""), "{read}");
}

#[tokio::test]
async fn an_app_tool_runs_only_after_its_card_is_allowed() {
    let note = serde_json::json!({"target": "memory", "text": "tra loi bang tieng Viet"});
    let f = fx(&[("mcp__athena__memory_add", note.clone())]);
    let events = f.run(RunKind::Interactive, &[ApprovalDecision::Deny]).await;
    assert_eq!(cards(&events)[0].0, "memory_add");
    assert!(f.reply(0, "mcp").contains("did not approve"), "{}", f.reply(0, "mcp"));
    assert!(f.env.memory.notes().unwrap().is_empty());

    let f = fx(&[("mcp__athena__memory_add", note)]);
    let events = f.run(RunKind::Interactive, &[ApprovalDecision::Once]).await;
    assert!(f.reply(0, "mcp").contains("\"isError\":false"), "{}", f.reply(0, "mcp"));
    assert_eq!(f.env.memory.notes().unwrap().len(), 1);
    // The person sees the app's own name, not the protocol's.
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Tool { name, phase: ToolPhase::Running, .. } if name == "memory_add")), "{events:?}");
}

#[tokio::test]
async fn todo_list_and_a_question_work_without_cards() {
    let f = fx(&[
        ("mcp__athena__todo_write", serde_json::json!({"todos": [{"content": "doc bao cao", "status": "in_progress"}]})),
        ("mcp__athena__ask_user", serde_json::json!({"question": "Thang nao?"})),
    ]);
    let sink = Arc::new(CollectSink::default());
    let approvals = Arc::new(Approvals::new());
    let (s2, a2) = (sink.clone(), approvals.clone());
    let answer = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let id = s2.events.lock().unwrap().iter().find_map(|e| if let AgentEvent::Question { call_id, .. } = e { Some(call_id.clone()) } else { None });
            if let Some(id) = id {
                if a2.answers.answer(&id, "thang 3") {
                    break;
                }
            }
        }
    });
    let run = run_cli_recorded(&f.env, &f.settings, RunKind::Interactive, SID, "go", None, sink.as_ref(), &approvals);
    tokio::time::timeout(Duration::from_secs(30), run).await.expect("the run ended");
    answer.abort();
    assert!(f.reply(1, "mcp").contains("User answered: thang 3"), "{}", f.reply(1, "mcp"));
    assert!(cards(&sink.events.lock().unwrap()).is_empty());
    assert_eq!(f.env.sessions.load_todos(SID).unwrap().len(), 1);
}

#[tokio::test]
async fn a_word_file_is_changed_after_the_card_and_saved_for_rewind() {
    use std::io::Write as _;
    let f = fx(&[("mcp__athena__doc_edit", serde_json::json!({"path": "a.docx", "edits": [{"old": "cu", "new": "moi"}]}))]);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(br#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>ban cu</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
    std::fs::write(f.work.join("a.docx"), zip.finish().unwrap().into_inner()).unwrap();
    let before = std::fs::read(f.work.join("a.docx")).unwrap();
    let events = f.run(RunKind::Interactive, &[ApprovalDecision::Once]).await;
    assert_eq!(cards(&events)[0].0, "doc_edit");
    assert!(f.reply(0, "mcp").contains("\"isError\":false"), "{}", f.reply(0, "mcp"));
    assert_ne!(std::fs::read(f.work.join("a.docx")).unwrap(), before);
    assert_eq!(checkpoint::list(&f.home, SID).len(), 1);
}

#[tokio::test]
async fn a_picked_skill_goes_to_the_cli_but_not_into_the_saved_chat() {
    use hermes_companion_lib::agent::SkillStore;
    let f = fx(&[]);
    f.env.skills.save("review", "checks a report", "BUOC-RIENG: doc so lieu truoc").unwrap();
    let sink = CollectSink::default();
    hermes_companion_lib::cli::run_cli_message(&f.env, &f.settings, RunKind::Interactive, SID, hermes_companion_lib::cli::CliMessage { text: "xem bao cao", skill: Some("review"), ..Default::default() }, &sink, &Approvals::new()).await;
    assert!(std::fs::read_to_string(f.out.join("stdin")).unwrap().contains("BUOC-RIENG"));
    assert!(!serde_json::to_string(&f.env.sessions.get(SID).unwrap().unwrap().messages).unwrap().contains("BUOC-RIENG"));
}

#[tokio::test]
async fn web_tools_follow_the_settings_and_a_fetch_needs_a_card() {
    let url = serde_json::json!({"url": "https://example.com/a?token=SECRET"});
    let mut f = fx(&[("WebFetch", url.clone()), ("WebSearch", serde_json::json!({"query": "tin moi"}))]);
    f.settings.web_fetch_enabled = true;
    f.settings.web_search_enabled = true;
    let events = f.run(RunKind::Interactive, &[ApprovalDecision::Once]).await;
    assert_eq!(cards(&events).iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["web_fetch"], "{}", f.reply(0, "hook"));
    let argv = std::fs::read_to_string(f.out.join("argv")).unwrap();
    assert!(argv.contains("Bash,WebSearch,WebFetch\n"), "{argv}");
    assert!(f.audit().contains("web_fetch example.com/a") && !f.audit().contains("SECRET"), "{}", f.audit());

    // Off in Settings, and never in a background task: not offered, and refused if the CLI tries anyway.
    let mut f = fx(&[("WebSearch", serde_json::json!({"query": "tin moi"}))]);
    f.settings.web_fetch_enabled = false;
    f.settings.web_search_enabled = false;
    f.run(RunKind::Interactive, &[]).await;
    assert!(!std::fs::read_to_string(f.out.join("argv")).unwrap().contains("Web"));
    assert!(f.reply(0, "hook").contains("\"deny\""), "{}", f.reply(0, "hook"));
    let mut f = fx(&[]);
    f.settings.web_search_enabled = true;
    f.run(RunKind::Task(TaskPermission::EditAndRun), &[]).await;
    assert!(!std::fs::read_to_string(f.out.join("argv")).unwrap().contains("Web"));
}

#[tokio::test]
async fn files_and_effort_reach_the_cli_and_the_files_stay_in_the_chat() {
    use hermes_companion_lib::cli::{run_cli_message, CliMessage};
    let f = fx(&[]);
    let files = [hermes_companion_lib::model::Attachment { name: "ghi chu.txt".into(), data_base64: "Tk9JLURVTkctVEVQ".into() }];
    let sink = CollectSink::default();
    let message = CliMessage { text: "xem tep", attachments: &files, effort: Some("high"), ..Default::default() };
    run_cli_message(&f.env, &f.settings, RunKind::Interactive, SID, message, &sink, &Approvals::new()).await;
    assert!(std::fs::read_to_string(f.out.join("msg")).unwrap().contains("NOI-DUNG-TEP"));
    assert!(std::fs::read_to_string(f.out.join("argv")).unwrap().contains("--effort\nhigh\n"));
    let saved = f.env.sessions.get(SID).unwrap().unwrap();
    assert!(serde_json::to_string(&saved.messages).unwrap().contains("NOI-DUNG-TEP"));
    assert_eq!(saved.title, "xem tep");
}

#[tokio::test]
async fn a_task_on_its_own_never_asks_and_hooks_still_block() {
    use hermes_companion_lib::tasks::TaskPermission;
    let calls = [
        ("Write", j(serde_json::json!({"file_path": "$WORK/a.txt", "content": "hi"}))),
        ("Bash", j(serde_json::json!({"command": "ls"}))),
        ("Bash", j(serde_json::json!({"command": "rm a.txt"}))),
    ];
    let f = fx(&calls);
    let events = f.run(RunKind::Task(TaskPermission::RunAuto), &[]).await;
    assert!(cards(&events).is_empty(), "{:?}", cards(&events));
    assert!(f.audit().contains("command: rm a.txt"), "what runs without a card is still recorded: {}", f.audit());

    // Ask once: the first yes covers everything after it.
    let f = fx(&calls);
    let events = f.run(RunKind::Task(TaskPermission::RunAskOnce), &[ApprovalDecision::Once]).await;
    let asked: Vec<String> = cards(&events).into_iter().map(|c| c.0).collect();
    assert_eq!(asked, ["write_file"]);

    // A preToolUse hook refuses the deletion, card or no card.
    let mut f = fx(&calls);
    f.settings.hooks = vec![HookRule {
        name: "no-delete".into(),
        event: HookEvent::PreToolUse,
        matcher: "run_command".into(),
        command: "case \"$ATHENA_TOOL_INPUT\" in *'rm '*) echo blocked-by-rule; exit 1;; esac".into(),
        timeout_secs: 10,
        enabled: true,
    }];
    let events = f.run(RunKind::Task(TaskPermission::RunAuto), &[]).await;
    assert!(cards(&events).is_empty());
    let reply = |n: usize| std::fs::read_to_string(f.out.join(format!("reply.{n}.hook"))).unwrap();
    assert!(reply(1).contains("\"allow\"") || reply(1).contains("\"ask\""), "{}", reply(1));
    assert!(reply(2).contains("\"deny\"") && reply(2).contains("blocked-by-rule"), "{}", reply(2));
}
