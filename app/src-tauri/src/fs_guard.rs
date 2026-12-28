//! Path allowlist, synced-skill refusal, traversal defence, atomic write and backups (T2 §6.4, §5.7).
//! No function in this module deletes a user file.

use crate::error::{err, CmdResult};
use crate::model::{CommandError, ErrorCode};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

pub const MAX_WRITE_BYTES: u64 = 2 * 1024 * 1024;

/// Strip Windows verbatim prefixes (`\\?\C:\x` -> `C:\x`, `\\?\UNC\s\x` -> `\\s\x`) for display.
pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

fn norm_component(c: &Component) -> String {
    let s = c.as_os_str().to_string_lossy().to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

/// Component-wise comparison; case-insensitive on Windows.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let ca: Vec<String> = a.components().map(|c| norm_component(&c)).collect();
    let cb: Vec<String> = b.components().map(|c| norm_component(&c)).collect();
    ca == cb
}

/// True if `path` is `root` or lies under it (component by component).
pub fn is_within(path: &Path, root: &Path) -> bool {
    let cp: Vec<String> = path.components().map(|c| norm_component(&c)).collect();
    let cr: Vec<String> = root.components().map(|c| norm_component(&c)).collect();
    cp.len() >= cr.len() && cp[..cr.len()] == cr[..]
}

fn is_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

/// Lexical UNC / `//host` detection (no filesystem access). Returns the lower-cased
/// `(server, share)` when `raw` starts with two path separators (any mix of `\` and `/`), after
/// mapping a verbatim `\\?\UNC\` prefix to `\\`. The share is empty when absent.
pub fn unc_server_share(raw: &str) -> Option<(String, String)> {
    let s = if raw.len() >= 8 && raw[..8].eq_ignore_ascii_case(r"\\?\UNC\") { format!(r"\\{}", &raw[8..]) } else { raw.to_string() };
    let mut chars = s.chars();
    if !(chars.next().map(is_sep).unwrap_or(false) && chars.next().map(is_sep).unwrap_or(false)) {
        return None;
    }
    let mut parts = s.split(is_sep).filter(|p| !p.is_empty());
    let server = parts.next().unwrap_or("").to_lowercase();
    let share = parts.next().unwrap_or("").to_lowercase();
    Some((server, share))
}

/// Step 1 + 2 without configured roots: every UNC / `//host` path is refused.
pub fn check_raw(raw: &str) -> CmdResult<()> {
    check_raw_roots(raw, &[])
}

/// Step 1 + 2: reject empty, NUL, device/verbatim prefixes, ADS colons, `..` components, and
/// UNC / `//host` paths unless their server+share equals that of a configured root (e.g. `\\wsl$`).
/// Purely lexical: no filesystem call happens here, so a hostile target never triggers SMB access.
pub fn check_raw_roots(raw: &str, roots: &[PathBuf]) -> CmdResult<()> {
    let denied = |m: &str| Err(err(ErrorCode::EPathDenied, m.to_string()).with_detail(raw.to_string()));
    if raw.trim().is_empty() {
        return denied("empty path");
    }
    if raw.contains('\0') {
        return denied("path contains NUL");
    }
    for p in [r"\\?\", r"\\.\", "//?/", "//./"] {
        if raw.starts_with(p) {
            return denied("device or verbatim path prefix is not allowed");
        }
    }
    for (i, ch) in raw.char_indices() {
        if ch == ':' {
            let drive_ok = i == 1 && raw.as_bytes()[0].is_ascii_alphabetic();
            if !drive_ok {
                return denied("':' after the drive letter is not allowed (alternate data stream)");
            }
        }
    }
    if Path::new(raw).components().any(|c| matches!(c, Component::ParentDir))
        || raw.split(['/', '\\']).any(|seg| seg == "..")
    {
        return denied("'..' path components are not allowed");
    }
    if let Some((server, share)) = unc_server_share(raw) {
        let allowed = !server.is_empty()
            && !share.is_empty()
            && roots.iter().any(|r| unc_server_share(&r.to_string_lossy()) == Some((server.clone(), share.clone())));
        if !allowed {
            return denied("network (UNC or //host) paths are not allowed unless under a configured root");
        }
    }
    Ok(())
}

/// Lexical gate run before ANY filesystem call on a candidate: raw checks (incl. UNC) and the
/// candidate must lie under a configured root, compared component-wise either with the root as
/// configured or with its canonical form (verbatim prefix stripped). The canonical re-check after
/// `canonicalize` still follows in every guard.
pub fn precheck(candidate: &Path, roots: &[PathBuf]) -> CmdResult<()> {
    let raw = candidate.to_string_lossy();
    check_raw_roots(&raw, roots)?;
    let lexical_ok = roots.iter().any(|r| is_within(candidate, r))
        || canonical_roots(roots).iter().any(|r| is_within(candidate, Path::new(&display_path(r))));
    if !lexical_ok {
        return Err(err(ErrorCode::EPathDenied, "path is outside the allowed roots").with_detail(raw.to_string()));
    }
    Ok(())
}

/// Canonicalize the configured roots that exist.
pub fn canonical_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).collect()
}

fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

/// True if the path contains a `skills` component directly followed by `synced` (case-insensitive).
pub fn is_synced_skill_path(p: &Path) -> bool {
    let comps: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    comps.windows(2).any(|w| w[0] == "skills" && w[1] == "synced")
}

fn within_any(canon: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| is_within(canon, r))
}

/// Canonicalize an existing file and check it lies under one of `roots` (read rules).
pub fn guard_read(candidate: &Path, roots: &[PathBuf]) -> CmdResult<PathBuf> {
    precheck(candidate, roots)?;
    if is_symlink(candidate) {
        return Err(err(ErrorCode::EPathDenied, "target is a symlink or junction").with_detail(display_path(candidate)));
    }
    let canon = std::fs::canonicalize(candidate).map_err(|e| CommandError::io("resolve path", &e))?;
    let roots_c = canonical_roots(roots);
    if !within_any(&canon, &roots_c) {
        return Err(err(ErrorCode::EPathDenied, "path is outside the allowed roots").with_detail(display_path(&canon)));
    }
    Ok(canon)
}

/// Text files of a skill (besides `.md`) that an approved proposal may write, below the app's skills folder only.
const SKILL_FILE_EXTS: &[&str] = &[
    "py", "js", "mjs", "cjs", "ts", "sh", "ps1", "bat", "cmd", "json", "yaml", "yml", "toml", "txt", "csv", "html", "css", "sql", "xml",
];

/// True for `<skills>/<name>/...<file>.<ext>` with a listed extension.
pub fn is_skill_text_file(canon: &Path, skills_dir: &Path) -> bool {
    let ext = canon.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let Ok(base) = std::fs::canonicalize(skills_dir) else { return false };
    SKILL_FILE_EXTS.contains(&ext.as_str()) && canon.strip_prefix(&base).is_ok_and(|rel| rel.components().count() >= 2)
}

fn write_name_checks(canon: &Path, skills_dir: Option<&Path>) -> CmdResult<()> {
    let name = canon.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let denied_names = [".env", "auth.json", "config.yaml"];
    if denied_names.contains(&name.as_str())
        || name.ends_with(".db")
        || name.ends_with(".db-wal")
        || name.ends_with(".db-shm")
    {
        return Err(err(ErrorCode::EPathDenied, format!("file name '{name}' is never writable")));
    }
    let ext_ok = canon.extension().map(|e| e.to_string_lossy().eq_ignore_ascii_case("md")).unwrap_or(false);
    if !ext_ok && !skills_dir.is_some_and(|d| is_skill_text_file(canon, d)) {
        return Err(err(ErrorCode::EPathDenied, "only .md files are writable (and text scripts inside the app's own skills)").with_detail(display_path(canon)));
    }
    Ok(())
}

fn synced_error(p: &Path) -> CommandError {
    err(ErrorCode::EReadOnlyTarget, "skill đồng bộ là bản cache chỉ đọc; hãy lưu qua thẻ đề xuất skill")
        .with_detail(display_path(p))
}

/// Write rules for an existing file. Returns the canonical path.
pub fn guard_write_existing(candidate: &Path, roots: &[PathBuf]) -> CmdResult<PathBuf> {
    guard_write_existing_in(candidate, roots, None)
}

/// `guard_write_existing` that also accepts the text files of a skill below `skills_dir`.
pub fn guard_write_existing_in(candidate: &Path, roots: &[PathBuf], skills_dir: Option<&Path>) -> CmdResult<PathBuf> {
    if is_synced_skill_path(candidate) {
        return Err(synced_error(candidate));
    }
    precheck(candidate, roots)?;
    if is_symlink(candidate) {
        return Err(err(ErrorCode::EPathDenied, "target is a symlink or junction").with_detail(display_path(candidate)));
    }
    let canon = std::fs::canonicalize(candidate).map_err(|e| CommandError::io("resolve target", &e))?;
    if is_synced_skill_path(&canon) {
        return Err(synced_error(&canon));
    }
    let roots_c = canonical_roots(roots);
    if !within_any(&canon, &roots_c) {
        return Err(err(ErrorCode::EPathDenied, "target is outside the allowed roots").with_detail(display_path(&canon)));
    }
    write_name_checks(&canon, skills_dir)?;
    let meta = std::fs::metadata(&canon).map_err(|e| CommandError::io("stat target", &e))?;
    if !meta.is_file() {
        return Err(err(ErrorCode::EPathDenied, "target is not a regular file"));
    }
    if meta.len() > MAX_WRITE_BYTES {
        return Err(err(ErrorCode::EPathDenied, "target is larger than 2 MiB"));
    }
    Ok(canon)
}

/// Write rules for a file to be created. The nearest existing ancestor is canonicalized and must lie
/// under a root; the remaining components are appended. Returns the canonical (to-be) path.
pub fn guard_write_new(candidate: &Path, roots: &[PathBuf]) -> CmdResult<PathBuf> {
    guard_write_new_in(candidate, roots, None)
}

/// `guard_write_new` that also accepts the text files of a skill below `skills_dir`.
pub fn guard_write_new_in(candidate: &Path, roots: &[PathBuf], skills_dir: Option<&Path>) -> CmdResult<PathBuf> {
    if is_synced_skill_path(candidate) {
        return Err(synced_error(candidate));
    }
    precheck(candidate, roots)?;
    if std::fs::symlink_metadata(candidate).is_ok() {
        return Err(err(ErrorCode::ETargetExists, "target already exists").with_detail(display_path(candidate)));
    }
    let mut existing = candidate.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if existing.exists() {
            break;
        }
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(n), Some(p)) => {
                rest.push(n);
                existing = p.to_path_buf();
            }
            _ => return Err(err(ErrorCode::ENotFound, "no existing parent directory")),
        }
    }
    if is_symlink(&existing) && rest.is_empty() {
        return Err(err(ErrorCode::EPathDenied, "target is a symlink or junction"));
    }
    let mut canon = std::fs::canonicalize(&existing).map_err(|e| CommandError::io("resolve parent", &e))?;
    for n in rest.iter().rev() {
        canon.push(n);
    }
    if is_synced_skill_path(&canon) {
        return Err(synced_error(&canon));
    }
    let roots_c = canonical_roots(roots);
    if !within_any(&canon, &roots_c) {
        return Err(err(ErrorCode::EPathDenied, "target is outside the allowed roots").with_detail(display_path(&canon)));
    }
    write_name_checks(&canon, skills_dir)?;
    Ok(canon)
}

/// Atomic write: temp file in the same dir -> write -> sync_all -> rename over target.
/// If anything fails before the rename the target is untouched; the temp file is cleaned up by
/// tempfile's own drop guard (not a delete of user data).
pub fn atomic_write(target: &Path, bytes: &[u8]) -> CmdResult<()> {
    let dir = target.parent().ok_or_else(|| err(ErrorCode::EIo, "target has no parent directory"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| CommandError::io("create temp file", &e))?;
    tmp.write_all(bytes).map_err(|e| CommandError::io("write temp file", &e))?;
    tmp.as_file().sync_all().map_err(|e| CommandError::io("sync temp file", &e))?;
    // The new file takes the place of the old one: keep its permissions (a script stays executable).
    if let Ok(meta) = std::fs::metadata(target) {
        if !meta.permissions().readonly() {
            tmp.as_file().set_permissions(meta.permissions()).map_err(|e| CommandError::io("set file permissions", &e))?;
        }
    }
    tmp.persist(target).map_err(|e| CommandError::io("rename temp file over target", &e.error))?;
    Ok(())
}

/// Copy `target` to `<file>.<tag>.<ts>` (then `-1`, `-2`, ... on collision) with `create_new`,
/// so an existing backup is never overwritten. Returns the backup path.
pub fn backup_copy(target: &Path, tag: &str, ts: &str) -> CmdResult<PathBuf> {
    let name = target.file_name().ok_or_else(|| err(ErrorCode::EIo, "target has no file name"))?.to_string_lossy().to_string();
    let dir = target.parent().ok_or_else(|| err(ErrorCode::EIo, "target has no parent directory"))?;
    let original = std::fs::read(target).map_err(|e| CommandError::io("read target for backup", &e))?;
    for i in 0..1000u32 {
        let cand = if i == 0 { dir.join(format!("{name}.{tag}.{ts}")) } else { dir.join(format!("{name}.{tag}.{ts}-{i}")) };
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&cand) {
            Ok(mut f) => {
                f.write_all(&original).map_err(|e| CommandError::io("write backup", &e))?;
                f.sync_all().map_err(|e| CommandError::io("sync backup", &e))?;
                return Ok(cand);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(CommandError::io("create backup", &e)),
        }
    }
    Err(err(ErrorCode::EIo, "could not find a free backup name"))
}

/// Rename `from` to `to`, failing with `AlreadyExists` instead of replacing an existing `to`
/// (Windows: `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`; Linux/macOS: `renameat2`
/// `RENAME_NOREPLACE`, else hard link + unlink of the old name). The check and the rename are one
/// OS call, so there is no check-then-rename window. Cleanup is disabled on the `TempPath`
/// wrapper before anything else, so neither success nor failure can delete `from`.
pub fn rename_noclobber(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tp = tempfile::TempPath::try_from_path(from)?;
    tp.disable_cleanup(true);
    match tp.persist_noclobber(to) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Windows marks the source FILE_ATTRIBUTE_TEMPORARY on a failed persist; `keep`
            // resets it to normal. Cleanup stays disabled either way.
            let error = e.error;
            let _ = e.path.keep();
            Err(error)
        }
    }
}

/// Rename `target` to the first free `<file>.<tag>.<ts>[-n]` sibling using a no-replace rename
/// (used to move a created file aside on undo). Never deletes and never replaces an existing file.
pub fn rename_to_free_sibling(target: &Path, tag: &str, ts: &str) -> CmdResult<PathBuf> {
    let name = target.file_name().ok_or_else(|| err(ErrorCode::EIo, "target has no file name"))?.to_string_lossy().to_string();
    let dir = target.parent().ok_or_else(|| err(ErrorCode::EIo, "target has no parent directory"))?;
    for i in 0..1000u32 {
        let cand = if i == 0 { dir.join(format!("{name}.{tag}.{ts}")) } else { dir.join(format!("{name}.{tag}.{ts}-{i}")) };
        match rename_noclobber(target, &cand) {
            Ok(()) => return Ok(cand),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(CommandError::io("rename created file", &e)),
        }
    }
    Err(err(ErrorCode::EIo, "could not find a free name"))
}
