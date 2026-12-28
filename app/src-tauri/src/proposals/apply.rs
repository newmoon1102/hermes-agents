//! Apply planning (dry run) and the guarded write steps (T2 §5.4-5.7).
//! The only filesystem mutations are: backup copy (create_new), temp file + rename, create_dir_all for
//! a new file's parent inside an allowed root, and rename of a created file on undo. Nothing deletes.

use super::diff;
use super::resolve::{resolve_target, ApplyCtx};
use crate::error::{err, CmdResult};
use crate::fs_guard;
use crate::library::memory;
use crate::model::*;
use std::path::{Path, PathBuf};

/// A fully checked, ready-to-write change.
#[derive(Debug, Clone)]
pub struct Plan {
    pub action: ApplyAction,
    /// Canonical target path.
    pub target: PathBuf,
    pub before: Option<Vec<u8>>,
    pub after: Vec<u8>,
    pub match_count: Option<u32>,
    pub hash_before: Option<String>,
    pub warnings: Vec<String>,
}

/// Result of planning: either a plan, or the deny reasons plus what was learned on the way.
pub struct PlanOutcome {
    pub action: ApplyAction,
    pub target: Option<PathBuf>,
    pub match_count: Option<u32>,
    pub hash_before: Option<String>,
    pub warnings: Vec<String>,
    pub plan: Result<Plan, Vec<CommandError>>,
}

impl PlanOutcome {
    fn deny(action: ApplyAction, target: Option<PathBuf>, e: CommandError) -> Self {
        PlanOutcome { action, target, match_count: None, hash_before: None, warnings: Vec::new(), plan: Err(vec![e]) }
    }
}

pub fn action_for(block: &ProposalBlock) -> ApplyAction {
    match &block.old {
        Some(OldSpec::Exact { .. }) => ApplyAction::Replace,
        Some(OldSpec::SectionAfter { .. }) => ApplyAction::InsertAfterSection,
        Some(OldSpec::NewEntry) => ApplyAction::AppendEntry,
        Some(OldSpec::NewFile) => ApplyAction::CreateFile,
        None => ApplyAction::None,
    }
}

fn is_all_crlf(text: &str) -> bool {
    let lf = text.matches('\n').count();
    lf > 0 && text.matches("\r\n").count() == lf
}

fn line_of(text: &str, byte_idx: usize) -> usize {
    text[..byte_idx].matches('\n').count() + 1
}

fn memory_limit_for(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let parent = path.parent()?.file_name()?.to_string_lossy().to_lowercase();
    if parent == "memories" { memory::char_limit(&name) } else { None }
}

/// Insert `new` at the end of the section that starts at the heading line (exactly once).
fn insert_after_section(text: &str, heading: &str, new: &str) -> Result<String, CommandError> {
    let lines: Vec<&str> = text.split('\n').collect();
    let level_of = |l: &str| {
        let n = l.chars().take_while(|c| *c == '#').count();
        if n > 0 && l[n..].starts_with(' ') { Some(n) } else { None }
    };
    let want = heading.trim();
    let matches_heading = |l: &str| {
        let lt = l.trim_end();
        if want.starts_with('#') {
            lt == want
        } else {
            level_of(lt).map(|n| lt[n..].trim() == want).unwrap_or(false)
        }
    };
    let mut fence = false;
    let mut hits = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if !fence && matches_heading(l) {
            hits.push(i);
        }
    }
    if hits.is_empty() {
        return Err(err(ErrorCode::EOldNotFound, format!("heading not found: {want}")));
    }
    if hits.len() > 1 {
        let ls: Vec<String> = hits.iter().map(|i| (i + 1).to_string()).collect();
        return Err(err(ErrorCode::EOldNotUnique, format!("heading occurs {} times", hits.len())).with_detail(format!("lines {}", ls.join(", "))));
    }
    let h = hits[0];
    let level = level_of(lines[h].trim_end()).unwrap_or(6);
    let mut fence = false;
    let mut next = None;
    for (i, l) in lines.iter().enumerate().skip(h + 1) {
        if l.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if !fence {
            if let Some(n) = level_of(l.trim_end()) {
                if n <= level {
                    next = Some(i);
                    break;
                }
            }
        }
    }
    let end = next.unwrap_or(lines.len());
    let mut head: Vec<&str> = lines[..end].to_vec();
    while head.len() > h + 1 && head.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        head.pop();
    }
    let mut out = head.join("\n");
    out.push_str("\n\n");
    out.push_str(new.trim_end_matches('\n'));
    match next {
        Some(n) => {
            out.push_str("\n\n");
            out.push_str(&lines[n..].join("\n"));
        }
        None => out.push('\n'),
    }
    Ok(out)
}

fn append_entry(text: &str, new: &str) -> String {
    if text.trim().is_empty() {
        return format!("{}\n", new.trim_end_matches('\n'));
    }
    // Copy the separator style already present (whitespace around the first '§').
    let sep = match text.find('§') {
        Some(i) => {
            let before = &text[..i];
            let after = &text[i + '§'.len_utf8()..];
            let pre: String = before.chars().rev().take_while(|c| c.is_whitespace()).collect::<Vec<_>>().into_iter().rev().collect();
            let post: String = after.chars().take_while(|c| c.is_whitespace()).collect();
            let pre = if pre.is_empty() { "\n".to_string() } else { pre };
            let post = if post.is_empty() { "\n".to_string() } else { post };
            format!("{pre}§{post}")
        }
        None => "\n§\n".to_string(),
    };
    let ends_nl = text.ends_with('\n');
    let mut out = text.trim_end_matches(['\n', '\r']).to_string();
    out.push_str(&sep);
    out.push_str(new.trim_end_matches('\n'));
    if ends_nl {
        out.push('\n');
    }
    out
}

/// Dry-run: resolve, guard, match and compute the new content. Writes nothing.
pub fn plan(block: &ProposalBlock, ctx: &ApplyCtx) -> PlanOutcome {
    let action = action_for(block);
    if block.format != ProposalFormat::LearningReviewer {
        return PlanOutcome::deny(ApplyAction::None, None, err(ErrorCode::EInvalidState, "curator actions are advisory; approve means acknowledge"));
    }
    if !block.applicable {
        return PlanOutcome::deny(action, None, err(ErrorCode::EInvalidState, "block has parse errors and cannot be applied"));
    }
    let (Some(target), Some(old), Some(new)) = (&block.target, &block.old, &block.new_text) else {
        return PlanOutcome::deny(action, None, err(ErrorCode::EInvalidState, "block lacks target, Old or New"));
    };
    let kind = block.kind;
    match (action, kind) {
        (ApplyAction::AppendEntry, k) if k != Some(ProposalKind::Memory) => {
            return PlanOutcome::deny(action, None, err(ErrorCode::EInvalidState, "'new entry' is only valid for memory proposals"))
        }
        (ApplyAction::CreateFile, Some(ProposalKind::Memory)) => {
            return PlanOutcome::deny(action, None, err(ErrorCode::EInvalidState, "memory proposals cannot create files"))
        }
        _ => {}
    }
    let creating = action == ApplyAction::CreateFile;
    let candidate = match resolve_target(target, kind, creating, ctx) {
        Ok(c) => c,
        Err(e) => return PlanOutcome::deny(action, None, e),
    };
    let guarded = if creating {
        fs_guard::guard_write_new_in(&candidate, &ctx.write_roots(), Some(&ctx.agent_home.join("skills")))
    } else {
        fs_guard::guard_write_existing_in(&candidate, &ctx.write_roots(), Some(&ctx.agent_home.join("skills")))
    };
    let canon = match guarded {
        Ok(c) => c,
        Err(e) => return PlanOutcome::deny(action, Some(candidate), e),
    };
    let mut warnings = Vec::new();
    if fs_guard::is_skill_text_file(&canon, &ctx.agent_home.join("skills")) {
        warnings.push("Đây là file script hoặc dữ liệu của skill: agent có thể chạy hoặc dùng nó ở các việc sau. Hãy xem kỹ thay đổi.".to_string());
    }
    if creating {
        let mut after = new.clone();
        if !after.ends_with('\n') {
            after.push('\n');
        }
        return PlanOutcome {
            action,
            target: Some(canon.clone()),
            match_count: None,
            hash_before: None,
            warnings: warnings.clone(),
            plan: Ok(Plan { action, target: canon, before: None, after: after.into_bytes(), match_count: None, hash_before: None, warnings }),
        };
    }
    let bytes = match std::fs::read(&canon) {
        Ok(b) => b,
        Err(e) => return PlanOutcome::deny(action, Some(canon), CommandError::io("read target", &e)),
    };
    let hash_before = crate::util::sha256_hex(&bytes);
    let mut out = PlanOutcome { action, target: Some(canon.clone()), match_count: None, hash_before: Some(hash_before.clone()), warnings: warnings.clone(), plan: Err(Vec::new()) };
    let text = match String::from_utf8(bytes.clone()) {
        Ok(t) => t,
        Err(_) => {
            out.plan = Err(vec![err(ErrorCode::EParse, "target is not valid UTF-8")]);
            return out;
        }
    };
    let crlf = is_all_crlf(&text);
    let conv = |s: &str| if crlf { s.replace("\r\n", "\n").replace('\n', "\r\n") } else { s.to_string() };
    let result: Result<String, CommandError> = match old {
        OldSpec::Exact { text: old_text } => {
            let o = conv(old_text);
            let n = conv(new);
            let idx: Vec<usize> = text.match_indices(&o).map(|(i, _)| i).collect();
            out.match_count = Some(idx.len() as u32);
            match idx.len() {
                1 => Ok(text.replacen(&o, &n, 1)),
                0 => {
                    let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
                    let e = err(ErrorCode::EOldNotFound, "Old text was not found in the target");
                    Err(if !squash(&o).is_empty() && squash(&text).contains(&squash(&o)) { e.with_detail("khác khoảng trắng/xuống dòng") } else { e })
                }
                k => {
                    let ls: Vec<String> = idx.iter().map(|i| line_of(&text, *i).to_string()).collect();
                    Err(err(ErrorCode::EOldNotUnique, format!("Old text occurs {k} times")).with_detail(format!("lines {}", ls.join(", "))))
                }
            }
        }
        OldSpec::SectionAfter { heading } => {
            let lf = if crlf { text.replace("\r\n", "\n") } else { text.clone() };
            insert_after_section(&lf, heading, &new.replace("\r\n", "\n")).map(|r| {
                out.match_count = Some(1);
                conv(&r)
            })
        }
        OldSpec::NewEntry => {
            let lf = if crlf { text.replace("\r\n", "\n") } else { text.clone() };
            Ok(conv(&append_entry(&lf, &new.replace("\r\n", "\n"))))
        }
        OldSpec::NewFile => Err(err(ErrorCode::EInvalidState, "unexpected new-file spec")),
    };
    let after = match result {
        Ok(a) => a,
        Err(e) => {
            out.plan = Err(vec![e]);
            return out;
        }
    };
    if let Some(limit) = memory_limit_for(&canon) {
        let n = after.chars().count() as u32;
        if n > limit {
            out.plan = Err(vec![err(ErrorCode::ELimit, format!("result has {n} characters; limit is {limit}"))]);
            return out;
        }
    }
    if after == text {
        warnings.push("change produces identical content".to_string());
    }
    out.warnings = warnings.clone();
    out.plan = Ok(Plan {
        action,
        target: canon,
        before: Some(bytes),
        after: after.into_bytes(),
        match_count: out.match_count,
        hash_before: Some(hash_before),
        warnings,
    });
    out
}

/// Build the preview DTO for a learning block.
pub fn preview(block: &ProposalBlock, ctx: &ApplyCtx) -> ApplyPreview {
    let o = plan(block, ctx);
    let (allowed, deny_reasons, hunks) = match &o.plan {
        Ok(p) => {
            let before = p.before.as_ref().map(|b| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
            (true, Vec::new(), diff::hunks(&before, &String::from_utf8_lossy(&p.after)))
        }
        Err(reasons) => (false, reasons.clone(), Vec::new()),
    };
    ApplyPreview {
        block_ref: block.block_ref.clone(),
        target_path: o.target.as_ref().map(|t| fs_guard::display_path(t)),
        action: o.action,
        allowed,
        deny_reasons,
        match_count: o.match_count,
        hash_before: o.hash_before,
        hunks,
        warnings: o.warnings,
    }
}

/// Write a checked plan: backup (if the file exists) then atomic write. Returns (backupPath, hashAfter).
pub fn write_plan(p: &Plan, ts: &str) -> CmdResult<(Option<PathBuf>, String)> {
    let backup = if p.before.is_some() { Some(fs_guard::backup_copy(&p.target, "bak", ts)?) } else { None };
    if p.action == ApplyAction::CreateFile {
        let dir = p.target.parent().ok_or_else(|| err(ErrorCode::EIo, "target has no parent"))?;
        std::fs::create_dir_all(dir).map_err(|e| CommandError::io("create parent directories", &e))?;
        create_new_atomic(&p.target, &p.after)?;
    } else {
        fs_guard::atomic_write(&p.target, &p.after)?;
    }
    let written = std::fs::read(&p.target).map_err(|e| CommandError::io("re-read target", &e))?;
    Ok((backup, crate::util::sha256_hex(&written)))
}

/// Temp file + rename that refuses to replace an existing file.
fn create_new_atomic(target: &Path, bytes: &[u8]) -> CmdResult<()> {
    use std::io::Write;
    let dir = target.parent().ok_or_else(|| err(ErrorCode::EIo, "target has no parent"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| CommandError::io("create temp file", &e))?;
    tmp.write_all(bytes).map_err(|e| CommandError::io("write temp file", &e))?;
    tmp.as_file().sync_all().map_err(|e| CommandError::io("sync temp file", &e))?;
    tmp.persist_noclobber(target).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            err(ErrorCode::ETargetExists, "target already exists")
        } else {
            CommandError::io("rename temp file", &e.error)
        }
    })?;
    Ok(())
}
