//! When a task notification is due and what it says, with a fake notifier and a fake focus flag. Nothing here shows
//! that an OS displays a notification.

mod common;

use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use hermes_companion_lib::agent::{AgentEnv, AgentSink, NoProposals};
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::commands::settings::add_workspace;
use hermes_companion_lib::commands::tasks::{stop_task, submit_task};
use hermes_companion_lib::error::{err, CmdResult};
use hermes_companion_lib::model::{AppSettings, ErrorCode};
use hermes_companion_lib::state::AppState;
use hermes_companion_lib::tasks::notify::{notification_body, permission};
use hermes_companion_lib::tasks::{Notifier, NotifyPermission, TaskHost, TaskInput, TaskNotifier, TaskPermission, TaskRecord, TaskRunner, TaskStatus, TaskUpdate, TaskWaiting, TaskWaitingKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::plugin::PermissionState;
use TaskStatus::*;

const WINDOW: Duration = Duration::from_millis(400);
const REQUEST: &str = "REQUEST-MARK sk-ant-FAKEKEY";

struct FakeNotifier {
    enabled: AtomicBool,
    focused: AtomicBool,
    shown: Mutex<Vec<String>>,
}

impl Notifier for FakeNotifier {
    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }
    fn window_focused(&self) -> bool {
        self.focused.load(Ordering::SeqCst)
    }
    fn show(&self, body: &str) {
        self.shown.lock().unwrap().push(body.to_string());
    }
}

struct Fix {
    _tmp: tempfile::TempDir,
    st: AppState,
    ws: String,
    fake: Arc<FakeNotifier>,
    notifier: TaskNotifier,
}

fn fix() -> Fix {
    let tmp = tempfile::tempdir().unwrap();
    let st = AppState::new(tmp.path().join("config"), tmp.path().join("data"));
    let p = tmp.path().join("ws");
    std::fs::create_dir_all(&p).unwrap();
    let ws = add_workspace(&st, &p).unwrap();
    let fake = Arc::new(FakeNotifier { enabled: AtomicBool::new(true), focused: AtomicBool::new(false), shown: Mutex::default() });
    let notifier = TaskNotifier::with_window(st.tasks.clone(), fake.clone(), WINDOW);
    Fix { _tmp: tmp, st, ws, fake, notifier }
}

impl Fix {
    fn draft(&self, title: &str) -> String {
        let input = TaskInput {
            branch_mode: Default::default(),
            id: None,
            title: title.into(),
            request: REQUEST.into(),
            done_when: Some(REQUEST.into()),
            workspace: self.ws.clone(),
            model: None,
            skill: None,
            permission: TaskPermission::Edit,
            limits: None,
        };
        self.st.tasks.save_draft(&input, "user", &self.st.settings(), self.st.skills.as_ref()).unwrap().id
    }

    /// A running task.
    fn task(&self, title: &str) -> String {
        let id = self.draft(title);
        self.go(&id, Queued, None);
        self.go(&id, Running, None);
        id
    }

    /// Store the new status and report it as the runner does.
    fn go(&self, id: &str, to: TaskStatus, reason: Option<&str>) -> TaskRecord {
        let t = self
            .st
            .tasks
            .transition(id, to, |t| {
                t.stop_reason = reason.map(str::to_string);
                t.final_text = Some(REQUEST.into());
                if to == Waiting {
                    t.waiting = Some(TaskWaiting { kind: TaskWaitingKind::Approval, call_id: "c".into(), summary: REQUEST.into(), event: None });
                }
            })
            .unwrap();
        self.notifier.changed(&t);
        t
    }

    fn shown(&self) -> Vec<String> {
        self.fake.shown.lock().unwrap().clone()
    }
}

async fn window_over() {
    tokio::time::sleep(WINDOW + Duration::from_millis(250)).await;
}

#[tokio::test]
async fn waiting_and_every_end_but_a_user_stop_are_shown() {
    let f = fix();
    let cases = [
        (Waiting, None, Some("Cần bạn duyệt")),
        (Done, Some("end_turn"), Some("Đã xong")),
        (Failed, Some("error:E_AUTH"), Some("Gặp lỗi")),
        (Stopped, Some("max_rounds"), Some("Đã dừng do giới hạn")),
        (Stopped, Some("max_minutes"), Some("Đã dừng do giới hạn")),
        (Stopped, Some("max_tokens"), Some("Đã dừng do giới hạn")),
        (Stopped, Some("user"), None),
        (Interrupted, Some("app_closed"), None),
    ];
    for (i, (to, reason, state)) in cases.into_iter().enumerate() {
        let before = f.shown().len();
        let id = f.task(&format!("T{i}"));
        assert_eq!(f.shown().len(), before, "queued and running are silent");
        f.go(&id, to, reason);
        let expected: Vec<String> = state.map(|s| format!("T{i}: {s}")).into_iter().collect();
        assert_eq!(f.shown()[before..], expected, "{to:?} {reason:?}");
    }
}

#[tokio::test]
async fn a_question_asks_for_an_answer_and_not_for_an_approval() {
    let f = fix();
    let mut t = f.st.tasks.get(&f.task("T")).unwrap();
    t.status = Waiting;
    t.waiting = Some(TaskWaiting { kind: TaskWaitingKind::Question, call_id: "c".into(), summary: "?".into(), event: None });
    assert_eq!(notification_body(&t).as_deref(), Some("T: Cần bạn trả lời"));
}

#[tokio::test]
async fn nothing_while_the_window_is_focused_or_the_setting_is_off() {
    let f = fix();
    f.fake.focused.store(true, Ordering::SeqCst);
    f.go(&f.task("a"), Done, None);
    f.fake.focused.store(false, Ordering::SeqCst);
    f.fake.enabled.store(false, Ordering::SeqCst);
    f.go(&f.task("b"), Done, None);
    window_over().await;
    assert!(f.shown().is_empty(), "and it is not made up for later");
    f.fake.enabled.store(true, Ordering::SeqCst);
    f.go(&f.task("c"), Done, None);
    assert_eq!(f.shown(), ["c: Đã xong"]);
}

#[tokio::test]
async fn one_per_task_per_window_and_the_last_state_is_shown_when_it_ends() {
    let f = fix();
    let (a, b) = (f.task("a"), f.task("b"));
    f.go(&a, Waiting, None);
    f.go(&a, Running, None);
    f.go(&a, Waiting, None);
    f.go(&a, Running, None);
    f.go(&a, Done, None);
    f.go(&b, Done, None); // another task has its own window
    assert_eq!(f.shown(), ["a: Cần bạn duyệt", "b: Đã xong"]);
    window_over().await;
    assert_eq!(f.shown(), ["a: Cần bạn duyệt", "b: Đã xong", "a: Đã xong"]);
    window_over().await;
    assert_eq!(f.shown().len(), 3);
}

#[tokio::test]
async fn a_held_notification_is_dropped_when_it_is_no_longer_true_or_was_seen() {
    let f = fix();
    // Answered before the window ended.
    let a = f.task("a");
    f.go(&a, Waiting, None);
    f.go(&a, Running, None);
    f.go(&a, Waiting, None);
    f.go(&a, Running, None);
    // Stopped by the user before the window ended.
    let b = f.task("b");
    f.go(&b, Waiting, None);
    f.go(&b, Running, None);
    f.go(&b, Waiting, None);
    f.st.tasks.transition(&b, Stopped, |t| t.stop_reason = Some("user".into())).unwrap();
    // Ended while the user looked at the window.
    let c = f.task("c");
    f.go(&c, Waiting, None);
    f.go(&c, Running, None);
    f.fake.focused.store(true, Ordering::SeqCst);
    f.go(&c, Done, None);
    f.fake.focused.store(false, Ordering::SeqCst);
    window_over().await;
    assert_eq!(f.shown(), ["a: Cần bạn duyệt", "b: Cần bạn duyệt", "c: Cần bạn duyệt"]);
}

#[tokio::test]
async fn the_text_is_the_clipped_title_and_the_state_only() {
    let f = fix();
    let id = f.task(&format!("Việc\n{}\u{202e}", "ầ".repeat(100)));
    let t = f.go(&id, Waiting, None);
    let body = f.shown().pop().unwrap();
    let title = body.strip_suffix(": Cần bạn duyệt").unwrap();
    assert_eq!(title.chars().count(), 80);
    assert!(title.starts_with("Việc ầ") && title.ends_with('…'));
    for secret in ["REQUEST-MARK", "sk-ant", f.ws.as_str(), t.id.as_str(), "\n", "\u{202e}"] {
        assert!(!body.contains(secret), "{secret}: {body}");
    }
}

#[test]
fn permission_is_asked_only_when_it_is_open_and_wanted_and_never_panics() {
    use NotifyPermission::*;
    let none = || -> Option<PermissionState> { panic!("must not ask") };
    assert_eq!(permission(true, Some(PermissionState::Granted), none), Granted);
    assert_eq!(permission(true, Some(PermissionState::Denied), none), Denied);
    assert_eq!(permission(false, Some(PermissionState::Prompt), none), Unknown);
    assert_eq!(permission(true, Some(PermissionState::Prompt), || Some(PermissionState::Denied)), Denied);
    assert_eq!(permission(true, None, || Some(PermissionState::Granted)), Granted);
    assert_eq!(permission(true, None, || None), Unknown);
}

/// The real runner on a host that reports to the notifier. `port` is a server that never answers; without one the
/// run fails at once.
struct Host {
    settings: AppSettings,
    notifier: TaskNotifier,
    port: Option<u16>,
    home: std::path::PathBuf,
    audit: Arc<hermes_companion_lib::audit::AuditLog>,
}

impl TaskHost for Host {
    fn settings(&self) -> AppSettings {
        self.settings.clone()
    }
    fn env(&self, settings: AppSettings) -> CmdResult<AgentEnv> {
        let port = self.port.ok_or_else(|| err(ErrorCode::EAuth, "no key"))?;
        Ok(AgentEnv {
            cfg: AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(20) },
            key: "sk-ant-FAKE".into(),
            settings,
            agent_home: self.home.clone(),
            sessions: Arc::new(MemSessionStore::default()),
            memory: Arc::new(MemMemoryStore::default()),
            skills: Arc::new(MemSkillStore::default()),
            clock: Arc::new(chrono::Local::now),
            session_allow: Arc::default(),
            audit: self.audit.clone(),
            protected: vec![],
            brave_key: None,
            brave_base: None,
            github_key: None,
            github_bases: None,
            proposals: Arc::new(NoProposals),
        })
    }
    fn sink(&self, _: &str) -> Arc<dyn AgentSink> {
        Arc::new(common::CollectSink::default())
    }
    fn updated(&self, _: &TaskUpdate) {}
    fn status_changed(&self, t: &TaskRecord) {
        self.notifier.changed(t);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_runner_reports_a_failed_task_and_not_one_the_user_stopped() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    for (port, end, shown) in [(None, Failed, vec!["T: Gặp lỗi"]), (Some(silent.local_addr().unwrap().port()), Stopped, vec![])] {
        let f = fix();
        let host = Host { settings: f.st.settings(), notifier: f.notifier.clone(), port, home: f.st.agent_home.clone(), audit: f.st.audit.clone() };
        assert!(f.st.task_control.set(Arc::new(TaskRunner::new(f.st.tasks.clone(), f.st.runs.clone(), Arc::new(host)))).is_ok());
        let id = f.draft("T");
        submit_task(&f.st, &id).unwrap();
        let reach = |s: TaskStatus| {
            let (tasks, id) = (f.st.tasks.clone(), id.clone());
            async move {
                for _ in 0..1000 {
                    if tasks.get(&id).unwrap().status == s {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                panic!("never {s:?}");
            }
        };
        if end == Stopped {
            reach(Running).await;
            stop_task(&f.st, &id).unwrap();
        }
        reach(end).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(f.shown(), shown);
    }
}

/// The plugin is in the app: registered and pinned. The webview is NOT granted notification permissions: notifications
/// are emitted from Rust only.
#[test]
fn the_plugin_is_registered() {
    let read = |p: &str| std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(p)).unwrap();
    assert!(read("Cargo.toml").contains("tauri-plugin-notification = \"=2."));
    assert!(read("src/lib.rs").contains(".plugin(tauri_plugin_notification::init())"));
    assert!(!read("capabilities/default.json").contains("notification:"));
}
