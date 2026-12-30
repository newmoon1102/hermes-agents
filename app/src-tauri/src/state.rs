//! Shared application state (managed by Tauri, created in `setup` once the app dirs are known).

use crate::audit::AuditLog;
use crate::agent::approval::SessionAllow;
use crate::agent::RunHandle;
use crate::scheduler::SchedulerGate;
use crate::store::memory::FileMemoryStore;
use crate::store::schedules::ScheduleStore;
use crate::store::sessions::SqliteSessionStore;
use crate::store::skills::FileSkillStore;
use crate::tasks::{TaskControl, TaskStore};
use crate::model::AppSettings;
use crate::proposals::resolve::ApplyCtx;
use crate::proposals::service::ProposalService;
use crate::util::{system_clock, Clock};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

pub struct AppState {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    /// `<data_dir>/agent`: sessions, memories, skills, schedules (created at startup).
    pub agent_home: PathBuf,
    pub settings_path: PathBuf,
    pub settings: RwLock<AppSettings>,
    /// Held across read-modify-write of the settings (save, add workspace) so one update cannot overwrite another.
    pub settings_gate: std::sync::Mutex<()>,
    pub audit: Arc<AuditLog>,
    pub proposals: Mutex<ProposalService>,
    pub runs: Arc<Mutex<HashMap<String, RunHandle>>>,
    pub sessions: Arc<SqliteSessionStore>,
    pub memory: Arc<FileMemoryStore>,
    pub skills: Arc<FileSkillStore>,
    pub schedules: Arc<ScheduleStore>,
    pub tasks: Arc<TaskStore>,
    /// The task runner's hooks, installed once at startup (see `TaskControl`).
    pub task_control: OnceLock<Arc<dyn TaskControl>>,
    /// Cancels the Claude Code sign-in that is waiting, if one is.
    pub cli_login: std::sync::Mutex<Option<Arc<tokio::sync::Notify>>>,
    /// At most one scheduled run at a time (loop and run-now share it).
    pub scheduler_gate: Arc<SchedulerGate>,
    /// "Allow for this session" choices, per session id (memory only, never persisted).
    pub session_allow: Arc<SessionAllow>,
    pub clock: Clock,
}

impl AppState {
    pub fn new(config_dir: PathBuf, data_dir: PathBuf) -> Self {
        let agent_home = data_dir.join("agent");
        let settings_path = config_dir.join("settings.json");
        let settings = crate::settings::load(&settings_path);
        let audit = Arc::new(AuditLog::new(data_dir.join("audit").join("audit.jsonl")));
        let clock = system_clock();
        let proposals = ProposalService::new(data_dir.join("inbox"), audit.clone(), clock.clone());
        let tasks = Arc::new(TaskStore::new(agent_home.clone(), clock.clone()));
        // Best effort: an unwritable task file must not stop the app from starting.
        let _ = tasks.interrupt_active();
        AppState {
            config_dir,
            data_dir,
            agent_home: agent_home.clone(),
            settings_path,
            settings: RwLock::new(settings),
            settings_gate: std::sync::Mutex::new(()),
            audit,
            proposals: Mutex::new(proposals),
            runs: Arc::new(Mutex::new(HashMap::new())),
            sessions: Arc::new(SqliteSessionStore::new(agent_home.clone(), clock.clone())),
            memory: Arc::new(FileMemoryStore::new(agent_home.clone(), clock.clone())),
            skills: Arc::new(FileSkillStore::new(agent_home.clone(), clock.clone())),
            schedules: Arc::new(ScheduleStore::new(agent_home.clone(), clock.clone())),
            tasks,
            task_control: OnceLock::new(),
            cli_login: Default::default(),
            scheduler_gate: SchedulerGate::new(),
            session_allow: Arc::new(SessionAllow::new()),
            clock,
        }
    }

    pub fn settings(&self) -> AppSettings {
        self.settings.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn apply_ctx(&self) -> ApplyCtx {
        ApplyCtx::from_settings(&self.settings(), self.agent_home.clone(), self.clock.clone())
    }

    /// Read roots: the allowed workspace roots plus AGENT_HOME.
    pub fn read_roots(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.settings().allowed_roots.iter().map(PathBuf::from).collect();
        v.push(self.agent_home.clone());
        v
    }

    /// Paths the agent's write tools must never touch: config dir (settings.json), data dir (audit, inbox, agent home).
    pub fn protected_paths(&self) -> Vec<PathBuf> {
        vec![
            self.config_dir.clone(),
            self.data_dir.clone(),
            self.settings_path.clone(),
            self.audit.path().to_path_buf(),
            self.data_dir.join("inbox"),
        ]
    }

    pub fn proposals(&self) -> std::sync::MutexGuard<'_, ProposalService> {
        self.proposals.lock().unwrap_or_else(|p| p.into_inner())
    }
}
