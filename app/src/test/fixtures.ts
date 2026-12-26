import type {
  AppSettings, ApplyPreview, ProposalBlock, ProposalDocSummary, ProposalDocument, TaskRecord,
} from "../api/types";

export function block(over: Partial<ProposalBlock> & { blockId: string }): ProposalBlock {
  return {
    blockRef: `d1#${over.blockId}`,
    format: "learningReviewer",
    kind: "patch",
    kindRaw: "patch",
    qualifier: null,
    target: "skills/demo/SKILL.md",
    signal: "Người dùng sửa lại cách làm",
    evidence: "Phiên 12",
    old: { kind: "exact", text: "câu cũ" },
    newText: "câu mới",
    fields: [],
    startLine: 1,
    endLine: 8,
    raw: "### raw",
    applicable: true,
    status: "pending",
    issues: [],
    ...over,
  };
}

export function doc(blocks: ProposalBlock[], over: Partial<ProposalDocument> = {}): ProposalDocument {
  return {
    docId: "d1",
    sourcePath: "C:\\x\\review.md",
    sourceSha256: "abc",
    format: "learningReviewer",
    title: "Review 1",
    importedAt: "2026-12-16T10:00:00+07:00",
    blocks,
    issues: [],
    ...over,
  };
}

export function summary(d: ProposalDocument): ProposalDocSummary {
  return {
    docId: d.docId, sourcePath: d.sourcePath, format: d.format, title: d.title, importedAt: d.importedAt,
    total: d.blocks.length, pending: d.blocks.length, invalid: 0, done: 0,
  };
}

export function preview(blockRef: string, over: Partial<ApplyPreview> = {}): ApplyPreview {
  return {
    blockRef,
    targetPath: "C:\\agent\\skills\\demo\\SKILL.md",
    action: "replace",
    allowed: true,
    denyReasons: [],
    matchCount: 1,
    hashBefore: "h1",
    hunks: [
      {
        header: "@@ -1,3 +1,3 @@",
        lines: [
          { op: "context", oldLine: 1, newLine: 1, text: "dòng giữ" },
          { op: "remove", oldLine: 2, newLine: null, text: "câu cũ" },
          { op: "add", oldLine: null, newLine: 2, text: "câu mới" },
        ],
      },
    ],
    warnings: [],
    ...over,
  };
}

export function defaultSettings(over: Partial<AppSettings> = {}): AppSettings {
  return {
    anthropicModel: "claude-opus-5-5", allowedRoots: ["C:\\w"], shellEnabled: true, shellTimeoutSecs: 60,
    maxToolRounds: 25, connectTimeoutSecs: 10, streamIdleTimeoutSecs: 120, injectMemory: true,
    schedulesEnabled: true, theme: "system", backend: "api", cliMode: "readOnly", cliPath: "", hooks: [],
    contextBudgetTokens: 150000, webFetchEnabled: true, webSearchEnabled: true, githubMcpEnabled: false, githubMcpUrl: "https://api.githubcopilot.com/mcp/", githubMcpWrites: false, notifyTasks: true, taskCache1h: true,
    shellSandbox: false, sandboxEngine: "docker", sandboxImage: "", sandboxNetwork: false, sandboxMemoryMb: 1024,
    provider: "anthropic", fptBaseUrl: "https://mkp-api.fptcloud.com", fptModel: "Llama-3.3-70B-Instruct",
    ...over,
  };
}

export function task(id: string, over: Partial<TaskRecord> = {}): TaskRecord {
  return {
    id, sessionId: `task-${id}`, title: `Việc ${id}`, request: "Làm đi", doneWhen: null,
    workspace: "C:\\w", model: null, skill: null, permission: "edit",
    limits: { maxRounds: 25, maxMinutes: 120, maxTokens: 500000 },
    status: "draft", waiting: null, runId: null, rounds: 0, tokensIn: 0, tokensOut: 0, cacheRead: 0, cacheCreated: 0,
    createdAt: "2026-12-20T09:00:00Z", startedAt: null, finishedAt: null, stopReason: null, finalText: null,
    archived: false, source: "user", ...over,
  };
}
