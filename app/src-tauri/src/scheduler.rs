//! Scheduler (contract section 9). The core (`due_schedules`, `skip_missed`, `tick`, `run_and_record`) is plain
//! async Rust over an injected clock, store and runner future, so tests need no Tauri. The Tauri part
//! (`launch_scheduled`, `spawn`) starts real read-only agent runs (on the Claude Code CLI when that backend is selected) (`RunKind::Scheduled`: no write or shell tools,
//! no approvals).

use crate::agent::approval::Approvals;
use crate::agent::{run_agent, AgentEnv, AgentEvent, AgentSink, RunHandle, RunKind, RunParams, RunSummary};
use crate::anthropic::AnthropicConfig;
use crate::commands::agent::{api_key_for, run_model, TauriSink};
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::state::AppState;
use crate::store::schedules::{next_run, ScheduleStore};
use crate::util::Clock;
use chrono::{DateTime, Local, TimeZone};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// The loop wakes up this often.
pub const TICK_SECS: u64 = 30;
/// Overall wall-clock limit of one scheduled run.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(600);

/// Single-flight gate shared by the loop and `schedule_run_now`: at most one scheduled run at a time.
#[derive(Default)]
pub struct SchedulerGate {
    busy: AtomicBool,
}

/// Held while a scheduled run is active; dropping it frees the gate.
pub struct GateToken(Arc<SchedulerGate>);

impl Drop for GateToken {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::SeqCst);
    }
}

impl SchedulerGate {
    pub fn new() -> Arc<Self> {
        Arc::new(SchedulerGate::default())
    }

    pub fn try_acquire(self: &Arc<Self>) -> Option<GateToken> {
        if self.busy.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            Some(GateToken(self.clone()))
        } else {
            None
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
}

/// Result of one scheduled run, as recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct RunReport {
    pub schedule_id: String,
    pub ok: bool,
    /// Output file name (`<yyyymmddThhmmss>.md`) when the run succeeded.
    pub file: Option<String>,
    pub error: Option<String>,
}

/// Enabled schedules whose `nextRunAt` is at or before `now`.
pub fn due_schedules(all: &[Schedule], now: &DateTime<Local>) -> Vec<Schedule> {
    all.iter()
        .filter(|s| s.enabled)
        .filter(|s| {
            s.next_run_at
                .as_deref()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t <= *now)
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

/// Startup: schedules that came due while the app was closed are NOT run; their `nextRunAt` moves to the next
/// slot after now. Returns how many were moved.
pub fn skip_missed(store: &ScheduleStore, clock: &Clock) -> CmdResult<usize> {
    let now = clock();
    let mut n = 0;
    for s in due_schedules(&store.list()?, &now) {
        // Keeps lastRunAt/lastStatus/lastError as they were.
        store.set_next_run(&s.id, next_run(&s, &now))?;
        n += 1;
    }
    Ok(n)
}

fn next_after(s: &Schedule, now: &DateTime<Local>) -> Option<DateTime<Local>> {
    if s.enabled {
        next_run(s, now)
    } else {
        None
    }
}

/// Save the run output (on success) and update lastRunAt/lastStatus/lastError/nextRunAt (next is computed from now,
/// so missed slots are never back-filled).
pub fn record_outcome(store: &ScheduleStore, clock: &Clock, s: &Schedule, result: CmdResult<String>) -> RunReport {
    let now = clock();
    let (mut file, mut error) = (None, None);
    let retry = result.as_ref().err().and_then(|e| crate::cli::quota::reset_of(e.detail.as_deref()));
    match result {
        Ok(text) => {
            let body = if text.trim().is_empty() { "(the run produced no text)".to_string() } else { text };
            match store.write_run(&s.id, &body) {
                Ok(f) => file = Some(f),
                Err(e) => error = Some(format!("could not save the output: {}", e.message)),
            }
        }
        Err(e) => {
            // The list of results gets an entry for the failure, with the provider's own detail (the table line stays short).
            let _ = store.write_failed_run(&s.id, &e);
            error = Some(match e.detail.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
                // The person reads this line; the reset time is the schedule's next run.
                _ if retry.is_some() => "Đã hết hạn mức gói Claude; sẽ chạy lại khi hạn mức được đặt lại.".to_string(),
                Some(d) => format!("{} ({})", e.message, d),
                None => e.message,
            });
        }
    }
    let status = if error.is_none() { ScheduleStatus::Ok } else { ScheduleStatus::Error };
    // A run refused for lack of quota is tried again a minute after the quota comes back.
    let again = retry.filter(|_| s.enabled).and_then(|at| Local.timestamp_opt(at + 60, 0).single()).filter(|t| *t > now);
    if let Err(e) = store.record_run(&s.id, &now, status, error.clone(), again.or_else(|| next_after(s, &now))) {
        error = Some(error.map(|x| format!("{x}; ")).unwrap_or_default() + &format!("could not record the run: {}", e.message));
    }
    RunReport { schedule_id: s.id.clone(), ok: error.is_none(), file, error }
}

/// Await `run` (a future producing the final text) under `timeout`, then record the outcome.
/// Dropping `run` on timeout is what cancels it.
pub async fn run_and_record<Fut>(store: &ScheduleStore, clock: &Clock, s: &Schedule, timeout: Duration, run: Fut) -> RunReport
where
    Fut: Future<Output = CmdResult<String>>,
{
    let result = match tokio::time::timeout(timeout, run).await {
        Ok(r) => r,
        Err(_) => Err(err(ErrorCode::ETimeout, format!("timed out after {} minutes", (timeout.as_secs() / 60).max(1)))),
    };
    record_outcome(store, clock, s, result)
}

/// One scheduler tick. Does nothing when schedules are disabled or a scheduled run is active. Otherwise runs every
/// due schedule one after another; a failing run is recorded and the next due schedule still runs.
pub async fn tick<F, Fut>(
    store: &ScheduleStore,
    clock: &Clock,
    gate: &Arc<SchedulerGate>,
    schedules_enabled: bool,
    timeout: Duration,
    runner: F,
) -> CmdResult<Vec<RunReport>>
where
    F: Fn(Schedule) -> Fut,
    Fut: Future<Output = CmdResult<String>>,
{
    if !schedules_enabled {
        return Ok(Vec::new());
    }
    let Some(_token) = gate.try_acquire() else { return Ok(Vec::new()) };
    let due = due_schedules(&store.list()?, &clock());
    let mut reports = Vec::new();
    for s in due {
        let fut = runner(s.clone());
        reports.push(run_and_record(store, clock, &s, timeout, fut).await);
    }
    Ok(reports)
}

// ------------------------------------------------------------------ Tauri side

/// Stops the run when dropped while it is still registered (timeout or cancelled caller).
struct AbortOnDrop {
    app: AppHandle,
    run_id: String,
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        let st = self.app.state::<AppState>();
        let h = st.runs.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.run_id);
        if let Some(h) = h {
            h.task.abort();
            h.sink.emit(AgentEvent::Status(RunState::Stopped));
        }
    }
}

/// A scheduled agent run that was started and can be awaited.
pub struct ScheduledRun {
    pub started: AgentStarted,
    rx: tokio::sync::oneshot::Receiver<CmdResult<RunSummary>>,
    _abort: AbortOnDrop,
}

impl ScheduledRun {
    /// Wait for the run and return its final text.
    pub async fn finish(self) -> CmdResult<String> {
        match self.rx.await {
            Ok(Ok(s)) => Ok(s.final_text),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(err(ErrorCode::ECancelled, "the run was stopped")),
        }
    }
}

/// One scheduled run on the Claude Code CLI backend: read-only whatever `cliMode` says, new session, final text
/// returned (an error result is returned as `Err`). Shared by `launch_scheduled` and the tests.
pub async fn run_cli_scheduled(env: &crate::cli::CliEnv, settings: &AppSettings, session_id: &str, prompt: &str, sink: &dyn AgentSink) -> CmdResult<RunSummary> {
    // Nothing is started while the quota is known to be used up.
    if let Some(at) = crate::cli::quota::blocked_until(&env.agent_home, &env.clock) {
        return Err(err(ErrorCode::ELimit, "the Claude plan usage limit is reached").with_detail(format!("{}:{at}", crate::cli::quota::LIMIT_MARK)));
    }
    let r = crate::cli::run_cli_recorded(env, settings, RunKind::Scheduled, session_id, prompt, None, sink, &Approvals::new()).await;
    match r.error {
        Some(e) => Err(e),
        None if !r.outcome.ok => Err(err(ErrorCode::EProtocol, "the Claude Code run did not complete")),
        None => Ok(RunSummary { stop_reason: "end_turn".into(), rounds: 1, final_text: r.outcome.final_text, usage: None }),
    }
}

/// Start `s.prompt` as a read-only `RunKind::Scheduled` run in a new session. Events are the normal `agent:*`
/// events, and the run is registered in `state.runs` so it can be stopped like any other.
pub fn launch_scheduled(app: &AppHandle, s: &Schedule) -> CmdResult<ScheduledRun> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    if settings.backend == Backend::ClaudeCode {
        return launch_scheduled_cli(app, s, settings);
    }
    let key = api_key_for(&settings)?;
    let model = run_model(&settings, None)?;
    let run_id = uuid::Uuid::new_v4().to_string();
    let session_id = uuid::Uuid::new_v4().to_string();
    let env = AgentEnv {
        cfg: AnthropicConfig::from_settings(&settings),
        key,
        agent_home: state.agent_home.clone(),
        settings,
        sessions: state.sessions.clone(),
        memory: state.memory.clone(),
        skills: state.skills.clone(),
        clock: state.clock.clone(),
        session_allow: state.session_allow.clone(),
        audit: state.audit.clone(),
        protected: state.protected_paths(),
        // Scheduled runs never get web_search or ask_user.
        brave_key: None,
        brave_base: None,
        github_key: None,
        github_bases: None,
        proposals: std::sync::Arc::new(crate::agent::NoProposals),
    };
    let params = RunParams { attachments: Vec::new(), run_id: run_id.clone(), session_id: session_id.clone(), kind: RunKind::Scheduled, text: s.prompt.clone(), model, invoked_skill: None };
    let sink: Arc<dyn AgentSink> = Arc::new(TauriSink { app: app.clone(), run_id: run_id.clone() });
    let approvals = Arc::new(Approvals::new());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();
    let task = {
        let (app2, sink2, approvals2, run_id2) = (app.clone(), sink.clone(), approvals.clone(), run_id.clone());
        tauri::async_runtime::spawn(async move {
            let _ = gate_rx.await;
            let r = run_agent(&env, &params, sink2.as_ref(), approvals2.as_ref()).await;
            app2.state::<AppState>().runs.lock().unwrap_or_else(|p| p.into_inner()).remove(&run_id2);
            let _ = tx.send(r);
        })
    };
    state.runs.lock().unwrap_or_else(|p| p.into_inner()).insert(run_id.clone(), RunHandle { task, session_id: session_id.clone(), approvals, sink });
    let _ = gate_tx.send(());
    Ok(ScheduledRun { started: AgentStarted { run_id: run_id.clone(), session_id }, rx, _abort: AbortOnDrop { app: app.clone(), run_id } })
}

/// CLI flavour of `launch_scheduled`: no API key, same registry entry and `agent:*` events.
fn launch_scheduled_cli(app: &AppHandle, s: &Schedule, settings: AppSettings) -> CmdResult<ScheduledRun> {
    let state = app.state::<AppState>();
    let run_id = uuid::Uuid::new_v4().to_string();
    let session_id = uuid::Uuid::new_v4().to_string();
    let sink: Arc<dyn AgentSink> = Arc::new(TauriSink { app: app.clone(), run_id: run_id.clone() });
    let approvals = Arc::new(Approvals::new());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();
    let prompt = s.prompt.clone();
    let task = {
        let (app2, sink2, run_id2, session2) = (app.clone(), sink.clone(), run_id.clone(), session_id.clone());
        tauri::async_runtime::spawn(async move {
            let _ = gate_rx.await;
            let st = app2.state::<AppState>();
            let env = crate::cli::CliEnv { on_limit: Some(crate::commands::tasks::limit_notice(app2.clone())), ..crate::cli::CliEnv::of(&st) };
            let r = run_cli_scheduled(&env, &settings, &session2, &prompt, sink2.as_ref()).await;
            st.runs.lock().unwrap_or_else(|p| p.into_inner()).remove(&run_id2);
            let _ = tx.send(r);
        })
    };
    state.runs.lock().unwrap_or_else(|p| p.into_inner()).insert(run_id.clone(), RunHandle { task, session_id: session_id.clone(), approvals, sink });
    let _ = gate_tx.send(());
    Ok(ScheduledRun { started: AgentStarted { run_id: run_id.clone(), session_id }, rx, _abort: AbortOnDrop { app: app.clone(), run_id } })
}

/// Start the scheduler loop (called from `setup`).
pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        {
            let st = app.state::<AppState>();
            let _ = skip_missed(&st.schedules, &st.clock);
        }
        loop {
            tokio::time::sleep(Duration::from_secs(TICK_SECS)).await;
            let (store, clock, gate, enabled) = {
                let st = app.state::<AppState>();
                (st.schedules.clone(), st.clock.clone(), st.scheduler_gate.clone(), st.settings().schedules_enabled)
            };
            let app2 = app.clone();
            let _ = tick(&store, &clock, &gate, enabled, RUN_TIMEOUT, move |s| {
                let app3 = app2.clone();
                async move { launch_scheduled(&app3, &s)?.finish().await }
            })
            .await;
        }
    });
}
