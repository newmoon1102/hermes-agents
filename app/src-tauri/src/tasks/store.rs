//! Tasks: one `TaskRecord` per row of `hermes.db`. Records are archived, never deleted.

use super::model::*;
use crate::agent::SkillStore;
use crate::error::{err, CmdResult};
use crate::model::{AppSettings, ErrorCode};
use crate::store::db::{self, already_imported, db_err, mark_imported};
use crate::store::valid_uuid_like;
use crate::util::{rfc3339, sha256_hex, Clock};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub fn validate_task_id(id: &str) -> CmdResult<()> {
    if valid_uuid_like(id) {
        Ok(())
    } else {
        Err(err(ErrorCode::EParse, "invalid task id"))
    }
}

/// Tasks are rows of `<agent home>/hermes.db` (table `tasks`, one JSON record each). The old `tasks/<id>.json` files
/// are imported once and left where they are. Records are archived, never deleted.
pub struct TaskStore {
    home: PathBuf,
    clock: Clock,
    db: Mutex<Option<Connection>>,
    /// Held across every read-modify-write.
    lock: Mutex<()>,
}

/// Import `tasks/<id>.json` files that were not imported yet; a file that does not parse is skipped and left alone.
fn import_legacy(conn: &mut Connection, home: &Path, now: &str) -> CmdResult<()> {
    let Ok(rd) = std::fs::read_dir(home.join("tasks")) else { return Ok(()) };
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().to_string();
        let Some(id) = fname.strip_suffix(".json") else { continue };
        let name = format!("tasks/{fname}");
        if validate_task_id(id).is_err() || already_imported(conn, &name)? {
            continue;
        }
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        let Ok(t) = serde_json::from_slice::<TaskRecord>(&bytes) else { continue };
        if t.id != id {
            continue;
        }
        let data = serde_json::to_string(&t).map_err(|e| err(ErrorCode::EIo, format!("serialize task: {e}")))?;
        let tx = conn.transaction().map_err(|e| db_err("import tasks", e))?;
        tx.execute("INSERT OR IGNORE INTO tasks (id, data) VALUES (?1, ?2)", params![id, data]).map_err(|e| db_err("import tasks", e))?;
        mark_imported(&tx, &name, &sha256_hex(&bytes), now)?;
        tx.commit().map_err(|e| db_err("import tasks", e))?;
    }
    Ok(())
}

impl TaskStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        TaskStore { home: agent_home.into(), clock, db: Mutex::new(None), lock: Mutex::new(()) }
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn now(&self) -> String {
        rfc3339(&(self.clock)())
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> CmdResult<T>) -> CmdResult<T> {
        let mut g = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if g.is_none() {
            let mut conn = db::open(&self.home.join(db::DB_FILE))?;
            import_legacy(&mut conn, &self.home, &self.now())?;
            *g = Some(conn);
        }
        f(g.as_mut().expect("opened above"))
    }

    fn write(&self, t: &TaskRecord) -> CmdResult<()> {
        validate_task_id(&t.id)?;
        let data = serde_json::to_string(t).map_err(|e| err(ErrorCode::EIo, format!("serialize task: {e}")))?;
        self.with(|conn| {
            conn.execute("INSERT INTO tasks (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data", params![t.id, data]).map_err(|e| db_err("save task", e))?;
            Ok(())
        })
    }

    fn parse(id: &str, data: &str) -> CmdResult<TaskRecord> {
        let t: TaskRecord = serde_json::from_str(data).map_err(|e| err(ErrorCode::EParse, format!("task {id} is corrupt: {e}")))?;
        if t.id != id {
            return Err(err(ErrorCode::EParse, format!("task {id} has a different id inside")));
        }
        Ok(t)
    }

    /// A corrupt record is `EParse`.
    pub fn get(&self, id: &str) -> CmdResult<TaskRecord> {
        validate_task_id(id)?;
        let data: Option<String> = self.with(|conn| conn.query_row("SELECT data FROM tasks WHERE id = ?1", [id], |r| r.get(0)).optional().map_err(|e| db_err("read task", e)))?;
        Self::parse(id, &data.ok_or_else(|| err(ErrorCode::ENotFound, "task not found"))?)
    }

    /// Every readable task (corrupt records are skipped), newest first by creation time.
    pub fn list(&self, include_archived: bool) -> CmdResult<Vec<TaskRecord>> {
        let rows: Vec<(String, String)> = self.with(|conn| {
            let mut q = conn.prepare("SELECT id, data FROM tasks").map_err(|e| db_err("list tasks", e))?;
            let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| db_err("list tasks", e))?;
            rows.collect::<Result<_, _>>().map_err(|e| db_err("list tasks", e))
        })?;
        let mut out: Vec<TaskRecord> = rows.iter().filter_map(|(id, d)| Self::parse(id, d).ok()).filter(|t| include_archived || !t.archived).collect();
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
            branch_mode: v.branch_mode,
            branch: None,
            worktree: None,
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
            cache_read: 0,
            cache_created: 0,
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
                t.set_counters(TaskCounters::default());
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
    pub fn set_counters(&self, id: &str, counters: TaskCounters) -> CmdResult<TaskRecord> {
        let _g = self.guard();
        let mut t = self.get(id)?;
        if !t.status.is_active() {
            return Err(err(ErrorCode::EInvalidState, "the task is not active"));
        }
        t.set_counters(counters);
        self.write(&t)?;
        Ok(t)
    }

    /// Remember the branch the first run made for the task (once).
    pub fn set_branch(&self, id: &str, branch: &str) -> CmdResult<TaskRecord> {
        let _g = self.guard();
        let mut t = self.get(id)?;
        t.branch = Some(branch.to_string());
        self.write(&t)?;
        Ok(t)
    }

    /// Remember the branch and the private working folder the first run made for the task (once).
    pub fn set_worktree(&self, id: &str, branch: &str, path: &str) -> CmdResult<TaskRecord> {
        let _g = self.guard();
        let mut t = self.get(id)?;
        t.branch = Some(branch.to_string());
        t.worktree = Some(path.to_string());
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
