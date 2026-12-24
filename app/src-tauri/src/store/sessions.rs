//! `sessions/<id>.json`: `SessionFile` with the Anthropic messages exactly as exchanged.

use super::{ensure_dir, read_text_opt, write_file};
use crate::agent::{validate_session_id, SessionStore};
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::util::Clock;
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

pub struct FileSessionStore {
    dir: PathBuf,
    clock: Clock,
    lock: Mutex<()>,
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

impl FileSessionStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        FileSessionStore { dir: agent_home.into().join("sessions"), clock, lock: Mutex::new(()) }
    }

    fn path(&self, id: &str) -> CmdResult<PathBuf> {
        validate_session_id(id)?;
        Ok(self.dir.join(format!("{id}.json")))
    }

    /// The whole file. `Ok(None)` when it does not exist; a corrupt file is `EParse` and is not touched.
    pub fn get(&self, id: &str) -> CmdResult<Option<SessionFile>> {
        let path = self.path(id)?;
        let Some(text) = read_text_opt(&path)? else { return Ok(None) };
        let f: SessionFile = serde_json::from_str(&text).map_err(|e| err(ErrorCode::EParse, format!("session file {id} is corrupt: {e}")))?;
        if f.id != id {
            return Err(err(ErrorCode::EParse, format!("session file {id} has a different id inside")));
        }
        Ok(Some(f))
    }

    /// Summaries of every readable session (corrupt or foreign files are skipped), newest first.
    pub fn list(&self) -> CmdResult<Vec<SessionSummary>> {
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(crate::model::CommandError::io("list sessions", &e)),
        };
        let mut out: Vec<SessionSummary> = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Some(id) = name.strip_suffix(".json") else { continue };
            if validate_session_id(id).is_err() {
                continue;
            }
            if let Ok(Some(f)) = self.get(id) {
                if f.archived {
                    continue;
                }
                out.push(SessionSummary {
                    id: f.id,
                    title: f.title,
                    created_at: f.created_at,
                    updated_at: f.updated_at,
                    model: f.model,
                    message_count: f.messages.len() as u32,
                });
            }
        }
        let key = |s: &SessionSummary| chrono::DateTime::parse_from_rfc3339(&s.updated_at).map(|d| d.timestamp_millis()).unwrap_or(i64::MIN);
        out.sort_by(|a, b| key(b).cmp(&key(a)).then_with(|| b.updated_at.cmp(&a.updated_at)));
        Ok(out)
    }
}

impl SessionStore for FileSessionStore {
    fn load(&self, id: &str) -> CmdResult<Option<Vec<Value>>> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self.get(id)?.map(|f| f.messages))
    }

    fn save(&self, id: &str, title: &str, model: &str, messages: &[Value]) -> CmdResult<()> {
        self.save_with_cli(id, title, model, messages, None)
    }

    fn load_todos(&self, id: &str) -> CmdResult<Vec<TodoItem>> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self.get(id)?.map(|f| f.todos).unwrap_or_default())
    }

    fn save_todos(&self, id: &str, todos: &[TodoItem]) -> CmdResult<()> {
        let path = self.path(id)?;
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let Some(mut f) = self.get(id)? else {
            return Err(err(ErrorCode::ENotFound, "session does not exist"));
        };
        f.todos = todos.to_vec();
        f.updated_at = crate::util::rfc3339(&(self.clock)());
        let bytes = serde_json::to_vec_pretty(&f).map_err(|e| err(ErrorCode::EIo, format!("serialize session: {e}")))?;
        write_file(&path, &bytes, false, &self.clock)
    }
}

impl FileSessionStore {
    /// Like `SessionStore::save`, plus the CLI conversation id. `None` keeps the id already stored (if any),
    /// so an API-backend save never drops it.
    pub fn save_with_cli(&self, id: &str, title: &str, model: &str, messages: &[Value], cli_session_id: Option<&str>) -> CmdResult<()> {
        self.save_cli_inner(id, title, model, messages, cli_session_id, true)
    }

    /// Forget the stored CLI conversation id (a failed `--resume`): the next CLI run starts a new conversation.
    /// Messages stay untouched. No-op when the session does not exist or has no id.
    pub fn clear_cli_session_id(&self, id: &str) -> CmdResult<()> {
        let Some(f) = self.get(id)? else { return Ok(()) };
        if f.cli_session_id.is_none() {
            return Ok(());
        }
        self.save_cli_inner(id, &f.title, &f.model, &f.messages, None, false)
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
        self.edit_meta(id, |f| {
            f.title = title.clone();
            f.title_custom = true;
        })
    }

    /// Take a chat out of the lists. The file is kept (the app never deletes files); `session_get` still opens it.
    pub fn archive(&self, id: &str) -> CmdResult<()> {
        self.edit_meta(id, |f| f.archived = true).map(|_| ())
    }

    fn edit_meta(&self, id: &str, change: impl FnOnce(&mut SessionFile)) -> CmdResult<SessionSummary> {
        let path = self.path(id)?;
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let Some(mut f) = self.get(id)? else {
            return Err(err(ErrorCode::ENotFound, "session not found"));
        };
        change(&mut f);
        let bytes = serde_json::to_vec_pretty(&f).map_err(|e| err(ErrorCode::EIo, format!("serialize session: {e}")))?;
        write_file(&path, &bytes, false, &self.clock)?;
        Ok(SessionSummary { id: f.id, title: f.title, created_at: f.created_at, updated_at: f.updated_at, model: f.model, message_count: f.messages.len() as u32 })
    }

    fn save_cli_inner(&self, id: &str, title: &str, model: &str, messages: &[Value], cli_session_id: Option<&str>, keep_existing: bool) -> CmdResult<()> {
        let path = self.path(id)?;
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let now = crate::util::rfc3339(&(self.clock)());
        // An existing corrupt file stops the save (EParse) instead of being overwritten.
        let existing = self.get(id)?;
        let created_at = existing.as_ref().map(|f| f.created_at.clone()).unwrap_or_else(|| now.clone());
        let todos = existing.as_ref().map(|f| f.todos.clone()).unwrap_or_default();
        let (title_custom, archived) = existing.as_ref().map(|f| (f.title_custom, f.archived)).unwrap_or((false, false));
        // After compaction the first message is the summary: the title keeps the one the chat already had.
        let compacted = messages.first().map(|m| m.get("role").and_then(|r| r.as_str()) == Some("user") && is_summary_text(&user_text(&m["content"]))).unwrap_or(false);
        let title_out = match (&existing, compacted) {
            (Some(f), _) if f.title_custom && !f.title.trim().is_empty() => f.title.clone(),
            (Some(f), true) if !f.title.trim().is_empty() => f.title.clone(),
            _ => title_from(messages, title),
        };
        let cli = cli_session_id.map(|s| s.to_string()).or_else(|| if keep_existing { existing.and_then(|f| f.cli_session_id) } else { None });
        let file = SessionFile {
            id: id.to_string(),
            title: title_out,
            created_at,
            updated_at: now,
            model: model.to_string(),
            messages: messages.to_vec(),
            cli_session_id: cli,
            todos,
            title_custom,
            archived,
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| err(ErrorCode::EIo, format!("serialize session: {e}")))?;
        ensure_dir(&self.dir)?;
        // Sessions are rewritten after every round: atomic write without a backup copy per round.
        write_file(&path, &bytes, false, &self.clock)
    }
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
