//! Settings: defaults, validation and JSON persistence in the app config dir (outside the repo).
//! Secrets are never stored here (see secrets.rs).

use crate::error::{err, CmdResult};
use crate::hermes::endpoints;
use crate::model::*;
use std::path::{Path, PathBuf};

pub fn default_hermes_home() -> PathBuf {
    if cfg!(windows) {
        if let Some(d) = dirs::data_local_dir() {
            return d.join("hermes");
        }
    }
    dirs::home_dir().map(|h| h.join(".hermes")).unwrap_or_else(|| PathBuf::from(".hermes"))
}

pub fn default_endpoints() -> EndpointPaths {
    EndpointPaths {
        health: "/health".into(),
        models: "/v1/models".into(),
        chat_completions: "/v1/chat/completions".into(),
        sessions: "/api/sessions".into(),
        session_messages: "/api/sessions/{id}/messages".into(),
        jobs: "/api/jobs".into(),
        skills: "/v1/skills".into(),
        dash_status: "/api/status".into(),
        dash_sessions: "/api/sessions".into(),
        dash_session_messages: "/api/sessions/{id}/messages".into(),
        dash_cron: "/api/cron/jobs".into(),
        dash_skills: "/api/skills".into(),
        dash_memory: "/api/memory".into(),
    }
}

pub fn default_settings() -> AppSettings {
    let home = default_hermes_home().to_string_lossy().to_string();
    AppSettings {
        chat_provider: ChatProvider::Hermes,
        anthropic_model: crate::anthropic::DEFAULT_MODEL.into(),
        api_base_url: "http://127.0.0.1:8642".into(),
        dashboard_base_url: None,
        dashboard_auth: DashboardAuth { kind: DashboardAuthKind::None, name: None },
        allow_remote: false,
        hermes_home: home.clone(),
        profile: None,
        allowed_roots: vec![home],
        model: None,
        send_full_history: true,
        connect_timeout_secs: 10,
        stream_idle_timeout_secs: 120,
        theme: Theme::System,
        endpoints: default_endpoints(),
    }
}

/// Validate settings (URLs, endpoint paths, roots, timeouts). Returns the first problem.
pub fn validate(s: &AppSettings) -> CmdResult<()> {
    endpoints::validate_base_url(&s.api_base_url, s.allow_remote)?;
    if let Some(d) = &s.dashboard_base_url {
        if !d.trim().is_empty() {
            endpoints::validate_base_url(d, s.allow_remote)?;
        }
    }
    let e = &s.endpoints;
    for (name, p) in [
        ("health", &e.health), ("models", &e.models), ("chatCompletions", &e.chat_completions),
        ("sessions", &e.sessions), ("sessionMessages", &e.session_messages), ("jobs", &e.jobs),
        ("skills", &e.skills), ("dashStatus", &e.dash_status), ("dashSessions", &e.dash_sessions),
        ("dashSessionMessages", &e.dash_session_messages), ("dashCron", &e.dash_cron),
        ("dashSkills", &e.dash_skills), ("dashMemory", &e.dash_memory),
    ] {
        endpoints::validate_endpoint_path(p).map_err(|x| x.with_detail(format!("endpoint {name}")))?;
    }
    let am = s.anthropic_model.trim();
    if am.is_empty() || am.len() > 100 || !am.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '@')) {
        return Err(err(ErrorCode::EConfig, "anthropicModel is empty or has invalid characters"));
    }
    if s.hermes_home.trim().is_empty() {
        return Err(err(ErrorCode::EConfig, "hermesHome is empty"));
    }
    if let Some(p) = &s.profile {
        if p.is_empty() || p.contains(['/', '\\', ':']) || p == ".." || p == "." {
            return Err(err(ErrorCode::EConfig, "invalid profile name"));
        }
    }
    for r in &s.allowed_roots {
        validate_root(Path::new(r))?;
    }
    if s.connect_timeout_secs == 0 || s.connect_timeout_secs > 300 {
        return Err(err(ErrorCode::EConfig, "connectTimeoutSecs must be 1..300"));
    }
    if s.stream_idle_timeout_secs == 0 || s.stream_idle_timeout_secs > 3600 {
        return Err(err(ErrorCode::EConfig, "streamIdleTimeoutSecs must be 1..3600"));
    }
    Ok(())
}

/// An allowed root must be absolute and must not be a drive root or the home directory itself.
pub fn validate_root(root: &Path) -> CmdResult<()> {
    if root.as_os_str().is_empty() || !root.is_absolute() {
        return Err(err(ErrorCode::EConfig, format!("allowed root must be an absolute path: {}", root.display())));
    }
    let canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if canon.parent().is_none() {
        return Err(err(ErrorCode::EConfig, format!("allowed root is too broad (drive root): {}", root.display())));
    }
    if let Some(home) = dirs::home_dir() {
        let home_c = std::fs::canonicalize(&home).unwrap_or(home);
        if crate::fs_guard::same_path(&canon, &home_c) {
            return Err(err(ErrorCode::EConfig, format!("allowed root is too broad (home directory): {}", root.display())));
        }
    }
    Ok(())
}

/// Base directory for disk reads (HERMES_HOME or HERMES_HOME/profiles/{profile}).
pub fn effective_home(s: &AppSettings) -> PathBuf {
    let base = PathBuf::from(&s.hermes_home);
    match &s.profile {
        Some(p) if !p.is_empty() => base.join("profiles").join(p),
        _ => base,
    }
}

pub fn load(path: &Path) -> AppSettings {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<AppSettings>(&bytes).unwrap_or_else(|_| default_settings()),
        Err(_) => default_settings(),
    }
}

/// Persist settings atomically (temp file in the same dir + rename).
pub fn save(path: &Path, s: &AppSettings) -> CmdResult<()> {
    let dir = path.parent().ok_or_else(|| err(ErrorCode::EIo, "settings path has no parent"))?;
    std::fs::create_dir_all(dir).map_err(|e| crate::model::CommandError::io("create config dir", &e))?;
    let json = serde_json::to_vec_pretty(s).map_err(|e| err(ErrorCode::EIo, e.to_string()))?;
    crate::fs_guard::atomic_write(path, &json)
}
