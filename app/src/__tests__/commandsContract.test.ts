import { mockIPC } from "@tauri-apps/api/mocks";
import { describe, expect, it } from "vitest";
import * as api from "../api/commands";
import type { AppSettings } from "../api/types";

type Call = { cmd: string; args: Record<string, unknown> | undefined };

/** Expected contract from T2 section 3.2: wrapper -> [command name, invoke args]. */
const settings = { apiBaseUrl: "x" } as unknown as AppSettings;
const req = { messages: [], sessionId: null, model: null };
const table: [string, () => Promise<unknown>, string, Record<string, unknown> | undefined][] = [
  ["appInfo", () => api.appInfo(), "app_info", undefined],
  ["settingsGet", () => api.settingsGet(), "settings_get", undefined],
  ["settingsSave", () => api.settingsSave(settings), "settings_save", { settings }],
  ["secretStatus", () => api.secretStatus(), "secret_status", undefined],
  ["secretSet", () => api.secretSet("apiKey", "k"), "secret_set", { slot: "apiKey", value: "k" }],
  ["secretClear", () => api.secretClear("dashboardToken"), "secret_clear", { slot: "dashboardToken" }],
  ["connectionTest", () => api.connectionTest(), "connection_test", undefined],
  ["chatSend", () => api.chatSend(req), "chat_send", { req }],
  ["chatStop", () => api.chatStop("s1"), "chat_stop", { streamId: "s1" }],
  ["sessionsList", () => api.sessionsList("q"), "sessions_list", { query: "q" }],
  ["sessionMessages", () => api.sessionMessages("id1"), "session_messages", { sessionId: "id1" }],
  ["skillsList", () => api.skillsList(), "skills_list", undefined],
  ["memoryRead", () => api.memoryRead(), "memory_read", undefined],
  ["cronList", () => api.cronList(), "cron_list", undefined],
  ["cronOutputs", () => api.cronOutputs("j1"), "cron_outputs", { jobId: "j1" }],
  ["hermesFileRead", () => api.hermesFileRead("a/b.md"), "hermes_file_read", { relPath: "a/b.md" }],
  ["proposalsImport", () => api.proposalsImport(null), "proposals_import", { path: null }],
  ["proposalsList", () => api.proposalsList(), "proposals_list", undefined],
  ["proposalDocGet", () => api.proposalDocGet("d1"), "proposal_doc_get", { docId: "d1" }],
  ["proposalPreview", () => api.proposalPreview("d1#P1"), "proposal_preview", { blockRef: "d1#P1" }],
  ["proposalApprove", () => api.proposalApprove("d1#P1", "h"), "proposal_approve", { blockRef: "d1#P1", expectedHashBefore: "h" }],
  ["proposalReject", () => api.proposalReject("d1#P1", "no"), "proposal_reject", { blockRef: "d1#P1", reason: "no" }],
  ["applyUndo", () => api.applyUndo("a1"), "apply_undo", { auditId: "a1" }],
  ["auditList", () => api.auditList(50, "b"), "audit_list", { limit: 50, beforeId: "b" }],
  ["taskStart", () => api.taskStart("làm X", null), "task_start", { input: "làm X", model: null }],
  ["taskStatus", () => api.taskStatus("r1"), "task_status", { runId: "r1" }],
  ["taskStop", () => api.taskStop("r1"), "task_stop", { runId: "r1" }],
  ["taskApprove", () => api.taskApprove("r1", "once", "q1"), "task_approve", { runId: "r1", choice: "once", requestId: "q1" }],
];

describe("commands contract", () => {
  it("covers_all_28_wrappers", () => {
    const wrappers = Object.keys(api).sort();
    expect(table).toHaveLength(28);
    expect(table.map((r) => r[0]).sort()).toEqual(wrappers);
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
