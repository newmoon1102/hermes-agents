//! Pure stream-json parser: one stdout line in, zero or more `AgentEvent`s out.

use crate::agent::{AgentEvent, EVENT_OUTPUT_CAP};
use crate::model::*;
use serde_json::Value;
use std::collections::HashMap;

pub const LOGIN_HINT: &str = "log in with `claude` in a terminal";

#[derive(Default)]
pub struct CliParser {
    seq: u64,
    /// Partial text deltas were seen for the message in progress (so its final `assistant` text is a duplicate).
    saw_partial: bool,
    cli_session_id: Option<String>,
    saw_result: bool,
    malformed: u32,
    tools: HashMap<String, (String, Value)>,
    final_text: String,
    /// From the `result` event, successful or not.
    num_turns: Option<u32>,
    usage: Option<Value>,
    /// An error `result` that said nothing itself: the reason is usually on stderr, which only `finish` has.
    pending_error: Option<String>,
}

/// Mask anything that looks like an Anthropic key, and the userinfo of URLs
/// (`scheme://user:pass@host` -> `scheme://***@host`, for example a proxy URL with credentials).
pub fn mask_secrets(text: &str) -> String {
    mask_url_userinfo(&mask_api_keys(text))
}

fn mask_url_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>'))
            .unwrap_or(tail.len());
        let (authority, after) = tail.split_at(end);
        match authority.rfind('@') {
            Some(at) => {
                out.push_str("***@");
                out.push_str(&authority[at + 1..]);
            }
            None => out.push_str(authority),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn mask_api_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("sk-ant-") {
        out.push_str(&rest[..i]);
        out.push_str("***");
        let tail = &rest[i..];
        let end = tail.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn cap(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max).collect::<String>() + "\n...[truncated]" }
}

fn looks_like_auth(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    ["authentication", "not logged in", "/login", "invalid api key", "oauth token", "unauthorized", "failed to authenticate", "access token has expired"].iter().any(|w| t.contains(w))
}

/// An error `result` without text: say what stderr said (the last lines), else what the `subtype` means.
fn silent_error(subtype: &str, stderr: &str) -> CommandError {
    if looks_like_auth(stderr) {
        return CommandError::new(ErrorCode::EAuth, format!("Claude Code is not logged in: {LOGIN_HINT}")).with_detail(cap(stderr, 2000));
    }
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let last: String = lines[lines.len().saturating_sub(4)..].join("\n");
    let msg = if !last.is_empty() {
        cap(&last, 800)
    } else {
        match subtype {
            "error_max_turns" => "Claude Code stopped because it reached its limit of steps".to_string(),
            "error_during_execution" => "Claude Code stopped with an error and gave no reason. Try again; if it repeats, run `claude` in a terminal to see the message".to_string(),
            "" => "Claude Code reported an error".to_string(),
            other => format!("Claude Code reported an error ({other})"),
        }
    };
    let e = CommandError::new(ErrorCode::EHttp, msg);
    if subtype.is_empty() { e } else { e.with_detail(format!("subtype: {subtype}")) }
}

fn content_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

impl CliParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cli_session_id(&self) -> Option<&str> {
        self.cli_session_id.as_deref()
    }

    pub fn saw_result(&self) -> bool {
        self.saw_result
    }

    pub fn malformed_lines(&self) -> u32 {
        self.malformed
    }

    /// Next delta sequence number (for notices the runner emits between parsed events).
    pub fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// A stdout line was dropped (for example over the size cap): count it as malformed.
    pub fn count_malformed(&mut self) {
        self.malformed += 1;
    }

    /// Text of the last assistant message (what the model finally said).
    pub fn final_text(&self) -> &str {
        &self.final_text
    }

    /// Model turns reported by the `result` event, if it said so.
    pub fn num_turns(&self) -> Option<u32> {
        self.num_turns
    }

    /// Token usage reported by the `result` event, if any.
    pub fn usage(&self) -> Option<&Value> {
        self.usage.as_ref()
    }

    pub fn feed_line(&mut self, line: &str) -> Vec<AgentEvent> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                self.malformed += 1;
                return Vec::new();
            }
        };
        let mut out = Vec::new();
        match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "system" => {
                if v.get("subtype").and_then(|s| s.as_str()) == Some("init") {
                    if let Some(id) = v.get("session_id").and_then(|s| s.as_str()) {
                        self.cli_session_id = Some(id.to_string());
                    }
                    out.push(AgentEvent::Status(RunState::Streaming));
                }
            }
            "stream_event" => {
                let ev = &v["event"];
                match ev.get("type").and_then(|t| t.as_str()) {
                    Some("message_start") => self.saw_partial = false,
                    Some("content_block_delta") => {
                        if ev["delta"].get("type").and_then(|t| t.as_str()) == Some("text_delta") {
                            if let Some(t) = ev["delta"].get("text").and_then(|t| t.as_str()) {
                                if !t.is_empty() {
                                    self.saw_partial = true;
                                    self.seq += 1;
                                    out.push(AgentEvent::Delta { seq: self.seq, text: mask_secrets(t) });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            "assistant" => {
                let mut text = String::new();
                if let Some(blocks) = v["message"]["content"].as_array() {
                    for b in blocks {
                        match b.get("type").and_then(|t| t.as_str()) {
                            Some("text") => {
                                let t = b.get("text").and_then(|t| t.as_str()).unwrap_or("");
                                text.push_str(t);
                                if !self.saw_partial && !t.is_empty() {
                                    self.seq += 1;
                                    out.push(AgentEvent::Delta { seq: self.seq, text: mask_secrets(t) });
                                }
                            }
                            Some("tool_use") => {
                                let id = b.get("id").and_then(|s| s.as_str()).unwrap_or("").to_string();
                                let name = b.get("name").and_then(|s| s.as_str()).unwrap_or("").to_string();
                                let input = b.get("input").cloned().unwrap_or(Value::Null);
                                self.tools.insert(id.clone(), (name.clone(), input.clone()));
                                out.push(AgentEvent::Tool { call_id: id, name, phase: ToolPhase::Running, input, output: None, is_error: false, agent: None });
                            }
                            _ => {}
                        }
                    }
                }
                if !text.is_empty() {
                    self.final_text = text;
                }
                self.saw_partial = false;
            }
            "user" => {
                if let Some(blocks) = v["message"]["content"].as_array() {
                    for b in blocks {
                        if b.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
                            continue;
                        }
                        let id = b.get("tool_use_id").and_then(|s| s.as_str()).unwrap_or("").to_string();
                        let is_error = b.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
                        let (name, input) = self.tools.get(&id).cloned().unwrap_or((String::new(), Value::Null));
                        let output = cap(&mask_secrets(&content_text(&b["content"])), EVENT_OUTPUT_CAP);
                        out.push(AgentEvent::Tool {
                            call_id: id,
                            name,
                            phase: if is_error { ToolPhase::Error } else { ToolPhase::Done },
                            input,
                            output: Some(output),
                            is_error,
                            agent: None,
                        });
                    }
                }
            }
            "result" => {
                self.saw_result = true;
                if let Some(id) = v.get("session_id").and_then(|s| s.as_str()) {
                    self.cli_session_id = Some(id.to_string());
                }
                self.num_turns = v.get("num_turns").and_then(|n| n.as_u64()).and_then(|n| u32::try_from(n).ok());
                self.usage = v.get("usage").cloned().filter(|u| !u.is_null());
                let mut text = mask_secrets(v.get("result").and_then(|r| r.as_str()).unwrap_or(""));
                if v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false) {
                    if text.is_empty() {
                        // Newer CLIs list the reasons in `errors`.
                        let listed: Vec<&str> = v.get("errors").and_then(|e| e.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
                        text = mask_secrets(&listed.join("; "));
                    }
                    if text.is_empty() {
                        // Nothing to say yet: the CLI prints the reason on stderr (for example "No conversation found
                        // with session ID"), which `finish` has. Report it there.
                        let subtype = v.get("subtype").and_then(|s| s.as_str()).unwrap_or("");
                        self.pending_error = Some(subtype.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(60).collect());
                    } else {
                        let e = if looks_like_auth(&text) {
                            CommandError::new(ErrorCode::EAuth, format!("Claude Code is not logged in: {LOGIN_HINT}")).with_detail(cap(&text, 2000))
                        } else {
                            CommandError::new(ErrorCode::EHttp, cap(&text, 2000))
                        };
                        out.push(AgentEvent::Error(e));
                    }
                } else {
                    if !text.is_empty() && self.final_text.is_empty() {
                        self.final_text = text;
                    }
                    out.push(AgentEvent::Done { session_id: String::new(), stop_reason: "end_turn".into(), rounds: 1, usage: self.usage.clone() });
                }
            }
            _ => {}
        }
        out
    }

    /// Call once stdout is closed: a process that ended without a `result` event is a protocol error.
    pub fn finish(&mut self, stderr_tail: &str) -> Vec<AgentEvent> {
        if self.saw_result {
            return match self.pending_error.take() {
                Some(subtype) => vec![AgentEvent::Error(silent_error(&subtype, &mask_secrets(stderr_tail.trim())))],
                None => Vec::new(),
            };
        }
        let tail = mask_secrets(stderr_tail.trim());
        let mut e = CommandError::new(ErrorCode::EProtocol, "Claude Code CLI ended without a result");
        if looks_like_auth(&tail) {
            e = CommandError::new(ErrorCode::EAuth, format!("Claude Code is not logged in: {LOGIN_HINT}"));
        }
        if !tail.is_empty() {
            e = e.with_detail(tail);
        }
        vec![AgentEvent::Error(e)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_deltas_then_assistant_text_emit_once() {
        let mut p = CliParser::new();
        let mut evs = Vec::new();
        for l in [
            r#"{"type":"system","subtype":"init","session_id":"s-1"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start"}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hel"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"lo"}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hello"}]}}"#,
        ] {
            evs.extend(p.feed_line(l));
        }
        let texts: Vec<String> = evs.iter().filter_map(|e| if let AgentEvent::Delta { text, .. } = e { Some(text.clone()) } else { None }).collect();
        assert_eq!(texts, ["Hel", "lo"]);
        assert_eq!(p.cli_session_id(), Some("s-1"));
    }

    #[test]
    fn malformed_lines_are_counted_not_fatal() {
        let mut p = CliParser::new();
        assert!(p.feed_line("not json").is_empty());
        assert!(p.feed_line(r#"{"type":"hook_started"}"#).is_empty());
        assert_eq!(p.malformed_lines(), 1);
        assert!(!p.saw_result());
    }

    #[test]
    fn keys_are_masked() {
        assert_eq!(mask_secrets("bad sk-ant-abc123_x here"), "bad *** here");
    }

    #[test]
    fn f5_url_userinfo_is_masked() {
        assert_eq!(mask_secrets("connect http://user:pw@proxy:8080 failed"), "connect http://***@proxy:8080 failed");
        assert_eq!(mask_secrets("https://u:p%40ss@h.example/path?x=a@b"), "https://***@h.example/path?x=a@b");
        assert_eq!(mask_secrets("a://x:y@h1 b://z@h2\nhttp://plain.host/p"), "a://***@h1 b://***@h2\nhttp://plain.host/p");
        assert_eq!(mask_secrets("no url here, mail me a@b.c"), "no url here, mail me a@b.c");
        assert_eq!(mask_secrets("sk-ant-abc http://k:v@h"), "*** http://***@h");
    }

    #[test]
    fn f5_error_details_and_result_text_mask_userinfo() {
        let mut p = CliParser::new();
        let evs = p.finish("ProxyError: tunnel via http://alice:s3cret@proxy.corp:3128 refused");
        let AgentEvent::Error(e) = &evs[0] else { panic!() };
        let d = e.detail.clone().unwrap();
        assert!(d.contains("http://***@proxy.corp:3128") && !d.contains("s3cret") && !d.contains("alice"), "{d}");
        let mut p = CliParser::new();
        let evs = p.feed_line(r#"{"type":"result","is_error":true,"result":"fail https://bob:pw123@host/x"}"#);
        let AgentEvent::Error(e) = &evs[0] else { panic!() };
        assert!(!e.message.contains("pw123") && e.message.contains("https://***@host/x"), "{}", e.message);
    }
}
