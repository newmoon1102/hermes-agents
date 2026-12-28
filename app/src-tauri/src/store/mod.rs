//! Stores under AGENT_HOME (contract section 1): files for what people edit by hand, SQLite (`db`) for chats and schedules. Nothing here deletes or truncates user data:
//! an overwrite is `backup_copy` then `atomic_write`; a corrupt file is reported (`EParse`) and left untouched.

pub mod db;
pub mod memory;
pub mod notes;
pub mod tidy;
pub mod schedules;
pub mod sessions;
pub mod skill_export;
pub mod skill_import;
pub mod skills;
pub mod usage;

use crate::error::{err, CmdResult};
use crate::fs_guard::{atomic_write, backup_copy};
use crate::model::{CommandError, ErrorCode};
use crate::util::Clock;
use std::path::Path;

/// `yyyymmddThhmmss` in local time (backup suffixes and run file names).
pub fn ts_tag(clock: &Clock) -> String {
    (clock)().format("%Y%m%dT%H%M%S").to_string()
}

/// File text, or `None` when the file does not exist.
pub fn read_text_opt(path: &Path) -> CmdResult<Option<String>> {
    match std::fs::read(path) {
        Ok(b) => String::from_utf8(b)
            .map(Some)
            .map_err(|_| err(ErrorCode::EParse, format!("{} is not valid UTF-8", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CommandError::io("read file", &e)),
    }
}

pub fn ensure_dir(dir: &Path) -> CmdResult<()> {
    std::fs::create_dir_all(dir).map_err(|e| CommandError::io("create directory", &e))
}

/// Create the parent directory, back up an existing target (`<file>.bak.<ts>`) when `backup`, then write atomically.
pub fn write_file(path: &Path, bytes: &[u8], backup: bool, clock: &Clock) -> CmdResult<()> {
    if let Some(dir) = path.parent() {
        ensure_dir(dir)?;
    }
    if backup && path.exists() {
        backup_copy(path, "bak", &ts_tag(clock))?;
    }
    atomic_write(path, bytes)
}

/// `^[0-9a-f-]{36}$` (session ids and schedule ids).
pub fn valid_uuid_like(id: &str) -> bool {
    id.len() == 36 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}
