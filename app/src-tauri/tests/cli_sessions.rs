//! Claude Code CLI backend: session file, resume, audit of observed edits, scheduler. Fake `claude` only. Unix only.
#![cfg(unix)]

mod common;

use common::{fixed_clock, CollectSink};
use hermes_companion_lib::agent::{AgentEvent, RunKind};
use hermes_companion_lib::cli::{run_cli_recorded, CliEnv};
use hermes_companion_lib::model::ErrorCode;
use hermes_companion_lib::model::*;
use hermes_companion_lib::scheduler::{run_and_record, run_cli_scheduled};
use hermes_companion_lib::settings::default_settings;
use hermes_companion_lib::store::schedules::ScheduleStore;
use hermes_companion_lib::store::sessions::flatten;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

static SERIAL: Mutex<()> = Mutex::new(());
fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|p| p.into_inner())
}

const SID: &str = "11111111-2222-4333-8444-555555555555";

struct Fx {
    tmp: tempfile::TempDir,
    out: PathBuf,
    env: CliEnv,
    audit_path: PathBuf,
    home: PathBuf,
    settings: AppSettings,
}

fn fx(body: &str) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("work");
    let out = tmp.path().join("out");
    let home = tmp.path().join("home");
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
    let clock = fixed_clock();
    let audit_path = tmp.path().join("audit").join("audit.jsonl");
    let env = common::cli_env(&home, &audit_path, clock);
    Fx { tmp, out, env, audit_path, home, settings }
}

/// Dumps argv to `$OUT/argv.N` (N = call number) then streams a tool round and a result.
const TOOL_STREAM: &str = r#"cat > /dev/null
n=$(ls "$OUT" | wc -l)
printf '%s\n' "$@" > "$OUT/argv.$n"
cat <<'STREAM'
{"type":"system","subtype":"init","session_id":"aaaaaaaa-1111-4222-8333-444444444444"}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Editing."}}}
{"type":"assistant","message":{"content":[{"type":"text","text":"Editing."},{"type":"tool_use","id":"e1","name":"Edit","input":{"file_path":"/work/notes.md","old_string":"SECRET-OLD","new_string":"SECRET-NEW"}},{"type":"tool_use","id":"r1","name":"Read","input":{"file_path":"/work/a.md"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"e1","content":"edited","is_error":false},{"type":"tool_result","tool_use_id":"r1","content":"nope","is_error":true}]}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"All done."}}}
{"type":"assistant","message":{"content":[{"type":"text","text":"All done."}]}}
{"type":"result","subtype":"success","is_error":false,"result":"All done.","session_id":"aaaaaaaa-1111-4222-8333-444444444444"}
STREAM"#;

fn argv(f: &Fx, n: usize) -> Vec<String> {
    std::fs::read_to_string(f.out.join(format!("argv.{n}"))).unwrap().lines().map(|s| s.to_string()).collect()
}

async fn go(f: &Fx, text: &str) -> (Arc<CollectSink>, hermes_companion_lib::cli::RecordedRun) {
    let sink = Arc::new(CollectSink::default());
    let r = run_cli_recorded(&f.env, &f.settings, RunKind::Interactive, SID, text, None, sink.as_ref(), &Default::default()).await;
    (sink, r)
}

#[tokio::test]
async fn session_is_saved_with_tool_blocks_and_second_run_passes_resume() {
    let _g = serial();
    let f = fx(TOOL_STREAM);
    let (sink, r) = go(&f, "first question").await;
    assert!(r.outcome.ok && sink.has_done());
    // first run: nothing to resume
    assert!(!argv(&f, 0).contains(&"--resume".to_string()));

    let file = f.env.sessions.get(SID).unwrap().unwrap();
    assert_eq!(file.cli_session_id.as_deref(), Some("aaaaaaaa-1111-4222-8333-444444444444"));
    assert_eq!(file.title, "first question");
    // user, assistant(text+2 tool_use), user(2 tool_result), assistant(text)
    assert_eq!(file.messages.len(), 4, "{:#?}", file.messages);
    assert_eq!(file.messages[0]["role"], "user");
    assert_eq!(file.messages[1]["content"][1]["type"], "tool_use");
    assert_eq!(file.messages[2]["content"][1]["is_error"], true);
    assert_eq!(file.messages[3]["content"][0]["text"], "All done.");
    // session_get view (flatten) renders tools with their results; sessions_list sees it
    let v = flatten(&file);
    assert_eq!(v.items[1].text, "Editing.");
    assert_eq!(v.items[1].tools.len(), 2);
    assert_eq!(v.items[1].tools[0].output.as_deref(), Some("edited"));
    assert!(v.items[1].tools[1].is_error);
    let list = f.env.sessions.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, SID);

    // second run in the same app session resumes the CLI conversation and appends messages
    let (_s2, r2) = go(&f, "second question").await;
    assert!(r2.outcome.ok);
    let a = argv(&f, 1);
    assert!(a.contains(&"--resume=aaaaaaaa-1111-4222-8333-444444444444".to_string()), "{a:?}");
    assert!(!a.contains(&"--resume".to_string()));
    assert!(a.contains(&"--strict-mcp-config".to_string()) && a.contains(&"--setting-sources".to_string()));
    assert!(!a.iter().any(|x| x.contains("second question")), "prompt must not be in argv");
    let file = f.env.sessions.get(SID).unwrap().unwrap();
    assert_eq!(file.messages.len(), 8);
    assert_eq!(file.cli_session_id.as_deref(), Some("aaaaaaaa-1111-4222-8333-444444444444"));
}

#[test]
fn old_session_file_without_cli_session_id_loads_and_keeps_working() {
    let _g = serial();
    let f = fx("exit 0");
    std::fs::create_dir_all(f.home.join("sessions")).unwrap();
    let old = format!(
        r#"{{"id":"{SID}","title":"old","createdAt":"c","updatedAt":"u","model":"m","messages":[{{"role":"user","content":"hi"}}]}}"#
    );
    std::fs::write(f.home.join("sessions").join(format!("{SID}.json")), old).unwrap();
    let file = f.env.sessions.get(SID).unwrap().unwrap();
    assert_eq!(file.cli_session_id, None);
    assert_eq!(f.env.sessions.list().unwrap().len(), 1);
    // an API-style save (trait) keeps a stored cliSessionId
    f.env.sessions.save_with_cli(SID, "t", "m", &file.messages, Some("keep-me")).unwrap();
    use hermes_companion_lib::agent::SessionStore;
    f.env.sessions.save(SID, "t", "m", &file.messages).unwrap();
    assert_eq!(f.env.sessions.get(SID).unwrap().unwrap().cli_session_id.as_deref(), Some("keep-me"));
    // the old file itself is left exactly as it was (it was imported, not moved or rewritten)
    let text = std::fs::read_to_string(f.home.join("sessions").join(format!("{SID}.json"))).unwrap();
    assert!(!text.contains("cliSessionId"));
}

#[tokio::test]
async fn failed_run_still_saves_user_message_and_text_so_far() {
    let _g = serial();
    let f = fx(r#"cat > /dev/null
cat <<'STREAM'
{"type":"system","subtype":"init","session_id":"bbbbbbbb-1111-4222-8333-444444444444"}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"partial answer"}}}
{"type":"result","subtype":"error","is_error":true,"result":"model overloaded","session_id":"bbbbbbbb-1111-4222-8333-444444444444"}
STREAM
exit 1"#);
    let (sink, r) = go(&f, "will fail").await;
    assert!(!r.outcome.ok);
    assert!(r.error.is_some());
    assert!(!sink.has_done());
    let file = f.env.sessions.get(SID).unwrap().unwrap();
    assert_eq!(file.messages.len(), 2);
    assert_eq!(file.messages[0]["content"][0]["text"], "will fail");
    assert_eq!(file.messages[1]["content"][0]["text"], "partial answer");
    assert_eq!(file.cli_session_id.as_deref(), Some("bbbbbbbb-1111-4222-8333-444444444444"));
}

#[tokio::test]
async fn stopped_run_keeps_user_message_and_what_was_said() {
    let _g = serial();
    let f = fx(r#"cat > /dev/null
echo '{"type":"system","subtype":"init","session_id":"cccccccc-1111-4222-8333-444444444444"}'
echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"half"}}}'
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"w1","name":"Write","input":{"file_path":"/work/new.md","content":"BODY"}}]}}'
sleep 30"#);
    let sink = Arc::new(CollectSink::default());
    let (env, settings, s2) = (f.env.clone(), f.settings.clone(), sink.clone());
    let task = tokio::spawn(async move { run_cli_recorded(&env, &settings, RunKind::Interactive, SID, "stop me", None, s2.as_ref(), &Default::default()).await });
    for _ in 0..100 {
        if sink.events.lock().unwrap().len() >= 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    task.abort();
    let _ = task.await;
    let file = f.env.sessions.get(SID).unwrap().unwrap();
    assert_eq!(file.messages[0]["content"][0]["text"], "stop me");
    assert_eq!(file.messages[1]["content"][0]["text"], "half");
    assert_eq!(file.messages[1]["content"][1]["name"], "Write");
    // The write was never allowed, so there is nothing to audit.
    assert!(f.env.audit.read_all().unwrap().is_empty());
    // F5: the id announced by system/init survives the Stop
    assert_eq!(file.cli_session_id.as_deref(), Some("cccccccc-1111-4222-8333-444444444444"));
}

#[tokio::test]
async fn f5_stop_after_init_replaces_old_id() {
    let _g = serial();
    // run 1 (stopped after init) replaces the stored id
    let f = fx(r#"cat > /dev/null
echo '{"type":"system","subtype":"init","session_id":"dddddddd-1111-4222-8333-444444444444"}'
sleep 30"#);
    f.env.sessions.save_with_cli(SID, "t", "m", &[], Some("aaaaaaaa-1111-4222-8333-444444444444")).unwrap();
    let sink = Arc::new(CollectSink::default());
    let (env, settings, s2) = (f.env.clone(), f.settings.clone(), sink.clone());
    let task = tokio::spawn(async move { run_cli_recorded(&env, &settings, RunKind::Interactive, SID, "q", None, s2.as_ref(), &Default::default()).await });
    for _ in 0..100 {
        if sink.events.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    task.abort();
    let _ = task.await;
    assert_eq!(f.env.sessions.get(SID).unwrap().unwrap().cli_session_id.as_deref(), Some("dddddddd-1111-4222-8333-444444444444"));
}

#[tokio::test]
async fn f1_resume_failing_before_init_clears_the_id_and_next_run_starts_fresh() {
    let _g = serial();
    // call 0 fails before any init (stderr only); call 1 succeeds
    let f = fx(r#"cat > /dev/null
n=$(ls "$OUT" | wc -l)
printf '%s\n' "$@" > "$OUT/argv.$n"
if [ "$n" = 0 ]; then echo 'no such conversation' >&2; exit 1; fi
cat <<'STREAM'
{"type":"system","subtype":"init","session_id":"eeeeeeee-1111-4222-8333-444444444444"}
{"type":"result","subtype":"success","is_error":false,"result":"fresh","session_id":"eeeeeeee-1111-4222-8333-444444444444"}
STREAM"#);
    f.env.sessions.save_with_cli(SID, "t", "m", &[], Some("aaaaaaaa-1111-4222-8333-444444444444")).unwrap();
    let (sink, r) = go(&f, "q1").await;
    assert!(!r.outcome.ok && r.error.is_some());
    assert!(argv(&f, 0).contains(&"--resume=aaaaaaaa-1111-4222-8333-444444444444".to_string()));
    let file = f.env.sessions.get(SID).unwrap().unwrap();
    assert_eq!(file.cli_session_id, None, "the dead id must be forgotten");
    assert_eq!(file.messages[0]["content"][0]["text"], "q1", "history stays");
    let notes: Vec<String> = sink.events.lock().unwrap().iter().filter_map(|e| if let AgentEvent::Delta { text, .. } = e { Some(text.clone()) } else { None }).collect();
    assert!(notes.iter().any(|t| t.contains("could not be resumed") && t.contains("new CLI conversation")), "{notes:?}");
    // next message: no --resume, and the new conversation id is stored
    let (_s, r2) = go(&f, "q2").await;
    assert!(r2.outcome.ok);
    let a = argv(&f, 1);
    assert!(!a.iter().any(|x| x.starts_with("--resume")), "{a:?}");
    assert_eq!(f.env.sessions.get(SID).unwrap().unwrap().cli_session_id.as_deref(), Some("eeeeeeee-1111-4222-8333-444444444444"));
}

#[tokio::test]
async fn an_empty_error_result_shows_what_stderr_said_and_an_unknown_conversation_is_forgotten() {
    let _g = serial();
    // What the real CLI prints for `--resume` of a conversation it does not know: the reason only on stderr, and a
    // `result` with no text that carries the id it was given.
    let f = fx(r#"cat > /dev/null
n=$(ls "$OUT" | wc -l)
printf '%s\n' "$@" > "$OUT/argv.$n"
if [ "$n" = 0 ]; then
  echo 'No conversation found with session ID: aaaaaaaa-1111-4222-8333-444444444444' >&2
  echo '{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,"session_id":"aaaaaaaa-1111-4222-8333-444444444444"}'
  exit 1
fi
cat <<'STREAM'
{"type":"system","subtype":"init","session_id":"eeeeeeee-1111-4222-8333-444444444444"}
{"type":"result","subtype":"success","is_error":false,"result":"fresh","session_id":"eeeeeeee-1111-4222-8333-444444444444"}
STREAM"#);
    f.env.sessions.save_with_cli(SID, "t", "m", &[], Some("aaaaaaaa-1111-4222-8333-444444444444")).unwrap();
    let (sink, r) = go(&f, "q1").await;
    let e = r.error.expect("an error");
    assert!(e.message.contains("No conversation found with session ID"), "the reason is shown, not a generic text: {}", e.message);
    assert_eq!(f.env.sessions.get(SID).unwrap().unwrap().cli_session_id, None, "the unknown conversation is forgotten");
    let notes: Vec<String> = sink.events.lock().unwrap().iter().filter_map(|e| if let AgentEvent::Delta { text, .. } = e { Some(text.clone()) } else { None }).collect();
    assert!(notes.iter().any(|t| t.contains("could not be resumed")), "{notes:?}");
    let (_s, r2) = go(&f, "q2").await;
    assert!(r2.outcome.ok, "the next message starts a new conversation");
    assert!(!argv(&f, 1).iter().any(|x| x.starts_with("--resume")));
}

#[tokio::test]
async fn an_empty_error_result_without_stderr_names_its_kind() {
    let _g = serial();
    let f = fx(r#"cat > /dev/null
echo '{"type":"system","subtype":"init","session_id":"ffffffff-1111-4222-8333-444444444444"}'
echo '{"type":"result","subtype":"error_max_turns","is_error":true,"session_id":"ffffffff-1111-4222-8333-444444444444"}'
exit 1"#);
    let (_s, r) = go(&f, "q").await;
    let e = r.error.expect("an error");
    assert!(e.message.contains("limit of steps") && e.detail.as_deref() == Some("subtype: error_max_turns"), "{e:?}");
}

#[tokio::test]
async fn f1_error_after_init_keeps_the_new_id_and_non_resumed_failure_clears_nothing() {
    let _g = serial();
    // init arrived then an error: the conversation exists, keep its id
    let f = fx(r#"cat > /dev/null
echo '{"type":"system","subtype":"init","session_id":"ffffffff-1111-4222-8333-444444444444"}'
echo '{"type":"result","subtype":"error","is_error":true,"result":"overloaded","session_id":"ffffffff-1111-4222-8333-444444444444"}'
exit 1"#);
    f.env.sessions.save_with_cli(SID, "t", "m", &[], Some("aaaaaaaa-1111-4222-8333-444444444444")).unwrap();
    let (_s, r) = go(&f, "q").await;
    assert!(r.error.is_some());
    assert_eq!(f.env.sessions.get(SID).unwrap().unwrap().cli_session_id.as_deref(), Some("ffffffff-1111-4222-8333-444444444444"));
}

#[tokio::test]
async fn f4_invalid_stored_cli_id_starts_a_fresh_conversation() {
    let _g = serial();
    let f = fx(TOOL_STREAM);
    f.env.sessions.save_with_cli(SID, "t", "m", &[], Some("--dangerously-skip-permissions")).unwrap();
    let (_s, r) = go(&f, "hi").await;
    assert!(r.outcome.ok);
    let a = argv(&f, 0);
    assert!(!a.iter().any(|x| x.starts_with("--resume") || x.contains("dangerously")), "{a:?}");
    assert_eq!(f.env.sessions.get(SID).unwrap().unwrap().cli_session_id.as_deref(), Some("aaaaaaaa-1111-4222-8333-444444444444"));
}

#[tokio::test]
async fn observed_edit_and_write_calls_are_audited_without_content() {
    let _g = serial();
    let f = fx(TOOL_STREAM);
    let (_s, r) = go(&f, "edit please").await;
    assert!(r.outcome.ok);
    let entries = f.env.audit.read_all().unwrap();
    assert_eq!(entries.len(), 1, "only Edit is audited, Read is not: {entries:#?}");
    let e = &entries[0];
    assert_eq!(e.action, AuditAction::AgentWrite);
    assert_eq!(e.actor, "claude-code-cli");
    assert_eq!(e.reason.as_deref(), Some("observed from Claude Code CLI; not gated by the app"));
    assert_eq!(e.target_path.as_deref(), Some("/work/notes.md"));
    let raw = std::fs::read_to_string(&f.audit_path).unwrap();
    assert!(!raw.contains("SECRET-OLD") && !raw.contains("SECRET-NEW"), "no content in the audit log");
}

#[tokio::test]
async fn audit_failure_does_not_abort_the_run() {
    let _g = serial();
    let f = fx(TOOL_STREAM);
    f.env.audit.set_fail_after(Some(0));
    let (sink, r) = go(&f, "edit please").await;
    assert!(r.outcome.ok && sink.has_done(), "run must finish although the audit append failed");
    assert!(f.env.audit.read_all().unwrap().is_empty());
    assert!(f.env.sessions.get(SID).unwrap().is_some());
}

#[tokio::test]
async fn done_is_emitted_after_the_session_is_saved() {
    let _g = serial();
    let f = fx(TOOL_STREAM);
    let (sink, _r) = go(&f, "order").await;
    assert!(matches!(sink.events.lock().unwrap().last().unwrap(), AgentEvent::Done { .. }));
}

#[tokio::test]
async fn scheduled_run_on_cli_is_read_only_even_with_accept_edits() {
    let _g = serial();
    let mut f = fx(TOOL_STREAM);
    f.settings.cli_mode = CliMode::AcceptEdits;
    let store = ScheduleStore::new(f.tmp.path().join("sched"), fixed_clock());
    let s = store
        .save(&ScheduleInput { id: None, name: "daily".into(), prompt: "summarize".into(), kind: ScheduleKind::Interval, every_minutes: Some(10), daily_at: None, enabled: true })
        .unwrap();
    let sink = Arc::new(CollectSink::default());
    let (env, settings, s2, p) = (f.env.clone(), f.settings.clone(), sink.clone(), s.prompt.clone());
    let sid = "99999999-2222-4333-8444-555555555555".to_string();
    let report = run_and_record(&store, &fixed_clock(), &s, Duration::from_secs(30), async move {
        run_cli_scheduled(&env, &settings, &sid, &p, s2.as_ref()).await.map(|r| r.final_text)
    })
    .await;
    assert!(report.ok, "{report:?}");
    let a = argv(&f, 0);
    let i = a.iter().position(|x| x == "--tools").unwrap();
    assert_eq!(a[i + 1], "Read,Glob,Grep");
    assert!(!a.iter().any(|x| x == "Edit" || x == "Write" || x == "acceptEdits"), "{a:?}");
    let i = a.iter().position(|x| x == "--permission-mode").unwrap();
    assert_eq!(a[i + 1], "default");
    assert_eq!(store.read_run(&s.id, &report.file.unwrap()).unwrap().trim(), "All done.");
}

#[tokio::test]
async fn memory_notes_reach_the_cli_in_a_file_and_the_used_ones_are_counted() {
    let f = fx(&TOOL_STREAM.replace("\"text\":\"All done.\"}]", "\"text\":\"All done.\\n[[memory:REF]]\"}]"));
    f.env.memory.save("MEMORY", "tests run with cargo test offline").unwrap();
    let reference = f.env.memory.active_notes().unwrap()[0].reference.clone();
    let script = std::fs::read_to_string(&f.settings.cli_path).unwrap().replace("REF", &reference);
    std::fs::write(&f.settings.cli_path, script).unwrap();
    let sink = CollectSink::default();
    run_cli_recorded(&f.env, &f.settings, RunKind::Interactive, SID, "hi", None, &sink, &Default::default()).await;
    let args = argv(&f, 0);
    assert!(!args.iter().any(|a| a == "--append-system-prompt"));
    let at = args.iter().position(|a| a == "--append-system-prompt-file").expect("file flag");
    let text = std::fs::read_to_string(&args[at + 1]).unwrap();
    assert!(text.starts_with("You are running inside Athena") && text.contains("cargo test offline") && text.contains("[[memory:"));
    assert!(text.contains("mcp__athena__<name>") && text.contains("memory_search"));
    assert_eq!(f.env.memory.usage().unwrap().get(&reference), Some(&1));
    // With memory off the run is as before.
    let mut off = f.settings.clone();
    off.inject_memory = false;
    run_cli_recorded(&f.env, &off, RunKind::Interactive, "0b1c2d3e-4f50-4a61-8b72-93a4b5c6d7e8", "hi", None, &sink, &Default::default()).await;
    let args = argv(&f, 1);
    let at = args.iter().position(|a| a == "--append-system-prompt-file").expect("the app's tools are still described");
    assert!(!std::fs::read_to_string(&args[at + 1]).unwrap().contains("cargo test offline"));
}

/// What the CLI sends when the plan quota is used up (the shape of CLI 2.1.358's `rate_limit_event`).
const LIMITED: &str = r#": > "$OUT/call.$(ls "$OUT" | wc -l)"
cat > /dev/null
echo '{"type":"system","subtype":"init","session_id":"aaaaaaaa-1111-4222-8333-444444444444"}'
echo '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":4000000000,"rateLimitType":"five_hour","isUsingOverage":false,"unifiedWindows":{"five_hour":{"utilization":1,"resetsAt":4000000000},"seven_day":{"utilization":0.4,"resetsAt":4000500000}}}}'
echo '{"type":"result","is_error":true,"result":"limit","session_id":"aaaaaaaa-1111-4222-8333-444444444444"}'"#;

#[tokio::test]
async fn a_used_up_quota_is_told_once_and_holds_schedules_back() {
    use hermes_companion_lib::cli::quota;
    let _g = serial();
    let mut f = fx(LIMITED);
    let told = Arc::new(Mutex::new(Vec::new()));
    let t2 = told.clone();
    f.env.on_limit = Some(Arc::new(move |at| t2.lock().unwrap().push(at)));

    let (_, run) = go(&f, "hi").await;
    let e = run.error.expect("the run failed");
    assert_eq!((e.code, e.detail.as_deref()), (ErrorCode::ELimit, Some("cli_usage_limit:4000000000")));
    let q = quota::load(&f.env.agent_home).unwrap();
    assert_eq!((q.blocked_until, q.five_hour.unwrap().used, q.seven_day.unwrap().used), (Some(4_000_000_000), 1.0, 0.4));
    let _ = go(&f, "again").await; // chat is never held back, and the notice is not repeated
    assert_eq!(*told.lock().unwrap(), vec![4_000_000_000]);

    let store = ScheduleStore::new(f.tmp.path().join("sched"), fixed_clock());
    let s = store
        .save(&ScheduleInput { id: None, name: "daily".into(), prompt: "summarize".into(), kind: ScheduleKind::Interval, every_minutes: Some(10), daily_at: None, enabled: true })
        .unwrap();
    std::fs::remove_file(&f.env.agent_home.join("cli").join("quota.json")).ok();
    for expect_cli in [true, false] {
        let before = std::fs::read_dir(&f.out).unwrap().count();
        let (env, settings, p) = (f.env.clone(), f.settings.clone(), s.prompt.clone());
        let report = run_and_record(&store, &fixed_clock(), &s, Duration::from_secs(30), async move {
            run_cli_scheduled(&env, &settings, "99999999-2222-4333-8444-555555555555", &p, &CollectSink::default()).await.map(|r| r.final_text)
        })
        .await;
        assert!(!report.ok);
        assert_eq!(std::fs::read_dir(&f.out).unwrap().count() > before, expect_cli, "nothing is started while the quota is known to be used up");
        let saved = store.get(&s.id).unwrap();
        let next = chrono::DateTime::parse_from_rfc3339(saved.next_run_at.as_deref().unwrap()).unwrap().timestamp();
        assert_eq!(next, 4_000_000_060);
        assert!(saved.last_error.unwrap().starts_with("Đã hết hạn mức"));
    }
}
