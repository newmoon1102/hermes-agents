// Shared types. Authoritative contract: outputs/T1-contract.md.
#![allow(dead_code)]
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode { EConfig, EUnreachable, ETimeout, EAuth, EBusy, EHttp, EProtocol, EKeychain, ENotFound,
  EPathDenied, EParse, EOldNotFound, EOldNotUnique, EStale, ETargetExists, EInvalidState, ELimit, EIo, EAudit,
  EReadOnlyTarget, EDenied, ECancelled, EShell }
// SCREAMING_SNAKE_CASE of "EConfig" is "E_CONFIG": matches the TS union.

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[error("{code:?}: {message}")]
#[serde(rename_all = "camelCase")]
pub struct CommandError { pub code: ErrorCode, pub message: String, pub detail: Option<String> }

/// One folder of the agent's own data and how much disk it uses (shown in Settings; the app never deletes any of it).
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct StorageArea { pub key: String, pub path: String, pub files: u64, pub bytes: u64, pub truncated: bool }

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AppInfo { pub version: String, pub config_dir: String, pub data_dir: String, pub agent_home: String, pub audit_path: String, pub inbox_path: String }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)] #[serde(rename_all = "camelCase")]
pub enum Theme { #[default] System, Light, Dark }

/// Which engine answers chat messages: the Anthropic API (default) or the local Claude Code CLI.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)] #[serde(rename_all = "camelCase")]
pub enum Backend { #[default] Api, ClaudeCode }
/// Claude Code CLI tool set: read-only (Read, Glob, Grep) or with file edits (Edit, Write added).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)] #[serde(rename_all = "camelCase")]
pub enum CliMode { #[default] ReadOnly, AcceptEdits }
/// Result of `cli_check` (never an error result: `found = false` carries a message).
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CliCheck { pub found: bool, pub path: Option<String>, pub version: Option<String>, pub message: Option<String> }

fn d_model() -> String { "claude-opus-5-5".to_string() }
fn d_fpt_base() -> String { "https://mkp-api.fptcloud.com".to_string() }
fn d_github_url() -> String { "https://api.githubcopilot.com/mcp/".to_string() }
fn d_fpt_model() -> String { "Llama-3.3-70B-Instruct".to_string() }

/// Which model service the API backend talks to (the Claude Code CLI backend ignores it).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)] #[serde(rename_all = "camelCase")]
pub enum Provider { #[default] Anthropic, Fpt }
fn d_true() -> bool { true }
fn d_shell_timeout() -> u32 { 60 }
fn d_max_rounds() -> u32 { 25 }
fn d_connect() -> u32 { 10 }
fn d_idle() -> u32 { 120 }
fn d_context_budget() -> u32 { 150_000 }
fn d_sandbox_engine() -> String { "docker".to_string() }
fn d_sandbox_memory() -> u32 { 1024 }

/// Every field has a serde default and unknown fields are ignored, so an old settings.json
/// (with the former Hermes keys) still loads.
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AppSettings {
  #[serde(default = "d_model")] pub anthropic_model: String,
  /// API provider of the API backend: Anthropic (default) or FPT Smart Cloud (OpenAI-style Chat Completions).
  #[serde(default)] pub provider: Provider,
  /// Base URL of FPT Smart Cloud AI Marketplace (the app appends `/chat/completions`).
  #[serde(default = "d_fpt_base")] pub fpt_base_url: String,
  /// Default model name used with the FPT provider.
  #[serde(default = "d_fpt_model")] pub fpt_model: String,
  /// User workspace folders the agent may read and write.
  #[serde(default)] pub allowed_roots: Vec<String>,
  #[serde(default = "d_true")] pub shell_enabled: bool,
  #[serde(default = "d_shell_timeout")] pub shell_timeout_secs: u32,
  /// Run every `run_command` in a throw-away container (never falls back to the host shell).
  #[serde(default)] pub shell_sandbox: bool,
  /// "docker" or "podman".
  #[serde(default = "d_sandbox_engine")] pub sandbox_engine: String,
  /// Container image; required while `shell_sandbox` is on.
  #[serde(default)] pub sandbox_image: String,
  /// true = the container gets the engine's default network.
  #[serde(default)] pub sandbox_network: bool,
  /// Container memory limit in MB (128..=16384).
  #[serde(default = "d_sandbox_memory")] pub sandbox_memory_mb: u32,
  #[serde(default = "d_max_rounds")] pub max_tool_rounds: u32,
  #[serde(default = "d_connect")] pub connect_timeout_secs: u32,
  #[serde(default = "d_idle")] pub stream_idle_timeout_secs: u32,
  #[serde(default = "d_true")] pub inject_memory: bool,
  #[serde(default = "d_true")] pub schedules_enabled: bool,
  /// Whether the agent may offer the web_fetch tool (every call still needs approval).
  #[serde(default = "d_true")] pub web_fetch_enabled: bool,
  /// Whether the agent may search the web (Brave Search API when a key is set, else Anthropic's server tool).
  #[serde(default = "d_true")] pub web_search_enabled: bool,
  /// Whether the agent may use GitHub through the GitHub MCP server (needs a token; every call asks first).
  #[serde(default)] pub github_mcp_enabled: bool,
  /// Address of the GitHub MCP server (https).
  #[serde(default = "d_github_url")] pub github_mcp_url: String,
  /// Whether GitHub tools that change something (create an issue, comment...) may be called; never delete, push or merge.
  #[serde(default)] pub github_mcp_writes: bool,
  /// Soft context budget in tokens (20000..=900000); the loop clears old tool output at 60% and compacts above it.
  #[serde(default = "d_context_budget")] pub context_budget_tokens: u32,
  /// OS notification when a background task needs the user or has ended.
  #[serde(default = "d_true")] pub notify_tasks: bool,
  /// Background tasks (API backend) keep the cached tools and stable system text for 1 hour instead of 5 minutes.
  #[serde(default = "d_true")] pub task_cache_1h: bool,
  #[serde(default)] pub theme: Theme,
  /// Chat backend; `api` keeps the existing behaviour.
  #[serde(default)] pub backend: Backend,
  #[serde(default)] pub cli_mode: CliMode,
  /// Absolute path to the `claude` executable; empty = look up `claude` on PATH.
  #[serde(default)] pub cli_path: String,
  /// Commands that run by themselves around the agent's tool calls (API backend). Only this file defines them.
  #[serde(default)] pub hooks: Vec<HookRule> }

/// When a hook runs: before a tool starts (a failing command blocks the call) or after it succeeded.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum HookEvent { PreToolUse, PostToolUse }

/// One hook: `command` runs on the host (never in the sandbox) in the first allowed folder when a tool named in
/// `matcher` (`|`-separated tool names, or `*` for every tool) is called.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct HookRule {
  #[serde(default)] pub name: String,
  pub event: HookEvent,
  #[serde(default)] pub matcher: String,
  pub command: String,
  #[serde(default = "d_hook_timeout")] pub timeout_secs: u32,
  #[serde(default = "d_true")] pub enabled: bool }
fn d_hook_timeout() -> u32 { 60 }

/// One file an agent run changed, as kept for rewinding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct CheckpointFile {
  pub path: String,
  /// false = the run created the file.
  pub existed: bool,
  /// Name of the saved copy of the file as it was before the run (None for a created file).
  #[serde(default)] pub snapshot: Option<String>,
  #[serde(default)] pub hash_before: Option<String>,
  /// Hash of the file after the run's last write.
  #[serde(default)] pub hash_after: Option<String>,
  /// Set once the file was put back: "restored" or "skipped: <why>".
  #[serde(default)] pub rewound: Option<String> }
/// The files one agent run (one user message) changed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct Checkpoint {
  pub id: String,
  pub session_id: String,
  pub ts: String,
  /// Start of the message the run answered.
  pub label: String,
  pub files: Vec<CheckpointFile>,
  #[serde(default)] pub rewound_at: Option<String> }
/// A checkpoint plus, per file, what it looks like now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct CheckpointView {
  pub checkpoint: Checkpoint,
  /// Per file, in order: "ready" (as the run left it), "changed" (edited since), "missing", "done" (already rewound).
  pub states: Vec<String> }
/// Result of a rewind: per file, what happened.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct RewindResult { pub restored: u32, pub skipped: u32, pub notes: Vec<String> }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum SecretSlotName { AnthropicKey, BraveKey, FptKey, GithubKey }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum SecretStorage { Keychain, Env, None }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretSlot { pub present: bool, pub storage: SecretStorage }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretStatus { pub anthropic_key: SecretSlot, pub brave_key: SecretSlot, pub fpt_key: SecretSlot, pub github_key: SecretSlot }

// ---- Agent runs (contract sections 2 and 4) ----
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum RunState { Connecting, Streaming, AwaitingApproval, AwaitingInput, Done, Stopped, Error }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum ApprovalDecision { Once, Session, Deny }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum ToolPhase { Requested, AwaitingApproval, Running, Done, Denied, Error }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AgentSendRequest {
    pub session_id: Option<String>,
    pub text: String,
    pub model: Option<String>,
    /// Skill the user invoked with `/<name>`.
    #[serde(default)]
    pub skill: Option<String>,
    /// Working folder chosen under the input box for this run. It must be one of the allowed folders in Settings;
    /// the run then sees only that folder. Empty / absent keeps all configured folders.
    #[serde(default)]
    pub workspace: Option<String>,
    /// Files attached to this message: images, PDFs and plain-text files.
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// How hard the model should think, one of [`EFFORTS`] (CLI backend only). Absent keeps the CLI's choice.
    #[serde(default)]
    pub effort: Option<String>,
}
/// What `--effort` of the Claude Code CLI takes.
pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// One attached file: the name is for display; the kind is decided from the bytes.
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct Attachment { pub name: String, pub data_base64: String }
/// An attachment as the chat shows it (name and kind only; the bytes stay in the session file).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct ViewAttachment { pub name: String, pub kind: String }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AgentStarted { pub run_id: String, pub session_id: String }

// ---- Sessions, memory, skills, schedules ----
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SessionSummary { pub id: String, pub title: String, pub created_at: String, pub updated_at: String, pub model: String, pub message_count: u32 }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ViewTool { pub call_id: String, pub name: String, pub input: Value, pub output: Option<String>, pub is_error: bool }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ViewMessage { pub role: String, pub text: String, pub tools: Vec<ViewTool>, #[serde(default, skip_serializing_if = "Option::is_none")] pub kind: Option<String>, #[serde(default, skip_serializing_if = "Vec::is_empty")] pub attachments: Vec<ViewAttachment> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SessionView { pub id: String, pub title: String, pub created_at: String, pub updated_at: String, pub model: String, pub items: Vec<ViewMessage>, #[serde(default)] pub todos: Vec<TodoItem> }
/// Status of one todo item. The tool input uses `in_progress`; events and stored data use camelCase (`inProgress`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum TodoStatus { Pending, InProgress, Completed }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct TodoItem { pub id: String, pub content: String, pub status: TodoStatus }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct MemoryDoc { pub name: String, pub content: String, pub char_count: u32, pub char_limit: u32, pub exists: bool }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SkillInfo { pub name: String, pub description: String, pub size_bytes: u64, pub updated_at: Option<String> }
/// One match of a skill search: `field` says where the text was found (`name`, `description` or `body`),
/// `snippet` is a short piece of the body around the match.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct SkillHit { pub name: String, pub field: String, #[serde(default, skip_serializing_if = "Option::is_none")] pub snippet: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SkillDoc { pub name: String, pub description: String, pub body: String, pub path: String }
/// One file of an uploaded skill package (relative path inside the skill folder).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct SkillImportFile { pub path: String, pub size_bytes: u64 }
/// Result of `skill_import`: what the package contains (`installed = false` for a dry run).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct SkillImportReport { pub name: String, pub description: String, pub files: Vec<SkillImportFile>, pub total_bytes: u64,
  pub exists: bool, pub installed: bool, pub warnings: Vec<String> }
/// One entry of `skill_files`; `path` is relative to the skill folder, `/`-separated.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct SkillFile { pub path: String, pub size_bytes: u64 }
/// Result of `skill_export`: where the `.skill` file was saved and what is in it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub struct SkillExportReport { pub path: String, pub files: Vec<String>, pub size_bytes: u64, pub warnings: Vec<String> }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum ScheduleKind { Interval, Daily }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum ScheduleStatus { Ok, Error }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct Schedule { pub id: String, pub name: String, pub prompt: String, pub kind: ScheduleKind, pub every_minutes: Option<u32>,
  pub daily_at: Option<String>, pub enabled: bool, pub last_run_at: Option<String>, pub next_run_at: Option<String>,
  pub last_status: Option<ScheduleStatus>, pub last_error: Option<String>,
  /// "Deleted" by the user: kept in the database (the app never deletes data) but not listed and never run.
  #[serde(default)] pub archived: bool }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ScheduleInput { pub id: Option<String>, pub name: String, pub prompt: String, pub kind: ScheduleKind,
  pub every_minutes: Option<u32>, pub daily_at: Option<String>, pub enabled: bool }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ScheduleRun { pub file: String, pub started_at: String, pub size_bytes: u64,
  /// A run that failed: its text is an error report (see `ERROR_REPORT_MARK`), not an answer.
  #[serde(default)] pub failed: bool }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum ProposalFormat { LearningReviewer, SkillCurator }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum ProposalKind { Patch, Reference, NewSkill, Memory, Merge, FixDescription, Split, FixAgent }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum BlockStatus { Pending, Invalid, Applied, Acknowledged, Rejected, Failed, Undone }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum Severity { Error, Warning }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ParseIssue { pub line: u32, pub block_id: Option<String>, pub severity: Severity, pub code: String, pub message: String }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProposalField { pub label: String, pub label_note: Option<String>, pub value: String, pub line: u32 }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OldSpec { Exact { text: String }, SectionAfter { heading: String }, NewEntry, NewFile }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProposalBlock { pub block_ref: String, pub block_id: String, pub format: ProposalFormat, pub kind: Option<ProposalKind>,
  pub kind_raw: String, pub qualifier: Option<String>, pub target: Option<String>, pub signal: Option<String>,
  pub evidence: Option<String>, pub old: Option<OldSpec>, pub new_text: Option<String>, pub fields: Vec<ProposalField>,
  pub start_line: u32, pub end_line: u32, pub raw: String, pub applicable: bool, pub status: BlockStatus, pub issues: Vec<ParseIssue> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProposalDocument { pub doc_id: String, pub source_path: String, pub source_sha256: String, pub format: ProposalFormat,
  pub title: String, pub imported_at: String, pub blocks: Vec<ProposalBlock>, pub issues: Vec<ParseIssue> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProposalDocSummary { pub doc_id: String, pub source_path: String, pub format: ProposalFormat, pub title: String,
  pub imported_at: String, pub total: u32, pub pending: u32, pub invalid: u32, pub done: u32 }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum DiffOp { Context, Add, Remove }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DiffLine { pub op: DiffOp, pub old_line: Option<u32>, pub new_line: Option<u32>, pub text: String }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DiffHunk { pub header: String, pub lines: Vec<DiffLine> }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum ApplyAction { Replace, InsertAfterSection, AppendEntry, CreateFile, None }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ApplyPreview { pub block_ref: String, pub target_path: Option<String>, pub action: ApplyAction, pub allowed: bool,
  pub deny_reasons: Vec<CommandError>, pub match_count: Option<u32>, pub hash_before: Option<String>,
  pub hunks: Vec<DiffHunk>, pub warnings: Vec<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ApplyResult { pub audit_id: String, pub block_ref: String, pub status: BlockStatus, pub target_path: Option<String>,
  pub backup_path: Option<String>, pub hash_before: Option<String>, pub hash_after: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DecisionResult { pub audit_id: String, pub block_ref: String, pub status: BlockStatus }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "snake_case")]
pub enum AuditAction { Import, ApplyIntent, Apply, ApplyFailed, Reject, Acknowledge, Undo, SettingsChange,
  /// Agent side effects (actor "agent"): file write/edit, shell command, skill save, memory add, denied approval.
  AgentWrite, AgentCommand, AgentSkill, AgentMemory, AgentDenied,
  /// web_fetch intent/result (the URL is logged without its query string).
  AgentFetch,
  /// web_search (Brave) intent/result: the query (clipped) and the result count, never the key.
  AgentSearch,
  /// Skill package (.skill / .md) installed by the user from the Skills screen (intent and result; never the content).
  SkillImport,
  /// git_commit / git_branch (actor "agent"): intent, then the commit or branch that was made (the subject line, never the diff).
  AgentGit,
  /// github / github_tools through the GitHub MCP server (actor "agent"): intent, then the outcome (tool name and argument names, never the values).
  AgentMcp,
  /// A hook command ran around an agent tool call (actor "agent"): the rule, the tool and how it ended, never the output.
  AgentHook,
  /// The user put the files of one agent run back (intent and result per file).
  AgentRewind }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum AuditResult { Ok, Error }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AuditEntry { pub id: String, pub ts: String, pub actor: String, pub action: AuditAction, pub block_ref: Option<String>,
  pub source_path: Option<String>, pub source_sha256: Option<String>, pub target_path: Option<String>,
  pub hash_before: Option<String>, pub hash_after: Option<String>, pub backup_path: Option<String>, pub reason: Option<String>,
  pub result: AuditResult, pub error_code: Option<ErrorCode>, pub message: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AuditPage { pub items: Vec<AuditEntry>, pub total: u32, pub path: String }
