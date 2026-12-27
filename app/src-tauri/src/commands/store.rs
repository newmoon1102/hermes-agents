//! Sessions, memory, skills and schedules commands (file-backed, see `crate::store`).

use crate::audit::AuditLog;
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::state::AppState;
use crate::store::schedules::validate_schedule_id;
use crate::store::sessions::flatten;
use crate::util::{rfc3339, sha256_hex};
use tauri::{AppHandle, State};

pub const SESSIONS_CAP: usize = 500;

#[tauri::command]
pub async fn sessions_list(state: State<'_, AppState>, query: Option<String>) -> Result<Vec<SessionSummary>, CommandError> {
    let mut v = state.sessions.list()?;
    if let Some(q) = query.as_deref().map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty()) {
        v.retain(|s| s.title.to_lowercase().contains(&q));
    }
    v.truncate(SESSIONS_CAP);
    Ok(v)
}

#[tauri::command]
pub async fn session_get(state: State<'_, AppState>, session_id: String) -> Result<SessionView, CommandError> {
    let f = state.sessions.get(&session_id)?.ok_or_else(|| err(ErrorCode::ENotFound, "session not found"))?;
    Ok(flatten(&f))
}

fn refuse_while_running(state: &AppState, session_id: &str) -> CmdResult<()> {
    if super::agent::session_busy(&state.runs.lock().unwrap_or_else(|p| p.into_inner()), session_id) {
        return Err(err(ErrorCode::EBusy, "the chat is running; stop it first"));
    }
    Ok(())
}

/// User-invoked rename: audit-logged like the other user edits.
#[tauri::command]
pub async fn session_rename(state: State<'_, AppState>, session_id: String, title: String) -> Result<SessionSummary, CommandError> {
    refuse_while_running(&state, &session_id)?;
    let s = state.sessions.rename(&session_id, &title)?;
    let path = state.sessions.db_path();
    audit_user_edit(&state, &path, &s.title, format!("chat {} renamed", s.id))?;
    Ok(s)
}

/// "Delete" of a chat: it leaves the lists but its data stays in the database (the app never deletes data).
#[tauri::command]
pub async fn session_archive(state: State<'_, AppState>, session_id: String) -> Result<(), CommandError> {
    refuse_while_running(&state, &session_id)?;
    state.sessions.archive(&session_id)?;
    let path = state.sessions.db_path();
    audit_user_edit(&state, &path, "archived", format!("chat {session_id} removed from the lists (data kept)"))?;
    Ok(())
}

#[tauri::command]
pub async fn memory_get(state: State<'_, AppState>) -> Result<Vec<MemoryDoc>, CommandError> {
    state.memory.docs()
}

/// User-invoked edits need no approval card; they are audit-logged (action `settings_change`).
fn audit_user_edit(state: &AppState, target: &std::path::Path, text: &str, message: String) -> CmdResult<()> {
    let mut e = AuditLog::entry(AuditAction::SettingsChange, rfc3339(&(state.clock)()));
    e.target_path = Some(target.to_string_lossy().to_string());
    e.hash_after = Some(sha256_hex(text.as_bytes()));
    e.message = Some(message);
    state.audit.append(&e)
}

#[tauri::command]
pub async fn memory_save(state: State<'_, AppState>, name: String, content: String) -> Result<MemoryDoc, CommandError> {
    let doc = state.memory.save(&name, &content)?;
    let path = state.agent_home.join("memories").join(format!("{}.md", doc.name));
    audit_user_edit(&state, &path, &content, format!("memory {} saved ({} chars)", doc.name, doc.char_count))?;
    Ok(doc)
}

#[tauri::command]
pub async fn skills_list(state: State<'_, AppState>) -> Result<Vec<SkillInfo>, CommandError> {
    state.skills.infos()
}

#[tauri::command]
pub async fn skill_get(state: State<'_, AppState>, name: String) -> Result<SkillDoc, CommandError> {
    state.skills.doc(&name)
}

#[tauri::command]
pub async fn skill_save(state: State<'_, AppState>, name: String, description: String, body: String) -> Result<SkillDoc, CommandError> {
    let doc = state.skills.save_doc(&name, &description, &body)?;
    audit_user_edit(&state, std::path::Path::new(&doc.path), &doc.body, format!("skill '{}' saved", doc.name))?;
    Ok(doc)
}

/// Skills whose name, description or SKILL.md text contains the query.
#[tauri::command]
pub async fn skills_search(state: State<'_, AppState>, query: String) -> Result<Vec<SkillHit>, CommandError> {
    state.skills.search(&query)
}

/// "Delete" of a skill: the folder moves to `skills-archive/` (kept on disk); audit-logged.
#[tauri::command]
pub async fn skill_archive(state: State<'_, AppState>, name: String) -> Result<(), CommandError> {
    let from = state.skills.skill_dir(&name)?;
    let to = state.skills.archive(&name)?;
    audit_user_edit(&state, &from, "archived", format!("skill '{name}' removed from the list; folder kept at {}", to.display()))?;
    Ok(())
}

/// Install a skill package (.md / .skill / .zip, base64) from the Skills screen. `dry_run` only reports what it contains.
/// Audited (intent then result) before and after the install; the app never deletes anything.
#[tauri::command]
pub async fn skill_import(
    state: State<'_, AppState>,
    file_name: String,
    data_base64: String,
    overwrite: bool,
    dry_run: bool,
) -> Result<SkillImportReport, CommandError> {
    let (skills, audit) = (state.skills.clone(), state.audit.clone());
    tauri::async_runtime::spawn_blocking(move || crate::store::skill_import::run_import(&skills, &audit, &file_name, &data_base64, overwrite, dry_run))
        .await
        .map_err(|e| err(ErrorCode::EIo, format!("import task failed: {e}")))?
}

#[tauri::command]
pub async fn schedules_list(state: State<'_, AppState>) -> Result<Vec<Schedule>, CommandError> {
    state.schedules.list()
}

/// "Delete" of a schedule: it leaves the list and stops running; its data and run results stay in the database. Audit-logged.
#[tauri::command]
pub async fn schedule_archive(state: State<'_, AppState>, id: String) -> Result<(), CommandError> {
    let s = state.schedules.archive(&id)?;
    let path = state.sessions.db_path();
    audit_user_edit(&state, &path, "archived", format!("schedule '{}' ({}) removed from the list and switched off (data kept)", s.name, s.id))?;
    Ok(())
}

#[tauri::command]
pub async fn schedule_save(state: State<'_, AppState>, input: ScheduleInput) -> Result<Schedule, CommandError> {
    state.schedules.save(&input)
}

/// Start the schedule's prompt now as a read-only scheduled run (same recording path as the loop).
/// EBusy while another scheduled run is active.
#[tauri::command]
pub async fn schedule_run_now(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<AgentStarted, CommandError> {
    validate_schedule_id(&id)?;
    let s = state.schedules.get(&id)?;
    if s.archived {
        return Err(err(ErrorCode::ENotFound, "schedule not found"));
    }
    let token = state.scheduler_gate.try_acquire().ok_or_else(|| err(ErrorCode::EBusy, "a scheduled run is already in progress"))?;
    let run = crate::scheduler::launch_scheduled(&app, &s)?; // the token is released if this fails
    let started = run.started.clone();
    let (store, clock) = (state.schedules.clone(), state.clock.clone());
    tauri::async_runtime::spawn(async move {
        let _token = token;
        crate::scheduler::run_and_record(&store, &clock, &s, crate::scheduler::RUN_TIMEOUT, run.finish()).await;
    });
    Ok(started)
}

#[tauri::command]
pub async fn schedule_runs(state: State<'_, AppState>, id: String) -> Result<Vec<ScheduleRun>, CommandError> {
    state.schedules.list_runs(&id)
}

#[tauri::command]
pub async fn schedule_run_read(state: State<'_, AppState>, id: String, file: String) -> Result<String, CommandError> {
    state.schedules.read_run(&id, &file)
}
