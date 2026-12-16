//! `hermes_file_read`: guarded text reads under HERMES_HOME (T2 §3.2 notes).

use crate::error::{err, CmdResult};
use crate::fs_guard;
use crate::model::*;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
const ALLOWED_EXT: [&str; 6] = ["md", "yaml", "yml", "json", "txt", "log"];

pub fn read_text(home: &Path, rel_path: &str, write_roots: &[PathBuf]) -> CmdResult<TextFile> {
    fs_guard::check_raw(rel_path)?;
    let rel = Path::new(rel_path);
    if rel.is_absolute() || rel_path.starts_with('/') || rel_path.starts_with('\\') {
        return Err(err(ErrorCode::EPathDenied, "relPath must be relative to HERMES_HOME"));
    }
    let lower = rel_path.replace('\\', "/").to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or("").to_string();
    if name == ".env" || name == "auth.json" || name.ends_with(".db") || name.contains(".db-") {
        return Err(err(ErrorCode::EPathDenied, format!("'{name}' is never readable")));
    }
    let ext = Path::new(&name).extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    if !ALLOWED_EXT.contains(&ext.as_str()) {
        return Err(err(ErrorCode::EPathDenied, "file type is not readable (allowed: .md .yaml .yml .json .txt .log)"));
    }
    let candidate = home.join(rel);
    let canon = fs_guard::guard_read(&candidate, &[home.to_path_buf()])?;
    let meta = std::fs::metadata(&canon).map_err(|e| CommandError::io("stat file", &e))?;
    if !meta.is_file() {
        return Err(err(ErrorCode::ENotFound, "not a regular file"));
    }
    let size = meta.len();
    let mut truncated = false;
    let bytes = if size > MAX_READ_BYTES {
        if !lower.starts_with("logs/") {
            return Err(err(ErrorCode::ELimit, "file is larger than 2 MiB"));
        }
        truncated = true;
        let mut f = std::fs::File::open(&canon).map_err(|e| CommandError::io("open file", &e))?;
        f.seek(SeekFrom::Start(size - MAX_READ_BYTES)).map_err(|e| CommandError::io("seek file", &e))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).map_err(|e| CommandError::io("read file", &e))?;
        buf
    } else {
        std::fs::read(&canon).map_err(|e| CommandError::io("read file", &e))?
    };
    let writable = fs_guard::guard_write_existing(&candidate, write_roots).is_ok();
    let first = lower.split('/').next().unwrap_or("");
    let read_only = !writable || first == "pending" || lower.starts_with("skills/.hub/");
    Ok(TextFile {
        path: fs_guard::display_path(&canon),
        rel_path: rel_path.replace('\\', "/"),
        content: String::from_utf8_lossy(&bytes).to_string(),
        size_bytes: size,
        sha256: crate::util::sha256_hex(&bytes),
        modified_at: crate::util::mtime_rfc3339(&meta),
        read_only,
        truncated,
    })
}
