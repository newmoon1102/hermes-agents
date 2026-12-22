import type {
  AppSettings, ApplyPreview, ProposalBlock, ProposalDocSummary, ProposalDocument,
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
    schedulesEnabled: true, theme: "system", backend: "api", cliMode: "readOnly", cliPath: "",
    contextBudgetTokens: 150000, webFetchEnabled: true, webSearchEnabled: true,
    ...over,
  };
}
