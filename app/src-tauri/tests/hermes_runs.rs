//! Hermes /v1/runs client against an in-process axum mock shaped like the real server
//! (`gateway/platforms/api_server_runs.py`): 202 {run_id,status}, SSE frames `id: seq` + `data: {event,...}`.

mod common;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use hermes_companion_lib::hermes::client::HermesConfig;
use hermes_companion_lib::hermes::runs::{approve_run, follow_run, run_status, start_run, stop_run, TaskSink};
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_endpoints;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    /// First connection drops after seq 1; the second (with last_seq) delivers the rest.
    DropOnce,
    /// Stream never reaches a terminal event; GET /v1/runs/{id} says completed.
    NoTerminalButDone,
    AuthFail,
}

#[derive(Clone)]
struct Mock {
    mode: Mode,
    connections: Arc<Mutex<u32>>,
    seen: Arc<Mutex<Vec<(String, String)>>>, // (route, body/query)
    auth: Arc<Mutex<Vec<String>>>,
}

fn frame(seq: u64, v: Value) -> String {
    let mut v = v;
    v["seq"] = json!(seq);
    format!("id: {seq}\ndata: {}\n\n", v)
}

fn all_events() -> Vec<Value> {
    vec![
        json!({"event":"run.started","run_id":"run_1"}),
        json!({"event":"tool.started","run_id":"run_1","tool":"terminal","preview":"ls"}),
        json!({"event":"approval.request","run_id":"run_1","command":"rm x","description":"danger","choices":["once","deny"]}),
        json!({"event":"approval.responded","run_id":"run_1","choice":"once","resolved":1}),
        json!({"event":"tool.completed","run_id":"run_1","tool":"terminal","duration":0.2,"error":false,"preview":"ok"}),
        json!({"event":"message.delta","run_id":"run_1","delta":"Xong"}),
        json!({"event":"run.completed","run_id":"run_1","completed":true,"output":"Xong","usage":{"input_tokens":3}}),
    ]
}

async fn start(State(m): State<Mock>, headers: HeaderMap, body: String) -> (StatusCode, Json<Value>) {
    m.auth.lock().unwrap().push(headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string());
    m.seen.lock().unwrap().push(("start".into(), body));
    (StatusCode::ACCEPTED, Json(json!({"run_id":"run_1","status":"started","replayed":false})))
}

async fn events(State(m): State<Mock>, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>, headers: HeaderMap) -> Response {
    assert_eq!(id, "run_1");
    let n = {
        let mut c = m.connections.lock().unwrap();
        *c += 1;
        *c
    };
    m.seen.lock().unwrap().push((format!("events#{n}"), q.get("last_seq").cloned().unwrap_or_default()));
    if m.mode == Mode::AuthFail {
        return Response::builder().status(401).body(Body::from("{\"error\":{\"message\":\"bad\"}}")).unwrap();
    }
    let _ = headers;
    let evs = all_events();
    let from = q.get("last_seq").and_then(|s| s.parse::<usize>().ok()).map(|s| s + 1).unwrap_or(0);
    let mut s = String::from(": open\n\n");
    match m.mode {
        Mode::DropOnce if n == 1 => {
            s += &frame(0, evs[0].clone());
            s += &frame(1, evs[1].clone());
        }
        Mode::NoTerminalButDone => {
            s += &frame(0, evs[0].clone());
        }
        _ => {
            for (i, e) in evs.iter().enumerate().skip(from) {
                s += &frame(i as u64, e.clone());
            }
            s += ": stream closed\n\n";
        }
    }
    Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from(s)).unwrap()
}

async fn status(State(m): State<Mock>, Path(id): Path<String>) -> Json<Value> {
    m.seen.lock().unwrap().push(("status".into(), id));
    Json(json!({"object":"hermes.run","run_id":"run_1","status":"completed","output":"fin","last_event":"run.completed"}))
}

async fn stop(State(m): State<Mock>, Path(id): Path<String>) -> Json<Value> {
    m.seen.lock().unwrap().push(("stop".into(), id));
    Json(json!({"run_id":"run_1","status":"stopping"}))
}

async fn approval(State(m): State<Mock>, Path(id): Path<String>, body: String) -> Json<Value> {
    m.seen.lock().unwrap().push((format!("approval:{id}"), body));
    Json(json!({"object":"hermes.run.approval_response","run_id":"run_1","choice":"once","resolved":1}))
}

async fn boot(mode: Mode) -> (HermesConfig, Mock) {
    let mock = Mock { mode, connections: Arc::default(), seen: Arc::default(), auth: Arc::default() };
    let app = Router::new()
        .route("/v1/runs", post(start))
        .route("/v1/runs/{id}", get(status))
        .route("/v1/runs/{id}/events", get(events))
        .route("/v1/runs/{id}/stop", post(stop))
        .route("/v1/runs/{id}/approval", post(approval))
        .with_state(mock.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let cfg = HermesConfig::new(&format!("http://127.0.0.1:{port}"), false, default_endpoints(), 5, 5).unwrap();
    (cfg, mock)
}

#[derive(Default)]
struct Collect {
    events: Mutex<Vec<TaskEventPayload>>,
    ended: Mutex<Option<Option<CommandError>>>,
}
impl TaskSink for Collect {
    fn emit(&self, ev: TaskEventPayload) {
        self.events.lock().unwrap().push(ev);
    }
    fn end(&self, error: Option<CommandError>) {
        *self.ended.lock().unwrap() = Some(error);
    }
}
impl Collect {
    fn names(&self) -> Vec<String> {
        self.events.lock().unwrap().iter().map(|e| e.event.clone()).collect()
    }
}

#[tokio::test]
async fn start_posts_input_and_returns_run_id_with_bearer() {
    let (cfg, m) = boot(Mode::Normal).await;
    let s = start_run(&cfg, Some("k-123"), "  dọn thư mục  ", Some("m1")).await.unwrap();
    assert_eq!(s.run_id, "run_1");
    assert_eq!(s.status, "started");
    let body: Value = serde_json::from_str(&m.seen.lock().unwrap()[0].1).unwrap();
    assert_eq!(body["input"], "dọn thư mục");
    assert_eq!(body["model"], "m1");
    assert_eq!(m.auth.lock().unwrap()[0], "Bearer k-123");
    assert!(start_run(&cfg, None, "   ", None).await.is_err());
}

#[tokio::test]
async fn follow_streams_all_events_in_order_and_ends_cleanly() {
    let (cfg, _m) = boot(Mode::Normal).await;
    let sink = Collect::default();
    follow_run(&cfg, Some("k"), "run_1", &sink).await;
    assert_eq!(
        sink.names(),
        ["run.started", "tool.started", "approval.request", "approval.responded", "tool.completed", "message.delta", "run.completed"]
    );
    assert_eq!(sink.ended.lock().unwrap().clone().unwrap().is_none(), true);
    let ev = sink.events.lock().unwrap();
    assert_eq!(ev[2].data["choices"], json!(["once", "deny"]));
    assert_eq!(ev[6].seq, Some(6));
    assert_eq!(ev[6].data["output"], "Xong");
}

#[tokio::test]
async fn follow_resumes_after_a_dropped_connection_without_duplicates() {
    let (cfg, m) = boot(Mode::DropOnce).await;
    let sink = Collect::default();
    follow_run(&cfg, Some("k"), "run_1", &sink).await;
    let names = sink.names();
    assert_eq!(names.iter().filter(|n| *n == "run.started").count(), 1);
    assert_eq!(names.last().unwrap(), "run.completed");
    assert_eq!(*m.connections.lock().unwrap(), 2);
    let resumed = m.seen.lock().unwrap().iter().find(|(r, _)| r == "events#2").cloned().unwrap();
    assert_eq!(resumed.1, "1", "second connection resumes from last_seq=1");
}

#[tokio::test]
async fn follow_falls_back_to_status_when_the_stream_never_terminates() {
    let (cfg, _m) = boot(Mode::NoTerminalButDone).await;
    let sink = Collect::default();
    follow_run(&cfg, Some("k"), "run_1", &sink).await;
    assert_eq!(sink.names().last().unwrap(), "run.completed");
    let last = sink.events.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.data["output"], "fin");
    assert!(sink.ended.lock().unwrap().clone().unwrap().is_none());
}

#[tokio::test]
async fn follow_reports_auth_error_without_retry_storm() {
    let (cfg, m) = boot(Mode::AuthFail).await;
    let sink = Collect::default();
    follow_run(&cfg, Some("secret-key-1"), "run_1", &sink).await;
    let err = sink.ended.lock().unwrap().clone().unwrap().unwrap();
    assert_eq!(err.code, ErrorCode::EAuth);
    assert_eq!(*m.connections.lock().unwrap(), 1);
    assert!(!format!("{err:?}").contains("secret-key-1"));
}

#[tokio::test]
async fn status_stop_and_approval_hit_the_right_routes() {
    let (cfg, m) = boot(Mode::Normal).await;
    assert_eq!(run_status(&cfg, None, "run_1").await.unwrap()["status"], "completed");
    assert_eq!(stop_run(&cfg, None, "run_1").await.unwrap()["status"], "stopping");
    approve_run(&cfg, None, "run_1", "once", Some("req-9")).await.unwrap();
    let seen = m.seen.lock().unwrap().clone();
    assert!(seen.iter().any(|(r, _)| r == "stop"));
    let a = seen.iter().find(|(r, _)| r == "approval:run_1").unwrap();
    let body: Value = serde_json::from_str(&a.1).unwrap();
    assert_eq!(body, json!({"choice":"once","request_id":"req-9"}));
    assert!(approve_run(&cfg, None, "run_1", "yolo", None).await.is_err());
    // ids that could escape the route are refused before any request
    assert!(run_status(&cfg, None, "..").await.is_err());
    assert!(run_status(&cfg, None, "").await.is_err());
}
