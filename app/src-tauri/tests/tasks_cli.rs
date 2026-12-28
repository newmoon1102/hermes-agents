//! Background tasks on the Claude Code CLI backend, against a fake `claude` shell script (never the real CLI).
//! The runner, the stores and the commands are the real ones; the host has no API environment at all. Unix only.
#![cfg(unix)]

mod common;

use common::CollectSink;
use hermes_companion_lib::agent::{AgentEnv, AgentEvent, AgentSink, RunKind, SessionStore};
use hermes_companion_lib::cli::{run_cli_recorded, CliEnv};
use hermes_companion_lib::commands::settings::add_workspace;
use hermes_companion_lib::commands::tasks::{stop_task, submit_task};
use hermes_companion_lib::error::{err, CmdResult};
use hermes_companion_lib::model::*;
use hermes_companion_lib::state::AppState;
use hermes_companion_lib::tasks::{TaskHost, TaskInput, TaskLimits, TaskPermission, TaskRecord, TaskRunner, TaskStatus, TaskUpdate, TASK_CLI_NO_SHELL};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use TaskPermission::*;
use TaskStatus::*;

const CLI_ID: &str = "aaaaaaaa-1111-4222-8333-444444444444";
const FAKE_KEY: &str = "sk-ant-FAKEKEY-0123456789";
const OUTPUT_MARK: &str = "CLI-OUTPUT-MARK";
const MINUTE: Duration = Duration::from_secs(60);

/// Writing and then executing scripts while other tests fork can hit ETXTBSY: run the tests one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

// ------------------------------------------------------------------ fake claude

/// Every call: the prompt's first line up to a ':' names its files in `$OUT` (`<name>.argv`, `.stdin`, `.cwd`, `.env`).
const RECORD: &str = r#"p=$(cat)
name=$(printf '%s' "$p" | head -n 1 | cut -d: -f1)
printf '%s' "$p" > "$OUT/$name.stdin"
printf '%s\n' "$@" > "$OUT/$name.argv"
env > "$OUT/$name.env"
pwd -P > "$OUT/$name.cwd""#;
const INIT: &str = r#"echo '{"type":"system","subtype":"init","session_id":"aaaaaaaa-1111-4222-8333-444444444444"}'"#;
/// Hold the call until the test creates `<name>.go`.
const GATE: &str = r#"until [ -e "$OUT/$name.go" ]; do sleep 0.02; done"#;
const WRITE: &str = r#"cat <<'S'
{"type":"assistant","message":{"content":[{"type":"text","text":"Writing."},{"type":"tool_use","id":"w1","name":"Write","input":{"file_path":"/work/a.txt","content":"FILE-CONTENT"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"w1","content":"ok","is_error":false}]}}
S"#;
const RESULT: &str = r#"cat <<'S'
{"type":"assistant","message":{"content":[{"type":"text","text":"All done, key sk-ant-FAKEKEY-0123456789."}]}}
{"type":"result","subtype":"success","is_error":false,"result":"x","session_id":"aaaaaaaa-1111-4222-8333-444444444444","num_turns":3,"usage":{"input_tokens":5,"cache_read_input_tokens":7,"cache_creation_input_tokens":2,"output_tokens":4}}
S"#;
/// Never ends by itself, with a child of its own.
const HANG: &str = r#"sleep 60 &
echo "$$ $!" > "$OUT/$name.tmp" && mv "$OUT/$name.tmp" "$OUT/$name.pids"
wait"#;

fn script(parts: &[&str]) -> String {
    parts.join("\n")
}

fn pid_alive(pid: &str) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // State is the first field after the ")" that closes the command name; a zombie is already dead.
        Ok(s) => !s.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
        Err(_) => false,
    }
}

// ------------------------------------------------------------------ fixture

struct Host {
    st: Arc<AppState>,
    events: Arc<CollectSink>,
    updates: Arc<Mutex<Vec<TaskUpdate>>>,
}

struct Forward(Arc<CollectSink>);
impl AgentSink for Forward {
    fn emit(&self, ev: AgentEvent) {
        self.0.emit(ev);
    }
}

impl TaskHost for Host {
    fn settings(&self) -> AppSettings {
        self.st.settings()
    }
    fn env(&self, _: AppSettings) -> CmdResult<AgentEnv> {
        Err(err(ErrorCode::EKeychain, "a CLI task must not ask for the API environment"))
    }
    fn cli_env(&self) -> CmdResult<CliEnv> {
        Ok(cli_env(&self.st))
    }
    fn sink(&self, _: &str) -> Arc<dyn AgentSink> {
        Arc::new(Forward(self.events.clone()))
    }
    fn updated(&self, u: &TaskUpdate) {
        self.updates.lock().unwrap().push(u.clone());
    }
    fn quota_wait(&self) -> Option<Duration> {
        let now = (self.st.clock)().timestamp();
        hermes_companion_lib::cli::quota::blocked_until(&self.st.agent_home, &self.st.clock).map(|at| Duration::from_secs((at - now).max(0) as u64 + 1))
    }
}

fn cli_env(st: &AppState) -> CliEnv {
    CliEnv::of(st)
}

struct Fix {
    tmp: tempfile::TempDir,
    st: Arc<AppState>,
    out: PathBuf,
    ws: String,
    events: Arc<CollectSink>,
    updates: Arc<Mutex<Vec<TaskUpdate>>>,
    _serial: MutexGuard<'static, ()>,
}

fn fixture(body: &str, minute: Duration) -> Fix {
    let serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let st = Arc::new(AppState::new(tmp.path().join("config"), tmp.path().join("data")));
    let (events, updates) = (Arc::new(CollectSink::default()), Arc::new(Mutex::new(vec![])));
    let host = Host { st: st.clone(), events: events.clone(), updates: updates.clone() };
    assert!(st.task_control.set(Arc::new(TaskRunner::with_minute(st.tasks.clone(), st.runs.clone(), Arc::new(host), minute))).is_ok());
    let mut f = Fix { tmp, st, out, ws: String::new(), events, updates, _serial: serial };
    // A folder of the app that no task here may see comes first.
    f.folder("other");
    f.ws = f.folder("ws");
    f.claude(body);
    let mut s = f.st.settings.write().unwrap();
    s.backend = Backend::ClaudeCode;
    s.cli_path = f.tmp.path().join("claude").display().to_string();
    s.stream_idle_timeout_secs = 20;
    drop(s);
    f
}

impl Fix {
    fn claude(&self, body: &str) {
        let p = self.tmp.path().join("claude");
        std::fs::write(&p, common::claude_script(&self.out, body)).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn folder(&self, rel: &str) -> String {
        let p = self.tmp.path().join(rel);
        std::fs::create_dir_all(&p).unwrap();
        add_workspace(&self.st, &p).unwrap()
    }

    fn input(&self, title: &str, permission: TaskPermission) -> TaskInput {
        TaskInput {
            branch_mode: Default::default(),
            id: None,
            title: title.into(),
            request: "Do it".into(),
            done_when: None,
            workspace: self.ws.clone(),
            model: None,
            skill: None,
            permission,
            limits: None,
        }
    }

    /// `task_save`.
    fn save(&self, i: &TaskInput) -> CmdResult<TaskRecord> {
        self.st.tasks.save_draft(i, "user", &self.st.settings(), self.st.skills.as_ref())
    }

    fn submit(&self, id: &str) {
        assert_eq!(submit_task(&self.st, id).unwrap().status, Queued);
    }

    fn start(&self, title: &str, permission: TaskPermission) -> String {
        let id = self.save(&self.input(title, permission)).unwrap().id;
        self.submit(&id);
        id
    }

    fn get(&self, id: &str) -> TaskRecord {
        self.st.tasks.get(id).unwrap()
    }

    fn statuses(&self, id: &str) -> Vec<TaskStatus> {
        let mut v: Vec<TaskStatus> = self.updates.lock().unwrap().iter().filter(|u| u.id == id).map(|u| u.status).collect();
        v.dedup();
        v
    }

    async fn until(&self, what: &str, ok: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(15);
        while !ok() {
            assert!(Instant::now() < end, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn reach(&self, id: &str, s: TaskStatus) -> TaskRecord {
        self.until(&format!("task to be {s:?}, was {:?}", self.get(id)), || self.get(id).status == s && self.statuses(id).last() == Some(&s)).await;
        self.get(id)
    }

    fn called(&self, name: &str) -> bool {
        self.out.join(format!("{name}.cwd")).exists()
    }

    fn dump(&self, name: &str, what: &str) -> String {
        std::fs::read_to_string(self.out.join(format!("{name}.{what}"))).unwrap()
    }

    fn argv(&self, name: &str) -> Vec<String> {
        self.dump(name, "argv").lines().map(str::to_string).collect()
    }

    fn go(&self, name: &str) {
        std::fs::write(self.out.join(format!("{name}.go")), "").unwrap();
    }

    /// The process ids of a `HANG` call: the CLI and its child.
    async fn pids(&self, name: &str) -> Vec<String> {
        let file = self.out.join(format!("{name}.pids"));
        self.until("the CLI to start", || file.exists()).await;
        let pids: Vec<String> = std::fs::read_to_string(&file).unwrap().split_whitespace().map(str::to_string).collect();
        assert!(pids.len() == 2 && pids.iter().all(|p| pid_alive(p)), "{pids:?}");
        pids
    }

    fn cli_id(&self, id: &str) -> Option<String> {
        self.st.sessions.get(&format!("task-{id}")).unwrap().and_then(|s| s.cli_session_id)
    }
}

/// The value after a flag, which must be there exactly once.
fn flag(argv: &[String], name: &str) -> String {
    let at: Vec<usize> = argv.iter().enumerate().filter(|(_, a)| *a == name).map(|(i, _)| i).collect();
    assert_eq!(at.len(), 1, "{name} in {argv:?}");
    argv[at[0] + 1].clone()
}

// ------------------------------------------------------------------ permissions and arguments

#[tokio::test(flavor = "multi_thread")]
async fn a_read_only_task_runs_read_only_and_stores_the_report_totals_and_cli_session() {
    let f = fixture(&script(&[RECORD, INIT, RESULT]), MINUTE);
    f.st.settings.write().unwrap().cli_mode = CliMode::AcceptEdits; // the setting is for chat
    let mut i = f.input("look", ReadOnly);
    i.done_when = Some("A list exists".into());
    i.model = Some("claude-sonnet-5-5".into());
    let id = f.save(&i).unwrap().id;
    f.submit(&id);
    let t = f.reach(&id, Done).await;
    let a = f.argv("look");
    assert_eq!((flag(&a, "--permission-mode").as_str(), flag(&a, "--tools").as_str()), ("default", "Read,Glob,Grep"));
    assert_eq!((flag(&a, "--add-dir"), flag(&a, "--model").as_str()), (f.ws.clone(), "claude-sonnet-5-5"));
    assert!(!a.iter().any(|x| x.starts_with("--resume")));
    assert_eq!(f.dump("look", "stdin"), "look\n\nDo it\n\nDone when: A list exists");
    assert_eq!((t.stop_reason.as_deref(), t.rounds, t.tokens_in, t.tokens_out), (Some("end_turn"), 3, 14, 4));
    assert_eq!((t.cache_read, t.cache_created), (7, 2));
    assert_eq!(t.final_text.as_deref(), Some("All done, key ***."));
    assert!(t.started_at.is_some() && t.finished_at.is_some());
    assert_eq!(f.statuses(&id), [Queued, Running, Done]);
    assert_eq!(f.cli_id(&id).as_deref(), Some(CLI_ID));
    assert!(f.events.has_done() && f.st.runs.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_task_accepts_edits_in_its_one_folder_and_audits_them_as_the_task() {
    let f = fixture(&script(&[RECORD, INIT, WRITE, RESULT]), MINUTE);
    f.st.settings.write().unwrap().cli_mode = CliMode::ReadOnly;
    let id = f.start("edit", Edit);
    f.reach(&id, Done).await;
    let a = f.argv("edit");
    assert_eq!((flag(&a, "--permission-mode").as_str(), flag(&a, "--tools").as_str()), ("default", "Read,Glob,Grep,Edit,Write"));
    assert_eq!(flag(&a, "--add-dir"), f.ws, "the only folder");
    assert!(!a.iter().any(|x| x.contains("other") || x.contains("Bash") || x == "--model"), "{a:?}");
    assert_eq!(Path::new(f.dump("edit", "cwd").trim()), std::fs::canonicalize(&f.ws).unwrap());
    assert_eq!(f.statuses(&id), [Queued, Running, Done], "never waiting");

    let audit = f.st.audit.read_all().unwrap();
    let writes: Vec<_> = audit.iter().filter(|e| e.action == AuditAction::AgentWrite).collect();
    assert_eq!(writes.len(), 1);
    assert_eq!((writes[0].source_path.as_deref(), writes[0].target_path.as_deref()), (Some(format!("task:{id}").as_str()), Some("/work/a.txt")));
    assert!(!std::fs::read_to_string(f.st.audit.path()).unwrap().contains("FILE-CONTENT"));
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_and_run_is_refused_when_saving_submitting_and_starting() {
    let f = fixture(&script(&[RECORD, INIT, GATE, RESULT]), MINUTE);
    f.st.settings.write().unwrap().shell_enabled = false;
    let input = f.input("shell", EditAndRun);
    assert_eq!(f.save(&input).unwrap_err().detail.as_deref(), Some(TASK_CLI_NO_SHELL));
    f.st.settings.write().unwrap().backend = Backend::Api;
    let id = f.save(&input).unwrap().id;
    f.st.settings.write().unwrap().backend = Backend::ClaudeCode;
    let e = submit_task(&f.st, &id).unwrap_err();
    assert_eq!((e.code, e.detail.as_deref(), f.get(&id).status), (ErrorCode::EConfig, Some(TASK_CLI_NO_SHELL), Draft));

    // Queued under the API behind a task that holds the folder; the backend is the CLI again when its turn comes.
    let first = f.start("first", Edit);
    f.until("the first call", || f.called("first")).await;
    f.st.settings.write().unwrap().backend = Backend::Api;
    f.submit(&id);
    f.st.settings.write().unwrap().backend = Backend::ClaudeCode;
    f.go("first");
    f.reach(&first, Done).await;
    let t = f.reach(&id, Failed).await;
    assert_eq!((t.stop_reason.as_deref(), t.final_text), (Some("error:task_cli_no_shell"), None));
    assert!(!f.called("shell"), "no process was started");
}

// ------------------------------------------------------------------ ways to end

#[tokio::test(flavor = "multi_thread")]
async fn failures_store_only_the_error_code() {
    std::env::set_var("ANTHROPIC_API_KEY", FAKE_KEY);
    let auth = format!(r#"echo '{{"type":"result","is_error":true,"result":"{OUTPUT_MARK} not logged in {FAKE_KEY}","num_turns":1}}'"#);
    let http = format!(r#"echo '{{"type":"result","is_error":true,"result":"{OUTPUT_MARK} {FAKE_KEY}"}}'"#);
    let died = format!("echo '{OUTPUT_MARK} {FAKE_KEY}' >&2\nexit 3");
    for (tail, reason) in [(auth, "error:E_AUTH"), (http, "error:E_HTTP"), (died, "error:E_PROTOCOL")] {
        let f = fixture(&script(&[RECORD, INIT, &tail]), MINUTE);
        let id = f.start("bad", ReadOnly);
        let t = f.reach(&id, Failed).await;
        assert_eq!((t.stop_reason.as_deref(), t.final_text), (Some(reason), None));
        assert_eq!(f.statuses(&id), [Queued, Running, Failed]);
        assert!(!f.dump("bad", "env").contains(FAKE_KEY) && !f.dump("bad", "argv").contains(FAKE_KEY));
        // the whole database (chats and task records, and its write-ahead log) must not hold the key
        let db = f.tmp.path().join("data/agent/hermes.db");
        let record: String = rusqlite::Connection::open(&db).unwrap().query_row("SELECT data FROM tasks WHERE id = ?1", [&id], |r| r.get(0)).unwrap();
        let session = [db.clone(), db.with_extension("db-wal")].iter().filter_map(|p| std::fs::read(p).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()).collect::<String>();
        assert!(session.contains(&format!("task-{id}")), "the task chat is in the database");
        assert!(!record.contains(OUTPUT_MARK) && !record.contains(FAKE_KEY) && !session.contains(FAKE_KEY));
        let events = format!("{:?}{:?}", f.events.events.lock().unwrap(), f.updates.lock().unwrap());
        assert!(events.contains(OUTPUT_MARK) && !events.contains(FAKE_KEY), "{events}");
    }
    std::env::remove_var("ANTHROPIC_API_KEY");

    // No CLI at the configured path: the same error as in chat.
    let f = fixture("exit 0", MINUTE);
    f.st.settings.write().unwrap().cli_path = f.tmp.path().join("missing").display().to_string();
    let id = f.start("none", ReadOnly);
    assert_eq!(f.reach(&id, Failed).await.stop_reason.as_deref(), Some("error:E_CONFIG"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_time_limit_kills_the_cli_and_its_children() {
    let f = fixture(&script(&[RECORD, INIT, WRITE, HANG]), Duration::from_millis(1500));
    let mut i = f.input("slow", Edit);
    i.limits = Some(TaskLimits { max_minutes: 1, ..Default::default() });
    let id = f.save(&i).unwrap().id;
    f.submit(&id);
    let pids = f.pids("slow").await;
    let t = f.reach(&id, Stopped).await;
    assert_eq!((t.stop_reason.as_deref(), t.final_text), (Some("max_minutes"), None));
    f.until("the processes to be gone", || !pids.iter().any(|p| pid_alive(p))).await;
    assert_eq!(f.statuses(&id), [Queued, Running, Stopped]);
    assert_eq!(f.events.statuses().last(), Some(&RunState::Stopped));
    assert!(f.st.runs.lock().unwrap().is_empty());
}

/// The CLI cannot be held to them, so a run over both still ends as done.
#[tokio::test(flavor = "multi_thread")]
async fn round_and_token_limits_are_not_applied() {
    let f = fixture(&script(&[RECORD, INIT, &RESULT.replace("\"input_tokens\":5", "\"input_tokens\":90000")]), MINUTE);
    let mut i = f.input("many", ReadOnly);
    i.limits = Some(TaskLimits { max_rounds: 1, max_minutes: 1, max_tokens: 10_000 });
    let id = f.save(&i).unwrap().id;
    f.submit(&id);
    let t = f.reach(&id, Done).await;
    assert_eq!((t.rounds, t.tokens_in), (3, 90_009));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_stop_kills_the_cli_frees_the_folder_and_keeps_the_conversation() {
    let f = fixture(&script(&[RECORD, INIT, HANG]), MINUTE);
    let id = f.start("stopme", Edit);
    let pids = f.pids("stopme").await;
    f.until("the conversation id", || f.events.statuses().contains(&RunState::Streaming)).await;
    let next = f.start("next", Edit);
    assert_eq!(f.get(&next).status, Queued);
    let t = stop_task(&f.st, &id).unwrap();
    assert_eq!((t.status, t.stop_reason.as_deref()), (Stopped, Some("user")));
    f.until("the processes to be gone", || !pids.iter().any(|p| pid_alive(p))).await;
    f.reach(&next, Running).await;
    let t = f.get(&id);
    assert_eq!((t.status, t.stop_reason.as_deref()), (Stopped, Some("user")), "the aborted run did not touch the record");
    assert_eq!(f.statuses(&id), [Queued, Running, Stopped]);
    assert_eq!(f.cli_id(&id).as_deref(), Some(CLI_ID), "a re-run can resume");
    let pids = f.pids("next").await;
    stop_task(&f.st, &next).unwrap();
    f.until("the second pair to be gone", || !pids.iter().any(|p| pid_alive(p))).await;
}

// ------------------------------------------------------------------ session

#[tokio::test(flavor = "multi_thread")]
async fn a_rerun_and_a_chat_on_the_session_resume_the_cli_conversation() {
    let f = fixture(&script(&[RECORD, INIT, WRITE, RESULT]), MINUTE);
    let id = f.start("again", Edit);
    let first = f.reach(&id, Done).await;
    f.submit(&id);
    f.until("the second call", || f.called("Continue")).await;
    let second = f.reach(&id, Done).await;
    assert_ne!(first.run_id, second.run_id);
    let resume = format!("--resume={CLI_ID}");
    assert!(!f.argv("again").contains(&resume) && f.argv("Continue").contains(&resume));
    assert_eq!(f.dump("Continue", "stdin"), "Continue: previous run stopped because end_turn");

    // "Continue in Chat" is a normal chat run on the same session, not the task.
    let sink = CollectSink::default();
    let settings = f.st.settings();
    let r = run_cli_recorded(&cli_env(&f.st), &settings, RunKind::Interactive, &format!("task-{id}"), "chat", None, &sink, &Default::default()).await;
    assert!(r.outcome.ok && f.argv("chat").contains(&resume));
    let sources: Vec<_> = f.st.audit.read_all().unwrap().into_iter().filter(|e| e.action == AuditAction::AgentWrite).map(|e| e.source_path).collect();
    let task = Some(format!("task:{id}"));
    assert_eq!(sources, [task.clone(), task, None], "chat entries stay without a source");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_cli_conversation_a_rerun_gets_the_whole_request_again() {
    let f = fixture(&script(&[RECORD, INIT, RESULT]), MINUTE);
    let id = f.save(&f.input("switched", ReadOnly)).unwrap().id;
    // What an earlier run on the API backend leaves behind.
    f.st.sessions.save(&format!("task-{id}"), "", "m", &[json!({"role":"user","content":"switched"}), json!({"role":"assistant","content":"half"})]).unwrap();
    f.st.tasks.transition(&id, Queued, |_| {}).unwrap();
    f.st.tasks.transition(&id, Stopped, |t| t.stop_reason = Some("max_rounds".into())).unwrap();
    f.submit(&id);
    f.reach(&id, Done).await;
    let prompt = f.dump("switched", "stdin");
    assert!(prompt.starts_with("switched\n\nDo it\n\n") && prompt.contains("stopped because max_rounds"), "{prompt}");
    assert!(!f.argv("switched").iter().any(|a| a.starts_with("--resume")));
    assert!(f.st.sessions.get(&format!("task-{id}")).unwrap().unwrap().messages.len() > 3, "the earlier history is kept");
}

// ------------------------------------------------------------------ queue and folder lock

#[tokio::test(flavor = "multi_thread")]
async fn cli_tasks_share_the_two_slots_and_the_folder_lock() {
    let f = fixture(&script(&[RECORD, INIT, GATE, RESULT]), MINUTE);
    let w1 = f.start("w1", Edit);
    let w2 = f.start("w2", Edit);
    let r1 = f.start("r1", ReadOnly);
    let r2 = f.start("r2", ReadOnly);
    f.until("w1 and r1 to run", || f.called("w1") && f.called("r1")).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!f.called("w2") && !f.called("r2"));
    assert_eq!((f.get(&w2).status, f.get(&r2).status), (Queued, Queued));

    // A free slot goes past the writer whose folder is in use.
    f.go("r1");
    f.reach(&r1, Done).await;
    f.until("r2 to run", || f.called("r2")).await;
    f.go("r2");
    f.reach(&r2, Done).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(f.get(&w2).status == Queued && !f.called("w2"), "one writer per folder");

    // The backend is read at the start: changing it does not touch a run that is already going.
    f.st.settings.write().unwrap().backend = Backend::Api;
    f.go("w1");
    f.reach(&w1, Done).await;
    f.reach(&w2, Failed).await; // it starts on the API backend, which this host does not have
    assert!(!f.called("w2"));
}

#[tokio::test]
async fn a_task_stopped_by_the_quota_waits_and_then_continues() {
    let reset = chrono::Local::now().timestamp() + 2;
    let limit = format!(
        r#"echo '{{"type":"rate_limit_event","rate_limit_info":{{"status":"rejected","resetsAt":{reset},"rateLimitType":"five_hour"}}}}'
echo '{{"type":"result","is_error":true,"result":"limit","session_id":"{CLI_ID}"}}'"#
    );
    // The first call finds the quota used up; the ones after it succeed.
    let f = fixture(&script(&[RECORD, INIT, &format!("if [ ! -e \"$OUT/limited\" ]; then : > \"$OUT/limited\"\n{limit}\nexit 0\nfi"), RESULT]), MINUTE);
    let id = f.start("quota", ReadOnly);
    let done = f.reach(&id, Done).await;
    assert!(chrono::Local::now().timestamp() >= reset, "it did not wait for the reset");
    assert_eq!(f.statuses(&id), vec![Queued, Running, Failed, Queued, Running, Done]);
    assert_eq!(done.stop_reason.as_deref(), Some("end_turn"));
    // The second run resumes the same CLI conversation.
    assert!(f.argv("Continue").iter().any(|a| a == &format!("--resume={CLI_ID}")));
}
