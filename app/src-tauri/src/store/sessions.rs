//! Sessions live in one SQLite file, `<agent home>/hermes.db`: a `sessions` row per chat and a `messages` row per
//! message (the Anthropic message exactly as exchanged, as JSON). A save writes only the messages that changed.
//! Nothing is ever deleted: a chat is hidden with `archived`, and messages that a compaction drops are marked
//! `live = 0` (the app never deletes data). The old `sessions/<id>.json` files are imported once and left in place.

use crate::agent::{validate_session_id, SessionStore};
use crate::error::{err, CmdResult};
use crate::model::*;
use super::db::{already_imported, db_err, mark_imported};
use crate::util::{sha256_hex, Clock};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub const TITLE_MAX: usize = 80;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFile {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub model: String,
    pub messages: Vec<Value>,
    /// Claude Code CLI conversation id (for `--resume`); absent in files written before the CLI backend existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_session_id: Option<String>,
    /// Last todo list of the agent (`todo_write`); absent in older files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<TodoItem>,
    /// The user renamed the chat: later saves keep this title instead of deriving it from the first message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub title_custom: bool,
    /// The user removed the chat from the lists. The file stays on disk (the app never deletes files).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
}



pub use super::db::DB_FILE;

/// One line of an earlier chat that matched a search.
#[derive(Debug, Clone)]
pub struct ChatHit {
    pub title: String,
    pub date: String,
    pub role: String,
    pub line: String,
}

pub struct SqliteSessionStore {
    home: PathBuf,
    clock: Clock,
    /// Opened (and the old JSON files imported) on first use, so a database problem is an error of that call.
    db: Mutex<Option<Connection>>,
}

/// Session columns without the messages.
struct Meta {
    id: String,
    title: String,
    created_at: String,
    updated_at: String,
    model: String,
    cli_session_id: Option<String>,
    todos: Vec<TodoItem>,
    title_custom: bool,
    archived: bool,
}

const META_COLS: &str = "id, title, created_at, updated_at, model, cli_session_id, todos, title_custom, archived";

fn read_meta(r: &rusqlite::Row<'_>) -> rusqlite::Result<Meta> {
    let todos: String = r.get(6)?;
    Ok(Meta {
        id: r.get(0)?,
        title: r.get(1)?,
        created_at: r.get(2)?,
        updated_at: r.get(3)?,
        model: r.get(4)?,
        cli_session_id: r.get(5)?,
        todos: serde_json::from_str(&todos).unwrap_or_default(),
        title_custom: r.get::<_, i64>(7)? != 0,
        archived: r.get::<_, i64>(8)? != 0,
    })
}

fn meta_of(conn: &Connection, id: &str) -> CmdResult<Option<Meta>> {
    conn.query_row(&format!("SELECT {META_COLS} FROM sessions WHERE id = ?1"), [id], read_meta)
        .optional()
        .map_err(|e| db_err("read session", e))
}

fn count_live(conn: &Connection, id: &str) -> CmdResult<u32> {
    conn.query_row("SELECT COUNT(*) FROM messages WHERE session_id = ?1 AND live = 1", [id], |r| r.get::<_, i64>(0))
        .map(|n| n as u32)
        .map_err(|e| db_err("count messages", e))
}

/// Make the stored messages of `id` equal to `messages`: write what changed, hide what is gone. Never deletes.
fn sync_messages(tx: &rusqlite::Transaction<'_>, id: &str, messages: &[Value]) -> CmdResult<()> {
    let mut stored: HashMap<i64, (String, bool)> = HashMap::new();
    {
        let mut q = tx.prepare("SELECT idx, hash, live FROM messages WHERE session_id = ?1").map_err(|e| db_err("read messages", e))?;
        let rows = q.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? != 0))).map_err(|e| db_err("read messages", e))?;
        for row in rows {
            let (i, h, live) = row.map_err(|e| db_err("read messages", e))?;
            stored.insert(i, (h, live));
        }
    }
    let mut up = tx
        .prepare(
            "INSERT INTO messages (session_id, idx, content, hash, live) VALUES (?1, ?2, ?3, ?4, 1)
             ON CONFLICT(session_id, idx) DO UPDATE SET content = excluded.content, hash = excluded.hash, live = 1",
        )
        .map_err(|e| db_err("write messages", e))?;
    for (i, m) in messages.iter().enumerate() {
        let text = serde_json::to_string(m).map_err(|e| err(ErrorCode::EIo, format!("serialize message: {e}")))?;
        let hash = sha256_hex(text.as_bytes());
        if matches!(stored.get(&(i as i64)), Some((h, true)) if *h == hash) {
            continue;
        }
        up.execute(params![id, i as i64, text, hash]).map_err(|e| db_err("write message", e))?;
    }
    let keep = messages.len() as i64;
    tx.execute("UPDATE messages SET live = 0 WHERE session_id = ?1 AND idx >= ?2 AND live = 1", params![id, keep]).map_err(|e| db_err("hide messages", e))?;
    Ok(())
}

/// Import `<home>/sessions/<id>.json` files that were not imported yet. The files stay where they are.
/// A file that does not parse is skipped (and tried again next start); a session already in the database wins.
fn import_legacy(conn: &mut Connection, home: &std::path::Path, now: &str) -> CmdResult<()> {
    let Ok(rd) = std::fs::read_dir(home.join("sessions")) else { return Ok(()) };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(id) = name.strip_suffix(".json") else { continue };
        if validate_session_id(id).is_err() {
            continue;
        }
        if already_imported(conn, &name)? {
            continue;
        }
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        let Ok(f) = serde_json::from_slice::<SessionFile>(&bytes) else { continue };
        if f.id != id {
            continue;
        }
        let tx = conn.transaction().map_err(|e| db_err("import sessions", e))?;
        let exists: bool = tx.query_row("SELECT COUNT(*) FROM sessions WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).map_err(|e| db_err("import sessions", e))? > 0;
        if !exists {
            let todos = serde_json::to_string(&f.todos).unwrap_or_else(|_| "[]".into());
            tx.execute(
                "INSERT INTO sessions (id, title, created_at, updated_at, model, cli_session_id, todos, title_custom, archived) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![f.id, f.title, f.created_at, f.updated_at, f.model, f.cli_session_id, todos, f.title_custom as i64, f.archived as i64],
            )
            .map_err(|e| db_err("import session", e))?;
            sync_messages(&tx, id, &f.messages)?;
        }
        mark_imported(&tx, &name, &sha256_hex(&bytes), now)?;
        tx.commit().map_err(|e| db_err("import sessions", e))?;
    }
    Ok(())
}

impl SqliteSessionStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        SqliteSessionStore { home: agent_home.into(), clock, db: Mutex::new(None) }
    }

    /// Path of the database file.
    pub fn db_path(&self) -> PathBuf {
        self.home.join(DB_FILE)
    }

    fn open(&self) -> CmdResult<Connection> {
        let mut conn = super::db::open(&self.db_path())?;
        import_legacy(&mut conn, &self.home, &crate::util::rfc3339(&(self.clock)()))?;
        Ok(conn)
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> CmdResult<T>) -> CmdResult<T> {
        let mut g = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if g.is_none() {
            *g = Some(self.open()?);
        }
        f(g.as_mut().expect("opened above"))
    }

    fn now(&self) -> String {
        crate::util::rfc3339(&(self.clock)())
    }

    /// The whole session. `Ok(None)` when it does not exist.
    pub fn get(&self, id: &str) -> CmdResult<Option<SessionFile>> {
        validate_session_id(id)?;
        self.with(|conn| {
            let Some(m) = meta_of(conn, id)? else { return Ok(None) };
            let mut q = conn.prepare("SELECT content FROM messages WHERE session_id = ?1 AND live = 1 ORDER BY idx").map_err(|e| db_err("read messages", e))?;
            let rows = q.query_map([id], |r| r.get::<_, String>(0)).map_err(|e| db_err("read messages", e))?;
            let mut messages = Vec::new();
            for row in rows {
                let text = row.map_err(|e| db_err("read messages", e))?;
                messages.push(serde_json::from_str::<Value>(&text).map_err(|e| err(ErrorCode::EParse, format!("a message of session {id} is corrupt: {e}")))?);
            }
            Ok(Some(SessionFile {
                id: m.id, title: m.title, created_at: m.created_at, updated_at: m.updated_at, model: m.model, messages,
                cli_session_id: m.cli_session_id, todos: m.todos, title_custom: m.title_custom, archived: m.archived,
            }))
        })
    }

    /// Lines of what the user and the agent said in other chats that contain `query` (accent-less typing matches),
    /// newest chat first, at most two per chat. Tool output, attachments and compaction notes are not searched.
    pub fn search(&self, query: &str, skip: &str, limit: usize) -> CmdResult<Vec<ChatHit>> {
        let needle = crate::fold::Needle::new(query);
        let mut hits = Vec::new();
        for s in self.list()?.into_iter().filter(|s| s.id != skip) {
            if hits.len() >= limit {
                break;
            }
            let Some(messages) = self.load(&s.id)? else { continue };
            let mut here = 0;
            'chat: for m in &messages {
                let role = m.get("role").and_then(|r| r.as_str()).unwrap_or("");
                let texts: Vec<&str> = match &m["content"] {
                    Value::String(t) => vec![t.as_str()],
                    Value::Array(blocks) => blocks.iter().filter(|b| block_type(b) == "text").filter_map(|b| b["text"].as_str()).collect(),
                    _ => Vec::new(),
                };
                for text in texts {
                    if text.starts_with(crate::agent::context::SUMMARY_PREFIX.trim_end()) || crate::agent::attachments::marker(text).is_some() {
                        continue;
                    }
                    if let Some(line) = text.lines().find(|l| !l.starts_with("[[memory:") && needle.is_in(l)) {
                        let line: String = line.trim().chars().take(240).collect();
                        hits.push(ChatHit { title: s.title.clone(), date: s.updated_at.chars().take(10).collect(), role: role.to_string(), line });
                        here += 1;
                        if here >= 2 || hits.len() >= limit {
                            break 'chat;
                        }
                    }
                }
            }
        }
        Ok(hits)
    }

    /// The first thing the user typed in each chat touched since `since` (`YYYY-MM-DD`), newest chat first.
    pub fn openings(&self, since: &str) -> CmdResult<Vec<String>> {
        let mut out = Vec::new();
        for s in self.list()?.into_iter().filter(|s| s.updated_at.as_str() >= since).take(200) {
            let Some(messages) = self.load(&s.id)? else { continue };
            let first = messages.iter().find(|m| m["role"] == "user").and_then(|m| match &m["content"] {
                Value::String(t) => Some(t.as_str()),
                Value::Array(blocks) => blocks
                    .iter()
                    .filter(|b| block_type(b) == "text")
                    .filter_map(|b| b["text"].as_str())
                    .find(|t| crate::agent::attachments::marker(t).is_none()),
                _ => None,
            });
            if let Some(t) = first.filter(|t| !t.starts_with(crate::agent::context::SUMMARY_PREFIX.trim_end())) {
                out.push(t.to_string());
            }
        }
        Ok(out)
    }

    /// Summaries of the chats that are not archived, newest first (one query; no messages are read).
    pub fn list(&self) -> CmdResult<Vec<SessionSummary>> {
        self.with(|conn| {
            let mut q = conn
                .prepare(
                    "SELECT s.id, s.title, s.created_at, s.updated_at, s.model,
                            (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id AND m.live = 1)
                     FROM sessions s WHERE s.archived = 0",
                )
                .map_err(|e| db_err("list sessions", e))?;
            let rows = q
                .query_map([], |r| {
                    Ok(SessionSummary { id: r.get(0)?, title: r.get(1)?, created_at: r.get(2)?, updated_at: r.get(3)?, model: r.get(4)?, message_count: r.get::<_, i64>(5)? as u32 })
                })
                .map_err(|e| db_err("list sessions", e))?;
            let mut out: Vec<SessionSummary> = rows.collect::<Result<_, _>>().map_err(|e| db_err("list sessions", e))?;
            let key = |s: &SessionSummary| chrono::DateTime::parse_from_rfc3339(&s.updated_at).map(|d| d.timestamp_millis()).unwrap_or(i64::MIN);
            out.sort_by(|a, b| key(b).cmp(&key(a)).then_with(|| b.updated_at.cmp(&a.updated_at)));
            Ok(out)
        })
    }
}

impl SessionStore for SqliteSessionStore {
    fn load(&self, id: &str) -> CmdResult<Option<Vec<Value>>> {
        Ok(self.get(id)?.map(|f| f.messages))
    }

    fn save(&self, id: &str, title: &str, model: &str, messages: &[Value]) -> CmdResult<()> {
        self.save_with_cli(id, title, model, messages, None)
    }

    fn load_todos(&self, id: &str) -> CmdResult<Vec<TodoItem>> {
        validate_session_id(id)?;
        self.with(|conn| Ok(meta_of(conn, id)?.map(|m| m.todos).unwrap_or_default()))
    }

    fn save_todos(&self, id: &str, todos: &[TodoItem]) -> CmdResult<()> {
        validate_session_id(id)?;
        let json = serde_json::to_string(todos).map_err(|e| err(ErrorCode::EIo, format!("serialize todos: {e}")))?;
        let now = self.now();
        self.with(|conn| {
            let n = conn.execute("UPDATE sessions SET todos = ?2, updated_at = ?3 WHERE id = ?1", params![id, json, now]).map_err(|e| db_err("save todos", e))?;
            if n == 0 {
                return Err(err(ErrorCode::ENotFound, "session does not exist"));
            }
            Ok(())
        })
    }
}

impl SqliteSessionStore {
    /// Like `SessionStore::save`, plus the CLI conversation id. `None` keeps the id already stored (if any),
    /// so an API-backend save never drops it.
    pub fn save_with_cli(&self, id: &str, title: &str, model: &str, messages: &[Value], cli_session_id: Option<&str>) -> CmdResult<()> {
        validate_session_id(id)?;
        let now = self.now();
        self.with(|conn| {
            let existing = meta_of(conn, id)?;
            let created_at = existing.as_ref().map(|f| f.created_at.clone()).unwrap_or_else(|| now.clone());
            let (title_custom, archived) = existing.as_ref().map(|f| (f.title_custom, f.archived)).unwrap_or((false, false));
            // After compaction the first message is the summary: the title keeps the one the chat already had.
            let compacted = messages.first().map(|m| m.get("role").and_then(|r| r.as_str()) == Some("user") && is_summary_text(&user_text(&m["content"]))).unwrap_or(false);
            let title_out = match (&existing, compacted) {
                (Some(f), _) if f.title_custom && !f.title.trim().is_empty() => f.title.clone(),
                (Some(f), true) if !f.title.trim().is_empty() => f.title.clone(),
                _ => title_from(messages, title),
            };
            let cli = cli_session_id.map(|s| s.to_string()).or_else(|| existing.as_ref().and_then(|f| f.cli_session_id.clone()));
            let todos = serde_json::to_string(&existing.map(|f| f.todos).unwrap_or_default()).unwrap_or_else(|_| "[]".into());
            let tx = conn.transaction().map_err(|e| db_err("save session", e))?;
            tx.execute(
                "INSERT INTO sessions (id, title, created_at, updated_at, model, cli_session_id, todos, title_custom, archived)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
                 ON CONFLICT(id) DO UPDATE SET title = excluded.title, updated_at = excluded.updated_at, model = excluded.model, cli_session_id = excluded.cli_session_id",
                params![id, title_out, created_at, now, model, cli, todos, title_custom as i64, archived as i64],
            )
            .map_err(|e| db_err("save session", e))?;
            sync_messages(&tx, id, messages)?;
            tx.commit().map_err(|e| db_err("save session", e))
        })
    }

    /// Forget the stored CLI conversation id (a failed `--resume`): the next CLI run starts a new conversation.
    /// Messages stay untouched. No-op when the session does not exist or has no id.
    pub fn clear_cli_session_id(&self, id: &str) -> CmdResult<()> {
        validate_session_id(id)?;
        self.with(|conn| {
            conn.execute("UPDATE sessions SET cli_session_id = NULL WHERE id = ?1", [id]).map_err(|e| db_err("clear the CLI conversation id", e))?;
            Ok(())
        })
    }

    /// A title the user typed: trimmed, one line, 1..=TITLE_MAX characters, no control characters.
    pub fn clean_title(raw: &str) -> CmdResult<String> {
        let t = raw.trim();
        if t.is_empty() || t.chars().count() > TITLE_MAX || t.chars().any(|c| c.is_control()) {
            return Err(err(ErrorCode::EInvalidState, format!("the title must be 1 to {TITLE_MAX} characters on one line")));
        }
        Ok(t.to_string())
    }

    /// Rename a chat. The messages and `updated_at` stay as they are; later saves keep this title.
    pub fn rename(&self, id: &str, title: &str) -> CmdResult<SessionSummary> {
        let title = Self::clean_title(title)?;
        self.edit_meta(id, |t, c, _| {
            *t = title.clone();
            *c = true;
        })
    }

    /// Take a chat out of the lists. Nothing is deleted; `session_get` still opens it.
    pub fn archive(&self, id: &str) -> CmdResult<()> {
        self.edit_meta(id, |_, _, a| *a = true).map(|_| ())
    }

    fn edit_meta(&self, id: &str, change: impl FnOnce(&mut String, &mut bool, &mut bool)) -> CmdResult<SessionSummary> {
        validate_session_id(id)?;
        self.with(|conn| {
            let Some(mut m) = meta_of(conn, id)? else {
                return Err(err(ErrorCode::ENotFound, "session not found"));
            };
            change(&mut m.title, &mut m.title_custom, &mut m.archived);
            conn.execute("UPDATE sessions SET title = ?2, title_custom = ?3, archived = ?4 WHERE id = ?1", params![id, m.title, m.title_custom as i64, m.archived as i64])
                .map_err(|e| db_err("edit session", e))?;
            let n = count_live(conn, id)?;
            Ok(SessionSummary { id: m.id, title: m.title, created_at: m.created_at, updated_at: m.updated_at, model: m.model, message_count: n })
        })
    }
}

fn user_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .filter(|t| crate::agent::attachments::marker(t).is_none()) // the title is what the user typed
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

/// The synthetic message that compaction puts first is never a title.
fn is_summary_text(t: &str) -> bool {
    t.starts_with(crate::agent::context::SUMMARY_PREFIX.trim_end())
}

/// Title = first non-empty line of the first user text, at most 80 chars; `fallback` if there is none.
pub fn title_from(messages: &[Value], fallback: &str) -> String {
    let first = messages
        .iter()
        .filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
        .map(|m| user_text(&m["content"]))
        .find(|t| !t.trim().is_empty() && !is_summary_text(t))
        .unwrap_or_default();
    let line = first.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let t: String = line.chars().take(TITLE_MAX).collect();
    if !t.is_empty() {
        return t;
    }
    let f: String = fallback.trim().chars().take(TITLE_MAX).collect();
    if f.is_empty() { "New chat".to_string() } else { f }
}


fn block_type(b: &Value) -> &str {
    b.get("type").and_then(|t| t.as_str()).unwrap_or("")
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Flatten API messages for display: text joined, thinking skipped, each `tool_use` paired with the
/// `tool_result` of the same id that follows it.
pub fn flatten(f: &SessionFile) -> SessionView {
    let mut items: Vec<ViewMessage> = Vec::new();
    let mut by_id: HashMap<String, (usize, usize)> = HashMap::new();
    let mut after_summary = false;
    for m in &f.messages {
        let role = m.get("role").and_then(|r| r.as_str()).unwrap_or("");
        let content = &m["content"];
        let was_summary = after_summary;
        after_summary = false;
        let after_summary_prev = was_summary;
        match (role, content) {
            ("user", Value::String(s)) if s.starts_with(crate::agent::context::SUMMARY_PREFIX.trim_end()) => {
                // The agent's own compaction note, not something the user typed.
                let body = s.trim_start_matches(crate::agent::context::SUMMARY_PREFIX.trim_end()).trim().to_string();
                items.push(ViewMessage { role: "user".into(), text: body, tools: vec![], kind: Some("summary".into()), attachments: vec![] });
                after_summary = true;
                continue;
            }
            ("user", Value::String(s)) => items.push(ViewMessage { role: "user".into(), text: s.clone(), tools: vec![], kind: None, attachments: vec![] }),
            ("user", Value::Array(blocks)) => {
                let mut text = String::new();
                let mut files: Vec<ViewAttachment> = Vec::new();
                for b in blocks {
                    match block_type(b) {
                        "text" => {
                            let t = b.get("text").and_then(|t| t.as_str()).unwrap_or("");
                            match crate::agent::attachments::marker(t) {
                                Some((name, kind)) => files.push(ViewAttachment { name, kind }), // shown as a chip, not as text
                                None => text.push_str(t),
                            }
                        }
                        "tool_result" => {
                            let id = b.get("tool_use_id").and_then(|t| t.as_str()).unwrap_or("");
                            if let Some((i, j)) = by_id.get(id).copied() {
                                let t = &mut items[i].tools[j];
                                t.output = Some(result_text(&b["content"]));
                                t.is_error = b.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
                            }
                        }
                        _ => {}
                    }
                }
                if !text.trim().is_empty() || !files.is_empty() {
                    items.push(ViewMessage { role: "user".into(), text, tools: vec![], kind: None, attachments: files });
                }
            }
            ("assistant", Value::String(s)) if after_summary_prev && s == crate::agent::context::ACK => {} // synthetic reply, hidden
            ("assistant", Value::String(s)) => items.push(ViewMessage { role: "assistant".into(), text: s.clone(), tools: vec![], kind: None, attachments: vec![] }),
            ("assistant", Value::Array(blocks)) => {
                let mut text = String::new();
                let mut tools = Vec::new();
                for b in blocks {
                    match block_type(b) {
                        "text" => text.push_str(b.get("text").and_then(|t| t.as_str()).unwrap_or("")),
                        "tool_use" => tools.push(ViewTool {
                            call_id: b.get("id").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                            name: b.get("name").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                            input: b.get("input").cloned().unwrap_or(Value::Null),
                            output: None,
                            is_error: false,
                        }),
                        // Anthropic-run web search: shown as a tool card named web_search; its result block fills the output.
                        "server_tool_use" => tools.push(ViewTool {
                            call_id: b.get("id").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                            name: b.get("name").and_then(|t| t.as_str()).unwrap_or("web_search").to_string(),
                            input: b.get("input").cloned().unwrap_or(Value::Null),
                            output: None,
                            is_error: false,
                        }),
                        "web_search_tool_result" => {
                            let id = b.get("tool_use_id").and_then(|t| t.as_str()).unwrap_or("");
                            // The result of a mixed turn arrives in the next assistant message: look in this
                            // message first, then at the cards of earlier ones.
                            if let Some(t) = tools.iter_mut().find(|t| t.call_id == id) {
                                fill_search(t, &b["content"]);
                            } else if let Some((i, j)) = by_id.get(id).copied() {
                                fill_search(&mut items[i].tools[j], &b["content"]);
                            }
                        }
                        _ => {} // thinking / redacted_thinking and unknown blocks are not shown
                    }
                }
                if text.trim().is_empty() && tools.is_empty() {
                    continue;
                }
                let idx = items.len();
                for (j, t) in tools.iter().enumerate() {
                    by_id.insert(t.call_id.clone(), (idx, j));
                }
                items.push(ViewMessage { role: "assistant".into(), text, tools, kind: None, attachments: vec![] });
            }
            _ => {}
        }
    }
    SessionView { id: f.id.clone(), title: f.title.clone(), created_at: f.created_at.clone(), updated_at: f.updated_at.clone(), model: f.model.clone(), items, todos: f.todos.clone() }
}

/// Fill a web search card from the content of its `web_search_tool_result` (result list or error object).
fn fill_search(t: &mut ViewTool, content: &Value) {
    match content {
        Value::Array(a) => {
            t.output = Some(
                a.iter()
                    .filter_map(|r| Some(format!("{} ({})", r.get("title").and_then(|x| x.as_str()).unwrap_or(""), r.get("url").and_then(|x| x.as_str())?)))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
        other => {
            t.output = Some(format!("search failed: {}", other.get("error_code").and_then(|e| e.as_str()).unwrap_or("unknown")));
            t.is_error = true;
        }
    }
}
