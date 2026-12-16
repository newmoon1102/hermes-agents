//! HTTP client for the Hermes API server / dashboard. Only the configured origin is contacted,
//! redirects are refused, proxies are disabled and the key is sent as a sensitive header.

use super::endpoints;
use super::sse::{SseEvent, SseParser};
use crate::error::{err, redact, redact_error, CmdResult};
use crate::model::*;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, COOKIE};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use url::Url;

#[derive(Debug, Clone)]
pub struct HermesConfig {
    pub base: Url,
    pub endpoints: EndpointPaths,
    pub connect_timeout: Duration,
    pub idle_timeout: Duration,
    pub send_full_history: bool,
}

impl HermesConfig {
    pub fn new(base_url: &str, allow_remote: bool, endpoints: EndpointPaths, connect_secs: u32, idle_secs: u32) -> CmdResult<Self> {
        let base = endpoints::validate_base_url(base_url, allow_remote)?;
        Ok(HermesConfig {
            base,
            endpoints,
            connect_timeout: Duration::from_secs(connect_secs.max(1) as u64),
            idle_timeout: Duration::from_secs(idle_secs.max(1) as u64),
            send_full_history: true,
        })
    }

    pub fn api_from_settings(s: &AppSettings) -> CmdResult<Self> {
        let mut c = Self::new(&s.api_base_url, s.allow_remote, s.endpoints.clone(), s.connect_timeout_secs, s.stream_idle_timeout_secs)?;
        c.send_full_history = s.send_full_history;
        Ok(c)
    }

    pub fn dashboard_from_settings(s: &AppSettings) -> Option<CmdResult<Self>> {
        let d = s.dashboard_base_url.as_ref().filter(|d| !d.trim().is_empty())?;
        Some(Self::new(d, s.allow_remote, s.endpoints.clone(), s.connect_timeout_secs, s.stream_idle_timeout_secs))
    }
}

/// How to authenticate a request.
#[derive(Debug, Clone, Copy)]
pub enum Auth<'a> {
    None,
    Bearer(&'a str),
    Header(&'a str, &'a str),
    Cookie(&'a str, &'a str),
}

impl<'a> Auth<'a> {
    fn secret(&self) -> Option<&'a str> {
        match *self {
            Auth::None => None,
            Auth::Bearer(k) | Auth::Header(_, k) | Auth::Cookie(_, k) => Some(k),
        }
    }

    pub fn dashboard(kind: DashboardAuthKind, name: Option<&'a str>, token: Option<&'a str>) -> Auth<'a> {
        match (kind, token) {
            (DashboardAuthKind::Bearer, Some(t)) => Auth::Bearer(t),
            (DashboardAuthKind::Header, Some(t)) => Auth::Header(name.unwrap_or("X-Auth-Token"), t),
            (DashboardAuthKind::Cookie, Some(t)) => Auth::Cookie(name.unwrap_or("token"), t),
            _ => Auth::None,
        }
    }
}

fn sensitive(v: String) -> CmdResult<HeaderValue> {
    let mut h = HeaderValue::from_str(&v).map_err(|_| err(ErrorCode::EConfig, "secret contains characters not allowed in a header"))?;
    h.set_sensitive(true);
    Ok(h)
}

pub fn auth_headers(auth: Auth<'_>) -> CmdResult<HeaderMap> {
    let mut h = HeaderMap::new();
    match auth {
        Auth::None => {}
        Auth::Bearer(k) => {
            h.insert(AUTHORIZATION, sensitive(format!("Bearer {k}"))?);
        }
        Auth::Header(n, k) => {
            let name = HeaderName::from_bytes(n.as_bytes()).map_err(|_| err(ErrorCode::EConfig, "invalid dashboard auth header name"))?;
            h.insert(name, sensitive(k.to_string())?);
        }
        Auth::Cookie(n, k) => {
            h.insert(COOKIE, sensitive(format!("{n}={k}"))?);
        }
    }
    Ok(h)
}

pub fn build_client(cfg: &HermesConfig, total_timeout: Option<Duration>) -> CmdResult<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(cfg.connect_timeout);
    if let Some(t) = total_timeout {
        b = b.timeout(t);
    }
    b.build().map_err(|e| err(ErrorCode::EConfig, format!("cannot build HTTP client: {e}")))
}

/// Map a transport error to a typed error.
pub fn map_reqwest_error(e: &reqwest::Error) -> CommandError {
    if e.is_timeout() {
        err(ErrorCode::ETimeout, "Hermes did not respond in time")
    } else if e.is_connect() {
        err(ErrorCode::EUnreachable, "cannot connect to Hermes").with_detail(e.to_string())
    } else if e.is_redirect() {
        err(ErrorCode::EHttp, "redirect refused")
    } else if e.is_body() || e.is_decode() {
        err(ErrorCode::EProtocol, "connection dropped or invalid response body").with_detail(e.to_string())
    } else {
        err(ErrorCode::EUnreachable, "request to Hermes failed").with_detail(e.to_string())
    }
}

/// Map a non-success HTTP status to a typed error.
pub fn map_status(status: u16, body: &str) -> CommandError {
    let body: String = body.chars().take(500).collect();
    let e = match status {
        300..=399 => err(ErrorCode::EHttp, "redirect refused"),
        401 | 403 => err(ErrorCode::EAuth, "Hermes rejected the API key"),
        409 => err(ErrorCode::ESessionOwned, "session is owned by another client"),
        429 => err(ErrorCode::EBusy, "Hermes is busy"),
        _ => err(ErrorCode::EHttp, format!("HTTP {status}")),
    };
    if body.is_empty() { e } else { e.with_detail(format!("HTTP {status}: {body}")) }
}

/// GET a JSON endpoint. `Err` carries typed errors; non-2xx maps via `map_status`.
pub async fn get_json(cfg: &HermesConfig, auth: Auth<'_>, path: &str, id: Option<&str>) -> CmdResult<Value> {
    let url = endpoints::join(&cfg.base, path, id)?;
    let client = build_client(cfg, Some(cfg.connect_timeout + cfg.idle_timeout))?;
    let secret = auth.secret();
    let resp = client
        .get(url)
        .headers(auth_headers(auth)?)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| redact_error(map_reqwest_error(&e), secret))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.map_err(|e| redact_error(map_reqwest_error(&e), secret))?;
    if !(200..300).contains(&status) {
        return Err(redact_error(map_status(status, &text), secret));
    }
    serde_json::from_str(&text).map_err(|e| err(ErrorCode::EProtocol, format!("invalid JSON from Hermes: {e}")))
}

/// Probe an endpoint; never fails, returns the outcome plus the JSON body when available.
pub async fn probe(cfg: &HermesConfig, auth: Auth<'_>, path: &str) -> (ProbeResult, Option<Value>) {
    let start = Instant::now();
    let r = get_json(cfg, auth, path, None).await;
    let latency = Some(start.elapsed().as_millis() as u64);
    match r {
        Ok(v) => (ProbeResult { ok: true, status: Some(200), latency_ms: latency, error_code: None, message: None }, Some(v)),
        Err(e) => {
            let status = e.detail.as_deref().and_then(|d| d.strip_prefix("HTTP ")).and_then(|d| d.get(..3)).and_then(|s| s.parse().ok());
            (ProbeResult { ok: false, status, latency_ms: latency, error_code: Some(e.code), message: Some(e.message) }, None)
        }
    }
}

/// Events produced by a chat stream.
#[derive(Debug, Clone)]
pub enum ChatEvent {
    Status(RunState),
    Delta { seq: u64, text: String },
    Tool(Value),
    Done { finish_reason: Option<String>, session_id: Option<String>, usage: Option<Value> },
    Error(CommandError),
}

/// Receiver of chat events (Tauri emitter in the app, a collector in tests).
pub trait ChatSink: Send + Sync {
    fn emit(&self, ev: ChatEvent);
}

pub struct ChatParams {
    pub messages: Vec<ChatMessage>,
    pub session_id: Option<String>,
    pub model: String,
}

fn role_str(r: ChatRole) -> &'static str {
    match r {
        ChatRole::System => "system",
        ChatRole::User => "user",
        ChatRole::Assistant => "assistant",
        ChatRole::Tool => "tool",
    }
}

pub fn build_chat_body(cfg: &HermesConfig, p: &ChatParams) -> Value {
    let msgs: Vec<&ChatMessage> = if !cfg.send_full_history && p.session_id.is_some() {
        p.messages.iter().rev().find(|m| m.role == ChatRole::User).into_iter().collect()
    } else {
        p.messages.iter().collect()
    };
    let arr: Vec<Value> = msgs.iter().map(|m| json!({"role": role_str(m.role), "content": m.content})).collect();
    json!({"model": p.model, "messages": arr, "stream": true})
}

/// Stream a chat completion. Emits `Status(Connecting)`, `Status(Streaming)` on the first data,
/// deltas, tool events, then `Done` + `Status(Done)`. On failure emits `Error` + `Status(Error)` and
/// returns the error. Cancellation = dropping/aborting the future (the HTTP stream is dropped).
pub async fn stream_chat(cfg: &HermesConfig, key: Option<&str>, params: &ChatParams, sink: &dyn ChatSink) -> CmdResult<()> {
    sink.emit(ChatEvent::Status(RunState::Connecting));
    match stream_inner(cfg, key, params, sink).await {
        Ok(()) => Ok(()),
        Err(e) => {
            let e = redact_error(e, key);
            sink.emit(ChatEvent::Error(e.clone()));
            sink.emit(ChatEvent::Status(RunState::Error));
            Err(e)
        }
    }
}

async fn stream_inner(cfg: &HermesConfig, key: Option<&str>, params: &ChatParams, sink: &dyn ChatSink) -> CmdResult<()> {
    let url = endpoints::join(&cfg.base, &cfg.endpoints.chat_completions, None)?;
    let client = build_client(cfg, None)?;
    let auth = match key {
        Some(k) => Auth::Bearer(k),
        None => Auth::None,
    };
    let mut headers = auth_headers(auth)?;
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if let Some(sid) = &params.session_id {
        let v = HeaderValue::from_str(sid).map_err(|_| err(ErrorCode::EConfig, "invalid session id"))?;
        headers.insert(HeaderName::from_static("x-hermes-session-id"), v);
    }
    let body = build_chat_body(cfg, params);
    let send = client.post(url).headers(headers).body(body.to_string()).send();
    let resp = match tokio::time::timeout(cfg.connect_timeout + cfg.idle_timeout, send).await {
        Err(_) => return Err(err(ErrorCode::ETimeout, "Hermes did not respond in time")),
        Ok(r) => r.map_err(|e| map_reqwest_error(&e))?,
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.text().await.unwrap_or_default();
        return Err(map_status(status, &redact(&text, key)));
    }
    let header_session = resp
        .headers()
        .get("x-hermes-session-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .or_else(|| params.session_id.clone());

    let mut stream = resp.bytes_stream();
    let mut parser = SseParser::new();
    let mut st = StreamState { seq: 0, streaming: false, finish_reason: None, usage: None, session_id: header_session };
    loop {
        let next = tokio::time::timeout(cfg.idle_timeout, stream.next()).await;
        let chunk = match next {
            Err(_) => return Err(err(ErrorCode::ETimeout, "stream idle timeout")),
            Ok(None) => break,
            Ok(Some(Err(e))) => {
                return Err(err(ErrorCode::EProtocol, "connection dropped during the stream").with_detail(e.to_string()))
            }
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
    // EOF without `[DONE]`: complete only if a finish_reason arrived, otherwise the stream was cut.
    if st.finish_reason.is_none() {
        return Err(err(ErrorCode::EProtocol, "stream ended before completion (no finish_reason and no [DONE])"));
    }
    finish(st, sink)
}

enum Step {
    Continue,
    Done,
    Failed(CommandError),
}

/// Map a top-level `error` object (`{"error": {...}}` or `{"error": "text"}`) in a data event.
fn upstream_error(v: &Value) -> Option<CommandError> {
    let e = v.get("error").filter(|e| !e.is_null())?;
    let message = match e {
        Value::String(s) => s.clone(),
        Value::Object(_) => e.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string(),
        other => other.to_string(),
    };
    let kind = e.get("type").or_else(|| e.get("code")).map(|t| t.as_str().map(|s| s.to_string()).unwrap_or_else(|| t.to_string()));
    let status = e.get("status").or_else(|| e.get("code")).and_then(|c| c.as_u64());
    let base = match status {
        Some(401) | Some(403) => err(ErrorCode::EAuth, "Hermes rejected the API key"),
        Some(429) => err(ErrorCode::EBusy, "Hermes is busy"),
        _ => err(ErrorCode::EHttp, "Hermes reported an error during the stream"),
    };
    let detail: String = match kind {
        Some(k) if !message.is_empty() => format!("{k}: {message}"),
        Some(k) => k,
        None => message,
    };
    let detail: String = detail.chars().take(500).collect();
    Some(if detail.is_empty() { base } else { base.with_detail(detail) })
}

struct StreamState {
    seq: u64,
    streaming: bool,
    finish_reason: Option<String>,
    usage: Option<Value>,
    session_id: Option<String>,
}

fn finish(st: StreamState, sink: &dyn ChatSink) -> CmdResult<()> {
    sink.emit(ChatEvent::Done { finish_reason: st.finish_reason, session_id: st.session_id, usage: st.usage });
    sink.emit(ChatEvent::Status(RunState::Done));
    Ok(())
}

/// `Done` when the stream is complete (`[DONE]`); `Failed` on an upstream `error` object.
fn handle_event(ev: SseEvent, st: &mut StreamState, sink: &dyn ChatSink) -> Step {
    if !st.streaming {
        st.streaming = true;
        sink.emit(ChatEvent::Status(RunState::Streaming));
    }
    if ev.event.as_deref() == Some("hermes.tool.progress") {
        let raw = serde_json::from_str::<Value>(&ev.data).unwrap_or(Value::String(ev.data));
        sink.emit(ChatEvent::Tool(raw));
        return Step::Continue;
    }
    let data = ev.data.trim();
    if data == "[DONE]" {
        return Step::Done;
    }
    if data.is_empty() {
        return Step::Continue;
    }
    let Ok(v) = serde_json::from_str::<Value>(data) else { return Step::Continue };
    if let Some(e) = upstream_error(&v) {
        return Step::Failed(e);
    }
    if let Some(sid) = v.get("session_id").and_then(|s| s.as_str()) {
        st.session_id = Some(sid.to_string());
    }
    if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
        st.usage = Some(u.clone());
    }
    if let Some(choice) = v.get("choices").and_then(|c| c.get(0)) {
        if let Some(fr) = choice.get("finish_reason").and_then(|f| f.as_str()) {
            st.finish_reason = Some(fr.to_string());
        }
        if let Some(text) = choice.get("delta").and_then(|d| d.get("content")).and_then(|c| c.as_str()) {
            if !text.is_empty() {
                st.seq += 1;
                sink.emit(ChatEvent::Delta { seq: st.seq, text: text.to_string() });
            }
        }
    }
    Step::Continue
}

/// First model id from a `/v1/models` payload.
pub fn model_ids(v: &Value) -> Vec<String> {
    let arr = v.get("data").or_else(|| v.get("models")).and_then(|d| d.as_array()).cloned().unwrap_or_default();
    arr.iter()
        .filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(|s| s.to_string()).or_else(|| m.as_str().map(|s| s.to_string())))
        .collect()
}
