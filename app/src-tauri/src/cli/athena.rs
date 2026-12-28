//! The app's own tools, offered to the CLI as an in-process MCP server named `athena`: the CLI sends the MCP
//! messages over the control protocol, so nothing listens on the network and no other process is started.
//! They run with the API backend's code, and only for a call the gate let through.

use crate::agent::{tools, RunKind};
use crate::agent::prompt;
use crate::model::AppSettings;
use crate::store::skills::FileSkillStore;
use serde_json::{json, Value};

pub const SERVER: &str = "athena";
const PREFIX: &str = "mcp__athena__";

/// The app tools a CLI run can have. The CLI has its own file, search and shell tools.
const TOOLS: &[&str] = &[
    "memory_add", "memory_suggest", "memory_search", "chat_search", "doc_outline", "doc_read", "doc_search",
    "sheet_query", "doc_edit", "sheet_edit", "skill_view", "skill_save", "todo_write", "ask_user", "propose_change",
    "assign_task",
];

/// The app's name of a CLI tool name, when it is one of ours.
pub fn app_tool(cli_name: &str) -> Option<&'static str> {
    let n = cli_name.strip_prefix(PREFIX)?;
    TOOLS.iter().find(|t| **t == n).copied()
}

/// The name shown to the person and saved with the chat.
pub fn shown(cli_name: &str) -> &str {
    cli_name.strip_prefix(PREFIX).unwrap_or(cli_name)
}

/// The tool definitions of this run, in MCP form.
pub fn tool_list(kind: RunKind, settings: &AppSettings, may_write: bool) -> Vec<Value> {
    tools::tool_schemas(kind, settings)
        .into_iter()
        .filter_map(|t| {
            let name = t["name"].as_str()?;
            let listed = TOOLS.contains(&name) && (may_write || !matches!(name, "doc_edit" | "sheet_edit"));
            listed.then(|| json!({"name": name, "description": t["description"], "inputSchema": t["input_schema"]}))
        })
        .collect()
}

/// The part of the system prompt about these tools, with the skill list.
pub fn note(kind: RunKind, settings: &AppSettings, may_write: bool, skills: &FileSkillStore) -> String {
    let names: Vec<String> = tool_list(kind, settings, may_write).iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect();
    let has = |n: &str| names.iter().any(|x| x == n);
    if names.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "\n\n## Athena tools\nThe app's own tools are named {PREFIX}<name>: {}. Word, Excel and PDF files are read \
         with doc_outline, doc_read, doc_search and sheet_query and changed with doc_edit and sheet_edit, not with \
         Read, Edit or Bash. Use todo_write to show your plan in the app.",
        names.join(", ")
    );
    if has("memory_suggest") {
        out.push_str(" When the user corrects you or states a preference, queue it with memory_suggest; chat_search finds what was said in earlier chats.");
    }
    if has("skill_view") {
        out.push_str(&prompt::skills_section(skills));
    }
    if has("assign_task") {
        out.push_str(&format!("\n\nWorkspace folders (for assign_task): {}", settings.allowed_roots.join(", ")));
        prompt::append_assign_guidance(&mut out);
    }
    out
}
