// Transcribed from T2 section 3.3. Authoritative contract for T4/T5.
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
export type ChatProvider = "hermes" | "anthropic";
export interface AppSettings {
  chatProvider: ChatProvider;       // default "hermes"; "anthropic" = api.anthropic.com Messages API
  anthropicModel: string;           // default "claude-opus-5-5"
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
export type SecretSlotName = "apiKey" | "dashboardToken" | "anthropicKey";
export interface SecretSlot { present: boolean; storage: "keychain" | "env" | "none"; }
export interface SecretStatus { apiKey: SecretSlot; dashboardToken: SecretSlot; anthropicKey: SecretSlot; }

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

// ---- Tasks (Hermes /v1/runs) ----
export interface TaskStarted { runId: string; status: string; }
/** One Hermes run event; `event` is e.g. "run.started", "tool.started", "message.delta"; `data` is the raw payload. */
export interface TaskEventPayload { runId: string; seq: number | null; event: string; data: Record<string, unknown>; }
export interface TaskEndPayload { runId: string; error: CommandError | null; }
export type ApprovalChoice = "once" | "session" | "always" | "deny";
