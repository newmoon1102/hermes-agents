//! Small shared helpers: clock, hashing, timestamps.

use chrono::{DateTime, Local};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Injectable clock (tests pass a fixed time).
pub type Clock = Arc<dyn Fn() -> DateTime<Local> + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(Local::now)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest.as_slice())
}

pub fn rfc3339(t: &DateTime<Local>) -> String {
    t.to_rfc3339()
}

pub fn now_rfc3339() -> String {
    Local::now().to_rfc3339()
}

/// RFC 3339 string for a file's modification time.
pub fn mtime_rfc3339(meta: &std::fs::Metadata) -> Option<String> {
    meta.modified().ok().map(|t| DateTime::<Local>::from(t).to_rfc3339())
}

/// OS user for the audit actor field.
pub fn actor() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".to_string());
    format!("{user}@hermes-companion")
}
