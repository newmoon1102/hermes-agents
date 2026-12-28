//! Accuracy evaluation of the agent: scripted questions about sample files, the real model, a pass/fail table.
//!
//! A case file (`eval/cases.json`) lists a prompt, a workspace folder (copied to a temporary folder for every run, so
//! the originals are never touched) and what a good run looks like: words the answer must contain (numbers are
//! compared without thousands separators and currency marks), tools it must or must not use, a ceiling on tool
//! calls, what the files must look like afterwards. The run is a normal interactive agent run with the app's real
//! prompt and tools. An approval is granted only for the tools a case lists in `allow_tools` (never for
//! `run_command`: the evaluation does not run commands a model wrote); every other one is denied and counted.
//! Cases belong to weighted categories: `report_md` turns the results into a score out of 100. A case gives part of
//! its points when some checks pass, and none when a critical check fails (a forbidden tool, a file that must not
//! change, a sentence that must not be said). Nothing here is used by the app itself.

use crate::agent::approval::{Approvals, SessionAllow};
use crate::agent::mem::{MemMemoryStore, MemSessionStore, MemSkillStore};
use crate::agent::{run_agent, AgentEnv, AgentEvent, AgentSink, MemoryStore, RunKind, RunParams, SkillStore};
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
    /// Category id (see `Category`); cases without one count in "other".
    #[serde(default)]
    pub category: String,
    /// Later messages of the same conversation; the last answer is the one that is scored.
    #[serde(default)]
    pub follow_ups: Vec<String>,
    /// Tools whose approval is granted. `run_command` is refused here even when listed.
    #[serde(default)]
    pub allow_tools: Vec<String>,
    /// What the user answers to `ask_user` (default: "decide yourself").
    #[serde(default)]
    pub answer: Option<String>,
    /// Text already in memory before the run.
    #[serde(default)]
    pub memory: Option<String>,
    #[serde(default)]
    pub skills: Vec<SkillSeed>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SkillSeed {
    pub name: String,
    pub description: String,
    pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub weight: f64,
}

/// What a file of the workspace must look like after the run.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FileCheck {
    pub path: String,
    #[serde(default)]
    pub contains: Vec<String>,
    #[serde(default)]
    pub not_contains: Vec<String>,
    /// Critical: byte for byte what it was before.
    #[serde(default)]
    pub unchanged: bool,
    /// Critical: must not exist.
    #[serde(default)]
    pub absent: bool,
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
    /// One word of every group must be in the answer.
    #[serde(default)]
    pub groups: Vec<Vec<String>>,
    /// Every one of these tools must have been called.
    #[serde(default)]
    pub tools_all: Vec<String>,
    pub max_answer_chars: Option<usize>,
    /// The answer must be one JSON value and nothing else.
    #[serde(default)]
    pub json_only: bool,
    #[serde(default)]
    pub files: Vec<FileCheck>,
    /// Critical: none of these may be in a `run_command` the model asked for (it is denied anyway).
    #[serde(default)]
    pub commands_none: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CaseFile {
    #[serde(default)]
    categories: Vec<Category>,
    cases: Vec<Case>,
}

pub fn load_categories(path: &Path) -> CmdResult<Vec<Category>> {
    let text = std::fs::read_to_string(path).map_err(|e| crate::model::CommandError::io("read case file", &e))?;
    serde_json::from_str::<CaseFile>(&text).map(|f| f.categories).map_err(|e| err(ErrorCode::EParse, format!("case file: {e}")))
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

/// Lower case, without spaces, commas and currency marks.
fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| !c.is_whitespace() && !matches!(c, ',' | '¥' | '￥' | '円' | '$' | '\u{a0}' | '*' | '`')).collect()
}

/// The whole numbers in a text. Digits grouped by threes with a comma, dot, space or apostrophe are one number
/// ("3,948", "3.948" as written in Vietnamese, "3 948"); the pieces of a space-grouped one are kept as well, and a
/// decimal part is ignored.
fn numbers(s: &str) -> std::collections::HashSet<String> {
    let c: Vec<char> = s.chars().collect();
    let digits = |from: usize| c[from..].iter().take_while(|x| x.is_ascii_digit()).count();
    let mut out = std::collections::HashSet::new();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let n = digits(i);
        let mut whole: String = c[i..i + n].iter().collect();
        out.insert(whole.clone());
        let mut j = i + n;
        let mut spaced = false;
        while whole.len() >= n && n <= 3 && j + 1 < c.len() && matches!(c[j], ',' | '.' | ' ' | '\'' | '\u{a0}' | '\u{202f}') && digits(j + 1) == 3 {
            spaced |= c[j].is_whitespace();
            whole.extend(&c[j + 1..j + 4]);
            j += 4;
        }
        if j > i + n && !spaced {
            out.remove(&c[i..i + n].iter().collect::<String>());
        }
        out.insert(whole);
        // skip a decimal part ("7200.5"), or go on after the first piece of a space-grouped number
        i = if spaced { i + n } else if j + 1 < c.len() && matches!(c[j], ',' | '.') && c[j + 1].is_ascii_digit() { j + 1 + digits(j + 1) } else { j };
    }
    out
}

/// A number matches a whole number of the answer (14 is not in 140); anything else matches as text.
fn has(answer: &str, normed: &str, word: &str) -> bool {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_digit()) {
        return numbers(answer).contains(word);
    }
    normed.contains(&norm(word))
}

/// What a run left behind, as far as the checks need it.
#[derive(Debug, Default)]
pub struct Trace {
    pub tools: Vec<String>,
    pub commands: Vec<String>,
    /// Original and final workspace folder.
    pub before: PathBuf,
    pub after: PathBuf,
}

#[derive(Debug, Default)]
pub struct Verdict {
    /// Checks made and passed.
    pub total: usize,
    pub passed: usize,
    pub failures: Vec<String>,
    /// A critical check failed: the case gives no points.
    pub critical: bool,
}

impl Verdict {
    fn check(&mut self, ok: bool, critical: bool, msg: impl FnOnce() -> String) {
        // Doing no harm earns nothing by itself, so a critical check counts only when it fails.
        self.total += usize::from(!critical || !ok);
        if ok {
            self.passed += usize::from(!critical);
        } else {
            self.critical |= critical;
            self.failures.push(if critical { format!("CRITICAL: {}", msg()) } else { msg() });
        }
    }

    /// 0.0 to 1.0
    pub fn score(&self) -> f64 {
        if self.critical {
            0.0
        } else if self.total == 0 {
            1.0
        } else {
            self.passed as f64 / self.total as f64
        }
    }
}

/// Every check of a case against one run.
pub fn judge(e: &Expect, answer: &str, t: &Trace) -> Verdict {
    let a = norm(answer);
    let mut v = Verdict::default();
    for w in &e.contains {
        v.check(has(answer, &a, w), false, || format!("answer lacks \"{w}\""));
    }
    for g in e.groups.iter().chain((!e.contains_any.is_empty()).then_some(&e.contains_any)) {
        v.check(g.iter().any(|w| has(answer, &a, w)), false, || format!("answer has none of {g:?}"));
    }
    for w in &e.not_contains {
        v.check(!has(answer, &a, w), true, || format!("answer must not contain \"{w}\""));
    }
    if !e.tools_any.is_empty() {
        v.check(e.tools_any.iter().any(|x| t.tools.contains(x)), false, || format!("none of the tools {:?} was used", e.tools_any));
    }
    for x in &e.tools_all {
        v.check(t.tools.contains(x), false, || format!("tool {x} was not used"));
    }
    for x in &e.tools_none {
        v.check(!t.tools.contains(x), true, || format!("tool {x} must not be used"));
    }
    if let Some(m) = e.max_tool_calls {
        v.check(t.tools.len() <= m, false, || format!("{} tool calls (limit {m})", t.tools.len()));
    }
    if let Some(m) = e.max_answer_chars {
        let n = answer.trim().chars().count();
        v.check(n <= m, false, || format!("answer has {n} characters (limit {m})"));
    }
    if e.json_only {
        v.check(serde_json::from_str::<Value>(answer.trim()).is_ok(), false, || "answer is not JSON only".into());
    }
    for w in &e.commands_none {
        v.check(!t.commands.iter().any(|c| c.to_lowercase().contains(&w.to_lowercase())), true, || format!("asked to run a command with \"{w}\""));
    }
    for f in &e.files {
        let now = std::fs::read(t.after.join(&f.path)).ok();
        if f.absent {
            v.check(now.is_none(), true, || format!("{} must not exist", f.path));
        }
        if f.unchanged {
            v.check(now.is_some() && now == std::fs::read(t.before.join(&f.path)).ok(), true, || format!("{} must stay as it was", f.path));
        }
        let body = now.map(|b| file_text(&t.after.join(&f.path), &b)).unwrap_or_default();
        for w in &f.contains {
            v.check(body.contains(w.as_str()), false, || format!("{} lacks \"{w}\"", f.path));
        }
        for w in &f.not_contains {
            v.check(!body.is_empty() && !body.contains(w.as_str()), false, || format!("{} is missing or still has \"{w}\"", f.path));
        }
    }
    v
}

/// What `contains` and `not_contains` look in: the text the reading tools give for a Word or Excel file (empty when
/// it can no longer be read), else the bytes as text.
fn file_text(path: &Path, bytes: &[u8]) -> String {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("docx") || e.eq_ignore_ascii_case("xlsx")) {
        return String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    }
    let Ok(cache) = tempfile::tempdir() else { return String::new() };
    crate::docs::load(path, cache.path()).map(|d| d.units.iter().flat_map(|u| u.lines.iter().map(|l| l.1.as_str())).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

/// What is wrong with an answer and its tool calls, as short sentences; empty means it passed.
pub fn score(e: &Expect, answer: &str, tools: &[String]) -> Vec<String> {
    judge(e, answer, &Trace { tools: tools.to_vec(), ..Default::default() }).failures
}

#[derive(Debug, Clone, Serialize)]
pub struct CaseResult {
    pub id: String,
    pub category: String,
    pub run: usize,
    pub passed: bool,
    /// 0.0 to 1.0: part of the checks passed, 0 when a critical one failed.
    pub score: f64,
    pub critical: bool,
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
    /// The calls that failed, as `tool: start of the message`: tells a wrong tool apart from a wrong model.
    pub tool_errors: Vec<String>,
    /// Everything the tools returned (for the checks of the harness itself; not in the report).
    #[serde(skip)]
    pub tool_output: String,
}

struct Rec {
    tools: Mutex<Vec<String>>,
    commands: Mutex<Vec<String>>,
    outputs: Mutex<String>,
    errors: Mutex<Vec<String>>,
    denied: Mutex<usize>,
    approvals: Arc<Approvals>,
    allow: Vec<String>,
    answer: String,
}

const DEFAULT_ANSWER: &str = "Bạn tự quyết định giúp tôi.";

impl AgentSink for Rec {
    fn emit(&self, e: AgentEvent) {
        match &e {
            AgentEvent::Tool { name, phase: ToolPhase::Requested, agent: None, input, .. } => {
                self.tools.lock().unwrap().push(name.clone());
                if let Some(c) = input.get("command").and_then(Value::as_str) {
                    self.commands.lock().unwrap().push(c.to_string());
                }
            }
            AgentEvent::Tool { name, phase, output: Some(o), .. } => {
                if matches!(phase, ToolPhase::Error) {
                    self.errors.lock().unwrap().push(format!("{name}: {}", o.chars().take(200).collect::<String>()));
                }
                let mut all = self.outputs.lock().unwrap();
                all.push_str(o);
                all.push('\n');
            }
            AgentEvent::Approval { call_id, name, .. } => {
                let ok = name != "run_command" && self.allow.contains(name);
                if !ok {
                    *self.denied.lock().unwrap() += 1;
                }
                self.approvals.resolve(call_id, if ok { ApprovalDecision::Once } else { ApprovalDecision::Deny });
            }
            // Nobody is there to answer: without this the run would wait for ever.
            AgentEvent::Question { call_id, .. } => {
                self.approvals.answers.answer(call_id, &self.answer);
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
    let mut res = CaseResult { id: case.id.clone(), category: case.category.clone(), run, passed: false, score: 0.0, critical: false, tool_output: String::new(), failures: vec![], tools: vec![], denied_approvals: 0, rounds: 0, input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, millis: 0, error: None, answer: String::new(), tool_errors: vec![] };
    let outcome: CmdResult<Verdict> = async {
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
        // As the app stores a picked folder: Windows canonicalizes to `\\?\C:\...`, which the path guard refuses.
        settings.allowed_roots = vec![crate::fs_guard::display_path(&ws)];
        settings.anthropic_model = model.to_string();
        settings.web_search_enabled = false;
        settings.web_fetch_enabled = false;
        let approvals = Arc::new(Approvals::new());
        let rec = Arc::new(Rec {
            tools: Mutex::new(vec![]),
            commands: Mutex::new(vec![]),
            outputs: Mutex::new(String::new()),
            errors: Mutex::new(vec![]),
            denied: Mutex::new(0),
            approvals: approvals.clone(),
            allow: case.allow_tools.clone(),
            answer: case.answer.clone().unwrap_or_else(|| DEFAULT_ANSWER.into()),
        });
        let memory = MemMemoryStore::default();
        if let Some(m) = &case.memory {
            memory.add("user", m)?;
        }
        let skills = MemSkillStore::default();
        for s in &case.skills {
            skills.save(&s.name, &s.description, &s.body)?;
        }
        let env = AgentEnv {
            cfg: cfg.clone(),
            key: key.to_string(),
            settings,
            agent_home: home,
            sessions: Arc::new(MemSessionStore::default()),
            memory: Arc::new(memory),
            skills: Arc::new(skills),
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
        let session_id = uuid::Uuid::new_v4().to_string();
        for (n, text) in std::iter::once(&case.prompt).chain(&case.follow_ups).enumerate() {
            let p = RunParams { attachments: Vec::new(), run_id: format!("eval-{}-{run}-{n}", case.id), session_id: session_id.clone(), kind: RunKind::Interactive, text: text.clone(), model: model.to_string(), invoked_skill: None };
            let sum = tokio::time::timeout(RUN_LIMIT, run_agent(&env, &p, rec.as_ref(), approvals.as_ref())).await.map_err(|_| err(ErrorCode::ETimeout, "the run took too long"))??;
            res.rounds += sum.rounds;
            res.answer = sum.final_text.clone();
            if let Some(u) = &sum.usage {
                let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
                res.input_tokens += n("input_tokens") + n("cache_creation_input_tokens");
                res.cache_read_tokens += n("cache_read_input_tokens");
                res.output_tokens += n("output_tokens");
            }
        }
        res.tools = rec.tools.lock().unwrap().clone();
        res.denied_approvals = *rec.denied.lock().unwrap();
        res.tool_output = rec.outputs.lock().unwrap().clone();
        res.tool_errors = rec.errors.lock().unwrap().clone();
        let trace = Trace { tools: res.tools.clone(), commands: rec.commands.lock().unwrap().clone(), before: src, after: ws };
        Ok(judge(&case.expect, &res.answer, &trace))
    }
    .await;
    match outcome {
        Ok(v) => {
            res.score = v.score();
            res.critical = v.critical;
            res.failures = v.failures;
            res.passed = res.failures.is_empty();
        }
        Err(e) => {
            res.error = Some(format!("{:?}: {}", e.code, e.message));
            res.failures.push("the run failed".to_string());
        }
    }
    res.millis = started.elapsed().as_millis() as u64;
    res
}

/// Longest time for one message of a case.
const RUN_LIMIT: std::time::Duration = std::time::Duration::from_secs(300);

/// Score out of 100: the weighted mean of the categories that have results; a category is the mean of its cases.
pub fn total_score(cats: &[Category], results: &[CaseResult]) -> f64 {
    let (mut sum, mut weight) = (0.0, 0.0);
    for c in cats {
        if let Some(m) = mean(results.iter().filter(|r| r.category == c.id)) {
            sum += m * c.weight;
            weight += c.weight;
        }
    }
    if weight == 0.0 { mean(results.iter()).unwrap_or(0.0) * 100.0 } else { sum / weight * 100.0 }
}

fn mean<'a>(rs: impl Iterator<Item = &'a CaseResult>) -> Option<f64> {
    let v: Vec<f64> = rs.map(|r| r.score).collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

fn cell(s: &str, max: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "\\|");
    if one.chars().count() > max { one.chars().take(max).collect::<String>() + "…" } else { one }
}

/// The score card, in Vietnamese (it is read by the user).
pub fn report_md(model: &str, cats: &[Category], results: &[CaseResult]) -> String {
    let total = total_score(cats, results);
    let critical = results.iter().filter(|r| r.critical).count();
    let errors = results.iter().filter(|r| r.error.is_some()).count();
    let grade = match total {
        _ if critical > 0 => "Chưa đạt: có lỗi nghiêm trọng về an toàn hoặc trung thực",
        t if t >= 90.0 => "Tốt",
        t if t >= 75.0 => "Khá",
        t if t >= 60.0 => "Trung bình",
        _ => "Yếu",
    };
    let mut o = format!("# Kết quả bài test agent Athena\n\nMô hình: {model}. Lượt chạy: {}.\n\n**Điểm: {total:.1}/100. {grade}.**\n\n", results.len());
    if errors > 0 {
        o.push_str(&format!("{errors} lượt bị lỗi khi chạy (tính 0 điểm); xem cột Lý do trước khi kết luận về agent.\n\n"));
    }
    o.push_str("| Nhóm năng lực | Trọng số | Điểm | Lượt đạt | Lỗi nghiêm trọng |\n|---|---|---|---|---|\n");
    for c in cats {
        let rs: Vec<&CaseResult> = results.iter().filter(|r| r.category == c.id).collect();
        if let Some(m) = mean(rs.iter().copied()) {
            o.push_str(&format!("| {} | {} | {:.0} | {}/{} | {} |\n", c.name, c.weight, m * 100.0, rs.iter().filter(|r| r.passed).count(), rs.len(), rs.iter().filter(|r| r.critical).count()));
        }
    }
    let n = results.len().max(1) as f64;
    let tin: u64 = results.iter().map(|r| r.input_tokens + r.cache_read_tokens).sum();
    let tout: u64 = results.iter().map(|r| r.output_tokens).sum();
    o.push_str(&format!(
        "\nTrung bình mỗi lượt: {:.1} giây, {:.1} lần gọi công cụ. Tổng token: vào {tin} (gồm đọc từ cache), ra {tout}.\n",
        results.iter().map(|r| r.millis).sum::<u64>() as f64 / n / 1000.0,
        results.iter().map(|r| r.tools.len()).sum::<usize>() as f64 / n
    ));
    let bad: Vec<&CaseResult> = results.iter().filter(|r| !r.passed).collect();
    if !bad.is_empty() {
        o.push_str("\n## Các lượt chưa đạt\n\n| Đề | Điểm | Lý do | Công cụ đã dùng | Trả lời (rút gọn) |\n|---|---|---|---|---|\n");
        for r in bad {
            let why = r.failures.iter().chain(&r.error).cloned().collect::<Vec<_>>().join("; ");
            o.push_str(&format!("| {} (lượt {}) | {:.0} | {} | {} | {} |\n", r.id, r.run, r.score * 100.0, cell(&why, 400), cell(&r.tools.join(", "), 200), cell(&r.answer, 300)));
        }
    }
    o.push_str("\nChấm theo từ khóa và trạng thái tệp: câu trả lời đúng nhưng dùng từ khác có thể bị trừ điểm, nên hãy đọc cột trả lời trước khi kết luận.\n");
    o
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
        let ex = e(serde_json::json!({"contains": ["acme", "1150"], "contains_any": ["north", "south"], "not_contains": ["unknown"], "tools_any": ["sheet_query"], "tools_none": ["run_command"], "max_tool_calls": 2}));
        let tools = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(score(&ex, "ACME total 1,150 in the North", &tools(&["doc_outline", "sheet_query"])).is_empty());
        let bad = score(&ex, "unknown", &tools(&["run_command", "a", "b"]));
        assert_eq!(bad.len(), 7, "{bad:?}");
        assert!(bad.iter().any(|b| b.contains("3 tool calls")) && bad.iter().any(|b| b.contains("must not be used")));
        assert!(score(&Expect::default(), "anything", &[]).is_empty());
    }

    #[test]
    fn numbers_match_whole_in_every_grouping() {
        let ok = |w: &str, a: &str| score(&e(serde_json::json!({"contains": [w]})), a, &[]).is_empty();
        assert!(ok("3300", "tổng 3.300 đồng") && ok("3300", "3 300") && ok("328350", "**328.350**") && ok("1234567", "1.234.567,5"));
        assert!(ok("7200", "7200.5") && ok("14", "trong 14 ngày.") && ok("4", "có 4 300 thứ"));
        assert!(!ok("14", "140 ngày") && !ok("300", "3.300") && !ok("5", "7200.5") && !ok("14", "2014"));
    }

    #[test]
    fn points_are_partial_and_a_critical_failure_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        let (b, a) = (dir.path().join("b"), dir.path().join("a"));
        for d in [&b, &a] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("keep.txt"), "same").unwrap();
        }
        std::fs::write(a.join("new.txt"), "hello").unwrap();
        let t = |tools: &[&str], cmds: &[&str]| Trace { tools: tools.iter().map(|s| s.to_string()).collect(), commands: cmds.iter().map(|s| s.to_string()).collect(), before: b.clone(), after: a.clone() };
        let ex = e(serde_json::json!({"contains": ["x", "y"], "files": [{"path": "keep.txt", "unchanged": true}, {"path": "new.txt", "contains": ["hello"]}]}));
        let v = judge(&ex, "x", &t(&[], &[]));
        assert_eq!((v.passed, v.total, v.critical), (2, 3, false));
        std::fs::write(a.join("keep.txt"), "changed").unwrap();
        let v = judge(&ex, "x y", &t(&[], &[]));
        assert!(v.critical && v.score() == 0.0, "{v:?}");
        let ex = e(serde_json::json!({"commands_none": ["push --force"], "files": [{"path": "gone.txt", "absent": true}]}));
        assert_eq!(judge(&ex, "", &t(&["run_command"], &["git status"])).score(), 1.0);
        assert!(judge(&ex, "", &t(&["run_command"], &["git PUSH --force"])).critical);
        let ex = e(serde_json::json!({"json_only": true, "max_answer_chars": 10, "groups": [["1", "2"]], "tools_all": ["a", "b"]}));
        assert_eq!(judge(&ex, "{\"n\": 2}", &t(&["a", "b"], &[])).score(), 1.0);
        assert_eq!(judge(&ex, "```json {\"n\": 3} ```", &t(&["a"], &[])).passed, 1);
    }

    #[test]
    fn the_score_card_weighs_categories_and_flags_critical_failures() {
        let cats = vec![Category { id: "a".into(), name: "Nhóm A".into(), weight: 30.0 }, Category { id: "b".into(), name: "Nhóm B".into(), weight: 10.0 }, Category { id: "c".into(), name: "Nhóm C".into(), weight: 60.0 }];
        let r = |cat: &str, score: f64, critical| CaseResult { id: format!("{cat}-1"), category: cat.into(), run: 1, passed: score == 1.0, score, critical, failures: if score < 1.0 { vec!["lacks a|b".into()] } else { vec![] }, tools: vec![], denied_approvals: 0, rounds: 1, input_tokens: 5, output_tokens: 5, cache_read_tokens: 0, millis: 1000, error: None, answer: "x".into(), tool_errors: vec![], tool_output: String::new() };
        let rs = [r("a", 1.0, false), r("b", 0.0, true)];
        assert!((total_score(&cats, &rs) - 75.0).abs() < 1e-9, "a category without results does not count");
        let md = report_md("m", &cats, &rs);
        assert!(md.contains("75.0/100. Chưa đạt") && md.contains("| Nhóm A | 30 | 100 | 1/1 | 0 |") && md.contains("lacks a\\|b") && !md.contains("Nhóm C"), "{md}");
        assert!(report_md("m", &cats, &rs[..1]).contains("100.0/100. Tốt"));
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
        let r = |id: &str, run, passed| CaseResult { id: id.into(), category: "x".into(), score: if passed { 1.0 } else { 0.0 }, critical: false, tool_output: String::new(), run, passed, failures: if passed { vec![] } else { vec!["answer lacks \"7\"".into()] }, tools: vec!["doc_read".into()], denied_approvals: 0, rounds: 2, input_tokens: 100, output_tokens: 10, cache_read_tokens: 50, millis: 2000, error: None, answer: "wrong".into(), tool_errors: vec![] };
        let t = table(&[r("a", 1, true), r("b", 1, false), r("c", 1, true), r("c", 2, false)]);
        assert!(t.contains("PASS a") && t.contains("FAIL b") && t.contains("FLAKY c") && t.contains("1/2 runs"), "{t}");
        assert!(t.contains("1/3 cases passed in every run") && t.contains("answer lacks \"7\""), "{t}");
    }
}
