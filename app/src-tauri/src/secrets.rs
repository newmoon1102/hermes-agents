//! Secrets in the OS keychain (keyring 4.x), with read-only env-var fallback (see `env_var`).
//! No function returns a secret to the UI; `get` is for the Rust HTTP clients only.

use crate::error::{err, CmdResult};
use crate::model::*;

pub const SERVICE: &str = "hermes-companion";

pub fn account(slot: SecretSlotName) -> &'static str {
    match slot {
        SecretSlotName::AnthropicKey => "anthropic-key",
        SecretSlotName::BraveKey => "brave-key",
        SecretSlotName::FptKey => "fpt-key",
        SecretSlotName::GithubKey => "github-key",
    }
}

pub fn env_var(slot: SecretSlotName) -> &'static str {
    match slot {
        SecretSlotName::AnthropicKey => "ANTHROPIC_API_KEY",
        SecretSlotName::BraveKey => "BRAVE_API_KEY",
        SecretSlotName::FptKey => "FPT_API_KEY",
        SecretSlotName::GithubKey => "GITHUB_PERSONAL_ACCESS_TOKEN",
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

/// Old (pre-standalone) variable name, still read as a fallback.
pub fn legacy_env_var(slot: SecretSlotName) -> Option<&'static str> {
    match slot {
        SecretSlotName::AnthropicKey => Some("HERMES_COMPANION_ANTHROPIC_KEY"),
        SecretSlotName::BraveKey | SecretSlotName::FptKey | SecretSlotName::GithubKey => None,
    }
}

/// Pure lookup used by `env_get` and by tests: the current name wins, the legacy name is the fallback.
pub fn pick_env(slot: SecretSlotName, lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    std::iter::once(env_var(slot)).chain(legacy_env_var(slot)).find_map(|n| lookup(n).filter(|v| !v.trim().is_empty()))
}

fn env_get(slot: SecretSlotName) -> Option<String> {
    pick_env(slot, |n| std::env::var(n).ok())
}

/// Secret value for HTTP use (keychain first, then env).
pub fn get(slot: SecretSlotName) -> Option<String> {
    match keychain_get(slot) {
        Ok(Some(v)) => Some(v),
        _ => env_get(slot),
    }
}

/// Combine a keychain lookup with the env fallback. A keychain that cannot be read is NOT "no key": it is an
/// error unless the env variable supplies the value, so the caller never silently takes a different path.
pub fn pick_checked(keychain: CmdResult<Option<String>>, env: Option<String>) -> CmdResult<Option<String>> {
    match keychain {
        Ok(Some(v)) => Ok(Some(v)),
        Ok(None) => Ok(env),
        Err(e) => match env {
            Some(v) => Ok(Some(v)),
            None => Err(e),
        },
    }
}

/// Outcome of reading one keychain entry, as far as the "is there a key" question is concerned.
#[derive(Debug)]
pub enum KeyLookup {
    /// No entry, an empty entry, or no secret store on this platform at all (nothing could ever be stored).
    Absent,
    Present(String),
    /// A store exists but could not be read (locked, access denied, platform failure).
    Failed(CommandError),
}

/// Pure mapping from a keyring read result to a [`KeyLookup`]. `NoEntry` and `NoDefaultStore` (the platform has no
/// usable secret store, e.g. Linux without a Secret Service) mean "no key"; every other error is a real failure.
pub fn classify_keychain(r: Result<String, keyring::Error>, slot: SecretSlotName) -> KeyLookup {
    match r {
        Ok(v) if !v.is_empty() => KeyLookup::Present(v),
        Ok(_) | Err(keyring::Error::NoEntry) | Err(keyring::Error::NoDefaultStore) => KeyLookup::Absent,
        Err(x) => KeyLookup::Failed(keychain_error(x, slot)),
    }
}

/// Combine a classified keychain lookup with the env fallback (see [`pick_checked`]).
pub fn resolve_checked(lookup: KeyLookup, env: Option<String>) -> CmdResult<Option<String>> {
    pick_checked(
        match lookup {
            KeyLookup::Present(v) => Ok(Some(v)),
            KeyLookup::Absent => Ok(None),
            KeyLookup::Failed(e) => Err(e),
        },
        env,
    )
}

/// Like [`get`], but a keychain that exists and cannot be read is reported instead of being treated as an absent
/// key. A missing secret store is "no key".
pub fn get_checked(slot: SecretSlotName) -> CmdResult<Option<String>> {
    let lookup = match keyring::Entry::new(SERVICE, account(slot)) {
        Err(e) => classify_keychain(Err(e), slot),
        Ok(e) => classify_keychain(e.get_password(), slot),
    };
    resolve_checked(lookup, env_get(slot))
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
    SecretStatus { anthropic_key: slot_status(SecretSlotName::AnthropicKey), brave_key: slot_status(SecretSlotName::BraveKey), fpt_key: slot_status(SecretSlotName::FptKey), github_key: slot_status(SecretSlotName::GithubKey) }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r2_f5_keychain_error_is_not_an_absent_key() {
        let boom = || Err(keychain_error("locked", SecretSlotName::BraveKey));
        assert!(pick_checked(boom(), None).is_err());
        assert_eq!(pick_checked(boom(), Some("envkey".into())).unwrap().as_deref(), Some("envkey"));
        assert_eq!(pick_checked(Ok(None), None).unwrap(), None);
        assert_eq!(pick_checked(Ok(None), Some("e".into())).unwrap().as_deref(), Some("e"));
        assert_eq!(pick_checked(Ok(Some("k".into())), Some("e".into())).unwrap().as_deref(), Some("k"));
    }

    #[test]
    fn r3_f1_keyring_error_classes() {
        let slot = SecretSlotName::BraveKey;
        let plat = || -> Box<dyn std::error::Error + Send + Sync> { "boom".into() };
        assert!(matches!(classify_keychain(Err(keyring::Error::NoEntry), slot), KeyLookup::Absent));
        assert!(matches!(classify_keychain(Err(keyring::Error::NoDefaultStore), slot), KeyLookup::Absent));
        assert!(matches!(classify_keychain(Ok(String::new()), slot), KeyLookup::Absent));
        assert!(matches!(classify_keychain(Ok("k".into()), slot), KeyLookup::Present(ref v) if v == "k"));
        assert!(matches!(classify_keychain(Err(keyring::Error::NoStorageAccess(plat())), slot), KeyLookup::Failed(_)));
        assert!(matches!(classify_keychain(Err(keyring::Error::PlatformFailure(plat())), slot), KeyLookup::Failed(_)));
        let r = |e| resolve_checked(classify_keychain(Err(e), slot), None);
        assert_eq!(r(keyring::Error::NoDefaultStore).unwrap(), None);
        assert!(r(keyring::Error::NoStorageAccess(plat())).is_err());
    }
}
