//! Task types (JSON: camelCase fields, snake_case enum values), input validation and the transition table.

use crate::agent::{check_invoked_skill, SkillStore};
use crate::commands::agent::{model_ok_for, settings_for_workspace, WORKSPACE_NOT_ALLOWED};
use crate::error::{err, CmdResult};
use crate::model::{AppSettings, Backend, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ops::RangeInclusive;

pub const TITLE_MAX: usize = 120;
pub const REQUEST_MAX: usize = 8000;
pub const DONE_WHEN_MAX: usize = 1000;
pub const FINAL_TEXT_MAX: usize = 20_000;
pub const ROUNDS_RANGE: RangeInclusive<u32> = 1..=100;
pub const MINUTES_RANGE: RangeInclusive<u32> = 1..=480;
pub const TOKENS_RANGE: RangeInclusive<u64> = 10_000..=2_000_000;

/// `TaskRecord.source` of a task the user created.
pub const SOURCE_USER: &str = "user";
/// `stop_reason` when the user stopped the task.
pub const STOP_USER: &str = "user";
/// `stop_reason` when the app was closed before the task ended.
pub const STOP_APP_CLOSED: &str = "app_closed";
/// `stop_reason` of a task that reached one of its limits.
pub const STOP_MAX_ROUNDS: &str = "max_rounds";
pub const STOP_MAX_MINUTES: &str = "max_minutes";
pub const STOP_MAX_TOKENS: &str = "max_tokens";
/// Stable marker in `CommandError.detail` (and in the stop reason `error:<marker>`): `edit_and_run` needs the API
/// backend, the Claude Code CLI gets no shell.
pub const TASK_CLI_NO_SHELL: &str = "task_cli_no_shell";
/// `TaskWaiting.event` is left out when it is larger than this (serialized bytes).
pub const WAITING_EVENT_MAX: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus { Draft, Queued, Running, Waiting, Done, Failed, Stopped, Interrupted }

impl TaskStatus {
    /// Queued, running or waiting for the user.
    pub fn is_active(self) -> bool {
        matches!(self, TaskStatus::Queued | TaskStatus::Running | TaskStatus::Waiting)
    }
}

/// The transition table of the spec (section 3). Creating a draft is not a transition.
pub fn can_transition(from: TaskStatus, to: TaskStatus) -> bool {
    use TaskStatus::*;
    match to {
        Draft => false,
        Queued => matches!(from, Draft | Failed | Stopped | Interrupted | Done),
        Running => matches!(from, Queued | Waiting),
        Waiting | Done => from == Running,
        Failed => matches!(from, Running | Waiting),
        Stopped | Interrupted => from.is_active(),
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskPermission {
    ReadOnly,
    Edit,
    EditAndRun,
    /// Like `EditAndRun`, but one yes covers the ordinary edits and commands of the run.
    RunAskOnce,
    /// Like `EditAndRun`, but only high-risk calls ask (`agent::risk`).
    RunAuto,
}

impl TaskPermission {
    pub fn runs_commands(self) -> bool {
        matches!(self, TaskPermission::EditAndRun | TaskPermission::RunAskOnce | TaskPermission::RunAuto)
    }
}

/// A missing field takes its default.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskLimits {
    pub max_rounds: u32,
    pub max_minutes: u32,
    pub max_tokens: u64,
}

impl Default for TaskLimits {
    fn default() -> Self {
        TaskLimits { max_rounds: 25, max_minutes: 120, max_tokens: 500_000 }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskWaitingKind { Approval, Question }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskWaiting {
    pub kind: TaskWaitingKind,
    pub call_id: String,
    pub summary: String,
    /// The full `agent:approval` / `agent:question` payload; `None` when it is over `WAITING_EVENT_MAX`.
    #[serde(default)]
    pub event: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: String,
    /// `task-<id>`
    pub session_id: String,
    pub title: String,
    pub request: String,
    pub done_when: Option<String>,
    /// One allowed root, exactly as stored in the settings.
    pub workspace: String,
    pub model: Option<String>,
    pub skill: Option<String>,
    pub permission: TaskPermission,
    pub limits: TaskLimits,
    pub status: TaskStatus,
    pub waiting: Option<TaskWaiting>,
    pub run_id: Option<String>,
    pub rounds: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
    /// Part of `tokens_in` read from the prompt cache.
    #[serde(default)]
    pub cache_read: u64,
    /// Part of `tokens_in` written to the prompt cache.
    #[serde(default)]
    pub cache_created: u64,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub stop_reason: Option<String>,
    pub final_text: Option<String>,
    pub archived: bool,
    /// `user` or `chat:<sessionId>`
    pub source: String,
    #[serde(default)]
    pub branch_mode: BranchMode,
    /// The branch made for this task by its first run (`branch_mode` new); `None` until then.
    #[serde(default)]
    pub branch: Option<String>,
    /// The private working folder (a git worktree inside the repository) made for this task by its first run
    /// (`branch_mode` worktree); `None` until then. Never removed by the app.
    #[serde(default)]
    pub worktree: Option<String>,
}

impl TaskRecord {
    /// The folder a run works in: the task's own worktree once it has one, else the chosen working folder.
    pub fn work_dir(&self) -> &str {
        self.worktree.as_deref().unwrap_or(&self.workspace)
    }
}

/// Which branch of its repository a task works on.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BranchMode {
    /// Whatever is checked out when the run starts.
    #[default]
    Current,
    /// A new branch `hermes/<title>-<id>` from the current commit, made by the first run.
    New,
    /// A new branch in its own working folder (a git worktree below the repository), so tasks do not disturb
    /// each other or the user's files. Made by the first run.
    Worktree,
}

impl BranchMode {
    /// The first run makes a branch of its own.
    pub fn makes_branch(self) -> bool {
        !matches!(self, BranchMode::Current)
    }
}

/// Rounds and token totals of one run, as stored in the task record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskCounters {
    pub rounds: u32,
    /// Input tokens, cached ones included.
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cache_read: u64,
    pub cache_created: u64,
}

impl TaskRecord {
    pub(crate) fn set_counters(&mut self, c: TaskCounters) {
        let TaskCounters { rounds, tokens_in, tokens_out, cache_read, cache_created } = c;
        (self.rounds, self.tokens_in, self.tokens_out) = (rounds, tokens_in, tokens_out);
        (self.cache_read, self.cache_created) = (cache_read, cache_created);
    }
}

/// Payload of the `task:update` event.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskUpdate {
    pub id: String,
    pub status: TaskStatus,
    pub waiting: Option<TaskWaiting>,
    pub rounds: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cache_read: u64,
    pub cache_created: u64,
    pub stop_reason: Option<String>,
    pub run_id: Option<String>,
}

impl From<&TaskRecord> for TaskUpdate {
    fn from(t: &TaskRecord) -> Self {
        TaskUpdate {
            id: t.id.clone(),
            status: t.status,
            waiting: t.waiting.clone(),
            rounds: t.rounds,
            tokens_in: t.tokens_in,
            tokens_out: t.tokens_out,
            cache_read: t.cache_read,
            cache_created: t.cache_created,
            stop_reason: t.stop_reason.clone(),
            run_id: t.run_id.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskInput {
    pub id: Option<String>,
    /// Which branch of the working folder's repository the task works on (default: the current one).
    #[serde(default)]
    pub branch_mode: BranchMode,
    pub title: String,
    pub request: String,
    pub done_when: Option<String>,
    pub workspace: String,
    pub model: Option<String>,
    pub skill: Option<String>,
    pub permission: TaskPermission,
    pub limits: Option<TaskLimits>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NotifyPermission { Granted, Denied, Unknown }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskNotifyCheck { pub permission: NotifyPermission }

fn text(field: &str, value: &str, min: usize, max: usize) -> CmdResult<String> {
    let v = value.trim();
    if !(min..=max).contains(&v.chars().count()) {
        return Err(err(ErrorCode::EParse, format!("{field} must be {min}..{max} characters")));
    }
    Ok(v.to_string())
}

fn in_range<T: PartialOrd + std::fmt::Display>(field: &str, value: T, range: &RangeInclusive<T>) -> CmdResult<()> {
    if range.contains(&value) {
        Ok(())
    } else {
        Err(err(ErrorCode::EParse, format!("{field} must be {}..{}", range.start(), range.end())))
    }
}

fn non_blank(v: &Option<String>) -> Option<String> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Exactly one allowed folder; unlike a chat run, a task never falls back to "every folder".
pub fn check_workspace(settings: &AppSettings, workspace: &str) -> CmdResult<()> {
    if workspace.trim().is_empty() {
        return Err(err(ErrorCode::EConfig, "a task needs one working folder").with_detail(WORKSPACE_NOT_ALLOWED));
    }
    settings_for_workspace(settings.clone(), Some(workspace)).map(|_| ())
}

/// Whether the current backend can give a task this permission.
pub fn check_permission(settings: &AppSettings, permission: TaskPermission) -> CmdResult<()> {
    // The CLI runs commands on the host: not with the shell off or the sandbox on.
    let no_shell = !settings.shell_enabled || settings.shell_sandbox;
    if settings.backend == Backend::ClaudeCode && permission.runs_commands() && no_shell {
        return Err(err(ErrorCode::EConfig, "a task on the Claude Code CLI backend cannot run commands with the shell off or the sandbox on; choose another permission or the API backend").with_detail(TASK_CLI_NO_SHELL));
    }
    Ok(())
}

/// Checks every field. Returns the input as it is stored: texts trimmed, blank optional fields `None`, `limits` set.
pub fn validate_input(input: &TaskInput, settings: &AppSettings, skills: &dyn SkillStore) -> CmdResult<TaskInput> {
    let title = text("title", &input.title, 1, TITLE_MAX)?;
    let request = text("request", &input.request, 1, REQUEST_MAX)?;
    let done_when = text("doneWhen", input.done_when.as_deref().unwrap_or(""), 0, DONE_WHEN_MAX)?;
    let limits = input.limits.unwrap_or_default();
    in_range("maxRounds", limits.max_rounds, &ROUNDS_RANGE)?;
    in_range("maxMinutes", limits.max_minutes, &MINUTES_RANGE)?;
    in_range("maxTokens", limits.max_tokens, &TOKENS_RANGE)?;
    check_workspace(settings, &input.workspace)?;
    check_permission(settings, input.permission)?;
    if input.branch_mode.makes_branch() && input.permission == TaskPermission::ReadOnly {
        return Err(err(ErrorCode::EParse, "a branch of its own needs a task that may edit files"));
    }
    let model = non_blank(&input.model);
    if model.as_deref().is_some_and(|m| !model_ok_for(settings, m)) {
        return Err(err(ErrorCode::EConfig, "model name has invalid characters"));
    }
    let skill = non_blank(&input.skill);
    if let Some(name) = &skill {
        check_invoked_skill(skills, name)?;
    }
    Ok(TaskInput {
        id: input.id.clone(),
        branch_mode: input.branch_mode,
        title,
        request,
        done_when: non_blank(&Some(done_when)),
        workspace: input.workspace.clone(),
        model,
        skill,
        permission: input.permission,
        limits: Some(limits),
    })
}
