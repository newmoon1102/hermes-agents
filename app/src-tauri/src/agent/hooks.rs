//! Hooks: commands the user configured in Settings that run by themselves around the agent's tool calls.
//!
//! * `preToolUse` runs before the tool (and before its approval card); a command that fails (non-zero exit,
//!   timeout, could not start) blocks the call and its output is the reason the model sees.
//! * `postToolUse` runs after a tool call that succeeded; a failure is appended to the tool result so the model
//!   sees it, without undoing what the tool did.
//!
//! Only `settings.json` defines hooks, and the agent's write tools refuse that file, so the agent cannot add one.
//! A hook runs on the host in the first allowed folder with the same filtered environment as `run_command`
//! (no keys), never in the sandbox. The tool, the session and the file are passed as `ATHENA_*` variables.

use super::shell;
use crate::model::*;
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

/// Tools that never trigger hooks: they only talk to the user or manage the run itself.
const EXEMPT: &[&str] = &["ask_user", "todo_write", "run_agents"];
/// Cap of the tool input handed to a hook through `ATHENA_TOOL_INPUT`.
const INPUT_CAP: usize = 8_000;
/// Cap of the hook output shown to the model.
const OUTPUT_CAP: usize = 4_000;

pub fn event_name(e: HookEvent) -> &'static str {
    match e {
        HookEvent::PreToolUse => "preToolUse",
        HookEvent::PostToolUse => "postToolUse",
    }
}

/// Does the rule apply to this tool call? `*` matches every tool except the exempt ones.
pub fn matches(rule: &HookRule, event: HookEvent, tool: &str) -> bool {
    rule.enabled && rule.event == event && !EXEMPT.contains(&tool) && rule.matcher.split('|').map(str::trim).any(|m| m == "*" || m == tool)
}

/// The hooks of `event` for `tool`, in the order of the list.
pub fn select<'a>(hooks: &'a [HookRule], event: HookEvent, tool: &str) -> Vec<&'a HookRule> {
    hooks.iter().filter(|h| matches(h, event, tool)).collect()
}

/// What happened to one hook.
#[derive(Debug, Clone)]
pub struct HookRun {
    pub label: String,
    pub ok: bool,
    /// Output (or the reason it could not run), clipped.
    pub text: String,
    pub millis: u128,
}

pub fn label_of(rule: &HookRule, index: usize) -> String {
    if rule.name.trim().is_empty() {
        format!("hook {}", index + 1)
    } else {
        rule.name.trim().to_string()
    }
}

/// Clip the strings of the tool input and the whole text, so a 2 MB `write_file` never fills the environment block.
/// The `command` of a shell call is never cut: a hook must see all of it (see `run_all`).
fn input_json(input: &Value) -> String {
    fn clip(v: &Value) -> Value {
        match v {
            Value::String(s) if s.chars().count() > 500 => Value::String(format!("{}...", s.chars().take(500).collect::<String>())),
            Value::Array(a) => Value::Array(a.iter().map(clip).collect()),
            Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), if k == "command" { v.clone() } else { clip(v) })).collect()),
            other => other.clone(),
        }
    }
    let t = clip(input).to_string();
    if t.chars().count() > INPUT_CAP { t.chars().take(INPUT_CAP).collect() } else { t }
}

/// The path a file tool works on, as the model wrote it.
fn file_arg(input: &Value) -> String {
    input.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn clip_output(s: &str) -> String {
    let t = s.trim();
    if t.chars().count() > OUTPUT_CAP { format!("{}...[cut]", t.chars().take(OUTPUT_CAP).collect::<String>()) } else { t.to_string() }
}

/// Run one hook. Never panics and never returns an error: a hook that cannot start counts as failed.
pub async fn run_one(rule: &HookRule, index: usize, event: HookEvent, tool: &str, input: &Value, session_id: &str, cwd: &Path) -> HookRun {
    let label = label_of(rule, index);
    let vars = vec![
        ("ATHENA_EVENT".to_string(), event_name(event).to_string()),
        ("ATHENA_TOOL".to_string(), tool.to_string()),
        ("ATHENA_SESSION".to_string(), session_id.to_string()),
        ("ATHENA_FILE".to_string(), file_arg(input)),
        ("ATHENA_TOOL_INPUT".to_string(), input_json(input)),
    ];
    let timeout = Duration::from_secs(rule.timeout_secs.clamp(1, 300) as u64);
    let started = Instant::now();
    let out = shell::run_with_env(&rule.command, cwd, timeout, &vars).await;
    let millis = started.elapsed().as_millis();
    match out {
        Ok(o) => HookRun { label, ok: !o.is_error, text: clip_output(&o.text), millis },
        Err(e) => HookRun { label, ok: false, text: format!("the hook could not run: {}", e.message), millis },
    }
}

/// Run the matching hooks in order, up to the first failure; each run is audited.
pub async fn run_all(
    settings: &AppSettings, audit: &crate::audit::AuditLog, now: &(dyn Fn() -> String + Sync), session_id: &str, event: HookEvent, tool: &str, input: &Value,
) -> Vec<HookRun> {
    let cwd = settings.allowed_roots.first().map(std::path::PathBuf::from);
    let mut runs = Vec::new();
    // A hook cannot judge a command it only gets a part of.
    let cut = event == HookEvent::PreToolUse && tool == "run_command" && input_json(input).chars().count() >= INPUT_CAP;
    for rule in select(&settings.hooks, event, tool) {
        let index = settings.hooks.iter().position(|h| std::ptr::eq(h, rule)).unwrap_or(0);
        let mut run = match &cwd {
            _ if cut => HookRun { label: label_of(rule, index), ok: false, text: "the command is too long for the hook to check; use a shorter one".into(), millis: 0 },
            Some(dir) => run_one(rule, index, event, tool, input, session_id, dir).await,
            None => HookRun { label: label_of(rule, index), ok: false, text: "no allowed folder to run the hook in".into(), millis: 0 },
        };
        let mut e = crate::audit::AuditLog::entry(AuditAction::AgentHook, now());
        e.actor = "agent".to_string();
        e.reason = Some(format!("{} {tool} {}", event_name(event), run.label));
        e.message = Some(format!("{} in {} ms (session {session_id})", if run.ok { "ok" } else { "failed" }, run.millis));
        if !run.ok {
            e.result = AuditResult::Error;
        }
        if let Err(er) = audit.append(&e) {
            run.ok = false;
            run.text = format!("the hook's audit entry could not be written: {}", er.message);
        }
        let failed = !run.ok;
        runs.push(run);
        if failed {
            break;
        }
    }
    runs
}

/// The text the model sees when a pre hook blocks the call.
pub fn blocked_text(r: &HookRun) -> String {
    format!("Blocked by hook '{}'. The tool was not run. Hook output:\n{}", r.label, r.text)
}

/// The text appended to a tool result when a post hook failed.
pub fn failed_note(r: &HookRun) -> String {
    format!("\n\n[hook '{}' failed after the tool ran; the tool's change is already made]\n{}", r.label, r.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(event: HookEvent, matcher: &str, enabled: bool) -> HookRule {
        HookRule { name: String::new(), event, matcher: matcher.into(), command: "true".into(), timeout_secs: 10, enabled }
    }

    #[test]
    fn matcher_names_and_star() {
        let r = rule(HookEvent::PostToolUse, "write_file| edit_file", true);
        assert!(matches(&r, HookEvent::PostToolUse, "write_file"));
        assert!(matches(&r, HookEvent::PostToolUse, "edit_file"));
        assert!(!matches(&r, HookEvent::PostToolUse, "multi_edit"));
        assert!(!matches(&r, HookEvent::PreToolUse, "write_file"));
        assert!(!matches(&rule(HookEvent::PostToolUse, "write_file", false), HookEvent::PostToolUse, "write_file"));
        let star = rule(HookEvent::PreToolUse, "*", true);
        assert!(matches(&star, HookEvent::PreToolUse, "run_command"));
        assert!(!matches(&star, HookEvent::PreToolUse, "ask_user"));
        assert!(!matches(&star, HookEvent::PreToolUse, "todo_write"));
        assert!(!matches(&rule(HookEvent::PreToolUse, "write", true), HookEvent::PreToolUse, "write_file"), "no substring match");
    }

    #[test]
    fn a_command_is_passed_whole() {
        let command = format!("echo {} && rm x", "a".repeat(2_000));
        assert!(input_json(&serde_json::json!({ "command": command })).contains("&& rm x"));
    }

    #[test]
    fn tool_input_is_clipped() {
        let big = "x".repeat(100_000);
        let t = input_json(&serde_json::json!({"path": "a.txt", "content": big}));
        assert!(t.chars().count() < 700, "{}", t.len());
        assert!(t.contains("a.txt"));
    }
}
