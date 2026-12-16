//! Memory files: `memories/MEMORY.md` (2,200 chars) and `memories/USER.md` (1,375 chars), entries
//! separated by `§` (T1 §3).

use crate::model::*;
use std::path::Path;

pub const MEMORY_LIMIT: u32 = 2200;
pub const USER_LIMIT: u32 = 1375;

/// Char limit for a memory file name, if it is one.
pub fn char_limit(file_name: &str) -> Option<u32> {
    match file_name.to_ascii_uppercase().as_str() {
        "MEMORY.MD" => Some(MEMORY_LIMIT),
        "USER.MD" => Some(USER_LIMIT),
        _ => None,
    }
}

pub fn split_entries(content: &str) -> Vec<String> {
    content.split('§').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect()
}

pub fn read(home: &Path) -> MemoryView {
    let mut warnings = Vec::new();
    let mut files = Vec::new();
    for (name, limit) in [("MEMORY.md", MEMORY_LIMIT), ("USER.md", USER_LIMIT)] {
        let path = home.join("memories").join(name);
        let (exists, content) = match std::fs::read(&path) {
            Ok(b) => (true, String::from_utf8_lossy(&b).to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, String::new()),
            Err(e) => {
                warnings.push(format!("{}: {e}", path.display()));
                (false, String::new())
            }
        };
        let char_count = content.chars().count() as u32;
        if char_count > limit {
            warnings.push(format!("{name} vượt giới hạn {limit} ký tự ({char_count})"));
        }
        files.push(MemoryFile {
            name: name.to_string(),
            path: crate::fs_guard::display_path(&path),
            exists,
            entries: split_entries(&content),
            content,
            char_count,
            char_limit: limit,
        });
    }
    MemoryView { files, warnings }
}
