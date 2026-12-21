//! Approval registry. Pending approvals live per run (`Approvals`, keyed by callId, one-shot);
//! the "allow for this session" choice lives per session id (`SessionAllow`) so it survives
//! across runs of the same session but is never persisted and never wildcarded.

use crate::model::ApprovalDecision;
use crate::util::sha256_hex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use tokio::sync::oneshot;

#[derive(Default)]
pub struct Approvals {
    pending: Mutex<HashMap<String, oneshot::Sender<ApprovalDecision>>>,
}

impl Approvals {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<ApprovalDecision>>> {
        self.pending.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Register a pending approval; the receiver resolves when `resolve` is called (or errors when dropped).
    pub fn register(&self, call_id: &str) -> oneshot::Receiver<ApprovalDecision> {
        let (tx, rx) = oneshot::channel();
        self.lock().insert(call_id.to_string(), tx);
        rx
    }

    /// Deliver the user's decision. False when no such call is pending.
    pub fn resolve(&self, call_id: &str, decision: ApprovalDecision) -> bool {
        match self.lock().remove(call_id) {
            Some(tx) => tx.send(decision).is_ok(),
            None => false,
        }
    }

    pub fn forget(&self, call_id: &str) {
        self.lock().remove(call_id);
    }

    /// Drop every pending sender (stop/abort): waiting calls see a closed channel and count as denied.
    pub fn clear(&self) {
        self.lock().clear();
    }

    pub fn pending_count(&self) -> usize {
        self.lock().len()
    }
}

#[derive(Default)]
pub struct SessionAllow {
    inner: Mutex<HashMap<String, HashSet<String>>>,
}

impl SessionAllow {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, HashSet<String>>> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn allow(&self, session_id: &str, key: &str) {
        self.lock().entry(session_id.to_string()).or_default().insert(key.to_string());
    }

    pub fn is_allowed(&self, session_id: &str, key: &str) -> bool {
        self.lock().get(session_id).map(|s| s.contains(key)).unwrap_or(false)
    }
}

/// `sessionAllowKey` = tool name + hash of the canonical arguments (serde_json objects are key-sorted),
/// so only the exact same call is auto-approved again.
pub fn allow_key(name: &str, input: &Value) -> String {
    let canon = serde_json::to_string(input).unwrap_or_default();
    let h = sha256_hex(format!("{name}\n{canon}").as_bytes());
    format!("{name}:{}", &h[..16])
}
