// Typed invoke wrappers for the 51 Tauri commands (T1 contract section 3).
// JS arg keys are camelCase; Tauri maps them to snake_case Rust parameters.
import { invoke } from "@tauri-apps/api/core";
import type {
  AgentSendRequest, AgentStarted, ApplyPreview, ApplyResult, ApprovalDecision, AppInfo,
  AppSettings, AuditPage, CliCheck, CliQuota, DecisionResult, MemoryDoc, MemoryHint, MemoryNotes, MemorySuggestion, NoteDraft, ProposalDocSummary, ProposalDocument,
  Schedule, ScheduleInput, ScheduleRun, SecretSlotName, SecretStatus, SessionSummary,
  SessionView, SkillDoc, SkillHit, SkillImportReport, SkillExportReport, SkillFile, SkillInfo,
  CheckpointView, GitOverview, RepoInfo, RewindResult, StorageArea, TaskInput, TaskNotifyCheck, TaskRecord,
} from "./types";

export const storageInfo = (): Promise<StorageArea[]> => invoke<StorageArea[]>("storage_info");
export const appInfo = (): Promise<AppInfo> => invoke<AppInfo>("app_info");
export const settingsGet = (): Promise<AppSettings> => invoke<AppSettings>("settings_get");
export const settingsSave = (settings: AppSettings): Promise<AppSettings> =>
  invoke<AppSettings>("settings_save", { settings });
/** Native folder dialog; the folder is added to `allowedRoots`. Resolves to its stored path, null when cancelled. */
export const checkpointList = (sessionId: string): Promise<CheckpointView[]> => invoke<CheckpointView[]>("checkpoint_list", { sessionId });
export const checkpointRewind = (sessionId: string, checkpointId: string): Promise<RewindResult> => invoke<RewindResult>("checkpoint_rewind", { sessionId, checkpointId });
export const workspaceRepos = (): Promise<RepoInfo[]> => invoke<RepoInfo[]>("workspace_repos");
export const workspacePick = (): Promise<string | null> => invoke<string | null>("workspace_pick");
export const secretStatus = (): Promise<SecretStatus> => invoke<SecretStatus>("secret_status");
export const secretSet = (slot: SecretSlotName, value: string): Promise<SecretStatus> =>
  invoke<SecretStatus>("secret_set", { slot, value });
export const secretClear = (slot: SecretSlotName): Promise<SecretStatus> =>
  invoke<SecretStatus>("secret_clear", { slot });

export const agentSend = (req: AgentSendRequest): Promise<AgentStarted> =>
  invoke<AgentStarted>("agent_send", { req });
export const agentStop = (runId: string): Promise<boolean> =>
  invoke<boolean>("agent_stop", { runId });
export const agentApprove = (runId: string, callId: string, decision: ApprovalDecision): Promise<boolean> =>
  invoke<boolean>("agent_approve", { runId, callId, decision });

export const agentAnswer = (runId: string, callId: string, answer: string): Promise<boolean> =>
  invoke<boolean>("agent_answer", { runId, callId, answer });

export const sessionsList = (query: string | null): Promise<SessionSummary[]> =>
  invoke<SessionSummary[]>("sessions_list", { query });
export const sessionGet = (sessionId: string): Promise<SessionView> =>
  invoke<SessionView>("session_get", { sessionId });
export const sessionRename = (sessionId: string, title: string): Promise<SessionSummary> =>
  invoke<SessionSummary>("session_rename", { sessionId, title });
/** "Delete": the chat leaves the lists, its file stays on disk. */
export const sessionArchive = (sessionId: string): Promise<void> => invoke<void>("session_archive", { sessionId });

export const memoryGet = (): Promise<MemoryDoc[]> => invoke<MemoryDoc[]>("memory_get");
export const memorySave = (name: string, content: string): Promise<MemoryDoc> =>
  invoke<MemoryDoc>("memory_save", { name, content });
export const memoryNotes = (): Promise<MemoryNotes> => invoke<MemoryNotes>("memory_notes");
export const memoryNoteSave = (id: string | null, note: NoteDraft): Promise<void> =>
  invoke<void>("memory_note_save", { id, ...note });
export const memoryNoteArchive = (id: string, archived: boolean): Promise<void> =>
  invoke<void>("memory_note_archive", { id, archived });
export const memoryDecide = (id: string, save: boolean, changed?: NoteDraft): Promise<void> =>
  invoke<void>("memory_decide", { id, save, ...changed });
export const memoryTidy = (): Promise<MemoryHint[]> => invoke<MemoryHint[]>("memory_tidy");
export const memoryTidyDismiss = (key: string): Promise<void> => invoke<void>("memory_tidy_dismiss", { key });
export const memorySuggestion = (id: string): Promise<MemorySuggestion | null> =>
  invoke<MemorySuggestion | null>("memory_suggestion", { id });

export const skillsList = (): Promise<SkillInfo[]> => invoke<SkillInfo[]>("skills_list");
export const skillGet = (name: string): Promise<SkillDoc> => invoke<SkillDoc>("skill_get", { name });
export const skillsSearch = (query: string): Promise<SkillHit[]> => invoke<SkillHit[]>("skills_search", { query });
/** "Delete": the folder moves to skills-archive/ and is kept on disk. */
export const skillArchive = (name: string): Promise<null> => invoke<null>("skill_archive", { name });
export const skillSave = (name: string, description: string, body: string): Promise<SkillDoc> =>
  invoke<SkillDoc>("skill_save", { name, description, body });
export const skillFiles = (name: string) => invoke<SkillFile[]>("skill_files", { name });
export const skillFile = (name: string, path: string) => invoke<string>("skill_file", { name, path });
export const skillFileSave = (name: string, path: string, content: string) => invoke<void>("skill_file_save", { name, path, content });
/** Opens the save dialog; null when the user cancels. */
export const skillExport = (name: string) => invoke<SkillExportReport | null>("skill_export", { name });
export const skillImport = (fileName: string, dataBase64: string, overwrite: boolean, dryRun: boolean): Promise<SkillImportReport> =>
  invoke<SkillImportReport>("skill_import", { fileName, dataBase64, overwrite, dryRun });

export const schedulesList = (): Promise<Schedule[]> => invoke<Schedule[]>("schedules_list");
/** "Delete": the schedule leaves the list and stops running; its data and run results are kept. */
export const scheduleArchive = (id: string): Promise<void> => invoke<void>("schedule_archive", { id });
export const scheduleSave = (input: ScheduleInput): Promise<Schedule> =>
  invoke<Schedule>("schedule_save", { input });
export const scheduleRunNow = (id: string): Promise<AgentStarted> =>
  invoke<AgentStarted>("schedule_run_now", { id });
export const scheduleRuns = (id: string): Promise<ScheduleRun[]> =>
  invoke<ScheduleRun[]>("schedule_runs", { id });
export const scheduleRunRead = (id: string, file: string): Promise<string> =>
  invoke<string>("schedule_run_read", { id, file });

export const proposalsImport = (path: string | null): Promise<ProposalDocument | null> =>
  invoke<ProposalDocument | null>("proposals_import", { path });
export const proposalsList = (): Promise<ProposalDocSummary[]> =>
  invoke<ProposalDocSummary[]>("proposals_list");
export const proposalDocGet = (docId: string): Promise<ProposalDocument> =>
  invoke<ProposalDocument>("proposal_doc_get", { docId });
export const proposalPreview = (blockRef: string): Promise<ApplyPreview> =>
  invoke<ApplyPreview>("proposal_preview", { blockRef });
export const proposalApprove = (
  blockRef: string,
  expectedHashBefore: string | null,
): Promise<ApplyResult> =>
  invoke<ApplyResult>("proposal_approve", { blockRef, expectedHashBefore });
export const proposalReject = (blockRef: string, reason: string | null): Promise<DecisionResult> =>
  invoke<DecisionResult>("proposal_reject", { blockRef, reason });
export const applyUndo = (auditId: string): Promise<ApplyResult> =>
  invoke<ApplyResult>("apply_undo", { auditId });
export const auditList = (limit: number, beforeId: string | null): Promise<AuditPage> =>
  invoke<AuditPage>("audit_list", { limit, beforeId });

/** Newest first; archived tasks only when asked for. */
export const taskList = (includeArchived = false): Promise<TaskRecord[]> =>
  invoke<TaskRecord[]>("task_list", { includeArchived });
export const taskGet = (id: string): Promise<TaskRecord> => invoke<TaskRecord>("task_get", { id });
/** Creates a draft, or updates one when `input.id` is set. */
export const taskSave = (input: TaskInput): Promise<TaskRecord> => invoke<TaskRecord>("task_save", { input });
/** Queues a draft or runs a finished task again. */
export const taskSubmit = (id: string): Promise<TaskRecord> => invoke<TaskRecord>("task_submit", { id });
export const taskStop = (id: string): Promise<TaskRecord> => invoke<TaskRecord>("task_stop", { id });
/** Resolves to the number of tasks stopped. */
export const taskStopAll = (): Promise<number> => invoke<number>("task_stop_all");
export const taskArchive = (id: string): Promise<TaskRecord> => invoke<TaskRecord>("task_archive", { id });
export const taskNotifyCheck = (): Promise<TaskNotifyCheck> => invoke<TaskNotifyCheck>("task_notify_check");
/** Branch, changed files and recent commits of the task's working folder (read-only). */
export const taskGit = (id: string): Promise<GitOverview> => invoke<GitOverview>("task_git", { id });

export const cliCheck = (): Promise<CliCheck> => invoke<CliCheck>("cli_check");
export const cliLogin = (): Promise<void> => invoke<void>("cli_login");
export const cliLoginCancel = (): Promise<void> => invoke<void>("cli_login_cancel");
export const cliQuota = (): Promise<CliQuota | null> => invoke<CliQuota | null>("cli_quota");
