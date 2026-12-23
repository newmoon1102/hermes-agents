//! `tasks/<id>.json`, one `TaskRecord` per file, written atomically. Records are archived, never deleted.

use super::model::*;
use crate::agent::SkillStore;
use crate::error::{err, CmdResult};
use crate::model::{AppSettings, CommandError, ErrorCode};
use crate::store::{read_text_opt, valid_uuid_like, write_file};
use crate::util::{rfc3339, Clock};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

pub fn validate_task_id(id: &str) -> CmdResult<()> {
    if valid_uuid_like(id) {
        Ok(())
    } else {
        Err(err(ErrorCode::EParse, "invalid task id"))
    }
}

pub struct TaskStore {
    dir: PathBuf,
    clock: Clock,
    /// Held across every read-modify-write.
    lock: Mutex<()>,
}

impl TaskStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        TaskStore { dir: agent_home.into().join("tasks"), clock, lock: Mutex::new(()) }
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn now(&self) -> String {
        rfc3339(&(self.clock)())
    }

    fn path(&self, id: &str) -> CmdResult<PathBuf> {
        validate_task_id(id)?;
        Ok(self.dir.join(format!("{id}.json")))
    }

    fn write(&self, t: &TaskRecord) -> CmdResult<()> {
        let bytes = serde_json::to_vec_pretty(t).map_err(|e| err(ErrorCode::EIo, format!("serialize task: {e}")))?;
        write_file(&self.path(&t.id)?, &bytes, false, &self.clock)
    }

    /// A corrupt file is `EParse` and is not touched.
    pub fn get(&self, id: &str) -> CmdResult<TaskRecord> {
        let text = read_text_opt(&self.path(id)?)?.ok_or_else(|| err(ErrorCode::ENotFound, "task not found"))?;
        let t: TaskRecord = serde_json::from_str(&text).map_err(|e| err(ErrorCode::EParse, format!("task file {id} is corrupt: {e}")))?;
        if t.id != id {
            return Err(err(ErrorCode::EParse, format!("task file {id} has a different id inside")));
        }
        Ok(t)
    }

    /// Every readable task (corrupt or foreign files are skipped), newest first by creation time.
    pub fn list(&self, include_archived: bool) -> CmdResult<Vec<TaskRecord>> {
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(CommandError::io("list tasks", &e)),
        };
        let mut out: Vec<TaskRecord> = rd
            .flatten()
            .filter_map(|e| self.get(e.file_name().to_string_lossy().strip_suffix(".json")?).ok())
            .filter(|t| include_archived || !t.archived)
            .collect();
        out.sort_by_cached_key(|t| std::cmp::Reverse((chrono::DateTime::parse_from_rfc3339(&t.created_at).ok(), t.id.clone())));
        Ok(out)
    }

    /// Create a draft (no id) or replace the fields of an existing draft. `source` is only used on creation.
    pub fn save_draft(&self, input: &TaskInput, source: &str, settings: &AppSettings, skills: &dyn SkillStore) -> CmdResult<TaskRecord> {
        let v = validate_input(input, settings, skills)?;
        let _g = self.guard();
        let (id, created_at, source) = match &v.id {
            Some(id) => {
                let old = self.get(id)?;
                if old.status != TaskStatus::Draft || old.archived {
                    return Err(err(ErrorCode::EInvalidState, "only a draft that is not archived can be edited"));
                }
                (old.id, old.created_at, old.source)
            }
            None => (uuid::Uuid::new_v4().to_string(), self.now(), source.to_string()),
        };
        let t = TaskRecord {
            session_id: format!("task-{id}"),
            id,
            title: v.title,
            request: v.request,
            done_when: v.done_when,
            workspace: v.workspace,
            model: v.model,
            skill: v.skill,
            permission: v.permission,
            limits: v.limits.unwrap_or_default(),
            status: TaskStatus::Draft,
            waiting: None,
            run_id: None,
            rounds: 0,
            tokens_in: 0,
            tokens_out: 0,
            created_at,
            started_at: None,
            finished_at: None,
            stop_reason: None,
            final_text: None,
            archived: false,
            source,
        };
        self.write(&t)?;
        Ok(t)
    }

    /// Move a task to `to` (`EInvalidState` when `can_transition` refuses) and store it. The fields that follow from
    /// the status are set here, then `edit` fills in the rest (run id, waiting, stop reason, final text...).
    /// - `Queued`: run id, counters and times of the previous run are reset; its stop reason and final text stay
    ///   until the new run starts, so the runner can still read why the previous run stopped.
    /// - `Running` from `Queued`: `startedAt` is set, the previous stop reason and final text are cleared.
    /// - an end status: `finishedAt` is set.
    pub fn transition(&self, id: &str, to: TaskStatus, edit: impl FnOnce(&mut TaskRecord)) -> CmdResult<TaskRecord> {
        let _g = self.guard();
        let mut t = self.get(id)?;
        let from = t.status;
        if !can_transition(from, to) {
            return Err(err(ErrorCode::EInvalidState, format!("a task cannot go from {from:?} to {to:?}")));
        }
        t.status = to;
        t.waiting = None;
        match to {
            TaskStatus::Queued => {
                if t.archived {
                    return Err(err(ErrorCode::EInvalidState, "an archived task cannot be started"));
                }
                t.run_id = None;
                (t.rounds, t.tokens_in, t.tokens_out) = (0, 0, 0);
                t.started_at = None;
                t.finished_at = None;
            }
            TaskStatus::Running if from == TaskStatus::Queued => {
                t.started_at = Some(self.now());
                t.stop_reason = None;
                t.final_text = None;
            }
            TaskStatus::Draft | TaskStatus::Running | TaskStatus::Waiting => {}
            TaskStatus::Done | TaskStatus::Failed | TaskStatus::Stopped | TaskStatus::Interrupted => t.finished_at = Some(self.now()),
        }
        edit(&mut t);
        if let Some(f) = &mut t.final_text {
            if let Some((cut, _)) = f.char_indices().nth(FINAL_TEXT_MAX) {
                f.truncate(cut);
            }
        }
        self.write(&t)?;
        Ok(t)
    }

    /// Store the running totals of an active task without changing its status.
    pub fn set_counters(&self, id: &str, rounds: u32, tokens_in: u64, tokens_out: u64) -> CmdResult<TaskRecord> {
        let _g = self.guard();
        let mut t = self.get(id)?;
        if !t.status.is_active() {
            return Err(err(ErrorCode::EInvalidState, "the task is not active"));
        }
        (t.rounds, t.tokens_in, t.tokens_out) = (rounds, tokens_in, tokens_out);
        self.write(&t)?;
        Ok(t)
    }

    /// Hide a task from the default list. A queued, running or waiting task must be stopped first.
    pub fn archive(&self, id: &str) -> CmdResult<TaskRecord> {
        let _g = self.guard();
        let mut t = self.get(id)?;
        if t.status.is_active() {
            return Err(err(ErrorCode::EInvalidState, "stop the task before archiving it"));
        }
        t.archived = true;
        self.write(&t)?;
        Ok(t)
    }

    /// Startup: nothing survives an app restart, so every active task becomes `Interrupted`. Tries every task and
    /// returns how many were marked, or the first error.
    pub fn interrupt_active(&self) -> CmdResult<usize> {
        let mut n = 0;
        let mut first_error = None;
        for t in self.list(true)?.into_iter().filter(|t| t.status.is_active()) {
            match self.transition(&t.id, TaskStatus::Interrupted, |t| t.stop_reason = Some(STOP_APP_CLOSED.into())) {
                Ok(_) => n += 1,
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        first_error.map_or(Ok(n), Err)
    }
}
