//! FPT Smart Cloud (AI Marketplace) client: OpenAI-style Chat Completions over raw HTTP + SSE.
//! The rest of the app keeps Anthropic-shaped history and results. This module translates a `TurnRequest` to an
//! OpenAI body and the OpenAI stream back to a `TurnResult`, so the agent loop does not know which service answered.
//! `anthropic::stream_turn` and `anthropic::summarize` dispatch here when `cfg.provider` is `Provider::Fpt`.
//! Reference: POST {fpt_base}/chat/completions, `Authorization: Bearer <key>`, `data: {json}` ... `data: [DONE]`.

use crate::agent::{AgentEvent, AgentSink};
use crate::anthropic::{is_server_tool, AnthropicConfig, Summary, TurnRequest, TurnResult};

/// Ceiling for one FPT reply. Smaller than the Anthropic cap: FPT models are mostly small open models whose
/// context window may be below 64000, and a too-large `max_tokens` makes such a model answer HTTP 400.
pub const FPT_MAX_TOKENS: u32 = 8_192;
use crate::error::{err, redact, redact_error, CmdResult};
use crate::model::*;
use crate::sse::SseParser;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Text that stands for an image or document block: those are not sent to this provider.
const IMAGE_NOTE: &str = "[image omitted: not supported with this provider]";
const DOCUMENT_NOTE: &str = "[document omitted: not supported with this provider]";

/// Number of the next generated call id; process-wide, because the UI and the approvals look calls up by id.
static NEXT_CALL: AtomicU64 = AtomicU64::new(1);

fn block_type(b: &Value) -> &str {
    b.get("type").and_then(|t| t.as_str()).unwrap_or("")
}

fn str_of<'a>(v: &'a Value, field: &str) -> &'a str {
    v.get(field).and_then(|x| x.as_str()).unwrap_or("")
}

/// Readable text of a string or block-array content. Every block type without a text form here (thinking, server
/// tool and web search blocks) is dropped.
fn plain_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| match block_type(b) {
                "text" => b.get("text").and_then(|t| t.as_str()),
                "image" => Some(IMAGE_NOTE),
                "document" => Some(DOCUMENT_NOTE),
                _ => None,
            })
            .filter(|t| !t.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

/// Append the OpenAI form of one Anthropic-shaped message to `out`.
fn push_message(m: &Value, out: &mut Vec<Value>) {
    let content = m.get("content").unwrap_or(&Value::Null);
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let text = plain_text(content);
    let has_text = !text.trim().is_empty();
    if str_of(m, "role") == "assistant" {
        let calls: Vec<Value> = blocks
            .iter()
            .filter(|b| block_type(b) == "tool_use")
            .map(|b| {
                let args = b.get("input").filter(|i| i.is_object()).map_or_else(|| "{}".to_string(), Value::to_string);
                json!({"id": str_of(b, "id"), "type": "function", "function": {"name": str_of(b, "name"), "arguments": args}})
            })
            .collect();
        if !has_text && calls.is_empty() {
            return;
        }
        let mut msg = json!({"role": "assistant", "content": if has_text { Value::String(text) } else { Value::Null }});
        if !calls.is_empty() {
            msg["tool_calls"] = Value::Array(calls);
        }
        out.push(msg);
        return;
    }
    // Tool messages must directly follow the assistant message with the calls, so they go before the user text.
    for b in blocks.iter().filter(|b| block_type(b) == "tool_result") {
        let result = plain_text(b.get("content").unwrap_or(&Value::Null));
        out.push(json!({"role": "tool", "tool_call_id": str_of(b, "tool_use_id"), "content": result}));
    }
    if has_text {
        out.push(json!({"role": "user", "content": text}));
    }
}

fn body(model: &str, messages: Vec<Value>, max_tokens: u32) -> Value {
    json!({"model": model, "messages": messages, "max_tokens": max_tokens, "stream": true, "stream_options": {"include_usage": true}})
}

/// OpenAI Chat Completions body for one turn. No sampling parameters, tool_choice or cache markers are sent.
pub fn build_body(req: &TurnRequest) -> Value {
    let mut messages = Vec::new();
    let system: Vec<&str> = [req.system.as_str(), req.system_tail.as_str()].into_iter().filter(|s| !s.trim().is_empty()).collect();
    if !system.is_empty() {
        messages.push(json!({"role": "system", "content": system.join("\n\n")}));
    }
    for m in &req.messages {
        push_message(m, &mut messages);
    }
    let mut b = body(&req.model, messages, FPT_MAX_TOKENS);
    let tools: Vec<Value> = req
        .tools
        .iter()
        .filter(|t| !is_server_tool(t))
        .map(|t| {
            let mut f = json!({"name": str_of(t, "name"), "parameters": t.get("input_schema").cloned().unwrap_or_else(|| json!({"type": "object"}))});
            if let Some(d) = t.get("description") {
                f["description"] = d.clone();
            }
            json!({"type": "function", "function": f})
        })
        .collect();
    if !tools.is_empty() {
        b["tools"] = Value::Array(tools);
    }
    b
}

/// Stream one assistant turn with the same events, result shape and error rules as `anthropic::stream_turn`.
pub async fn stream_turn(cfg: &AnthropicConfig, key: &str, req: &TurnRequest, sink: &dyn AgentSink) -> CmdResult<TurnResult> {
    if !req.messages.iter().any(|m| str_of(m, "role") == "user") {
        return Err(err(ErrorCode::EConfig, "no user message to send"));
    }
    send(cfg, key, &build_body(req), call_ids(&req.messages), sink).await.map_err(|e| redact_error(e, Some(key)))
}

struct NullSink;
impl AgentSink for NullSink {
    fn emit(&self, _ev: AgentEvent) {}
}

/// One non-tool request whose reply text is collected and returned; nothing is shown to the user.
pub async fn summarize(cfg: &AnthropicConfig, key: &str, model: &str, system: &str, user_text: &str, max_tokens: u32) -> CmdResult<Summary> {
    let messages = vec![json!({"role": "system", "content": system}), json!({"role": "user", "content": user_text})];
    let r = send(cfg, key, &body(model, messages, max_tokens), HashSet::new(), &NullSink).await.map_err(|e| redact_error(e, Some(key)))?;
    if r.stop_reason == "refusal" {
        // A filtered reply must not replace the conversation it was meant to summarise.
        return Err(err(ErrorCode::EHttp, "The model declined this request").with_detail("refusal"));
    }
    let text = r.content.iter().filter(|b| block_type(b) == "text").map(|b| str_of(b, "text")).collect();
    Ok(Summary { text, stop_reason: r.stop_reason, usage: r.usage })
}

/// Ids of every tool call in the history.
fn call_ids(messages: &[Value]) -> HashSet<String> {
    messages
        .iter()
        .filter_map(|m| m.get("content").and_then(|c| c.as_array()))
        .flatten()
        .filter(|b| block_type(b) == "tool_use")
        .map(|b| str_of(b, "id").to_string())
        .collect()
}

fn headers(key: &str) -> CmdResult<HeaderMap> {
    let mut h = HeaderMap::new();
    let mut k = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| err(ErrorCode::EConfig, "API key contains characters not allowed in a header"))?;
    k.set_sensitive(true);
    h.insert(AUTHORIZATION, k);
    h.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(h)
}

fn map_transport(e: &reqwest::Error) -> CommandError {
    if e.is_timeout() {
        err(ErrorCode::ETimeout, "FPT Smart Cloud did not respond in time")
    } else if e.is_connect() {
        err(ErrorCode::EUnreachable, "cannot connect to FPT Smart Cloud").with_detail(e.to_string())
    } else {
        err(ErrorCode::EUnreachable, "request to FPT Smart Cloud failed").with_detail(e.to_string())
    }
}

/// Typed error from an error body: `{"error":{"message","type","code"}}`, `{"error":"text"}` or any other text.
/// `raw` must already be free of the key, because the detail is cut and a cut key would no longer be recognised.
fn api_error(status: Option<u16>, raw: &str) -> CommandError {
    let v: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let e = v.get("error").unwrap_or(&Value::Null);
    // OpenAI-style gateways often omit `type` on a 400; the agent loop looks for this word to detect an
    // over-long prompt (and then compacts the history), so a plain 400 is labelled the same way.
    let kind = match (str_of(e, "type"), status) {
        ("", Some(400)) => "invalid_request_error",
        (k, _) => k,
    };
    let message = e.as_str().unwrap_or_else(|| str_of(e, "message"));
    // Inside a stream the HTTP status is 200 and the real one is in `code` (a number or a numeric string).
    let status = status.or_else(|| {
        let c = e.get("code")?;
        c.as_u64().and_then(|n| u16::try_from(n).ok()).or_else(|| c.as_str()?.parse().ok())
    });
    let base = match status {
        Some(401 | 403) => err(ErrorCode::EAuth, "FPT Smart Cloud rejected the API key"),
        Some(429 | 529) => err(ErrorCode::EBusy, "FPT Smart Cloud is busy or rate limiting"),
        _ => err(ErrorCode::EHttp, "FPT Smart Cloud returned an error"),
    };
    let text = match (kind.is_empty(), message.is_empty()) {
        (false, false) => format!("{kind}: {message}"),
        (true, false) => message.to_string(),
        _ => raw.trim().to_string(),
    };
    let text: String = text.chars().take(500).collect();
    match status {
        Some(s) if text.is_empty() => base.with_detail(format!("HTTP {s}")),
        Some(s) => base.with_detail(format!("HTTP {s}: {text}")),
        None if text.is_empty() => base,
        None => base.with_detail(text),
    }
}

async fn send(cfg: &AnthropicConfig, key: &str, body: &Value, used_ids: HashSet<String>, sink: &dyn AgentSink) -> CmdResult<TurnResult> {
    let url = format!("{}/chat/completions", cfg.fpt_base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(cfg.connect_timeout)
        .build()
        .map_err(|e| err(ErrorCode::EConfig, format!("cannot build HTTP client: {e}")))?;
    let send = client.post(url).headers(headers(key)?).body(body.to_string()).send();
    let resp = match tokio::time::timeout(cfg.connect_timeout + cfg.idle_timeout, send).await {
        Err(_) => return Err(err(ErrorCode::ETimeout, "FPT Smart Cloud did not respond in time")),
        Ok(r) => r.map_err(|e| map_transport(&e))?,
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        // The status alone is enough for an error when its body does not arrive.
        let text = tokio::time::timeout(cfg.idle_timeout, resp.text()).await.ok().and_then(Result::ok).unwrap_or_default();
        return Err(api_error(Some(status), &redact(&text, Some(key))));
    }
    let mut stream = resp.bytes_stream();
    let mut parser = SseParser::new();
    let mut st = TurnState { used_ids, ..TurnState::default() };
    loop {
        let chunk = match tokio::time::timeout(cfg.idle_timeout, stream.next()).await {
            Err(_) => return Err(err(ErrorCode::ETimeout, "stream idle timeout")),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(err(ErrorCode::EProtocol, "connection dropped during the stream").with_detail(e.to_string())),
            Ok(Some(Ok(b))) => b,
        };
        for ev in parser.feed(&chunk) {
            if st.on_data(&ev.data, key, sink)? {
                return Ok(st.finish());
            }
        }
    }
    let done = match parser.finish() {
        Some(ev) => st.on_data(&ev.data, key, sink)?,
        None => false,
    };
    // A server may close without `[DONE]`; the reply is complete once it carried a finish reason.
    if done || st.finish_reason.is_some() {
        return Ok(st.finish());
    }
    Err(err(ErrorCode::EProtocol, "stream ended before [DONE]"))
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct TurnState {
    seq: u64,
    streaming: bool,
    text: String,
    calls: BTreeMap<u64, Call>,
    finish_reason: Option<String>,
    usage: Option<Value>,
    /// Call ids that are already taken by the history.
    used_ids: HashSet<String>,
}

impl TurnState {
    /// Handle one `data:` payload; `true` means the stream is finished.
    fn on_data(&mut self, data: &str, key: &str, sink: &dyn AgentSink) -> CmdResult<bool> {
        let data = data.trim();
        if data == "[DONE]" {
            return Ok(true);
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(false) };
        if v.get("error").is_some_and(|e| !e.is_null()) {
            return Err(api_error(None, &redact(data, Some(key))));
        }
        if !self.streaming {
            self.streaming = true;
            sink.emit(AgentEvent::Status(RunState::Streaming));
        }
        if let Some(u) = v.get("usage").and_then(map_usage) {
            self.usage = Some(u);
        }
        // The last chunk with the usage has an empty `choices`.
        let Some(choice) = v.pointer("/choices/0") else { return Ok(false) };
        if let Some(r) = choice.get("finish_reason").and_then(|r| r.as_str()) {
            self.finish_reason = Some(r.to_string());
        }
        // `reasoning_content` / `reasoning` deltas are ignored on purpose: they are neither shown nor stored.
        let text = choice.pointer("/delta/content").and_then(|t| t.as_str()).unwrap_or("");
        if !text.is_empty() {
            self.text.push_str(text);
            self.seq += 1;
            sink.emit(AgentEvent::Delta { seq: self.seq, text: text.to_string() });
        }
        for c in choice.pointer("/delta/tool_calls").and_then(|t| t.as_array()).into_iter().flatten() {
            self.on_call_delta(c);
        }
        Ok(false)
    }

    fn on_call_delta(&mut self, c: &Value) {
        let id = str_of(c, "id");
        let last = self.calls.keys().next_back().copied();
        // Without an index, a new id starts a new call and anything else continues the last one.
        let idx = c.get("index").and_then(|i| i.as_u64()).unwrap_or_else(|| match last {
            Some(l) if id.is_empty() || self.calls[&l].id == id => l,
            Some(l) => l + 1,
            None => 0,
        });
        let call = self.calls.entry(idx).or_default();
        if call.id.is_empty() {
            call.id = id.to_string();
        }
        let f = c.get("function").unwrap_or(&Value::Null);
        // Some servers repeat the whole name in every chunk.
        let name = str_of(f, "name");
        if name != call.name {
            call.name.push_str(name);
        }
        match f.get("arguments") {
            Some(Value::String(s)) => call.arguments.push_str(s),
            Some(o @ Value::Object(_)) => call.arguments.push_str(&o.to_string()),
            _ => {}
        }
    }

    fn finish(mut self) -> TurnResult {
        let reason = self.finish_reason.take().unwrap_or_default();
        let cut_off = reason == "length";
        let mut content = Vec::new();
        if !self.text.trim().is_empty() {
            content.push(json!({"type": "text", "text": self.text}));
        }
        for call in std::mem::take(&mut self.calls).into_values() {
            let args = call.arguments.trim();
            let input = match serde_json::from_str::<Value>(args) {
                Ok(v) if v.is_object() => v,
                // Cut off in the middle of the call: drop it, as the Anthropic path does.
                _ if cut_off => continue,
                // Broken arguments: the tool runs into its missing input and reports that to the model.
                _ => json!({}),
            };
            let id = self.unique_id(call.id);
            let name = if call.name.is_empty() { "unknown_tool" } else { &call.name };
            content.push(json!({"type": "tool_use", "id": id, "name": name, "input": input}));
        }
        let has_calls = content.iter().any(|b| block_type(b) == "tool_use");
        let stop_reason = match reason.as_str() {
            "length" => "max_tokens",
            "content_filter" => "refusal",
            "tool_calls" => "tool_use",
            // Some OpenAI-compatible servers end a reply with tool calls with "stop": the calls must still run.
            _ if has_calls => "tool_use",
            _ => "end_turn",
        };
        TurnResult { content, stop_reason: stop_reason.to_string(), usage: self.usage }
    }

    /// The server's id, or a generated one when it is missing or already taken (results are matched by id).
    fn unique_id(&mut self, id: String) -> String {
        let mut id = id;
        while id.is_empty() || self.used_ids.contains(&id) {
            id = format!("fpt_call_{}", NEXT_CALL.fetch_add(1, Ordering::Relaxed));
        }
        self.used_ids.insert(id.clone());
        id
    }
}

/// OpenAI usage in Anthropic terms: the cached part is counted apart, so the input counters add up to `prompt_tokens`.
fn map_usage(u: &Value) -> Option<Value> {
    let n = |p: &str| u.pointer(p).and_then(|v| v.as_u64()).unwrap_or(0);
    if !u.is_object() {
        return None;
    }
    let prompt = n("/prompt_tokens");
    let cached = n("/prompt_tokens_details/cached_tokens").min(prompt);
    let mut out = json!({"input_tokens": prompt - cached, "output_tokens": n("/completion_tokens")});
    if cached > 0 {
        out["cache_read_input_tokens"] = json!(cached);
    }
    Some(out)
}
