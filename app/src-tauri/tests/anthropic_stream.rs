//! Anthropic Messages streaming against an in-process axum mock (no network, no real key).

mod common;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use common::*;
use hermes_companion_lib::anthropic::{stream_turn, AnthropicConfig, TurnRequest};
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
    ToolAndThinking,
    BadToolJson,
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
        Mode::BadToolJson => {
            let mut s = ev("message_start", r#"{"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":1}}}"#);
            s += &ev("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t","name":"read_file","input":{}}}"#);
            s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\": "}}"#);
            s += &ev("content_block_stop", r#"{"type":"content_block_stop","index":0}"#);
            sse(s)
        }
        Mode::ToolAndThinking => {
            let mut s = ev("message_start", r#"{"type":"message_start","message":{"id":"msg_2","role":"assistant","content":[],"usage":{"input_tokens":20,"output_tokens":1}}}"#);
            s += &ev("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#);
            s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Let me "}}"#);
            s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"look."}}"#);
            s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"SIG-abc=="}}"#);
            s += &ev("content_block_stop", r#"{"type":"content_block_stop","index":0}"#);
            s += &ev("content_block_start", r#"{"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"REDACTED-DATA"}}"#);
            s += &ev("content_block_stop", r#"{"type":"content_block_stop","index":1}"#);
            s += &ev("content_block_start", r#"{"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}"#);
            s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"Reading."}}"#);
            s += &ev("content_block_stop", r#"{"type":"content_block_stop","index":2}"#);
            s += &ev("content_block_start", r#"{"type":"content_block_start","index":3,"content_block":{"type":"tool_use","id":"toolu_01ABC","name":"read_file","input":{}}}"#);
            s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":3,"delta":{"type":"input_json_delta","partial_json":"{\"path\": \"a/"}}"#);
            s += &ev("content_block_delta", r#"{"type":"content_block_delta","index":3,"delta":{"type":"input_json_delta","partial_json":"b.txt\", \"limit\": 5}"}}"#);
            s += &ev("content_block_stop", r#"{"type":"content_block_stop","index":3}"#);
            s += &ev("content_block_start", r#"{"type":"content_block_start","index":4,"content_block":{"type":"tool_use","id":"toolu_02DEF","name":"list_dir","input":{}}}"#);
            s += &ev("content_block_stop", r#"{"type":"content_block_stop","index":4}"#);
            s += &ev("message_delta", r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":40}}"#);
            s += &ev("message_stop", r#"{"type":"message_stop"}"#);
            sse(s)
        }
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
    let cfg = AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(5) };
    (cfg, mock)
}

fn msgs() -> Vec<serde_json::Value> {
    vec![serde_json::json!({"role": "user", "content": "Xin chào"})]
}

fn req(messages: Vec<serde_json::Value>) -> TurnRequest {
    TurnRequest { model: "claude-opus-5-5".into(), system: String::new(), messages, system_tail: String::new(), long_ttl: false, tools: vec![] }
}

#[tokio::test]
async fn streams_text_deltas_and_sends_expected_request() {
    let (cfg, mock) = start(Mode::Basic).await;
    let sink = CollectSink::default();
    let r = stream_turn(&cfg, "sk-ant-test-123", &req(msgs()), &sink).await.unwrap();
    // thinking_delta (on a text block) and ping produce nothing.
    assert_eq!(sink.deltas(), ["Xin", " chào"]);
    assert_eq!(sink.statuses(), [RunState::Streaming]);
    assert_eq!(r.stop_reason, "end_turn");
    assert_eq!(r.content, vec![serde_json::json!({"type":"text","text":"Xin chào"})]);
    let h = mock.headers.lock().unwrap().clone().unwrap();
    assert_eq!(h.get("x-api-key").unwrap(), "sk-ant-test-123");
    assert_eq!(h.get("anthropic-version").unwrap(), "2023-06-01");
    assert!(h.get("authorization").is_none());
    let body: serde_json::Value = serde_json::from_str(mock.body.lock().unwrap().as_ref().unwrap()).unwrap();
    assert_eq!(body["model"], "claude-opus-5-5");
    assert_eq!(body["stream"], true);
    // The plain-string last message becomes one text block carrying the cache breakpoint.
    assert_eq!(body["messages"][0]["content"], serde_json::json!([{"type":"text","text":"Xin chào","cache_control":{"type":"ephemeral"}}]));
    for k in ["temperature", "top_p", "top_k", "thinking", "tool_choice"] {
        assert!(body.get(k).is_none(), "{k} must not be sent");
    }
    let u = r.usage.unwrap();
    assert_eq!(u["input_tokens"], 12);
    assert_eq!(u["output_tokens"], 7);
}

#[tokio::test]
async fn tool_use_and_thinking_blocks_round_trip_unchanged() {
    let (cfg, mock) = start(Mode::ToolAndThinking).await;
    let sink = CollectSink::default();
    let r = stream_turn(&cfg, "k", &req(msgs()), &sink).await.unwrap();
    assert_eq!(r.stop_reason, "tool_use");
    assert_eq!(sink.deltas(), ["Reading."]);
    assert_eq!(
        r.content,
        vec![
            serde_json::json!({"type":"thinking","thinking":"Let me look.","signature":"SIG-abc=="}),
            serde_json::json!({"type":"redacted_thinking","data":"REDACTED-DATA"}),
            serde_json::json!({"type":"text","text":"Reading."}),
            serde_json::json!({"type":"tool_use","id":"toolu_01ABC","name":"read_file","input":{"path":"a/b.txt","limit":5}}),
            serde_json::json!({"type":"tool_use","id":"toolu_02DEF","name":"list_dir","input":{}}),
        ]
    );
    // Replay the assistant turn plus tool results: the request body must carry the blocks verbatim.
    let mut m = msgs();
    m.push(serde_json::json!({"role":"assistant","content":r.content}));
    m.push(serde_json::json!({"role":"user","content":[
        {"type":"tool_result","tool_use_id":"toolu_01ABC","content":"x"},
        {"type":"tool_result","tool_use_id":"toolu_02DEF","content":"y"}]}));
    let (cfg2, mock2) = start(Mode::Basic).await;
    stream_turn(&cfg2, "k", &req(m.clone()), &CollectSink::default()).await.unwrap();
    let body: serde_json::Value = serde_json::from_str(mock2.body.lock().unwrap().as_ref().unwrap()).unwrap();
    // Verbatim except for the cache breakpoint on the last block of the last message.
    let mut expected = m.clone();
    expected[2]["content"][1]["cache_control"] = serde_json::json!({"type":"ephemeral"});
    assert_eq!(body["messages"], serde_json::Value::Array(expected));
    assert_eq!(body["messages"][1], m[1], "thinking / tool_use blocks carry no cache_control");
    let _ = mock;
}

#[tokio::test]
async fn invalid_tool_json_is_a_protocol_error() {
    let (cfg, _m) = start(Mode::BadToolJson).await;
    let e = stream_turn(&cfg, "k", &req(msgs()), &CollectSink::default()).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EProtocol);
}

#[tokio::test]
async fn refusal_becomes_an_error() {
    let (cfg, _m) = start(Mode::Refusal).await;
    let e = stream_turn(&cfg, "k", &req(msgs()), &CollectSink::default()).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EHttp);
}

#[tokio::test]
async fn mid_stream_error_event_is_busy() {
    let (cfg, _m) = start(Mode::MidStreamError).await;
    let e = stream_turn(&cfg, "k", &req(msgs()), &CollectSink::default()).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EBusy);
}

#[tokio::test]
async fn truncated_stream_is_a_protocol_error() {
    let (cfg, _m) = start(Mode::Truncated).await;
    let e = stream_turn(&cfg, "k", &req(msgs()), &CollectSink::default()).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EProtocol);
}

#[tokio::test]
async fn http_errors_map_and_never_leak_the_key() {
    let (cfg, _m) = start(Mode::Status(401)).await;
    let e = stream_turn(&cfg, "sk-ant-SECRET-999", &req(msgs()), &CollectSink::default()).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EAuth);
    let dump = format!("{e:?}");
    assert!(!dump.contains("sk-ant-SECRET-999"), "key leaked: {dump}");
}

#[tokio::test]
async fn rejects_a_request_with_no_user_message() {
    let (cfg, _m) = start(Mode::Basic).await;
    let only_assistant = vec![serde_json::json!({"role": "assistant", "content": "x"})];
    assert!(stream_turn(&cfg, "k", &req(only_assistant), &CollectSink::default()).await.is_err());
}

#[tokio::test]
async fn redirects_are_refused() {
    // A 307 to another host must not be followed (the key header would travel with it).
    let app = Router::new().route("/v1/messages", post(|| async { Response::builder().status(307).header("location", "http://127.0.0.1:1/x").body(Body::empty()).unwrap() }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let cfg = AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(5) };
    let e = stream_turn(&cfg, "k", &req(msgs()), &CollectSink::default()).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EHttp);
}

#[tokio::test]
async fn idle_stream_times_out() {
    let app = Router::new().route(
        "/v1/messages",
        post(|| async {
            let s = async_stream_pending();
            Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from_stream(s)).unwrap()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let cfg = AnthropicConfig { provider: hermes_companion_lib::model::Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_millis(300) };
    let e = stream_turn(&cfg, "k", &req(msgs()), &CollectSink::default()).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::ETimeout);
}

fn async_stream_pending() -> impl futures_util::Stream<Item = Result<String, std::convert::Infallible>> {
    futures_util::stream::pending()
}
