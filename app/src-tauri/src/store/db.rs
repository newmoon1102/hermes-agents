//! The agent's SQLite file, `<agent home>/hermes.db`: how it is opened and the tables in it. Chats, schedules and tasks
//! share it; the audit log has its own file (`audit.rs`). Nothing in the app deletes data from it.

use crate::error::{err, CmdResult};
use crate::model::{CommandError, ErrorCode};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::path::Path;

pub const DB_FILE: &str = "hermes.db";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    model TEXT NOT NULL,
    cli_session_id TEXT,
    todos TEXT NOT NULL DEFAULT '[]',
    title_custom INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS messages (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    idx INTEGER NOT NULL,
    content TEXT NOT NULL,
    hash TEXT NOT NULL,
    live INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (session_id, idx)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS schedules (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    data TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS schedule_runs (
    schedule_id TEXT NOT NULL,
    file TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (schedule_id, file)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS imported_files (
    name TEXT PRIMARY KEY,
    sha256 TEXT NOT NULL,
    imported_at TEXT NOT NULL
);
";

pub fn db_err(what: &str, e: rusqlite::Error) -> CommandError {
    err(ErrorCode::EIo, format!("{what}: {e}"))
}

/// Open (creating if needed) with the pragmas every connection needs. WAL with FULL sync: a finished write
/// survives a crash or a power cut. A file that is not a database is an error; it is never reset.
pub fn open(path: &Path) -> CmdResult<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| CommandError::io("create the data folder", &e))?;
    }
    let conn = Connection::open(path).map_err(|e| db_err("open the database", e))?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| db_err("open the database", e))?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;").map_err(|e| db_err("set up the database", e))?;
    conn.execute_batch(SCHEMA).map_err(|e| db_err("set up the database", e))?;
    Ok(conn)
}

pub fn already_imported(conn: &Connection, name: &str) -> CmdResult<bool> {
    let n: Option<String> = conn.query_row("SELECT name FROM imported_files WHERE name = ?1", [name], |r| r.get(0)).optional().map_err(|e| db_err("read import log", e))?;
    Ok(n.is_some())
}

pub fn mark_imported(tx: &Transaction<'_>, name: &str, sha256: &str, now: &str) -> CmdResult<()> {
    tx.execute("INSERT OR IGNORE INTO imported_files (name, sha256, imported_at) VALUES (?1, ?2, ?3)", params![name, sha256, now]).map_err(|e| db_err("write import log", e))?;
    Ok(())
}
