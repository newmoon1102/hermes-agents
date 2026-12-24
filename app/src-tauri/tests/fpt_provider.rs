//! FPT Smart Cloud adapter: pure body translation and streaming against an in-process axum mock (no network, no
//! real key). Every call goes through `anthropic::stream_turn` / `summarize`, so the dispatch is covered too.

mod common;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use axum::Router;
use common::*;
use hermes_companion_lib::anthropic::{stream_turn, summarize, AnthropicConfig, TurnRequest, TurnResult};
use hermes_companion_lib::error::CmdResult;
use hermes_companion_lib::fpt::build_body;
use hermes_companion_lib::model::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY: &str = "fpt-SECRET-key-123";

#[derive(Clone, Default)]
struct Mock {
    status: u16,
    /// Sent as separate network chunks.
    chunks: Vec<Vec<u8>>,
    /// Keep the connection open after the chunks.
    hang: bool,
    location: Option<String>,
    seen: Arc<Mutex<Vec<(String, HeaderMap, String)>>>,
}

async fn handler(State(m): State<Mock>, uri: Uri, headers: HeaderMap, body: String) -> Response {
    use futures_util::StreamExt;
    m.seen.lock().unwrap().push((uri.to_string(), headers, body));
    let chunks = futures_util::stream::iter(m.chunks.into_iter().map(Ok::<_, std::convert::Infallible>));
    let body = if m.hang { Body::from_stream(chunks.chain(futures_util::stream::pending())) } else { Body::from_stream(chunks) };
    let mut r = Response::builder().status(m.status).header("content-type", "text/event-stream");
    if let Some(l) = m.location {
        r = r.header("location", l);
    }
    r.body(body).unwrap()
}

async fn start(m: Mock) -> (AnthropicConfig, Mock) {
    let app = Router::new().fallback(handler).with_state(m.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // `base` is unusable: an FPT run must never contact the Anthropic address.
    let cfg = AnthropicConfig { provider: Provider::Fpt, fpt_base: format!("http://127.0.0.1:{port}/gw"), base: "http://127.0.0.1:1".into(), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(5) };
    (cfg, m)
}

fn sse(events: &[Value]) -> Mock {
    let mut chunks: Vec<Vec<u8>> = events.iter().map(|e| format!("data: {e}\n\n").into_bytes()).collect();
    chunks.push(b"data: [DONE]\n\n".to_vec());
    Mock { status: 200, chunks, ..Mock::default() }
}

fn delta(d: Value) -> Value {
    json!({"id":"c","choices":[{"index":0,"delta":d,"finish_reason":null}]})
}

fn end(reason: &str) -> Value {
    json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":reason}]})
}

fn call(index: u64, id: Option<&str>, name: Option<&str>, args: &str) -> Value {
    let mut f = json!({"arguments": args});
    if let Some(n) = name {
        f["name"] = json!(n);
    }
    let mut c = json!({"index": index, "function": f});
    if let Some(i) = id {
        c["id"] = json!(i);
        c["type"] = json!("function");
    }
    delta(json!({"tool_calls": [c]}))
}

fn req(messages: Vec<Value>) -> TurnRequest {
    TurnRequest { model: "Llama-3.3-70B-Instruct".into(), system: String::new(), system_tail: String::new(), long_ttl: false, messages, tools: vec![] }
}

fn hi() -> TurnRequest {
    req(vec![json!({"role":"user","content":"hi"})])
}

async fn run(m: Mock) -> CmdResult<TurnResult> {
    let (cfg, _m) = start(m).await;
    stream_turn(&cfg, KEY, &hi(), &CollectSink::default()).await
}

// ---- C1: body ----

#[test]
fn exact_body_of_a_conversation_with_parallel_tool_calls() {
    let r = TurnRequest {
        model: "m".into(),
        system: "STABLE".into(),
        system_tail: "TAIL".into(),
        long_ttl: true,
        messages: vec![
            json!({"role":"user","content":"q1"}),
            json!({"role":"assistant","content":[
                {"type":"thinking","thinking":"SECRET-THOUGHT","signature":"s"},
                {"type":"redacted_thinking","data":"RED"},
                {"type":"server_tool_use","id":"srv","name":"web_search","input":{"query":"SRV"}},
                {"type":"web_search_tool_result","tool_use_id":"srv","content":[{"type":"web_search_result","url":"WEB"}]},
                {"type":"text","text":"Reading.","cache_control":{"type":"ephemeral"}},
                {"type":"tool_use","id":"t1","name":"read_file","input":{"path":"a \"b\".txt"}},
                {"type":"tool_use","id":"t2","name":"list_dir","input":{}}]}),
            json!({"role":"user","content":[
                {"type":"text","text":"and also this"},
                {"type":"tool_result","tool_use_id":"t1","content":"one"},
                {"type":"tool_result","tool_use_id":"t2","content":[{"type":"text","text":"two"},{"type":"text","text":"three"}],"is_error":true,"cache_control":{"type":"ephemeral"}}]}),
            json!({"role":"assistant","content":[{"type":"tool_use","id":"t3","name":"list_dir","input":{"path":"x"}}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t3","content":"ok"}]}),
        ],
        tools: vec![
            json!({"type":"web_search_20250305","name":"web_search","max_uses":5}),
            json!({"name":"read_file","description":"Read","input_schema":{"type":"object","properties":{"path":{"type":"string"}}},"cache_control":{"type":"ephemeral"}}),
        ],
    };
    let expected = json!({
        "model": "m",
        "max_tokens": hermes_companion_lib::fpt::FPT_MAX_TOKENS,
        "stream": true,
        "stream_options": {"include_usage": true},
        "messages": [
            {"role":"system","content":"STABLE\n\nTAIL"},
            {"role":"user","content":"q1"},
            {"role":"assistant","content":"Reading.","tool_calls":[
                {"id":"t1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"a \\\"b\\\".txt\"}"}},
                {"id":"t2","type":"function","function":{"name":"list_dir","arguments":"{}"}}]},
            {"role":"tool","tool_call_id":"t1","content":"one"},
            {"role":"tool","tool_call_id":"t2","content":"two\n\nthree"},
            {"role":"user","content":"and also this"},
            {"role":"assistant","content":null,"tool_calls":[
                {"id":"t3","type":"function","function":{"name":"list_dir","arguments":"{\"path\":\"x\"}"}}]},
            {"role":"tool","tool_call_id":"t3","content":"ok"},
        ],
        "tools": [{"type":"function","function":{"name":"read_file","description":"Read","parameters":{"type":"object","properties":{"path":{"type":"string"}}}}}],
    });
    assert_eq!(build_body(&r), expected);
}

#[test]
fn empty_parts_are_left_out_and_images_become_a_note() {
    let server_only = vec![json!({"type":"web_search_20250305","name":"web_search"})];
    let mut r = req(vec![
        json!({"role":"user","content":"  "}),
        json!({"role":"assistant","content":[{"type":"thinking","thinking":"x","signature":"s"}]}),
        json!({"role":"user","content":[{"type":"text","text":"look"},{"type":"image","source":{"type":"base64","data":"IMGDATA"}}]}),
    ]);
    r.tools = server_only;
    r.system_tail = "TAIL".into();
    let b = build_body(&r);
    assert!(b.get("tools").is_none(), "no client tool left: no tools field");
    let m = b["messages"].as_array().unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m[0], json!({"role":"system","content":"TAIL"}));
    let text = m[1]["content"].as_str().unwrap();
    assert!(text.starts_with("look\n\n[image omitted"), "{text}");
    assert!(!b.to_string().contains("IMGDATA"));
    r.system_tail.clear();
    assert_eq!(build_body(&r)["messages"][0]["role"], "user", "no empty system message");
}

// ---- C2: streaming ----

#[tokio::test]
async fn text_request_and_reply() {
    let mut m = sse(&[
        delta(json!({"role":"assistant","content":""})),
        delta(json!({"reasoning_content":"HIDDEN"})),
        delta(json!({"content":"Xin"})),
        delta(json!({"content":" chào","reasoning":"HIDDEN"})),
        end("stop"),
        json!({"id":"c","choices":[],"usage":{"prompt_tokens":100,"completion_tokens":7,"total_tokens":107,"prompt_tokens_details":{"cached_tokens":30}}}),
    ]);
    // Cut inside the two-byte "à" as well: chunk borders must not matter.
    let all = m.chunks.concat();
    let cut = all.windows(2).position(|w| w == "à".as_bytes()).unwrap() + 1;
    m.chunks = vec![all[..cut].to_vec(), all[cut..].to_vec()];
    let (cfg, m) = start(m).await;
    let sink = CollectSink::default();
    let r = stream_turn(&cfg, KEY, &hi(), &sink).await.unwrap();
    assert_eq!(sink.deltas(), ["Xin", " chào"]);
    assert_eq!(sink.statuses(), [RunState::Streaming]);
    assert_eq!(r.content, vec![json!({"type":"text","text":"Xin chào"})]);
    assert_eq!(r.stop_reason, "end_turn");
    assert_eq!(r.usage.unwrap(), json!({"input_tokens":70,"cache_read_input_tokens":30,"output_tokens":7}));
    let seen = m.seen.lock().unwrap();
    let (uri, headers, body) = &seen[0];
    assert_eq!(uri, "/gw/chat/completions");
    assert_eq!(headers.get("authorization").unwrap(), &format!("Bearer {KEY}"));
    assert_eq!(headers.values().filter(|v| v.to_str().unwrap_or("").contains(KEY)).count(), 1);
    assert!(headers.get("x-api-key").is_none() && headers.get("anthropic-version").is_none());
    assert!(!body.contains(KEY));
    assert_eq!(serde_json::from_str::<Value>(body).unwrap(), build_body(&hi()));
}

#[tokio::test]
async fn usage_without_cached_tokens_has_no_cache_counter() {
    let r = run(sse(&[delta(json!({"content":"a"})), end("stop"), json!({"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":3,"prompt_tokens_details":null}})])).await.unwrap();
    assert_eq!(r.usage.unwrap(), json!({"input_tokens":12,"output_tokens":3}));
    let r = run(sse(&[delta(json!({"content":"a"})), end("stop")])).await.unwrap();
    assert!(r.usage.is_none());
}

#[tokio::test]
async fn parallel_tool_calls_split_over_chunks() {
    let r = run(sse(&[
        delta(json!({"content":"Reading."})),
        call(0, Some("call_a"), Some("read_file"), ""),
        call(0, None, None, "{\"path\": \"a/"),
        call(1, Some("call_b"), Some("list_dir"), "{\"path\""),
        call(0, None, None, "b.txt\", \"limit\": 5}"),
        call(1, None, None, ":\"x\"}"),
        end("tool_calls"),
    ]))
    .await
    .unwrap();
    assert_eq!(r.stop_reason, "tool_use");
    assert_eq!(
        r.content,
        vec![
            json!({"type":"text","text":"Reading."}),
            json!({"type":"tool_use","id":"call_a","name":"read_file","input":{"path":"a/b.txt","limit":5}}),
            json!({"type":"tool_use","id":"call_b","name":"list_dir","input":{"path":"x"}}),
        ]
    );
}

#[tokio::test]
async fn missing_or_reused_call_ids_get_a_unique_one() {
    let (cfg, _m) = start(sse(&[call(0, None, Some("list_dir"), "{}"), call(1, Some("old"), Some("list_dir"), "{}"), call(2, Some("new"), Some("list_dir"), "{}"), end("tool_calls")])).await;
    let history = req(vec![
        json!({"role":"user","content":"q"}),
        json!({"role":"assistant","content":[{"type":"tool_use","id":"old","name":"list_dir","input":{}}]}),
        json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"old","content":"r"}]}),
    ]);
    let r = stream_turn(&cfg, KEY, &history, &CollectSink::default()).await.unwrap();
    let ids: Vec<&str> = r.content.iter().map(|b| b["id"].as_str().unwrap()).collect();
    assert!(ids[0].starts_with("fpt_call_") && ids[1].starts_with("fpt_call_"), "{ids:?}");
    assert_ne!(ids[0], ids[1]);
    assert_eq!(ids[2], "new");
}

#[tokio::test]
async fn malformed_arguments_become_an_empty_input() {
    for bad in ["{\"path\": ", "not json", "[1]", ""] {
        let r = run(sse(&[call(0, Some("c"), Some("read_file"), bad), end("tool_calls")])).await.unwrap();
        assert_eq!(r.stop_reason, "tool_use");
        assert_eq!(r.content, vec![json!({"type":"tool_use","id":"c","name":"read_file","input":{}})], "{bad}");
    }
}

#[tokio::test]
async fn a_call_cut_off_by_the_token_limit_is_dropped() {
    let r = run(sse(&[delta(json!({"content":"t"})), call(0, Some("c"), Some("read_file"), "{\"path\": "), end("length")])).await.unwrap();
    assert_eq!(r.stop_reason, "max_tokens");
    assert_eq!(r.content, vec![json!({"type":"text","text":"t"})]);
}

#[tokio::test]
async fn finish_reasons() {
    for (from, to) in [("stop", "end_turn"), ("tool_calls", "tool_use"), ("length", "max_tokens"), ("content_filter", "refusal")] {
        let r = run(sse(&[delta(json!({"content":"a"})), end(from)])).await.unwrap();
        assert_eq!(r.stop_reason, to, "{from}");
    }
    let r = run(sse(&[delta(json!({"content":"a"}))])).await.unwrap();
    assert_eq!(r.stop_reason, "end_turn", "no reason before [DONE]");
    let r = run(sse(&[call(0, Some("c"), Some("list_dir"), "{}"), end("stop")])).await.unwrap();
    assert_eq!(r.stop_reason, "tool_use", "calls that ended with stop still run");
}

#[tokio::test]
async fn a_stream_without_done_needs_a_finish_reason() {
    let mut m = sse(&[delta(json!({"content":"a"})), end("stop")]);
    m.chunks.pop();
    assert_eq!(run(m.clone()).await.unwrap().stop_reason, "end_turn");
    m.chunks.pop();
    assert_eq!(run(m).await.unwrap_err().code, ErrorCode::EProtocol);
}

#[tokio::test]
async fn http_errors_map_and_never_leak_the_key() {
    for (status, code) in [(401, ErrorCode::EAuth), (403, ErrorCode::EAuth), (429, ErrorCode::EBusy), (400, ErrorCode::EHttp), (500, ErrorCode::EHttp)] {
        // The key sits across the 500 character cut, so masking after the cut would leave a part of it.
        let msg = format!("{} {KEY}", "x".repeat(480));
        for body in [json!({"error":{"message":msg,"type":"some_error","code":status}}).to_string(), msg.clone()] {
            let e = run(Mock { status, chunks: vec![body.into_bytes()], ..Mock::default() }).await.unwrap_err();
            assert_eq!(e.code, code, "{status}");
            let detail = e.detail.clone().unwrap();
            assert!(detail.starts_with(&format!("HTTP {status}: ")), "{detail}");
            assert!(detail.len() < 600);
            assert!(!format!("{e:?}").contains("fpt-SEC"), "key leaked: {e:?}");
        }
    }
}

#[tokio::test]
async fn an_error_inside_the_stream_fails_the_turn() {
    let e = run(sse(&[delta(json!({"content":"a"})), json!({"error":{"message":format!("slow down {KEY}"),"type":"x","code":"429"}})])).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EBusy);
    assert!(e.detail.as_deref().unwrap().contains("slow down ***"));
    let e = run(sse(&[json!({"error":"plain text"})])).await.unwrap_err();
    assert_eq!((e.code, e.detail.as_deref()), (ErrorCode::EHttp, Some("plain text")));
}

#[tokio::test]
async fn redirects_are_refused() {
    let (target, other) = start(sse(&[end("stop")])).await;
    let e = run(Mock { status: 307, location: Some(format!("{}/x", target.fpt_base)), ..Mock::default() }).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::EHttp);
    assert!(other.seen.lock().unwrap().is_empty(), "the redirect target must not be contacted");
}

#[tokio::test]
async fn idle_stream_times_out() {
    let (mut cfg, _m) = start(Mock { status: 200, chunks: vec![format!("data: {}\n\n", delta(json!({"content":"a"}))).into_bytes()], hang: true, ..Mock::default() }).await;
    cfg.idle_timeout = Duration::from_millis(300);
    // The outer limit is below the send timeout, so only the idle timeout of the stream can end this in time.
    let r = tokio::time::timeout(Duration::from_secs(4), stream_turn(&cfg, KEY, &hi(), &CollectSink::default())).await;
    assert_eq!(r.expect("no idle timeout").unwrap_err().code, ErrorCode::ETimeout);
}

#[tokio::test]
async fn unusable_requests_are_config_errors() {
    let (cfg, m) = start(sse(&[end("stop")])).await;
    let only_assistant = req(vec![json!({"role":"assistant","content":"x"})]);
    assert_eq!(stream_turn(&cfg, KEY, &only_assistant, &CollectSink::default()).await.unwrap_err().code, ErrorCode::EConfig);
    assert_eq!(stream_turn(&cfg, "bad\nkey", &hi(), &CollectSink::default()).await.unwrap_err().code, ErrorCode::EConfig);
    assert!(m.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn summarize_sends_a_plain_request_and_returns_the_text() {
    let (cfg, m) = start(sse(&[delta(json!({"content":"Tóm "})), delta(json!({"content":"tắt"})), end("length"), json!({"choices":[],"usage":{"prompt_tokens":9,"completion_tokens":2}})])).await;
    let s = summarize(&cfg, KEY, "m", "SYS", "text", 4000).await.unwrap();
    assert_eq!((s.text.as_str(), s.stop_reason.as_str()), ("Tóm tắt", "max_tokens"));
    assert_eq!(s.usage.unwrap(), json!({"input_tokens":9,"output_tokens":2}));
    let body: Value = serde_json::from_str(&m.seen.lock().unwrap()[0].2).unwrap();
    assert_eq!(
        body,
        json!({"model":"m","max_tokens":4000,"stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"system","content":"SYS"},{"role":"user","content":"text"}]})
    );
    let (cfg, _m) = start(sse(&[delta(json!({"content":"partial"})), end("content_filter")])).await;
    assert_eq!(summarize(&cfg, KEY, "m", "SYS", "text", 4000).await.unwrap_err().code, ErrorCode::EHttp);
    let (cfg, _m) = start(Mock { status: 401, chunks: vec![KEY.into()], ..Mock::default() }).await;
    let e = summarize(&cfg, KEY, "m", "SYS", "text", 4000).await.unwrap_err();
    assert!(e.code == ErrorCode::EAuth && !format!("{e:?}").contains(KEY));
}

#[test]
fn fpt_reply_cap_is_below_the_anthropic_cap() {
    assert!(hermes_companion_lib::fpt::FPT_MAX_TOKENS < MAX_TOKENS_ANTHROPIC);
}
const MAX_TOKENS_ANTHROPIC: u32 = hermes_companion_lib::anthropic::MAX_TOKENS;
