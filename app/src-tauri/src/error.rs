//! Error helpers around the contract type `CommandError` (defined in model.rs).

use crate::model::{CommandError, ErrorCode};

pub type CmdResult<T> = Result<T, CommandError>;

impl CommandError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        CommandError { code, message: message.into(), detail: None }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn io(context: &str, e: &std::io::Error) -> Self {
        let code = if e.kind() == std::io::ErrorKind::NotFound { ErrorCode::ENotFound } else { ErrorCode::EIo };
        CommandError::new(code, format!("{context}: {e}"))
    }
}

/// Shorthand constructor.
pub fn err(code: ErrorCode, message: impl Into<String>) -> CommandError {
    CommandError::new(code, message)
}

/// Replace every occurrence of `secret` in `text` with `***` (no-op for empty secrets).
pub fn redact(text: &str, secret: Option<&str>) -> String {
    match secret {
        Some(s) if !s.is_empty() => text.replace(s, "***"),
        _ => text.to_string(),
    }
}

/// Redact a `CommandError` in place (message and detail).
pub fn redact_error(mut e: CommandError, secret: Option<&str>) -> CommandError {
    e.message = redact(&e.message, secret);
    e.detail = e.detail.map(|d| redact(&d, secret));
    e
}
