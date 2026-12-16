//! Append-only JSONL audit log (T2 §5.7 step 5). Never contains secrets.

use crate::error::{err, CmdResult};
use crate::model::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct AuditLog {
    path: PathBuf,
    lock: Mutex<()>,
    /// Fault injection for tests: number of appends that may still succeed (`None` = unlimited).
    fail_after: Mutex<Option<usize>>,
}

impl AuditLog {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        AuditLog { path: path.into(), lock: Mutex::new(()), fail_after: Mutex::new(None) }
    }

    /// Test hook: let the next `n` appends succeed and fail every later one with `E_AUDIT`
    /// (`None` restores normal behaviour). Never called by the app itself.
    #[doc(hidden)]
    pub fn set_fail_after(&self, n: Option<usize>) {
        *self.fail_after.lock().unwrap_or_else(|p| p.into_inner()) = n;
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A blank entry with id, timestamp and actor filled in.
    pub fn entry(action: AuditAction, ts: String) -> AuditEntry {
        AuditEntry {
            id: uuid::Uuid::new_v4().to_string(),
            ts,
            actor: crate::util::actor(),
            action,
            block_ref: None,
            source_path: None,
            source_sha256: None,
            target_path: None,
            hash_before: None,
            hash_after: None,
            backup_path: None,
            reason: None,
            result: AuditResult::Ok,
            error_code: None,
            message: None,
        }
    }

    /// Append one line (`OpenOptions::append` + `sync_data`). Any failure is `E_AUDIT`.
    pub fn append(&self, entry: &AuditEntry) -> CmdResult<()> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        {
            let mut budget = self.fail_after.lock().unwrap_or_else(|p| p.into_inner());
            match budget.as_mut() {
                Some(0) => return Err(err(ErrorCode::EAudit, "write audit log: injected failure")),
                Some(n) => *n -= 1,
                None => {}
            }
        }
        let mut line = serde_json::to_string(entry).map_err(|e| err(ErrorCode::EAudit, e.to_string()))?;
        line.push('\n');
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| err(ErrorCode::EAudit, format!("create audit dir: {e}")))?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| err(ErrorCode::EAudit, format!("open audit log: {e}")))?;
        f.write_all(line.as_bytes()).map_err(|e| err(ErrorCode::EAudit, format!("write audit log: {e}")))?;
        f.sync_data().map_err(|e| err(ErrorCode::EAudit, format!("sync audit log: {e}")))?;
        Ok(())
    }

    /// All entries in file order. Unparseable lines are skipped.
    pub fn read_all(&self) -> CmdResult<Vec<AuditEntry>> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let text = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(err(ErrorCode::EAudit, format!("read audit log: {e}"))),
        };
        Ok(text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect())
    }

    pub fn find(&self, id: &str) -> CmdResult<Option<AuditEntry>> {
        Ok(self.read_all()?.into_iter().find(|e| e.id == id))
    }

    /// Newest first. `before_id` pages to entries older than that id.
    pub fn list(&self, limit: u32, before_id: Option<&str>) -> CmdResult<AuditPage> {
        let all = self.read_all()?;
        let total = all.len() as u32;
        let mut newest_first: Vec<AuditEntry> = all.into_iter().rev().collect();
        if let Some(b) = before_id {
            match newest_first.iter().position(|e| e.id == b) {
                Some(i) => newest_first = newest_first.split_off(i + 1),
                None => return Err(err(ErrorCode::ENotFound, "audit id not found").with_detail(b.to_string())),
            }
        }
        let limit = if limit == 0 { 100 } else { limit.min(1000) } as usize;
        newest_first.truncate(limit);
        Ok(AuditPage { items: newest_first, total, path: crate::fs_guard::display_path(&self.path) })
    }
}
