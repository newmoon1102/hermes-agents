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
        github_mcp_enabled: false,
        github_mcp_url: crate::agent::mcp::GITHUB_MCP_URL.into(),
        github_mcp_writes: false,
        context_budget_tokens: 150_000,
        notify_tasks: true,
        task_cache_1h: true,
        theme: Theme::System,
        backend: Backend::Api,
        cli_mode: CliMode::ReadOnly,
        cli_path: String::new(),
        hooks: Vec::new(),
    }
}

/// Validate settings (model name, roots, bounds). Returns the first problem.
pub fn validate(s: &AppSettings) -> CmdResult<()> {
    let am = s.anthropic_model.trim();
    if am.is_empty() || am.len() > 100 || !am.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '@')) {
        return Err(err(ErrorCode::EConfig, "anthropicModel is empty or has invalid characters"));
    }
    // Checked whichever provider is selected, so a bad value is never saved.
    validate_fpt_base(&s.fpt_base_url)?;
    crate::agent::mcp::check_url(&s.github_mcp_url)?;
    if !crate::commands::agent::model_ok(&s.fpt_model) {
        return Err(err(ErrorCode::EConfig, "fptModel is empty or has invalid characters"));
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
    validate_hooks(&s.hooks)?;
    Ok(())
}

/// Hooks run commands: keep the list small and every field plain text.
pub const MAX_HOOKS: usize = 20;
pub const MAX_HOOK_COMMAND: usize = 1000;

pub fn validate_hooks(hooks: &[HookRule]) -> CmdResult<()> {
    if hooks.len() > MAX_HOOKS {
        return Err(err(ErrorCode::EConfig, format!("at most {MAX_HOOKS} hooks")));
    }
    for (i, h) in hooks.iter().enumerate() {
        let n = i + 1;
        let plain = |s: &str| !s.contains(['\0', '\n', '\r']);
        if h.command.trim().is_empty() || h.command.chars().count() > MAX_HOOK_COMMAND || !plain(&h.command) {
            return Err(err(ErrorCode::EConfig, format!("hook {n}: command must be 1..{MAX_HOOK_COMMAND} characters on one line")));
        }
        if h.name.chars().count() > 60 || !plain(&h.name) {
            return Err(err(ErrorCode::EConfig, format!("hook {n}: name is longer than 60 characters or has a line break")));
        }
        let m = h.matcher.trim();
        if m.is_empty() || m.len() > 200 || !m.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '|' | '*' | '-')) {
            return Err(err(ErrorCode::EConfig, format!("hook {n}: matcher must be tool names separated by '|', or '*'")));
        }
        if !(1..=300).contains(&h.timeout_secs) {
            return Err(err(ErrorCode::EConfig, format!("hook {n}: timeoutSecs must be 1..300")));
        }
    }
    Ok(())
}

/// FPT base URL: `https://host[:port][/path]`, plain http only for this machine. The API key is sent there, so user
/// info, query, fragment, escapes and `.`/`..` segments are refused.
pub fn validate_fpt_base(url: &str) -> CmdResult<()> {
    let bad = |why: &str| Err(err(ErrorCode::EConfig, format!("fptBaseUrl {why}")));
    if url.len() > 200 {
        return bad("must be at most 200 characters");
    }
    let (https, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(r), _) => (true, r),
        (_, Some(r)) => (false, r),
        _ => return bad("must start with https://"),
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let label_ok = |l: &str| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !host.split('.').all(label_ok) {
        return bad("has no valid host name");
    }
    if port.is_some_and(|p| !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().map_or(true, |n| n == 0)) {
        return bad("has an invalid port");
    }
    if !https && !matches!(host, "127.0.0.1" | "localhost") {
        return bad("must use https (http is only allowed for 127.0.0.1 and localhost)");
    }
    let path_ok = path.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '~')) && !path.split('/').any(|seg| matches!(seg, "." | ".."));
    if !path_ok {
        return bad("has an invalid path (no query, fragment or special characters)");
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
