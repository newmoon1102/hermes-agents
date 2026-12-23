//! Background tasks ("Giao viec"): the records, their file store and the seam the task runner plugs into.

pub mod assign;
pub mod model;
pub mod notify;
pub mod runner;
pub mod store;

pub use assign::{AssignedTask, TaskAssigner};
pub use model::*;
pub use notify::{Notifier, TaskNotifier};
pub use runner::{TaskHost, TaskRunner};
pub use store::TaskStore;

/// What the task commands need from whatever executes tasks. Installed once in `AppState::task_control`;
/// while nothing is installed the commands only change the stored records.
pub trait TaskControl: Send + Sync {
    /// `id` was just stored as `Queued`.
    fn queued(&self, id: &str);
    /// The user stops `id`: forget it if it is still queued, or abort its live run and drop its pending approvals.
    /// Called before the record becomes `Stopped`; the run must not touch the record after this returns.
    fn abort(&self, id: &str);
    /// A command changed the stored record: tell the UI (`task:update`).
    fn changed(&self, _task: &TaskRecord) {}
}
