//! Settings: defaults, validation and JSON persistence in the app config dir (outside the repo).
//! Secrets are never stored here (see secrets.rs).

use crate::error::{err, CmdResult};
use crate::model::*;
use std::path::Path;

pub fn default_settings() -> AppSettings {
    AppSettings {
        anthropic_model: crate::anthropic::DEFAULT_MODEL.into(),
        provider: Provider::Anthropic,
        fpt_base_url: "https://mkp-api.fptcloud.com".into(),
        fpt_model: "Llama-3.3-70B-Instruct".into(),
        allowed_roots: Vec::new(),
        shell_enabled: true,
        shell_timeout_secs: 60,
        shell_sandbox: false,
        sandbox_engine: "docker".into(),
        sandbox_image: String::new(),
        sandbox_network: false,
        sandbox_memory_mb: 1024,
        max_tool_rounds: 25,
        connect_timeout_secs: 10,
        stream_idle_timeout_secs: 120,
        inject_memory: true,
        schedules_enabled: true,
        web_fetch_enabled: true,
        web_search_enabled: true,
        context_budget_tokens: 150_000,
        notify_tasks: true,
        task_cache_1h: true,
        theme: Theme::System,
        backend: Backend::Api,
        cli_mode: CliMode::ReadOnly,
        cli_path: String::new(),
    }
}

/// Validate settings (model name, roots, bounds). Returns the first problem.
pub fn validate(s: &AppSettings) -> CmdResult<()> {
    let am = s.anthropic_model.trim();
    if am.is_empty() || am.len() > 100 || !am.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '@')) {
        return Err(err(ErrorCode::EConfig, "anthropicModel is empty or has invalid characters"));
    }
    for r in &s.allowed_roots {
        validate_root(Path::new(r))?;
    }
    if !(1..=300).contains(&s.shell_timeout_secs) {
        return Err(err(ErrorCode::EConfig, "shellTimeoutSecs must be 1..300"));
    }
    validate_sandbox(s)?;
    if !(1..=100).contains(&s.max_tool_rounds) {
        return Err(err(ErrorCode::EConfig, "maxToolRounds must be 1..100"));
    }
    if s.connect_timeout_secs == 0 || s.connect_timeout_secs > 300 {
        return Err(err(ErrorCode::EConfig, "connectTimeoutSecs must be 1..300"));
    }
    if s.stream_idle_timeout_secs == 0 || s.stream_idle_timeout_secs > 3600 {
        return Err(err(ErrorCode::EConfig, "streamIdleTimeoutSecs must be 1..3600"));
    }
    if !(20_000..=900_000).contains(&s.context_budget_tokens) {
        return Err(err(ErrorCode::EConfig, "contextBudgetTokens must be 20000..900000"));
    }
    if s.cli_path.chars().count() > 500 || s.cli_path.contains(['\0', '\n', '\r']) {
        return Err(err(ErrorCode::EConfig, "cliPath must be at most 500 characters with no NUL or newline"));
    }
    Ok(())
}

/// Sandbox fields. The image is only checked while the sandbox is on, and can never look like an option.
pub fn validate_sandbox(s: &AppSettings) -> CmdResult<()> {
    if !matches!(s.sandbox_engine.as_str(), "docker" | "podman") {
        return Err(err(ErrorCode::EConfig, "sandboxEngine must be docker or podman"));
    }
    if !(128..=16_384).contains(&s.sandbox_memory_mb) {
        return Err(err(ErrorCode::EConfig, "sandboxMemoryMb must be 128..16384"));
    }
    let image = &s.sandbox_image;
    let valid = image.len() <= 200
        && image.starts_with(|c: char| c.is_ascii_alphanumeric())
        && image.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | ':' | '@' | '-'));
    if s.shell_sandbox && !valid {
        return Err(err(ErrorCode::EConfig, "sandboxImage is empty, longer than 200 characters or has invalid characters"));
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

/// F9: an allowed root must not contain the app's own config or data dir (settings.json, audit log, inbox,
/// agent home), otherwise the agent could rewrite them through its file tools.
pub fn validate_roots_exclude(s: &AppSettings, protected: &[std::path::PathBuf]) -> CmdResult<()> {
    for r in &s.allowed_roots {
        let root = std::fs::canonicalize(r).unwrap_or_else(|_| std::path::PathBuf::from(r));
        for p in protected {
            let pc = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            if crate::fs_guard::is_within(&pc, &root) {
                return Err(err(
                    ErrorCode::EConfig,
                    format!("allowed root contains the app's own config/data folder ({}); choose a narrower folder", crate::fs_guard::display_path(&pc)),
                )
                .with_detail(r.clone()));
            }
        }
    }
    Ok(())
}
