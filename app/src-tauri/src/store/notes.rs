//! Memory notes: the `§` entries of MEMORY.md / USER.md, each with an optional hidden header line that says
//! what the note is, where it applies and where it came from. Entries without a header (typed by hand, or
//! written by older versions) are global notes. Nothing is ever dropped: a note that leaves a file is first
//! written to `ARCHIVE.md`, and a decided suggestion stays in `pending.json` with its status.

use crate::model::CommandError;
use crate::util::sha256_hex;
use serde::{Deserialize, Serialize};

/// Characters of note text that one chat is given.
pub const SENT_CAP: usize = 8000;
/// Longest single note.
pub const NOTE_CAP: usize = 2000;
const OPEN: &str = "<!--note ";
const CLOSE: &str = "-->";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteKind {
    Preference,
    #[default]
    Project,
    Lesson,
}

impl NoteKind {
    pub fn parse(s: &str) -> Option<NoteKind> {
        match s {
            "preference" => Some(NoteKind::Preference),
            "project" => Some(NoteKind::Project),
            "lesson" => Some(NoteKind::Lesson),
            _ => None,
        }
    }

    /// Preferences describe the user; everything else is about the work.
    pub fn file(self) -> &'static str {
        match self {
            NoteKind::Preference => "USER",
            _ => "MEMORY",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Header {
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<NoteKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    added: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    /// Only in ARCHIVE.md: the file the note came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    /// Short name of the text, which an answer gives back to say it relied on the note (stays when the note moves).
    #[serde(rename = "ref")]
    pub reference: String,
    /// "MEMORY" or "USER".
    pub file: String,
    pub kind: NoteKind,
    /// A workspace folder, or None for every folder.
    pub scope: Option<String>,
    pub added: Option<String>,
    /// "user", "chat" or "suggestion".
    pub source: Option<String>,
    /// Title of the chat it came from.
    pub from: Option<String>,
    pub text: String,
}

pub fn reference_of(text: &str) -> String {
    sha256_hex(text.trim().as_bytes())[..8].to_string()
}

/// The refs of the `[[memory:ref,ref]]` line an answer ends with (empty when it has none).
pub fn used_refs(answer: &str) -> Vec<String> {
    let last = answer.trim_end().rsplit('\n').next().unwrap_or("").trim();
    let Some(list) = last.strip_prefix("[[memory:").and_then(|l| l.strip_suffix("]]")) else { return Vec::new() };
    let mut out: Vec<String> = list
        .split(',')
        .map(|r| r.trim().trim_start_matches('#').to_string())
        .filter(|r| r.len() == 8 && r.chars().all(|c| c.is_ascii_hexdigit()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The raw entries of a document, trimmed, empty ones left out.
pub fn raw_entries(content: &str) -> Vec<String> {
    content.split('§').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect()
}

/// Parse one entry of `file` ("MEMORY", "USER" or "ARCHIVE").
pub fn parse_entry(file: &str, raw: &str) -> Note {
    let (first, rest) = raw.split_once('\n').unwrap_or((raw, ""));
    let header = first
        .trim()
        .strip_prefix(OPEN)
        .and_then(|h| h.strip_suffix(CLOSE))
        .and_then(|j| serde_json::from_str::<Header>(j).ok());
    let (h, text) = match header {
        Some(h) => (h, rest.trim().to_string()),
        None => (Header::default(), raw.trim().to_string()),
    };
    let file = h.file.clone().unwrap_or_else(|| file.to_string());
    let kind = h.kind.unwrap_or(if file == "USER" { NoteKind::Preference } else { NoteKind::Project });
    let id = sha256_hex(format!("{file}\n{raw}").as_bytes())[..16].to_string();
    let reference = reference_of(&text);
    Note { id, reference, file, kind, scope: h.scope, added: h.added, source: h.source, from: h.from, text }
}

pub fn parse(file: &str, content: &str) -> Vec<Note> {
    raw_entries(content).iter().map(|r| parse_entry(file, r)).filter(|n| !n.text.is_empty()).collect()
}

/// The entry text for a note; `archived` also records its file.
pub fn render(note: &Note, archived: bool) -> String {
    let h = Header {
        kind: Some(note.kind),
        scope: note.scope.clone(),
        added: note.added.clone(),
        source: note.source.clone(),
        from: note.from.clone(),
        file: archived.then(|| note.file.clone()),
    };
    // '>' and '§' are escaped so no value can end the comment or the entry.
    let json = serde_json::to_string(&h).unwrap_or_else(|_| "{}".into()).replace('>', "\\u003e").replace('§', "\\u00a7");
    format!("{OPEN}{json}{CLOSE}\n{}", note.text.trim())
}

pub fn check_text(text: &str) -> Result<&str, CommandError> {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > NOTE_CAP || t.contains('§') || t.starts_with(OPEN) {
        return Err(crate::error::err(
            crate::model::ErrorCode::EParse,
            format!("a note is 1..{NOTE_CAP} characters and must not contain '§'"),
        ));
    }
    Ok(t)
}

/// Text that looks like a key or password, which memory must never keep.
pub fn looks_secret(text: &str) -> bool {
    let re = regex::Regex::new(
        r"(?i)(sk-ant-[a-z0-9_\-]{8,}|sk-[a-z0-9]{20,}|gh[pousr]_[a-z0-9]{20,}|github_pat_[a-z0-9_]{20,}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY|(password|passwd|mật khẩu|api[_ -]?key|secret|token)\s*[:=]\s*\S{6,})",
    );
    re.map(|r| r.is_match(text)).unwrap_or(true)
}

/// Two folder strings name the same folder.
pub fn same_folder(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let t = s.trim_end_matches(['/', '\\']).to_string();
        if cfg!(windows) { t.replace('/', "\\").to_lowercase() } else { t }
    };
    norm(a) == norm(b)
}

pub fn applies(note: &Note, roots: &[String]) -> bool {
    note.scope.as_deref().is_none_or(|s| roots.iter().any(|r| same_folder(r, s)))
}

/// Room kept for preferences, so a long work memory never pushes out what is known about the user.
const PREFERENCE_SHARE: usize = 3000;

/// How many characters of each note a chat in `roots` is given (0: not sent), in the order given. Notes that
/// apply there are taken newest first: preferences up to their share, then anything until `SENT_CAP` is used.
/// A block longer than a note may be (typed into the file by hand) is cut to the room left instead of dropped.
pub fn select(notes: &[Note], roots: &[String]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..notes.len()).filter(|&i| applies(&notes[i], roots)).collect();
    // Newest date first; undated (hand-written) notes count as the oldest, later entries first.
    order.sort_by(|&a, &b| notes[b].added.cmp(&notes[a].added).then(b.cmp(&a)));
    let mut given = vec![0; notes.len()];
    let mut used = 0;
    let len = |i: usize| notes[i].text.chars().count();
    for &i in order.iter().filter(|&&i| notes[i].file == "USER") {
        if used + len(i) <= PREFERENCE_SHARE {
            (given[i], used) = (len(i), used + len(i));
        }
    }
    for &i in &order {
        let room = SENT_CAP - used;
        if given[i] == 0 && (len(i) <= room || (len(i) > NOTE_CAP && room >= 500)) {
            (given[i], used) = (len(i).min(room), used + len(i).min(room));
        }
    }
    given
}
