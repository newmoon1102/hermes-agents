//! Chat streaming against an in-process axum SSE mock on 127.0.0.1:0 (T2 §8.1).

mod common;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use common::*;
use hermes_companion_lib::hermes::client::{stream_chat, ChatEvent, ChatParams, HermesConfig};
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_endpoints;
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Basic,
    Keepalive,
    NoDone,
    Truncated,
    UpstreamError,
    Status(u16),
    Redirect,
    Slow,
}

#[derive(Clone)]
struct Mock {
    mode: Mode,
    headers: Arc<Mutex<Option<HeaderMap>>>,
    body: Arc<Mutex<Option<String>>>,
    client_gone: Arc<AtomicBool>,
}

async fn handler(State(m): State<Mock>, headers: HeaderMap, body: String) -> Response {
    *m.headers.lock().unwrap() = Some(headers);
    *m.body.lock().unwrap() = Some(body);
    let sse = |b: Body| Response::builder().status(200).header("content-type", "text/event-stream").body(b).unwrap();
    match m.mode {
        Mode::Basic => sse(Body::from(read_fixture("sse/basic.txt"))),
        Mode::Keepalive => sse(Body::from(read_fixture("sse/keepalive.txt"))),
        Mode::NoDone => sse(Body::from(read_fixture("sse/basic.txt").replace("data: [DONE]\n\n", ""))),
        // Cut after the deltas: no finish_reason chunk and no [DONE].
        Mode::Truncated => {
            let full = read_fixture("sse/basic.txt");
            let cut: String = full.split("\n\n").filter(|ev| !ev.contains("finish_reason\":\"stop") && !ev.contains("[DONE]")).collect::<Vec<_>>().join("\n\n");
            sse(Body::from(cut))
        }
        Mode::UpstreamError => sse(Body::from(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Xin\"},\"finish_reason\":null}]}\n\n\
             data: {\"error\":{\"message\":\"model overloaded\",\"type\":\"server_error\"}}\n\n\
             data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\" never\"},\"finish_reason\":null}]}\n\n\
             data: [DONE]\n\n",
        )),
        Mode::Status(code) => Response::builder()
            .status(StatusCode::from_u16(code).unwrap())
            .header("content-type", "application/json")
            // Echo the Authorization header to prove errors are redacted.
            .body(Body::from(format!("{{\"error\":\"status {code}\",\"echo\":\"{}\"}}", m.headers.lock().unwrap().as_ref().and_then(|h| h.get("authorization")).and_then(|v| v.to_str().ok()).unwrap_or(""))))
            .unwrap(),
        Mode::Redirect => Response::builder().status(302).header("location", "http://127.0.0.1:1/steal").body(Body::empty()).unwrap(),
        Mode::Slow => {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(4);
            let gone = m.client_gone.clone();
            tokio::spawn(async move {
                let chunk = |t: &str| format!("data: {{\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{t}\"}},\"finish_reason\":null}}]}}\n\n");
                for t in ["one", "two", "three", "four", "five"] {
                    if tx.send(Ok(Bytes::from(chunk(t)))).await.is_err() {
                        gone.store(true, Ordering::SeqCst);
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
                if tx.send(Ok(Bytes::from("data: [DONE]\n\n"))).await.is_err() {
                    gone.store(true, Ordering::SeqCst);
                }
            });
            sse(Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx)))
        }
    }
}

async fn start(mode: Mode) -> (String, Mock) {
    let mock = Mock { mode, headers: Arc::default(), body: Arc::default(), client_gone: Arc::default() };
    let app = Router::new().route("/v1/chat/completions", post(handler)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://127.0.0.1:{}", addr.port()), mock)
}

fn cfg(base: &str) -> HermesConfig {
    HermesConfig::new(base, false, default_endpoints(), 5, 5).unwrap()
}

fn params(session: Option<&str>) -> ChatParams {
    ChatParams {
        messages: vec![ChatMessage { role: ChatRole::User, content: "Xin chào".into() }],
        session_id: session.map(|s| s.to_string()),
        model: "hermes-agent".into(),
    }
}

#[tokio::test]
async fn streams_deltas_from_mock_server() {
    let (base, mock) = start(Mode::Basic).await;
    let sink = CollectSink::default();
    stream_chat(&cfg(&base), Some("test-key"), &params(None), &sink).await.unwrap();
    assert_eq!(sink.deltas(), ["Xin", " chào", "!"]);
    assert_eq!(sink.statuses(), [RunState::Connecting, RunState::Streaming, RunState::Done]);
    let ev = sink.events.lock().unwrap();
    let done = ev.iter().find_map(|e| match e {
        ChatEvent::Done { finish_reason, usage, .. } => Some((finish_reason.clone(), usage.clone())),
        _ => None,
    });
    let (fr, usage) = done.expect("done event");
    assert_eq!(fr.as_deref(), Some("stop"));
    assert!(usage.is_some());
    let seqs: Vec<u64> = ev.iter().filter_map(|e| if let ChatEvent::Delta { seq, .. } = e { Some(*seq) } else { None }).collect();
    assert_eq!(seqs, [1, 2, 3]);
    let body: serde_json::Value = serde_json::from_str(mock.body.lock().unwrap().as_ref().unwrap()).unwrap();
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"][0]["content"], "Xin chào");
}

#[tokio::test]
async fn skips_keepalive_comments() {
    let (base, _m) = start(Mode::Keepalive).await;
    let sink = CollectSink::default();
    stream_chat(&cfg(&base), Some("test-key"), &params(None), &sink).await.unwrap();
    assert_eq!(sink.deltas(), ["Xin", " chào", "!"]);
    assert!(sink.has_done());
    assert!(sink.error_code().is_none());
}

#[tokio::test]
async fn tool_progress_event_passthrough() {
    let (base, _m) = start(Mode::Keepalive).await;
    let sink = CollectSink::default();
    stream_chat(&cfg(&base), Some("test-key"), &params(None), &sink).await.unwrap();
    let ev = sink.events.lock().unwrap();
    let tools: Vec<&serde_json::Value> = ev.iter().filter_map(|e| if let ChatEvent::Tool(v) = e { Some(v) } else { None }).collect();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["tool"], "terminal");
}

/// EOF without [DONE] but after a finish_reason: the reply is complete.
#[tokio::test]
async fn stream_end_without_done_marker_after_finish_reason() {
    let (base, _m) = start(Mode::NoDone).await;
    let sink = CollectSink::default();
    stream_chat(&cfg(&base), Some("test-key"), &params(None), &sink).await.unwrap();
    assert_eq!(sink.deltas(), ["Xin", " chào", "!"]);
    assert!(sink.has_done());
    assert_eq!(sink.statuses().last(), Some(&RunState::Done));
}

/// Review F3: EOF without finish_reason and without [DONE] is a truncated stream -> E_PROTOCOL.
#[tokio::test]
async fn truncated_stream_is_protocol_error() {
    let (base, _m) = start(Mode::Truncated).await;
    let sink = CollectSink::default();
    let e = stream_chat(&cfg(&base), Some("test-key"), &params(None), &sink).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EProtocol);
    assert_eq!(sink.deltas(), ["Xin", " chào", "!"]);
    assert!(!sink.has_done(), "a cut-off reply is not reported as done");
    assert_eq!(sink.error_code(), Some(ErrorCode::EProtocol));
    assert_eq!(sink.statuses().last(), Some(&RunState::Error));
}

/// Review F3: a top-level `error` object in a data event becomes ChatEvent::Error.
#[tokio::test]
async fn upstream_error_event_is_reported() {
    let (base, _m) = start(Mode::UpstreamError).await;
    let sink = CollectSink::default();
    let e = stream_chat(&cfg(&base), Some("test-key"), &params(None), &sink).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EHttp);
    assert!(e.detail.as_deref().unwrap_or("").contains("model overloaded"), "{:?}", e.detail);
    assert_eq!(sink.deltas(), ["Xin"], "nothing after the error is emitted");
    assert!(!sink.has_done());
    assert_eq!(sink.error_code(), Some(ErrorCode::EHttp));
    assert_eq!(sink.statuses().last(), Some(&RunState::Error));
}

#[tokio::test]
async fn reports_unreachable_when_no_server() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let sink = CollectSink::default();
    let e = stream_chat(&cfg(&format!("http://127.0.0.1:{port}")), Some("test-key"), &params(None), &sink).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EUnreachable);
    assert_eq!(sink.error_code(), Some(ErrorCode::EUnreachable));
    assert_eq!(sink.statuses(), [RunState::Connecting, RunState::Error]);
}

async fn status_case(code: u16) -> (CommandError, CollectSink) {
    let (base, _m) = start(Mode::Status(code)).await;
    let sink = CollectSink::default();
    let e = stream_chat(&cfg(&base), Some("test-key-SECRET"), &params(None), &sink).await.unwrap_err();
    (e, sink)
}

#[tokio::test]
async fn maps_401_to_e_auth() {
    let (e, sink) = status_case(401).await;
    assert_eq!(e.code, ErrorCode::EAuth);
    assert_eq!(sink.error_code(), Some(ErrorCode::EAuth));
    assert_eq!(sink.statuses().last(), Some(&RunState::Error));
    // The server echoed the key; it must be redacted.
    let all = format!("{} {}", e.message, e.detail.clone().unwrap_or_default());
    assert!(!all.contains("test-key-SECRET"), "{all}");
    assert!(all.contains("***"));
}

#[tokio::test]
async fn maps_409_to_e_session_owned() {
    assert_eq!(status_case(409).await.0.code, ErrorCode::ESessionOwned);
}

#[tokio::test]
async fn maps_429_to_e_busy() {
    assert_eq!(status_case(429).await.0.code, ErrorCode::EBusy);
}

#[tokio::test]
async fn sends_bearer_and_session_header() {
    let (base, mock) = start(Mode::Basic).await;
    let sink = CollectSink::default();
    stream_chat(&cfg(&base), Some("test-key"), &params(Some("sess-001")), &sink).await.unwrap();
    let h = mock.headers.lock().unwrap().clone().unwrap();
    assert_eq!(h.get("authorization").unwrap(), "Bearer test-key");
    assert_eq!(h.get("x-hermes-session-id").unwrap(), "sess-001");
    let ev = sink.events.lock().unwrap();
    let sid = ev.iter().find_map(|e| if let ChatEvent::Done { session_id, .. } = e { session_id.clone() } else { None });
    assert_eq!(sid.as_deref(), Some("sess-001"));
}

#[tokio::test]
async fn refuses_redirect() {
    let (base, _m) = start(Mode::Redirect).await;
    let sink = CollectSink::default();
    let e = stream_chat(&cfg(&base), Some("test-key"), &params(None), &sink).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EHttp);
    assert_eq!(e.message, "redirect refused");
}

#[tokio::test]
async fn stop_aborts_stream() {
    let (base, mock) = start(Mode::Slow).await;
    let sink = Arc::new(CollectSink::default());
    let s2 = sink.clone();
    let c = cfg(&base);
    let task = tokio::spawn(async move {
        let _ = stream_chat(&c, Some("test-key"), &params(None), s2.as_ref()).await;
    });
    // Wait for the first delta.
    for _ in 0..50 {
        if !sink.deltas().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(sink.deltas(), ["one"]);
    task.abort(); // what chat_stop does
    let _ = task.await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(sink.deltas(), ["one"], "no deltas after stop");
    assert!(!sink.has_done());
    assert!(mock.client_gone.load(Ordering::SeqCst), "server saw the HTTP stream dropped");
}

/// Review F9: "." / ".." ids cannot redirect an `{id}` endpoint to another endpoint.
#[test]
fn endpoint_join_rejects_dot_ids() {
    use hermes_companion_lib::hermes::endpoints::join;
    let base = url::Url::parse("http://127.0.0.1:8642").unwrap();
    for bad in ["..", ".", ""] {
        assert_eq!(join(&base, "/api/sessions/{id}/messages", Some(bad)).unwrap_err().code, ErrorCode::EConfig, "{bad:?}");
    }
    let ok = join(&base, "/api/sessions/{id}/messages", Some("sess.01")).unwrap();
    assert_eq!(ok.path(), "/api/sessions/sess.01/messages");
    let enc = join(&base, "/api/sessions/{id}/messages", Some("../x")).unwrap();
    assert_eq!(enc.path(), "/api/sessions/..%2Fx/messages", "slash is encoded, so no traversal");
    let pct = join(&base, "/api/sessions/{id}/messages", Some("%2e%2e")).unwrap();
    assert_eq!(pct.path(), "/api/sessions/%252e%252e/messages");
}

#[tokio::test]
async fn rejects_non_loopback_without_allow_remote() {
    let e = HermesConfig::new("http://example.com:8642", false, default_endpoints(), 5, 5).unwrap_err();
    assert_eq!(e.code, ErrorCode::EUrlNotAllowed);
    let e = HermesConfig::new("http://example.com", true, default_endpoints(), 5, 5).unwrap_err();
    assert_eq!(e.code, ErrorCode::EUrlNotAllowed, "remote needs https");
    assert!(HermesConfig::new("https://example.com", true, default_endpoints(), 5, 5).is_ok());
    for bad in ["http://user:pw@127.0.0.1:8642", "http://127.0.0.1:8642/v1", "http://127.0.0.1:8642/?q=1", "file:///etc/passwd"] {
        assert!(HermesConfig::new(bad, false, default_endpoints(), 5, 5).is_err(), "{bad}");
    }
    for ok in ["http://127.0.0.1:8642", "http://localhost:8642/", "http://[::1]:8642"] {
        assert!(HermesConfig::new(ok, false, default_endpoints(), 5, 5).is_ok(), "{ok}");
    }
}
