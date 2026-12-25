//! Append-only audit log (T2 §5.7 step 5). Never contains secrets.
//!
//! Source of truth: SQLite, `audit.db` next to `audit.jsonl` (outside the agent home, so the agent's tools never
//! reach it). Table `audit` has triggers that refuse UPDATE and DELETE, so the app itself cannot change or remove an
//! entry. Every entry is also appended to `audit.jsonl` (the plain-text copy a person can read or archive).
//! An append succeeds only when both writes did; the database is written first. Entries found in `audit.jsonl`
//! that are not in the database (written by an older version) are imported when the log is opened.

use crate::error::{err, CmdResult};
use crate::model::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    ts TEXT NOT NULL,
    action TEXT NOT NULL,
    entry TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS audit_action ON audit (action, seq);
CREATE TABLE IF NOT EXISTS audit_meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
CREATE TRIGGER IF NOT EXISTS audit_no_update BEFORE UPDATE ON audit BEGIN SELECT RAISE(ABORT, 'the audit log is append-only'); END;
CREATE TRIGGER IF NOT EXISTS audit_no_delete BEFORE DELETE ON audit BEGIN SELECT RAISE(ABORT, 'the audit log is append-only'); END;
";

fn db_err(what: &str, e: rusqlite::Error) -> CommandError {
    err(ErrorCode::EAudit, format!("{what}: {e}"))
}

pub struct AuditLog {
    path: PathBuf,
    db: Mutex<Option<Connection>>,
    /// Fault injection for tests: number of appends that may still succeed (`None` = unlimited).
    fail_after: Mutex<Option<usize>>,
}

/// Bring in complete lines of `audit.jsonl` after the last imported byte. A line already in the table is ignored
/// (the log also writes there itself), a line that is not an entry is skipped, a half-written last line waits.
fn import_jsonl(conn: &mut Connection, path: &Path) -> CmdResult<()> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(err(ErrorCode::EAudit, format!("read audit log: {e}"))),
    };
    let done: i64 = conn.query_row("SELECT value FROM audit_meta WHERE key = 'jsonl_offset'", [], |r| r.get(0)).optional().map_err(|e| db_err("read audit log", e))?.unwrap_or(0);
    let from = if (done as usize) <= bytes.len() { done as usize } else { 0 }; // the file was replaced by a shorter one: start over
    let end = bytes[from..].iter().rposition(|b| *b == b'\n').map(|i| from + i + 1).unwrap_or(from);
    let tx = conn.transaction().map_err(|e| db_err("import audit log", e))?;
    for line in String::from_utf8_lossy(&bytes[from..end]).lines() {
        let Ok(e) = serde_json::from_str::<AuditEntry>(line) else { continue };
        tx.execute("INSERT OR IGNORE INTO audit (id, ts, action, entry) VALUES (?1, ?2, ?3, ?4)", params![e.id, e.ts, action_name(&e.action), line]).map_err(|e| db_err("import audit log", e))?;
    }
    tx.execute("INSERT INTO audit_meta (key, value) VALUES ('jsonl_offset', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [end as i64]).map_err(|e| db_err("import audit log", e))?;
    tx.commit().map_err(|e| db_err("import audit log", e))
}

fn action_name(a: &AuditAction) -> String {
    serde_json::to_value(a).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

impl AuditLog {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        AuditLog { path: path.into(), db: Mutex::new(None), fail_after: Mutex::new(None) }
    }

    /// The audit database next to the text copy (`audit.jsonl` -> `audit.db`).
    pub fn db_path(&self) -> PathBuf {
        self.path.with_extension("db")
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> CmdResult<T>) -> CmdResult<T> {
        let mut g = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if g.is_none() {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| err(ErrorCode::EAudit, format!("create audit dir: {e}")))?;
            }
            let mut conn = Connection::open(self.db_path()).map_err(|e| db_err("open audit log", e))?;
            conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| db_err("open audit log", e))?;
            conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;").map_err(|e| db_err("set up audit log", e))?;
            conn.execute_batch(SCHEMA).map_err(|e| db_err("set up audit log", e))?;
            import_jsonl(&mut conn, &self.path)?;
            *g = Some(conn);
        }
        f(g.as_mut().expect("opened above"))
    }

    /// Test hook: let the next `n` appends succeed and fail every later one with `E_AUDIT`
    /// (`None` restores normal behaviour). Never called by the app itself.
    #[doc(hidden)]
    pub fn set_fail_after(&self, n: Option<usize>) {
        *self.fail_after.lock().unwrap_or_else(|p| p.into_inner()) = n;
    }

    /// The plain-text copy (`audit.jsonl`).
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

    /// Append one entry: into the database (which refuses to change it later), then as one line of the text copy
    /// (`OpenOptions::append` + `sync_data`). Any failure is `E_AUDIT`.
    pub fn append(&self, entry: &AuditEntry) -> CmdResult<()> {
        {
            let mut budget = self.fail_after.lock().unwrap_or_else(|p| p.into_inner());
            match budget.as_mut() {
                Some(0) => return Err(err(ErrorCode::EAudit, "write audit log: injected failure")),
                Some(n) => *n -= 1,
                None => {}
            }
        }
        let mut line = serde_json::to_string(entry).map_err(|e| err(ErrorCode::EAudit, e.to_string()))?;
        // One lock for both writes, so the text copy keeps the order of the table.
        self.with(|conn| {
            conn.execute("INSERT INTO audit (id, ts, action, entry) VALUES (?1, ?2, ?3, ?4)", params![entry.id, entry.ts, action_name(&entry.action), line]).map_err(|e| db_err("write audit log", e))?;
            line.push('\n');
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .map_err(|e| err(ErrorCode::EAudit, format!("open audit log: {e}")))?;
            f.write_all(line.as_bytes()).map_err(|e| err(ErrorCode::EAudit, format!("write audit log: {e}")))?;
            f.sync_data().map_err(|e| err(ErrorCode::EAudit, format!("sync audit log: {e}")))?;
            Ok(())
        })
    }

    fn parse_rows(rows: Vec<String>) -> Vec<AuditEntry> {
        rows.iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// All entries in the order they were written. Unparseable rows are skipped.
    pub fn read_all(&self) -> CmdResult<Vec<AuditEntry>> {
        self.with(|conn| {
            let mut q = conn.prepare("SELECT entry FROM audit ORDER BY seq").map_err(|e| db_err("read audit log", e))?;
            let rows = q.query_map([], |r| r.get::<_, String>(0)).map_err(|e| db_err("read audit log", e))?;
            Ok(Self::parse_rows(rows.collect::<Result<_, _>>().map_err(|e| db_err("read audit log", e))?))
        })
    }

    pub fn find(&self, id: &str) -> CmdResult<Option<AuditEntry>> {
        self.with(|conn| {
            let row: Option<String> = conn.query_row("SELECT entry FROM audit WHERE id = ?1", [id], |r| r.get(0)).optional().map_err(|e| db_err("read audit log", e))?;
            Ok(row.and_then(|l| serde_json::from_str(&l).ok()))
        })
    }

    /// Newest first. `before_id` pages to entries older than that id. Only the requested page is read.
    pub fn list(&self, limit: u32, before_id: Option<&str>) -> CmdResult<AuditPage> {
        let limit = if limit == 0 { 100 } else { limit.min(1000) } as i64;
        self.with(|conn| {
            let total: i64 = conn.query_row("SELECT COUNT(*) FROM audit", [], |r| r.get(0)).map_err(|e| db_err("read audit log", e))?;
            let before: i64 = match before_id {
                Some(b) => conn
                    .query_row("SELECT seq FROM audit WHERE id = ?1", [b], |r| r.get(0))
                    .optional()
                    .map_err(|e| db_err("read audit log", e))?
                    .ok_or_else(|| err(ErrorCode::ENotFound, "audit id not found").with_detail(b.to_string()))?,
                None => i64::MAX,
            };
            let mut q = conn.prepare("SELECT entry FROM audit WHERE seq < ?1 ORDER BY seq DESC LIMIT ?2").map_err(|e| db_err("read audit log", e))?;
            let rows = q.query_map(params![before, limit], |r| r.get::<_, String>(0)).map_err(|e| db_err("read audit log", e))?;
            let items = Self::parse_rows(rows.collect::<Result<_, _>>().map_err(|e| db_err("read audit log", e))?);
            Ok(AuditPage { items, total: total as u32, path: crate::fs_guard::display_path(&self.path) })
        })
    }
}
