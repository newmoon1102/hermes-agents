//! Secrets in the OS keychain (keyring 4.x), with read-only env-var fallback (T2 §6.3).
//! No function returns a secret to the UI; `get` is for the Rust HTTP client only.

use crate::error::{err, CmdResult};
use crate::model::*;

pub const SERVICE: &str = "hermes-companion";

pub fn account(slot: SecretSlotName) -> &'static str {
    match slot {
        SecretSlotName::ApiKey => "api-key",
        SecretSlotName::DashboardToken => "dashboard-token",
        SecretSlotName::AnthropicKey => "anthropic-key",
    }
}

pub fn env_var(slot: SecretSlotName) -> &'static str {
    match slot {
        SecretSlotName::ApiKey => "HERMES_COMPANION_API_KEY",
        SecretSlotName::DashboardToken => "HERMES_COMPANION_DASHBOARD_TOKEN",
        SecretSlotName::AnthropicKey => "HERMES_COMPANION_ANTHROPIC_KEY",
    }
}

fn keychain_error(e: impl std::fmt::Display, slot: SecretSlotName) -> CommandError {
    err(
        ErrorCode::EKeychain,
        format!("OS keychain is unavailable; set the environment variable {} instead", env_var(slot)),
    )
    .with_detail(e.to_string())
}

fn entry(slot: SecretSlotName) -> CmdResult<keyring::Entry> {
    keyring::Entry::new(SERVICE, account(slot)).map_err(|e| keychain_error(e, slot))
}

/// Keychain value: Ok(Some) present, Ok(None) absent, Err when the keychain cannot be used.
fn keychain_get(slot: SecretSlotName) -> CmdResult<Option<String>> {
    let e = entry(slot)?;
    match e.get_password() {
        Ok(v) if !v.is_empty() => Ok(Some(v)),
        Ok(_) => Ok(None),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(x) => Err(keychain_error(x, slot)),
    }
}

fn env_get(slot: SecretSlotName) -> Option<String> {
    std::env::var(env_var(slot)).ok().filter(|v| !v.trim().is_empty())
}

/// Secret value for HTTP use (keychain first, then env).
pub fn get(slot: SecretSlotName) -> Option<String> {
    match keychain_get(slot) {
        Ok(Some(v)) => Some(v),
        _ => env_get(slot),
    }
}

pub fn slot_status(slot: SecretSlotName) -> SecretSlot {
    match keychain_get(slot) {
        Ok(Some(_)) => SecretSlot { present: true, storage: SecretStorage::Keychain },
        _ => match env_get(slot) {
            Some(_) => SecretSlot { present: true, storage: SecretStorage::Env },
            None => SecretSlot { present: false, storage: SecretStorage::None },
        },
    }
}

pub fn status() -> SecretStatus {
    SecretStatus { api_key: slot_status(SecretSlotName::ApiKey), dashboard_token: slot_status(SecretSlotName::DashboardToken), anthropic_key: slot_status(SecretSlotName::AnthropicKey) }
}

pub fn set(slot: SecretSlotName, value: &str) -> CmdResult<()> {
    let v = value.trim();
    if v.is_empty() {
        return Err(err(ErrorCode::EConfig, "secret value is empty"));
    }
    if v.len() > 4096 || v.contains(['\n', '\r', '\0']) {
        return Err(err(ErrorCode::EConfig, "secret value is invalid (too long or contains control characters)"));
    }
    entry(slot)?.set_password(v).map_err(|e| keychain_error(e, slot))
}

pub fn clear(slot: SecretSlotName) -> CmdResult<()> {
    match entry(slot)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(keychain_error(e, slot)),
    }
}
