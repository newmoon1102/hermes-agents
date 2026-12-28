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
    /// Tool name of each pending approval registered with `register_tool` (to settle a whole tool at once).
    tools: Mutex<HashMap<String, String>>,
    /// Pending `ask_user` questions of the same run (dropped together with the approvals on stop).
    pub answers: Answers,
    /// An "ask once" task run got its yes.
    pub granted: std::sync::atomic::AtomicBool,
}

/// Longest answer handed to the model (characters); longer text is clipped.
pub const MAX_ANSWER_CHARS: usize = 4000;

/// Pending `ask_user` questions of one run, keyed by callId, one-shot.
#[derive(Default)]
pub struct Answers {
    pending: Mutex<HashMap<String, oneshot::Sender<String>>>,
    /// Calls whose answer was clipped to [`MAX_ANSWER_CHARS`] (read once by the loop).
    truncated: Mutex<HashSet<String>>,
}

impl Answers {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<String>>> {
        self.pending.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Register a pending question; the receiver resolves with the answer (or errors when dropped).
    pub fn register(&self, call_id: &str) -> oneshot::Receiver<String> {
        let (tx, rx) = oneshot::channel();
        self.lock().insert(call_id.to_string(), tx);
        rx
    }

    /// Deliver the user's answer (clipped to [`MAX_ANSWER_CHARS`]). False when no such question is pending.
    pub fn answer(&self, call_id: &str, text: &str) -> bool {
        let clipped = text.chars().count() > MAX_ANSWER_CHARS;
        let text: String = text.chars().take(MAX_ANSWER_CHARS).collect();
        match self.lock().remove(call_id) {
            Some(tx) => {
                if clipped {
                    self.truncated.lock().unwrap_or_else(|p| p.into_inner()).insert(call_id.to_string());
                }
                tx.send(text).is_ok()
            }
            None => false,
        }
    }

    /// True once when the answer to `call_id` was clipped; the mark is consumed.
    pub fn take_truncated(&self, call_id: &str) -> bool {
        self.truncated.lock().unwrap_or_else(|p| p.into_inner()).remove(call_id)
    }

    pub fn forget(&self, call_id: &str) {
        self.lock().remove(call_id);
        self.truncated.lock().unwrap_or_else(|p| p.into_inner()).remove(call_id);
    }

    /// Drop every pending sender: waiting questions see a closed channel and end as cancelled.
    pub fn clear(&self) {
        self.lock().clear();
    }

    pub fn pending_count(&self) -> usize {
        self.lock().len()
    }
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

    fn tools_lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.tools.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Like `register`, and remember which tool the call is for.
    pub fn register_tool(&self, call_id: &str, tool: &str) -> oneshot::Receiver<ApprovalDecision> {
        self.tools_lock().insert(call_id.to_string(), tool.to_string());
        self.register(call_id)
    }

    /// The user allowed `tool` for the session: settle every other pending approval of that tool the same way,
    /// so cards that are already open do not keep asking. Returns how many were settled.
    pub fn resolve_tool_session(&self, tool: &str, except_call_id: &str) -> usize {
        let ids: Vec<String> = self.tools_lock().iter().filter(|(id, t)| t.as_str() == tool && id.as_str() != except_call_id).map(|(id, _)| id.clone()).collect();
        ids.into_iter().filter(|id| self.resolve(id, ApprovalDecision::Session)).count()
    }

    /// Deliver the user's decision. False when no such call is pending.
    pub fn resolve(&self, call_id: &str, decision: ApprovalDecision) -> bool {
        self.tools_lock().remove(call_id);
        match self.lock().remove(call_id) {
            Some(tx) => tx.send(decision).is_ok(),
            None => false,
        }
    }

    pub fn forget(&self, call_id: &str) {
        self.tools_lock().remove(call_id);
        self.lock().remove(call_id);
    }

    /// Drop every pending sender (stop/abort): waiting calls see a closed channel and count as denied.
    pub fn clear(&self) {
        self.lock().clear();
        self.tools_lock().clear();
        self.answers.clear();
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
/// used by tests; the session allowance itself is keyed by tool name (`tools::session_key`).
pub fn allow_key(name: &str, input: &Value) -> String {
    let canon = serde_json::to_string(input).unwrap_or_default();
    let h = sha256_hex(format!("{name}\n{canon}").as_bytes());
    format!("{name}:{}", &h[..16])
}
