// Typed invoke wrappers for the 24 Tauri commands (T2 section 3.2).
// JS arg keys are camelCase; Tauri maps them to snake_case Rust parameters.
import { invoke } from "@tauri-apps/api/core";
import type {
  AppInfo, AppSettings, SecretSlotName, SecretStatus, ConnectionReport,
  ChatSendRequest, ChatStarted, SessionList, SessionMessages, SkillList,
  MemoryView, CronList, FileEntry, TextFile, ProposalDocument,
  ProposalDocSummary, ApplyPreview, ApplyResult, DecisionResult, AuditPage,
  TaskStarted, ApprovalChoice,
} from "./types";

export const appInfo = (): Promise<AppInfo> => invoke<AppInfo>("app_info");
export const settingsGet = (): Promise<AppSettings> => invoke<AppSettings>("settings_get");
export const settingsSave = (settings: AppSettings): Promise<AppSettings> =>
  invoke<AppSettings>("settings_save", { settings });
export const secretStatus = (): Promise<SecretStatus> => invoke<SecretStatus>("secret_status");
export const secretSet = (slot: SecretSlotName, value: string): Promise<SecretStatus> =>
  invoke<SecretStatus>("secret_set", { slot, value });
export const secretClear = (slot: SecretSlotName): Promise<SecretStatus> =>
  invoke<SecretStatus>("secret_clear", { slot });
export const connectionTest = (): Promise<ConnectionReport> =>
  invoke<ConnectionReport>("connection_test");
export const chatSend = (req: ChatSendRequest): Promise<ChatStarted> =>
  invoke<ChatStarted>("chat_send", { req });
export const chatStop = (streamId: string): Promise<boolean> =>
  invoke<boolean>("chat_stop", { streamId });
export const sessionsList = (query: string | null): Promise<SessionList> =>
  invoke<SessionList>("sessions_list", { query });
export const sessionMessages = (sessionId: string): Promise<SessionMessages> =>
  invoke<SessionMessages>("session_messages", { sessionId });
export const skillsList = (): Promise<SkillList> => invoke<SkillList>("skills_list");
export const memoryRead = (): Promise<MemoryView> => invoke<MemoryView>("memory_read");
export const cronList = (): Promise<CronList> => invoke<CronList>("cron_list");
export const cronOutputs = (jobId: string): Promise<FileEntry[]> =>
  invoke<FileEntry[]>("cron_outputs", { jobId });
export const hermesFileRead = (relPath: string): Promise<TextFile> =>
  invoke<TextFile>("hermes_file_read", { relPath });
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

export const taskStart = (input: string, model: string | null): Promise<TaskStarted> =>
  invoke<TaskStarted>("task_start", { input, model });
export const taskStatus = (runId: string): Promise<Record<string, unknown>> =>
  invoke<Record<string, unknown>>("task_status", { runId });
export const taskStop = (runId: string): Promise<Record<string, unknown>> =>
  invoke<Record<string, unknown>>("task_stop", { runId });
export const taskApprove = (runId: string, choice: ApprovalChoice, requestId: string | null): Promise<Record<string, unknown>> =>
  invoke<Record<string, unknown>>("task_approve", { runId, choice, requestId });
