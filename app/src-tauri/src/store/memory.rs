//! `memories/MEMORY.md` and `memories/USER.md`: `§`-separated entries with character caps.

use super::{read_text_opt, write_file};
use crate::agent::MemoryStore;
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::util::Clock;
use std::path::PathBuf;
use std::sync::Mutex;

pub const MEMORY_CAP: usize = 8000;
pub const USER_CAP: usize = 4000;

pub struct FileMemoryStore {
    dir: PathBuf,
    clock: Clock,
    lock: Mutex<()>,
}

/// "memory"/"user" (tool targets) or "MEMORY"/"USER" (UI names) -> (canonical name, cap).
fn resolve(target: &str) -> CmdResult<(&'static str, usize)> {
    match target {
        "memory" | "MEMORY" => Ok(("MEMORY", MEMORY_CAP)),
        "user" | "USER" => Ok(("USER", USER_CAP)),
        _ => Err(err(ErrorCode::EParse, "memory name must be MEMORY or USER")),
    }
}

impl FileMemoryStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        FileMemoryStore { dir: agent_home.into().join("memories"), clock, lock: Mutex::new(()) }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.md"))
    }

    /// Both documents (MEMORY, USER) for the UI.
    pub fn docs(&self) -> CmdResult<Vec<MemoryDoc>> {
        ["MEMORY", "USER"].iter().map(|n| self.doc(n)).collect()
    }

    pub fn doc(&self, target: &str) -> CmdResult<MemoryDoc> {
        let (name, cap) = resolve(target)?;
        let text = read_text_opt(&self.path(name))?;
        let exists = text.is_some();
        let content = text.unwrap_or_default();
        Ok(MemoryDoc { name: name.to_string(), char_count: content.chars().count() as u32, char_limit: cap as u32, exists, content })
    }

    /// Replace the whole document (user edit): cap -> `ELimit`; existing file is backed up first.
    pub fn save(&self, target: &str, content: &str) -> CmdResult<MemoryDoc> {
        let (name, cap) = resolve(target)?;
        let n = content.chars().count();
        if n > cap {
            return Err(err(ErrorCode::ELimit, format!("{name} would be {n} characters; the limit is {cap}")));
        }
        {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            write_file(&self.path(name), content.as_bytes(), true, &self.clock)?;
        }
        self.doc(name)
    }
}

impl MemoryStore for FileMemoryStore {
    fn read(&self, target: &str) -> CmdResult<String> {
        let (name, _) = resolve(target)?;
        Ok(read_text_opt(&self.path(name))?.unwrap_or_default())
    }

    fn add(&self, target: &str, text: &str) -> CmdResult<String> {
        let (name, cap) = resolve(target)?;
        let text = text.trim();
        if text.is_empty() {
            return Err(err(ErrorCode::EParse, "memory entry is empty"));
        }
        if text.contains('§') {
            return Err(err(ErrorCode::EParse, "memory entry must not contain '§'"));
        }
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let path = self.path(name);
        let cur = read_text_opt(&path)?.unwrap_or_default();
        let next = if cur.trim().is_empty() { text.to_string() } else { format!("{}\n§\n{}", cur.trim_end(), text) };
        let n = next.chars().count();
        if n > cap {
            return Err(err(ErrorCode::ELimit, format!("{} memory would exceed {cap} characters", name.to_lowercase())));
        }
        // Append-only change: atomic write, no backup copy per entry.
        write_file(&path, next.as_bytes(), false, &self.clock)?;
        Ok(format!("Saved to {} memory ({n} of {cap} characters used).", name.to_lowercase()))
    }
}
