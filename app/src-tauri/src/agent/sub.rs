//! Sub agents (`run_agents`): up to four short tool-use loops that run at the same time inside one tool call
//! of the main agent. Each sub agent has its own messages and no memory of the conversation. Its tool calls go
//! through the same path as the main agent's (`Rt::run_tool_tagged`), so approvals, the path guard, the audit
//! log and the no-delete rule apply unchanged; only the call ids carry a prefix and the events an agent label.

use super::*;
use crate::agent::tools::SubTask;
use futures_util::future::join_all;
use std::collections::HashSet;

/// Model rounds one sub agent may use.
pub(crate) const SUB_MAX_ROUNDS: u32 = 10;
/// Most tasks of one `run_agents` call (validated again by `tools::prepare`).
pub(crate) const MAX_SUB_TASKS: usize = tools::MAX_SUB_TASKS;
/// Longest report taken from one sub agent (characters).
pub(crate) const SUB_REPORT_CAP: usize = 20_000;
pub(crate) const NOT_AVAILABLE: &str = "tool not available to sub agents";
/// Tools a sub agent never gets: no questions to the user, no plan, no durable notes, no more agents, no git commits.
const EXCLUDED: &[&str] = &["run_agents", "ask_user", "todo_write", "memory_add", "memory_suggest", "chat_search", "skill_save", "propose_change", "assign_task", "git_commit", "git_branch", "github", "github_tools", "git_init", "git_publish"];

const MAX_WORK_ENTRIES: usize = 20;
/// Longest piece of model text kept in a stopped report; the rest of `SUB_REPORT_CAP` is room for the progress
/// list and the note, which are bounded on their own and are never cut off.
const SUB_TEXT_CAP: usize = 14_000;
/// Longest error text inside the "[sub agent failed: ...]" note.
const NOTE_ERROR_CAP: usize = 500;

/// One line for a state-changing call: tool and path, or the first 80 characters of a command. The argument is
/// redacted first, then line breaks and runs of spaces become single spaces, then it is cut.
fn work_line(rt: &Rt<'_>, name: &str, input: &Value) -> Option<String> {
    let (arg, max) = match name {
        "write_file" | "edit_file" | "multi_edit" | "doc_edit" | "sheet_edit" | "pptx_edit" => (input.get("path").and_then(|p| p.as_str()).unwrap_or("?"), 200),
        "run_command" => (input.get("command").and_then(|c| c.as_str()).unwrap_or("?"), 80),
        _ => return None,
    };
    let red = rt.red(arg);
    let one_line = red.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(format!("{name} {}", one_line.chars().take(max).collect::<String>()))
}

/// Writes and commands of one sub agent: the ones that succeeded and the ones that ended with an error. Each list
/// keeps its first `MAX_WORK_ENTRIES` lines and counts the rest.
#[derive(Default)]
struct Work {
    ok: Vec<String>,
    ok_more: usize,
    failed: Vec<String>,
    failed_more: usize,
}

impl Work {
    fn add(&mut self, line: String, is_error: bool) {
        let (v, more) = if is_error { (&mut self.failed, &mut self.failed_more) } else { (&mut self.ok, &mut self.ok_more) };
        if v.len() < MAX_WORK_ENTRIES {
            v.push(line);
        } else {
            *more += 1;
        }
    }
}

/// Last assistant text (redacted, clipped to `SUB_TEXT_CAP`), then the completed work and the failed calls, then
/// the closing note. Only the text is clipped, so the lists and the note always reach the main agent.
fn with_progress(last_text: &str, work: &Work, note: &str, rt: &Rt<'_>) -> String {
    let mut out = String::new();
    let text = rt.red(last_text);
    if !text.trim().is_empty() {
        out.push_str(&truncate(text.trim_end(), SUB_TEXT_CAP));
        out.push('\n');
    }
    let section = |out: &mut String, title: &str, v: &[String], more: usize| {
        if v.is_empty() {
            return;
        }
        out.push_str(title);
        out.push('\n');
        for w in v {
            out.push_str(&format!("- {w}\n"));
        }
        if more > 0 {
            out.push_str(&format!("(+{more} more)\n"));
        }
    };
    section(&mut out, "Completed before stopping:", &work.ok, work.ok_more);
    section(&mut out, "failed:", &work.failed, work.failed_more);
    out.push_str(note);
    out
}

/// Sub agent text deltas and status changes are not shown; only tool, approval and sub agent events are.
struct NullSink;

impl AgentSink for NullSink {
    fn emit(&self, _ev: AgentEvent) {}
}

struct SubOut {
    state: SubState,
    rounds: u32,
    report: String,
    usage: serde_json::Map<String, Value>,
}

/// Run the tasks at the same time. Returns the combined tool result text, whether it is an error (only when
/// every task failed) and the summed token usage of all sub agents.
pub(crate) async fn run_subagents(rt: &Rt<'_>, _call_id: &str, tasks: &[SubTask]) -> (String, bool, serde_json::Map<String, Value>) {
    let tasks = &tasks[..tasks.len().min(MAX_SUB_TASKS)];
    let env = rt.env;
    let brave = env.brave_key.as_deref().is_some_and(|k| !k.trim().is_empty());
    let defs: Vec<Value> = tools::tool_schemas_with(RunKind::Interactive, &env.settings, brave)
        .into_iter()
        .filter(|t| !EXCLUDED.contains(&t["name"].as_str().unwrap_or("")))
        .collect();
    let allowed: HashSet<String> = defs.iter().filter_map(|t| t["name"].as_str().map(|s| s.to_string())).collect();
    let base = prompt::build_system_prompt(RunKind::Interactive, &env.settings, env.memory.as_ref(), env.skills.as_ref(), (env.clock)());
    // Ids come from a counter shared by the whole run, so a second `run_agents` call never reuses `s1`.
    let first = rt.sub_counter.fetch_add(tasks.len() as u32, Ordering::SeqCst) + 1;
    let outs = join_all(tasks.iter().enumerate().map(|(i, t)| run_one(rt, first + i as u32, t, &base, &defs, &allowed))).await;
    let mut text = String::new();
    let mut usage = serde_json::Map::new();
    let mut failed = 0;
    for (i, (t, o)) in tasks.iter().zip(outs).enumerate() {
        if o.state == SubState::Error {
            failed += 1;
        }
        let state = if o.state == SubState::Error { "error" } else { "done" };
        if i > 0 {
            text.push_str("\n\n");
        }
        text.push_str(&format!("### {}. {} ({state}, {} rounds)\n{}", i + 1, t.name, o.rounds, truncate(&rt.red(&o.report), SUB_REPORT_CAP)));
        add_usage(&mut usage, &Value::Object(o.usage));
    }
    (text, failed == tasks.len(), usage)
}

async fn run_one(rt: &Rt<'_>, k: u32, task: &SubTask, base: &str, defs: &[Value], allowed: &HashSet<String>) -> SubOut {
    let env = rt.env;
    let agent_id = format!("s{k}");
    let tag = SubTag { label: task.name.clone(), prefix: format!("{agent_id}:") };
    let announce = |state: SubState, rounds: u32| {
        rt.sink.emit(AgentEvent::SubAgent { agent_id: agent_id.clone(), name: task.name.clone(), state, rounds });
    };
    announce(SubState::Started, 0);
    let system = prompt::append_subagent(base.to_string(), &task.name);
    let mut messages = vec![json!({"role":"user","content":task.prompt})];
    let mut usage = serde_json::Map::new();
    let mut rounds = 0u32;
    let mut last_nonempty = String::new();
    // Successful writes and commands, so a failed or cut-off report still tells the main agent what changed.
    let mut work = Work::default();
    let finish = |state: SubState, rounds: u32, report: String, usage: serde_json::Map<String, Value>| {
        announce(state, rounds);
        SubOut { state, rounds, report, usage }
    };
    loop {
        if rounds >= SUB_MAX_ROUNDS {
            // Stays "done" with the note in the report: the work so far is listed and is not lost.
            let report = with_progress(&last_nonempty, &work, &format!("[sub agent stopped: reached the limit of {SUB_MAX_ROUNDS} rounds]"), rt);
            return finish(SubState::Done, rounds, report, usage);
        }
        rounds += 1;
        let req = TurnRequest { model: rt.p.model.clone(), system: system.clone(), system_tail: String::new(), long_ttl: false, messages: messages.clone(), tools: defs.to_vec() };
        let turn = match stream_turn(&env.cfg, &env.key, &req, &NullSink).await {
            Ok(t) => t,
            Err(e) => {
                let note = format!("[sub agent failed: {}]", truncate(&rt.red(&error_text(&e, &env.key)), NOTE_ERROR_CAP));
                let report = with_progress(&last_nonempty, &work, &note, rt);
                return finish(SubState::Error, rounds, report, usage);
            }
        };
        if let Some(u) = &turn.usage {
            add_usage(&mut usage, u);
        }
        let last_text = text_of(&Value::Array(turn.content.clone()));
        if !last_text.trim().is_empty() {
            last_nonempty = last_text.clone();
        }
        if !turn.content.is_empty() {
            messages.push(json!({"role":"assistant","content":turn.content.clone()}));
        }
        let uses: Vec<&Value> = turn.content.iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use")).collect();
        match turn.stop_reason.as_str() {
            "tool_use" if !uses.is_empty() => {
                let mut results = Vec::new();
                for b in uses {
                    let name = b.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    if allowed.contains(name) {
                        let r = rt.run_tool_tagged(b, Some(&tag)).await;
                        if let Some(line) = work_line(rt, name, b.get("input").unwrap_or(&Value::Null)) {
                            work.add(line, r.get("is_error").is_some());
                        }
                        results.push(r);
                    } else {
                        results.push(rt.refuse_tool(b, &tag, NOT_AVAILABLE));
                    }
                }
                messages.push(json!({"role":"user","content":results}));
            }
            "pause_turn" => {}
            reason => {
                if matches!(reason, "end_turn" | "stop_sequence") {
                    let report = if last_text.trim().is_empty() { "(the sub agent returned no text)".to_string() } else { last_text };
                    return finish(SubState::Done, rounds, report, usage);
                }
                // max_tokens, refusal, ...: an unfinished tool call may have been dropped, so the task may be incomplete.
                // Same report as the other stops: last non-empty text and the work done so far.
                let note = format!("[sub agent stopped early: {}; the task may be incomplete]", rt.red(reason));
                let mut report = with_progress(&last_nonempty, &work, &note, rt);
                if last_nonempty.trim().is_empty() && work.ok.is_empty() && work.failed.is_empty() {
                    report = format!("(the sub agent returned no text)\n{report}");
                }
                return finish(SubState::Error, rounds, report, usage);
            }
        }
    }
}
