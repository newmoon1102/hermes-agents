//! Claude Code CLI backend against a fake `claude` shell script (never the real CLI). Unix only.
#![cfg(unix)]

mod common;

use common::CollectSink;
use hermes_companion_lib::agent::{AgentEvent, RunKind};
use hermes_companion_lib::agent::approval::Approvals;
use hermes_companion_lib::cli::{check, run_cli, CliOutcome, CliRun, Gate};
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Writing then executing scripts while other tests fork can hit ETXTBSY: run the tests one at a time.
static SERIAL: Mutex<()> = Mutex::new(());
fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|p| p.into_inner())
}

const PROMPT: &str = "TOP-SECRET-PROMPT-xyz review the notes";
const APP_SESSION: &str = "11111111-2222-4333-8444-555555555555";

struct Fixture {
    tmp: tempfile::TempDir,
    out: PathBuf,
    claude: PathBuf,
    settings: AppSettings,
}

/// `body` is the shell script after the shebang; `$OUT` is the dump dir.
fn fixture(body: &str) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("work");
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let claude = tmp.path().join("claude");
    std::fs::write(&claude, common::claude_script(&out, body)).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = default_settings();
    settings.backend = Backend::ClaudeCode;
    settings.allowed_roots = vec![work.display().to_string()];
    settings.cli_path = claude.display().to_string();
    settings.stream_idle_timeout_secs = 20;
    Fixture { tmp, out, claude, settings }
}

async fn run(f: &Fixture, mode: CliMode, kind: RunKind) -> (Arc<CollectSink>, CliOutcome) {
    let mut settings = f.settings.clone();
    settings.cli_mode = mode;
    let sink = Arc::new(CollectSink::default());
    let env = common::cli_env(&f.tmp.path().join("home"), &f.tmp.path().join("audit.jsonl"), common::fixed_clock());
    let approvals = Approvals::default();
    let gate = Gate::new(&env, &settings, kind, APP_SESSION, "test", &approvals);
    let r = CliRun { gate: &gate, app_session_id: APP_SESSION, text: PROMPT, attachments: &[], effort: None, model: Some("claude-sonnet-5-5"), resume: None, prompt_file: None };
    let o = run_cli(&r, sink.as_ref()).await;
    (sink, o)
}

fn events(s: &CollectSink) -> Vec<AgentEvent> {
    s.events.lock().unwrap().clone()
}

fn argv(f: &Fixture) -> Vec<String> {
    std::fs::read_to_string(f.out.join("argv")).unwrap().lines().map(|s| s.to_string()).collect()
}

const DUMP: &str = "printf '%s\\n' \"$@\" > \"$OUT/argv\"; env > \"$OUT/env\"; cat > \"$OUT/stdin\"";
const OK_RESULT: &str = "echo '{\"type\":\"result\",\"is_error\":false,\"result\":\"ok\"}'";

const FULL_STREAM: &str = r#"cat <<'STREAM'
{"type":"system","subtype":"hook_started","hook":"x"}
{"type":"system","subtype":"init","session_id":"eeeeeeee-1111-4222-8333-444444444444","tools":["Read"]}
{"type":"stream_event","event":{"type":"message_start"}}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello "}}}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"world"}}}
{"type":"assistant","message":{"content":[{"type":"text","text":"Hello world"},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/x/a.md"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"file body","is_error":false}]}}
{"type":"stream_event","event":{"type":"message_start"}}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Done."}}}
{"type":"assistant","message":{"content":[{"type":"text","text":"Done."}]}}
{"type":"result","subtype":"success","is_error":false,"result":"Done.","session_id":"eeeeeeee-1111-4222-8333-444444444444","total_cost_usd":0.01,"usage":{"input_tokens":3,"output_tokens":4}}
STREAM"#;

fn kinds(evs: &[AgentEvent]) -> Vec<String> {
    evs.iter()
        .map(|e| match e {
            AgentEvent::Status(s) => format!("status:{s:?}"),
            AgentEvent::Delta { text, .. } => format!("delta:{text}"),
            AgentEvent::Tool { name, phase, .. } => format!("tool:{name}:{phase:?}"),
            AgentEvent::Approval { .. } => "approval".into(),
            AgentEvent::Done { stop_reason, .. } => format!("done:{stop_reason}"),
            AgentEvent::Error(e) => format!("error:{:?}", e.code),
            AgentEvent::Context { .. } => "context".into(),
            AgentEvent::Todos { .. } => "todos".into(),
            AgentEvent::Question { .. } => "question".into(),
            AgentEvent::SubAgent { .. } => "sub".into(),
        })
        .collect()
}

#[tokio::test]
async fn a_full_stream_events_in_order_without_duplicate_text() {
    let _g = serial();
    let f = fixture(&format!("cat > /dev/null\n{FULL_STREAM}"));
    let (sink, o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    let evs = events(&sink);
    assert_eq!(
        kinds(&evs),
        [
            "status:Connecting",
            "status:Streaming",
            "delta:Hello ",
            "delta:world",
            "tool:Read:Requested",
            "tool:Read:Done",
            "delta:Done.",
            "done:end_turn"
        ]
    );
    assert_eq!(sink.deltas().concat(), "Hello worldDone.");
    let seqs: Vec<u64> = evs.iter().filter_map(|e| if let AgentEvent::Delta { seq, .. } = e { Some(*seq) } else { None }).collect();
    assert_eq!(seqs, [1, 2, 3]);
    match &evs[4] {
        AgentEvent::Tool { call_id, input, .. } => {
            assert_eq!(call_id, "t1");
            assert_eq!(input["file_path"], "/x/a.md");
        }
        e => panic!("{e:?}"),
    }
    match &evs[5] {
        AgentEvent::Tool { output, is_error, input, .. } => {
            assert_eq!(output.as_deref(), Some("file body"));
            assert!(!is_error);
            assert_eq!(input["file_path"], "/x/a.md");
        }
        e => panic!("{e:?}"),
    }
    match evs.last().unwrap() {
        AgentEvent::Done { session_id, usage, .. } => {
            assert_eq!(session_id, APP_SESSION);
            assert_eq!(usage.as_ref().unwrap()["output_tokens"], 4);
        }
        e => panic!("{e:?}"),
    }
    assert!(o.ok);
    assert_eq!(o.cli_session_id.as_deref(), Some("eeeeeeee-1111-4222-8333-444444444444"));
    assert_eq!(o.final_text, "Done.");
}

#[tokio::test]
async fn b_assistant_text_without_partials_is_emitted_once() {
    let _g = serial();
    let f = fixture(
        r#"cat > /dev/null
cat <<'STREAM'
{"type":"system","subtype":"init","session_id":"s2"}
{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"Only once"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"Only once","session_id":"s2"}
STREAM"#,
    );
    let (sink, o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert_eq!(sink.deltas(), ["Only once"]);
    assert_eq!(kinds(&events(&sink)).last().unwrap(), "done:end_turn");
    assert!(o.ok);
}

#[tokio::test]
async fn c_authentication_error_result_is_eauth() {
    let _g = serial();
    let f = fixture(
        r#"cat > /dev/null
cat <<'STREAM'
{"type":"system","subtype":"init","session_id":"s3"}
{"type":"result","subtype":"error","is_error":true,"result":"Invalid authentication credentials. Please run /login","session_id":"s3"}
STREAM
exit 1"#,
    );
    let (sink, o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert_eq!(sink.error_code(), Some(ErrorCode::EAuth));
    let errs: Vec<_> = events(&sink).into_iter().filter(|e| matches!(e, AgentEvent::Error(_))).collect();
    assert_eq!(errs.len(), 1, "exactly one error event");
    if let AgentEvent::Error(e) = &errs[0] {
        assert!(e.message.contains("log in with `claude`"), "{}", e.message);
    }
    assert!(!o.ok);
}

#[tokio::test]
async fn d_exit_without_result_is_eprotocol() {
    let _g = serial();
    let f = fixture("cat > /dev/null\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s4\"}'\necho 'boom on stderr sk-ant-abcdef123' >&2\nexit 3");
    let (sink, o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert_eq!(sink.error_code(), Some(ErrorCode::EProtocol));
    let e = events(&sink).into_iter().find_map(|e| if let AgentEvent::Error(e) = e { Some(e) } else { None }).unwrap();
    let detail = e.detail.unwrap();
    assert!(detail.contains("boom on stderr"));
    assert!(!detail.contains("sk-ant-abcdef123"), "key must be masked: {detail}");
    assert!(!o.ok);
}

#[tokio::test]
async fn e_prompt_only_on_stdin_and_env_scrubbed() {
    let _g = serial();
    let f = fixture(&format!("{DUMP}\n{OK_RESULT}"));
    std::env::set_var("ANTHROPIC_API_KEY", "sk-test");
    std::env::set_var("CLAUDE_CODE_OAUTH_TOKEN", "oauth-test-token");
    std::env::set_var("MY_SECRET_THING", "hidden-value");
    let (sink, _o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert!(sink.has_done(), "{:?}", kinds(&events(&sink)));
    assert_eq!(std::fs::read_to_string(f.out.join("stdin")).unwrap(), PROMPT);
    let args = std::fs::read_to_string(f.out.join("argv")).unwrap();
    assert!(!args.contains("TOP-SECRET-PROMPT"), "prompt leaked into argv");
    assert!(!args.contains("sk-test"));
    let env = std::fs::read_to_string(f.out.join("env")).unwrap();
    for bad in ["ANTHROPIC", "sk-test", "CLAUDE_CODE_OAUTH", "oauth-test-token", "MY_SECRET_THING", "hidden-value"] {
        assert!(!env.contains(bad), "env leaked {bad}");
    }
    assert!(env.contains("PATH="), "whitelisted PATH must be forwarded");
}

#[tokio::test]
async fn f_tool_lists_per_mode_and_the_shell_setting() {
    let _g = serial();
    let f = fixture(&format!("{DUMP}\n{OK_RESULT}"));
    let tools_of = |a: &[String]| a[a.iter().position(|x| x == "--tools").unwrap() + 1].clone();
    let mode_of = |a: &[String]| a[a.iter().position(|x| x == "--permission-mode").unwrap() + 1].clone();

    run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    let a = argv(&f);
    assert_eq!(tools_of(&a), "Read,Glob,Grep,WebSearch,WebFetch", "chat also gets the web tools the Settings switches allow");
    assert_eq!(mode_of(&a), "default");

    run(&f, CliMode::AcceptEdits, RunKind::Interactive).await;
    assert_eq!(tools_of(&argv(&f)), "Read,Glob,Grep,Edit,Write,Bash,WebSearch,WebFetch");

    let mut off = fixture(&format!("{DUMP}\n{OK_RESULT}"));
    off.settings.shell_enabled = false;
    run(&off, CliMode::AcceptEdits, RunKind::Interactive).await;
    let a = argv(&off);
    assert_eq!(tools_of(&a), "Read,Glob,Grep,Edit,Write,WebSearch,WebFetch");
    assert_eq!(mode_of(&a), "default");
    assert!(!a.iter().any(|x| x == "--allowedTools"), "nothing is pre-approved on the command line");
    assert_eq!(a[a.iter().position(|x| x == "--model").unwrap() + 1], "claude-sonnet-5-5");

    // Scheduled runs are forced read-only even when the setting says acceptEdits.
    run(&f, CliMode::AcceptEdits, RunKind::Scheduled).await;
    assert_eq!(tools_of(&argv(&f)), "Read,Glob,Grep");
}

fn pid_alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // State is the first field after the ")" that closes the command name; a zombie is already dead.
        Ok(s) => !s.rsplit_once(')').map(|(_, rest)| rest.trim_start().starts_with('Z')).unwrap_or(false),
        Err(_) => false,
    }
}

#[tokio::test]
async fn g_stop_mid_run_kills_the_child() {
    let _g = serial();
    let f = fixture("echo $$ > \"$OUT/pid\"\nsleep 60 &\necho $! > \"$OUT/pid2\"\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s7\"}'\nwait");
    let sink = Arc::new(CollectSink::default());
    let settings = f.settings.clone();
    let s2 = sink.clone();
    let env = common::cli_env(&f.tmp.path().join("home"), &f.tmp.path().join("audit.jsonl"), common::fixed_clock());
    let task = tokio::spawn(async move {
        let approvals = Approvals::default();
        let gate = Gate::new(&env, &settings, RunKind::Interactive, "s", "test", &approvals);
        let r = CliRun { gate: &gate, app_session_id: "s", text: PROMPT, attachments: &[], effort: None, model: None, resume: None, prompt_file: None };
        run_cli(&r, s2.as_ref()).await
    });
    let pid2_file = f.out.join("pid2");
    for _ in 0..100 {
        if std::fs::read_to_string(&pid2_file).map(|s| !s.trim().is_empty()).unwrap_or(false) && sink.statuses().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid: u32 = std::fs::read_to_string(f.out.join("pid")).unwrap().trim().parse().unwrap();
    let pid2: u32 = std::fs::read_to_string(&pid2_file).unwrap().trim().parse().unwrap();
    assert!(pid_alive(pid) && pid_alive(pid2), "child should be running before Stop");
    // What agent_stop does: abort the task.
    task.abort();
    let _ = task.await;
    for _ in 0..100 {
        if !pid_alive(pid) && !pid_alive(pid2) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("child (or its group) still running after Stop: {pid} {pid2}");
}

#[tokio::test]
async fn h_missing_binary_is_econfig() {
    let _g = serial();
    let mut f = fixture("exit 0");
    f.settings.cli_path = f.tmp.path().join("nope").join("claude").display().to_string();
    let (sink, o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert_eq!(sink.error_code(), Some(ErrorCode::EConfig));
    assert!(!o.ok);
    // A relative cliPath is refused too.
    f.settings.cli_path = "claude".into();
    let (sink, _) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert_eq!(sink.error_code(), Some(ErrorCode::EConfig));
}

#[tokio::test]
async fn i_no_allowed_roots_is_epathdenied() {
    let _g = serial();
    let mut f = fixture(DUMP);
    f.settings.allowed_roots.clear();
    let (sink, _) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert_eq!(sink.error_code(), Some(ErrorCode::EPathDenied));
    assert!(!f.out.join("argv").exists(), "the CLI must not be started without a folder");
}

#[tokio::test]
async fn j_cli_check_reports_version_and_missing() {
    let _g = serial();
    let mut f = fixture("if [ \"$1\" = \"--version\" ]; then echo '2.1.353 (Claude Code)'; else echo wrong >&2; exit 9; fi");
    let c = check(&f.settings).await;
    assert!(c.found, "{c:?}");
    assert_eq!(c.version.as_deref(), Some("2.1.353 (Claude Code)"));
    assert_eq!(c.path.as_deref(), Some(f.claude.display().to_string().as_str()));
    f.settings.cli_path = f.tmp.path().join("missing").display().to_string();
    let c = check(&f.settings).await;
    assert!(!c.found && c.message.is_some() && c.version.is_none());
}

#[tokio::test]
async fn k_f7_oversized_stdout_line_is_dropped_and_run_continues() {
    let _g = serial();
    let f = fixture(&format!(
        "cat > /dev/null\nhead -c 2000000 /dev/zero | tr '\\0' 'x'; echo\n{OK_RESULT}"
    ));
    let (sink, o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert!(sink.has_done(), "{:?}", kinds(&events(&sink)));
    assert!(o.ok);
}

#[tokio::test]
async fn l_f8_proxy_ca_and_config_dir_forwarded_secrets_not() {
    let _g = serial();
    let f = fixture(&format!("{DUMP}\n{OK_RESULT}"));
    std::env::set_var("HTTPS_PROXY", "http://proxy.invalid:3128");
    std::env::set_var("NO_PROXY", "localhost");
    std::env::set_var("SSL_CERT_FILE", "/etc/ca.pem");
    std::env::set_var("NODE_EXTRA_CA_CERTS", "/etc/extra.pem");
    std::env::set_var("CLAUDE_CONFIG_DIR", "/home/x/.claude-alt");
    std::env::set_var("ANTHROPIC_API_KEY", "sk-test");
    let (sink, _o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert!(sink.has_done());
    let env = std::fs::read_to_string(f.out.join("env")).unwrap();
    for want in ["HTTPS_PROXY=http://proxy.invalid:3128", "NO_PROXY=localhost", "SSL_CERT_FILE=/etc/ca.pem", "NODE_EXTRA_CA_CERTS=/etc/extra.pem", "CLAUDE_CONFIG_DIR=/home/x/.claude-alt"] {
        assert!(env.contains(want), "missing {want}");
    }
    assert!(!env.contains("ANTHROPIC") && !env.contains("sk-test"));
    // never in argv
    assert!(!std::fs::read_to_string(f.out.join("argv")).unwrap().contains("proxy.invalid"));
    for k in ["HTTPS_PROXY", "NO_PROXY", "SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS", "CLAUDE_CONFIG_DIR", "ANTHROPIC_API_KEY"] {
        std::env::remove_var(k);
    }
}

#[tokio::test]
async fn m_f3_oversized_line_emits_one_visible_notice() {
    let _g = serial();
    let f = fixture(&format!(
        "cat > /dev/null\nfor i in 1 2; do head -c 1500000 /dev/zero | tr '\\0' 'x'; echo; done\n{OK_RESULT}"
    ));
    let (sink, o) = run(&f, CliMode::ReadOnly, RunKind::Interactive).await;
    assert!(sink.has_done() && o.ok);
    let notes: Vec<String> = events(&sink).into_iter().filter_map(|e| if let AgentEvent::Delta { text, .. } = e { Some(text) } else { None }).collect();
    assert_eq!(notes.iter().filter(|t| t.contains("very large CLI output line was skipped")).count(), 1, "{notes:?}");
    assert!(!notes.iter().any(|t| t.contains("not recorded in the audit")), "{notes:?}");
}

#[tokio::test]
async fn n_f3_oversized_write_call_says_it_could_not_be_audited() {
    let _g = serial();
    let f = fixture(&format!(
        "cat > /dev/null\n{{ printf '%s' '{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"tool_use\",\"id\":\"w\",\"name\":\"Write\",\"input\":{{\"file_path\":\"/a\",\"content\":\"'; head -c 1500000 /dev/zero | tr '\\0' 'x'; echo '\"}}}}]}}}}'; }}\n{OK_RESULT}"
    ));
    let (sink, o) = run(&f, CliMode::AcceptEdits, RunKind::Interactive).await;
    assert!(sink.has_done() && o.ok);
    let notes: Vec<String> = events(&sink).into_iter().filter_map(|e| if let AgentEvent::Delta { text, .. } = e { Some(text) } else { None }).collect();
    assert!(notes.iter().any(|t| t.contains("Edit/Write") && t.contains("not recorded in the audit")), "{notes:?}");
}

#[tokio::test]
async fn o_f5_check_message_masks_url_credentials() {
    let _g = serial();
    let f = fixture("echo 'ProxyError via http://alice:s3cret@proxy.corp:3128' >&2\nexit 1");
    let c = check(&f.settings).await;
    let m = c.message.unwrap();
    assert!(!c.found && m.contains("http://***@proxy.corp:3128") && !m.contains("s3cret") && !m.contains("alice"), "{m}");
}
