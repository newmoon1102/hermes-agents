//! Skill package import: `.md` (a SKILL.md) or `.skill` / `.zip` (a zip package like Claude's).
//! Everything here is pure parsing and validation in memory; nothing is written until the whole package
//! has passed. Install and audit are in `run_import` (the Tauri command is a thin wrapper around it).
//!
//! Limits are enforced while reading, not only from the zip headers (a header can lie).

use super::skills::{collapse_ws, first_body_line, parse_frontmatter, FileSkillStore, DESCRIPTION_MAX, FRONTMATTER_MAX_BYTES};
use crate::agent::tools::neutralize_for_display;
use crate::agent::valid_skill_name;
use crate::audit::AuditLog;
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::util::{rfc3339, sha256_hex};
use std::collections::{BTreeSet, HashSet};
use std::io::{Cursor, Read};

pub const MAX_UPLOAD_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_FILES: usize = 200;
/// Directory entries count too, so an archive of millions of empty folders is refused early.
pub const MAX_ENTRIES: usize = 1000;
pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: usize = 10 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 200;
const MAX_COMPONENT_BYTES: usize = 100;

/// A validated skill, ready to install. `files[0]` is always `SKILL.md`; paths are relative and unique.
#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub description: String,
    pub files: Vec<(String, Vec<u8>)>,
    pub warnings: Vec<String>,
}

impl Package {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|(_, b)| b.len() as u64).sum()
    }
}

pub fn report_of(pkg: &Package, exists: bool, installed: bool) -> SkillImportReport {
    SkillImportReport {
        name: pkg.name.clone(),
        description: pkg.description.clone(),
        files: pkg.files.iter().map(|(p, b)| SkillImportFile { path: p.clone(), size_bytes: b.len() as u64 }).collect(),
        total_bytes: pkg.total_bytes(),
        exists,
        installed,
        warnings: pkg.warnings.clone(),
    }
}

// ---------------------------------------------------------------- base64

fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Standard alphabet with `=` padding. ASCII whitespace is ignored; anything else is an error.
/// The decoded size is capped at `MAX_UPLOAD_BYTES`.
pub fn decode_base64(text: &str) -> CmdResult<Vec<u8>> {
    decode_base64_max(text, MAX_UPLOAD_BYTES)
}

/// [`decode_base64`] with the decoded size capped at `max` bytes.
pub fn decode_base64_max(text: &str, max: usize) -> CmdResult<Vec<u8>> {
    if text.len() > max / 3 * 4 + 8192 {
        return Err(err(ErrorCode::ELimit, format!("file is larger than {} MiB", max / 1024 / 1024)));
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    let (mut data_chars, mut pad) = (0usize, 0usize);
    for (i, c) in text.bytes().enumerate() {
        if matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0x0c) {
            continue;
        }
        if c == b'=' {
            pad += 1;
            if pad > 2 {
                return Err(err(ErrorCode::EParse, "invalid base64: too much padding"));
            }
            continue;
        }
        if pad > 0 {
            return Err(err(ErrorCode::EParse, format!("invalid base64: data after padding (offset {i})")));
        }
        let Some(v) = b64_val(c) else {
            return Err(err(ErrorCode::EParse, format!("invalid base64 character at offset {i}")));
        };
        data_chars += 1;
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
            if out.len() > max {
                return Err(err(ErrorCode::ELimit, format!("file is larger than {} MiB", max / 1024 / 1024)));
            }
        }
    }
    if (data_chars + pad) % 4 != 0 || data_chars % 4 == 1 {
        return Err(err(ErrorCode::EParse, "invalid base64: wrong length or padding"));
    }
    Ok(out)
}

// ---------------------------------------------------------------- names and paths

fn shown(s: &str) -> String {
    let t: String = neutralize_for_display(s).chars().take(80).map(|c| if c.is_control() { '?' } else { c }).collect();
    if s.chars().count() > 80 {
        t + "…"
    } else {
        t
    }
}

/// Lowercase, spaces and `_` -> `-`, collapse repeated `-`, trim `-`, max 64; then the normal skill-name rule.
pub fn normalize_name(raw: &str) -> CmdResult<String> {
    let mut out = String::new();
    let mut last_dash = false;
    for c in raw.trim().chars() {
        let c = match c {
            ' ' | '_' | '-' => '-',
            c => c.to_ascii_lowercase(),
        };
        if c == '-' {
            if !last_dash {
                out.push('-');
            }
            last_dash = true;
        } else {
            out.push(c);
            last_dash = false;
        }
    }
    let t: String = out.trim_matches('-').chars().take(64).collect();
    let t = t.trim_matches('-').to_string();
    valid_skill_name(&t).map_err(|_| {
        err(ErrorCode::EParse, format!("'{}' cannot be turned into a valid skill name (use a-z, 0-9 and '-', max 64)", shown(raw)))
    })?;
    Ok(t)
}

const RESERVED: &[&str] = &["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"];

/// Names the app itself owns or the agent may never write; a skill package must not carry them.
fn is_app_owned_name(lower: &str) -> bool {
    matches!(lower, "settings.json" | "audit.jsonl" | ".env" | "auth.json" | "config.yaml") || lower.ends_with(".db") || lower.ends_with(".db-wal") || lower.ends_with(".db-shm")
}

/// Relative path inside a skill folder: `/`-separated, no empty/`.`/`..` parts, no absolute or drive paths,
/// no backslash, NUL or control characters, no Windows-reserved names (also with trailing spaces or dots),
/// only ASCII `[A-Za-z0-9._-]` in names, no app-owned file names.
/// Used for package entries and for `skill_view`'s `file` argument.
pub fn validate_rel_path(p: &str) -> CmdResult<()> {
    validate_path(p, true)
}

/// Path rules for reading a file that is already in a skill folder (`skill_view`'s `file`, the file list):
/// the same safety rules as `validate_rel_path` (no `..`, absolute, backslash, drive, NUL, control, hidden or
/// bidi characters, reserved device names), but spaces and non-ASCII letters are fine, so hand-made files work.
pub fn validate_view_path(p: &str) -> CmdResult<()> {
    validate_path(p, false)
}

fn validate_path(p: &str, ascii_only: bool) -> CmdResult<()> {
    let deny = |why: &str| err(ErrorCode::EPathDenied, format!("path '{}' is not allowed: {why}", shown(p)));
    if p.is_empty() {
        return Err(deny("empty"));
    }
    if p.len() > MAX_PATH_BYTES {
        return Err(deny("too long"));
    }
    if p.contains('\0') {
        return Err(deny("contains a NUL character"));
    }
    if p.contains('\\') {
        return Err(deny("contains a backslash"));
    }
    if p.starts_with('/') {
        return Err(deny("absolute path"));
    }
    for part in p.split('/') {
        if part.is_empty() {
            return Err(deny("empty path segment"));
        }
        if part == "." || part == ".." {
            return Err(deny("'.' or '..' segment"));
        }
        if part.len() > MAX_COMPONENT_BYTES {
            return Err(deny("a path segment is too long"));
        }
        if part.contains(':') {
            return Err(deny("contains ':' (drive letter or stream)"));
        }
        if part.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*')) {
            return Err(deny("contains a control or reserved character"));
        }
        if part.ends_with('.') || part.ends_with(' ') || part.starts_with(' ') {
            return Err(deny("segment starts with a space or ends with a space or dot"));
        }
        let stem = part.split('.').next().unwrap_or("").trim_end_matches([' ', '.']).to_ascii_uppercase();
        if RESERVED.contains(&stem.as_str()) {
            return Err(deny("reserved device name"));
        }
        if ascii_only {
            // ASCII only: no look-alike digits (COM¹), no combining marks (NFC/NFD twins), no bidi or invisible characters.
            if !part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
                return Err(deny("only ASCII letters, digits, '.', '_' and '-' are allowed in file and folder names"));
            }
        } else if neutralize_for_display(part) != part {
            return Err(deny("contains a hidden, bidirectional or control character"));
        }
    }
    let last = p.rsplit('/').next().unwrap_or("").to_lowercase();
    if is_app_owned_name(&last) {
        return Err(deny("file name is reserved for the app"));
    }
    Ok(())
}

// ---------------------------------------------------------------- SKILL.md

fn hidden_count(s: &str) -> usize {
    // `neutralize_for_display` turns each bidi/zero-width/control character into a `<U+XXXX>` escape
    s.chars().filter(|c| neutralize_for_display(&c.to_string()) != c.to_string()).count()
}

/// Name, description and the package from the raw bytes. `hint` is the file stem or folder name.
/// SKILL.md is installed exactly as uploaded (license, allowed-tools and other keys stay); only the report
/// carries the name and description the app derived.
fn finish(hint: &str, skill_md: &[u8], others: Vec<(String, Vec<u8>)>) -> CmdResult<Package> {
    if skill_md.len() > MAX_FILE_BYTES {
        return Err(err(ErrorCode::ELimit, format!("'SKILL.md' is larger than the per-file limit of {MAX_FILE_BYTES} bytes")));
    }
    let text = std::str::from_utf8(skill_md).map_err(|_| err(ErrorCode::EParse, "SKILL.md is not valid UTF-8 text"))?;
    if text.contains('\0') {
        return Err(err(ErrorCode::EParse, "SKILL.md contains a NUL character"));
    }
    let (fm, body) = parse_frontmatter(text);
    if fm.oversized {
        return Err(err(ErrorCode::ELimit, format!("the frontmatter (the part between the first two '---' lines) is larger than {} KiB", FRONTMATTER_MAX_BYTES / 1024)));
    }
    let fm_name = fm.name.as_deref().map(str::trim).unwrap_or("").to_string();
    let mut warnings = Vec::new();

    let name = if fm_name.is_empty() {
        let n = normalize_name(hint).map_err(|_| {
            err(ErrorCode::EParse, format!("SKILL.md has no 'name:' and the file name '{}' does not give a valid skill name; add 'name:' to the frontmatter", shown(hint)))
        })?;
        warnings.push(format!("SKILL.md has no name; '{n}' was taken from the file name"));
        n
    } else {
        let n = normalize_name(&fm_name)?;
        if n != fm_name {
            warnings.push(format!("name '{}' was changed to '{n}' to fit the skill-name rule", shown(&fm_name)));
        }
        n
    };

    let raw_desc = fm.description.clone().unwrap_or_default();
    let hidden_in_desc = hidden_count(&raw_desc);
    let mut desc = collapse_ws(&raw_desc);
    if desc.is_empty() {
        desc = first_body_line(&body).ok_or_else(|| err(ErrorCode::EParse, "SKILL.md has no description and no text to take one from"))?;
        warnings.push("SKILL.md has no one-line description; the first line of the text is used".to_string());
    }
    if desc.chars().count() > DESCRIPTION_MAX {
        desc = desc.chars().take(DESCRIPTION_MAX).collect();
        warnings.push(format!("description was cut to {DESCRIPTION_MAX} characters"));
    }
    let hidden_total = hidden_count(&text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n"));
    if hidden_in_desc > 0 {
        warnings.push(format!("the description contains {hidden_in_desc} hidden or control characters (bidi, zero-width, escape); they are shown as <U+XXXX> here and in the prompt. Check the text before installing"));
    } else if hidden_total > 0 {
        warnings.push(format!("SKILL.md contains {hidden_total} hidden or control characters (bidi, zero-width, escape); the agent would read them but they are not visible. Check the text before installing"));
    }

    let mut files = vec![("SKILL.md".to_string(), skill_md.to_vec())];
    files.extend(others);
    let total: usize = files.iter().map(|(_, b)| b.len()).sum();
    if total > MAX_TOTAL_BYTES {
        return Err(err(ErrorCode::ELimit, format!("package is {total} bytes unpacked; the limit is {MAX_TOTAL_BYTES}")));
    }
    Ok(Package { name, description: neutralize_for_display(&desc), files, warnings })
}

// ---------------------------------------------------------------- entry points

fn base_name(file_name: &str) -> &str {
    file_name.rsplit(['/', '\\']).next().unwrap_or("")
}

/// File name without the package extension (`my-skill.skill` -> `my-skill`).
fn stem_of(base: &str) -> String {
    let lower = base.to_lowercase();
    for ext in [".skill", ".zip", ".md"] {
        if lower.ends_with(ext) {
            return base[..base.len() - ext.len()].to_string();
        }
    }
    base.to_string()
}

/// Parse and fully validate an upload. `file_name` decides the format (`.md`, `.skill`, `.zip`).
pub fn parse_package(file_name: &str, bytes: &[u8]) -> CmdResult<Package> {
    if bytes.is_empty() {
        return Err(err(ErrorCode::EParse, "the file is empty"));
    }
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err(err(ErrorCode::ELimit, format!("upload is {} bytes; the limit is {MAX_UPLOAD_BYTES}", bytes.len())));
    }
    let base = base_name(file_name);
    let lower = base.to_lowercase();
    let stem = stem_of(base);
    if lower.ends_with(".md") {
        finish(&stem, bytes, Vec::new())
    } else if lower.ends_with(".skill") || lower.ends_with(".zip") {
        parse_zip(&stem, bytes)
    } else {
        Err(err(ErrorCode::EParse, "unsupported file type; use .skill, .zip or .md"))
    }
}

fn zip_err(what: &str, e: impl std::fmt::Display) -> crate::model::CommandError {
    err(ErrorCode::EParse, format!("{what}: {e}"))
}

fn parse_zip(stem: &str, bytes: &[u8]) -> CmdResult<Package> {
    use zip::CompressionMethod;
    if !(bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")) {
        return Err(err(ErrorCode::EParse, "the file is not a zip archive (a .skill file must be a zip package)"));
    }
    let mut ar = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| zip_err("cannot read the zip archive", e))?;
    if ar.len() > MAX_ENTRIES {
        return Err(err(ErrorCode::ELimit, format!("archive has {} entries; the limit is {MAX_ENTRIES}", ar.len())));
    }
    // The reader keeps one entry per name, so duplicates (and overlapping entries, the classic zip-bomb layout)
    // have to be asked for explicitly.
    if ar.has_duplicate_names() {
        return Err(err(ErrorCode::EParse, "the archive has duplicate entry names"));
    }
    if ar.has_overlapping_entries().map_err(|e| zip_err("cannot check the zip archive", e))? {
        return Err(err(ErrorCode::EParse, "the archive has overlapping entries (corrupt or malicious)"));
    }
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut seen_lower: HashSet<String> = HashSet::new();
    let (mut total, mut ignored) = (0usize, 0usize);

    for i in 0..ar.len() {
        // Metadata first, without decompressing: encrypted or symlink entries are never read.
        let (name, is_dir, symlink, encrypted, method, declared) = {
            let f = ar.by_index_raw(i).map_err(|e| zip_err("cannot read a zip entry", e))?;
            let name = f.name().map_err(|e| zip_err("an entry name is not valid text", e))?.to_string();
            (name, f.is_dir(), f.is_symlink(), f.encrypted(), f.compression(), f.size())
        };
        let path = name.strip_suffix('/').unwrap_or(&name).to_string();
        if path.is_empty() {
            continue;
        }
        if path.split('/').next() == Some("__MACOSX") || path.rsplit('/').next() == Some(".DS_Store") {
            ignored += 1;
            continue;
        }
        validate_rel_path(&path)?;
        if symlink {
            return Err(err(ErrorCode::EPathDenied, format!("'{}' is a symbolic link; links are not allowed in a skill package", shown(&path))));
        }
        if encrypted {
            return Err(err(ErrorCode::EParse, format!("'{}' is encrypted; password-protected packages are not supported", shown(&path))));
        }
        if !matches!(method, CompressionMethod::Stored | CompressionMethod::Deflated) {
            return Err(err(ErrorCode::EParse, format!("'{}' uses an unsupported compression method (only stored and deflate are supported)", shown(&path))));
        }
        if !seen.insert(path.clone()) {
            return Err(err(ErrorCode::EParse, format!("'{}' appears twice in the archive", shown(&path))));
        }
        if !seen_lower.insert(path.to_lowercase()) {
            return Err(err(ErrorCode::EParse, format!("'{}' differs only by letter case from another entry", shown(&path))));
        }
        if is_dir {
            continue;
        }
        if entries.len() >= MAX_FILES {
            return Err(err(ErrorCode::ELimit, format!("archive has more than {MAX_FILES} files")));
        }
        if declared > MAX_FILE_BYTES as u64 {
            return Err(err(ErrorCode::ELimit, format!("'{}' is {declared} bytes unpacked; the per-file limit is {MAX_FILE_BYTES}", shown(&path))));
        }
        // The real read is bounded by what is left of both limits, whatever the header says.
        let allowed = MAX_FILE_BYTES.min(MAX_TOTAL_BYTES - total);
        let mut f = ar.by_index(i).map_err(|e| zip_err(&format!("cannot read '{}'", shown(&path)), e))?;
        let mut buf = Vec::new();
        (&mut f).take(allowed as u64 + 1).read_to_end(&mut buf).map_err(|e| zip_err(&format!("cannot unpack '{}'", shown(&path)), e))?;
        if buf.len() > allowed {
            return Err(if buf.len() > MAX_FILE_BYTES {
                err(ErrorCode::ELimit, format!("'{}' is larger than the per-file limit of {MAX_FILE_BYTES} bytes", shown(&path)))
            } else {
                err(ErrorCode::ELimit, format!("the package is larger than {MAX_TOTAL_BYTES} bytes unpacked"))
            });
        }
        total += buf.len();
        entries.push((path, buf));
    }

    // Layout: SKILL.md at the root, or inside exactly one top-level folder.
    let has_root = entries.iter().any(|(p, _)| p == "SKILL.md");
    let mut hint = stem.to_string();
    if !has_root {
        let tops: BTreeSet<&str> = entries.iter().filter_map(|(p, _)| p.split_once('/').map(|(t, _)| t)).collect();
        let root_files = entries.iter().any(|(p, _)| !p.contains('/'));
        if entries.is_empty() {
            return Err(err(ErrorCode::EParse, "the archive contains no files"));
        }
        if tops.len() > 1 {
            let list: Vec<&str> = tops.iter().take(5).copied().collect();
            return Err(err(ErrorCode::EParse, format!("the archive has more than one top-level folder ({}); SKILL.md must be at the root or inside exactly one folder", shown(&list.join(", ")))));
        }
        let top = tops.iter().next().copied();
        match top {
            Some(t) if !root_files && entries.iter().any(|(p, _)| p == &format!("{t}/SKILL.md")) => {
                let prefix = format!("{t}/");
                hint = t.to_string();
                for e in entries.iter_mut() {
                    e.0 = e.0[prefix.len()..].to_string();
                }
            }
            _ => return Err(err(ErrorCode::EParse, "SKILL.md was not found at the root of the archive or inside a single top-level folder")),
        }
    }

    // A file cannot also be a folder (`a` and `a/b`).
    // (compared ignoring case: on Windows and macOS `Docs` and `docs/b.md` are the same name)
    let files_set: HashSet<String> = entries.iter().map(|(p, _)| p.to_lowercase()).collect();
    for (p, _) in &entries {
        let mut acc = String::new();
        for part in p.split('/').take(p.split('/').count() - 1) {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            if files_set.contains(&acc.to_lowercase()) {
                return Err(err(ErrorCode::EParse, format!("'{}' is both a file and a folder in the archive", shown(&acc))));
            }
        }
    }

    let idx = entries.iter().position(|(p, _)| p == "SKILL.md").expect("checked above");
    let (_, skill_md) = entries.remove(idx);
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut pkg = finish(&hint, &skill_md, entries)?;
    if ignored > 0 {
        pkg.warnings.push(format!("{ignored} macOS metadata entries (__MACOSX, .DS_Store) were ignored"));
    }
    Ok(pkg)
}

// ---------------------------------------------------------------- install with audit

/// The whole import: decode, validate, report; unless `dry_run`, audit the intent, install, audit the result.
/// A failing audit append before the install stops it; nothing is written before the package has passed.
pub fn run_import(
    store: &FileSkillStore,
    audit: &AuditLog,
    file_name: &str,
    data_base64: &str,
    overwrite: bool,
    dry_run: bool,
) -> CmdResult<SkillImportReport> {
    run_import_with(store, audit, file_name, data_base64, overwrite, dry_run, &|s, p| s.install_package(p))
}

/// `run_import` with the installer replaced (tests inject a failing write).
#[doc(hidden)]
pub fn run_import_with(
    store: &FileSkillStore,
    audit: &AuditLog,
    file_name: &str,
    data_base64: &str,
    overwrite: bool,
    dry_run: bool,
    installer: &dyn Fn(&FileSkillStore, &Package) -> CmdResult<()>,
) -> CmdResult<SkillImportReport> {
    let bytes = decode_base64(data_base64)?;
    let pkg = parse_package(file_name, &bytes)?;
    let exists = store.import_preflight(&pkg)?;
    let mut report = report_of(&pkg, exists, false);
    if dry_run {
        return Ok(report);
    }
    if exists && !overwrite {
        return Err(err(ErrorCode::ETargetExists, format!("skill '{}' already exists; confirm the overwrite to replace its files (old files are backed up)", pkg.name)));
    }
    let target = store.skill_dir(&pkg.name)?;
    let stats = format!("{} files, {} bytes", pkg.files.len(), pkg.total_bytes());
    let entry = |message: String, result: AuditResult, code: Option<ErrorCode>| {
        let mut e = AuditLog::entry(AuditAction::SkillImport, rfc3339(&(store.clock())()));
        e.target_path = Some(target.to_string_lossy().to_string());
        e.reason = Some("skill_import".into());
        e.hash_after = pkg.files.first().map(|(_, b)| sha256_hex(b));
        e.result = result;
        e.error_code = code;
        e.message = Some(message);
        e
    };
    audit.append(&entry(format!("intent: import skill '{}' ({stats}, overwrite={exists})", pkg.name), AuditResult::Ok, None))?;
    match installer(store, &pkg) {
        Ok(()) => {
            audit
                .append(&entry(format!("imported skill '{}' ({stats})", pkg.name), AuditResult::Ok, None))
                .map_err(|e| err(ErrorCode::EAudit, format!("the skill was installed but the result could not be written to the audit log: {}", e.message)))?;
            report.installed = true;
            Ok(report)
        }
        Err(e) => {
            let _ = audit.append(&entry(format!("import of skill '{}' failed: {}", pkg.name, e.message), AuditResult::Error, Some(e.code)));
            Err(e)
        }
    }
}
