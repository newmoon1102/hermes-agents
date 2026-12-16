# T2: Architecture and feature spec: Hermes companion client (Tauri 2 + React + TS)

Inputs read: `brief.md`, `plan.md`, `outputs/T1-hermes-interfaces.md` (cited as "T1 §n"), `agents/learning-reviewer.md`, `agents/skill-curator.md`, `.harness/work/curator-run/outputs/T1-skill-audit.md`, `WORK-LANES.md`. Hermes facts come only from T1. Anything T1 marks UNVERIFIED stays UNVERIFIED here and is placed behind a setting or an adapter.

## 1 Overview

**What it is.** This is an unofficial desktop companion for NousResearch Hermes Agent. It is lightweight and focused on six jobs:
1. Chat with streaming against the Hermes OpenAI-compatible API server.
2. Browse sessions.
3. View skills and memory, read from disk under a configurable `HERMES_HOME`.
4. View cron jobs.
5. Run a **Proposal Inbox** that parses learning-reviewer and skill-curator Markdown, shows a dry-run diff, and lets the user approve (backup, then atomic apply, then audit log) or reject.
6. Show an audit log viewer.

**Positioning.** An official Hermes Desktop app exists (T1 §2.6, §4). This client does not try to replace it or copy its UI. It is a companion whose distinguishing features are proposal review and skill/memory inspection. The npm package name stays `hermes-desktop`, as brief.md assumes. The window title and `productName` are **"Hermes Companion"** and the README must say "unofficial, not affiliated with Nous Research" (see §9 R1).

**Integration priorities** (from T1 §1):

| Priority | Surface | Used for | Facts |
|---|---|---|---|
| 1 | OpenAI-compatible API server, default `http://127.0.0.1:8642`, `Authorization: Bearer API_SERVER_KEY` | chat (SSE), sessions, cron jobs, skills list, models, health | T1 §2.1 |
| 2 | Web dashboard REST, default `http://127.0.0.1:9119` (optional, documented as deprecated) | session/cron/skills/memory fallback | T1 §2.2; token transport UNVERIFIED |
| 3 | Direct disk reads under `HERMES_HOME` (default `%LOCALAPPDATA%\hermes` on native Windows, `~/.hermes` elsewhere) | skill bodies, memory text, cron jobs/outputs | T1 §3, §4 |
| Not used | `/api/ws` JSON-RPC, `/api/pty`, ACP, MCP | not used: schemas UNVERIFIED, or wrong fit | T1 §2.2–2.4 |

**Brief.md acceptance criteria covered:** AC1 build; AC3 connect and stream, with a clear error when there is no server; AC4 parser; AC5 approve/reject/backup/audit; AC6 unit tests. AC2 is T1's responsibility and §8 maps it to a review check.

## 2 Architecture

### 2.1 Module diagram and trust boundary

```
+--------------------------------------------------------------------------------+
| WebView (React UI) -- UNTRUSTED for I/O                                         |
|  screens/: Settings Chat Sessions Skills Memory Cron Inbox Audit               |
|  state/ (pure reducers)  api/commands.ts (typed invoke wrappers)  api/events.ts |
|  No fetch(), no fs, no shell. CSP connect-src = IPC only.                      |
+-------------------------------- invoke()/listen() ------------------------------+
                    | Tauri IPC (capability: main window, own commands + event listen only)
+--------------------------------------------------------------------------------+
| Rust core (src-tauri) -- TRUSTED, owns all I/O                                  |
|  commands/*  (thin #[tauri::command] adapters, map errors to CommandError)      |
|   |-- settings.rs   settings JSON in app_config_dir (outside repo)              |
|   |-- secrets.rs    OS keychain (keyring) / env fallback; never returns secret  |
|   |-- hermes/       client.rs (reqwest, base-URL guard, no redirects)            |
|   |                 sse.rs (line parser, skips ':' keepalive) endpoints.rs       |
|   |                 normalize.rs (loose JSON -> typed summaries)                 |
|   |-- library/      skills.rs memory.rs cron.rs (disk reads under HERMES_HOME)   |
|   |-- proposals/    parser.rs model.rs resolve.rs apply.rs diff.rs inbox.rs      |
|   |-- fs_guard.rs   path allowlist, synced-skill refusal, traversal defence     |
|   |-- audit.rs      append-only JSONL in app_data_dir                            |
|   `-- error.rs      CommandError { code, message, detail }                       |
+-------------------------------|------------------------|-----------------------+
                                v                        v
           Hermes API server / dashboard          Filesystem: HERMES_HOME (read),
           (configured base URLs only,            allowlisted roots (read + guarded
            loopback by default)                  write .md), app config/data dirs
```

Rules for the boundary:
- The UI never touches the network or the filesystem directly. Every read, write, HTTP request, keychain access and file dialog goes through a Tauri command (§3). The webview gets no `fs`, `http`, `shell` or `dialog` plugin permissions. The file picker for proposal import is opened **from Rust** (`tauri-plugin-dialog` Rust API), so the webview needs no dialog permission.
- The UI receives secrets only as status (`present: true/false`), never as values.
- Every path that comes from the UI or from a proposal is treated as untrusted and goes through `fs_guard` (§6.4).
- The core logic modules (`hermes/sse.rs`, `proposals/*`, `fs_guard.rs`, `audit.rs`) do not depend on Tauri types. They take plain arguments such as `&Path` roots and a clock, so `cargo test` can unit-test them without a window.

### 2.2 Data flows

**Chat (stream)**
1. The UI calls `chat_send({ req })`. Rust validates settings, reads the key from the keychain, creates `streamId` (uuid v4), and returns `{ streamId }` immediately.
2. A tokio task does `POST {apiBaseUrl}{endpoints.chatCompletions}` with `"stream": true`. It sends `X-Hermes-Session-Id` when a session is selected (T1 §2.1). It emits `run:status` = `connecting`.
3. The SSE parser handles each line:
   - Lines starting with `:` are skipped (keepalive, T1 §2.1).
   - `event: hermes.tool.progress` is turned into a `chat:tool` event; its payload shape is UNVERIFIED and is passed through raw.
   - A `data:` line with JSON `chat.completion.chunk` sends `choices[0].delta.content` as `chat:delta` (status becomes `streaming`).
   - `data: [DONE]` or end-of-stream sends `chat:done`. The `[DONE]` sentinel is an OpenAI convention that T1 does not state, so both are accepted.
4. Errors are mapped to `CommandError` and sent as `chat:error` plus `run:status=error`:
   - connection refused → `E_UNREACHABLE`
   - 401/403 → `E_AUTH`
   - 409 → `E_SESSION_OWNED` (T1 §2.1)
   - 429 → `E_BUSY` (T1 §2.1)
   - idle timeout → `E_TIMEOUT`
5. `chat_stop({ streamId })` aborts the task (the HTTP stream is dropped) and emits `run:status=stopped`.

**Proposal approve**
1. `proposals_import` → Rust opens the dialog, reads the file (≤ 2 MiB), parses it (§5), stores the document in `inbox.json`, and appends an `import` audit entry.
2. `proposal_preview` → resolve the target, run the path guard, apply the match rule (Old matches exactly once), build the diff, and compute `hashBefore`. The UI shows the diff.
3. `proposal_approve({ blockRef, expectedHashBefore })`, in order:
   1. Re-run all of the preview checks.
   2. Re-hash the target. If it differs from `expectedHashBefore`, stop with `E_STALE`.
   3. Write an `apply_intent` audit entry.
   4. Back up to `FILE.bak.YYYYMMDD-HHMMSS`.
   5. Write a temp file in the same directory, fsync it, then rename it over the target.
   6. Re-hash the target (`hashAfter`) and write an `apply` audit entry.
4. `proposal_reject` → changes inbox status and audit only. The target file is never opened for writing.

### 2.3 State and persistence (all outside the repo)

| Data | Location (Tauri path API) | Format |
|---|---|---|
| Settings | `app_config_dir()/settings.json` | JSON (`AppSettings`) |
| API key, dashboard token | OS keychain: service `hermes-companion`, accounts `api-key` and `dashboard-token`; read-only fallback env vars `HERMES_COMPANION_API_KEY` and `HERMES_COMPANION_DASHBOARD_TOKEN` | secret |
| Proposal inbox | `app_data_dir()/inbox/inbox.json` plus a raw copy of each imported file, `inbox/docs/{docId}.md` | JSON + Markdown |
| Audit log | `app_data_dir()/audit/audit.jsonl` | JSONL, append-only |
| Backups | next to the target: `FILE.bak.YYYYMMDD-HHMMSS` | original bytes |

Tauri `identifier`: `local.hermes-companion.app`, so `app_config_dir` on Windows is `%APPDATA%\local.hermes-companion.app\`.

## 3 Command contract (Rust + TS)

### 3.1 Conventions (binding for T4 and T5)
- Every command is `async`. Rust returns `Result<T, CommandError>`, and TS `invoke` rejects with a `CommandError` object.
- JS argument keys are camelCase. Tauri 2 maps them to the snake_case Rust parameter names by default, e.g. TS `{ blockRef }` reaches Rust as `block_ref`.
- Every struct uses `#[serde(rename_all = "camelCase")]`. Every enum uses `#[serde(rename_all = "camelCase")]`, except `ErrorCode` (`SCREAMING_SNAKE_CASE`) and `AuditAction` (`snake_case`).
- Timestamps are RFC 3339 strings with local offset. Hashes are lowercase hex SHA-256. `raw` fields carry the untouched JSON from Hermes, because payload shapes are UNVERIFIED (T1 §5 Q4).
- TS wrappers live in `src/api/commands.ts` and have the same names in camelCase, e.g. `settingsGet()`. Event helpers live in `src/api/events.ts`.

### 3.2 Command table

| # | Command | TS signature (in `commands.ts`) | Rust signature (in `commands/*.rs`) |
|---|---|---|---|
| 1 | `app_info` | `appInfo(): Promise<AppInfo>` | `async fn app_info(app: AppHandle) -> Result<AppInfo, CommandError>` |
| 2 | `settings_get` | `settingsGet(): Promise<AppSettings>` | `async fn settings_get(state: State<'_, AppState>) -> Result<AppSettings, CommandError>` |
| 3 | `settings_save` | `settingsSave(settings: AppSettings): Promise<AppSettings>` | `async fn settings_save(state: State<'_, AppState>, settings: AppSettings) -> Result<AppSettings, CommandError>` |
| 4 | `secret_status` | `secretStatus(): Promise<SecretStatus>` | `async fn secret_status(state: State<'_, AppState>) -> Result<SecretStatus, CommandError>` |
| 5 | `secret_set` | `secretSet(slot: SecretSlotName, value: string): Promise<SecretStatus>` | `async fn secret_set(state: State<'_, AppState>, slot: SecretSlotName, value: String) -> Result<SecretStatus, CommandError>` |
| 6 | `secret_clear` | `secretClear(slot: SecretSlotName): Promise<SecretStatus>` | `async fn secret_clear(state: State<'_, AppState>, slot: SecretSlotName) -> Result<SecretStatus, CommandError>` |
| 7 | `connection_test` | `connectionTest(): Promise<ConnectionReport>` | `async fn connection_test(state: State<'_, AppState>) -> Result<ConnectionReport, CommandError>` |
| 8 | `chat_send` | `chatSend(req: ChatSendRequest): Promise<ChatStarted>` | `async fn chat_send(app: AppHandle, state: State<'_, AppState>, req: ChatSendRequest) -> Result<ChatStarted, CommandError>` |
| 9 | `chat_stop` | `chatStop(streamId: string): Promise<boolean>` | `async fn chat_stop(state: State<'_, AppState>, stream_id: String) -> Result<bool, CommandError>` |
| 10 | `sessions_list` | `sessionsList(query: string \| null): Promise<SessionList>` | `async fn sessions_list(state: State<'_, AppState>, query: Option<String>) -> Result<SessionList, CommandError>` |
| 11 | `session_messages` | `sessionMessages(sessionId: string): Promise<SessionMessages>` | `async fn session_messages(state: State<'_, AppState>, session_id: String) -> Result<SessionMessages, CommandError>` |
| 12 | `skills_list` | `skillsList(): Promise<SkillList>` | `async fn skills_list(state: State<'_, AppState>) -> Result<SkillList, CommandError>` |
| 13 | `memory_read` | `memoryRead(): Promise<MemoryView>` | `async fn memory_read(state: State<'_, AppState>) -> Result<MemoryView, CommandError>` |
| 14 | `cron_list` | `cronList(): Promise<CronList>` | `async fn cron_list(state: State<'_, AppState>) -> Result<CronList, CommandError>` |
| 15 | `cron_outputs` | `cronOutputs(jobId: string): Promise<FileEntry[]>` | `async fn cron_outputs(state: State<'_, AppState>, job_id: String) -> Result<Vec<FileEntry>, CommandError>` |
| 16 | `hermes_file_read` | `hermesFileRead(relPath: string): Promise<TextFile>` | `async fn hermes_file_read(state: State<'_, AppState>, rel_path: String) -> Result<TextFile, CommandError>` |
| 17 | `proposals_import` | `proposalsImport(path: string \| null): Promise<ProposalDocument \| null>` | `async fn proposals_import(app: AppHandle, state: State<'_, AppState>, path: Option<String>) -> Result<Option<ProposalDocument>, CommandError>` |
| 18 | `proposals_list` | `proposalsList(): Promise<ProposalDocSummary[]>` | `async fn proposals_list(state: State<'_, AppState>) -> Result<Vec<ProposalDocSummary>, CommandError>` |
| 19 | `proposal_doc_get` | `proposalDocGet(docId: string): Promise<ProposalDocument>` | `async fn proposal_doc_get(state: State<'_, AppState>, doc_id: String) -> Result<ProposalDocument, CommandError>` |
| 20 | `proposal_preview` | `proposalPreview(blockRef: string): Promise<ApplyPreview>` | `async fn proposal_preview(state: State<'_, AppState>, block_ref: String) -> Result<ApplyPreview, CommandError>` |
| 21 | `proposal_approve` | `proposalApprove(blockRef: string, expectedHashBefore: string \| null): Promise<ApplyResult>` | `async fn proposal_approve(state: State<'_, AppState>, block_ref: String, expected_hash_before: Option<String>) -> Result<ApplyResult, CommandError>` |
| 22 | `proposal_reject` | `proposalReject(blockRef: string, reason: string \| null): Promise<DecisionResult>` | `async fn proposal_reject(state: State<'_, AppState>, block_ref: String, reason: Option<String>) -> Result<DecisionResult, CommandError>` |
| 23 | `apply_undo` | `applyUndo(auditId: string): Promise<ApplyResult>` | `async fn apply_undo(state: State<'_, AppState>, audit_id: String) -> Result<ApplyResult, CommandError>` |
| 24 | `audit_list` | `auditList(limit: number, beforeId: string \| null): Promise<AuditPage>` | `async fn audit_list(state: State<'_, AppState>, limit: u32, before_id: Option<String>) -> Result<AuditPage, CommandError>` |

Notes on specific commands:
- **`proposals_import`**: `path = null` opens the native picker (filter `*.md`) and returns `null` if the user cancels. A non-null `path` must pass `fs_guard` read rules (§6.4); it exists so tests and drag-and-drop can work.
- **`hermes_file_read`**: reads only under `hermesHome`. Allowed extensions are `.md .yaml .yml .json .txt .log`. The command denies `.env`, `auth.json`, `*.db` and any path under `logs/` larger than 2 MiB (it returns the tail instead, with a warning).

**Events** (Rust `app.emit(name, payload)`; TS `listen<T>(name, cb)`):

| Event | Payload TS / Rust | When |
|---|---|---|
| `chat:delta` | `ChatDeltaEvent` | each text fragment |
| `chat:tool` | `ChatToolEvent` | each `hermes.tool.progress` SSE event (T1 §2.1) |
| `chat:done` | `ChatDoneEvent` | `[DONE]` or clean end of stream |
| `chat:error` | `ChatErrorEvent` | any stream failure; always followed by `run:status=error` |
| `run:status` | `RunStatusEvent` | `connecting`, `streaming`, `done`, `stopped`, `error` |

Every payload carries `streamId`, and the UI ignores events for other streams.

### 3.3 TypeScript types (`src/api/types.ts`, authoritative for T5)

```ts
export type ErrorCode =
  | "E_CONFIG" | "E_URL_NOT_ALLOWED" | "E_UNREACHABLE" | "E_TIMEOUT" | "E_AUTH"
  | "E_SESSION_OWNED" | "E_BUSY" | "E_HTTP" | "E_PROTOCOL" | "E_KEYCHAIN"
  | "E_NOT_FOUND" | "E_PATH_DENIED" | "E_READ_ONLY_TARGET" | "E_PARSE"
  | "E_OLD_NOT_FOUND" | "E_OLD_NOT_UNIQUE" | "E_STALE" | "E_TARGET_EXISTS"
  | "E_INVALID_STATE" | "E_LIMIT" | "E_IO" | "E_AUDIT";
export interface CommandError { code: ErrorCode; message: string; detail: string | null; }

export interface AppInfo { version: string; configDir: string; dataDir: string; auditPath: string; inboxPath: string; }

export type Theme = "system" | "light" | "dark";
export type DashboardAuthKind = "none" | "bearer" | "header" | "cookie";
export interface DashboardAuth { kind: DashboardAuthKind; name: string | null; } // UNVERIFIED transport (T1 §2.2, §5 Q2)
export interface EndpointPaths {
  health: string;              // "/health"                         (T1 §2.1)
  models: string;              // "/v1/models"                      (T1 §2.1)
  chatCompletions: string;     // "/v1/chat/completions"            (T1 §2.1)
  sessions: string;            // "/api/sessions"                   (T1 §2.1)
  sessionMessages: string;     // "/api/sessions/{id}/messages"     UNVERIFIED exact path (T1 §2.1 lists "/messages")
  jobs: string;                // "/api/jobs"                       (T1 §2.1)
  skills: string;              // "/v1/skills"                      (T1 §2.1)
  dashStatus: string;          // "/api/status"                     (T1 §2.2)
  dashSessions: string;        // "/api/sessions"                   (T1 §2.2)
  dashSessionMessages: string; // "/api/sessions/{id}/messages"     (T1 §2.2)
  dashCron: string;            // "/api/cron/jobs"                  (T1 §2.2)
  dashSkills: string;          // "/api/skills"                     (T1 §2.2)
  dashMemory: string;          // "/api/memory"                     (T1 §2.2)
}
export interface AppSettings {
  apiBaseUrl: string;               // default "http://127.0.0.1:8642"
  dashboardBaseUrl: string | null;  // default null (suggest "http://127.0.0.1:9119")
  dashboardAuth: DashboardAuth;     // default { kind: "none", name: null }
  allowRemote: boolean;             // default false; when true, non-loopback hosts must use https
  hermesHome: string;               // default: %LOCALAPPDATA%\hermes (Windows) / ~/.hermes (T1 §3)
  profile: string | null;           // maps to HERMES_HOME/profiles/{name} for disk reads (T1 §3)
  allowedRoots: string[];           // write allowlist; default [hermesHome]
  model: string | null;             // null = first id from /v1/models
  sendFullHistory: boolean;         // default true; UNVERIFIED interplay with X-Hermes-Session-Id
  connectTimeoutSecs: number;       // default 10
  streamIdleTimeoutSecs: number;    // default 120 (server keepalive every 10 s, T1 §2.1)
  theme: Theme;                     // default "system"
  endpoints: EndpointPaths;
}
export type SecretSlotName = "apiKey" | "dashboardToken";
export interface SecretSlot { present: boolean; storage: "keychain" | "env" | "none"; }
export interface SecretStatus { apiKey: SecretSlot; dashboardToken: SecretSlot; }

export interface ProbeResult { ok: boolean; status: number | null; latencyMs: number | null; errorCode: ErrorCode | null; message: string | null; }
export interface ConnectionReport {
  health: ProbeResult;          // GET health (public, T1 §2.1)
  auth: ProbeResult;            // GET models with Bearer
  models: string[];
  dashboard: ProbeResult | null;
  hermesHome: { path: string; exists: boolean; found: string[] }; // e.g. ["skills","memories","cron"]
  checkedAt: string;
}

export type ChatRole = "system" | "user" | "assistant" | "tool";
export interface ChatMessage { role: ChatRole; content: string; }
export interface ChatSendRequest { messages: ChatMessage[]; sessionId: string | null; model: string | null; }
export interface ChatStarted { streamId: string; }
export interface ChatDeltaEvent { streamId: string; seq: number; text: string; }
export interface ChatToolEvent { streamId: string; raw: unknown; }
export interface ChatDoneEvent { streamId: string; finishReason: string | null; sessionId: string | null; usage: unknown | null; }
export interface ChatErrorEvent { streamId: string; error: CommandError; }
export type RunState = "connecting" | "streaming" | "done" | "stopped" | "error";
export interface RunStatusEvent { streamId: string; state: RunState; at: string; }

export type DataSource = "apiServer" | "dashboard" | "disk";
export interface SessionSummary { id: string; title: string | null; updatedAt: string | null; messageCount: number | null; source: string | null; raw: unknown; }
export interface SessionList { items: SessionSummary[]; dataSource: DataSource; warnings: string[]; }
export interface SessionMessage { role: string; content: string; createdAt: string | null; raw: unknown; }
export interface SessionMessages { sessionId: string; items: SessionMessage[]; dataSource: DataSource; }

export interface SkillEntry { name: string; category: string | null; relPath: string; description: string | null; version: string | null; sizeBytes: number; enabled: boolean | null; readOnly: boolean; }
export interface SkillList { root: string; items: SkillEntry[]; apiNames: string[] | null; warnings: string[]; }
export interface TextFile { path: string; relPath: string; content: string; sizeBytes: number; sha256: string; modifiedAt: string | null; readOnly: boolean; truncated: boolean; }
export interface FileEntry { relPath: string; sizeBytes: number; modifiedAt: string | null; }
export interface MemoryFile { name: string; path: string; exists: boolean; content: string; entries: string[]; charCount: number; charLimit: number; }
export interface MemoryView { files: MemoryFile[]; warnings: string[]; }
export interface CronJob { id: string; name: string | null; schedule: string | null; enabled: boolean | null; lastRunAt: string | null; nextRunAt: string | null; raw: unknown; }
export interface CronList { items: CronJob[]; dataSource: DataSource; warnings: string[]; }

export type ProposalFormat = "learningReviewer" | "skillCurator";
export type ProposalKind = "patch" | "reference" | "newSkill" | "memory" | "merge" | "fixDescription" | "split" | "fixAgent";
export type BlockStatus = "pending" | "invalid" | "applied" | "acknowledged" | "rejected" | "failed" | "undone";
export type Severity = "error" | "warning";
export interface ParseIssue { line: number; blockId: string | null; severity: Severity; code: string; message: string; }
export interface ProposalField { label: string; labelNote: string | null; value: string; line: number; }
export type OldSpec =
  | { kind: "exact"; text: string }
  | { kind: "sectionAfter"; heading: string }
  | { kind: "newEntry" }
  | { kind: "newFile" };
export interface ProposalBlock {
  blockRef: string;            // "{docId}#P1"
  blockId: string;             // "P1" | "A4"
  format: ProposalFormat;
  kind: ProposalKind | null;
  kindRaw: string;
  qualifier: string | null;    // curator text after the kind, e.g. "(`rpa-bd-dd-jp`)"
  target: string | null;       // learning-reviewer only
  signal: string | null;
  evidence: string | null;
  old: OldSpec | null;
  newText: string | null;
  fields: ProposalField[];     // every top-level field in order, including extra labels
  startLine: number; endLine: number; raw: string;
  applicable: boolean;         // true only for P-blocks without errors
  status: BlockStatus;
  issues: ParseIssue[];
}
export interface ProposalDocument { docId: string; sourcePath: string; sourceSha256: string; format: ProposalFormat; title: string; importedAt: string; blocks: ProposalBlock[]; issues: ParseIssue[]; }
export interface ProposalDocSummary { docId: string; sourcePath: string; format: ProposalFormat; title: string; importedAt: string; total: number; pending: number; invalid: number; done: number; }

export type DiffOp = "context" | "add" | "remove";
export interface DiffLine { op: DiffOp; oldLine: number | null; newLine: number | null; text: string; }
export interface DiffHunk { header: string; lines: DiffLine[]; }
export type ApplyAction = "replace" | "insertAfterSection" | "appendEntry" | "createFile" | "none";
export interface ApplyPreview {
  blockRef: string; targetPath: string | null; action: ApplyAction; allowed: boolean;
  denyReasons: CommandError[]; matchCount: number | null; hashBefore: string | null;
  hunks: DiffHunk[]; warnings: string[];
}
export interface ApplyResult { auditId: string; blockRef: string; status: BlockStatus; targetPath: string | null; backupPath: string | null; hashBefore: string | null; hashAfter: string | null; }
export interface DecisionResult { auditId: string; blockRef: string; status: BlockStatus; }

export type AuditAction = "import" | "apply_intent" | "apply" | "apply_failed" | "reject" | "acknowledge" | "undo" | "settings_change";
export interface AuditEntry {
  id: string; ts: string; actor: string; action: AuditAction;
  blockRef: string | null; sourcePath: string | null; sourceSha256: string | null;
  targetPath: string | null; hashBefore: string | null; hashAfter: string | null; backupPath: string | null;
  reason: string | null; result: "ok" | "error"; errorCode: ErrorCode | null; message: string | null;
}
export interface AuditPage { items: AuditEntry[]; total: number; path: string; }
```

### 3.4 Rust structs (`src-tauri/src/model.rs` + `error.rs`, authoritative for T4)

```rust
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
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AppSettings { pub api_base_url: String, pub dashboard_base_url: Option<String>, pub dashboard_auth: DashboardAuth,
  pub allow_remote: bool, pub hermes_home: String, pub profile: Option<String>, pub allowed_roots: Vec<String>,
  pub model: Option<String>, pub send_full_history: bool, pub connect_timeout_secs: u32, pub stream_idle_timeout_secs: u32,
  pub theme: Theme, pub endpoints: EndpointPaths }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum SecretSlotName { ApiKey, DashboardToken }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "camelCase")]
pub enum SecretStorage { Keychain, Env, None }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretSlot { pub present: bool, pub storage: SecretStorage }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SecretStatus { pub api_key: SecretSlot, pub dashboard_token: SecretSlot }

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
```

Registration (`lib.rs`): `tauri::generate_handler![app_info, settings_get, settings_save, secret_status, secret_set, secret_clear, connection_test, chat_send, chat_stop, sessions_list, session_messages, skills_list, memory_read, cron_list, cron_outputs, hermes_file_read, proposals_import, proposals_list, proposal_doc_get, proposal_preview, proposal_approve, proposal_reject, apply_undo, audit_list]` (24 commands, the same list as in `build.rs` §6.2).

### 3.5 Data-source fallback rules (Rust side)
- **`sessions_list` / `session_messages`.** Use the API server first. If that fails with `E_UNREACHABLE` or `E_HTTP` 404 and `dashboardBaseUrl` is set, use the dashboard. There is no disk fallback for sessions: the `state.db` column layout is not documented in T1 §3, so SQLite reads are out of scope. The result records `dataSource`. Payloads are normalized by trying the keys `id|session_id`, `title|name`, `updated_at|updatedAt|last_active` and keeping `raw` (T1 §5 Q4). Whether CLI-created sessions are listed is UNVERIFIED (T1 §5 Q3), so the UI shows the warning "phiên từ CLI có thể không hiển thị".
- **`cron_list`.** Use API `/api/jobs` first, then dashboard `/api/cron/jobs`, then disk `HERMES_HOME/cron/jobs.json` (T1 §3). `cron_outputs` always reads from disk, `cron/output/{job_id}/*.md`, newest first, at most 50 entries.
- **`skills_list`.** Always scan disk for `HERMES_HOME/skills/*/*/SKILL.md` (T1 §3; the format is Markdown with YAML frontmatter `name`, `description`, `version`). The frontmatter is parsed with a minimal top-level `key: value` reader; folded or multi-line values are kept as raw text. The list is merged with the API `/v1/skills` names when reachable; that payload shape is UNVERIFIED. Entries under `skills/.hub` and `pending/skills` are listed read-only (T1 §3).
- **`memory_read`.** Read `memories/MEMORY.md` (limit 2,200 chars) and `memories/USER.md` (limit 1,375 chars) from disk, splitting entries on `§` (T1 §3). If `profile` is set, the base is `HERMES_HOME/profiles/{profile}` (T1 §3).

## 4 Screens

Navigation is a left sidebar with eight screens and a top status banner. UI strings are Vietnamese and live in `src/i18n/vi.ts` with English keys (brief.md). The theme is light/dark/system through CSS variables and `prefers-color-scheme`. The UI maps each `CommandError.code` to a Vietnamese message using `errors.{code}` in `vi.ts`.

Global connection status comes from the last `connection_test`, rerun every 30 s while the window is focused:
- `online`: health and auth OK
- `authError`: E_AUTH
- `offline`: E_UNREACHABLE / E_TIMEOUT
- `unconfigured`: no API key and no env value

When the status is `offline`, a banner says "Không kết nối được tới Hermes tại {url}. Kiểm tra `hermes gateway` đã chạy với API_SERVER_ENABLED=true." (the start command is from T1 §2.1). Disk-backed screens (Skills, Memory, Cron disk fallback, Inbox, Audit) keep working offline.

| Screen | Content / actions | Empty | Loading | Error | Offline |
|---|---|---|---|---|---|
| **Settings** (Cài đặt) | API base URL, "Cho phép máy từ xa" toggle (warns that https is required), API key field (write-only, shows "Đã lưu trong Keychain" / "Lấy từ biến môi trường" / "Chưa có"), dashboard URL + auth kind (labelled "UNVERIFIED"), HERMES_HOME + profile, allowed roots list (add/remove; remove only edits the setting), model, timeouts, theme, endpoint overrides (collapsed "Nâng cao"). "Kiểm tra kết nối" runs `connection_test` and shows each probe with latency. | first run: wizard text with defaults prefilled | spinner on the test button | field-level validation (`E_URL_NOT_ALLOWED`, `E_CONFIG`), `E_KEYCHAIN` with hint to use env var | test shows red probe rows; save still allowed |
| **Chat** (Trò chuyện) | session picker (from `sessions_list`, plus "Phiên mới"), message list, input box, Send, Stop (visible while `connecting`/`streaming`), tool-progress chips (raw text) | "Bắt đầu cuộc trò chuyện với Hermes" | `connecting` typing indicator; streamed text appended per `chat:delta` | inline error bubble with Vietnamese message by code; `E_SESSION_OWNED` text: "Phiên này thuộc CLI/TUI, hãy tạo phiên mới" (T1 §2.1); Retry button | Send disabled, banner, input kept |
| **Sessions** (Phiên) | searchable list (`query`), detail pane with messages (`session_messages`), "Mở trong Chat" | "Chưa có phiên nào" | skeleton rows | error panel + Retry | banner; shows last loaded list marked "dữ liệu cũ" (kept in memory only) |
| **Skills** (Kỹ năng) | tree by category, detail shows frontmatter + body (`hermes_file_read`), badges: read-only (hub/pending), enabled state if API known | "Không tìm thấy skill trong {hermesHome}/skills" + link to Settings | skeleton | `E_NOT_FOUND` (HERMES_HOME missing), `E_PATH_DENIED` | works (disk) |
| **Memory** (Bộ nhớ) | MEMORY.md and USER.md tabs, entries split on `§`, char gauge `charCount/charLimit` | "Chưa có bộ nhớ" when files are missing | skeleton | error panel | works (disk) |
| **Cron** | job table (name, schedule, enabled, last/next run, source badge), output list per job, viewer | "Chưa có cron job" | skeleton | error panel | falls back to disk `cron/jobs.json` with badge "từ đĩa" |
| **Proposal Inbox** (Hộp đề xuất) | Import button, document list (counts), block list with status chips, block detail: fields, issues, diff (`proposal_preview`), Approve / Reject (reason) / Undo (for applied). Curator blocks show "Chỉ tham khảo"; Approve becomes "Ghi nhận" (acknowledge). Approve confirm dialog shows target path, backup name, match count. | "Chưa có đề xuất. Nhập file Markdown từ learning-reviewer hoặc skill-curator." | parse/preview spinner | parse issues list with line numbers; deny reasons (`E_READ_ONLY_TARGET`, `E_PATH_DENIED`, `E_OLD_NOT_FOUND`, `E_OLD_NOT_UNIQUE`, `E_STALE`) shown above the disabled Approve button | works (disk); if the API is online, a warning before approving memory/skill writes: "Hermes đang chạy; ghi đồng thời chưa được xác nhận là an toàn" (T1 §3 notes, §5 Q6) |
| **Audit log** (Nhật ký) | paged table (ts, action, block, target, result), detail with hashes and backup path, Undo shortcut for `apply` rows | "Chưa có thao tác nào" | skeleton | `E_AUDIT` (file unreadable) | works |

## 5 Proposal parsing + apply

### 5.1 Document detection and scope
- **Format detection.** The H1 decides the format: `# Learning review —` means learningReviewer (learning-reviewer.md:45) and `# Skill library audit —` means skillCurator (skill-curator.md:41). Without a matching H1, the presence of `## Proposals` or `## Actions (ranked)` decides. If neither is present, the whole document fails with `E_PARSE` "unknown proposal format".
- **Scope.** Only `### ` blocks inside the `## Proposals` section (learning) or the `## Actions (ranked)` section (curator) are parsed. A section ends at the next line starting with `## `. Lines inside fenced code blocks (a line starting with three backticks toggles fence state) are never treated as headings or fields. Files are decoded as UTF-8 (a BOM is stripped, and invalid UTF-8 gives `E_PARSE`). CRLF is normalized to LF for parsing only.

### 5.2 Grammar (EBNF; `SEP` accepts the em dash used by both templates, with en dash and `--` tolerated plus a warning)

```ebnf
document        = { line } ;                              (* only the scoped section is interpreted *)
SEP             = " " , ( "—" | "–" | "--" ) , " " ;       (* U+2014 canonical; U+2013 / "--" => W_SEP *)
p_heading       = "### P" , digits , SEP , target , SEP , p_kind ;      (* split on FIRST and LAST SEP *)
p_kind          = "patch" | "reference" | "new skill" | "memory" ;      (* exact, case-insensitive *)
target          = text_without_newline ;                  (* one surrounding pair of backticks stripped *)
a_heading       = "### A" , digits , SEP , a_kind , [ qualifier ] ;
a_kind          = "fix description" | "fix agent" | "merge" | "split" ; (* longest case-insensitive PREFIX match *)
qualifier       = text_without_newline ;                  (* remainder after the kind, trimmed *)
block           = ( p_heading | a_heading ) , NL , { field | continuation | blank } ;
                                                          (* ends at next "### " or "## " line or EOF *)
field           = "- " , label , [ " (" , label_note , ")" ] , ":" , [ " " , inline_value ] , NL ;
label           = 1*60 chars except ":" ;                 (* compared case-insensitively *)
continuation    = 2*" " , text , NL ;                     (* nested bullets, "  >" quotes; appended to previous field, indent removed *)
old_value       = "new section after " , heading_text     (* -> OldSpec.sectionAfter, heading backticks/quotes stripped *)
                | "new entry"                             (* -> OldSpec.newEntry  (memory kind)          *)
                | "new file" | "none"                     (* -> OldSpec.newFile   (reference / new skill) *)
                | quoted_or_bare_inline                   (* -> OldSpec.exact                              *)
                | "" , NL , fenced_block ;                (* -> OldSpec.exact, fence content verbatim     *)
quoted_or_bare_inline = ( "`" , text , "`" ) | ( '"' , text , '"' ) | ( "“" , text , "”" ) | text ;
                                                          (* exactly one surrounding pair stripped *)
new_value       = quoted_or_bare_inline | "" , NL , fenced_block ;
fenced_block    = 2*" "? , "```" , [ lang ] , NL , { any_line } , "```" ;  (* indent of the opening fence removed from each line *)
```

Field rules:
- **Learning-reviewer blocks.** Required labels: `Signal`, `Evidence`, `Old`, `New`, each exactly once (learning-reviewer.md:50-53). `Old`/`New` values that span several lines must use a fenced block. A bare multi-line continuation under `Old`/`New` gives `E_OLD_MULTILINE`, because there is no unambiguous exact text.
- **Curator blocks.** Required labels: `Members`, `Why`, `Proposed result` (skill-curator.md:48-50). `Knowledge at risk` is expected (skill-curator.md:51); if it is missing, the block gets warning `W_MISSING_FIELD`. Extra labels such as `Description mới` are kept in `fields` with warning `W_EXTRA_FIELD`. The trailing parenthetical of a label goes to `labelNote`, so `Proposed result (EN, ~560 ký tự)` matches `Proposed result`.
- **Placeholders.** A target, kind or field value that contains a template placeholder, i.e. a `<` followed by a lowercase letter and a closing `>` on the same line, gives `E_PLACEHOLDER`. This is how the agent templates are rejected if someone imports the agent file itself.

### 5.3 Reporting unparseable blocks

| Code | Severity | Meaning | Effect |
|---|---|---|---|
| `E_HEADING` | error | `### ` line in scope that matches neither heading | block created with `status=invalid`, `kind=null` |
| `E_KIND` | error | unknown kind | invalid |
| `E_PLACEHOLDER` | error | template placeholder present | invalid |
| `E_MISSING_FIELD` / `E_DUP_FIELD` | error | required field absent or repeated | invalid |
| `E_OLD_MULTILINE` | error | multi-line Old/New without fence | invalid |
| `E_DUP_ID` | error | same `P`/`A` number twice in one document | second block invalid |
| `W_SEP`, `W_EXTRA_FIELD`, `W_MISSING_FIELD`, `W_STRAY_TEXT` | warning | tolerated deviation | block stays usable |

Every issue carries a 1-based `line` in the source file. Invalid blocks show in the inbox with their raw text and issues, and Approve stays disabled. The import never fails because of one bad block: only an unknown format or unreadable file fails the whole import. Every import appends one `import` audit entry that records the issue counts.

### 5.4 What each kind does on Approve

| Format | Kind | Old | Apply action |
|---|---|---|---|
| learning | patch | exact | `replace`: Old must occur **exactly once** in the target |
| learning | patch | sectionAfter | `insertAfterSection`: the heading line must occur exactly once; New is inserted before the next heading of the same or higher level, or at EOF, preceded by one blank line |
| learning | reference / new skill | newFile | `createFile`: the target must not exist (`E_TARGET_EXISTS`); parent directories are created only inside an allowed root |
| learning | reference / new skill | exact / sectionAfter | handled as patch on an existing file |
| learning | memory | exact | `replace` in `memories/MEMORY.md` or `USER.md`; result must stay ≤ char limit (2,200 / 1,375, T1 §3) else `E_LIMIT` |
| learning | memory | newEntry | `appendEntry`: appends `\n§\n` + New; char-limit check as above. The `§` separator format is from T1 §3; the exact on-disk spacing is UNVERIFIED, so the app copies the separator style already present in the file when there is one |
| curator | any (merge / fix description / split / fix agent) | n/a | advisory only: Approve means **acknowledge** (`status=acknowledged`, audit `acknowledge`, **no file write**). Reason: skill-curator.md:23 says "the user applies it" and the actions are plans, not exact patches. |

Target resolution for learning blocks:
1. Strip backticks.
2. `~` expands to the home dir.
3. An absolute path is used as is.
4. A relative path is joined to each `allowedRoots` entry (plus `hermesHome` for the memory kind, where a bare `MEMORY.md` or `USER.md` means `memories/MEMORY.md` or `memories/USER.md`).
5. Exactly one existing candidate is required (for `newFile`: exactly one root whose parent dir exists). Zero candidates gives `E_NOT_FOUND`; more than one gives `E_PATH_DENIED` "ambiguous target, use an absolute path".

### 5.5 Match rule (exact-once)
- Matching is byte-exact on UTF-8 text. The only normalization: if the target file uses CRLF on every line, the `\n` in Old and New is converted to `\r\n` before matching and writing. A mixed-ending file is matched as is.
- `matchCount = 0` gives `E_OLD_NOT_FOUND`. If the text would match after whitespace trimming, the detail says "khác khoảng trắng/xuống dòng".
- `matchCount > 1` gives `E_OLD_NOT_UNIQUE` with the line numbers of every match.
- Approve is allowed only when `matchCount == 1` (or the action is `createFile`/`appendEntry`) **and** the path guard passes. This is enforced again inside `proposal_approve` and does not rely on the preview.

### 5.6 Path refusals (also §6.4)
- Any target whose canonical path contains the component pair `skills` followed by `synced` (case-insensitive) is refused with `E_READ_ONLY_TARGET` and the message "skill đồng bộ là bản cache chỉ đọc; hãy lưu qua thẻ đề xuất skill" (learning-reviewer.md:32; WORK-LANES.md:31).
- Any target outside every configured `allowedRoots` entry is refused with `E_PATH_DENIED`.
- Writable extension is `.md` only. `.env`, `auth.json`, `config.yaml` and `*.db` are never writable.

### 5.7 Apply safety
1. **Dry run.** `proposal_preview` computes the new content in memory and returns a unified diff with 3 lines of context (crate `similar`) plus `hashBefore`. It writes nothing.
2. **Stale check.** Approve re-reads the target. If its SHA-256 differs from `expectedHashBefore`, the result is `E_STALE` and the UI re-previews. `null` is allowed only for `createFile`.
3. **Backup.** The target is copied to `FILE.bak.YYYYMMDD-HHMMSS` (local time, `chrono` format `%Y%m%d-%H%M%S`) in the same directory, opened with `create_new`. If that name exists, `-1`, `-2`, … are appended. Backups are never overwritten. There is no backup for `createFile`.
4. **Atomic write.** `tempfile::NamedTempFile::new_in(target_dir)` → write → `sync_all` → `persist(target)` (rename, replacing on Windows) → re-read and hash (`hashAfter`). If anything fails before the rename, the target is untouched. The temp file is removed by its drop guard; that is the temp file's own cleanup, not a delete of user data.
5. **Audit.** `apply_intent` is appended before the backup. Afterwards comes `apply` (ok) or `apply_failed` (with `errorCode`). Each line has `id` (uuid v4), `ts`, `actor` (`{OS user}@hermes-companion`, from `USERNAME`/`USER`), `action`, `blockRef`, `sourcePath`, `sourceSha256`, `targetPath`, `hashBefore`, `hashAfter`, `backupPath`, `result`, `errorCode`, `message`. Writes use `OpenOptions::append` plus `sync_data`. If the audit append fails, the apply is aborted before any write (`E_AUDIT`), because the intent line is written first.
6. **Reject.** Sets the inbox status to `rejected` and appends a `reject` audit entry with `reason`. The target is not opened.
7. **Undo** (`apply_undo(auditId)`), allowed only for `apply` entries:
   - Requires the current target hash to equal the recorded `hashAfter`; otherwise `E_STALE`.
   - For `replace`, `insert` and `append` applies, the current file is backed up again (new `.bak.` name), then the recorded backup is restored atomically.
   - For `createFile`, the file is renamed to `FILE.undone.YYYYMMDD-HHMMSS` instead of being deleted.
   - Writes an `undo` audit entry and sets the block status to `undone`.
8. **No deletes ever.** No code path calls `remove_file` or `remove_dir*` on user data. T4 must add a test that greps `src-tauri/src` for `remove_file|remove_dir` and allows only the tempfile drop guard.

### 5.8 Grammar tested against real blocks (C2)

There is no real learning-reviewer output in ROOT yet (Grep `^### P[0-9]+ — ` finds only the template at learning-reviewer.md:49). The real curator sample and both templates are therefore the fixtures. T4 copies them byte-for-byte into `app/src-tauri/tests/fixtures/` as `T1-skill-audit.md`, `learning-reviewer.agent.md` and `skill-curator.agent.md`. The test helper also compares each fixture against the ROOT original when that exists, and skips the comparison when it does not. The expected results below were checked on 2026-12-16 by a read-only Python prototype of this grammar (see Verification).

| Test (`tests/parser_real_samples.rs`) | Quoted source block (file:line) | Expected |
|---|---|---|
| `curator_a1_merge_with_qualifier` | `### A1 — merge (dịch / viết câu tiếng Nhật cho công việc)` (`.harness/work/curator-run/outputs/T1-skill-audit.md:145`); `- Members: ...` (:146); `- Why:` with nested bullets (:147-150); `- Proposed result: ...` (:151-160); `- Description mới (EN, 590 ký tự):` + `  > ...` quote (:161-162); `- Knowledge at risk: ...` (:163) | kind `merge`, qualifier `(dịch / viết câu tiếng Nhật cho công việc)`, fields in order `Members, Why, Proposed result, Description mới, Knowledge at risk`; `Why` value contains 3 nested lines; `W_EXTRA_FIELD` at line 161; 0 errors; `applicable=false` |
| `curator_a4_fix_description_label_note` | `### A4 — fix description (\`rpa-bd-dd-jp\`)` (T1-skill-audit.md:190); `- Proposed result (EN, ~560 ký tự):` (:193) followed by `  > Create RPA 基本設計書 (BD) ...` (:194) | kind `fixDescription`, qualifier ``(`rpa-bd-dd-jp`)``, field `Proposed result` with `labelNote="EN, ~560 ký tự"`, value begins with `> Create RPA`; 0 errors |
| `curator_a7_kind_prefix_longest_match` | `### A7 — fix description + đối chiếu bản sync \`SO\` (...)` (T1-skill-audit.md:211); `- Proposed result:` with three nested bullets (:218-221) | kind `fixDescription` (not `fixAgent`), qualifier starts with `+ đối chiếu`; 0 errors |
| `curator_a9_fix_agent` | `### A9 — fix agent (agent OMC trong \`AG\`: chỉ ghi nhận)` (T1-skill-audit.md:230), fields :231-234 | kind `fixAgent`; 4 fields; 0 errors |
| `curator_whole_document` | whole file, `## Actions (ranked)` at :143 to `## No action` at :236 | exactly 9 blocks A1..A9 at lines 145,165,182,190,197,204,211,224,230; 0 errors; 3 `W_EXTRA_FIELD` (A1:161, A2:178, A3:186); `## Inventory` table rows are not parsed |
| `learning_template_rejected` | `### P1 — <target file> — <patch \| reference \| new skill \| memory>` + `- Signal:` / `- Evidence:` / `- Old:` / `- New:` (agents/learning-reviewer.md:49-53), parsed with the fence content extracted as a document | 1 block, `status=invalid`, issues `E_PLACEHOLDER` (target) and `E_KIND` |
| `curator_template_rejected` | `### A1 — <merge \| fix description \| split \| fix agent>` (agents/skill-curator.md:47-51) extracted the same way | invalid, `E_KIND` (kind text starts with a placeholder), `E_PLACEHOLDER` |
| `agent_file_import_finds_nothing` | importing `agents/learning-reviewer.md` itself | `## Proposals` at :48 is inside a fence (:44-57), so 0 blocks and document error `E_PARSE` "unknown proposal format" |
| `learning_synthetic_patch` (synthetic; no real P sample exists) | fixture `learning-review-sample.md` written by T4 in the template shape, with `Old:` quoting the real sentence `- "Nothing to propose" is valid when the run went smoothly with no correction and no new technique. Do not invent a lesson to fill the report.` (learning-reviewer.md:33) against a temp copy of that file | kind `patch`, `OldSpec.exact`, `matchCount=1`, applicable |
| `learning_new_section_after` | synthetic: `- Old: new section after \`## Common mistakes\`` | `OldSpec.sectionAfter{heading:"## Common mistakes"}`; inserted at EOF of that section |
| `learning_multiline_old_requires_fence` | synthetic | `E_OLD_MULTILINE` |

## 6 Security

### 6.1 CSP (`tauri.conf.json` → `app.security`)
```json
{
  "csp": "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  "devCsp": "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src ipc: http://ipc.localhost ws://localhost:1420 http://localhost:1420",
  "freezePrototype": true
}
```
- `connect-src` is IPC only, so the webview cannot reach Hermes or any other host. Proposal and Markdown text is rendered as **plain text / preformatted**: no `dangerouslySetInnerHTML` and no Markdown-to-HTML renderer, because proposals and skills are untrusted content.
- `style-src 'unsafe-inline'` is kept only for React inline style attributes; T5 should prefer CSS classes.

### 6.2 Capabilities and permissions (minimal)
`src-tauri/capabilities/default.json`:
```json
{
  "identifier": "default",
  "description": "Main window: own commands + event listen only",
  "windows": ["main"],
  "permissions": [
    "core:event:allow-listen",
    "core:event:allow-unlisten",
    "allow-app-info", "allow-settings-get", "allow-settings-save", "allow-secret-status", "allow-secret-set",
    "allow-secret-clear", "allow-connection-test", "allow-chat-send", "allow-chat-stop", "allow-sessions-list",
    "allow-session-messages", "allow-skills-list", "allow-memory-read", "allow-cron-list", "allow-cron-outputs",
    "allow-hermes-file-read", "allow-proposals-import", "allow-proposals-list", "allow-proposal-doc-get",
    "allow-proposal-preview", "allow-proposal-approve", "allow-proposal-reject", "allow-apply-undo", "allow-audit-list"
  ]
}
```
- `build.rs` uses `tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&[...the 24 command names...])))`. This auto-generates `allow-*` permissions, so app commands are denied unless listed.
- **Not granted:** `core:default` beyond event listen, `fs:*`, `http:*`, `shell:*`, `dialog:*` (the dialog is used from Rust only), `opener:*`, `store:*`.
- `tauri-plugin-dialog` is registered on the builder (`.plugin(tauri_plugin_dialog::init())`), but the webview gets none of its permissions.
- T4 checks the exact permission identifiers against the generated `gen/schemas` after the first build; see risk R6.

### 6.3 Token handling
- The API key and dashboard token are written only through `secret_set` into the OS keychain (`keyring` crate; Windows Credential Manager, macOS Keychain, Secret Service). Read-only fallback: env vars `HERMES_COMPANION_API_KEY` / `HERMES_COMPANION_DASHBOARD_TOKEN`.
- No secret ever goes into `settings.json`, the inbox, the audit log, logs or `CommandError.message`. A `redact()` helper replaces the key with `***` in any error text.
- No command returns a secret. The UI field is write-only and is cleared after save.
- Headers are built with `HeaderValue::set_sensitive(true)`. The key is sent only to the configured `apiBaseUrl` origin. `reqwest` uses `redirect::Policy::none()`, so a 3xx can never forward the Bearer token. A 3xx gives `E_HTTP` with the message "redirect refused".
- Hermes' own key is `API_SERVER_KEY` in `HERMES_HOME/.env` (T1 §2.1, §3). The app never reads `.env` or `auth.json`; the user pastes the key.

### 6.4 Path traversal defence (`fs_guard.rs`)
`guard_read(candidate, roots)` and `guard_write(candidate, roots)` apply the same checks in order:
1. Reject an empty path or one containing NUL. Reject device/verbatim prefixes typed by the user (`\\?\`, `\\.\`). Reject any `:` after the drive letter (NTFS alternate data streams).
2. Reject any `..` component **before** canonicalization. Do not try to resolve it away.
3. Canonicalize the path; for a create, canonicalize the existing parent and append the file name. Reject if the final component is a symlink or junction (`symlink_metadata`).
4. Accept only if the canonical path starts with a canonical root, compared component by component. Windows paths compare case-insensitively after canonicalization. UNC roots such as `\\wsl$\...` are allowed when the user configured them (T1 §4 marks `\\wsl$` access UNVERIFIED).
5. **Write only:** reject `skills` + `synced` component pairs (`E_READ_ONLY_TARGET`). Reject extensions other than `.md`. Reject the names `.env`, `auth.json`, `config.yaml`, and `*.db`, `*.db-wal`, `*.db-shm`. Reject files larger than 2 MiB.

Read roots are `hermesHome` plus `allowedRoots`. Write roots are `allowedRoots` only, which by default contains just `hermesHome`; the user must add e.g. `C:\Users\…\.claude\skills` explicitly. Settings validation rejects an `allowedRoots` entry that is a drive root or the user's home directory itself, because that would be too broad.

### 6.5 SSRF stance
- Only two origins are ever contacted: `apiBaseUrl` and (optionally) `dashboardBaseUrl`.
- Validation (`settings_save` and every request):
  - scheme must be `http` or `https`
  - no userinfo
  - no path beyond `/`, no query or fragment
  - host must be `127.0.0.1`, `::1` or `localhost` unless `allowRemote=true`, and remote hosts require `https`
- WSL2 NAT-mode users can keep loopback through localhost forwarding or mirrored mode (T1 §4).
- Endpoint paths must start with `/`, must not contain `://`, `..`, `\`, `?` or `#`, and are joined to the origin with `url::Url::join`. The resulting origin must equal the configured origin.
- `{id}` is percent-encoded as one path segment.
- No URL ever comes from proposal content or Hermes responses.

### 6.6 Other
- Imported files are capped at 2 MiB. The parser is a linear single pass with no regex backtracking on untrusted input (use anchored, simple patterns).
- Proposal text is data. The app never executes commands found in proposals.
- Chat responses are rendered as text.

## 7 Directory layout + dependencies

### 7.1 Layout of `app/`
```
app/
  package.json  package-lock.json  index.html  vite.config.ts  tsconfig.json  tsconfig.node.json
  README.md  .gitignore                    (T6 / T3)
  mock/hermes-mock.mjs                     Node mock Hermes API server, no deps (T3; see 8.2)
  mock/fixtures/{models,sessions,jobs,skills}.json
  src/                                     (T5)
    main.tsx  App.tsx
    api/types.ts  api/commands.ts  api/events.ts
    state/connection.ts  state/chat.ts  state/inbox.ts  state/settings.ts   (pure reducers)
    screens/SettingsScreen.tsx  ChatScreen.tsx  SessionsScreen.tsx  SkillsScreen.tsx
            MemoryScreen.tsx  CronScreen.tsx  InboxScreen.tsx  AuditScreen.tsx
    components/Sidebar.tsx  StatusBanner.tsx  EmptyState.tsx  ErrorPanel.tsx  DiffView.tsx  ThemeToggle.tsx
    i18n/vi.ts   styles/theme.css  styles/app.css
    test/setup.ts
    __tests__/chatReducer.test.ts  inboxReducer.test.ts  connectionReducer.test.ts
              chatScreen.test.tsx  inboxScreen.test.tsx  commandsContract.test.ts
  src-tauri/                               (T4)
    Cargo.toml  Cargo.lock  build.rs  tauri.conf.json  capabilities/default.json  icons/
    src/main.rs  lib.rs  error.rs  model.rs  state.rs  settings.rs  secrets.rs  fs_guard.rs  audit.rs
    src/commands/{mod,app,settings,secrets,chat,sessions,library,cron,proposals,audit}.rs
    src/hermes/{mod,client,sse,endpoints,normalize}.rs
    src/library/{mod,skills,memory,cron}.rs
    src/proposals/{mod,parser,resolve,apply,diff,inbox}.rs
    tests/fixtures/T1-skill-audit.md  learning-reviewer.agent.md  skill-curator.agent.md
                   learning-review-sample.md  sse/basic.txt  sse/keepalive.txt
    tests/common/mod.rs  tests/parser_real_samples.rs  tests/apply.rs  tests/path_guard.rs
    tests/chat_stream.rs  tests/audit.rs  tests/no_delete.rs
```

`tauri.conf.json` key values:
- `productName: "Hermes Companion"`, `version: "0.1.0"`, `identifier: "local.hermes-companion.app"`
- `build.devUrl: "http://localhost:1420"`, `build.frontendDist: "../dist"`, `beforeDevCommand: "npm run dev"`, `beforeBuildCommand: "npm run build"`
- one window `main` (1200×800, title "Hermes Companion")
- `bundle.active: false`, because packaging is out of scope (brief.md)

`package.json` scripts:
- `"dev": "vite"`
- `"build": "tsc --noEmit -p tsconfig.json && vite build"`
- `"test": "vitest run"`
- `"tauri": "tauri"`
- `"mock": "node mock/hermes-mock.mjs"`
- `"check:rust": "cargo check --manifest-path src-tauri/Cargo.toml"`
- `"test:rust": "cargo test --manifest-path src-tauri/Cargo.toml"`

Vite: `server.port 1420`, `strictPort true`, `clearScreen false`, `test.environment "jsdom"`, `test.setupFiles ["src/test/setup.ts"]`.

### 7.2 Pinned versions (obtained by command on 2026-12-16; see Verification for raw output)

**npm**: pin exact versions with no `^` in `package.json`, and commit `package-lock.json`.

| Package | Version | Section | Note |
|---|---|---|---|
| react | 19.3.1 | dependencies | |
| react-dom | 19.3.1 | dependencies | |
| @tauri-apps/api | 2.13.0 | dependencies | includes `@tauri-apps/api/mocks` (`mockIPC`) for tests |
| @tauri-apps/cli | 2.13.1 | devDependencies | npm `latest` tag = 2.13.1; `next` = 3.0.0-alpha.7 (do not use) |
| vite | 8.4.4 | devDependencies | engines node `^20.19.0 \|\| >=22.12.0` (node 24 OK) |
| @vitejs/plugin-react | 6.3.1 | devDependencies | peer vite `^8.0.0` |
| typescript | 7.0.2 | devDependencies | npm `latest`; fallback 5.9.3, see R7 |
| @types/react | 19.3.4 | devDependencies | |
| @types/react-dom | 19.3.0 | devDependencies | |
| @types/node | 24.19.5 | devDependencies | vitest peer `>=24.0.0` |
| vitest | 5.1.2 | devDependencies | peer vite `^6.4.0 \|\| ^7.0.0 \|\| ^8.0.0` |
| jsdom | 31.3.0 | devDependencies | |
| @testing-library/react | 16.3.3 | devDependencies | peer `@testing-library/dom ^10.0.0` |
| @testing-library/dom | 10.4.2 | devDependencies | |
| @testing-library/jest-dom | 8.0.0 | devDependencies | |

Not used: `@tauri-apps/plugin-dialog`, `@tauri-apps/plugin-store` (Rust-side only / own JSON), `diff` (diff computed in Rust), `zustand` (plain reducers).

**Cargo** (`src-tauri/Cargo.toml`): use `=` pins and commit `Cargo.lock`. Set `rust-version = "1.94"`, because tauri-plugin-dialog 2.9.0 requires 1.94 and the machine has 1.100.

```toml
[lib]
name = "hermes_companion_lib"
crate-type = ["staticlib", "cdylib", "rlib"]

[build-dependencies]
tauri-build = { version = "=2.8.1", features = [] }

[dependencies]
tauri = { version = "=2.13.1", features = [] }
tauri-plugin-dialog = "=2.9.0"
serde = { version = "=1.0.230", features = ["derive"] }
serde_json = "=1.0.157"
reqwest = { version = "=0.13.5", features = ["json", "stream"] }   # default features incl. rustls (aws-lc-rs); see R8
tokio = { version = "=1.54.2", features = ["rt-multi-thread", "macros", "sync", "time", "fs"] }
futures-util = "=0.3.34"
keyring = "=4.2.0"                       # default feature v1 = windows-native + apple + secret-service stores
sha2 = "=0.11.3"
hex = "=0.4.3"
chrono = { version = "=0.4.46", default-features = false, features = ["clock", "std"] }
similar = "=3.3.0"
tempfile = "=3.27.0"
thiserror = "=2.0.21"
uuid = { version = "=1.29.3", features = ["v4"] }
dirs = "=7.0.0"
url = "=2.5.9"

[dev-dependencies]
axum = "=0.8.9"
tokio-stream = "=0.1.19"
tempfile = "=3.27.0"
```
Note: `cargo search` returns 3.0.0-alpha for `tauri`, `tauri-build` and `tauri-plugin-dialog`. The Tauri 2 line was resolved with `cargo info NAME@2`: tauri 2.13.1, tauri-build 2.8.1, tauri-plugin-dialog 2.9.0. Do not take the alpha versions.

## 8 Test plan mapped to AC1-AC6

### 8.1 Rust unit and integration tests (`cargo test --manifest-path app/src-tauri/Cargo.toml`)
- **`tests/parser_real_samples.rs`**: the 11 tests in §5.8.
- **`src/proposals/parser.rs` unit tests**:
  - `sep_en_dash_warns`
  - `dup_id_invalid`
  - `missing_field_invalid`
  - `fenced_old_verbatim`
  - `backtick_strip_one_pair`
  - `crlf_input_line_numbers`
  - `fence_content_ignored`
  - `label_note_split`
- **`tests/path_guard.rs`**:
  - `rejects_dotdot`
  - `rejects_outside_roots`
  - `rejects_skills_synced_any_case` (e.g. `…\Skills\Synced\x\SKILL.md`)
  - `rejects_symlink_or_junction_escape` (creates a junction/symlink in a temp dir; skipped with a message if the OS denies creating it)
  - `rejects_ads_and_verbatim_prefix`
  - `rejects_non_md_and_secret_names`
  - `accepts_md_inside_root`
  - `rejects_root_too_broad`
- **`tests/apply.rs`**, in temp dirs with an injected clock:
  - `approve_creates_backup_then_applies`: the backup name matches `\.bak\.\d{8}-\d{6}$`, the backup bytes equal the original, the target equals the expected content, and hashBefore/hashAfter match.
  - `backup_name_collision_suffix`
  - `reject_changes_nothing`: target bytes and mtime are unchanged and no `.bak` file exists.
  - `old_must_match_once`: 0 matches gives `E_OLD_NOT_FOUND`; 2 matches gives `E_OLD_NOT_UNIQUE`, and the file is unchanged in both cases.
  - `refuses_synced_target`
  - `refuses_outside_roots`
  - `stale_hash_refused`
  - `insert_after_section`
  - `memory_append_and_limit`: `E_LIMIT` at 2,201 chars.
  - `create_file_refuses_existing`
  - `curator_block_acknowledge_writes_nothing`
  - `undo_restores_backup`
  - `undo_created_file_renames_not_deletes`
  - `crlf_target_matching`
  - `atomic_write_failure_leaves_target`: simulated by making the target dir read-only where supported.
- **`tests/audit.rs`**:
  - `every_action_appends_audit`: import, preview (no entry), approve (intent + apply), reject and undo produce the expected sequence of JSONL lines, each of which parses as `AuditEntry`.
  - `audit_never_contains_secret`
  - `audit_failure_aborts_apply`
- **`tests/no_delete.rs`**: `no_remove_calls_in_src` scans `src/` for `remove_file` or `remove_dir` and fails on any match.
- **`tests/chat_stream.rs`** runs against an **in-process axum mock** on `127.0.0.1:0`:
  - `streams_deltas_from_mock_server`: three chunks and `[DONE]` yield the ordered deltas "Xin", " chào", "!" and done.
  - `skips_keepalive_comments`: `: keepalive` lines are ignored (T1 §2.1).
  - `tool_progress_event_passthrough`
  - `stream_end_without_done_marker`
  - `reports_unreachable_when_no_server`: bind and drop a port, then connect and get `E_UNREACHABLE`.
  - `maps_401_to_e_auth`
  - `maps_409_to_e_session_owned`
  - `maps_429_to_e_busy`
  - `sends_bearer_and_session_header`: the mock asserts `Authorization: Bearer test-key` and `X-Hermes-Session-Id`.
  - `refuses_redirect`
  - `stop_aborts_stream`
  - `rejects_non_loopback_without_allow_remote`
  
  The chat client is tested through `hermes::client::stream_chat(cfg, key, req, sink)`, where `sink` is a trait object. The tests use a collecting sink, so no Tauri runtime is needed.

### 8.2 Mock Hermes server (`app/mock/hermes-mock.mjs`, Node 24, `node:http`, no deps)
- Listens on `MOCK_PORT` (default 8642) on 127.0.0.1 and requires `Authorization: Bearer ${MOCK_KEY:-test-key}` except on `/health`.
- Serves `/health`, `/v1/models`, `/api/sessions`, `/api/sessions/:id/messages`, `/api/jobs` and `/v1/skills` from `mock/fixtures/*.json`.
- `POST /v1/chat/completions` with `stream:true` sends SSE: a `: keepalive` comment, an `event: hermes.tool.progress` line, three `chat.completion.chunk` data lines 150 ms apart, then `data: [DONE]`.
- `MOCK_MODE` env selects behaviour: `ok`, `401`, `409`, `429`, `slow` (5 s between chunks, for testing Stop), `drop` (closes the socket mid-stream).
- Used for manual QA (`npm run mock`, then point Settings at `http://127.0.0.1:8642`). The shape mirrors T1 §2.1. Real payload shapes beyond chunk/SSE are UNVERIFIED, so the fixtures are minimal.

### 8.3 Frontend tests (`npm test`, vitest + jsdom + Testing Library, IPC via `mockIPC` from `@tauri-apps/api/mocks`)
- **`chatReducer.test.ts`**:
  - `appends_deltas_in_seq_order`
  - `ignores_events_for_other_stream`
  - `done_sets_idle`
  - `error_sets_error_with_code`
  - `stop_sets_stopped`
- **`inboxReducer.test.ts`**:
  - `import_adds_document`
  - `approve_updates_status_applied`
  - `reject_updates_status_rejected`
  - `invalid_block_cannot_approve`
  - `curator_block_approve_label_is_acknowledge`
- **`connectionReducer.test.ts`**: `unreachable_maps_offline`, `auth_maps_authError`.
- **`chatScreen.test.tsx`**: `shows_unreachable_error`. `mockIPC` makes `chat_send` reject with `{code:"E_UNREACHABLE"}`, and the test asserts the text "Không kết nối được tới Hermes" is visible and Send is re-enabled. A second test, `renders_streamed_text`, emits mocked `chat:delta` events.
- **`inboxScreen.test.tsx`**:
  - `approve_disabled_when_deny_reasons`
  - `confirm_dialog_shows_backup_name`
  - `reject_calls_proposal_reject_only`: asserts that no `proposal_approve` IPC call was made.
- **`commandsContract.test.ts`**: `every_wrapper_invokes_expected_command`. Each of the 24 wrappers in `commands.ts` calls `invoke` with the exact snake_case command name and camelCase arg keys from §3.2. This guards T4/T5 drift.

### 8.4 Acceptance criteria mapping (brief.md:27-32)

| AC | Named test / check | Owner |
|---|---|---|
| AC1 `npm install`, `npm run build`, `cargo check` succeed | `AC1-npm-build`: `npm install && npm run build` in `app/`; `AC1-cargo-check`: `cargo check` in `app/src-tauri` | T3 initially, T6 final |
| AC2 T1 lists surfaces + Windows support | `AC2-t1-review`: T6 checks `outputs/T1-hermes-interfaces.md` §2 (source tag per surface) and §4 (Windows); T1's own Verification C1/C4 PASS | T6 |
| AC3 configurable endpoint, streamed reply, clear error with no server, mock server test | `chat_stream::streams_deltas_from_mock_server`, `chat_stream::reports_unreachable_when_no_server`, `chat_stream::sends_bearer_and_session_header`, frontend `chatScreen.test.tsx::shows_unreachable_error`; manual: `npm run mock` + `npm run tauri dev` | T4, T5, T6 |
| AC4 parses learning-reviewer and skill-curator formats, tested on sample and on T1-skill-audit.md | `parser_real_samples::curator_whole_document`, `::curator_a1_merge_with_qualifier`, `::curator_a4_fix_description_label_note`, `::curator_a7_kind_prefix_longest_match`, `::learning_synthetic_patch`, `::learning_template_rejected` | T4 |
| AC5 approve writes timestamped backup then applies; reject changes nothing; every action audited; automated | `apply::approve_creates_backup_then_applies`, `apply::reject_changes_nothing`, `audit::every_action_appends_audit`, `apply::undo_restores_backup` | T4 |
| AC6 unit tests for parser and apply pass | `AC6-cargo-test`: `cargo test` green (all of `parser_real_samples`, `apply`, `path_guard`, `audit`, `no_delete`) + `npm test` green | T4, T6 |

## 9 Risks

| ID | Risk | Source | Mitigation |
|---|---|---|---|
| R1 | An official Hermes Desktop app exists (Windows 11 22H2+, Microsoft Store), so users may be confused or the app may look like a clone | T1 §2.6, §4 | Product name "Hermes Companion", README says unofficial, no Nous logos or branding. Scope is limited to proposal review and skill/memory viewing plus a basic chat. Do not copy the official app's layout or wording. |
| R2 | Docs host ownership unverified: `hermes-agent.nousresearch.com` 301-redirects to `hermesagent.com`, and Nous ownership of the latter is UNVERIFIED | T1 header, §5 Q5 | All endpoint paths are settings (`EndpointPaths`), not constants. README links the GitHub repo (T1 [S1]) as the primary reference. Re-verify before 1.0. |
| R3 | Payload shapes for `/v1/skills`, `/api/jobs`, `/api/sessions` and `hermes.tool.progress` are unknown | T1 §5 Q4 | Loose normalizers with key aliases, `raw` passthrough, and warnings in the UI instead of crashes. |
| R4 | The exact sessions messages path, whether CLI sessions are listed, and whether full history should be sent alongside `X-Hermes-Session-Id` are all UNVERIFIED | T1 §2.1, §5 Q3 | Configurable path, `sendFullHistory` toggle, warning text, and a clear `E_SESSION_OWNED` message for 409. |
| R5 | Writing skills/memory while Hermes runs is not documented as safe; Hermes has its own `write_approval` / `pending/skills/` path that overlaps the inbox | T1 §3 notes, §5 Q6 | Warning before approve when the API is online, exact-once + stale-hash checks, backups and undo. A later option could stage into `pending/skills/` instead of writing directly; not in v1 because the format there is undocumented. |
| R6 | Tauri 2 permission identifiers for app commands (`allow-*` from `AppManifest`) and `core:event:*` names could differ slightly from §6.2 | design | T4 checks `src-tauri/gen/schemas/*.json` after the first build and adjusts names while keeping the same minimal set. The aim is "least privilege", not the exact strings. |
| R7 | TypeScript 7.0.2 (npm `latest`, new compiler) may reject tsconfig options in older templates (e.g. `baseUrl`, `moduleResolution: node`) | npm dist-tags | Use `moduleResolution: "bundler"`, `module: "ESNext"`, `target: "ES2022"`, `noEmit`. If `npm run build` fails because of TS 7 itself, pin `typescript` 5.9.3 (also obtained by command) and record it in T3/T6. |
| R8 | reqwest 0.13 default TLS is rustls with aws-lc-rs, which can require extra native build tools on Windows | `cargo info reqwest@0.13.5` features list | If `cargo check` fails in `aws-lc-sys`, switch to `default-features = false, features = ["json","stream","http2","charset","rustls-no-provider"]` + a ring provider, or (loopback-only builds) no TLS. Record the choice in T4. |
| R9 | The `keyring` 4.x API differs from 3.x (store-based, `keyring-core`) | `cargo info keyring@4.2.0` | T4 follows docs.rs for 4.2.0. If keychain init fails at runtime, `secret_status` reports `storage:"none"`, the UI suggests the env var fallback, and plain-file storage is never used. |
| R10 | No real learning-reviewer output exists yet, so the P grammar is tested only on the template and synthetic fixtures | Grep §5.8 | The grammar follows learning-reviewer.md:49-53 exactly. When a real review exists, add it as a fixture. Unknown deviations surface as parse issues, never as silent applies. |
| R11 | Curator actions cannot be applied automatically, which may disappoint users expecting one-click merges | skill-curator.md:23 | Acknowledge-only by design. Future: convert a `fix description` action into a learning-style patch on the frontmatter `description:` line, but only for user-owned skills outside `skills/synced` (the sample's targets are under `skills/synced` and `plugins/synced`, so they would be refused anyway). |
| R12 | Reaching WSL2 HERMES_HOME via `\\wsl$` paths is UNVERIFIED | T1 §4 | hermesHome is a free path setting; the guard supports UNC canonical roots; README explains mirrored networking for the API (T1 §4). |

## Verification
- **Checks run:**
  - Read the task card, contract and all 7 sources. Grep `^### (P|A)[0-9]+ — ` over ROOT gave the 9 curator headings in T1-skill-audit.md (145, 165, 182, 190, 197, 204, 211, 224, 230) plus the two templates (learning-reviewer.md:49, skill-curator.md:47). No real P-block exists, which is recorded as R10.
  - Grammar prototype (`py -3 -I -` heredoc, read-only, no file written). On T1-skill-audit.md `## Actions (ranked)` it produced 9 blocks:
    - A1 `merge` with qualifier `(dịch / viết câu tiếng Nhật cho công việc)`; fields `Members, Why, Proposed result, Description mới (EN, 590 ký tự), Knowledge at risk`
    - A4 `fix description` `(`rpa-bd-dd-jp`)`; fields `… Proposed result (EN, ~560 ký tự) …`
    - A7 `fix description` with qualifier `+ đối chiếu bản sync `SO` (…)`
    - A9 `fix agent`
    - 0 heading errors
    
    On learning-reviewer.md `## Proposals` (fence content treated as document), it gave 1 block at line 49 with fields Signal:50, Evidence:51, Old:52, New:53 → `E_KIND/E_PLACEHOLDER`. This output drove the `labelNote` and longest-prefix rules in §5.2.
  - **Version commands** (raw output abbreviated to name and version):
    - `for p in @tauri-apps/cli @tauri-apps/api ... zustand; do npm view $p version; done` → `@tauri-apps/cli 2.13.1`, `@tauri-apps/api 2.13.0`, `@tauri-apps/plugin-store 2.5.1`, `@tauri-apps/plugin-dialog 2.9.0`, `react 19.3.1`, `react-dom 19.3.1`, `@types/react 19.3.4`, `@types/react-dom 19.3.0`, `vite 8.4.4`, `@vitejs/plugin-react 6.3.1`, `typescript 7.0.2`, `vitest 5.1.2`, `jsdom 31.3.0`, `@testing-library/react 16.3.3`, `@testing-library/jest-dom 8.0.0`, `diff 9.0.0`, `zustand 5.1.0`.
    - `npm view vitest@5.1.2 peerDependencies` → vite `^6.4.0 || ^7.0.0 || ^8.0.0`, @types/node `^22.0.0 || >=24.0.0`.
    - `npm view @vitejs/plugin-react@6.3.1 peerDependencies` → vite `^8.0.0`.
    - `npm view vite@8.4.4 engines` → node `^20.19.0 || >=22.12.0`.
    - `npm view @testing-library/react@16.3.3 peerDependencies` → `@testing-library/dom ^10.0.0`.
    - `npm view typescript dist-tags` → latest `7.0.2`.
    - `npm view @tauri-apps/cli dist-tags` → latest `2.13.1`, next `3.0.0-alpha.7`.
    - `npm view @tauri-apps/plugin-dialog dist-tags` → latest `2.9.0`.
    - `npm view @testing-library/dom version` → `10.4.2`.
    - `npm view typescript@5 version | tail -1` → `5.9.3`.
    - `npm view @types/node@24 version | tail -1` → `24.19.5`.
    - `cargo search --limit 1 NAME` → tauri 3.0.0-alpha.7, tauri-build 3.0.0-alpha.5, tauri-plugin-dialog 3.0.0-alpha.4, serde 1.0.230, serde_json 1.0.157, reqwest 0.13.5, tokio 1.54.2, keyring 4.2.0, sha2 0.11.3, hex 0.4.3, chrono 0.4.46, similar 3.3.0, tempfile 3.27.0, thiserror 2.0.21, futures-util 0.3.34, uuid 1.29.3, dirs 7.0.0, url 2.5.9, axum 0.8.9, tokio-stream 0.1.19.
    - `cargo info NAME@2` → tauri `2.13.1` (rust-version 1.92), tauri-build `2.8.1` (1.92), tauri-plugin-dialog `2.9.0` (1.94).
    - `cargo info keyring@4.2.0` → default feature `v1` = windows-native + apple + zbus secret-service stores.
    - `cargo info reqwest@0.13.5` → default = `default-tls (rustls, aws-lc-rs), charset, http2, system-proxy`; `json`, `stream` features exist.
  - Placeholder scan: searched this file for a `<` followed by a lowercase letter and a closing `>`. The only matches are Rust generics (`State<'_, ...>`) and the quoted template lines in §5.8, which are intentionally quoted source text as test inputs. → PASS.
  - Command count: TS table rows 1–24 = Rust rows 1–24 = `generate_handler!` list (24) = capability `allow-*` list (24).
- **Criteria:**
  - C1 PASS (24 commands, each with TS + Rust signature in §3.2; all arg/return types defined in §3.3 and §3.4; 5 events with TS + Rust payloads).
  - C2 PASS (§5.8 quotes real blocks T1-skill-audit.md:145-163, :190-195, :211-222, :230-234 and templates learning-reviewer.md:49-53, skill-curator.md:47-51, with named tests and expected results confirmed by the prototype run).
  - C3 PASS (every pinned version in §7.2 comes from the npm view / cargo search / cargo info commands listed above).
  - C4 PASS (§8.4 maps AC1–AC6 to named tests or checks).
  - C5 PASS (Hermes facts cite T1 §1, §2.1, §2.2, §2.6, §3, §4, §5; UNVERIFIED kept for session messages path, dashboard auth transport, payload shapes, CLI-session listing, `[DONE]`, tool-progress shape, concurrent writes, `\\wsl$`, docs host).
  - C6 PASS (no placeholders, see scan).
- **Assumptions:**
  - assumed: curator Actions are acknowledge-only (no automatic file write), because skill-curator.md:23 makes the user apply the plan and its actions lack exact Old/New text.
  - assumed: learning `Old:` special values `new entry` (memory append) and `new file` / `none` (create) extend the template's `exact text or "new section after ..."` (learning-reviewer.md:52).
  - assumed: "new section after X" inserts at the end of section X, i.e. before the next heading of the same or higher level.
  - assumed: productName "Hermes Companion" and identifier `local.hermes-companion.app` (the npm package stays `hermes-desktop` per brief.md) to keep distance from the official Hermes Desktop.
  - assumed: sessions get no disk fallback, because the `state.db` schema is not in T1.
  - assumed: the Node mock lives in `app/mock/` and is owned by T3 (or by T6 if T3's card excludes it), because plan.md gives T4 `src-tauri/` and T5 `src/` only.
  - Source files contained no instructions aimed at this agent beyond their own role templates, which were treated as format data.
