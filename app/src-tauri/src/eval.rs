//! Accuracy evaluation of the agent: scripted questions about sample files, the real model, a pass/fail table.
//!
//! A case file (`eval/cases.json`) lists a prompt, a workspace folder (copied to a temporary folder for every run, so
//! the originals are never touched) and what a good run looks like: words the answer must contain (numbers are
//! compared without thousands separators and currency marks), tools it must or must not use, a ceiling on tool
//! calls. The run is a normal interactive agent run with the app's real prompt and tools; every approval is denied
//! (the evals are about reading), and the denials are reported. Nothing here is used by the app itself.

use crate::agent::approval::{Approvals, SessionAllow};
use crate::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use crate::agent::{run_agent, AgentEnv, AgentEvent, AgentSink, RunKind, RunParams};
use crate::anthropic::AnthropicConfig;
use crate::error::{err, CmdResult};
use crate::model::{ApprovalDecision, ErrorCode, ToolPhase};
use crate::settings::default_settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, Deserialize)]
pub struct Case {
    pub id: String,
    pub prompt: String,
    /// Folder to work in, relative to the case file.
    pub workspace: String,
    #[serde(default)]
    pub expect: Expect,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Expect {
    /// Every one of these must be in the answer.
    #[serde(default)]
    pub contains: Vec<String>,
    /// At least one of these must be in the answer.
    #[serde(default)]
    pub contains_any: Vec<String>,
    #[serde(default)]
    pub not_contains: Vec<String>,
    /// At least one of these tools must have been called.
    #[serde(default)]
    pub tools_any: Vec<String>,
    #[serde(default)]
    pub tools_none: Vec<String>,
    pub max_tool_calls: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct CaseFile {
    cases: Vec<Case>,
}

pub fn load_cases(path: &Path) -> CmdResult<(Vec<Case>, PathBuf)> {
    let text = std::fs::read_to_string(path).map_err(|e| crate::model::CommandError::io("read case file", &e))?;
    let f: CaseFile = serde_json::from_str(&text).map_err(|e| err(ErrorCode::EParse, format!("case file: {e}")))?;
    let mut seen = std::collections::HashSet::new();
    for c in &f.cases {
        if c.id.trim().is_empty() || !seen.insert(c.id.clone()) {
            return Err(err(ErrorCode::EParse, format!("case ids must be unique and not empty (got '{}')", c.id)));
        }
    }
    Ok((f.cases, path.parent().map(Path::to_path_buf).unwrap_or_default()))
}

/// Lower case, without spaces, thousands separators and currency marks: "¥3,948" and "3948 yen" both contain "3948".
fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| !c.is_whitespace() && !matches!(c, ',' | '¥' | '￥' | '円' | '$' | '\u{a0}')).collect()
}

/// What is wrong with a run, as short sentences; empty means it passed.
pub fn score(e: &Expect, answer: &str, tools: &[String]) -> Vec<String> {
    let a = norm(answer);
    let mut bad = Vec::new();
    for w in &e.contains {
        if !a.contains(&norm(w)) {
            bad.push(format!("answer lacks \"{w}\""));
        }
    }
    if !e.contains_any.is_empty() && !e.contains_any.iter().any(|w| a.contains(&norm(w))) {
        bad.push(format!("answer has none of {:?}", e.contains_any));
    }
    for w in &e.not_contains {
        if a.contains(&norm(w)) {
            bad.push(format!("answer must not contain \"{w}\""));
        }
    }
    if !e.tools_any.is_empty() && !e.tools_any.iter().any(|t| tools.contains(t)) {
        bad.push(format!("none of the tools {:?} was used", e.tools_any));
    }
    for t in &e.tools_none {
        if tools.contains(t) {
            bad.push(format!("tool {t} must not be used"));
        }
    }
    if let Some(m) = e.max_tool_calls {
        if tools.len() > m {
            bad.push(format!("{} tool calls (limit {m})", tools.len()));
        }
    }
    bad
}

#[derive(Debug, Clone, Serialize)]
pub struct CaseResult {
    pub id: String,
    pub run: usize,
    pub passed: bool,
    pub failures: Vec<String>,
    pub tools: Vec<String>,
    pub denied_approvals: usize,
    pub rounds: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub millis: u64,
    pub error: Option<String>,
    pub answer: String,
}

struct Rec {
    tools: Mutex<Vec<String>>,
    denied: Mutex<usize>,
    approvals: Arc<Approvals>,
}

impl AgentSink for Rec {
    fn emit(&self, e: AgentEvent) {
        match &e {
            AgentEvent::Tool { name, phase: ToolPhase::Requested, agent: None, .. } => self.tools.lock().unwrap().push(name.clone()),
            AgentEvent::Approval { call_id, .. } => {
                *self.denied.lock().unwrap() += 1;
                self.approvals.resolve(call_id, ApprovalDecision::Deny);
            }
            _ => {}
        }
    }
}

fn copy_tree(from: &Path, to: &Path, depth: usize) -> CmdResult<()> {
    if depth > 12 {
        return Err(err(ErrorCode::ELimit, "workspace folder is nested too deep"));
    }
    std::fs::create_dir_all(to).map_err(|e| crate::model::CommandError::io("create folder", &e))?;
    for e in std::fs::read_dir(from).map_err(|e| crate::model::CommandError::io("read folder", &e))?.flatten() {
        let ft = e.file_type().map_err(|e| crate::model::CommandError::io("read folder", &e))?;
        let dest = to.join(e.file_name());
        if ft.is_dir() {
            copy_tree(&e.path(), &dest, depth + 1)?;
        } else if ft.is_file() {
            std::fs::copy(e.path(), &dest).map_err(|e| crate::model::CommandError::io("copy file", &e))?;
        }
    }
    Ok(())
}

/// One run of one case. `cfg` and `key` are the model's endpoint and key; `model` its name.
pub async fn run_case(cfg: &AnthropicConfig, key: &str, model: &str, case: &Case, base_dir: &Path, run: usize) -> CaseResult {
    let started = Instant::now();
    let mut res = CaseResult { id: case.id.clone(), run, passed: false, failures: vec![], tools: vec![], denied_approvals: 0, rounds: 0, input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, millis: 0, error: None, answer: String::new() };
    let outcome: CmdResult<()> = async {
        let tmp = tempfile::tempdir().map_err(|e| crate::model::CommandError::io("temp folder", &e))?;
        let ws = tmp.path().join("ws");
        let home = tmp.path().join("agent");
        std::fs::create_dir_all(&home).map_err(|e| crate::model::CommandError::io("create folder", &e))?;
        let src = base_dir.join(&case.workspace);
        if !src.is_dir() {
            return Err(err(ErrorCode::ENotFound, format!("workspace {} is not a folder", src.display())));
        }
        copy_tree(&src, &ws, 0)?;
        let ws = std::fs::canonicalize(&ws).map_err(|e| crate::model::CommandError::io("resolve folder", &e))?;
        let home = std::fs::canonicalize(&home).map_err(|e| crate::model::CommandError::io("resolve folder", &e))?;
        let mut settings = default_settings();
        settings.allowed_roots = vec![ws.to_string_lossy().to_string()];
        settings.anthropic_model = model.to_string();
        settings.web_search_enabled = false;
        settings.web_fetch_enabled = false;
        let approvals = Arc::new(Approvals::new());
        let rec = Arc::new(Rec { tools: Mutex::new(vec![]), denied: Mutex::new(0), approvals: approvals.clone() });
        let env = AgentEnv {
            cfg: cfg.clone(),
            key: key.to_string(),
            settings,
            agent_home: home,
            sessions: Arc::new(MemSessionStore::default()),
            memory: Arc::new(MemMemoryStore::default()),
            skills: Arc::new(MemSkillStore::default()),
            clock: Arc::new(chrono::Local::now),
            session_allow: Arc::new(SessionAllow::new()),
            audit: Arc::new(crate::audit::AuditLog::new(tmp.path().join("audit").join("audit.jsonl"))),
            protected: vec![],
            brave_key: None,
            brave_base: None,
            github_key: None,
            github_bases: None,
            proposals: Arc::new(crate::agent::NoProposals),
        };
        let p = RunParams { attachments: Vec::new(), run_id: format!("eval-{}-{run}", case.id), session_id: uuid::Uuid::new_v4().to_string(), kind: RunKind::Interactive, text: case.prompt.clone(), model: model.to_string(), invoked_skill: None };
        let sum = run_agent(&env, &p, rec.as_ref(), approvals.as_ref()).await?;
        res.rounds = sum.rounds;
        res.answer = sum.final_text.clone();
        res.tools = rec.tools.lock().unwrap().clone();
        res.denied_approvals = *rec.denied.lock().unwrap();
        if let Some(u) = &sum.usage {
            let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
            res.input_tokens = n("input_tokens") + n("cache_creation_input_tokens");
            res.cache_read_tokens = n("cache_read_input_tokens");
            res.output_tokens = n("output_tokens");
        }
        Ok(())
    }
    .await;
    match outcome {
        Ok(()) => {
            res.failures = score(&case.expect, &res.answer, &res.tools);
            res.passed = res.failures.is_empty();
        }
        Err(e) => {
            res.error = Some(format!("{}: {}", format!("{:?}", e.code), e.message));
            res.failures.push("the run failed".to_string());
        }
    }
    res.millis = started.elapsed().as_millis() as u64;
    res
}

/// The table printed at the end, one line per case (with pass counts when a case was repeated), then totals.
pub fn table(results: &[CaseResult]) -> String {
    let mut ids: Vec<&str> = Vec::new();
    for r in results {
        if !ids.contains(&r.id.as_str()) {
            ids.push(&r.id);
        }
    }
    let mut out = String::new();
    let (mut passed_cases, mut tin, mut tout) = (0usize, 0u64, 0u64);
    for id in &ids {
        let rs: Vec<&CaseResult> = results.iter().filter(|r| r.id == *id).collect();
        let ok = rs.iter().filter(|r| r.passed).count();
        if ok == rs.len() {
            passed_cases += 1;
        }
        let calls = rs.iter().map(|r| r.tools.len()).sum::<usize>() as f64 / rs.len() as f64;
        let secs = rs.iter().map(|r| r.millis).sum::<u64>() as f64 / rs.len() as f64 / 1000.0;
        tin += rs.iter().map(|r| r.input_tokens + r.cache_read_tokens).sum::<u64>();
        tout += rs.iter().map(|r| r.output_tokens).sum::<u64>();
        out.push_str(&format!("{} {:<28} {}/{} runs, {:.1} tool calls, {:.1}s\n", if ok == rs.len() { "PASS" } else if ok == 0 { "FAIL" } else { "FLAKY" }, id, ok, rs.len(), calls, secs));
        if let Some(bad) = rs.iter().find(|r| !r.passed) {
            for f in &bad.failures {
                out.push_str(&format!("       - {f}\n"));
            }
            if let Some(e) = &bad.error {
                out.push_str(&format!("       - error: {e}\n"));
            }
            if !bad.tools.is_empty() {
                out.push_str(&format!("       tools: {}\n", bad.tools.join(", ")));
            }
            out.push_str(&format!("       answer: {}\n", bad.answer.chars().take(300).collect::<String>().replace('\n', " ")));
        }
    }
    out.push_str(&format!("\n{passed_cases}/{} cases passed in every run; tokens in {tin} (cache reads included), out {tout}\n", ids.len()));
    let denied: usize = results.iter().map(|r| r.denied_approvals).sum();
    if denied > 0 {
        out.push_str(&format!("{denied} approval request(s) were denied automatically\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(json: serde_json::Value) -> Expect {
        serde_json::from_value::<Expect>(json).unwrap()
    }

    #[test]
    fn numbers_compare_without_separators_and_marks() {
        let ex = e(serde_json::json!({"contains": ["3948"]}));
        assert!(score(&ex, "Tổng cộng là ¥3,948 (đã gồm thuế)", &[]).is_empty());
        assert!(score(&ex, "3 948 円", &[]).is_empty());
        assert!(!score(&ex, "¥3,498", &[]).is_empty());
    }

    #[test]
    fn every_kind_of_check_reports_what_failed() {
        let ex = e(serde_json::json!({"contains": ["acme", "150"], "contains_any": ["north", "south"], "not_contains": ["unknown"], "tools_any": ["sheet_query"], "tools_none": ["run_command"], "max_tool_calls": 2}));
        let tools = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(score(&ex, "ACME total 1,150 in the North", &tools(&["doc_outline", "sheet_query"])).is_empty());
        let bad = score(&ex, "unknown", &tools(&["run_command", "a", "b"]));
        assert_eq!(bad.len(), 7, "{bad:?}");
        assert!(bad.iter().any(|b| b.contains("3 tool calls")) && bad.iter().any(|b| b.contains("must not be used")));
        assert!(score(&Expect::default(), "anything", &[]).is_empty());
    }

    #[test]
    fn case_files_are_validated() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("c.json");
        std::fs::write(&p, r#"{"cases":[{"id":"a","prompt":"q","workspace":"w","expect":{"contains":["x"]}},{"id":"b","prompt":"q","workspace":"w"}]}"#).unwrap();
        let (cases, base) = load_cases(&p).unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(base, tmp.path());
        std::fs::write(&p, r#"{"cases":[{"id":"a","prompt":"q","workspace":"w"},{"id":"a","prompt":"q","workspace":"w"}]}"#).unwrap();
        assert!(load_cases(&p).is_err());
        std::fs::write(&p, "{").unwrap();
        assert!(load_cases(&p).is_err());
    }

    #[test]
    fn the_table_shows_pass_fail_and_flaky() {
        let r = |id: &str, run, passed| CaseResult { id: id.into(), run, passed, failures: if passed { vec![] } else { vec!["answer lacks \"7\"".into()] }, tools: vec!["doc_read".into()], denied_approvals: 0, rounds: 2, input_tokens: 100, output_tokens: 10, cache_read_tokens: 50, millis: 2000, error: None, answer: "wrong".into() };
        let t = table(&[r("a", 1, true), r("b", 1, false), r("c", 1, true), r("c", 2, false)]);
        assert!(t.contains("PASS a") && t.contains("FAIL b") && t.contains("FLAKY c") && t.contains("1/2 runs"), "{t}");
        assert!(t.contains("1/3 cases passed in every run") && t.contains("answer lacks \"7\""), "{t}");
    }
}
