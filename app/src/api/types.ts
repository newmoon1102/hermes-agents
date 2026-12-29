// Mirrors the Rust JSON (camelCase). Authoritative source: T1-contract.md sections 2 and 4.
export type ErrorCode =
  | "E_CONFIG" | "E_UNREACHABLE" | "E_TIMEOUT" | "E_AUTH" | "E_BUSY" | "E_HTTP" | "E_PROTOCOL"
  | "E_KEYCHAIN" | "E_NOT_FOUND" | "E_PATH_DENIED" | "E_PARSE" | "E_OLD_NOT_FOUND"
  | "E_OLD_NOT_UNIQUE" | "E_STALE" | "E_TARGET_EXISTS" | "E_INVALID_STATE" | "E_LIMIT" | "E_IO"
  | "E_AUDIT" | "E_READ_ONLY_TARGET" | "E_DENIED" | "E_CANCELLED" | "E_SHELL";
export interface CommandError { code: ErrorCode; message: string; detail: string | null; }

export interface AppInfo {
  version: string; configDir: string; dataDir: string; agentHome: string; auditPath: string; inboxPath: string;
}

/** A folder of the agent's own data and the disk it uses. */
export interface StorageArea { key: string; path: string; files: number; bytes: number; truncated: boolean }

export type Theme = "system" | "light" | "dark";
export type Backend = "api" | "claudeCode";
export type CliMode = "readOnly" | "acceptEdits";
/** API provider of the API backend; the Claude Code CLI backend ignores it. */
export type Provider = "anthropic" | "fpt";
export type SandboxEngine = "docker" | "podman";
export interface CliCheck { found: boolean; path: string | null; version: string | null; message: string | null; }
/** The Claude plan quota as the CLI last reported it. Times are Unix seconds; `used` is 0 to 1. */
export interface QuotaWindow { used: number; resetsAt: number; }
export interface CliQuota { fiveHour: QuotaWindow | null; sevenDay: QuotaWindow | null; blockedUntil: number | null; at: string; }
export type HookEvent = "preToolUse" | "postToolUse";
export interface HookRule {
  name: string;
  event: HookEvent;
  matcher: string;               // tool names separated by "|", or "*"
  command: string;
  timeoutSecs: number;           // 1..=300
  enabled: boolean;
}

export interface CheckpointFile {
  path: string; existed: boolean; snapshot: string | null; hashBefore: string | null; hashAfter: string | null; rewound: string | null;
}
export interface Checkpoint { id: string; sessionId: string; ts: string; label: string; files: CheckpointFile[]; rewoundAt: string | null; }
export type CheckpointFileState = "ready" | "changed" | "missing" | "done";
export interface CheckpointView { checkpoint: Checkpoint; states: CheckpointFileState[]; }
export interface RewindResult { restored: number; skipped: number; notes: string[]; }

export interface AppSettings {
  anthropicModel: string;        // default "claude-opus-5-5"
  allowedRoots: string[];        // user workspace folders, default []
  shellEnabled: boolean;         // default true
  shellTimeoutSecs: number;      // default 60, 1..=300
  maxToolRounds: number;         // default 25, 1..=100
  connectTimeoutSecs: number;    // default 10
  streamIdleTimeoutSecs: number; // default 120
  injectMemory: boolean;         // default true
  schedulesEnabled: boolean;     // default true
  theme: Theme;                  // default "system"
  backend: Backend;              // default "api"
  cliMode: CliMode;              // default "readOnly"
  cliPath: string;               // default "" (look up `claude` on PATH)
  hooks: HookRule[];             // default [] (commands that run around the agent's tool calls; Claude Code CLI runs preToolUse only)
  contextBudgetTokens: number;   // default 150000, 20000..=900000
  webFetchEnabled: boolean;      // default true
  webSearchEnabled: boolean;     // default true
  githubMcpEnabled: boolean;     // default false (GitHub tools through the GitHub MCP server; every call asks)
  githubMcpUrl: string;          // default "https://api.githubcopilot.com/mcp/" (https only)
  githubMcpWrites: boolean;      // default false (tools that change something on GitHub; never delete, push or merge)
  notifyTasks: boolean;          // default true (OS notification when a task needs the user or has ended)
  taskCache1h: boolean;          // default true (1-hour prompt cache for tools and stable system text of background tasks)
  shellSandbox: boolean;         // default false (run_command runs in a throw-away container, never falls back to the host)
  sandboxEngine: SandboxEngine;  // default "docker"
  sandboxImage: string;          // default "" (required when shellSandbox is on)
  sandboxNetwork: boolean;       // default false (no network in the container)
  sandboxMemoryMb: number;       // default 1024, 128..=16384
  provider: Provider;            // default "anthropic"
  fptBaseUrl: string;            // default "https://mkp-api.fptcloud.com"
  fptModel: string;              // default "Llama-3.3-70B-Instruct"
}
export type SecretSlotName = "anthropicKey" | "braveKey" | "fptKey" | "githubKey";
export interface SecretSlot { present: boolean; storage: "keychain" | "env" | "none"; }
export interface SecretStatus { anthropicKey: SecretSlot; braveKey: SecretSlot; fptKey: SecretSlot; githubKey?: SecretSlot; }

// ---- Agent run ----
export type RunState = "connecting" | "streaming" | "awaitingApproval" | "awaitingInput" | "done" | "stopped" | "error";
export type ApprovalDecision = "once" | "session" | "deny";
export type ToolPhase = "requested" | "awaitingApproval" | "running" | "done" | "denied" | "error";
export interface AgentSendRequest {
  sessionId: string | null; text: string; model: string | null; skill?: string | null;
  /** One of `allowedRoots`, exactly as stored: the run then sees only that folder. */
  workspace?: string | null;
  /** Files for this message: images, PDFs and plain-text files, as base64. */
  attachments?: AttachmentInput[];
  /** CLI backend only. */
  effort?: string | null;
}
export interface AttachmentInput { name: string; dataBase64: string; }
/** A file of a message as the chat shows it; `kind` is decided by the backend from the file's bytes. */
export interface ViewAttachment { name: string; kind: "image" | "pdf" | "text"; }
export interface AgentStarted { runId: string; sessionId: string; }

export interface AgentStatusEvent { runId: string; state: RunState; at: string; }
export interface AgentDeltaEvent { runId: string; seq: number; text: string; }
export interface AgentToolEvent {
  runId: string; callId: string; name: string; phase: ToolPhase;
  input: unknown; output: string | null; isError: boolean;
  /** Sub agent name when the call belongs to a sub agent; absent or null for the main agent. */
  agent?: string | null;
}
export interface AgentApprovalEvent {
  runId: string; callId: string; name: string; summary: string; detail: string | null; sessionAllowKey: string;
  /** Sub agent name when the approval belongs to a sub agent; absent or null for the main agent. */
  agent?: string | null;
}
export type SubAgentState = "started" | "done" | "error";
export interface SubAgentEvent { runId: string; agentId: string; name: string; state: SubAgentState; rounds: number; }
export interface AgentDoneEvent {
  runId: string; sessionId: string; stopReason: string; rounds: number;
  /** Raw usage JSON of the API, summed over the run; read it with `cacheStats`. */
  usage: unknown | null;
}
export interface AgentQuestionEvent { runId: string; callId: string; question: string; options: string[]; }
export type ContextState = "ok" | "clearing" | "compacting" | "compacted";
export interface ContextEvent {
  runId: string; usedTokens: number; budgetTokens: number; state: ContextState; note: string | null;
}
export type TodoStatus = "pending" | "inProgress" | "completed";
export interface TodoItem { id: string; content: string; status: TodoStatus; }
export interface TodosEvent { runId: string; items: TodoItem[]; }
export interface AgentErrorEvent { runId: string; error: CommandError; }

// ---- Sessions ----
export interface SessionSummary { id: string; title: string; createdAt: string; updatedAt: string; model: string; messageCount: number; }
export interface ViewTool { callId: string; name: string; input: unknown; output: string | null; isError: boolean; }
export interface ViewMessage { role: "user" | "assistant"; text: string; tools: ViewTool[]; kind?: "summary"; attachments?: ViewAttachment[]; }
export interface SessionView { id: string; title: string; createdAt: string; updatedAt: string; model: string; items: ViewMessage[]; todos: TodoItem[]; }

// ---- Memory / skills ----
export type MemoryName = "MEMORY" | "USER";
export interface MemoryDoc { name: MemoryName; content: string; charCount: number; charLimit: number; exists: boolean; }
export type NoteKind = "preference" | "project" | "lesson";
export interface MemoryNote {
  id: string; file: MemoryName; kind: NoteKind;
  /** Short name of the text; an answer gives it back to say it relied on the note. */
  ref: string;
  /** A workspace folder, or null for every folder. */
  scope: string | null;
  added: string | null; source: string | null; from: string | null; text: string;
}
export interface MemorySuggestion {
  id: string; created: string; kind: NoteKind; scope: string | null; text: string; why: string;
  replaces: string | null; from: string | null; status: "pending" | "saved" | "rejected";
  /** Further notes a merged one takes the place of. */
  alsoReplaces?: string[];
}
export interface MemoryNotes {
  /** `sent`: chats in the current workspace are given this note (`cut`: only its start). */
  notes: (MemoryNote & { sent: boolean; cut: boolean; uses: number })[];
  archived: MemoryNote[]; pending: MemorySuggestion[];
  used: number; budget: number; folders: string[]; inject: boolean;
}
export type MemoryHint =
  | { type: "duplicate"; key: string; keep: MemoryNote; old: MemoryNote }
  | { type: "orphan" | "unused"; key: string; note: MemoryNote }
  | { type: "repeat"; key: string; prompt: string; count: number };
export interface NoteDraft { kind: NoteKind; scope: string | null; text: string; }
export interface SkillInfo { name: string; description: string; sizeBytes: number; updatedAt: string | null; }
/** A skill that matched a search; `snippet` is a piece of its text around the match (field "body"). */
export interface SkillHit { name: string; field: "name" | "description" | "body"; snippet?: string; }
export interface SkillImportFile { path: string; sizeBytes: number; }
export interface SkillImportReport {
  name: string; description: string; files: SkillImportFile[]; totalBytes: number;
  exists: boolean; installed: boolean; warnings: string[];
}
export interface SkillFile { path: string; sizeBytes: number; }
export interface SkillExportReport { path: string; files: string[]; sizeBytes: number; warnings: string[]; }
export interface SkillDoc { name: string; description: string; body: string; path: string; }

// ---- Schedules ----
export type ScheduleKind = "interval" | "daily";
export interface Schedule {
  id: string; name: string; prompt: string; kind: ScheduleKind;
  everyMinutes: number | null; dailyAt: string | null; enabled: boolean;
  lastRunAt: string | null; nextRunAt: string | null; lastStatus: "ok" | "error" | null; lastError: string | null;
  /** Set only by the backend: archived schedules are not listed. */
  archived?: boolean;
}
export interface ScheduleInput {
  id: string | null; name: string; prompt: string; kind: ScheduleKind;
  everyMinutes: number | null; dailyAt: string | null; enabled: boolean;
}
export interface ScheduleRun { file: string; startedAt: string; sizeBytes: number; /** The run failed: its text is an error report. */ failed?: boolean; }

// ---- Background tasks ----
export type TaskStatus = "draft" | "queued" | "running" | "waiting" | "done" | "failed" | "stopped" | "interrupted";
export type TaskPermission = "read_only" | "edit" | "edit_and_run" | "run_ask_once" | "run_auto";
export interface TaskLimits {
  maxRounds: number;   // default 25, 1..=100
  maxMinutes: number;  // default 120, 1..=480
  maxTokens: number;   // default 500000, 10000..=2000000
}
export interface TaskWaiting {
  kind: "approval" | "question"; callId: string; summary: string;
  /** The full `agent:approval` (kind "approval") or `agent:question` (kind "question") payload; null when over 64 KB. */
  event?: AgentApprovalEvent | AgentQuestionEvent | null;
}
/** Which branch of its repository a task works on: whatever is checked out, a new one made by its first run, or a new one in a working folder (git worktree) of its own. */
export type BranchMode = "current" | "new" | "worktree";
/** A git repository among the allowed folders. */
export interface RepoInfo { path: string; name: string; branch: string | null; detached: boolean; changes: number; root: string; }
export interface TaskRecord {
  id: string;
  sessionId: string;             // "task-<id>"
  title: string; request: string; doneWhen: string | null;
  workspace: string;             // one of `allowedRoots`, exactly as stored
  model: string | null; skill: string | null;
  permission: TaskPermission; limits: TaskLimits;
  status: TaskStatus; waiting: TaskWaiting | null;
  runId: string | null; rounds: number; tokensIn: number; tokensOut: number;
  /** Parts of `tokensIn` read from and written to the prompt cache; 0 in records from before these counters. */
  cacheRead: number; cacheCreated: number;
  createdAt: string; startedAt: string | null; finishedAt: string | null;
  /** While `queued`, `stopReason` and `finalText` are still those of the previous run. */
  stopReason: string | null; finalText: string | null;
  archived: boolean;
  source: string;                // "user" | "chat:<sessionId>"
  branchMode?: BranchMode;       // missing in records from before this setting: "current"
  branch?: string | null;        // the branch the first run made (branchMode "new" or "worktree")
  worktree?: string | null;      // the working folder the first run made (branchMode "worktree")
}
export interface TaskInput {
  /** Set to update an existing draft. */
  id?: string | null;
  title: string; request: string; doneWhen?: string | null;
  workspace: string; model?: string | null; skill?: string | null;
  permission: TaskPermission;
  branchMode?: BranchMode;
  /** Missing limits take their defaults. */
  limits?: Partial<TaskLimits> | null;
}
export interface TaskNotifyCheck { permission: "granted" | "denied" | "unknown"; }
export interface GitChange { status: string; path: string; }
export interface GitCommit { hash: string; date: string; author: string; subject: string; }
/** Read-only git facts about a task's working folder. A folder that is no repository, or a machine without git, is an answer. */
export interface GitOverview {
  gitMissing: boolean;
  isRepo: boolean;
  branch: string | null;
  detached: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  changes: GitChange[];
  moreChanges: number;
  recent: GitCommit[];
}
export interface TaskUpdateEvent {
  id: string; status: TaskStatus; waiting?: TaskWaiting | null;
  rounds: number; tokensIn: number; tokensOut: number; cacheRead: number; cacheCreated: number;
  stopReason?: string | null; runId?: string | null;
}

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

export type AuditAction = "import" | "apply_intent" | "apply" | "apply_failed" | "reject" | "acknowledge" | "undo" | "settings_change"
  | "agent_write" | "agent_command" | "agent_skill" | "agent_memory" | "agent_denied" | "agent_fetch" | "agent_search" | "agent_git" | "agent_mcp"
  | "agent_hook" | "agent_rewind" | "skill_import";
export interface AuditEntry {
  id: string; ts: string; actor: string; action: AuditAction;
  blockRef: string | null; sourcePath: string | null; sourceSha256: string | null;
  targetPath: string | null; hashBefore: string | null; hashAfter: string | null; backupPath: string | null;
  reason: string | null; result: "ok" | "error"; errorCode: ErrorCode | null; message: string | null;
}
export interface AuditPage { items: AuditEntry[]; total: number; path: string; }
