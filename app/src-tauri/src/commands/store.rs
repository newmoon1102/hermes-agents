//! Sessions, memory, skills and schedules commands (file-backed, see `crate::store`).

use crate::audit::AuditLog;
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::store::memory::Suggestion;
use crate::store::notes::{self, Note, NoteKind};
use serde::Serialize;
use crate::state::AppState;
use crate::store::schedules::validate_schedule_id;
use crate::store::tidy::{self, Hint};
use crate::store::sessions::flatten;
use crate::util::{rfc3339, sha256_hex};
use tauri::{AppHandle, State};

pub const SESSIONS_CAP: usize = 500;

#[derive(Debug, Serialize)]
pub struct ListedNote {
    #[serde(flatten)]
    pub note: Note,
    /// Chats in the current workspace are given this note.
    pub sent: bool,
    /// Only the start of it is sent.
    pub cut: bool,
    /// Answers that said they relied on it.
    pub uses: u32,
}

#[derive(Debug, Serialize)]
pub struct MemoryNotes {
    pub notes: Vec<ListedNote>,
    pub archived: Vec<Note>,
    pub pending: Vec<Suggestion>,
    pub used: u32,
    pub budget: u32,
    pub folders: Vec<String>,
    pub inject: bool,
}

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

/// The notes screen: every note, the archive, and the suggestions that wait.
#[tauri::command]
pub async fn memory_notes(state: State<'_, AppState>) -> Result<MemoryNotes, CommandError> {
    let settings = state.settings();
    let roots = settings.allowed_roots.clone();
    let notes = state.memory.active_notes()?;
    let sent = notes::select(&notes, &roots);
    let used = sent.iter().sum::<usize>();
    let usage = state.memory.usage()?;
    let pending = state.memory.suggestions()?.into_iter().filter(|s| s.status == "pending").collect();
    Ok(MemoryNotes {
        notes: notes
            .into_iter()
            .zip(sent)
            .map(|(note, given)| {
                let cut = given > 0 && given < note.text.chars().count();
                let uses = usage.get(&note.reference).copied().unwrap_or(0);
                ListedNote { note, sent: given > 0 && settings.inject_memory, cut, uses }
            })
            .collect(),
        archived: state.memory.archived_notes()?,
        pending,
        used: used as u32,
        budget: notes::SENT_CAP as u32,
        folders: roots,
        inject: settings.inject_memory,
    })
}

fn audit_note(state: &AppState, text: &str, message: String) -> CmdResult<()> {
    audit_user_edit(state, &state.agent_home.join("memories"), text, message)
}

fn note_fields(kind: &str, scope: Option<String>, text: &str) -> CmdResult<(NoteKind, Option<String>)> {
    let kind = NoteKind::parse(kind).ok_or_else(|| err(ErrorCode::EParse, "unknown kind of note"))?;
    if notes::looks_secret(text) {
        return Err(err(ErrorCode::EParse, "a note must not contain a key or password"));
    }
    Ok((kind, scope.filter(|s| !s.trim().is_empty())))
}

/// Add a note (no `id`) or change one.
#[tauri::command]
pub async fn memory_note_save(state: State<'_, AppState>, id: Option<String>, kind: String, scope: Option<String>, text: String) -> Result<(), CommandError> {
    let (kind, scope) = note_fields(&kind, scope, &text)?;
    match &id {
        Some(id) => state.memory.edit_note(id, kind, scope, &text)?,
        None => state.memory.create_note(kind, scope, &text, "user", None)?,
    }
    audit_note(&state, &text, format!("memory note {}", if id.is_some() { "changed" } else { "added" }))
}

/// Out of use (`archived` true) or back into use. The note's text is kept either way.
#[tauri::command]
pub async fn memory_note_archive(state: State<'_, AppState>, id: String, archived: bool) -> Result<(), CommandError> {
    if archived {
        state.memory.archive_note(&id)?;
    } else {
        state.memory.restore_note(&id)?;
    }
    audit_note(&state, &id, format!("memory note {}", if archived { "archived" } else { "restored" }))
}

/// Save or drop a suggestion. `text` (with `kind` and `scope`) is set when the user changed it first.
#[tauri::command]
pub async fn memory_decide(state: State<'_, AppState>, id: String, save: bool, kind: Option<String>, scope: Option<String>, text: Option<String>) -> Result<(), CommandError> {
    let found = state.memory.suggestions()?.into_iter().find(|s| s.id == id);
    let found = found.ok_or_else(|| err(ErrorCode::ENotFound, "no such suggestion"))?;
    let changed = match text {
        Some(text) => {
            let (kind, scope) = note_fields(kind.as_deref().unwrap_or(""), scope, &text)?;
            Some((kind, scope, text))
        }
        None => None,
    };
    let from = found.from.as_deref().and_then(|s| state.sessions.get(s).ok().flatten()).map(|s| s.title).filter(|t| !t.is_empty());
    state.memory.decide(&id, save, changed, from)?;
    audit_note(&state, &found.text, format!("memory suggestion {}", if save { "saved" } else { "rejected" }))
}

/// Clean-up hints and repeated requests.
#[tauri::command]
pub async fn memory_tidy(state: State<'_, AppState>) -> Result<Vec<Hint>, CommandError> {
    let now = (state.clock)();
    let day = |days: i64| rfc3339(&(now - chrono::Duration::days(days))).chars().take(10).collect::<String>();
    let notes = state.memory.active_notes()?;
    let mut hints = tidy::note_hints(&notes, &state.settings().allowed_roots, &state.memory.usage()?, &day(0));
    let scheduled: Vec<String> = state.schedules.list()?.into_iter().map(|s| s.prompt).collect();
    hints.splice(0..0, tidy::repeat_hints(&state.sessions.openings(&day(tidy::REPEAT_DAYS))?, &scheduled));
    Ok(tidy::visible(hints, &state.memory.dismissed()?))
}

#[tauri::command]
pub async fn memory_tidy_dismiss(state: State<'_, AppState>, key: String) -> Result<(), CommandError> {
    state.memory.dismiss(&key)
}

/// Where a suggestion stands, for its card in the chat.
#[tauri::command]
pub async fn memory_suggestion(state: State<'_, AppState>, id: String) -> Result<Option<Suggestion>, CommandError> {
    Ok(state.memory.suggestions()?.into_iter().find(|s| s.id == id))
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

/// The files of a skill, `SKILL.md` first.
#[tauri::command]
pub async fn skill_files(state: State<'_, AppState>, name: String) -> Result<Vec<SkillFile>, CommandError> {
    state.skills.file_list(&name)
}

/// The text of one file of a skill, as stored. `E_PARSE` for a file that is not text, `E_LIMIT` for a large one.
#[tauri::command]
pub async fn skill_file(state: State<'_, AppState>, name: String, path: String) -> Result<String, CommandError> {
    state.skills.view_file(&name, &path)
}

/// Saves the user's edit of a supporting file of a skill (the previous version is kept); audit-logged.
#[tauri::command]
pub async fn skill_file_save(state: State<'_, AppState>, name: String, path: String, content: String) -> Result<(), CommandError> {
    let (target, text) = state.skills.save_file(&name, &path, &content)?;
    audit_user_edit(&state, &target, &text, format!("skill '{name}' file '{path}' saved"))?;
    Ok(())
}

/// Saves the skill as `<name>.skill` where the user picks in the native save dialog (opened from Rust, so the
/// webview needs no dialog or file permission). `None` when the user cancels.
#[tauri::command]
pub async fn skill_export(app: tauri::AppHandle, state: State<'_, AppState>, name: String) -> Result<Option<SkillExportReport>, CommandError> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;
    let export = crate::store::skill_export::build_export(&state.skills, &name)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dlg = app.dialog().file().set_file_name(format!("{name}.skill")).add_filter("Skill", &["skill"]);
    if let Some(w) = app.get_webview_window("main") {
        dlg = dlg.set_parent(&w);
    }
    dlg.save_file(move |f| {
        let _ = tx.send(f);
    });
    let picked = rx.await.map_err(|_| err(ErrorCode::EIo, "save dialog closed unexpectedly"))?;
    let Some(fp) = picked else { return Ok(None) };
    let mut path = fp.into_path().map_err(|e| err(ErrorCode::EIo, format!("invalid picked path: {e}")))?;
    // The dialog asked about replacing only the name it showed, so a name completed here must be new.
    if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("skill")) {
        let mut s = path.into_os_string();
        s.push(".skill");
        path = s.into();
        if path.exists() {
            return Err(err(ErrorCode::EIo, format!("'{}' already exists; choose another name", path.display())));
        }
    }
    std::fs::write(&path, &export.bytes).map_err(|e| CommandError::io("save the skill package", &e))?;
    let mut e = AuditLog::entry(AuditAction::SettingsChange, rfc3339(&(state.clock)()));
    e.target_path = Some(path.to_string_lossy().to_string());
    e.hash_after = Some(sha256_hex(&export.bytes));
    e.message = Some(format!("skill '{name}' exported ({} files, {} bytes)", export.files.len(), export.bytes.len()));
    state.audit.append(&e)?;
    Ok(Some(SkillExportReport { path: path.to_string_lossy().to_string(), size_bytes: export.bytes.len() as u64, files: export.files, warnings: export.warnings }))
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
