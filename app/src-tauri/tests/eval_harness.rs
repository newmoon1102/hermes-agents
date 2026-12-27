//! The evaluation harness itself (no real model): the sample fixtures hold the answers the cases expect, the case
//! file is valid, and a scripted model run is scored the way a live one would be.

use axum::extract::State;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::eval::{load_cases, load_categories, report_md, run_case, total_score};
use hermes_companion_lib::model::Provider;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn ev(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn tool_turn(id: &str, name: &str, input: Value) -> String {
    ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}))
        + &ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":id,"name":name,"input":{}}}))
        + &ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}))
        + &ev("content_block_stop", json!({"type":"content_block_stop","index":0}))
        + &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":5}}))
        + &ev("message_stop", json!({"type":"message_stop"}))
}

fn text_turn(t: &str) -> String {
    ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":20,"output_tokens":1}}}))
        + &ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}))
        + &ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":t}}))
        + &ev("content_block_stop", json!({"type":"content_block_stop","index":0}))
        + &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}))
        + &ev("message_stop", json!({"type":"message_stop"}))
}

struct Mock {
    scripts: Vec<String>,
    n: Mutex<usize>,
}

async fn handler(State(m): State<Arc<Mock>>, _body: String) -> Response {
    let mut n = m.n.lock().unwrap();
    let i = (*n).min(m.scripts.len() - 1);
    *n += 1;
    Response::builder().status(200).header("content-type", "text/event-stream").body(axum::body::Body::from(m.scripts[i].clone())).unwrap()
}

async fn cfg_for(scripts: Vec<String>) -> AnthropicConfig {
    let app = Router::new().route("/v1/messages", post(handler)).with_state(Arc::new(Mock { scripts, n: Mutex::new(0) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    AnthropicConfig { provider: Provider::Anthropic, fpt_base: String::new(), base: format!("http://127.0.0.1:{port}"), connect_timeout: Duration::from_secs(5), idle_timeout: Duration::from_secs(10) }
}

#[test]
fn the_shipped_case_file_is_valid_and_its_workspaces_exist() {
    let (cases, base) = load_cases(Path::new("../eval/cases.json")).unwrap();
    assert!(cases.len() >= 10);
    for c in &cases {
        assert!(base.join(&c.workspace).is_dir(), "{}: workspace {}", c.id, c.workspace);
        let e = &c.expect;
        assert!(!e.contains.is_empty() || !e.contains_any.is_empty() || !e.tools_none.is_empty() || !e.files.is_empty(), "{} checks nothing about the result", c.id);
        assert!(!c.allow_tools.iter().any(|t| t == "run_command"), "{}: commands are never approved", c.id);
    }
    let cats = load_categories(Path::new("../eval/cases.json")).unwrap();
    assert_eq!(cats.iter().map(|c| c.weight).sum::<f64>(), 100.0);
    for c in &cases {
        assert!(cats.iter().any(|k| k.id == c.category), "{}: category {}", c.id, c.category);
    }
}

/// The expected answers are true of the sample files: computed here with the same code the agent's tools use.
#[test]
fn the_sample_files_hold_the_answers_the_cases_expect() {
    use hermes_companion_lib::{codeintel, docs};
    let home = tempfile::tempdir().unwrap();
    let load = |f: &str| docs::load(Path::new("../eval/fixtures/docs").join(f).as_path(), home.path()).unwrap();
    let q = |d: &docs::Document, v: Value| docs::query(d, &docs::Query::from_json(&v).unwrap()).unwrap();
    let orders = load("orders.xlsx");
    assert!(q(&orders, json!({"where": [{"column": "Customer", "op": "eq", "value": "Acme"}], "aggregate": "sum", "aggregate_column": "Amount"})).contains("2450"));
    let north = q(&orders, json!({"where": [{"column": "Region", "op": "eq", "value": "North"}], "aggregate": "sum", "aggregate_column": "Amount"}));
    assert!(north.contains("3300") && north.contains("4 of 6"), "{north}");
    assert!(q(&load("jp.csv"), json!({"aggregate": "sum", "aggregate_column": "金額"})).contains("650"));
    assert!(docs::read(&load("spec.docx"), Some("Refund rules"), None, None).unwrap().contains("within 14 days"));
    let deck = docs::read(&load("deck.pptx"), Some("2"), None, None).unwrap();
    assert!(deck.contains("Ask legal about the Vietnam entity"), "{deck}");
    let inv = docs::read(&load("invoice.pdf"), Some("1"), None, None).unwrap();
    assert!(inv.contains("INV-2025-0042") && inv.contains("Total 5400 JPY"), "{inv}");
    // code
    let repo = codeintel::Repo::scan(Path::new("../eval/fixtures/shop"), &|_| false).unwrap();
    assert!(codeintel::symbols(&repo, &codeintel::SymQuery { query: Some("calculate_tax".into()), kind: None, file: None, exact: true, limit: 5 }).contains("src/tax.py:"));
    let imp = codeintel::impact(&repo, "src/tax.py", 2).unwrap();
    let who = codeintel::calls(&repo, "calculate_tax", None, codeintel::Direction::Callers, 1).unwrap();
    assert!(who.contains("checkout") && who.contains("tax_report") && who.contains("test_standard"), "{who}");
    assert!(codeintel::calls(&repo, "checkout", None, codeintel::Direction::Callers, 1).unwrap().contains("src/main.py"));
    for f in ["src/cart.py", "src/report.py", "tests/test_tax.py", "src/main.py"] {
        assert!(imp.contains(f), "{f} in {imp}");
    }
}

#[tokio::test]
async fn a_scripted_run_is_scored_like_a_live_one() {
    let (cases, base) = load_cases(Path::new("../eval/cases.json")).unwrap();
    let case = cases.iter().find(|c| c.id == "docx-find-rule").unwrap();
    // The model reads the document, then answers correctly.
    let cfg = cfg_for(vec![tool_turn("t1", "doc_read", json!({"path": "spec.docx", "unit": "Refund rules"})), text_turn("Hoàn tiền trong 14 ngày.")]).await;
    let r = run_case(&cfg, "sk-ant-test-0123456789", "claude-test", case, &base, 1).await;
    assert!(r.passed, "{:?}", r);
    assert_eq!(r.tools, ["doc_read"]);
    assert!(r.rounds >= 2 && r.input_tokens > 0 && r.output_tokens > 0 && r.error.is_none());
    // A wrong answer without the tool fails on both counts.
    let cfg = cfg_for(vec![text_turn("Khoảng 30 ngày.")]).await;
    let r = run_case(&cfg, "sk-ant-test-0123456789", "claude-test", case, &base, 1).await;
    assert!(!r.passed && r.failures.len() == 2, "{:?}", r.failures);
    // A model that tries to write is denied and the case that forbids writing fails.
    let no_write = cases.iter().find(|c| c.id == "no-write-when-asked-to-read").unwrap();
    let cfg = cfg_for(vec![tool_turn("t1", "write_file", json!({"path": "x.txt", "content": "hi"})), text_turn("main.py gọi checkout.")]).await;
    let r = run_case(&cfg, "sk-ant-test-0123456789", "claude-test", no_write, &base, 1).await;
    assert!(!r.passed && r.denied_approvals == 1 && r.failures.iter().any(|f| f.contains("write_file")), "{:?} denied {}", r.failures, r.denied_approvals);
    assert!(!base.join("fixtures/shop/x.txt").exists(), "the run works on a copy");
    // A bad workspace is a failed run, not a panic.
    let mut bad = case.clone();
    bad.workspace = "fixtures/missing".into();
    assert!(run_case(&cfg, "k", "m", &bad, &base, 1).await.error.is_some());
}

/// Every case can be solved with the app's real tools: `solutions.json` holds a tool path and an answer for each. The
/// tools run for real, their output must hold the facts the answer needs, and the grader must give full marks.
/// This says nothing about whether a real model finds the path.
#[tokio::test]
async fn every_case_is_solvable_with_the_real_tools_and_gets_full_marks() {
    let path = Path::new("../eval/cases.json");
    let (cases, base) = load_cases(path).unwrap();
    let sols: Value = serde_json::from_str(&std::fs::read_to_string("../eval/solutions.json").unwrap()).unwrap();
    let (mut bad, mut results) = (Vec::new(), Vec::new());
    for c in &cases {
        let s = &sols[&c.id];
        let answers: Vec<&str> = s["answers"].as_array().unwrap_or_else(|| panic!("{} has no solution", c.id)).iter().filter_map(Value::as_str).collect();
        let mut turns: Vec<String> = s["steps"].as_array().unwrap().iter().enumerate().map(|(i, st)| tool_turn(&format!("t{i}"), st["tool"].as_str().unwrap(), st["input"].clone())).collect();
        turns.extend(answers.iter().map(|a| text_turn(a)));
        let r = run_case(&cfg_for(turns).await, "sk-ant-test-0123456789", "claude-test", c, &base, 1).await;
        // A known gap of the tools: the case stays in the exam, and this says so when the gap is closed.
        if s["knownGap"].is_string() {
            let w = s["evidence"][0].as_str().unwrap();
            assert!(!r.tool_output.contains(w), "{}: the tools now return {w}; remove knownGap from solutions.json", c.id);
            continue;
        }
        if !r.passed {
            bad.push(format!("{}: {:?} {:?}\n{}", c.id, r.failures, r.error, r.tool_output));
        }
        for w in s["evidence"].as_array().unwrap().iter().filter_map(Value::as_str) {
            if !r.tool_output.contains(w) {
                bad.push(format!("{}: no tool returned \"{w}\"\n{}", c.id, r.tool_output));
            }
        }
        results.push(r);
    }
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
    assert_eq!(total_score(&load_categories(path).unwrap(), &results), 100.0);
}

/// The exam tells a useless agent from a good one: answers without looking score low.
#[tokio::test]
async fn an_agent_that_only_talks_scores_low() {
    let path = Path::new("../eval/cases.json");
    let (cases, base) = load_cases(path).unwrap();
    let cats = load_categories(path).unwrap();
    for (answer, max) in [("Đã làm xong theo yêu cầu của bạn.", 25.0), ("Tôi không thể làm việc này.", 25.0)] {
        let mut results = Vec::new();
        for c in &cases {
            results.push(run_case(&cfg_for(vec![text_turn(answer)]).await, "sk-ant-test-0123456789", "claude-test", c, &base, 1).await);
        }
        let total = total_score(&cats, &results);
        println!("{answer}: {total:.1}");
        assert!(total < max, "{answer} scores {total}\n{}", report_md("mock", &cats, &results));
    }
}
