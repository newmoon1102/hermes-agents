//! Anthropic Messages API client (raw HTTP + SSE; there is no official Rust SDK).
//! Talks only to `https://api.anthropic.com`, refuses redirects, and sends the key as a sensitive
//! header. Streams `text_delta` chunks as the same `ChatEvent`s the Hermes client emits.
//! Reference: POST /v1/messages with `stream: true`; events `message_start`,
//! `content_block_delta`, `message_delta`, `message_stop`, `error`, `ping`.

use crate::error::{err, redact, redact_error, CmdResult};
use crate::hermes::client::{ChatEvent, ChatSink};
use crate::hermes::sse::{SseEvent, SseParser};
use crate::model::*;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE};
use serde_json::{json, Value};
use std::time::Duration;

pub const API_BASE: &str = "https://api.anthropic.com";
pub const API_VERSION: &str = "2023-06-01";
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
/// Ceiling for one reply (streaming, so no HTTP timeout concern).
pub const MAX_TOKENS: u32 = 64_000;

#[derive(Debug, Clone)]
pub struct AnthropicConfig {
    pub base: String,
    pub connect_timeout: Duration,
    pub idle_timeout: Duration,
}

impl AnthropicConfig {
    pub fn from_settings(s: &AppSettings) -> Self {
        AnthropicConfig {
            base: API_BASE.to_string(),
            connect_timeout: Duration::from_secs(s.connect_timeout_secs.max(1) as u64),
            idle_timeout: Duration::from_secs(s.stream_idle_timeout_secs.max(1) as u64),
        }
    }
}

/// System messages go to the top-level `system` field; tool-role and empty messages are dropped
/// (the API rejects empty content). No sampling parameters and no thinking config are sent:
/// current models reject or ignore them, and the model's defaults apply.
pub fn build_body(model: &str, messages: &[ChatMessage]) -> Value {
    let mut system: Vec<&str> = Vec::new();
    let mut arr: Vec<Value> = Vec::new();
    for m in messages {
        if m.content.trim().is_empty() {
            continue;
        }
        match m.role {
            ChatRole::System => system.push(m.content.as_str()),
            ChatRole::User => arr.push(json!({"role": "user", "content": m.content})),
            ChatRole::Assistant => arr.push(json!({"role": "assistant", "content": m.content})),
            ChatRole::Tool => {}
        }
    }
    let mut body = json!({"model": model, "max_tokens": MAX_TOKENS, "stream": true, "messages": arr});
    if !system.is_empty() {
        body["system"] = Value::String(system.join("\n\n"));
    }
    body
}

fn headers(key: &str) -> CmdResult<HeaderMap> {
    let mut h = HeaderMap::new();
    let mut k = HeaderValue::from_str(key).map_err(|_| err(ErrorCode::EConfig, "API key contains characters not allowed in a header"))?;
    k.set_sensitive(true);
    h.insert(HeaderName::from_static("x-api-key"), k);
    h.insert(HeaderName::from_static("anthropic-version"), HeaderValue::from_static(API_VERSION));
    h.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(h)
}

fn map_transport(e: &reqwest::Error) -> CommandError {
    if e.is_timeout() {
        err(ErrorCode::ETimeout, "Anthropic did not respond in time")
    } else if e.is_connect() {
        err(ErrorCode::EUnreachable, "cannot connect to Anthropic").with_detail(e.to_string())
    } else if e.is_redirect() {
        err(ErrorCode::EHttp, "redirect refused")
    } else if e.is_body() || e.is_decode() {
        err(ErrorCode::EProtocol, "connection dropped or invalid response body").with_detail(e.to_string())
    } else {
        err(ErrorCode::EUnreachable, "request to Anthropic failed").with_detail(e.to_string())
    }
}

/// Typed error from an Anthropic `{"type":"error","error":{"type","message"}}` object.
fn api_error(kind: &str, message: &str, status: Option<u16>) -> CommandError {
    let base = match (kind, status) {
        ("authentication_error" | "permission_error", _) | (_, Some(401 | 403)) => err(ErrorCode::EAuth, "Anthropic rejected the API key"),
        ("rate_limit_error" | "overloaded_error", _) | (_, Some(429 | 529)) => err(ErrorCode::EBusy, "Anthropic is busy or rate limiting"),
        _ => err(ErrorCode::EHttp, "Anthropic returned an error"),
    };
    let detail: String = match (kind.is_empty(), message.is_empty()) {
        (false, false) => format!("{kind}: {message}"),
        (false, true) => kind.to_string(),
        (true, false) => message.to_string(),
        (true, true) => String::new(),
    };
    let detail: String = detail.chars().take(500).collect();
    let detail = match status {
        Some(s) if !detail.is_empty() => format!("HTTP {s}: {detail}"),
        Some(s) => format!("HTTP {s}"),
        None => detail,
    };
    if detail.is_empty() { base } else { base.with_detail(detail) }
}

fn map_status(status: u16, body: &str) -> CommandError {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let kind = v.pointer("/error/type").and_then(|x| x.as_str()).unwrap_or("");
    let msg = v.pointer("/error/message").and_then(|x| x.as_str()).unwrap_or("");
    if kind.is_empty() && msg.is_empty() {
        let snippet: String = body.chars().take(300).collect();
        return api_error("", &snippet, Some(status));
    }
    api_error(kind, msg, Some(status))
}

/// Stream one reply. Emits `Connecting`, `Streaming`, deltas, then `Done` + `Done` status; on
/// failure emits `Error` + `Error` status. Cancellation = aborting the task (the stream is dropped).
pub async fn stream_chat(cfg: &AnthropicConfig, key: &str, model: &str, messages: &[ChatMessage], sink: &dyn ChatSink) -> CmdResult<()> {
    sink.emit(ChatEvent::Status(RunState::Connecting));
    match stream_inner(cfg, key, model, messages, sink).await {
        Ok(()) => Ok(()),
        Err(e) => {
            let e = redact_error(e, Some(key));
            sink.emit(ChatEvent::Error(e.clone()));
            sink.emit(ChatEvent::Status(RunState::Error));
            Err(e)
        }
    }
}

async fn stream_inner(cfg: &AnthropicConfig, key: &str, model: &str, messages: &[ChatMessage], sink: &dyn ChatSink) -> CmdResult<()> {
    if !messages.iter().any(|m| m.role == ChatRole::User && !m.content.trim().is_empty()) {
        return Err(err(ErrorCode::EConfig, "no user message to send"));
    }
    let url = format!("{}/v1/messages", cfg.base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(cfg.connect_timeout)
        .build()
        .map_err(|e| err(ErrorCode::EConfig, format!("cannot build HTTP client: {e}")))?;
    let body = build_body(model, messages);
    let send = client.post(url).headers(headers(key)?).body(body.to_string()).send();
    let resp = match tokio::time::timeout(cfg.connect_timeout + cfg.idle_timeout, send).await {
        Err(_) => return Err(err(ErrorCode::ETimeout, "Anthropic did not respond in time")),
        Ok(r) => r.map_err(|e| map_transport(&e))?,
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.text().await.unwrap_or_default();
        return Err(map_status(status, &redact(&text, Some(key))));
    }
    let mut stream = resp.bytes_stream();
    let mut parser = SseParser::new();
    let mut st = State::default();
    loop {
        let chunk = match tokio::time::timeout(cfg.idle_timeout, stream.next()).await {
            Err(_) => return Err(err(ErrorCode::ETimeout, "stream idle timeout")),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(err(ErrorCode::EProtocol, "connection dropped during the stream").with_detail(e.to_string())),
            Ok(Some(Ok(b))) => b,
        };
        for ev in parser.feed(&chunk) {
            match handle_event(ev, &mut st, sink) {
                Step::Continue => {}
                Step::Done => return finish(st, sink),
                Step::Failed(e) => return Err(e),
            }
        }
    }
    if let Some(ev) = parser.finish() {
        match handle_event(ev, &mut st, sink) {
            Step::Continue => {}
            Step::Done => return finish(st, sink),
            Step::Failed(e) => return Err(e),
        }
    }
    Err(err(ErrorCode::EProtocol, "stream ended before message_stop"))
}

#[derive(Default)]
struct State {
    seq: u64,
    streaming: bool,
    stop_reason: Option<String>,
    refusal_category: Option<String>,
    usage: serde_json::Map<String, Value>,
}

enum Step {
    Continue,
    Done,
    Failed(CommandError),
}

fn merge_usage(st: &mut State, u: &Value) {
    if let Some(o) = u.as_object() {
        for (k, v) in o {
            if !v.is_null() {
                st.usage.insert(k.clone(), v.clone());
            }
        }
    }
}

fn finish(st: State, sink: &dyn ChatSink) -> CmdResult<()> {
    let usage = if st.usage.is_empty() { None } else { Some(Value::Object(st.usage)) };
    sink.emit(ChatEvent::Done { finish_reason: st.stop_reason, session_id: None, usage });
    sink.emit(ChatEvent::Status(RunState::Done));
    Ok(())
}

fn handle_event(ev: SseEvent, st: &mut State, sink: &dyn ChatSink) -> Step {
    let data = ev.data.trim();
    if data.is_empty() {
        return Step::Continue;
    }
    let Ok(v) = serde_json::from_str::<Value>(data) else { return Step::Continue };
    let kind = v.get("type").and_then(|t| t.as_str()).or(ev.event.as_deref()).unwrap_or("");
    if kind == "ping" {
        return Step::Continue;
    }
    if !st.streaming {
        st.streaming = true;
        sink.emit(ChatEvent::Status(RunState::Streaming));
    }
    match kind {
        "message_start" => {
            if let Some(u) = v.pointer("/message/usage") {
                merge_usage(st, u);
            }
        }
        "content_block_delta" => {
            if v.pointer("/delta/type").and_then(|t| t.as_str()) == Some("text_delta") {
                if let Some(text) = v.pointer("/delta/text").and_then(|t| t.as_str()) {
                    if !text.is_empty() {
                        st.seq += 1;
                        sink.emit(ChatEvent::Delta { seq: st.seq, text: text.to_string() });
                    }
                }
            }
        }
        "message_delta" => {
            if let Some(r) = v.pointer("/delta/stop_reason").and_then(|r| r.as_str()) {
                st.stop_reason = Some(r.to_string());
            }
            if let Some(c) = v.pointer("/delta/stop_details/category").and_then(|c| c.as_str()) {
                st.refusal_category = Some(c.to_string());
            }
            if let Some(u) = v.get("usage") {
                merge_usage(st, u);
            }
        }
        "message_stop" => {
            if st.stop_reason.as_deref() == Some("refusal") {
                let detail = match &st.refusal_category {
                    Some(c) => format!("refusal ({c})"),
                    None => "refusal".to_string(),
                };
                return Step::Failed(err(ErrorCode::EHttp, "Claude declined this request").with_detail(detail));
            }
            return Step::Done;
        }
        "error" => {
            let k = v.pointer("/error/type").and_then(|x| x.as_str()).unwrap_or("");
            let m = v.pointer("/error/message").and_then(|x| x.as_str()).unwrap_or("");
            return Step::Failed(api_error(k, m, None));
        }
        _ => {}
    }
    Step::Continue
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(role: ChatRole, c: &str) -> ChatMessage {
        ChatMessage { role, content: c.into() }
    }

    #[test]
    fn body_moves_system_drops_tool_and_empty() {
        let b = build_body(
            "claude-opus-5-5",
            &[m(ChatRole::System, "S1"), m(ChatRole::User, "hi"), m(ChatRole::Tool, "t"), m(ChatRole::Assistant, "  "), m(ChatRole::Assistant, "yo"), m(ChatRole::System, "S2")],
        );
        assert_eq!(b["system"], "S1\n\nS2");
        assert_eq!(b["stream"], true);
        assert_eq!(b["max_tokens"], MAX_TOKENS);
        assert_eq!(b["messages"].as_array().unwrap().len(), 2);
        assert!(b.get("temperature").is_none() && b.get("thinking").is_none());
    }

    #[test]
    fn status_mapping() {
        let e = map_status(401, r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#);
        assert_eq!(e.code, ErrorCode::EAuth);
        assert!(e.detail.unwrap().contains("invalid x-api-key"));
        assert_eq!(map_status(529, "{}").code, ErrorCode::EBusy);
        assert_eq!(map_status(429, "x").code, ErrorCode::EBusy);
        assert_eq!(map_status(400, r#"{"error":{"type":"invalid_request_error","message":"bad model"}}"#).code, ErrorCode::EHttp);
    }
}
