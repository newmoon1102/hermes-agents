//! Disk readers under HERMES_HOME (T1 §3): skills, memory, cron, and guarded file reads.

pub mod cron;
pub mod files;
pub mod memory;
pub mod skills;

use std::path::Path;

/// Relative path with forward slashes for display.
pub fn rel_string(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"))
}
