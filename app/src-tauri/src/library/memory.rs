//! Memory file names and caps used by the proposal apply engine (entries separated by `§`).

pub const MEMORY_LIMIT: u32 = crate::store::memory::MEMORY_CAP as u32;
pub const USER_LIMIT: u32 = crate::store::memory::USER_CAP as u32;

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
