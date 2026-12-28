//! Runs queued tasks in the background, each as a normal agent run (`RunKind::Task`): registered in `AppState::runs`,
//! `agent:*` events with its run id, approvals and `ask_user` through the same registry, session `task-<id>`.
//! With the Claude Code CLI backend a task is one CLI turn instead (`run_cli_recorded`): the CLI applies edits itself,
//! so the task never waits for the user, and only `maxMinutes` is enforced (the CLI has no round or token limit and
//! reports its totals at the end). The backend is read when the run starts; a running task keeps the one it has.
//! At most `MAX_RUNNING` at a time, and one task that may change files per folder. The queue is in memory only.

use super::{check_permission, BranchMode, check_workspace, TaskControl, TaskCounters, TaskPermission, TaskRecord, TaskStatus, TaskStore, TaskUpdate, TaskWaiting, TaskWaitingKind};
use super::{STOP_MAX_MINUTES, STOP_MAX_ROUNDS, STOP_MAX_TOKENS, TASK_CLI_NO_SHELL, WAITING_EVENT_MAX};
use crate::agent::approval::{Approvals, SessionAllow};
use crate::agent::{check_invoked_skill, input_tokens, run_agent, to_wire, AgentEnv, AgentEvent, AgentSink, RunHandle, RunKind, RunParams, RunSummary};
use crate::cli::spawn::is_valid_cli_session_id;
use crate::cli::stream::mask_secrets;
use crate::cli::{run_cli_message, CliMessage, CliEnv, RecordedRun};
use crate::commands::agent::{model_ok, run_model, session_busy, settings_for_workspace, stop_run};
use crate::error::{err, redact, CmdResult};
use crate::fs_guard::is_within;
use crate::model::{AppSettings, Backend, CommandError, ErrorCode, RunState};
use crate::util::now_rfc3339;
use futures_util::FutureExt;
use serde_json::{Map, Value};
use std::sync::atomic::Ordering;
use std::collections::{HashMap, VecDeque};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Tasks that may run (or wait for the user) at the same time.
pub const MAX_RUNNING: usize = 2;
/// Shortest time between two `task:update` events of one task that only change counters.
pub const UPDATE_INTERVAL: Duration = Duration::from_millis(500);
const SUMMARY_MAX: usize = 300;

/// What the runner needs from the app. The Tauri implementation is in `commands::tasks`; tests bring their own.
pub trait TaskHost: Send + Sync {
    /// The current app settings.
    fn settings(&self) -> AppSettings;
    /// The environment of one run on `settings`, which the runner has already narrowed to the task.
    fn env(&self, settings: AppSettings) -> CmdResult<AgentEnv>;
    /// What a run on the Claude Code CLI backend records to. Default: this host has no CLI backend.
    fn cli_env(&self) -> CmdResult<CliEnv> {
        Err(err(ErrorCode::EConfig, "the Claude Code CLI backend is not available here"))
    }
    /// How long queued tasks must wait for the plan quota to come back. Default: no wait.
    fn quota_wait(&self) -> Option<Duration> {
        None
    }
    /// Where the `agent:*` events of a run go.
    fn sink(&self, run_id: &str) -> Arc<dyn AgentSink>;
    /// Send `task:update`.
    fn updated(&self, update: &TaskUpdate);
    /// The run changed the status of `t` (never called for a stop by the user). Must not block.
    fn status_changed(&self, _t: &TaskRecord) {}
    /// The first run of `t` made (`Ok`) or failed to make (`Err`) its own branch. For the audit log.
    fn branch_started(&self, _t: &TaskRecord, _branch: &str, _outcome: Result<(), &CommandError>) {}
    /// The first run of `t` made (`Ok`) or failed to make (`Err`) its own worktree `path`. For the audit log.
    fn worktree_started(&self, _t: &TaskRecord, _branch: &str, _path: &str, _outcome: Result<(), &CommandError>) {}
}

type Runs = Arc<Mutex<HashMap<String, RunHandle>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Stop reason of a task run that found the plan quota used up.
const LIMIT_REASON: &str = "error:cli_usage_limit";

/// A checked run, ready to start on one of the two backends.
enum Job {
    Api(Box<AgentEnv>, RunParams),
    Cli { env: CliEnv, settings: Box<AppSettings>, kind: RunKind, session_id: String, text: String, skill: Option<String>, model: Option<String> },
}

struct QueuedTask {
    id: String,
    session_id: String,
    /// The folder a write-capable task needs for itself; `None` for a read-only task.
    writes_in: Option<PathBuf>,
}

/// A task that holds a slot. Dropping the entry frees the slot and the folder.
struct LiveTask {
    sink: Arc<TaskSink>,
    writes_in: Option<PathBuf>,
    _permit: OwnedSemaphorePermit,
}

#[derive(Default)]
struct Schedule {
    queue: VecDeque<QueuedTask>,
    live: HashMap<String, LiveTask>,
}

struct Inner {
    tasks: Arc<TaskStore>,
    runs: Runs,
    host: Arc<dyn TaskHost>,
    slots: Arc<Semaphore>,
    schedule: Mutex<Schedule>,
    minute: Duration,
    /// A timer is already running to start the queue when the quota comes back.
    waking: std::sync::atomic::AtomicBool,
    /// Worktrees are made one at a time.
    worktree_gate: tokio::sync::Mutex<()>,
}

pub struct TaskRunner(Arc<Inner>);

impl TaskRunner {
    pub fn new(tasks: Arc<TaskStore>, runs: Runs, host: Arc<dyn TaskHost>) -> Self {
        Self::with_minute(tasks, runs, host, Duration::from_secs(60))
    }

    /// Test seam: `minute` is the length of one minute of `maxMinutes`.
    #[doc(hidden)]
    pub fn with_minute(tasks: Arc<TaskStore>, runs: Runs, host: Arc<dyn TaskHost>, minute: Duration) -> Self {
        TaskRunner(Arc::new(Inner { tasks, runs, host, slots: Arc::new(Semaphore::new(MAX_RUNNING)), schedule: Mutex::default(), minute, waking: Default::default(), worktree_gate: tokio::sync::Mutex::new(()) }))
    }
}

impl TaskControl for TaskRunner {
    fn queued(&self, id: &str) {
        let Ok(t) = self.0.tasks.get(id) else { return };
        if t.status != TaskStatus::Queued {
            return; // stopped again in the meantime
        }
        self.0.enqueue(t);
    }

    fn abort(&self, id: &str) {
        let live = {
            let mut s = lock(&self.0.schedule);
            s.queue.retain(|q| q.id != id);
            s.live.get(id).map(|l| l.sink.clone())
        };
        if let Some(sink) = live {
            // From here on the run cannot write the record, even while it is still winding down.
            sink.close();
            stop_run(&self.0.runs, &sink.run_id);
        }
    }

    fn changed(&self, task: &TaskRecord) {
        self.0.host.updated(&TaskUpdate::from(task));
    }
}

/// Frees the task's slot and folder once its run is really over (finished, or aborted and dropped).
struct Slot {
    inner: Arc<Inner>,
    id: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let ended = lock(&self.inner.schedule).live.remove(&self.id);
        drop(ended);
        self.inner.start_ready();
    }
}

impl Inner {
    fn enqueue(self: &Arc<Self>, t: TaskRecord) {
        // A task with a worktree of its own writes only there, so it does not wait for others in the repository.
        let folder = match t.branch_mode {
            BranchMode::Worktree => t.worktree.as_ref().map(PathBuf::from).unwrap_or_else(|| {
                crate::agent::git::task_worktree_path(std::path::Path::new(&t.workspace), &crate::agent::git::task_branch_name(&t.title, &t.id))
            }),
            _ => PathBuf::from(&t.workspace),
        };
        let writes_in = (t.permission != TaskPermission::ReadOnly).then(|| std::fs::canonicalize(&folder).unwrap_or(folder));
        lock(&self.schedule).queue.push_back(QueuedTask { id: t.id, session_id: t.session_id, writes_in });
        self.start_ready();
    }

    /// Start queued tasks, oldest first, while there are free slots. A task whose folder is in use is passed over
    /// and keeps its place.
    fn start_ready(self: &Arc<Self>) {
        if let Some(wait) = self.host.quota_wait() {
            // The tasks stay queued; they start when the quota is back.
            if !lock(&self.schedule).queue.is_empty() && !self.waking.swap(true, Ordering::SeqCst) {
                let inner = self.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(wait).await;
                    inner.waking.store(false, Ordering::SeqCst);
                    inner.start_ready();
                });
            }
            return;
        }
        let mut ready = Vec::new();
        {
            let mut s = lock(&self.schedule);
            while let Some(i) = s.queue.iter().position(|q| s.can_start(q)) {
                let Ok(permit) = self.slots.clone().try_acquire_owned() else { break };
                let Some(q) = s.queue.remove(i) else { break };
                let sink = TaskSink::new(self, &q.id);
                s.live.insert(q.id.clone(), LiveTask { sink: sink.clone(), writes_in: q.writes_in, _permit: permit });
                ready.push((Slot { inner: self.clone(), id: q.id }, q.session_id, sink));
            }
        }
        for (slot, session_id, sink) in ready {
            self.launch(slot, session_id, sink);
        }
    }

    fn launch(self: &Arc<Self>, slot: Slot, session_id: String, sink: Arc<TaskSink>) {
        let approvals = Arc::new(Approvals::new());
        // Start gate as in `start_run`: the run cannot end before its handle is registered.
        let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<bool>();
        let task = {
            let (inner, sink, approvals) = (self.clone(), sink.clone(), approvals.clone());
            tauri::async_runtime::spawn(async move {
                let slot = slot;
                let session_free = gate_rx.await.unwrap_or(false);
                inner.run(&slot.id, &sink, &approvals, session_free).await;
            })
        };
        let session_free = {
            let mut runs = lock(&self.runs);
            let free = !session_busy(&runs, &session_id);
            if free {
                runs.insert(sink.run_id.clone(), RunHandle { task, session_id, approvals, sink });
            }
            free
        };
        let _ = gate_tx.send(session_free);
    }

    async fn run(self: &Arc<Self>, id: &str, sink: &Arc<TaskSink>, approvals: &Approvals, session_free: bool) {
        // Read before Queued -> Running clears it.
        let previous_stop = self.tasks.get(id).ok().and_then(|t| t.stop_reason);
        let Some(t) = sink.start() else {
            lock(&self.runs).remove(&sink.run_id);
            return;
        };
        let mut t = t;
        let ready = if !session_free {
            Err(err(ErrorCode::EBusy, "this task's session already has a run in progress"))
        } else {
            match self.ensure_branch(&mut t).await {
                Ok(()) => self.prepare(&t, &sink.run_id, previous_stop),
                Err(e) => Err(e),
            }
        };
        let end = match ready {
            Err(e) => {
                let end = End::failed(&e);
                sink.emit(AgentEvent::Error(e));
                sink.emit(AgentEvent::Status(RunState::Error));
                end
            }
            Ok(job) => {
                let limit = self.minute * t.limits.max_minutes;
                let work = tokio::time::timeout(limit, job.run(sink.as_ref(), approvals));
                match AssertUnwindSafe(work).catch_unwind().await {
                    Ok(Ok(end)) => end,
                    // The run is already dropped here, and with it a CLI process and its children.
                    Ok(Err(_)) => {
                        approvals.clear();
                        sink.emit(AgentEvent::Status(RunState::Stopped));
                        End::stopped(STOP_MAX_MINUTES)
                    }
                    Err(_) => {
                        approvals.clear();
                        sink.emit(AgentEvent::Status(RunState::Error));
                        End { status: TaskStatus::Failed, reason: "error:internal".into(), final_text: None, usage: None }
                    }
                }
            }
        };
        // Unregistered first, so whoever sees the final status can start the session again at once.
        lock(&self.runs).remove(&sink.run_id);
        let out_of_quota = end.reason == LIMIT_REASON;
        sink.finish(end);
        // A run stopped by the plan quota goes back to the queue, when it is known how long to wait.
        if out_of_quota && self.host.quota_wait().is_some() {
            self.requeue(id);
        }
    }

    /// The end of a run that found the quota used up: queued again, to continue once it is back.
    fn requeue(self: &Arc<Self>, id: &str) {
        let Ok(t) = self.tasks.transition(id, TaskStatus::Queued, |_| {}) else { return };
        self.host.updated(&TaskUpdate::from(&t));
        self.enqueue(t);
    }

    /// A task that asked for its own branch gets it on its first run: from the current commit of the working
    /// folder's repository, before the agent starts. Later runs continue on whatever is checked out.
    async fn ensure_branch(&self, t: &mut TaskRecord) -> CmdResult<()> {
        if !t.branch_mode.makes_branch() || t.branch.is_some() || t.permission == TaskPermission::ReadOnly {
            return Ok(());
        }
        let settings = self.host.settings();
        check_workspace(&settings, &t.workspace)?;
        let name = crate::agent::git::task_branch_name(&t.title, &t.id);
        let dir = PathBuf::from(&t.workspace);
        if t.branch_mode == BranchMode::Worktree {
            // One at a time: git locks its own files, but a clear order beats a failed first run.
            let _gate = self.worktree_gate.lock().await;
            return match crate::agent::git::start_task_worktree(&dir, &name).await {
                Ok(path) => {
                    let shown = path.to_string_lossy().into_owned();
                    self.host.worktree_started(t, &name, &shown, Ok(()));
                    *t = self.tasks.set_worktree(&t.id, &name, &shown)?;
                    Ok(())
                }
                Err(e) => {
                    self.host.worktree_started(t, &name, &crate::agent::git::task_worktree_path(&dir, &name).to_string_lossy(), Err(&e));
                    Err(e)
                }
            };
        }
        match crate::agent::git::start_task_branch(&dir, &name).await {
            Ok(b) => {
                self.host.branch_started(t, &b, Ok(()));
                *t = self.tasks.set_branch(&t.id, &b)?;
                Ok(())
            }
            Err(e) => {
                self.host.branch_started(t, &name, Err(&e));
                Err(e)
            }
        }
    }

    /// Everything is checked again against the current settings, which may have changed while the task was queued.
    fn prepare(&self, t: &TaskRecord, run_id: &str, previous_stop: Option<String>) -> CmdResult<Job> {
        let settings = self.host.settings();
        check_workspace(&settings, &t.workspace)?;
        check_permission(&settings, t.permission)?;
        let mut settings = settings_for_workspace(settings, Some(&t.workspace))?;
        if let Some(w) = &t.worktree {
            // The run works in its worktree only. It must be the folder this task made below the working folder.
            let expected = crate::agent::git::task_worktree_path(std::path::Path::new(&t.workspace), t.branch.as_deref().unwrap_or(""));
            if std::path::Path::new(w) != expected || !expected.is_dir() {
                return Err(err(ErrorCode::EInvalidState, "the task's own working folder is missing; it must stay where the app made it"));
            }
            settings.allowed_roots = vec![w.clone()];
        }
        if settings.backend == Backend::ClaudeCode {
            return self.prepare_cli(t, settings, previous_stop);
        }
        settings.max_tool_rounds = t.limits.max_rounds;
        let model = run_model(&settings, t.model.as_deref())?;
        let mut env = self.host.env(settings)?;
        // "Allow for this session" lasts for this run only: neither a chat on the same session nor a re-run inherits it.
        env.session_allow = Arc::new(SessionAllow::new());
        if let Some(name) = &t.skill {
            check_invoked_skill(env.skills.as_ref(), name)?;
        }
        let has_history = env.sessions.load(&t.session_id)?.is_some_and(|m| !m.is_empty());
        let text = if has_history {
            continue_message(previous_stop.as_deref())
        } else {
            first_message(t)
        };
        let params = RunParams { attachments: Vec::new(), run_id: run_id.to_string(), session_id: t.session_id.clone(), kind: RunKind::Task(t.permission), text, model, invoked_skill: t.skill.clone() };
        Ok(Job::Api(Box::new(env), params))
    }

    /// As in chat, the CLI picks its own model unless the task names one.
    fn prepare_cli(&self, t: &TaskRecord, settings: AppSettings, previous_stop: Option<String>) -> CmdResult<Job> {
        if t.model.as_deref().is_some_and(|m| !model_ok(m)) {
            return Err(err(ErrorCode::EConfig, "model name has invalid characters"));
        }
        let env = self.host.cli_env()?;
        if let Some(name) = &t.skill {
            check_invoked_skill(env.skills.as_ref(), name)?;
        }
        let text = match env.sessions.get(&t.session_id)? {
            Some(s) if s.cli_session_id.as_deref().is_some_and(is_valid_cli_session_id) => continue_message(previous_stop.as_deref()),
            // Earlier runs left no CLI conversation to resume (API backend, or a failed resume): the CLI knows nothing yet.
            Some(s) if !s.messages.is_empty() => {
                format!("{}\n\nAn earlier run of this task stopped because {}. Its conversation is not available to you; check what is already done.", first_message(t), previous_stop.as_deref().unwrap_or("unknown"))
            }
            _ => first_message(t),
        };
        Ok(Job::Cli { env, settings: Box::new(settings), kind: RunKind::Task(t.permission), session_id: t.session_id.clone(), text, skill: t.skill.clone(), model: t.model.clone() })
    }
}

impl Job {
    async fn run(&self, sink: &dyn AgentSink, approvals: &Approvals) -> End {
        match self {
            Job::Api(env, params) => match run_agent(env, params, sink, approvals).await {
                Ok(summary) => End::from_summary(summary, &env.key),
                Err(e) => End::failed(&e),
            },
            Job::Cli { env, settings, kind, session_id, text, skill, model } => {
                End::from_cli(run_cli_message(env, settings, *kind, session_id, CliMessage { text, skill: skill.as_deref(), model: model.as_deref(), ..Default::default() }, sink, approvals).await)
            }
        }
    }
}

impl Schedule {
    /// Not while the previous run of the same task is still winding down, and not while another task may change files
    /// in the same folder (or one inside the other).
    fn can_start(&self, q: &QueuedTask) -> bool {
        let folder_free = q.writes_in.as_ref().is_none_or(|a| self.live.values().filter_map(|l| l.writes_in.as_ref()).all(|b| !is_within(a, b) && !is_within(b, a)));
        folder_free && !self.live.contains_key(&q.id)
    }
}

/// The title comes first, so it also names the session.
fn first_message(t: &TaskRecord) -> String {
    let done = t.done_when.as_ref().map(|d| format!("\n\nDone when: {d}")).unwrap_or_default();
    let branch = t.worktree.as_ref().and(t.branch.as_ref()).map(|b| format!("\n\nYou are working in your own git worktree on the new branch {b}, made for this task. It is a separate working folder of the repository: the user's own folder and other tasks are not touched, and uncommitted changes of the user are not in it. Commit your work there with git_commit when it is done (the user approves each commit). Never delete the folder.")).or_else(|| t.branch.as_ref().map(|b| format!("\n\nYou are working on the new git branch {b}, made for this task. Commit your work there with git_commit when it is done (the user approves each commit)."))).unwrap_or_default();
    format!("{}\n\n{}{done}{branch}", t.title, t.request)
}

fn continue_message(previous_stop: Option<&str>) -> String {
    format!("Continue: previous run stopped because {}", previous_stop.unwrap_or("unknown"))
}

/// How a run ended, as recorded.
struct End {
    status: TaskStatus,
    reason: String,
    final_text: Option<String>,
    /// Final rounds and token totals, when the run got far enough to report them.
    usage: Option<TaskCounters>,
}

impl End {
    fn stopped(reason: &str) -> Self {
        End { status: TaskStatus::Stopped, reason: reason.into(), final_text: None, usage: None }
    }

    /// Only the error code (or our own marker) is stored; messages and details can quote response bodies.
    fn failed(e: &CommandError) -> Self {
        let marker = e.detail.as_deref().filter(|d| *d == TASK_CLI_NO_SHELL).map(str::to_string);
        let marker = marker.or_else(|| crate::cli::quota::reset_of(e.detail.as_deref()).map(|_| crate::cli::quota::LIMIT_MARK.to_string()));
        let code = marker.or_else(|| serde_json::to_value(e.code).ok().and_then(|v| v.as_str().map(str::to_string))).unwrap_or_else(|| "internal".into());
        End { status: TaskStatus::Failed, reason: format!("error:{code}"), final_text: None, usage: None }
    }

    /// The totals come from the CLI's `result` event; what it does not report stays 0.
    fn from_cli(r: RecordedRun) -> Self {
        let o = r.outcome;
        let usage = Some(totals(o.num_turns.unwrap_or(0), o.usage.as_ref().and_then(Value::as_object).unwrap_or(&Map::new())));
        let end = match r.error {
            Some(e) => End::failed(&e),
            None if !o.ok => End::failed(&err(ErrorCode::EProtocol, "the Claude Code run did not complete")),
            None => {
                let final_text = Some(mask_secrets(&o.final_text)).filter(|t| !t.trim().is_empty());
                End { status: TaskStatus::Done, reason: "end_turn".into(), final_text, usage: None }
            }
        };
        End { usage, ..end }
    }

    fn from_summary(s: RunSummary, key: &str) -> Self {
        let usage = Some(totals(s.rounds, s.usage.as_ref().and_then(Value::as_object).unwrap_or(&Map::new())));
        let end = match s.stop_reason.as_str() {
            "round_limit" => End::stopped(STOP_MAX_ROUNDS),
            "token_limit" => End::stopped(STOP_MAX_TOKENS),
            reason => {
                let text = redact(&s.final_text, Some(key));
                let final_text = Some(text).filter(|t| !t.trim().is_empty());
                if matches!(reason, "end_turn" | "stop_sequence") {
                    End { status: TaskStatus::Done, reason: reason.into(), final_text, usage: None }
                } else {
                    // The reply was cut off or refused, or the history no longer fits: the task is not done.
                    let code: String = reason.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(40).collect();
                    End { status: TaskStatus::Failed, reason: format!("error:{code}"), final_text, usage: None }
                }
            }
        };
        End { usage, ..end }
    }
}

/// The counters of a run from its summed API usage; missing fields count as 0.
fn totals(rounds: u32, usage: &Map<String, Value>) -> TaskCounters {
    let n = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    TaskCounters {
        rounds,
        tokens_in: input_tokens(usage),
        tokens_out: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_created: n("cache_creation_input_tokens"),
    }
}

#[derive(Default)]
struct SinkState {
    /// The run may no longer touch the record.
    closed: bool,
    waiting: bool,
    totals: TaskCounters,
    max_tokens: u64,
    sent_at: Option<Instant>,
    /// The newest counter update held back by the throttle. A timer is running while this is `Some`.
    held: Option<TaskUpdate>,
}

/// The sink of a task run: forwards every event and keeps the task record in step with the run. The state lock is
/// held across each record change and its `task:update`, so `close` is a clean cut.
struct TaskSink {
    me: Weak<TaskSink>,
    id: String,
    run_id: String,
    tasks: Arc<TaskStore>,
    host: Arc<dyn TaskHost>,
    inner: Arc<dyn AgentSink>,
    state: Mutex<SinkState>,
}

impl TaskSink {
    fn new(runner: &Inner, id: &str) -> Arc<Self> {
        let run_id = uuid::Uuid::new_v4().to_string();
        Arc::new_cyclic(|me| TaskSink {
            me: me.clone(),
            id: id.to_string(),
            inner: runner.host.sink(&run_id),
            run_id,
            tasks: runner.tasks.clone(),
            host: runner.host.clone(),
            state: Mutex::default(),
        })
    }

    fn close(&self) {
        lock(&self.state).closed = true;
    }

    /// Change the status unless the sink is closed. A refused or failed change is not fatal for the run.
    fn transition(&self, st: &mut SinkState, to: TaskStatus, edit: impl FnOnce(&mut TaskRecord)) -> Option<TaskRecord> {
        if st.closed {
            return None;
        }
        let t = self.tasks.transition(&self.id, to, edit).ok()?;
        st.held = None;
        st.sent_at = Some(Instant::now());
        self.host.updated(&TaskUpdate::from(&t));
        self.host.status_changed(&t);
        Some(t)
    }

    /// Queued -> Running. `None` when the task was stopped before it started.
    fn start(&self) -> Option<TaskRecord> {
        let mut st = lock(&self.state);
        let t = self.transition(&mut st, TaskStatus::Running, |t| t.run_id = Some(self.run_id.clone()))?;
        st.max_tokens = t.limits.max_tokens;
        Some(t)
    }

    fn wait(&self, kind: TaskWaitingKind, call_id: &str, summary: &str, ev: &AgentEvent) {
        let (_, event) = to_wire(&self.run_id, &now_rfc3339(), ev);
        let event = Some(event).filter(|e| e.to_string().len() <= WAITING_EVENT_MAX);
        let waiting = TaskWaiting { kind, call_id: call_id.to_string(), summary: summary.chars().take(SUMMARY_MAX).collect(), event };
        let mut st = lock(&self.state);
        st.waiting = self.transition(&mut st, TaskStatus::Waiting, |t| t.waiting = Some(waiting)).is_some();
    }

    /// The user answered: Waiting -> Running.
    fn resume(&self) {
        let mut st = lock(&self.state);
        if std::mem::take(&mut st.waiting) {
            self.transition(&mut st, TaskStatus::Running, |_| {});
        }
    }

    fn finish(&self, end: End) {
        let mut st = lock(&self.state);
        self.transition(&mut st, end.status, |t| {
            t.stop_reason = Some(end.reason);
            t.final_text = end.final_text;
            if let Some(u) = end.usage {
                t.set_counters(u);
            }
        });
        st.closed = true;
    }

    /// Send a counter update now, or hold it until `UPDATE_INTERVAL` after the last one.
    fn send_throttled(&self, st: &mut SinkState, update: TaskUpdate) {
        let wait = st.sent_at.map_or(Duration::ZERO, |at| UPDATE_INTERVAL.saturating_sub(at.elapsed()));
        if wait.is_zero() {
            st.held = None;
            st.sent_at = Some(Instant::now());
            self.host.updated(&update);
        } else if st.held.replace(update).is_none() {
            let me = self.me.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(wait).await;
                let Some(sink) = me.upgrade() else { return };
                let mut st = lock(&sink.state);
                if !st.closed {
                    if let Some(u) = st.held.take() {
                        sink.send_throttled(&mut st, u);
                    }
                }
            });
        }
    }
}

impl AgentSink for TaskSink {
    fn emit(&self, ev: AgentEvent) {
        match &ev {
            AgentEvent::Approval { call_id, summary, .. } => self.wait(TaskWaitingKind::Approval, call_id, summary, &ev),
            AgentEvent::Question { call_id, question, .. } => self.wait(TaskWaitingKind::Question, call_id, question, &ev),
            AgentEvent::Status(RunState::Streaming) => self.resume(),
            _ => {}
        }
        self.inner.emit(ev);
    }

    fn progress(&self, rounds: u32, usage: &Map<String, Value>) -> bool {
        let now = totals(rounds, usage);
        let mut st = lock(&self.state);
        if !st.closed && st.totals != now {
            st.totals = now;
            if let Ok(t) = self.tasks.set_counters(&self.id, now) {
                self.send_throttled(&mut st, TaskUpdate::from(&t));
            }
        }
        now.tokens_in + now.tokens_out < st.max_tokens
    }
}
