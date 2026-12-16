//! Shared application state (managed by Tauri, created in `setup` once the app dirs are known).

use crate::audit::AuditLog;
use crate::hermes::client::ChatSink;
use crate::model::AppSettings;
use crate::proposals::resolve::ApplyCtx;
use crate::proposals::service::ProposalService;
use crate::util::{system_clock, Clock};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

pub struct StreamHandle {
    pub task: tauri::async_runtime::JoinHandle<()>,
    pub sink: Arc<dyn ChatSink>,
}

pub struct AppState {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub settings_path: PathBuf,
    pub settings: RwLock<AppSettings>,
    pub audit: Arc<AuditLog>,
    pub proposals: Mutex<ProposalService>,
    pub streams: Mutex<HashMap<String, StreamHandle>>,
    pub clock: Clock,
}

impl AppState {
    pub fn new(config_dir: PathBuf, data_dir: PathBuf) -> Self {
        let settings_path = config_dir.join("settings.json");
        let settings = crate::settings::load(&settings_path);
        let audit = Arc::new(AuditLog::new(data_dir.join("audit").join("audit.jsonl")));
        let clock = system_clock();
        let proposals = ProposalService::new(data_dir.join("inbox"), audit.clone(), clock.clone());
        AppState {
            config_dir,
            data_dir,
            settings_path,
            settings: RwLock::new(settings),
            audit,
            proposals: Mutex::new(proposals),
            streams: Mutex::new(HashMap::new()),
            clock,
        }
    }

    pub fn settings(&self) -> AppSettings {
        self.settings.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn apply_ctx(&self) -> ApplyCtx {
        ApplyCtx::from_settings(&self.settings(), self.clock.clone())
    }

    /// Read roots: HERMES_HOME (base and effective) plus the allowed roots.
    pub fn read_roots(&self) -> Vec<PathBuf> {
        let s = self.settings();
        let mut v = vec![PathBuf::from(&s.hermes_home), crate::settings::effective_home(&s)];
        v.extend(s.allowed_roots.iter().map(PathBuf::from));
        v
    }

    pub fn proposals(&self) -> std::sync::MutexGuard<'_, ProposalService> {
        self.proposals.lock().unwrap_or_else(|p| p.into_inner())
    }
}
