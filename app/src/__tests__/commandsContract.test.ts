import { mockIPC } from "@tauri-apps/api/mocks";
import { describe, expect, it } from "vitest";
import * as api from "../api/commands";
import type { AppSettings, TaskInput } from "../api/types";

type Call = { cmd: string; args: Record<string, unknown> | undefined };

/** Expected contract from T1 section 3: wrapper -> [command name, invoke args]. */
const settings = { anthropicModel: "x" } as unknown as AppSettings;
const req = { sessionId: null, text: "hi", model: null };
const input = { id: null, name: "n", prompt: "p", kind: "interval", everyMinutes: 60, dailyAt: null, enabled: true } as const;
const task: TaskInput = { title: "t", request: "r", workspace: "/w", permission: "edit" };
const table: [string, () => Promise<unknown>, string, Record<string, unknown> | undefined][] = [
  ["appInfo", () => api.appInfo(), "app_info", undefined],
  ["scheduleArchive", () => api.scheduleArchive("s1"), "schedule_archive", { id: "s1" }],
  ["storageInfo", () => api.storageInfo(), "storage_info", undefined],
  ["settingsGet", () => api.settingsGet(), "settings_get", undefined],
  ["settingsSave", () => api.settingsSave(settings), "settings_save", { settings }],
  ["workspacePick", () => api.workspacePick(), "workspace_pick", undefined],
  ["workspaceRepos", () => api.workspaceRepos(), "workspace_repos", undefined],
  ["checkpointList", () => api.checkpointList("s1"), "checkpoint_list", { sessionId: "s1" }],
  ["checkpointRewind", () => api.checkpointRewind("s1", "c1"), "checkpoint_rewind", { sessionId: "s1", checkpointId: "c1" }],
  ["secretStatus", () => api.secretStatus(), "secret_status", undefined],
  ["secretSet", () => api.secretSet("anthropicKey", "k"), "secret_set", { slot: "anthropicKey", value: "k" }],
  ["secretClear", () => api.secretClear("anthropicKey"), "secret_clear", { slot: "anthropicKey" }],
  ["agentSend", () => api.agentSend(req), "agent_send", { req }],
  ["agentStop", () => api.agentStop("r1"), "agent_stop", { runId: "r1" }],
  ["agentApprove", () => api.agentApprove("r1", "c1", "once"), "agent_approve", { runId: "r1", callId: "c1", decision: "once" }],
  ["agentAnswer", () => api.agentAnswer("r1", "c1", "ok"), "agent_answer", { runId: "r1", callId: "c1", answer: "ok" }],
  ["sessionsList", () => api.sessionsList("q"), "sessions_list", { query: "q" }],
  ["sessionGet", () => api.sessionGet("id1"), "session_get", { sessionId: "id1" }],
  ["sessionRename", () => api.sessionRename("id1", "T"), "session_rename", { sessionId: "id1", title: "T" }],
  ["sessionArchive", () => api.sessionArchive("id1"), "session_archive", { sessionId: "id1" }],
  ["memoryGet", () => api.memoryGet(), "memory_get", undefined],
  ["memorySave", () => api.memorySave("MEMORY", "x"), "memory_save", { name: "MEMORY", content: "x" }],
  ["memoryNotes", () => api.memoryNotes(), "memory_notes", undefined],
  ["memoryNoteSave", () => api.memoryNoteSave(null, { kind: "lesson", scope: null, text: "x" }), "memory_note_save", { id: null, kind: "lesson", scope: null, text: "x" }],
  ["memoryNoteArchive", () => api.memoryNoteArchive("n1", true), "memory_note_archive", { id: "n1", archived: true }],
  ["memoryDecide", () => api.memoryDecide("s1", false), "memory_decide", { id: "s1", save: false }],
  ["memoryTidy", () => api.memoryTidy(), "memory_tidy", undefined],
  ["memoryTidyDismiss", () => api.memoryTidyDismiss("k1"), "memory_tidy_dismiss", { key: "k1" }],
  ["memorySuggestion", () => api.memorySuggestion("s1"), "memory_suggestion", { id: "s1" }],
  ["skillsList", () => api.skillsList(), "skills_list", undefined],
  ["skillGet", () => api.skillGet("demo"), "skill_get", { name: "demo" }],
  ["skillSave", () => api.skillSave("demo", "d", "b"), "skill_save", { name: "demo", description: "d", body: "b" }],
  ["skillFiles", () => api.skillFiles("a"), "skill_files", { name: "a" }],
  ["skillFile", () => api.skillFile("a", "b/c.md"), "skill_file", { name: "a", path: "b/c.md" }],
  ["skillFileSave", () => api.skillFileSave("a", "b.py", "x"), "skill_file_save", { name: "a", path: "b.py", content: "x" }],
  ["skillExport", () => api.skillExport("a"), "skill_export", { name: "a" }],
  ["skillImport", () => api.skillImport("a.md", "QQ==", true, false), "skill_import", { fileName: "a.md", dataBase64: "QQ==", overwrite: true, dryRun: false }],
  ["schedulesList", () => api.schedulesList(), "schedules_list", undefined],
  ["scheduleSave", () => api.scheduleSave(input), "schedule_save", { input }],
  ["scheduleRunNow", () => api.scheduleRunNow("s1"), "schedule_run_now", { id: "s1" }],
  ["scheduleRuns", () => api.scheduleRuns("s1"), "schedule_runs", { id: "s1" }],
  ["scheduleRunRead", () => api.scheduleRunRead("s1", "f.md"), "schedule_run_read", { id: "s1", file: "f.md" }],
  ["proposalsImport", () => api.proposalsImport(null), "proposals_import", { path: null }],
  ["proposalsList", () => api.proposalsList(), "proposals_list", undefined],
  ["proposalDocGet", () => api.proposalDocGet("d1"), "proposal_doc_get", { docId: "d1" }],
  ["proposalPreview", () => api.proposalPreview("d1#P1"), "proposal_preview", { blockRef: "d1#P1" }],
  ["proposalApprove", () => api.proposalApprove("d1#P1", "h"), "proposal_approve", { blockRef: "d1#P1", expectedHashBefore: "h" }],
  ["proposalReject", () => api.proposalReject("d1#P1", "no"), "proposal_reject", { blockRef: "d1#P1", reason: "no" }],
  ["applyUndo", () => api.applyUndo("a1"), "apply_undo", { auditId: "a1" }],
  ["cliCheck", () => api.cliCheck(), "cli_check", undefined],
  ["cliLogin", () => api.cliLogin(), "cli_login", undefined],
  ["cliLoginCancel", () => api.cliLoginCancel(), "cli_login_cancel", undefined],
  ["cliQuota", () => api.cliQuota(), "cli_quota", undefined],
  ["auditList", () => api.auditList(50, "b"), "audit_list", { limit: 50, beforeId: "b" }],
  ["taskList", () => api.taskList(true), "task_list", { includeArchived: true }],
  ["skillsSearch", () => api.skillsSearch("abc"), "skills_search", { query: "abc" }],
  ["skillArchive", () => api.skillArchive("a-b"), "skill_archive", { name: "a-b" }],
  ["taskGet", () => api.taskGet("t1"), "task_get", { id: "t1" }],
  ["taskSave", () => api.taskSave(task), "task_save", { input: task }],
  ["taskSubmit", () => api.taskSubmit("t1"), "task_submit", { id: "t1" }],
  ["taskStop", () => api.taskStop("t1"), "task_stop", { id: "t1" }],
  ["taskStopAll", () => api.taskStopAll(), "task_stop_all", undefined],
  ["taskArchive", () => api.taskArchive("t1"), "task_archive", { id: "t1" }],
  ["taskNotifyCheck", () => api.taskNotifyCheck(), "task_notify_check", undefined],
  ["taskGit", () => api.taskGit("t1"), "task_git", { id: "t1" }],
];

describe("commands contract", () => {
  it("covers_all_62_wrappers", () => {
    const wrappers = Object.keys(api).sort();
    expect(table).toHaveLength(65);
    expect(table.map((r) => r[0]).sort()).toEqual(wrappers);
    expect(new Set(table.map((r) => r[2])).size).toBe(65);
  });

  it.each(table)("every_wrapper_invokes_expected_command: %s", async (_name, call, cmd, args) => {
    const calls: Call[] = [];
    mockIPC((c, a) => {
      calls.push({ cmd: c, args: a as Record<string, unknown> | undefined });
      return null;
    });
    await call();
    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe(cmd);
    if (args === undefined) expect(calls[0].args ?? {}).toEqual({});
    else expect(calls[0].args).toEqual(args);
  });
});
