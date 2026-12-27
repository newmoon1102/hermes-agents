//! Live accuracy evaluation of the agent against the real model (costs tokens; ignored by default).
//!
//!   ANTHROPIC_API_KEY=sk-ant-... cargo test --test eval_live -- --ignored --nocapture
//!
//! Optional: ATHENA_EVAL_CASES (case file, default ../eval/cases.json), ATHENA_EVAL_MODEL, ATHENA_EVAL_ONLY (a
//! comma-separated list of case ids), ATHENA_EVAL_REPEAT (runs per case, default 1; use 3 to see flaky cases),
//! ATHENA_EVAL_OUT (JSON report, default ../eval/last-report.json; the score card is written next to it as .md). The key is read from the environment only and is
//! never printed or written.

use hermes_companion_lib::anthropic::AnthropicConfig;
use hermes_companion_lib::eval::{load_cases, load_categories, report_md, run_case, table};
use hermes_companion_lib::settings::default_settings;

#[tokio::test]
#[ignore = "calls the Anthropic API and uses tokens"]
async fn live_accuracy_eval() {
    let key = std::env::var("ANTHROPIC_API_KEY").or_else(|_| std::env::var("HERMES_COMPANION_ANTHROPIC_KEY")).expect("set ANTHROPIC_API_KEY");
    let path = std::env::var("ATHENA_EVAL_CASES").unwrap_or_else(|_| "../eval/cases.json".into());
    let settings = default_settings();
    let model = std::env::var("ATHENA_EVAL_MODEL").unwrap_or_else(|_| settings.anthropic_model.clone());
    let repeat: usize = std::env::var("ATHENA_EVAL_REPEAT").ok().and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, 10);
    let only: Vec<String> = std::env::var("ATHENA_EVAL_ONLY").map(|v| v.split(',').map(|s| s.trim().to_string()).collect()).unwrap_or_default();
    let (cases, base) = load_cases(std::path::Path::new(&path)).expect("case file");
    let cfg = AnthropicConfig::from_settings(&settings);
    let mut results = Vec::new();
    println!("model {model}, {} case(s) x {repeat} run(s)", cases.iter().filter(|c| only.is_empty() || only.contains(&c.id)).count());
    for c in cases.iter().filter(|c| only.is_empty() || only.contains(&c.id)) {
        for run in 1..=repeat {
            let r = run_case(&cfg, &key, &model, c, &base, run).await;
            println!("{} {} (run {run}): {} tool call(s), {:.1}s", if r.passed { "ok  " } else { "FAIL" }, c.id, r.tools.len(), r.millis as f64 / 1000.0);
            results.push(r);
        }
    }
    println!("\n{}", table(&results));
    let out = std::env::var("ATHENA_EVAL_OUT").unwrap_or_else(|_| "../eval/last-report.json".into());
    std::fs::write(&out, serde_json::to_vec_pretty(&results).unwrap()).expect("write report");
    let md = std::path::Path::new(&out).with_extension("md");
    let cats = load_categories(std::path::Path::new(&path)).expect("categories");
    std::fs::write(&md, report_md(&model, &cats, &results)).expect("write score card");
    println!("report: {out}\nscore card: {}", md.display());
    assert!(results.iter().all(|r| r.passed), "some cases failed: see the table above");
}
