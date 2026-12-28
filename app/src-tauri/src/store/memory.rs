//! `memories/MEMORY.md` and `memories/USER.md`: `§`-separated entries (see `store::notes`), with the archive
//! and the suggestions that wait for the user.

use super::notes::{self, Note, NoteKind};
use super::{read_text_opt, write_file};
use crate::agent::{MemoryStore, NewSuggestion};
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::util::{rfc3339, Clock};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// File size limits. What one chat is given is limited separately (`notes::SENT_CAP`).
pub const MEMORY_CAP: usize = 32_000;
pub const USER_CAP: usize = 16_000;

pub struct FileMemoryStore {
    dir: PathBuf,
    clock: Clock,
    lock: Mutex<()>,
}

/// "memory"/"user" (tool targets) or "MEMORY"/"USER" (UI names) -> (canonical name, cap).
fn resolve(target: &str) -> CmdResult<(&'static str, usize)> {
    match target {
        "memory" | "MEMORY" => Ok(("MEMORY", MEMORY_CAP)),
        "user" | "USER" => Ok(("USER", USER_CAP)),
        _ => Err(err(ErrorCode::EParse, "memory name must be MEMORY or USER")),
    }
}

impl FileMemoryStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        FileMemoryStore { dir: agent_home.into().join("memories"), clock, lock: Mutex::new(()) }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.md"))
    }

    /// Both documents (MEMORY, USER) for the UI.
    pub fn docs(&self) -> CmdResult<Vec<MemoryDoc>> {
        ["MEMORY", "USER"].iter().map(|n| self.doc(n)).collect()
    }

    pub fn doc(&self, target: &str) -> CmdResult<MemoryDoc> {
        let (name, cap) = resolve(target)?;
        let text = read_text_opt(&self.path(name))?;
        let exists = text.is_some();
        let content = text.unwrap_or_default();
        Ok(MemoryDoc { name: name.to_string(), char_count: content.chars().count() as u32, char_limit: cap as u32, exists, content })
    }

    /// Replace the whole document (user edit): cap -> `ELimit`; existing file is backed up first.
    pub fn save(&self, target: &str, content: &str) -> CmdResult<MemoryDoc> {
        let (name, cap) = resolve(target)?;
        let n = content.chars().count();
        if n > cap {
            return Err(err(ErrorCode::ELimit, format!("{name} would be {n} characters; the limit is {cap}")));
        }
        {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            write_file(&self.path(name), content.as_bytes(), true, &self.clock)?;
        }
        self.doc(name)
    }
}

impl MemoryStore for FileMemoryStore {
    fn read(&self, target: &str) -> CmdResult<String> {
        let (name, _) = resolve(target)?;
        Ok(read_text_opt(&self.path(name))?.unwrap_or_default())
    }

    fn suggest(&self, new: NewSuggestion) -> CmdResult<String> {
        self.add_suggestion(new)
    }

    fn used(&self, refs: &[String]) -> CmdResult<()> {
        self.count_used(refs)
    }

    fn add(&self, target: &str, text: &str) -> CmdResult<String> {
        let (name, cap) = resolve(target)?;
        let text = text.trim();
        if text.is_empty() {
            return Err(err(ErrorCode::EParse, "memory entry is empty"));
        }
        if text.contains('§') {
            return Err(err(ErrorCode::EParse, "memory entry must not contain '§'"));
        }
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let path = self.path(name);
        let cur = read_text_opt(&path)?.unwrap_or_default();
        let next = if cur.trim().is_empty() { text.to_string() } else { format!("{}\n§\n{}", cur.trim_end(), text) };
        let n = next.chars().count();
        if n > cap {
            return Err(err(ErrorCode::ELimit, format!("{} memory would exceed {cap} characters", name.to_lowercase())));
        }
        // Append-only change: atomic write, no backup copy per entry.
        write_file(&path, next.as_bytes(), false, &self.clock)?;
        Ok(format!("Saved to {} memory ({n} of {cap} characters used).", name.to_lowercase()))
    }
}

/// A memory the agent proposed; nothing uses it until the user saves it. Decided ones stay, with their status.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub id: String,
    pub created: String,
    pub kind: NoteKind,
    #[serde(default)]
    pub scope: Option<String>,
    pub text: String,
    pub why: String,
    /// The text of the note this one replaces.
    #[serde(default)]
    pub replaces: Option<String>,
    /// Further notes the new one takes the place of (a merge).
    #[serde(default)]
    pub also_replaces: Vec<String>,
    #[serde(default)]
    pub from: Option<String>,
    /// "pending", "saved" or "rejected".
    pub status: String,
}

/// Most suggestions that may wait at once.
pub const PENDING_CAP: usize = 30;

impl FileMemoryStore {
    fn now_date(&self) -> String {
        rfc3339(&(self.clock)()).chars().take(10).collect()
    }

    fn content(&self, name: &str) -> CmdResult<String> {
        Ok(read_text_opt(&self.path(name))?.unwrap_or_default())
    }

    /// Notes in use (MEMORY then USER).
    pub fn active_notes(&self) -> CmdResult<Vec<Note>> {
        let mut v = notes::parse("MEMORY", &self.content("MEMORY")?);
        v.extend(notes::parse("USER", &self.content("USER")?));
        Ok(v)
    }

    pub fn archived_notes(&self) -> CmdResult<Vec<Note>> {
        Ok(notes::parse("ARCHIVE", &self.content("ARCHIVE")?))
    }

    fn write_entries(&self, name: &str, entries: &[String], backup: bool) -> CmdResult<()> {
        let next = entries.join("\n§\n");
        if let Ok((_, cap)) = resolve(name) {
            let n = next.chars().count();
            if n > cap {
                return Err(err(ErrorCode::ELimit, format!("{} memory would exceed {cap} characters", name.to_lowercase())));
            }
        }
        write_file(&self.path(name), next.as_bytes(), backup, &self.clock)
    }

    fn append_locked(&self, note: &Note) -> CmdResult<()> {
        let mut entries = notes::raw_entries(&self.content(&note.file)?);
        entries.push(notes::render(note, false));
        self.write_entries(&note.file, &entries, false)
    }

    /// Move the entry with `id` to ARCHIVE.md (written there first, so it is never only in memory).
    fn archive_locked(&self, id: &str) -> CmdResult<()> {
        for name in ["MEMORY", "USER"] {
            let mut entries = notes::raw_entries(&self.content(name)?);
            if let Some(i) = entries.iter().position(|r| notes::parse_entry(name, r).id == id) {
                let note = notes::parse_entry(name, &entries[i]);
                let mut kept = notes::raw_entries(&self.content("ARCHIVE")?);
                kept.push(notes::render(&note, true));
                self.write_entries("ARCHIVE", &kept, false)?;
                entries.remove(i);
                return self.write_entries(name, &entries, true);
            }
        }
        Err(err(ErrorCode::ENotFound, "that note is not there any more; reload"))
    }

    /// A new note written by the user.
    pub fn create_note(&self, kind: NoteKind, scope: Option<String>, text: &str, source: &str, from: Option<String>) -> CmdResult<()> {
        let text = notes::check_text(text)?.to_string();
        let note = Note { id: String::new(), reference: String::new(), file: kind.file().into(), kind, scope, added: Some(self.now_date()), source: Some(source.into()), from, text };
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.append_locked(&note)
    }

    /// Change a note in place (same file, same date and source).
    pub fn edit_note(&self, id: &str, kind: NoteKind, scope: Option<String>, text: &str) -> CmdResult<()> {
        let text = notes::check_text(text)?.to_string();
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        for name in ["MEMORY", "USER"] {
            let mut entries = notes::raw_entries(&self.content(name)?);
            if let Some(i) = entries.iter().position(|r| notes::parse_entry(name, r).id == id) {
                let old = notes::parse_entry(name, &entries[i]);
                entries[i] = notes::render(&Note { kind, scope, text, ..old }, false);
                return self.write_entries(name, &entries, true);
            }
        }
        Err(err(ErrorCode::ENotFound, "that note is not there any more; reload"))
    }

    pub fn archive_note(&self, id: &str) -> CmdResult<()> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.archive_locked(id)
    }

    /// Bring an archived note back into its file.
    pub fn restore_note(&self, id: &str) -> CmdResult<()> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut kept = notes::raw_entries(&self.content("ARCHIVE")?);
        let i = kept
            .iter()
            .position(|r| notes::parse_entry("ARCHIVE", r).id == id)
            .ok_or_else(|| err(ErrorCode::ENotFound, "that note is not in the archive; reload"))?;
        let mut note = notes::parse_entry("ARCHIVE", &kept[i]);
        if note.file != "USER" {
            note.file = "MEMORY".into();
        }
        self.append_locked(&note)?;
        kept.remove(i);
        self.write_entries("ARCHIVE", &kept, true)
    }

    /// How often answers said they relied on each note, by ref.
    pub fn usage(&self) -> CmdResult<BTreeMap<String, u32>> {
        match read_text_opt(&self.dir.join("usage.json"))? {
            Some(t) => Ok(serde_json::from_str(&t).unwrap_or_default()),
            None => Ok(BTreeMap::new()),
        }
    }

    /// Count the notes an answer named; refs that are no note in use are ignored.
    pub fn count_used(&self, refs: &[String]) -> CmdResult<()> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let known = self.active_notes()?;
        let mut usage = self.usage()?;
        let mut changed = false;
        for r in refs.iter().filter(|r| known.iter().any(|n| &n.reference == *r)) {
            *usage.entry(r.clone()).or_default() += 1;
            changed = true;
        }
        if !changed {
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(&usage).map_err(|e| err(ErrorCode::EParse, e.to_string()))?;
        write_file(&self.dir.join("usage.json"), &json, false, &self.clock)
    }

    /// The system prompt addition of a Claude Code CLI run, as a file (the CLI reads it; a `.cmd` launcher could not
    /// take it as an argument, and the process list would show it). Named by content, so runs never overwrite
    /// each other's.
    pub fn cli_prompt_file(&self, content: &str) -> CmdResult<PathBuf> {
        let path = self.dir.join("cli").join(format!("{}.md", &crate::util::sha256_hex(content.as_bytes())[..16]));
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        if read_text_opt(&path)?.as_deref() != Some(content) {
            write_file(&path, content.as_bytes(), false, &self.clock)?;
        }
        Ok(path)
    }

    /// Keys of the clean-up hints the user does not want to see again.
    pub fn dismissed(&self) -> CmdResult<Vec<String>> {
        match read_text_opt(&self.dir.join("dismissed.json"))? {
            Some(t) => Ok(serde_json::from_str(&t).unwrap_or_default()),
            None => Ok(Vec::new()),
        }
    }

    pub fn dismiss(&self, key: &str) -> CmdResult<()> {
        if key.len() != 16 || !key.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(err(ErrorCode::EParse, "unknown hint"));
        }
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.dismissed()?;
        if !all.iter().any(|k| k == key) {
            all.push(key.to_string());
        }
        let json = serde_json::to_vec_pretty(&all).map_err(|e| err(ErrorCode::EParse, e.to_string()))?;
        write_file(&self.dir.join("dismissed.json"), &json, false, &self.clock)
    }

    pub fn suggestions(&self) -> CmdResult<Vec<Suggestion>> {
        match read_text_opt(&self.dir.join("pending.json"))? {
            Some(t) => serde_json::from_str(&t).map_err(|e| err(ErrorCode::EParse, format!("pending.json: {e}"))),
            None => Ok(Vec::new()),
        }
    }

    fn write_suggestions(&self, v: &[Suggestion]) -> CmdResult<()> {
        let json = serde_json::to_vec_pretty(v).map_err(|e| err(ErrorCode::EParse, e.to_string()))?;
        write_file(&self.dir.join("pending.json"), &json, false, &self.clock)
    }

    /// Keep a proposed memory until the user decides. Returns its id.
    pub fn add_suggestion(&self, new: NewSuggestion) -> CmdResult<String> {
        let text = notes::check_text(&new.text)?.to_string();
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.suggestions()?;
        let active = self.active_notes()?;
        for old in new.replaces.iter().chain(&new.also_replaces) {
            if !active.iter().any(|n| n.text == old.trim()) {
                return Err(err(ErrorCode::ENotFound, "replaces must be the exact text of a note you were given"));
            }
        }
        if active.iter().any(|n| n.text == text && n.scope == new.scope) {
            return Err(err(ErrorCode::EInvalidState, "that is already remembered"));
        }
        // A rejected text is not asked again.
        if all.iter().any(|s| s.text == text && s.scope == new.scope && s.status != "saved") {
            return Err(err(ErrorCode::EInvalidState, "that was already suggested; do not ask again"));
        }
        if all.iter().filter(|s| s.status == "pending").count() >= PENDING_CAP {
            return Err(err(ErrorCode::ELimit, "too many suggestions wait for the user already"));
        }
        let id = uuid::Uuid::new_v4().simple().to_string()[..16].to_string();
        all.push(Suggestion {
            id: id.clone(),
            created: rfc3339(&(self.clock)()),
            kind: new.kind,
            scope: new.scope,
            text,
            why: new.why.trim().chars().take(300).collect(),
            replaces: new.replaces.map(|r| r.trim().to_string()),
            also_replaces: new.also_replaces.iter().map(|r| r.trim().to_string()).collect(),
            from: new.from,
            status: "pending".into(),
        });
        self.write_suggestions(&all)?;
        Ok(id)
    }

    /// The user's answer. `changed` carries the text, kind and scope as the user edited them.
    /// `from` is the title of the chat the suggestion came from (the suggestion only holds its id).
    pub fn decide(&self, id: &str, save: bool, changed: Option<(NoteKind, Option<String>, String)>, from: Option<String>) -> CmdResult<()> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.suggestions()?;
        let s = all
            .iter_mut()
            .find(|s| s.id == id && s.status == "pending")
            .ok_or_else(|| err(ErrorCode::ENotFound, "that suggestion was already decided; reload"))?;
        if save {
            if let Some((kind, scope, text)) = changed {
                (s.kind, s.scope, s.text) = (kind, scope, notes::check_text(&text)?.to_string());
            }
            let note = Note {
                id: String::new(),
                reference: String::new(),
                file: s.kind.file().into(),
                kind: s.kind,
                scope: s.scope.clone(),
                added: Some(self.now_date()),
                source: Some("suggestion".into()),
                from,
                text: s.text.clone(),
            };
            // The new note first: when the file is full, the old one stays where it is.
            self.append_locked(&note)?;
            for old in s.replaces.iter().chain(&s.also_replaces) {
                if let Some(o) = self.active_notes()?.iter().find(|n| &n.text == old && n.text != note.text) {
                    self.archive_locked(&o.id)?;
                }
            }
        }
        s.status = if save { "saved" } else { "rejected" }.into();
        self.write_suggestions(&all)
    }
}
