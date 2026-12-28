//! `assign_task`: the chat agent hands work to background tasks. The tool call is checked with the rules of
//! `task_save`, shown to the user as one approval card, and only then created and queued (`commands::tasks`).

use super::{validate_input, TaskInput, TaskPermission, TaskRecord, TaskStatus};
use crate::agent::SkillStore;
use crate::error::{err, CmdResult};
use crate::model::{AppSettings, ErrorCode};
use serde_json::{json, Value};

/// Most tasks of one `assign_task` call.
pub const MAX_ASSIGN: usize = 5;
/// Most tasks of one chat session that may be open (draft, queued, running or waiting) at the same time.
pub const MAX_OPEN_PER_CHAT: usize = 10;

/// Creates tasks for the chat agent. `source` is `chat:<sessionId>`.
pub trait TaskAssigner: Send + Sync {
    /// Whether these tasks could be created now (backend, limits, every field). Changes nothing.
    fn check(&self, source: &str, tasks: &[TaskInput]) -> CmdResult<()>;
    /// Check again, then create and queue every task. Nothing is created when the check fails.
    fn assign(&self, source: &str, tasks: &[TaskInput]) -> CmdResult<Vec<AssignedTask>>;
}

#[derive(Debug, Clone)]
pub struct AssignedTask {
    pub task: TaskRecord,
    /// Why the task stayed a draft instead of being queued.
    pub not_started: Option<String>,
}

/// Read and check the tool input. `redact` is applied to the texts first, so a key is neither shown nor stored.
pub fn parse_tasks(input: &Value, settings: &AppSettings, skills: &dyn SkillStore, redact: impl Fn(&str) -> String) -> CmdResult<Vec<TaskInput>> {
    let items = input.get("tasks").and_then(Value::as_array).ok_or_else(|| err(ErrorCode::EParse, "'tasks' must be an array"))?;
    if items.is_empty() || items.len() > MAX_ASSIGN {
        return Err(err(ErrorCode::ELimit, format!("assign_task takes 1 to {MAX_ASSIGN} tasks per call")));
    }
    let one = |item: &Value| -> CmdResult<TaskInput> {
        let mut t: TaskInput = serde_json::from_value(item.clone()).map_err(|e| err(ErrorCode::EParse, e.to_string()))?;
        t.id = None; // always a new task: the agent cannot rewrite a draft of the user
        t.title = one_line(&redact(&t.title));
        t.request = redact(&t.request);
        t.done_when = t.done_when.map(|d| redact(&d));
        // Only the person may let a task work without asking.
        if matches!(t.permission, TaskPermission::RunAskOnce | TaskPermission::RunAuto) {
            return Err(err(ErrorCode::EDenied, "permission must be read_only, edit or edit_and_run"));
        }
        validate_input(&t, settings, skills)
    };
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            one(item).map_err(|mut e| {
                e.message = format!("task {}: {}", i + 1, e.message);
                e
            })
        })
        .collect()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether a task counts toward `MAX_OPEN_PER_CHAT`.
pub fn is_open(t: &TaskRecord) -> bool {
    !t.archived && (t.status == TaskStatus::Draft || t.status.is_active())
}

/// First line of the approval card, also the text of the audit entries.
pub fn card_summary(tasks: &[TaskInput]) -> String {
    let titles: Vec<String> = tasks.iter().map(|t| format!("\"{}\"", t.title)).collect();
    format!("Assign {} background task(s): {}", tasks.len(), titles.join(", "))
}

/// Everything that will be created. The free texts are marked line by line, so they cannot pose as another task or
/// as a permission.
pub fn card_detail(tasks: &[TaskInput]) -> String {
    let quoted = |s: &str| s.lines().map(|l| format!("   | {l}\n")).collect::<String>();
    let mut out = String::new();
    for (i, t) in tasks.iter().enumerate() {
        let limits = t.limits.unwrap_or_default();
        let permission = match t.permission {
            TaskPermission::ReadOnly => "read_only (cannot change files)",
            TaskPermission::Edit => "edit (may change files, each change needs approval)",
            TaskPermission::EditAndRun => "edit_and_run (may change files and run commands, each needs approval)",
            // `parse_tasks` refuses these from the agent.
            TaskPermission::RunAskOnce | TaskPermission::RunAuto => "edit_and_run (may change files and run commands)",
        };
        out += &format!("{}. {}\n", i + 1, t.title);
        out += &format!("   workspace: {}\n   permission: {permission}\n", t.workspace);
        out += &format!("   limits: {} rounds, {} minutes, {} tokens\n", limits.max_rounds, limits.max_minutes, limits.max_tokens);
        for (label, value) in [("model", &t.model), ("skill", &t.skill)] {
            if let Some(v) = value {
                out += &format!("   {label}: {v}\n");
            }
        }
        out += &format!("   request:\n{}", quoted(&t.request));
        if let Some(d) = &t.done_when {
            out += &format!("   done when:\n{}", quoted(d));
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// The tool result: a JSON list of `{id, title, status}`, plus `notStarted` for a task that stayed a draft.
pub fn result_text(done: &[AssignedTask]) -> String {
    let list: Vec<Value> = done
        .iter()
        .map(|a| {
            let mut v = json!({"id": a.task.id, "title": a.task.title, "status": a.task.status});
            if let Some(why) = &a.not_started {
                v["notStarted"] = json!(why);
            }
            v
        })
        .collect();
    format!("{}\nThe user follows these tasks on the task screen; their results do not come back to this chat.", Value::Array(list))
}
