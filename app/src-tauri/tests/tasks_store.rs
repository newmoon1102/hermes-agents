//! Background tasks: record validation, file store, transition table, startup marking and the command logic.

use chrono::{DateTime, Local, TimeZone};
use hermes_companion_lib::commands::settings::add_workspace;
use hermes_companion_lib::commands::tasks::{stop_all_tasks, stop_task, submit_task};
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::model::{Backend, ErrorCode, Provider};
use hermes_companion_lib::state::AppState;
use hermes_companion_lib::tasks::{can_transition, BranchMode, TaskControl, TaskInput, TaskLimits, TaskPermission, TaskRecord, TaskStatus, TaskStore, TaskWaiting, TaskWaitingKind, TASK_CLI_NO_SHELL};
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use TaskStatus::*;

const ALL: [TaskStatus; 8] = [Draft, Queued, Running, Waiting, Done, Failed, Stopped, Interrupted];
const UNKNOWN_ID: &str = "0a1b2c3d-0000-4000-8000-123456789abc";

struct Env {
    t: tempfile::TempDir,
    st: AppState,
    workspace: String,
}

fn env() -> Env {
    let t = tempfile::tempdir().unwrap();
    let st = AppState::new(t.path().join("config"), t.path().join("data"));
    let w = t.path().join("work");
    std::fs::create_dir_all(w.join("sub")).unwrap();
    let workspace = add_workspace(&st, &w).unwrap();
    Env { t, st, workspace }
}

impl Env {
    fn input(&self) -> TaskInput {
        TaskInput {
            branch_mode: Default::default(),
            id: None,
            title: "Title".into(),
            request: "Do it".into(),
            done_when: None,
            workspace: self.workspace.clone(),
            model: None,
            skill: None,
            permission: TaskPermission::Edit,
            limits: None,
        }
    }

    fn save(&self, i: &TaskInput) -> CmdResult<TaskRecord> {
        self.st.tasks.save_draft(i, "user", &self.st.settings(), self.st.skills.as_ref())
    }

    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.t.path().join("data/agent/hermes.db")).unwrap()
    }

    /// The stored JSON of a task, straight from the database.
    fn raw(&self, id: &str) -> String {
        self.db().query_row("SELECT data FROM tasks WHERE id = ?1", [id], |r| r.get(0)).unwrap()
    }

    fn set_raw(&self, id: &str, data: &str) {
        self.db().execute("UPDATE tasks SET data = ?2 WHERE id = ?1", rusqlite::params![id, data]).unwrap();
    }

    /// A new task driven to `status` along legal transitions.
    fn task_in(&self, status: TaskStatus) -> TaskRecord {
        let t = self.save(&self.input()).unwrap();
        let path: &[TaskStatus] = match status {
            Draft => &[],
            Queued => &[Queued],
            Running => &[Queued, Running],
            s => &[Queued, Running, s],
        };
        for s in path {
            self.st.tasks.transition(&t.id, *s, |_| {}).unwrap();
        }
        self.st.tasks.get(&t.id).unwrap()
    }
}

// ---------------------------------------------------------------- validation

#[test]
fn a_new_draft_gets_the_defaults_and_trimmed_fields() {
    let e = env();
    let mut i = e.input();
    i.title = "  Title ".into();
    i.done_when = Some("  ".into());
    i.model = Some(" ".into());
    i.skill = Some("".into());
    let t = e.save(&i).unwrap();
    assert_eq!((t.title.as_str(), t.done_when.as_deref(), t.model.as_deref(), t.skill.as_deref()), ("Title", None, None, None));
    assert_eq!(t.limits, TaskLimits { max_rounds: 25, max_minutes: 120, max_tokens: 500_000 });
    assert_eq!((t.status, t.archived, t.source.as_str()), (Draft, false, "user"));
    assert_eq!(t.session_id, format!("task-{}", t.id));
}

#[test]
fn text_limits_count_characters_and_are_inclusive() {
    let e = env();
    type Set = fn(&mut TaskInput, String);
    let cases: [(&str, usize, bool, Set); 3] = [
        ("title", 120, true, |i, s| i.title = s),
        ("request", 8000, true, |i, s| i.request = s),
        ("doneWhen", 1000, false, |i, s| i.done_when = Some(s)),
    ];
    for (name, max, required, set) in cases {
        let with = |s: String| {
            let mut i = e.input();
            set(&mut i, s);
            e.save(&i)
        };
        assert!(with("ệ".repeat(max)).is_ok(), "{name} at the limit");
        let too_long = with("a".repeat(max + 1)).unwrap_err();
        assert_eq!(too_long.code, ErrorCode::EParse, "{name}");
        assert!(too_long.message.contains(name), "{}", too_long.message);
        assert_eq!(with("  \n ".into()).is_err(), required, "{name} blank");
    }
}

#[test]
fn run_limits_are_checked_at_both_ends() {
    let e = env();
    let with = |r, m, k| {
        let mut i = e.input();
        i.limits = Some(TaskLimits { max_rounds: r, max_minutes: m, max_tokens: k });
        e.save(&i).map(|t| t.limits.max_tokens).map_err(|e| e.code)
    };
    assert_eq!(with(1, 1, 10_000), Ok(10_000));
    assert_eq!(with(100, 480, 2_000_000), Ok(2_000_000));
    for (r, m, k) in [(0, 120, 500_000), (101, 120, 500_000), (25, 0, 500_000), (25, 481, 500_000), (25, 120, 9_999), (25, 120, 2_000_001)] {
        assert_eq!(with(r, m, k), Err(ErrorCode::EParse), "{r} {m} {k}");
    }
}

#[test]
fn the_workspace_must_be_exactly_one_allowed_root() {
    let e = env();
    let root = e.workspace.clone();
    let parent = e.t.path().to_string_lossy().to_string();
    for bad in ["".to_string(), "  ".into(), "/etc".into(), parent, format!("{root}/sub"), format!("{root}/"), format!("{root}/../work"), format!(" {root}")] {
        let mut i = e.input();
        i.workspace = bad.clone();
        let x = e.save(&i).unwrap_err();
        assert_eq!((x.code, x.detail.as_deref()), (ErrorCode::EConfig, Some("workspace_not_allowed")), "{bad:?}");
    }
    assert_eq!(e.st.tasks.list(true).unwrap().len(), 0, "nothing is stored when validation fails");
}

#[test]
fn model_and_skill_names_are_checked() {
    let e = env();
    let mut i = e.input();
    i.model = Some("claude opus; rm".into());
    assert_eq!(e.save(&i).unwrap_err().code, ErrorCode::EConfig);
    i.model = Some("claude-opus-5-5".into());
    for bad in ["../secret", "Bad Name", "missing-skill"] {
        i.skill = Some(bad.into());
        assert_eq!(e.save(&i).unwrap_err().code, ErrorCode::EParse, "{bad}");
    }
    e.st.skills.save_doc("demo", "d", "body").unwrap();
    i.skill = Some("demo".into());
    let t = e.save(&i).unwrap();
    assert_eq!((t.model.as_deref(), t.skill.as_deref()), (Some("claude-opus-5-5"), Some("demo")));
}

/// `vendor/model` names exist on the FPT gateway only; the other backends keep refusing them.
#[test]
fn a_model_name_with_a_slash_is_accepted_for_the_fpt_provider_only() {
    let e = env();
    let mut i = e.input();
    i.model = Some("vendor/Model-1".into());
    let with = |provider, backend| {
        let mut s = e.st.settings();
        (s.provider, s.backend) = (provider, backend);
        e.st.tasks.save_draft(&i, "user", &s, e.st.skills.as_ref()).map(|t| t.model).map_err(|x| x.code)
    };
    assert_eq!(with(Provider::Fpt, Backend::Api), Ok(Some("vendor/Model-1".into())));
    assert_eq!(with(Provider::Anthropic, Backend::Api), Err(ErrorCode::EConfig));
    assert_eq!(with(Provider::Fpt, Backend::ClaudeCode), Err(ErrorCode::EConfig));
}

// ---------------------------------------------------------------- store

#[test]
fn unsafe_ids_are_refused_everywhere() {
    let e = env();
    for bad in ["", "../outside", "..", "a/b", "/etc/passwd", "0A1B2C3D-0000-4000-8000-123456789ABC", "0a1b2c3d-0000-4000-8000-123456789abc/x"] {
        let s = &e.st.tasks;
        let mut i = e.input();
        i.id = Some(bad.into());
        for r in [s.get(bad), s.archive(bad), s.transition(bad, Queued, |_| {}), e.save(&i), submit_task(&e.st, bad), stop_task(&e.st, bad)] {
            assert_eq!(r.unwrap_err().code, ErrorCode::EParse, "{bad:?}");
        }
    }
    assert_eq!(e.st.tasks.get(UNKNOWN_ID).unwrap_err().code, ErrorCode::ENotFound);
}

#[test]
fn a_record_round_trips_and_an_edit_replaces_the_row() {
    let e = env();
    let t = e.save(&e.input()).unwrap();
    assert_eq!(e.st.tasks.get(&t.id).unwrap(), t);
    let mut i = e.input();
    i.id = Some(t.id.clone());
    i.title = "New title".into();
    i.permission = TaskPermission::ReadOnly;
    let u = e.save(&i).unwrap();
    assert_eq!((u.id.as_str(), u.created_at.as_str(), u.title.as_str(), u.permission), (t.id.as_str(), t.created_at.as_str(), "New title", TaskPermission::ReadOnly));
    assert_eq!(TaskStore::new(e.t.path().join("data/agent"), e.st.clock.clone()).get(&t.id).unwrap(), u, "read back by a fresh store");
    assert_eq!(e.db().query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "one row, replaced in place");
}

#[test]
fn a_refused_transition_leaves_the_record_untouched() {
    let e = env();
    let t = e.save(&e.input()).unwrap();
    let before = e.raw(&t.id);
    assert!(e.st.tasks.transition(&t.id, Done, |_| {}).is_err());
    assert_eq!(e.raw(&t.id), before);
}

#[test]
fn only_drafts_can_be_edited() {
    let e = env();
    for s in ALL {
        let mut i = e.input();
        i.id = Some(e.task_in(s).id);
        i.title = "changed".into();
        assert_eq!(e.save(&i).map(|t| t.title).map_err(|x| x.code), if s == Draft { Ok("changed".into()) } else { Err(ErrorCode::EInvalidState) }, "{s:?}");
    }
    let mut i = e.input();
    i.id = Some(UNKNOWN_ID.into());
    assert_eq!(e.save(&i).unwrap_err().code, ErrorCode::ENotFound);
}

#[test]
fn list_is_newest_first_by_instant_and_skips_unreadable_records() {
    let t = tempfile::tempdir().unwrap();
    let now = Arc::new(Mutex::new(Local.with_ymd_and_hms(2026, 3, 1, 10, 0, 0).unwrap()));
    let clock = { let n = now.clone(); Arc::new(move || -> DateTime<Local> { *n.lock().unwrap() }) };
    let store = TaskStore::new(t.path(), clock);
    assert!(store.list(true).unwrap().is_empty(), "nothing yet");
    let e = env();
    let save = |minute: i64| {
        *now.lock().unwrap() = Local.with_ymd_and_hms(2026, 3, 1, 10, 0, 0).unwrap() + chrono::Duration::minutes(minute);
        store.save_draft(&e.input(), "user", &e.st.settings(), e.st.skills.as_ref()).unwrap().id
    };
    let (b, a, c) = (save(10), save(0), save(20));
    let db = rusqlite::Connection::open(t.path().join("hermes.db")).unwrap();
    let put = |id: &str, data: String| db.execute("INSERT INTO tasks (id, data) VALUES (?1, ?2)", rusqlite::params![id, data]).unwrap();
    // `d` is one minute older than `a`, but at UTC+14 its text sorts after the others: instants must be compared.
    let d = UNKNOWN_ID.to_string();
    let mut rec = serde_json::to_value(store.get(&a).unwrap()).unwrap();
    rec["id"] = json!(d);
    let oldest = Local.with_ymd_and_hms(2026, 3, 1, 9, 59, 0).unwrap().with_timezone(&chrono::FixedOffset::east_opt(14 * 3600).unwrap());
    rec["createdAt"] = json!(oldest.to_rfc3339());
    put(&d, rec.to_string());
    // A corrupt record and one whose id inside is not its row id.
    put("11111111-0000-4000-8000-123456789abc", "{".into());
    put("22222222-0000-4000-8000-123456789abc", rec.to_string());
    let ids: Vec<String> = store.list(false).unwrap().into_iter().map(|t| t.id).collect();
    assert_eq!(ids, [c, b, a, d]);
    assert_eq!(store.get("11111111-0000-4000-8000-123456789abc").unwrap_err().code, ErrorCode::EParse);
}

#[test]
fn old_task_files_are_imported_once_and_stay_where_they_are() {
    let e = env();
    let home = e.t.path().join("data/agent");
    std::fs::create_dir_all(home.join("tasks")).unwrap();
    let t = e.save(&e.input()).unwrap();
    let mut rec = serde_json::to_value(&t).unwrap();
    let old_id = "33333333-0000-4000-8000-123456789abc";
    rec["id"] = json!(old_id);
    rec["sessionId"] = json!(format!("task-{old_id}"));
    rec["title"] = json!("From a file");
    let file = home.join("tasks").join(format!("{old_id}.json"));
    std::fs::write(&file, serde_json::to_vec_pretty(&rec).unwrap()).unwrap();
    std::fs::write(home.join("tasks").join("44444444-0000-4000-8000-123456789abc.json"), "{ not json").unwrap();
    let before = std::fs::read(&file).unwrap();
    let fresh = TaskStore::new(&home, e.st.clock.clone());
    assert_eq!(fresh.get(old_id).unwrap().title, "From a file");
    assert_eq!(fresh.get("44444444-0000-4000-8000-123456789abc").unwrap_err().code, ErrorCode::ENotFound, "a corrupt file is skipped");
    assert_eq!(std::fs::read(&file).unwrap(), before, "the file is untouched");
    fresh.archive(old_id).unwrap();
    drop(fresh);
    let again = TaskStore::new(&home, e.st.clock.clone());
    assert!(again.get(old_id).unwrap().archived, "a restart does not import it again over the newer row");
    assert_eq!(e.db().query_row("SELECT COUNT(*) FROM imported_files WHERE name LIKE 'tasks/%'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
}

#[test]
fn archive_hides_a_task_keeps_its_record_and_refuses_active_ones() {
    let e = env();
    for s in ALL {
        let t = e.task_in(s);
        let r = e.st.tasks.archive(&t.id);
        if s.is_active() {
            assert_eq!(r.unwrap_err().code, ErrorCode::EInvalidState, "{s:?}");
            continue;
        }
        assert!(r.unwrap().archived);
        assert!(e.st.tasks.list(false).unwrap().iter().all(|x| x.id != t.id));
        assert!(e.st.tasks.list(true).unwrap().iter().any(|x| x.id == t.id));
        assert!(e.raw(&t.id).contains(&t.id), "the record is still stored");
        assert_eq!(submit_task(&e.st, &t.id).unwrap_err().code, ErrorCode::EInvalidState, "an archived task does not run");
    }
}

#[test]
fn the_stored_json_has_exactly_the_contract_fields_so_no_secret_can_be_in_it() {
    let e = env();
    let t = e.save(&e.input()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&e.raw(&t.id)).unwrap();
    let expected = json!({
        "id": t.id, "sessionId": format!("task-{}", t.id), "title": "Title", "request": "Do it", "doneWhen": null,
        "workspace": e.workspace, "model": null, "skill": null, "permission": "edit",
        "limits": {"maxRounds": 25, "maxMinutes": 120, "maxTokens": 500000},
        "status": "draft", "waiting": null, "runId": null, "rounds": 0, "tokensIn": 0, "tokensOut": 0,
        "cacheRead": 0, "cacheCreated": 0,
        "createdAt": t.created_at, "startedAt": null, "finishedAt": null, "stopReason": null, "finalText": null,
        "archived": false, "source": "user", "branchMode": "current", "branch": null, "worktree": null
    });
    assert_eq!(v, expected);
    assert_eq!(serde_json::to_value([TaskPermission::ReadOnly, TaskPermission::EditAndRun]).unwrap(), json!(["read_only", "edit_and_run"]));
    let i: TaskInput = serde_json::from_value(json!({"title":"t","request":"r","workspace":"/w","permission":"read_only","limits":{"maxRounds":5}})).unwrap();
    assert_eq!(i.limits, Some(TaskLimits { max_rounds: 5, ..Default::default() }));
}

#[test]
fn a_record_stored_before_the_branch_setting_loads_as_the_current_branch() {
    let e = env();
    let t = e.save(&e.input()).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&e.raw(&t.id)).unwrap();
    for k in ["branchMode", "branch", "worktree"] {
        assert!(v.as_object_mut().unwrap().remove(k).is_some());
    }
    e.set_raw(&t.id, &v.to_string());
    let old = e.st.tasks.get(&t.id).unwrap();
    assert_eq!((old.branch_mode, old.branch), (BranchMode::Current, None));
}

#[test]
fn a_record_stored_before_the_cache_counters_loads_with_zeros() {
    let e = env();
    let t = e.save(&e.input()).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&e.raw(&t.id)).unwrap();
    for k in ["cacheRead", "cacheCreated"] {
        assert!(v.as_object_mut().unwrap().remove(k).is_some());
    }
    v["tokensIn"] = json!(42);
    e.set_raw(&t.id, &v.to_string());
    let old = e.st.tasks.get(&t.id).unwrap();
    assert_eq!((old.tokens_in, old.cache_read, old.cache_created), (42, 0, 0));
}

// ---------------------------------------------------------------- transitions

#[test]
fn transition_table_matches_the_spec_for_every_pair() {
    let allowed = [
        (Draft, Queued), (Failed, Queued), (Stopped, Queued), (Interrupted, Queued), (Done, Queued),
        (Queued, Running), (Waiting, Running), (Running, Waiting), (Running, Done),
        (Running, Failed), (Waiting, Failed),
        (Queued, Stopped), (Running, Stopped), (Waiting, Stopped),
        (Queued, Interrupted), (Running, Interrupted), (Waiting, Interrupted),
    ];
    let e = env();
    for from in ALL {
        for to in ALL {
            let ok = allowed.contains(&(from, to));
            assert_eq!(can_transition(from, to), ok, "{from:?} -> {to:?}");
            let id = e.task_in(from).id;
            assert_eq!(e.st.tasks.transition(&id, to, |_| {}).is_ok(), ok, "store {from:?} -> {to:?}");
            assert_eq!(e.st.tasks.get(&id).unwrap().status, if ok { to } else { from });
        }
    }
}

#[test]
fn a_run_sets_and_a_rerun_resets_the_run_fields() {
    let e = env();
    let s = &e.st.tasks;
    let id = e.task_in(Running).id;
    let waiting = TaskWaiting { kind: TaskWaitingKind::Approval, call_id: "c1".into(), summary: "write a.txt".into(), event: None };
    let w = s.transition(&id, Waiting, |t| { t.waiting = Some(waiting.clone()); t.run_id = Some("r1".into()); t.rounds = 3; t.tokens_in = 9; t.cache_read = 6; t.cache_created = 2; }).unwrap();
    assert_eq!(w.waiting, Some(waiting));
    let started = w.started_at.clone();
    assert!(started.is_some());
    let r = s.transition(&id, Running, |_| {}).unwrap();
    assert_eq!((r.waiting, r.started_at, r.rounds), (None, started, 3));
    let d = s.transition(&id, Stopped, |t| { t.stop_reason = Some("max_rounds".into()); t.final_text = Some("ệ".repeat(20_001)); }).unwrap();
    assert!(d.finished_at.is_some());
    assert_eq!(d.final_text.unwrap().chars().count(), 20_000);
    let q = submit_task(&e.st, &id).unwrap();
    assert_eq!((q.run_id, q.rounds, q.tokens_in, q.started_at, q.finished_at), (None, 0, 0, None, None));
    assert_eq!((q.cache_read, q.cache_created), (0, 0));
    assert_eq!(q.stop_reason.as_deref(), Some("max_rounds"), "kept for the runner until the new run starts");
    let r = s.transition(&id, Running, |_| {}).unwrap();
    assert_eq!((r.stop_reason, r.final_text), (None, None));
}

#[test]
fn startup_marks_active_tasks_interrupted_and_leaves_the_rest() {
    let e = env();
    let before: Vec<TaskRecord> = ALL.iter().map(|s| e.task_in(*s)).collect();
    e.db().execute("INSERT INTO tasks (id, data) VALUES (?1, '{')", [UNKNOWN_ID]).unwrap();
    let st = AppState::new(e.t.path().join("config"), e.t.path().join("data"));
    for b in before {
        let a = st.tasks.get(&b.id).unwrap();
        if b.status.is_active() {
            assert_eq!((a.status, a.stop_reason.as_deref()), (Interrupted, Some("app_closed")), "{:?}", b.status);
        } else {
            assert_eq!(a, b);
        }
    }
}

// ---------------------------------------------------------------- command logic

#[test]
fn submit_checks_the_permission_with_the_cli_backend_and_a_folder_that_is_no_longer_allowed() {
    let e = env();
    let mut shell = e.input();
    shell.permission = TaskPermission::EditAndRun;
    let id = e.save(&shell).unwrap().id;
    e.st.settings.write().unwrap().backend = Backend::ClaudeCode;
    e.st.settings.write().unwrap().shell_enabled = false;
    let refused = |x: hermes_companion_lib::model::CommandError| assert_eq!((x.code, x.detail.as_deref()), (ErrorCode::EConfig, Some(TASK_CLI_NO_SHELL)));
    refused(submit_task(&e.st, &id).unwrap_err());
    refused(e.save(&shell).unwrap_err());
    for permission in [TaskPermission::ReadOnly, TaskPermission::Edit] {
        let mut i = e.input();
        i.permission = permission;
        let ok = e.save(&i).unwrap().id;
        assert_eq!(submit_task(&e.st, &ok).unwrap().status, Queued);
    }
    {
        let mut s = e.st.settings.write().unwrap();
        s.backend = Backend::Api;
        s.allowed_roots.clear();
    }
    assert_eq!(submit_task(&e.st, &id).unwrap_err().detail.as_deref(), Some("workspace_not_allowed"));
    assert_eq!(e.st.tasks.get(&id).unwrap().status, Draft);
}

#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);
impl TaskControl for Recorder {
    fn queued(&self, id: &str) {
        self.0.lock().unwrap().push(format!("queued {id}"));
    }
    fn abort(&self, id: &str) {
        self.0.lock().unwrap().push(format!("abort {id}"));
    }
}

#[test]
fn the_installed_control_hears_about_submit_and_stop() {
    let e = env();
    let rec = Arc::new(Recorder::default());
    assert!(e.st.task_control.set(rec.clone()).is_ok());
    let id = e.save(&e.input()).unwrap().id;
    assert_eq!(submit_task(&e.st, &id).unwrap().status, Queued);
    assert!(submit_task(&e.st, &id).is_err(), "already queued");
    let t = stop_task(&e.st, &id).unwrap();
    assert_eq!((t.status, t.stop_reason.as_deref()), (Stopped, Some("user")));
    assert_eq!(stop_task(&e.st, &id).unwrap_err().code, ErrorCode::EInvalidState);
    assert_eq!(*rec.0.lock().unwrap(), [format!("queued {id}"), format!("abort {id}")]);
}

#[test]
fn stop_all_stops_only_active_tasks_queued_ones_first() {
    let e = env();
    let rec = Arc::new(Recorder::default());
    assert!(e.st.task_control.set(rec.clone()).is_ok());
    let tasks: Vec<TaskRecord> = ALL.iter().map(|s| e.task_in(*s)).collect();
    assert_eq!(stop_all_tasks(&e.st).unwrap(), 3);
    for b in &tasks {
        let a = e.st.tasks.get(&b.id).unwrap();
        assert_eq!(a.status, if b.status.is_active() { Stopped } else { b.status });
    }
    let queued = tasks.iter().find(|t| t.status == Queued).unwrap();
    assert_eq!(rec.0.lock().unwrap()[0], format!("abort {}", queued.id));
    assert_eq!(stop_all_tasks(&e.st).unwrap(), 0);
}

// ---------------------------------------------------------------- git overview of a task's folder

#[tokio::test]
async fn the_git_overview_follows_the_task_folder_and_the_allowed_folders() {
    use hermes_companion_lib::commands::tasks::git_overview_of_task;
    let e = env();
    let t = e.save(&e.input()).unwrap();
    // A folder that is no repository is an answer, not an error.
    let ov = git_overview_of_task(&e.st, &t.id).await.unwrap();
    if ov.git_missing {
        return; // no git on this machine
    }
    assert!(!ov.is_repo);
    let run = |args: &[&str]| {
        let o = std::process::Command::new("git").args(["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "init.defaultBranch=main"]).args(args).current_dir(&e.workspace).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    run(&["init", "-q"]);
    std::fs::write(PathBuf::from(&e.workspace).join("x.txt"), "x").unwrap();
    let ov = git_overview_of_task(&e.st, &t.id).await.unwrap();
    assert!(ov.is_repo);
    assert_eq!(ov.changes.iter().map(|c| (c.status.as_str(), c.path.as_str())).collect::<Vec<_>>(), [("??", "x.txt")]);
    // Unknown task, malformed id, and a folder that is no longer allowed are refused.
    assert_eq!(git_overview_of_task(&e.st, UNKNOWN_ID).await.unwrap_err().code, ErrorCode::ENotFound);
    assert_eq!(git_overview_of_task(&e.st, "../x").await.unwrap_err().code, ErrorCode::EParse);
    e.st.settings.write().unwrap().allowed_roots.clear();
    let gone = git_overview_of_task(&e.st, &t.id).await.unwrap_err();
    assert_eq!((gone.code, gone.detail.as_deref()), (ErrorCode::EConfig, Some("workspace_not_allowed")));
}
