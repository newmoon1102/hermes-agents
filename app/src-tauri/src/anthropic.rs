//! Anthropic Messages API client (raw HTTP + SSE; there is no official Rust SDK).
//! Talks only to `https://api.anthropic.com`, refuses redirects, and sends the key as a sensitive
//! header. `stream_turn` streams one assistant turn: `text_delta` chunks go to the sink, while
//! `tool_use`, `thinking` and `redacted_thinking` blocks are accumulated and returned unchanged so the
//! caller can replay them. Reference: POST /v1/messages with `stream: true`; events `message_start`,
//! `content_block_start/delta/stop`, `message_delta`, `message_stop`, `error`, `ping`.

use crate::error::{err, redact, redact_error, CmdResult};
use crate::agent::{AgentEvent, AgentSink};
use crate::sse::{SseEvent, SseParser};
use std::collections::{BTreeMap, HashMap, HashSet};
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

/// One request to the Messages API (contract section 5).
#[derive(Debug, Clone)]
pub struct TurnRequest {
    pub model: String,
    pub system: String,
    pub messages: Vec<Value>,
    pub tools: Vec<Value>,
}

/// Result of one streamed turn: the content blocks in order (text, thinking, redacted_thinking,
/// tool_use ... exactly as the API produced them), the stop reason and merged usage.
#[derive(Debug, Clone)]
pub struct TurnResult {
    pub content: Vec<Value>,
    pub stop_reason: String,
    pub usage: Option<Value>,
}

/// `system` goes to the top-level field; messages with empty string content are dropped (the API
/// rejects them). No sampling parameters, thinking config, prefill or forced tool_choice are sent:
/// current models reject or ignore them, and the model's defaults apply.
pub fn build_turn_body(req: &TurnRequest) -> Value {
    let arr: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| !m.get("content").and_then(|c| c.as_str()).map(|c| c.trim().is_empty()).unwrap_or(false))
        .cloned()
        .collect();
    let mut body = json!({"model": req.model, "max_tokens": MAX_TOKENS, "stream": true, "messages": arr});
    if !req.system.trim().is_empty() {
        body["system"] = Value::String(req.system.clone());
    }
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(req.tools.clone());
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

/// Stream one assistant turn. Emits `Status(Streaming)` on the first event and `Delta` per text chunk
/// (seq restarts at 1 per turn; the run loop renumbers). Errors are returned already redacted and are
/// NOT emitted: the caller decides. Cancellation = dropping the future (the HTTP stream closes).
pub async fn stream_turn(cfg: &AnthropicConfig, key: &str, req: &TurnRequest, sink: &dyn AgentSink) -> CmdResult<TurnResult> {
    stream_inner(cfg, key, req, sink).await.map_err(|e| redact_error(e, Some(key)))
}

async fn stream_inner(cfg: &AnthropicConfig, key: &str, req: &TurnRequest, sink: &dyn AgentSink) -> CmdResult<TurnResult> {
    if !req.messages.iter().any(|m| m.get("role").and_then(|r| r.as_str()) == Some("user")) {
        return Err(err(ErrorCode::EConfig, "no user message to send"));
    }
    let url = format!("{}/v1/messages", cfg.base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(cfg.connect_timeout)
        .build()
        .map_err(|e| err(ErrorCode::EConfig, format!("cannot build HTTP client: {e}")))?;
    let body = build_turn_body(req);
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
    let mut st = TurnState::default();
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
                Step::Done => return Ok(st.finish()),
                Step::Failed(e) => return Err(e),
            }
        }
    }
    if let Some(ev) = parser.finish() {
        match handle_event(ev, &mut st, sink) {
            Step::Continue => {}
            Step::Done => return Ok(st.finish()),
            Step::Failed(e) => return Err(e),
        }
    }
    Err(err(ErrorCode::EProtocol, "stream ended before message_stop"))
}

#[derive(Default)]
struct TurnState {
    seq: u64,
    streaming: bool,
    stop_reason: Option<String>,
    refusal_category: Option<String>,
    usage: serde_json::Map<String, Value>,
    blocks: BTreeMap<u64, Value>,
    json_bufs: HashMap<u64, String>,
    finalized: HashSet<u64>,
    /// A tool_use block whose JSON input was cut off (generation hit max_tokens) was dropped.
    dropped_incomplete: bool,
}

enum Step {
    Continue,
    Done,
    Failed(CommandError),
}

impl TurnState {
    fn merge_usage(&mut self, u: &Value) {
        if let Some(o) = u.as_object() {
            for (k, v) in o {
                if !v.is_null() {
                    self.usage.insert(k.clone(), v.clone());
                }
            }
        }
    }

    /// Parse the accumulated `input_json_delta` partials of a tool_use block (empty = `{}`).
    fn finalize_block(&mut self, idx: u64) -> Result<(), CommandError> {
        if !self.finalized.insert(idx) {
            return Ok(());
        }
        let Some(block) = self.blocks.get_mut(&idx) else { return Ok(()) };
        if block.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
            return Ok(());
        }
        let buf = self.json_bufs.remove(&idx).unwrap_or_default();
        if buf.trim().is_empty() {
            if !block.get("input").map(|i| i.is_object()).unwrap_or(false) {
                block["input"] = json!({});
            }
            return Ok(());
        }
        match serde_json::from_str::<Value>(&buf) {
            Ok(v) if v.is_object() => {
                block["input"] = v;
                Ok(())
            }
            _ => {
                // Unfinished input (normally max_tokens in the middle of the block): drop the block and
                // decide at message_stop, when the stop reason is known.
                self.blocks.remove(&idx);
                self.dropped_incomplete = true;
                Ok(())
            }
        }
    }

    fn finish(self) -> TurnResult {
        let content: Vec<Value> = self
            .blocks
            .into_values()
            .filter(|b| {
                // The API rejects empty or whitespace-only text blocks when they are replayed.
                !(b.get("type").and_then(|t| t.as_str()) == Some("text")
                    && b.get("text").and_then(|t| t.as_str()).map(|t| t.trim().is_empty()).unwrap_or(true))
            })
            .collect();
        let usage = if self.usage.is_empty() { None } else { Some(Value::Object(self.usage)) };
        TurnResult { content, stop_reason: self.stop_reason.unwrap_or_else(|| "end_turn".to_string()), usage }
    }
}

fn append_str(block: &mut Value, field: &str, add: &str) {
    let cur = block.get(field).and_then(|t| t.as_str()).unwrap_or("").to_string();
    block[field] = Value::String(cur + add);
}

fn handle_event(ev: SseEvent, st: &mut TurnState, sink: &dyn AgentSink) -> Step {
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
        sink.emit(AgentEvent::Status(RunState::Streaming));
    }
    let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0);
    match kind {
        "message_start" => {
            if let Some(u) = v.pointer("/message/usage") {
                st.merge_usage(u);
            }
        }
        "content_block_start" => {
            if let Some(b) = v.get("content_block") {
                let mut b = b.clone();
                match b.get("type").and_then(|t| t.as_str()) {
                    Some("text") if b.get("text").is_none() => b["text"] = json!(""),
                    Some("thinking") if b.get("thinking").is_none() => b["thinking"] = json!(""),
                    _ => {}
                }
                st.blocks.insert(idx, b);
            }
        }
        "content_block_delta" => {
            let dtype = v.pointer("/delta/type").and_then(|t| t.as_str()).unwrap_or("");
            match dtype {
                "text_delta" => {
                    if let Some(text) = v.pointer("/delta/text").and_then(|t| t.as_str()) {
                        if !text.is_empty() {
                            let b = st.blocks.entry(idx).or_insert_with(|| json!({"type":"text","text":""}));
                            append_str(b, "text", text);
                            st.seq += 1;
                            sink.emit(AgentEvent::Delta { seq: st.seq, text: text.to_string() });
                        }
                    }
                }
                "input_json_delta" => {
                    if let Some(p) = v.pointer("/delta/partial_json").and_then(|t| t.as_str()) {
                        st.json_bufs.entry(idx).or_default().push_str(p);
                    }
                }
                "thinking_delta" => {
                    if let (Some(t), Some(b)) = (v.pointer("/delta/thinking").and_then(|t| t.as_str()), st.blocks.get_mut(&idx)) {
                        if b.get("type").and_then(|t| t.as_str()) == Some("thinking") {
                            append_str(b, "thinking", t);
                        }
                    }
                }
                "signature_delta" => {
                    if let (Some(sig), Some(b)) = (v.pointer("/delta/signature").and_then(|t| t.as_str()), st.blocks.get_mut(&idx)) {
                        if b.get("type").and_then(|t| t.as_str()) == Some("thinking") {
                            append_str(b, "signature", sig);
                        }
                    }
                }
                _ => {}
            }
        }
        "content_block_stop" => {
            if let Err(e) = st.finalize_block(idx) {
                return Step::Failed(e);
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
                st.merge_usage(u);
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
            let idxs: Vec<u64> = st.blocks.keys().copied().collect();
            for i in idxs {
                if let Err(e) = st.finalize_block(i) {
                    return Step::Failed(e);
                }
            }
            if st.dropped_incomplete && st.stop_reason.as_deref() != Some("max_tokens") {
                return Step::Failed(err(ErrorCode::EProtocol, "tool_use input was not a valid JSON object"));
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

    #[test]
    fn body_moves_system_drops_empty_and_sends_no_sampling_params() {
        let b = build_turn_body(&TurnRequest {
            model: "claude-opus-5-5".into(),
            system: "S1".into(),
            messages: vec![json!({"role":"user","content":"hi"}), json!({"role":"assistant","content":"  "}), json!({"role":"assistant","content":"yo"})],
            tools: vec![json!({"name":"t","description":"d","input_schema":{"type":"object"}})],
        });
        assert_eq!(b["system"], "S1");
        assert_eq!(b["stream"], true);
        assert_eq!(b["max_tokens"], MAX_TOKENS);
        assert_eq!(b["messages"].as_array().unwrap().len(), 2);
        assert_eq!(b["tools"].as_array().unwrap().len(), 1);
        for k in ["temperature", "top_p", "top_k", "thinking", "tool_choice"] {
            assert!(b.get(k).is_none(), "{k} must not be sent");
        }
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
