//! Proposal workflow: import, preview, approve (backup -> atomic write -> audit), reject, undo.
//! Tauri-independent so `cargo test` drives it with temp dirs and a fixed clock.

use super::apply::{self, Plan};
use super::inbox::Inbox;
use super::parser;
use super::resolve::ApplyCtx;
use crate::audit::AuditLog;
use crate::error::{err, CmdResult};
use crate::fs_guard;
use crate::model::*;
use crate::util::{rfc3339, Clock};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const MAX_IMPORT_BYTES: u64 = 2 * 1024 * 1024;

pub struct ProposalService {
    pub inbox: Inbox,
    pub audit: Arc<AuditLog>,
    pub clock: Clock,
}

impl ProposalService {
    pub fn new(inbox_dir: impl Into<PathBuf>, audit: Arc<AuditLog>, clock: Clock) -> Self {
        ProposalService { inbox: Inbox::load(inbox_dir), audit, clock }
    }

    fn now(&self) -> String {
        rfc3339(&(self.clock)())
    }

    fn stamp(&self) -> String {
        (self.clock)().format("%Y%m%d-%H%M%S").to_string()
    }

    /// Import a file from disk. The path must pass the read guard against `read_roots`.
    pub fn import_path(&mut self, path: &Path, read_roots: &[PathBuf]) -> CmdResult<ProposalDocument> {
        let canon = fs_guard::guard_read(path, read_roots)?;
        self.import_file_unchecked(&canon)
    }

    /// Import a file chosen by the user in the native picker (trusted user choice, size-checked).
    pub fn import_file_unchecked(&mut self, path: &Path) -> CmdResult<ProposalDocument> {
        let meta = std::fs::metadata(path).map_err(|e| CommandError::io("stat proposal file", &e))?;
        if !meta.is_file() {
            return Err(err(ErrorCode::ENotFound, "not a regular file"));
        }
        if meta.len() > MAX_IMPORT_BYTES {
            return Err(err(ErrorCode::ELimit, "proposal file is larger than 2 MiB"));
        }
        let bytes = std::fs::read(path).map_err(|e| CommandError::io("read proposal file", &e))?;
        self.import_bytes(&fs_guard::display_path(path), &bytes)
    }

    /// Parse and store a document; appends one `import` audit entry with the issue counts.
    pub fn import_bytes(&mut self, source_path: &str, bytes: &[u8]) -> CmdResult<ProposalDocument> {
        let sha = crate::util::sha256_hex(bytes);
        let mut entry = AuditLog::entry(AuditAction::Import, self.now());
        entry.source_path = Some(source_path.to_string());
        entry.source_sha256 = Some(sha.clone());
        if let Some(existing) = self.inbox.by_sha(&sha).cloned() {
            entry.message = Some(format!("already imported as {}", existing.doc_id));
            self.audit.append(&entry)?;
            return Ok(existing);
        }
        let parsed = parser::decode(bytes).and_then(|text| {
            let doc_id = uuid::Uuid::new_v4().to_string();
            parser::parse(&text, &doc_id).map(|p| (doc_id, p))
        });
        let (doc_id, out) = match parsed {
            Ok(x) => x,
            Err(e) => {
                entry.result = AuditResult::Error;
                entry.error_code = Some(e.code);
                entry.message = Some(e.message.clone());
                self.audit.append(&entry)?;
                return Err(e);
            }
        };
        let doc = ProposalDocument {
            doc_id: doc_id.clone(),
            source_path: source_path.to_string(),
            source_sha256: sha,
            format: out.format,
            title: out.title,
            imported_at: self.now(),
            blocks: out.blocks,
            issues: out.issues,
        };
        let errors = doc.blocks.iter().flat_map(|b| b.issues.iter()).chain(doc.issues.iter()).filter(|i| i.severity == Severity::Error).count();
        let warns = doc.blocks.iter().flat_map(|b| b.issues.iter()).chain(doc.issues.iter()).filter(|i| i.severity == Severity::Warning).count();
        entry.message = Some(format!("doc {doc_id}: {} blocks, {errors} errors, {warns} warnings", doc.blocks.len()));
        self.audit.append(&entry)?;
        self.inbox.store_raw(&doc_id, bytes)?;
        self.inbox.docs.push(doc.clone());
        self.inbox.save()?;
        Ok(doc)
    }

    pub fn list(&self) -> Vec<ProposalDocSummary> {
        self.inbox.summaries()
    }

    pub fn doc(&self, doc_id: &str) -> CmdResult<ProposalDocument> {
        self.inbox.get(doc_id).cloned()
    }

    pub fn preview(&self, block_ref: &str, ctx: &ApplyCtx) -> CmdResult<ApplyPreview> {
        let (_, block) = self.inbox.block(block_ref)?;
        if block.format == ProposalFormat::SkillCurator {
            let allowed = block.status == BlockStatus::Pending;
            return Ok(ApplyPreview {
                block_ref: block.block_ref.clone(),
                target_path: None,
                action: ApplyAction::None,
                allowed,
                deny_reasons: if allowed { Vec::new() } else { vec![err(ErrorCode::EInvalidState, "block is not pending")] },
                match_count: None,
                hash_before: None,
                hunks: Vec::new(),
                warnings: vec!["Chỉ tham khảo: approve = ghi nhận (acknowledge), không ghi file".to_string()],
            });
        }
        let mut p = apply::preview(block, ctx);
        if !matches!(block.status, BlockStatus::Pending | BlockStatus::Failed | BlockStatus::Undone) {
            p.allowed = false;
            p.deny_reasons.insert(0, err(ErrorCode::EInvalidState, format!("block status is {:?}", block.status)));
        }
        Ok(p)
    }

    fn base_entry(&self, action: AuditAction, doc: &ProposalDocument, block_ref: &str) -> AuditEntry {
        let mut e = AuditLog::entry(action, self.now());
        e.block_ref = Some(block_ref.to_string());
        e.source_path = Some(doc.source_path.clone());
        e.source_sha256 = Some(doc.source_sha256.clone());
        e
    }

    /// Approve: curator blocks are acknowledged (no write); learning blocks are applied.
    pub fn approve(&mut self, block_ref: &str, expected_hash_before: Option<&str>, ctx: &ApplyCtx) -> CmdResult<ApplyResult> {
        let (doc, block) = self.inbox.block(block_ref)?;
        let (doc, block) = (doc.clone(), block.clone());
        if block.format == ProposalFormat::SkillCurator {
            if block.status != BlockStatus::Pending {
                return Err(err(ErrorCode::EInvalidState, format!("block status is {:?}", block.status)));
            }
            let e = self.base_entry(AuditAction::Acknowledge, &doc, block_ref);
            self.audit.append(&e)?;
            self.inbox.set_status(block_ref, BlockStatus::Acknowledged)?;
            return Ok(ApplyResult { audit_id: e.id, block_ref: block_ref.to_string(), status: BlockStatus::Acknowledged, target_path: None, backup_path: None, hash_before: None, hash_after: None });
        }
        if !matches!(block.status, BlockStatus::Pending | BlockStatus::Failed | BlockStatus::Undone) {
            return Err(err(ErrorCode::EInvalidState, format!("block status is {:?}", block.status)));
        }
        // 1. Re-run every preview check.
        let outcome = apply::plan(&block, ctx);
        let plan: Plan = match outcome.plan {
            Ok(p) => p,
            Err(reasons) => {
                let first = reasons.into_iter().next().unwrap_or_else(|| err(ErrorCode::EInvalidState, "apply refused"));
                let mut e = self.base_entry(AuditAction::ApplyFailed, &doc, block_ref);
                e.target_path = outcome.target.as_ref().map(|t| fs_guard::display_path(t));
                e.hash_before = outcome.hash_before.clone();
                e.result = AuditResult::Error;
                e.error_code = Some(first.code);
                e.message = Some(first.message.clone());
                self.audit.append(&e)?;
                return Err(first);
            }
        };
        let target_disp = fs_guard::display_path(&plan.target);
        // 2. Stale check.
        match (expected_hash_before, &plan.hash_before) {
            (None, None) => {}
            (Some(x), Some(h)) if x.eq_ignore_ascii_case(h) => {}
            (None, Some(_)) => return Err(err(ErrorCode::EStale, "expectedHashBefore is required for an existing target; preview again")),
            _ => return Err(err(ErrorCode::EStale, "target changed since the preview; preview again")),
        }
        // 3. Intent (abort before any write if the audit log cannot be written).
        // The intent also records the expected hashAfter, so the change stays undoable from
        // intent + backup if the final `apply` entry cannot be written (review F4).
        let mut intent = self.base_entry(AuditAction::ApplyIntent, &doc, block_ref);
        intent.target_path = Some(target_disp.clone());
        intent.hash_before = plan.hash_before.clone();
        intent.hash_after = Some(crate::util::sha256_hex(&plan.after));
        intent.message = Some(format!("{:?}", plan.action));
        self.audit.append(&intent)?;
        // 4 + 5. Backup, then atomic write.
        match apply::write_plan(&plan, &self.stamp()) {
            Ok((backup, hash_after)) => {
                // The file is changed: record the status first so the block is never left Pending.
                self.inbox.set_status(block_ref, BlockStatus::Applied)?;
                let mut e = self.base_entry(AuditAction::Apply, &doc, block_ref);
                e.target_path = Some(target_disp.clone());
                e.hash_before = plan.hash_before.clone();
                e.hash_after = Some(hash_after.clone());
                e.backup_path = backup.as_ref().map(|b| fs_guard::display_path(b));
                e.message = Some(format!("{:?}", plan.action));
                let audit_id = match self.append_with_retry(&e) {
                    Ok(()) => e.id.clone(),
                    Err(x) => {
                        // Success with a warning: the write stands, the intent entry (with the
                        // expected hashAfter) is the undo handle.
                        eprintln!("warning: apply of {block_ref} succeeded but its audit entry could not be written ({}); undo via intent {}", x.message, intent.id);
                        intent.id.clone()
                    }
                };
                Ok(ApplyResult {
                    audit_id,
                    block_ref: block_ref.to_string(),
                    status: BlockStatus::Applied,
                    target_path: Some(target_disp),
                    backup_path: e.backup_path.clone(),
                    hash_before: plan.hash_before,
                    hash_after: Some(hash_after),
                })
            }
            Err(x) => {
                let mut e = self.base_entry(AuditAction::ApplyFailed, &doc, block_ref);
                e.target_path = Some(target_disp);
                e.hash_before = plan.hash_before.clone();
                e.result = AuditResult::Error;
                e.error_code = Some(x.code);
                e.message = Some(x.message.clone());
                let _ = self.audit.append(&e);
                let _ = self.inbox.set_status(block_ref, BlockStatus::Failed);
                Err(x)
            }
        }
    }

    /// Reject: inbox status + audit only. The target file is never opened.
    pub fn reject(&mut self, block_ref: &str, reason: Option<&str>) -> CmdResult<DecisionResult> {
        let (doc, block) = self.inbox.block(block_ref)?;
        let (doc, block) = (doc.clone(), block.clone());
        if !matches!(block.status, BlockStatus::Pending | BlockStatus::Invalid | BlockStatus::Failed) {
            return Err(err(ErrorCode::EInvalidState, format!("block status is {:?}", block.status)));
        }
        let mut e = self.base_entry(AuditAction::Reject, &doc, block_ref);
        e.reason = reason.map(|r| r.chars().take(2000).collect());
        self.audit.append(&e)?;
        self.inbox.set_status(block_ref, BlockStatus::Rejected)?;
        Ok(DecisionResult { audit_id: e.id, block_ref: block_ref.to_string(), status: BlockStatus::Rejected })
    }

    /// Undo an `apply` entry: restore the recorded backup (after backing up the current file), or
    /// rename a created file to `FILE.undone.TS`. Never deletes.
    /// Append; on failure retry once (transient sharing violations on Windows).
    fn append_with_retry(&self, e: &AuditEntry) -> CmdResult<()> {
        self.audit.append(e).or_else(|_| self.audit.append(e))
    }

    /// Undo an `apply` entry, or an `apply_intent` entry whose `apply` entry was never written
    /// (audit failure after a successful write; the backup is then located by its hashBefore).
    pub fn undo(&mut self, audit_id: &str, ctx: &ApplyCtx) -> CmdResult<ApplyResult> {
        let all = self.audit.read_all()?;
        let idx = all.iter().position(|e| e.id == audit_id).ok_or_else(|| err(ErrorCode::ENotFound, "audit entry not found").with_detail(audit_id.to_string()))?;
        let entry = all[idx].clone();
        if entry.result != AuditResult::Ok || !matches!(entry.action, AuditAction::Apply | AuditAction::ApplyIntent) {
            return Err(err(ErrorCode::EInvalidState, "only successful 'apply' entries can be undone"));
        }
        let block_ref = entry.block_ref.clone().ok_or_else(|| err(ErrorCode::EInvalidState, "audit entry has no blockRef"))?;
        if entry.action == AuditAction::ApplyIntent {
            // Only an intent whose outcome was never recorded: any later apply/apply_failed/undo
            // or a newer intent for the same block means this intent is not the live change.
            let superseded = all[idx + 1..].iter().any(|e| {
                e.block_ref.as_deref() == Some(block_ref.as_str())
                    && matches!(e.action, AuditAction::Apply | AuditAction::ApplyFailed | AuditAction::ApplyIntent | AuditAction::Undo)
            });
            if superseded {
                return Err(err(ErrorCode::EInvalidState, "this apply_intent is superseded; undo its 'apply' entry instead"));
            }
            if entry.hash_after.is_none() {
                return Err(err(ErrorCode::EInvalidState, "apply_intent has no expected hashAfter; cannot undo"));
            }
        }
        let (doc, block) = self.inbox.block(&block_ref)?;
        let doc = doc.clone();
        if block.status != BlockStatus::Applied {
            return Err(err(ErrorCode::EInvalidState, format!("block status is {:?}", block.status)));
        }
        let target_s = entry.target_path.clone().ok_or_else(|| err(ErrorCode::EInvalidState, "audit entry has no targetPath"))?;
        let target = fs_guard::guard_write_existing_in(Path::new(&target_s), &ctx.write_roots(), Some(&ctx.agent_home.join("skills")))?;
        let current = std::fs::read(&target).map_err(|e| CommandError::io("read target", &e))?;
        let current_hash = crate::util::sha256_hex(&current);
        if Some(&current_hash) != entry.hash_after.as_ref() {
            return Err(err(ErrorCode::EStale, "target changed after the apply; undo refused"));
        }
        let ts = self.stamp();
        let mut e = self.base_entry(AuditAction::Undo, &doc, &block_ref);
        e.target_path = Some(fs_guard::display_path(&target));
        e.hash_before = Some(current_hash.clone());
        e.reason = Some(format!("undo of {audit_id}"));
        // Backup to restore: the recorded one, or (intent-only) the sibling `<file>.bak.*` whose
        // content matches hashBefore. No hashBefore = the apply created the file.
        let backup_src: Option<PathBuf> = match (&entry.backup_path, &entry.hash_before) {
            (Some(b), _) => Some(PathBuf::from(b)),
            (None, Some(h)) if entry.action == AuditAction::ApplyIntent => Some(find_backup_by_hash(&target, h)?),
            _ => None,
        };
        let result = match &backup_src {
            Some(backup_path) => {
                let restored = std::fs::read(&backup_path).map_err(|x| CommandError::io("read recorded backup", &x))?;
                if entry.hash_before.as_deref() != Some(crate::util::sha256_hex(&restored).as_str()) {
                    return Err(err(ErrorCode::EStale, "recorded backup does not match hashBefore"));
                }
                let new_backup = fs_guard::backup_copy(&target, "bak", &ts)?;
                fs_guard::atomic_write(&target, &restored)?;
                let after = std::fs::read(&target).map_err(|x| CommandError::io("re-read target", &x))?;
                (Some(new_backup), Some(crate::util::sha256_hex(&after)))
            }
            None => {
                // No-replace rename: never overwrites a file that appears at the chosen name (F8).
                let dest = fs_guard::rename_to_free_sibling(&target, "undone", &ts)?;
                (Some(dest), None)
            }
        };
        e.backup_path = result.0.as_ref().map(|p| fs_guard::display_path(p));
        e.hash_after = result.1.clone();
        // The file is restored: record the status first, then the audit entry (warning on failure).
        self.inbox.set_status(&block_ref, BlockStatus::Undone)?;
        if let Err(x) = self.append_with_retry(&e) {
            eprintln!("warning: undo of {audit_id} succeeded but its audit entry could not be written ({})", x.message);
        }
        Ok(ApplyResult {
            audit_id: e.id,
            block_ref,
            status: BlockStatus::Undone,
            target_path: e.target_path,
            backup_path: e.backup_path,
            hash_before: Some(current_hash),
            hash_after: result.1,
        })
    }
}

/// Newest regular-file sibling `<file>.bak.*` whose sha256 equals `hash` (symlinks skipped).
fn find_backup_by_hash(target: &Path, hash: &str) -> CmdResult<PathBuf> {
    let name = target.file_name().ok_or_else(|| err(ErrorCode::EIo, "target has no file name"))?.to_string_lossy().to_string();
    let dir = target.parent().ok_or_else(|| err(ErrorCode::EIo, "target has no parent directory"))?;
    let prefix = format!("{name}.bak.");
    let mut cands: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| CommandError::io("list backups", &e))?
        .filter_map(|d| d.ok())
        .filter(|d| d.file_name().to_string_lossy().starts_with(&prefix))
        .filter(|d| d.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|d| d.path())
        .collect();
    cands.sort();
    for c in cands.into_iter().rev() {
        if let Ok(bytes) = std::fs::read(&c) {
            if crate::util::sha256_hex(&bytes).eq_ignore_ascii_case(hash) {
                return Ok(c);
            }
        }
    }
    Err(err(ErrorCode::ENotFound, "no backup matching hashBefore was found next to the target").with_detail(fs_guard::display_path(target)))
}
