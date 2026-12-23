//! Proposals written from the chat: the `propose_change` tool turns structured arguments into a
//! learning-reviewer document, checks it with the same parser the Inbox uses, and hands it to the inbox.
//! Nothing here touches a skill, agent or memory file: the user reviews and applies each block in the Inbox.

use crate::error::{err, CmdResult};
use crate::model::*;
use crate::proposals::parser;
use serde_json::Value;

pub const MAX_PROPOSALS: usize = 5;
const MAX_LINE: usize = 300;
const MAX_TARGET: usize = 200;
const MAX_OLD: usize = 4_000;
const MAX_NEW: usize = 8_000;
const KINDS: [&str; 4] = ["patch", "reference", "new skill", "memory"];

fn text(item: &Value, key: &str, max: usize, multiline: bool) -> CmdResult<String> {
    let s = item.get(key).and_then(|v| v.as_str()).ok_or_else(|| err(ErrorCode::EParse, format!("'{key}' must be a string")))?;
    let t = if multiline { s.trim_matches(['\n', '\r']).to_string() } else { s.trim().to_string() };
    if t.trim().is_empty() {
        return Err(err(ErrorCode::EParse, format!("'{key}' must not be empty")));
    }
    if t.chars().count() > max {
        return Err(err(ErrorCode::ELimit, format!("'{key}' is longer than {max} characters")));
    }
    if !multiline && t.contains(['\n', '\r']) {
        return Err(err(ErrorCode::EParse, format!("'{key}' must be a single line")));
    }
    if multiline && t.lines().any(|l| l.trim_start().starts_with("```")) {
        return Err(err(ErrorCode::EParse, format!("'{key}' must not contain a line that starts with three backticks")));
    }
    Ok(t)
}

fn fenced(label: &str, body: &str) -> String {
    let mut out = format!("- {label}:\n  ```\n");
    for l in body.lines() {
        out.push_str("  ");
        out.push_str(l);
        out.push('\n');
    }
    out.push_str("  ```\n");
    out
}

/// Build the Markdown document for `input` = `{summary?, proposals: [{target, kind, signal, evidence, old | placement, new}]}`.
/// Returns the document and the number of proposals. Every problem is reported so the model can fix its call.
pub fn build_document(session_id: &str, input: &Value) -> CmdResult<(String, usize)> {
    let items = input.get("proposals").and_then(|v| v.as_array()).ok_or_else(|| err(ErrorCode::EParse, "'proposals' must be an array"))?;
    if items.is_empty() || items.len() > MAX_PROPOSALS {
        return Err(err(ErrorCode::ELimit, format!("give 1..{MAX_PROPOSALS} proposals per call")));
    }
    let mut body = String::new();
    for (i, it) in items.iter().enumerate() {
        let n = i + 1;
        let ctx = |e: CommandError| err(e.code, format!("proposal {n}: {}", e.message));
        let target = text(it, "target", MAX_TARGET, false).map_err(ctx)?;
        if target.contains(['`', '—', '–']) || target.contains(" - ") {
            return Err(err(ErrorCode::EParse, format!("proposal {n}: 'target' must be a plain relative file path (no backticks or dashes with spaces)")));
        }
        let kind = text(it, "kind", 20, false).map_err(ctx)?.to_lowercase();
        if !KINDS.contains(&kind.as_str()) {
            return Err(err(ErrorCode::EParse, format!("proposal {n}: 'kind' must be one of {}", KINDS.join(" | "))));
        }
        let signal = text(it, "signal", MAX_LINE, false).map_err(ctx)?;
        let evidence = text(it, "evidence", MAX_LINE, false).map_err(ctx)?;
        let new_text = text(it, "new", MAX_NEW, true).map_err(ctx)?;
        let old = it.get("old").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty());
        let placement = it.get("placement").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
        body.push_str(&format!("### P{n} — `{target}` — {kind}\n- Signal: {signal}\n- Evidence: {evidence}\n"));
        match (old, placement) {
            (Some(_), Some(_)) | (None, None) => {
                return Err(err(ErrorCode::EParse, format!("proposal {n}: give exactly one of 'old' (exact text to replace) or 'placement' (\"new file\" | \"new entry\" | \"new section after <heading>\")")));
            }
            (Some(_), None) => body.push_str(&fenced("Old", &text(it, "old", MAX_OLD, true).map_err(ctx)?)),
            (None, Some(p)) => {
                let lower = p.to_lowercase();
                if p.contains(['\n', '\r']) || !(lower == "new file" || lower == "new entry" || lower.starts_with("new section after ")) {
                    return Err(err(ErrorCode::EParse, format!("proposal {n}: 'placement' must be \"new file\", \"new entry\" or \"new section after <heading>\"")));
                }
                body.push_str(&format!("- Old: {p}\n"));
            }
        }
        body.push_str(&fenced("New", &new_text));
        body.push('\n');
    }
    let summary = match input.get("summary").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.chars().count() <= MAX_LINE && !s.contains(['\n', '\r']) => s.to_string(),
        Some(_) => return Err(err(ErrorCode::EParse, "'summary' must be one line of at most 300 characters")),
        None => format!("{} proposal(s) written from the chat.", items.len()),
    };
    let short: String = session_id.chars().take(8).collect();
    let doc = format!(
        "# Learning review — chat {short}\n## Summary\n{summary}\n## Proposals\n{body}## Dropped candidates\n- none\n## Verification\n- written from chat session {session_id}; not checked against the target files yet\n"
    );
    // Same parser as the Inbox: a block with an error would show as invalid there, so tell the model now.
    let parsed = parser::parse(&doc, "chat").map_err(|e| err(ErrorCode::EParse, format!("proposal document does not parse: {}", e.message)))?;
    let mut problems: Vec<String> = parsed
        .blocks
        .iter()
        .flat_map(|b| b.issues.iter())
        .chain(parsed.issues.iter())
        .filter(|i| i.severity == Severity::Error)
        .map(|i| format!("{}: {}", i.block_id.clone().unwrap_or_default(), i.message))
        .collect();
    problems.truncate(5);
    if !problems.is_empty() {
        return Err(err(ErrorCode::EParse, format!("the proposals are not valid: {}", problems.join("; "))));
    }
    Ok((doc, items.len()))
}
