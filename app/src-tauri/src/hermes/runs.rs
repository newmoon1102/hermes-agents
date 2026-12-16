//! Hermes `/v1/runs`: start an agent task, follow its events, stop it, answer approval prompts.
//! Verified against the Hermes source (`gateway/platforms/api_server_runs.py`): `POST /v1/runs`
//! (`{"input": ...}` -> 202 `{run_id, status}`), `GET /v1/runs/{id}` (status record),
//! `GET /v1/runs/{id}/events` (SSE, `data: {event, run_id, timestamp, seq, ...}`, resumable with
//! `Last-Event-ID` / `?last_seq=`), `POST /v1/runs/{id}/stop`, `POST /v1/runs/{id}/approval`
//! (`{choice: once|session|always|deny, request_id?}`).

use super::client::{auth_headers, build_client, map_reqwest_error, map_status, Auth, HermesConfig};
use super::endpoints;
use super::sse::{SseEvent, SseParser};
use crate::error::{err, redact, redact_error, CmdResult};
use crate::model::*;
use futures_util::StreamExt;
use reqwest::header::{HeaderValue, ACCEPT, CONTENT_TYPE};
use serde_json::{json, Value};

pub const RUNS: &str = "/v1/runs";
pub const RUN: &str = "/v1/runs/{id}";
pub const RUN_EVENTS: &str = "/v1/runs/{id}/events";
pub const RUN_STOP: &str = "/v1/runs/{id}/stop";
pub const RUN_APPROVAL: &str = "/v1/runs/{id}/approval";
const MAX_RECONNECTS: u32 = 3;
const MAX_INPUT_BYTES: usize = 100_000;

/// Terminal run statuses (`TERMINAL_STATUSES` in Hermes).
pub fn is_terminal_status(s: &str) -> bool {
    matches!(s, "completed" | "failed" | "cancelled" | "interrupted")
}

fn auth_of(key: Option<&str>) -> Auth<'_> {
    match key {
        Some(k) => Auth::Bearer(k),
        None => Auth::None,
    }
}

async fn send_json(cfg: &HermesConfig, key: Option<&str>, method: reqwest::Method, path: &str, id: Option<&str>, body: Option<Value>) -> CmdResult<Value> {
    let url = endpoints::join(&cfg.base, path, id)?;
    let client = build_client(cfg, Some(cfg.connect_timeout + cfg.idle_timeout))?;
    let mut headers = auth_headers(auth_of(key))?;
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let mut req = client.request(method, url).headers(headers);
    if let Some(b) = body {
        req = req.body(b.to_string());
    }
    let resp = req.send().await.map_err(|e| redact_error(map_reqwest_error(&e), key))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.map_err(|e| redact_error(map_reqwest_error(&e), key))?;
    if !(200..300).contains(&status) {
        return Err(redact_error(map_status(status, &text), key));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| err(ErrorCode::EProtocol, format!("invalid JSON from Hermes: {e}")))
}

pub async fn start_run(cfg: &HermesConfig, key: Option<&str>, input: &str, model: Option<&str>) -> CmdResult<TaskStarted> {
    let input = input.trim();
    if input.is_empty() {
        return Err(err(ErrorCode::EConfig, "task text is empty"));
    }
    if input.len() > MAX_INPUT_BYTES {
        return Err(err(ErrorCode::EConfig, "task text is too long"));
    }
    let mut body = json!({"input": input});
    if let Some(m) = model.filter(|m| !m.trim().is_empty()) {
        body["model"] = Value::String(m.trim().to_string());
    }
    let v = send_json(cfg, key, reqwest::Method::POST, RUNS, None, Some(body)).await?;
    let run_id = v.get("run_id").and_then(|r| r.as_str()).ok_or_else(|| err(ErrorCode::EProtocol, "Hermes did not return a run_id"))?;
    Ok(TaskStarted { run_id: run_id.to_string(), status: v.get("status").and_then(|s| s.as_str()).unwrap_or("queued").to_string() })
}

pub async fn run_status(cfg: &HermesConfig, key: Option<&str>, run_id: &str) -> CmdResult<Value> {
    send_json(cfg, key, reqwest::Method::GET, RUN, Some(run_id), None).await
}

pub async fn stop_run(cfg: &HermesConfig, key: Option<&str>, run_id: &str) -> CmdResult<Value> {
    send_json(cfg, key, reqwest::Method::POST, RUN_STOP, Some(run_id), Some(json!({}))).await
}

pub async fn approve_run(cfg: &HermesConfig, key: Option<&str>, run_id: &str, choice: &str, request_id: Option<&str>) -> CmdResult<Value> {
    if !matches!(choice, "once" | "session" | "always" | "deny") {
        return Err(err(ErrorCode::EConfig, "invalid approval choice"));
    }
    let mut body = json!({"choice": choice});
    if let Some(r) = request_id.filter(|r| !r.is_empty()) {
        body["request_id"] = Value::String(r.to_string());
    }
    send_json(cfg, key, reqwest::Method::POST, RUN_APPROVAL, Some(run_id), Some(body)).await
}

/// Receiver of run events (Tauri emitter in the app, a collector in tests).
pub trait TaskSink: Send + Sync {
    fn emit(&self, ev: TaskEventPayload);
    fn end(&self, error: Option<CommandError>);
}

/// Follow a run's events until it reaches a terminal event. A dropped connection is resumed from the
/// last seen `seq` (up to 3 times); if the stream cannot be resumed the run status is read once and a
/// synthetic `run.<status>` event is emitted when it is already terminal. Always ends with `sink.end`.
pub async fn follow_run(cfg: &HermesConfig, key: Option<&str>, run_id: &str, sink: &dyn TaskSink) {
    let mut last_seq: Option<u64> = None;
    let mut attempts = 0u32;
    let outcome: CmdResult<()> = loop {
        match stream_once(cfg, key, run_id, &mut last_seq, sink).await {
            Ok(true) => break Ok(()),
            Ok(false) => {} // stream closed without a terminal event: resume
            Err(e) if matches!(e.code, ErrorCode::EAuth | ErrorCode::EConfig | ErrorCode::EUrlNotAllowed) => break Err(e),
            Err(e) if attempts >= MAX_RECONNECTS => break Err(e),
            Err(_) => {}
        }
        attempts += 1;
        if attempts > MAX_RECONNECTS {
            break Err(err(ErrorCode::EProtocol, "event stream ended before the run finished"));
        }
        tokio::time::sleep(std::time::Duration::from_millis(300 * attempts as u64)).await;
    };
    match outcome {
        Ok(()) => sink.end(None),
        Err(e) => {
            let e = redact_error(e, key);
            // Last resort for transport failures: the run may have finished while we were disconnected.
            // Not for auth/config errors, which would only be hidden by it.
            let fatal = matches!(e.code, ErrorCode::EAuth | ErrorCode::EConfig | ErrorCode::EUrlNotAllowed);
            if let Some(st) = if fatal { None } else { run_status(cfg, key, run_id).await.ok() } {
                if let Some(s) = st.get("status").and_then(|s| s.as_str()).filter(|s| is_terminal_status(s)) {
                    let mut data = st.clone();
                    data["event"] = Value::String(format!("run.{s}"));
                    sink.emit(TaskEventPayload { run_id: run_id.to_string(), seq: None, event: format!("run.{s}"), data });
                    sink.end(None);
                    return;
                }
            }
            sink.end(Some(e));
        }
    }
}

/// One connection. `Ok(true)` = a terminal event was seen; `Ok(false)` = closed without one.
async fn stream_once(cfg: &HermesConfig, key: Option<&str>, run_id: &str, last_seq: &mut Option<u64>, sink: &dyn TaskSink) -> CmdResult<bool> {
    let mut url = endpoints::join(&cfg.base, RUN_EVENTS, Some(run_id))?;
    if let Some(n) = *last_seq {
        url.query_pairs_mut().append_pair("last_seq", &n.to_string());
    }
    let client = build_client(cfg, None)?;
    let mut headers = auth_headers(auth_of(key))?;
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    let send = client.get(url).headers(headers).send();
    let resp = match tokio::time::timeout(cfg.connect_timeout + cfg.idle_timeout, send).await {
        Err(_) => return Err(err(ErrorCode::ETimeout, "Hermes did not respond in time")),
        Ok(r) => r.map_err(|e| map_reqwest_error(&e))?,
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.text().await.unwrap_or_default();
        return Err(map_status(status, &redact(&text, key)));
    }
    let mut stream = resp.bytes_stream();
    let mut parser = SseParser::new();
    loop {
        let chunk = match tokio::time::timeout(cfg.idle_timeout, stream.next()).await {
            Err(_) => return Err(err(ErrorCode::ETimeout, "event stream idle timeout")),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(err(ErrorCode::EProtocol, "connection dropped during the stream").with_detail(e.to_string())),
            Ok(Some(Ok(b))) => b,
        };
        for ev in parser.feed(&chunk) {
            if handle(ev, run_id, last_seq, sink) {
                return Ok(true);
            }
        }
    }
    if let Some(ev) = parser.finish() {
        if handle(ev, run_id, last_seq, sink) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Emit one SSE event; `true` when it is terminal.
fn handle(ev: SseEvent, run_id: &str, last_seq: &mut Option<u64>, sink: &dyn TaskSink) -> bool {
    let data = ev.data.trim();
    if data.is_empty() {
        return false;
    }
    let Ok(v) = serde_json::from_str::<Value>(data) else { return false };
    let name = v.get("event").and_then(|e| e.as_str()).map(|s| s.to_string()).or(ev.event).unwrap_or_default();
    if name.is_empty() {
        return false;
    }
    let seq = v.get("seq").and_then(|s| s.as_u64());
    if let (Some(s), Some(prev)) = (seq, *last_seq) {
        if s <= prev {
            return false; // replayed duplicate after a reconnect
        }
    }
    if seq.is_some() {
        *last_seq = seq;
    }
    let terminal = matches!(name.as_str(), "run.completed" | "run.failed" | "run.cancelled" | "run.interrupted");
    sink.emit(TaskEventPayload { run_id: run_id.to_string(), seq, event: name, data: v });
    terminal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_statuses() {
        for s in ["completed", "failed", "cancelled", "interrupted"] {
            assert!(is_terminal_status(s));
        }
        for s in ["queued", "running", "waiting_for_approval", "stopping"] {
            assert!(!is_terminal_status(s));
        }
    }
}
