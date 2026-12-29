//! When a task with a "work on its own" permission needs no approval card.
//!
//! The app keeps no list of dangerous calls here: what must never run is the job of the user's `preToolUse` hooks
//! (`agent::hooks`), which run before this and apply whether or not a card would be shown. The path guards of the
//! file tools still apply; a shell command is not limited to any folder.

use super::approval::Approvals;
use super::RunKind;
use crate::tasks::TaskPermission;
use std::sync::atomic::Ordering;

/// True when the calls of this run need no card: always in an "auto" task, after the first yes in an "ask once" one.
pub fn without_asking(kind: RunKind, approvals: &Approvals) -> bool {
    match kind {
        RunKind::Task(TaskPermission::RunAuto) => true,
        RunKind::Task(TaskPermission::RunAskOnce) => approvals.granted.load(Ordering::SeqCst),
        _ => false,
    }
}

/// The person allowed a call. In an "ask once" task that covers everything after it, this run only.
pub fn allowed_by_user(kind: RunKind, approvals: &Approvals) {
    if kind == RunKind::Task(TaskPermission::RunAskOnce) {
        approvals.granted.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_never_asks_and_ask_once_stops_after_a_yes() {
        let a = Approvals::new();
        assert!(without_asking(RunKind::Task(TaskPermission::RunAuto), &a));
        let once = RunKind::Task(TaskPermission::RunAskOnce);
        assert!(!without_asking(once, &a));
        allowed_by_user(once, &a);
        assert!(without_asking(once, &a));
        for kind in [RunKind::Interactive, RunKind::Scheduled, RunKind::Task(TaskPermission::Edit), RunKind::Task(TaskPermission::EditAndRun)] {
            assert!(!without_asking(kind, &a));
        }
    }
}
