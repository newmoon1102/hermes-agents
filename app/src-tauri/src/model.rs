// Transcribed from T2 section 3.4. Authoritative contract for T4.
#![allow(dead_code)]
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode { EConfig, EUrlNotAllowed, EUnreachable, ETimeout, EAuth, ESessionOwned, EBusy, EHttp,
  EProtocol, EKeychain, ENotFound, EPathDenied, EReadOnlyTarget, EParse, EOldNotFound, EOldNotUnique,
  EStale, ETargetExists, EInvalidState, ELimit, EIo, EAudit }
// SCREAMING_SNAKE_CASE of "EConfig" is "E_CONFIG", "EUrlNotAllowed" is "E_URL_NOT_ALLOWED": matches the TS union.

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[error("{code:?}: {message}")]
#[serde(rename_all = "camelCase")]
pub struct CommandError { pub code: ErrorCode, pub message: String, pub detail: Option<String> }

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AppInfo { pub version: String, pub config_dir: String, pub data_dir: String, pub audit_path: String, pub inbox_path: String }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum Theme { System, Light, Dark }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum DashboardAuthKind { None, Bearer, Header, Cookie }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DashboardAuth { pub kind: DashboardAuthKind, pub name: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EndpointPaths { pub health: String, pub models: String, pub chat_completions: String, pub sessions: String,
  pub session_messages: String, pub jobs: String, pub skills: String, pub dash_status: String, pub dash_sessions: String,
  pub dash_session_messages: String, pub dash_cron: String, pub dash_skills: String, pub dash_memory: String }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)] #[serde(rename_all = "camelCase")]
pub enum ChatProvider { #[default] Hermes, Anthropic }
fn default_anthropic_model() -> String { "claude-opus-5-5".to_string() }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AppSettings {
  /// Where chat goes: the Hermes API server, or the Anthropic Messages API (api.anthropic.com).
  #[serde(default)] pub chat_provider: ChatProvider,
  #[serde(default = "default_anthropic_model")] pub anthropic_model: String, pub api_base_url: String, pub dashboard_base_url: Option<String>, pub dashboard_auth: DashboardAuth,
  pub allow_remote: bool, pub hermes_home: String, pub profile: Option<String>, pub allowed_roots: Vec<String>,
  pub model: Option<String>, pub send_full_history: bool, pub connect_timeout_secs: u32, pub stream_idle_timeout_secs: u32,
  pub theme: Theme, pub endpoints: EndpointPaths }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum SecretSlotName { ApiKey, DashboardToken, AnthropicKey }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum SecretStorage { Keychain, Env, None }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretSlot { pub present: bool, pub storage: SecretStorage }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretStatus { pub api_key: SecretSlot, pub dashboard_token: SecretSlot, pub anthropic_key: SecretSlot }

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProbeResult { pub ok: bool, pub status: Option<u16>, pub latency_ms: Option<u64>, pub error_code: Option<ErrorCode>, pub message: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct HermesHomeProbe { pub path: String, pub exists: bool, pub found: Vec<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ConnectionReport { pub health: ProbeResult, pub auth: ProbeResult, pub models: Vec<String>,
  pub dashboard: Option<ProbeResult>, pub hermes_home: HermesHomeProbe, pub checked_at: String }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum ChatRole { System, User, Assistant, Tool }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ChatMessage { pub role: ChatRole, pub content: String }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ChatSendRequest { pub messages: Vec<ChatMessage>, pub session_id: Option<String>, pub model: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ChatStarted { pub stream_id: String }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ChatDeltaEvent { pub stream_id: String, pub seq: u64, pub text: String }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ChatToolEvent { pub stream_id: String, pub raw: Value }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ChatDoneEvent { pub stream_id: String, pub finish_reason: Option<String>, pub session_id: Option<String>, pub usage: Option<Value> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ChatErrorEvent { pub stream_id: String, pub error: CommandError }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum RunState { Connecting, Streaming, Done, Stopped, Error }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RunStatusEvent { pub stream_id: String, pub state: RunState, pub at: String }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum DataSource { ApiServer, Dashboard, Disk }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SessionSummary { pub id: String, pub title: Option<String>, pub updated_at: Option<String>, pub message_count: Option<u64>, pub source: Option<String>, pub raw: Value }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SessionList { pub items: Vec<SessionSummary>, pub data_source: DataSource, pub warnings: Vec<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SessionMessage { pub role: String, pub content: String, pub created_at: Option<String>, pub raw: Value }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SessionMessages { pub session_id: String, pub items: Vec<SessionMessage>, pub data_source: DataSource }

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SkillEntry { pub name: String, pub category: Option<String>, pub rel_path: String, pub description: Option<String>,
  pub version: Option<String>, pub size_bytes: u64, pub enabled: Option<bool>, pub read_only: bool }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SkillList { pub root: String, pub items: Vec<SkillEntry>, pub api_names: Option<Vec<String>>, pub warnings: Vec<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct TextFile { pub path: String, pub rel_path: String, pub content: String, pub size_bytes: u64, pub sha256: String,
  pub modified_at: Option<String>, pub read_only: bool, pub truncated: bool }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct FileEntry { pub rel_path: String, pub size_bytes: u64, pub modified_at: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct MemoryFile { pub name: String, pub path: String, pub exists: bool, pub content: String, pub entries: Vec<String>, pub char_count: u32, pub char_limit: u32 }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct MemoryView { pub files: Vec<MemoryFile>, pub warnings: Vec<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CronJob { pub id: String, pub name: Option<String>, pub schedule: Option<String>, pub enabled: Option<bool>,
  pub last_run_at: Option<String>, pub next_run_at: Option<String>, pub raw: Value }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CronList { pub items: Vec<CronJob>, pub data_source: DataSource, pub warnings: Vec<String> }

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
pub enum AuditAction { Import, ApplyIntent, Apply, ApplyFailed, Reject, Acknowledge, Undo, SettingsChange }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum AuditResult { Ok, Error }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AuditEntry { pub id: String, pub ts: String, pub actor: String, pub action: AuditAction, pub block_ref: Option<String>,
  pub source_path: Option<String>, pub source_sha256: Option<String>, pub target_path: Option<String>,
  pub hash_before: Option<String>, pub hash_after: Option<String>, pub backup_path: Option<String>, pub reason: Option<String>,
  pub result: AuditResult, pub error_code: Option<ErrorCode>, pub message: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AuditPage { pub items: Vec<AuditEntry>, pub total: u32, pub path: String }

// ---- Tasks (Hermes /v1/runs) ----
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct TaskStarted { pub run_id: String, pub status: String }
/// One run event: `event` is the Hermes event name (`run.started`, `tool.started`, `message.delta`, ...),
/// `data` the raw JSON payload as received.
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct TaskEventPayload { pub run_id: String, pub seq: Option<u64>, pub event: String, pub data: Value }
/// The event stream of a run ended; `error` is set when it ended abnormally (the run may still be going).
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct TaskEndPayload { pub run_id: String, pub error: Option<CommandError> }
