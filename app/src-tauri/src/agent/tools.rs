//! Tool schemas, argument checking, path guards and execution (contract section 6).
//! `prepare` validates a call and decides whether it needs approval (no side effects);
//! `execute` re-checks everything right before acting, so a file that changed while the
//! approval card was open is never written blindly. No tool deletes anything.

use super::{shell, valid_skill_name, MemoryStore, RunKind, SkillStore};
use crate::audit::AuditLog;
use crate::error::{err, redact, CmdResult};
use crate::fs_guard::{self, atomic_write, backup_copy, canonical_roots, display_path, guard_read, is_within, precheck};
use crate::model::{AppSettings, AuditAction, AuditEntry, AuditResult, CommandError, ErrorCode};
use crate::util::{rfc3339, sha256_hex, Clock};
use serde_json::{json, Value};
use similar::TextDiff;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_READ_BYTES: usize = 200 * 1024;
pub const MAX_LIST_ENTRIES: usize = 500;
pub const MAX_SEARCH_HITS: usize = 100;
pub const MAX_SEARCH_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SEARCH_FILES_VISITED: usize = 20_000;
const MAX_DETAIL_CHARS: usize = 20_000;
const NO_ROOT_MSG: &str = "No workspace folder is configured. Ask the user to add a folder in Settings first.";

pub struct ToolEnv<'a> {
    pub settings: &'a AppSettings,
    pub agent_home: &'a Path,
    pub kind: RunKind,
    pub memory: &'a dyn MemoryStore,
    pub skills: &'a dyn SkillStore,
    pub clock: &'a Clock,
    /// Every agent side effect is audited here (actor "agent").
    pub audit: &'a AuditLog,
    pub session_id: &'a str,
    /// Config dir, data dir, settings/audit/inbox paths: never writable by the agent (F9).
    pub protected: &'a [PathBuf],
    /// API key, only used to redact audit text.
    pub key: &'a str,
}

#[derive(Debug, Clone)]
pub struct ApprovalInfo {
    pub summary: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Call {
    ListDir { path: PathBuf },
    ReadFile { path: PathBuf, offset: usize, limit: Option<usize> },
    Search { path: PathBuf, pattern: String, glob: Option<String> },
    /// `existed` / `old_hash` are the state the user approved (None hash = file was absent).
    Write { path: String, content: String, existed: bool, old_hash: Option<String> },
    Edit { path: String, old: String, new: String, old_hash: Option<String> },
    Run { command: String, cwd: PathBuf, timeout: std::time::Duration },
    MemoryAdd { target: String, text: String },
    SkillView { name: String },
    SkillSave { name: String, description: String, body: String },
}

/// Text shown on the approval card: bidi overrides/isolates, zero-width and other invisible/format
/// characters and C0/C1 controls (except \n and \t) become visible `<U+XXXX>` escapes. Execution uses the original text.
pub fn neutralize_for_display(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let u = c as u32;
        let bad = matches!(u, 0x202A..=0x202E | 0x2066..=0x2069 | 0x200B..=0x200F | 0x2060 | 0xFEFF | 0x00AD | 0x034F | 0x061C | 0x180E | 0x2028 | 0x2029 | 0x2061..=0x2064)
            || (c.is_control() && c != '\n' && c != '\t');
        if bad {
            out.push_str(&format!("<U+{u:04X}>"));
        } else {
            out.push(c);
        }
    }
    out
}

fn approval_info(summary: String, detail: Option<String>) -> ApprovalInfo {
    ApprovalInfo { summary: neutralize_for_display(&summary), detail: detail.map(|d| neutralize_for_display(&d)) }
}

pub struct Prepared {
    pub call: Call,
    pub approval: Option<ApprovalInfo>,
}

pub struct ToolOutput {
    pub text: String,
    pub is_error: bool,
}

const READ_ONLY: &[&str] = &["list_dir", "read_file", "search_files", "skill_view"];

/// Whether `name` may be offered and dispatched in this run.
pub fn tool_available(kind: RunKind, settings: &AppSettings, name: &str) -> bool {
    match kind {
        RunKind::Scheduled => READ_ONLY.contains(&name),
        RunKind::Interactive => match name {
            "run_command" => settings.shell_enabled,
            n => READ_ONLY.contains(&n) || matches!(n, "write_file" | "edit_file" | "memory_add" | "skill_save"),
        },
    }
}

fn schema(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({"name": name, "description": description, "input_schema": {"type": "object", "properties": props, "required": required}})
}

/// The tool definitions sent to the model. Scheduled runs only get the read-only set.
pub fn tool_schemas(kind: RunKind, settings: &AppSettings) -> Vec<Value> {
    let all = vec![
        schema("list_dir", "List the entries of a directory (type and size, max 500).", json!({"path": {"type": "string", "description": "Absolute path, or relative to the first workspace folder"}}), &["path"]),
        schema(
            "read_file",
            "Read a text file (max 200 KB). Secret files such as .env or private keys are refused.",
            json!({"path": {"type": "string"}, "offset": {"type": "integer", "description": "Lines to skip"}, "limit": {"type": "integer", "description": "Max lines to return"}}),
            &["path"],
        ),
        schema(
            "search_files",
            "Case-insensitive substring search over text files under a path (max 100 hits).",
            json!({"path": {"type": "string"}, "pattern": {"type": "string"}, "glob": {"type": "string", "description": "Optional file name filter such as *.rs"}}),
            &["path", "pattern"],
        ),
        schema(
            "write_file",
            "Create or overwrite a file. Needs user approval; an existing file is backed up first.",
            json!({"path": {"type": "string"}, "content": {"type": "string"}}),
            &["path", "content"],
        ),
        schema(
            "edit_file",
            "Replace one exact occurrence of `old` with `new` in a file. Needs user approval; the file is backed up first.",
            json!({"path": {"type": "string"}, "old": {"type": "string"}, "new": {"type": "string"}}),
            &["path", "old", "new"],
        ),
        schema(
            "run_command",
            "Run a shell command inside a workspace folder. Needs user approval; output is capped and the command is killed on timeout.",
            json!({"command": {"type": "string"}, "cwd": {"type": "string"}, "timeout_secs": {"type": "integer"}}),
            &["command"],
        ),
        schema(
            "memory_add",
            "Append a short durable note to memory (target \"memory\") or about the user (target \"user\").",
            json!({"target": {"type": "string", "enum": ["memory", "user"]}, "text": {"type": "string"}}),
            &["target", "text"],
        ),
        schema("skill_view", "Return the SKILL.md of a saved skill.", json!({"name": {"type": "string"}}), &["name"]),
        schema(
            "skill_save",
            "Save a reusable skill (SKILL.md). Needs user approval.",
            json!({"name": {"type": "string"}, "description": {"type": "string"}, "body": {"type": "string"}}),
            &["name", "description", "body"],
        ),
    ];
    all.into_iter().filter(|t| tool_available(kind, settings, t["name"].as_str().unwrap_or(""))).collect()
}

// ---------------------------------------------------------------- argument helpers

fn str_arg(input: &Value, key: &str) -> CmdResult<String> {
    match input.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(err(ErrorCode::EParse, format!("argument '{key}' is missing or not a string"))),
    }
}

fn opt_usize(input: &Value, key: &str) -> Option<usize> {
    input.get(key).and_then(|v| v.as_u64()).map(|v| v as usize)
}

// ---------------------------------------------------------------- secret-named files (S2)

/// Names the read tools refuse: env files, private keys, certificates/keystores, credential files.
pub fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if n == ".env" || (n.starts_with(".env.") && !matches!(n.as_str(), ".env.example" | ".env.sample" | ".env.template")) {
        return true;
    }
    if matches!(n.as_str(), ".netrc" | "_netrc" | ".npmrc" | ".pypirc" | ".git-credentials" | "auth.json" | "authorized_keys" | "master.key") {
        return true;
    }
    if n.starts_with("id_") && !n.ends_with(".pub") {
        return true;
    }
    if n.contains("credentials") || n.contains("secret") {
        return true;
    }
    [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx", ".ppk", ".gpg"].iter().any(|e| n.ends_with(e))
}

/// True when the final name or any directory component is secret material (`.ssh`, `.aws`, `.gnupg`).
pub fn is_secret_path(p: &Path) -> bool {
    let comps: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    if comps.iter().any(|c| matches!(c.to_ascii_lowercase().as_str(), ".ssh" | ".aws" | ".gnupg")) {
        return true;
    }
    comps.last().map(|n| is_secret_name(n)).unwrap_or(false)
}

fn secret_denied(p: &Path) -> CommandError {
    err(ErrorCode::EPathDenied, "this file looks like it holds secrets; the agent may not read or change it").with_detail(display_path(p))
}

// ---------------------------------------------------------------- path resolution

fn write_roots(env: &ToolEnv) -> Vec<PathBuf> {
    env.settings.allowed_roots.iter().map(PathBuf::from).collect()
}

fn read_roots(env: &ToolEnv) -> Vec<PathBuf> {
    let mut v = write_roots(env);
    v.push(env.agent_home.to_path_buf());
    v
}

fn base_dir(env: &ToolEnv) -> CmdResult<PathBuf> {
    env.settings.allowed_roots.first().map(PathBuf::from).ok_or_else(|| err(ErrorCode::EPathDenied, NO_ROOT_MSG))
}

fn candidate(env: &ToolEnv, raw: &str) -> CmdResult<PathBuf> {
    let base = base_dir(env)?;
    fs_guard::check_raw_roots(raw, &write_roots(env))?;
    let p = Path::new(raw);
    Ok(if p.is_absolute() { p.to_path_buf() } else { base.join(p) })
}

fn resolve_read(env: &ToolEnv, raw: &str) -> CmdResult<PathBuf> {
    let c = candidate(env, raw)?;
    let canon = guard_read(&c, &read_roots(env))?;
    if is_secret_path(&canon) || is_secret_path(&c) {
        return Err(secret_denied(&c));
    }
    Ok(canon)
}

const PROTECTED_MSG: &str = "target is inside the app's own config/data folder, which the agent may not change";

/// True when `canon` is, or lies under, one of the protected app paths (config dir, data dir, settings/audit/inbox).
fn is_protected(env: &ToolEnv, canon: &Path) -> bool {
    env.protected.iter().any(|p| {
        let pc = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        is_within(canon, &pc)
    })
}

/// Write guard for any file type under the allowed roots (not AGENT_HOME, never a symlink, never a secret name).
/// Returns the canonical target and whether it already exists.
fn guard_agent_write(env: &ToolEnv, raw: &str) -> CmdResult<(PathBuf, bool)> {
    let c = candidate(env, raw)?;
    let roots = write_roots(env);
    precheck(&c, &roots)?;
    let roots_c = canonical_roots(&roots);
    let within = |p: &Path| roots_c.iter().any(|r| is_within(p, r));
    let home_c = std::fs::canonicalize(env.agent_home).ok();
    let in_home = |p: &Path| home_c.as_ref().map(|h| is_within(p, h)).unwrap_or(false);
    let protected = |p: &Path| is_protected(env, p);
    let denied = |p: &Path, m: &str| Err(err(ErrorCode::EPathDenied, m.to_string()).with_detail(display_path(p)));
    match std::fs::symlink_metadata(&c) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return denied(&c, "target is a symlink or junction");
            }
            let canon = std::fs::canonicalize(&c).map_err(|e| CommandError::io("resolve target", &e))?;
            if !within(&canon) || in_home(&canon) {
                return denied(&canon, "target is outside the allowed workspace folders");
            }
            if protected(&canon) {
                return denied(&canon, PROTECTED_MSG);
            }
            if is_secret_path(&canon) {
                return Err(secret_denied(&canon));
            }
            if !meta.is_file() {
                return denied(&canon, "target is not a regular file");
            }
            if meta.len() > fs_guard::MAX_WRITE_BYTES {
                return denied(&canon, "target is larger than 2 MiB");
            }
            Ok((canon, true))
        }
        Err(_) => {
            let mut existing = c.clone();
            let mut rest: Vec<std::ffi::OsString> = Vec::new();
            while !existing.exists() {
                match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
                    (Some(n), Some(p)) => {
                        rest.push(n);
                        existing = p.to_path_buf();
                    }
                    _ => return Err(err(ErrorCode::ENotFound, "no existing parent directory")),
                }
            }
            let mut canon = std::fs::canonicalize(&existing).map_err(|e| CommandError::io("resolve parent", &e))?;
            for n in rest.iter().rev() {
                canon.push(n);
            }
            if !within(&canon) || in_home(&canon) {
                return denied(&canon, "target is outside the allowed workspace folders");
            }
            if protected(&canon) {
                return denied(&canon, PROTECTED_MSG);
            }
            if is_secret_path(&canon) {
                return Err(secret_denied(&canon));
            }
            Ok((canon, false))
        }
    }
}

/// F3: an approval card must show everything that will happen. A detail over the cap is refused, never truncated.
fn reviewable(detail: String) -> CmdResult<String> {
    let n = detail.chars().count();
    if n > MAX_DETAIL_CHARS {
        return Err(err(ErrorCode::ELimit, format!("too large to review ({n} chars); split it into smaller changes")));
    }
    Ok(detail)
}

fn unified_diff(path: &Path, old: &str, new: &str) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let d = TextDiff::from_lines(old, new);
    d.unified_diff().context_radius(3).header(&format!("a/{name}"), &format!("b/{name}")).to_string()
}

fn ts(env: &ToolEnv) -> String {
    (env.clock)().format("%Y%m%d-%H%M%S").to_string()
}

// ---------------------------------------------------------------- prepare

pub fn prepare(env: &ToolEnv, name: &str, input: &Value) -> CmdResult<Prepared> {
    if !tool_available(env.kind, env.settings, name) {
        let known = matches!(name, "list_dir" | "read_file" | "search_files" | "write_file" | "edit_file" | "run_command" | "memory_add" | "skill_view" | "skill_save");
        let msg = if !known {
            format!("unknown tool '{name}'")
        } else if name == "run_command" && env.kind == RunKind::Interactive {
            "shell commands are disabled in Settings".to_string()
        } else {
            format!("tool '{name}' is not available in this run")
        };
        return Err(err(ErrorCode::EDenied, msg));
    }
    match name {
        "list_dir" => Ok(Prepared { call: Call::ListDir { path: resolve_read(env, &str_arg(input, "path")?)? }, approval: None }),
        "read_file" => Ok(Prepared {
            call: Call::ReadFile { path: resolve_read(env, &str_arg(input, "path")?)?, offset: opt_usize(input, "offset").unwrap_or(0), limit: opt_usize(input, "limit") },
            approval: None,
        }),
        "search_files" => {
            let pattern = str_arg(input, "pattern")?;
            if pattern.is_empty() {
                return Err(err(ErrorCode::EParse, "pattern must not be empty"));
            }
            let glob = input.get("glob").and_then(|g| g.as_str()).map(|s| s.to_string()).filter(|s| !s.is_empty());
            Ok(Prepared { call: Call::Search { path: resolve_read(env, &str_arg(input, "path")?)?, pattern, glob }, approval: None })
        }
        "write_file" => {
            let raw = str_arg(input, "path")?;
            let content = str_arg(input, "content")?;
            if content.len() as u64 > fs_guard::MAX_WRITE_BYTES {
                return Err(err(ErrorCode::ELimit, "content is larger than 2 MiB"));
            }
            let (canon, exists) = guard_agent_write(env, &raw)?;
            let old = if exists { read_utf8(&canon)? } else { String::new() };
            let summary = format!("{} {} ({} bytes)", if exists { "Overwrite" } else { "Create" }, display_path(&canon), content.len());
            Ok(Prepared { call: Call::Write { path: raw, content: content.clone(), existed: exists, old_hash: if exists { Some(sha256_hex(old.as_bytes())) } else { None } }, approval: Some(approval_info(summary, Some(reviewable(unified_diff(&canon, &old, &content))?))) })
        }
        "edit_file" => {
            let raw = str_arg(input, "path")?;
            let (old, new) = (str_arg(input, "old")?, str_arg(input, "new")?);
            let (canon, exists) = guard_agent_write(env, &raw)?;
            if !exists {
                return Err(err(ErrorCode::ENotFound, "file does not exist; use write_file to create it").with_detail(display_path(&canon)));
            }
            let before = read_utf8(&canon)?;
            let after = apply_edit(&before, &old, &new)?;
            Ok(Prepared {
                call: Call::Edit { path: raw, old, new, old_hash: Some(sha256_hex(before.as_bytes())) },
                approval: Some(approval_info(format!("Edit {}", display_path(&canon)), Some(reviewable(unified_diff(&canon, &before, &after))?))),
            })
        }
        "run_command" => {
            let command = str_arg(input, "command")?;
            if command.trim().is_empty() {
                return Err(err(ErrorCode::EParse, "command must not be empty"));
            }
            let cwd = match input.get("cwd").and_then(|c| c.as_str()).filter(|c| !c.trim().is_empty()) {
                Some(c) => {
                    let cand = candidate(env, c)?;
                    guard_read(&cand, &write_roots(env))?
                }
                None => {
                    let b = base_dir(env)?;
                    guard_read(&b, &write_roots(env))?
                }
            };
            if is_protected(env, &cwd) {
                return Err(err(ErrorCode::EPathDenied, PROTECTED_MSG).with_detail(display_path(&cwd)));
            }
            if !cwd.is_dir() {
                return Err(err(ErrorCode::EPathDenied, "cwd is not a directory").with_detail(display_path(&cwd)));
            }
            let timeout = shell::effective_timeout(input.get("timeout_secs").and_then(|t| t.as_u64()), env.settings.shell_timeout_secs);
            let detail = reviewable(format!("cwd: {}\ntimeout: {}s\n$ {}", display_path(&cwd), timeout.as_secs(), command))?;
            Ok(Prepared {
                call: Call::Run { command: command.clone(), cwd: cwd.clone(), timeout },
                approval: Some(approval_info(format!("Run command in {}", display_path(&cwd)), Some(detail))),
            })
        }
        "memory_add" => {
            let target = str_arg(input, "target")?;
            if !matches!(target.as_str(), "memory" | "user") {
                return Err(err(ErrorCode::EParse, "target must be \"memory\" or \"user\""));
            }
            let text = str_arg(input, "text")?;
            if text.trim().is_empty() || text.chars().count() > 2000 || text.contains('§') {
                return Err(err(ErrorCode::EParse, "text must be 1..2000 characters and must not contain '§'"));
            }
            let summary = format!("Add to {target} memory: {text}");
            Ok(Prepared { call: Call::MemoryAdd { target, text }, approval: Some(approval_info(summary, None)) })
        }
        "skill_view" => {
            let n = str_arg(input, "name")?;
            valid_skill_name(&n)?;
            Ok(Prepared { call: Call::SkillView { name: n }, approval: None })
        }
        "skill_save" => {
            let n = str_arg(input, "name")?;
            valid_skill_name(&n)?;
            let (description, body) = (str_arg(input, "description")?, str_arg(input, "body")?);
            if description.trim().is_empty() || description.contains('\n') || description.chars().count() > 1024 || body.len() > 100_000 {
                return Err(err(ErrorCode::EParse, "description must be one line (max 1024 chars) and body at most 100 KB"));
            }
            let detail = reviewable(format!("name: {n}\ndescription: {description}\n\n{body}"))?;
            Ok(Prepared { call: Call::SkillSave { name: n.clone(), description, body }, approval: Some(approval_info(format!("Save skill '{n}'"), Some(detail))) })
        }
        other => Err(err(ErrorCode::EDenied, format!("unknown tool '{other}'"))),
    }
}

fn read_utf8(p: &Path) -> CmdResult<String> {
    let bytes = std::fs::read(p).map_err(|e| CommandError::io("read file", &e))?;
    String::from_utf8(bytes).map_err(|_| err(ErrorCode::EParse, "file is not valid UTF-8 text").with_detail(display_path(p)))
}

fn apply_edit(before: &str, old: &str, new: &str) -> CmdResult<String> {
    if old.is_empty() {
        return Err(err(ErrorCode::EParse, "'old' must not be empty"));
    }
    match before.matches(old).count() {
        0 => Err(err(ErrorCode::EOldNotFound, "'old' text was not found in the file")),
        1 => Ok(before.replacen(old, new, 1)),
        n => Err(err(ErrorCode::EOldNotUnique, format!("'old' text matches {n} places; include more context"))),
    }
}

// ---------------------------------------------------------------- audit (F1)

/// Append one entry (actor "agent"). Key and secrets are redacted from every text field; file contents are never logged.
fn audit(env: &ToolEnv, action: AuditAction, fill: impl FnOnce(&mut AuditEntry)) -> CmdResult<()> {
    let mut e = AuditLog::entry(action, rfc3339(&(env.clock)()));
    e.actor = "agent".to_string();
    fill(&mut e);
    let red = |s: Option<String>| s.map(|v| redact(&v, Some(env.key)));
    e.reason = red(e.reason.take());
    e.message = red(e.message.take());
    e.target_path = red(e.target_path.take());
    env.audit.append(&e)
}

fn audit_failure(env: &ToolEnv, action: AuditAction, er: &CommandError, fill: impl FnOnce(&mut AuditEntry)) -> CmdResult<()> {
    audit(env, action, |e| {
        fill(e);
        e.result = AuditResult::Error;
        e.error_code = Some(er.code);
        e.message = Some(format!("failed: {}", er.message));
    })
}

/// The user denied an approval. The summary is logged, except for memory notes (their text is content).
pub fn audit_denied(env: &ToolEnv, name: &str, summary: &str) -> CmdResult<()> {
    audit(env, AuditAction::AgentDenied, |e| {
        e.reason = Some(if name == "memory_add" { name.to_string() } else { summary.to_string() });
        e.message = Some(format!("{name} denied by the user (session {})", env.session_id));
    })
}

/// Backup + atomic write with an audit intent entry before and a result entry after (mirrors ApplyIntent/Apply).
/// If the intent cannot be recorded the file is not touched. Returns the "; previous version saved as ..." note.
fn write_audited(env: &ToolEnv, tool: &str, canon: &Path, exists: bool, new_bytes: &[u8]) -> CmdResult<String> {
    let hash_before = if exists { Some(sha256_hex(&std::fs::read(canon).map_err(|e| CommandError::io("read file", &e))?)) } else { None };
    let hash_after = sha256_hex(new_bytes);
    let fill = |e: &mut AuditEntry| {
        e.target_path = Some(display_path(canon));
        e.hash_before = hash_before.clone();
        e.hash_after = Some(hash_after.clone());
        e.reason = Some(tool.to_string());
    };
    audit(env, AuditAction::AgentWrite, |e| {
        fill(e);
        e.message = Some(format!("intent (session {})", env.session_id));
    })?;
    let done = (|| -> CmdResult<Option<PathBuf>> {
        let mut backup = None;
        if exists {
            backup = Some(backup_copy(canon, "bak", &ts(env))?);
        } else if let Some(parent) = canon.parent() {
            std::fs::create_dir_all(parent).map_err(|e| CommandError::io("create parent directory", &e))?;
        }
        atomic_write(canon, new_bytes)?;
        Ok(backup)
    })();
    match done {
        Ok(backup) => {
            audit(env, AuditAction::AgentWrite, |e| {
                fill(e);
                e.backup_path = backup.as_ref().map(|b| display_path(b));
                e.message = Some("applied".into());
            })
            .map_err(|er| err(ErrorCode::EAudit, format!("the change was written but its audit entry failed: {}", er.message)))?;
            Ok(backup.map(|b| format!("; previous version saved as {}", display_path(&b))).unwrap_or_default())
        }
        Err(er) => {
            let _ = audit_failure(env, AuditAction::AgentWrite, &er, fill);
            Err(er)
        }
    }
}

// ---------------------------------------------------------------- execute

/// F3: `Some(error output)` when the file is not in the state the user approved (existence or content hash differs).
fn changed_since_approval(canon: &Path, exists_now: bool, existed: bool, old_hash: &Option<String>) -> Option<ToolOutput> {
    let same = exists_now == existed
        && match (old_hash, exists_now) {
            (Some(h), true) => std::fs::read(canon).map(|b| &sha256_hex(&b) == h).unwrap_or(false),
            (None, false) => true,
            _ => false,
        };
    if same {
        None
    } else {
        Some(ToolOutput { text: "file changed since approval; nothing was written".to_string(), is_error: true })
    }
}

pub async fn execute(env: &ToolEnv<'_>, call: Call) -> CmdResult<ToolOutput> {
    let ok = |text: String| Ok(ToolOutput { text, is_error: false });
    match call {
        Call::ListDir { path } => ok(list_dir(&path)?),
        Call::ReadFile { path, offset, limit } => ok(read_file(&path, offset, limit)?),
        Call::Search { path, pattern, glob } => ok(search(&path, &pattern, glob.as_deref())?),
        Call::Write { path, content, existed, old_hash } => {
            let (canon, exists) = guard_agent_write(env, &path)?;
            if let Some(out) = changed_since_approval(&canon, exists, existed, &old_hash) {
                return Ok(out);
            }
            let note = write_audited(env, "write_file", &canon, exists, content.as_bytes())?;
            ok(format!("Wrote {} bytes to {}{note}", content.len(), display_path(&canon)))
        }
        Call::Edit { path, old, new, old_hash } => {
            let (canon, exists) = guard_agent_write(env, &path)?;
            if !exists {
                return Err(err(ErrorCode::ENotFound, "file does not exist"));
            }
            if let Some(out) = changed_since_approval(&canon, exists, true, &old_hash) {
                return Ok(out);
            }
            let after = apply_edit(&read_utf8(&canon)?, &old, &new)?;
            let note = write_audited(env, "edit_file", &canon, true, after.as_bytes())?;
            ok(format!("Edited {}{note}", display_path(&canon)))
        }
        Call::Run { command, cwd, timeout } => {
            let reason = format!("cwd: {}\n$ {}", display_path(&cwd), command);
            audit(env, AuditAction::AgentCommand, |e| {
                e.reason = Some(reason.clone());
                e.message = Some(format!("started (session {})", env.session_id));
            })?;
            match shell::run(&command, &cwd, timeout).await {
                Ok(o) => {
                    let first = o.text.lines().next().unwrap_or("").to_string();
                    audit(env, AuditAction::AgentCommand, |e| {
                        e.reason = Some(reason.clone());
                        e.message = Some(first.clone());
                        if o.is_error {
                            e.result = AuditResult::Error;
                        }
                    })?;
                    Ok(ToolOutput { text: o.text, is_error: o.is_error })
                }
                Err(er) => {
                    let _ = audit_failure(env, AuditAction::AgentCommand, &er, |e| e.reason = Some(reason.clone()));
                    Err(er)
                }
            }
        }
        Call::MemoryAdd { target, text } => {
            let fill = |e: &mut AuditEntry| {
                e.reason = Some(format!("memory_add target={target}"));
                e.hash_after = Some(sha256_hex(text.as_bytes()));
            };
            audit(env, AuditAction::AgentMemory, |e| {
                fill(e);
                e.message = Some(format!("intent (session {})", env.session_id));
            })?;
            match env.memory.add(&target, &text) {
                Ok(m) => {
                    audit(env, AuditAction::AgentMemory, |e| {
                        fill(e);
                        e.message = Some("saved".into());
                    })?;
                    ok(m)
                }
                Err(er) => {
                    let _ = audit_failure(env, AuditAction::AgentMemory, &er, fill);
                    Err(er)
                }
            }
        }
        Call::SkillView { name } => ok(env.skills.view(&name)?),
        Call::SkillSave { name, description, body } => {
            let fill = |e: &mut AuditEntry| {
                e.target_path = Some(format!("skills/{name}/SKILL.md"));
                e.reason = Some("skill_save".into());
                e.hash_after = Some(sha256_hex(body.as_bytes()));
            };
            audit(env, AuditAction::AgentSkill, |e| {
                fill(e);
                e.message = Some(format!("intent (session {})", env.session_id));
            })?;
            match env.skills.save(&name, &description, &body) {
                Ok(p) => {
                    audit(env, AuditAction::AgentSkill, |e| {
                        fill(e);
                        e.message = Some(format!("saved to {p}"));
                    })?;
                    ok(format!("Saved skill '{name}' ({p})"))
                }
                Err(er) => {
                    let _ = audit_failure(env, AuditAction::AgentSkill, &er, fill);
                    Err(er)
                }
            }
        }
    }
}

fn list_dir(path: &Path) -> CmdResult<String> {
    let rd = std::fs::read_dir(path).map_err(|e| CommandError::io("list directory", &e))?;
    let mut entries: Vec<(String, char, u64)> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let (kind, size) = match std::fs::symlink_metadata(e.path()) {
            Ok(m) if m.file_type().is_symlink() => ('l', 0),
            Ok(m) if m.is_dir() => ('d', 0),
            Ok(m) => ('f', m.len()),
            Err(_) => ('?', 0),
        };
        entries.push((name, kind, size));
    }
    entries.sort();
    let total = entries.len();
    let mut out = format!("{} ({total} entries)\n", display_path(path));
    for (name, kind, size) in entries.into_iter().take(MAX_LIST_ENTRIES) {
        match kind {
            'd' => out.push_str(&format!("d {name}/\n")),
            'f' => out.push_str(&format!("f {name} ({size} bytes)\n")),
            k => out.push_str(&format!("{k} {name}\n")),
        }
    }
    if total > MAX_LIST_ENTRIES {
        out.push_str(&format!("...[truncated: {} more entries]\n", total - MAX_LIST_ENTRIES));
    }
    Ok(out)
}

fn read_file(path: &Path, offset: usize, limit: Option<usize>) -> CmdResult<String> {
    let meta = std::fs::metadata(path).map_err(|e| CommandError::io("stat file", &e))?;
    if !meta.is_file() {
        return Err(err(ErrorCode::EPathDenied, "not a regular file").with_detail(display_path(path)));
    }
    let f = std::fs::File::open(path).map_err(|e| CommandError::io("open file", &e))?;
    let mut buf = Vec::new();
    f.take(MAX_READ_BYTES as u64).read_to_end(&mut buf).map_err(|e| CommandError::io("read file", &e))?;
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut out: String = if offset > 0 || limit.is_some() {
        text.lines().skip(offset).take(limit.unwrap_or(usize::MAX)).collect::<Vec<_>>().join("\n")
    } else {
        text
    };
    if meta.len() > MAX_READ_BYTES as u64 {
        out.push_str(&format!("\n...[truncated: file is {} bytes, first {MAX_READ_BYTES} shown]", meta.len()));
    }
    Ok(out)
}

/// `*` and `?` wildcards against a file name, case-insensitive.
pub fn glob_match(pat: &str, name: &str) -> bool {
    fn go(p: &[char], n: &[char]) -> bool {
        match p.split_first() {
            None => n.is_empty(),
            Some(('*', rest)) => (0..=n.len()).any(|i| go(rest, &n[i..])),
            Some(('?', rest)) => !n.is_empty() && go(rest, &n[1..]),
            Some((c, rest)) => n.first().map(|x| x == c).unwrap_or(false) && go(rest, &n[1..]),
        }
    }
    let p: Vec<char> = pat.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    go(&p, &n)
}

fn search(root: &Path, pattern: &str, glob: Option<&str>) -> CmdResult<String> {
    let needle = pattern.to_lowercase();
    let mut hits: Vec<String> = Vec::new();
    let mut visited = 0usize;
    let mut stack = vec![root.to_path_buf()];
    'walk: while let Some(p) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if matches!(name.as_str(), ".git" | "node_modules" | ".ssh" | ".aws" | ".gnupg") && p != root {
                continue;
            }
            let Ok(rd) = std::fs::read_dir(&p) else { continue };
            let mut kids: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            kids.sort();
            stack.extend(kids.into_iter().rev());
            continue;
        }
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if is_secret_name(&name) || meta.len() > MAX_SEARCH_FILE_BYTES || glob.map(|g| !glob_match(g, &name)).unwrap_or(false) {
            continue;
        }
        visited += 1;
        if visited > MAX_SEARCH_FILES_VISITED {
            hits.push("...[stopped: too many files]".to_string());
            break;
        }
        let Ok(bytes) = std::fs::read(&p) else { continue };
        if bytes[..bytes.len().min(8000)].contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                let shown: String = line.trim().chars().take(200).collect();
                let rel = p.strip_prefix(root).unwrap_or(&p);
                let rel = if rel.as_os_str().is_empty() { p.as_path() } else { rel };
                hits.push(format!("{}:{}: {}", display_path(rel), i + 1, shown));
                if hits.len() >= MAX_SEARCH_HITS {
                    hits.push("...[truncated: 100 hits]".to_string());
                    break 'walk;
                }
            }
        }
    }
    if hits.is_empty() {
        Ok("no matches".to_string())
    } else {
        Ok(hits.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_names() {
        for n in [".env", ".env.local", "id_rsa", "id_ed25519", "server.pem", "tls.key", "credentials.json", "aws_credentials", "my_secrets.txt", ".netrc", "store.p12"] {
            assert!(is_secret_name(n), "{n} should be secret");
        }
        for n in ["main.rs", "README.md", "id_rsa.pub", ".env.example", "keyboard.txt", "monkey.rs"] {
            assert!(!is_secret_name(n), "{n} should be readable");
        }
        assert!(is_secret_path(Path::new("/home/u/.ssh/config")));
        assert!(is_secret_path(Path::new("/w/.aws/anything")));
        assert!(!is_secret_path(Path::new("/w/src/lib.rs")));
    }

    #[test]
    fn glob() {
        assert!(glob_match("*.rs", "Main.RS"));
        assert!(glob_match("a?c*", "abcdef"));
        assert!(!glob_match("*.rs", "main.py"));
    }
}
