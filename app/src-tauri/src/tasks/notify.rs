//! OS notifications about tasks: when one is due and what it says. Showing it is behind `Notifier`.

use super::{NotifyPermission, TaskRecord, TaskStatus, TaskStore, TaskWaitingKind, STOP_MAX_MINUTES, STOP_MAX_ROUNDS, STOP_MAX_TOKENS};
use crate::agent::tools::neutralize_for_display;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::plugin::PermissionState;

/// At most one notification per task in this time.
pub const NOTIFY_WINDOW: Duration = Duration::from_secs(30);
const TITLE_CLIP: usize = 80;

/// What the notification rules need from the app. The Tauri implementation is in `commands::tasks`.
pub trait Notifier: Send + Sync {
    /// The `notifyTasks` setting.
    fn enabled(&self) -> bool;
    /// Whether the main window has the focus.
    fn window_focused(&self) -> bool;
    /// Show a notification. Failures are ignored: a task never depends on it.
    fn show(&self, body: &str);
}

/// The text about a task that needs the user or has ended; `None` when its state is not worth a notification
/// (still working, or stopped by the user). Only the title and a fixed state text, never any other field.
pub fn notification_body(t: &TaskRecord) -> Option<String> {
    let state = match t.status {
        TaskStatus::Waiting if t.waiting.as_ref().is_some_and(|w| w.kind == TaskWaitingKind::Question) => "Cần bạn trả lời",
        TaskStatus::Waiting => "Cần bạn duyệt",
        TaskStatus::Done => "Đã xong",
        TaskStatus::Failed => "Gặp lỗi",
        TaskStatus::Stopped if matches!(t.stop_reason.as_deref(), Some(STOP_MAX_ROUNDS | STOP_MAX_MINUTES | STOP_MAX_TOKENS)) => "Đã dừng do giới hạn",
        _ => return None,
    };
    let title = neutralize_for_display(&t.title.split_whitespace().collect::<Vec<_>>().join(" "));
    let title = match title.char_indices().nth(TITLE_CLIP) {
        Some(_) => title.chars().take(TITLE_CLIP - 1).collect::<String>() + "…",
        None => title,
    };
    Some(format!("{title}: {state}"))
}

struct Shown {
    at: Instant,
    /// Something happened within the window; look at the task again when it ends.
    pending: bool,
}

/// Applies the rules: setting on, window not focused, one per task per window. A change inside the window is not
/// lost: when the window ends, the state the task has by then is shown, if it still needs the user or has ended.
#[derive(Clone)]
pub struct TaskNotifier(Arc<Inner>);

struct Inner {
    tasks: Arc<TaskStore>,
    notifier: Arc<dyn Notifier>,
    window: Duration,
    shown: Mutex<HashMap<String, Shown>>,
}

impl TaskNotifier {
    pub fn new(tasks: Arc<TaskStore>, notifier: Arc<dyn Notifier>) -> Self {
        Self::with_window(tasks, notifier, NOTIFY_WINDOW)
    }

    /// Test seam: `window` replaces `NOTIFY_WINDOW`.
    #[doc(hidden)]
    pub fn with_window(tasks: Arc<TaskStore>, notifier: Arc<dyn Notifier>, window: Duration) -> Self {
        TaskNotifier(Arc::new(Inner { tasks, notifier, window, shown: Mutex::default() }))
    }

    fn shown(&self) -> MutexGuard<'_, HashMap<String, Shown>> {
        self.0.shown.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The runner changed the status of `t`. May block for a moment (it asks the window), so not for the main thread.
    pub fn changed(&self, t: &TaskRecord) {
        let Some(body) = notification_body(t) else { return };
        let wanted = self.0.notifier.enabled() && !self.0.notifier.window_focused();
        {
            let mut shown = self.shown();
            shown.retain(|_, s| s.pending || s.at.elapsed() < self.0.window);
            if let Some(s) = shown.get_mut(&t.id) {
                // With the window focused the user sees this state, so nothing is owed any more.
                if std::mem::replace(&mut s.pending, wanted) || !wanted {
                    return;
                }
                let (me, id, wait) = (self.clone(), t.id.clone(), self.0.window.saturating_sub(s.at.elapsed()));
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(wait).await;
                    let _ = tauri::async_runtime::spawn_blocking(move || me.window_ended(&id)).await;
                });
                return;
            }
            if !wanted {
                return;
            }
            shown.insert(t.id.clone(), Shown { at: Instant::now(), pending: false });
        }
        self.0.notifier.show(&body);
    }

    fn window_ended(&self, id: &str) {
        let owed = {
            let mut shown = self.shown();
            // A timer of an earlier window must not cut a newer one short.
            match shown.get(id) {
                Some(s) if s.pending && s.at.elapsed() >= self.0.window => shown.remove(id).is_some(),
                _ => false,
            }
        };
        if owed {
            if let Ok(t) = self.0.tasks.get(id) {
                self.changed(&t);
            }
        }
    }
}

/// The permission to report, asking the user first when it is still open and notifications are wanted. Any failure
/// of the OS is `Unknown`.
pub fn permission(enabled: bool, state: Option<PermissionState>, request: impl FnOnce() -> Option<PermissionState>) -> NotifyPermission {
    let open = |s: &Option<PermissionState>| !matches!(s, Some(PermissionState::Granted | PermissionState::Denied));
    let state = if enabled && open(&state) { request() } else { state };
    match state {
        Some(PermissionState::Granted) => NotifyPermission::Granted,
        Some(PermissionState::Denied) => NotifyPermission::Denied,
        _ => NotifyPermission::Unknown,
    }
}
