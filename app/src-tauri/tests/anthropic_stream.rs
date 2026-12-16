//! Anthropic Messages streaming against an in-process axum mock (no network, no real key).

mod common;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use common::*;
use hermes_companion_lib::anthropic::{stream_chat, AnthropicConfig};
use hermes_companion_lib::model::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy)]
enum Mode {
    Basic,
    Refusal,
    MidStreamError,
    Truncated,
    Status(u16),
}

#[derive(Clone)]
struct Mock {
    mode: Mode,
    headers: Arc<Mutex<Option<HeaderMap>>>,
    body: Arc<Mutex<Option<String>>>,
}

fn ev(name: &str, data: &str) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn start_events(extra_delta: &str) -> String {
    let mut s = String::new();
    s += &ev("message_start", r#"{"type":"message_start","message":{"id":"msg_1","role":"assistant","content":[],"usage":{"input_tokens":12,"output_tokens":1}}}"#);
    s += &ev("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#);
    s += &ev("ping", r#"{"type":"ping"}"#);
    s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Xin"}}"#);
    s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hidden"}}"#);
    s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" chào"}}"#);
    s += extra_delta;
    s
}

async fn handler(State(m): State<Mock>, headers: HeaderMap, body: String) -> Response {
    *m.headers.lock().unwrap() = Some(headers.clone());
    *m.body.lock().unwrap() = Some(body);
    let sse = |s: String| Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(s)).unwrap();
    match m.mode {
        Mode::Basic => {
            let mut s = start_events("");
            s += &ev("content_block_stop", r#"{"type":"content_block_stop","index":0}"#);
            s += &ev("message_delta", r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}"#);
            s += &ev("message_stop", r#"{"type":"message_stop"}"#);
            sse(s)
        }
        Mode::Refusal => {
            let mut s = start_events("");
            s += &ev("message_delta", r#"{"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":"cyber"}},"usage":{"output_tokens":3}}"#);
            s += &ev("message_stop", r#"{"type":"message_stop"}"#);
            sse(s)
        }
        Mode::MidStreamError => {
            let mut s = start_events("");
            s += &ev("error", r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#);
            sse(s)
        }
        Mode::Truncated => sse(start_events("")),
        Mode::Status(code) => Response::builder()
            .status(StatusCode::from_u16(code).unwrap())
            .header("content-type", "application/json")
            // Echo the key to prove errors are redacted.
            .body(Body::from(format!(
                r#"{{"type":"error","error":{{"type":"authentication_error","message":"bad key {}"}}}}"#,
                headers.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or("")
            )))
            .unwrap(),
    }
}

async fn start(mode: Mode) -> (AnthropicConfig, Mock) {
    let mock = Mock { mode, headers: Arc::default(), body: Arc::default() };
    let app = Router::new().route("/v1/messages", post(handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let cfg = AnthropicConfig { base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(5) };
    (cfg, mock)
}

fn msgs() -> Vec<ChatMessage> {
    vec![ChatMessage { role: ChatRole::User, content: "Xin chào".into() }]
}

#[tokio::test]
async fn streams_text_deltas_and_sends_expected_request() {
    let (cfg, mock) = start(Mode::Basic).await;
    let sink = CollectSink::default();
    stream_chat(&cfg, "sk-ant-test-123", "claude-opus-5-5", &msgs(), &sink).await.unwrap();
    // thinking_delta and ping produce nothing.
    assert_eq!(sink.deltas(), ["Xin", " chào"]);
    assert_eq!(sink.statuses(), [RunState::Connecting, RunState::Streaming, RunState::Done]);
    assert!(sink.has_done());
    let h = mock.headers.lock().unwrap().clone().unwrap();
    assert_eq!(h.get("x-api-key").unwrap(), "sk-ant-test-123");
    assert_eq!(h.get("anthropic-version").unwrap(), "2023-06-01");
    assert!(h.get("authorization").is_none());
    let body: serde_json::Value = serde_json::from_str(mock.body.lock().unwrap().as_ref().unwrap()).unwrap();
    assert_eq!(body["model"], "claude-opus-5-5");
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"][0]["content"], "Xin chào");
    let ev = sink.events.lock().unwrap();
    let usage = ev.iter().find_map(|e| match e {
        hermes_companion_lib::hermes::client::ChatEvent::Done { usage, finish_reason, .. } => Some((usage.clone(), finish_reason.clone())),
        _ => None,
    });
    let (usage, fr) = usage.unwrap();
    assert_eq!(fr.as_deref(), Some("end_turn"));
    let u = usage.unwrap();
    assert_eq!(u["input_tokens"], 12);
    assert_eq!(u["output_tokens"], 7);
}

#[tokio::test]
async fn refusal_becomes_an_error() {
    let (cfg, _m) = start(Mode::Refusal).await;
    let sink = CollectSink::default();
    assert!(stream_chat(&cfg, "k", "claude-opus-5-5", &msgs(), &sink).await.is_err());
    assert!(!sink.has_done());
    assert!(sink.error_code().is_some());
}

#[tokio::test]
async fn mid_stream_error_event_is_busy() {
    let (cfg, _m) = start(Mode::MidStreamError).await;
    let sink = CollectSink::default();
    assert!(stream_chat(&cfg, "k", "claude-opus-5-5", &msgs(), &sink).await.is_err());
    assert_eq!(sink.error_code(), Some(ErrorCode::EBusy));
}

#[tokio::test]
async fn truncated_stream_is_a_protocol_error() {
    let (cfg, _m) = start(Mode::Truncated).await;
    let sink = CollectSink::default();
    assert!(stream_chat(&cfg, "k", "claude-opus-5-5", &msgs(), &sink).await.is_err());
    assert_eq!(sink.error_code(), Some(ErrorCode::EProtocol));
    assert!(!sink.has_done());
}

#[tokio::test]
async fn http_errors_map_and_never_leak_the_key() {
    let (cfg, _m) = start(Mode::Status(401)).await;
    let sink = CollectSink::default();
    let e = stream_chat(&cfg, "sk-ant-SECRET-999", "claude-opus-5-5", &msgs(), &sink).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EAuth);
    let dump = format!("{e:?} {:?}", sink.error_code());
    assert!(!dump.contains("sk-ant-SECRET-999"), "key leaked: {dump}");
}

#[tokio::test]
async fn rejects_a_request_with_no_user_message() {
    let (cfg, _m) = start(Mode::Basic).await;
    let sink = CollectSink::default();
    let only_assistant = vec![ChatMessage { role: ChatRole::Assistant, content: "x".into() }];
    assert!(stream_chat(&cfg, "k", "claude-opus-5-5", &only_assistant, &sink).await.is_err());
}
