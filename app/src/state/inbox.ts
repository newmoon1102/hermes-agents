import type {
  ApplyPreview, ApplyResult, BlockStatus, CommandError, DecisionResult,
  ProposalBlock, ProposalDocSummary, ProposalDocument,
} from "../api/types";

export interface InboxState {
  docs: ProposalDocSummary[];
  /** Every document read so far, by docId: the screen lists the proposals of all of them. */
  loaded: Record<string, ProposalDocument>;
  selectedRef: string | null;
  preview: ApplyPreview | null;
  /** blockRef -> auditId of the apply, remembered so Undo works without a lookup. */
  applyAudit: Record<string, string>;
}

export type InboxAction =
  | { type: "setDocs"; docs: ProposalDocSummary[] }
  | { type: "imported"; doc: ProposalDocument }
  | { type: "loadedDocs"; docs: ProposalDocument[] }
  | { type: "select"; blockRef: string | null }
  | { type: "previewLoaded"; preview: ApplyPreview }
  | { type: "previewCleared" }
  | { type: "approved"; result: ApplyResult }
  | { type: "rejected"; result: DecisionResult }
  | { type: "undone"; blockRef: string; result: ApplyResult };

export const initialInbox: InboxState = {
  docs: [],
  loaded: {},
  selectedRef: null,
  preview: null,
  applyAudit: {},
};

const DONE: BlockStatus[] = ["applied", "acknowledged", "rejected", "undone"];

export function summarize(doc: ProposalDocument): ProposalDocSummary {
  const count = (pred: (s: BlockStatus) => boolean) => doc.blocks.filter((b) => pred(b.status)).length;
  return {
    docId: doc.docId,
    sourcePath: doc.sourcePath,
    format: doc.format,
    title: doc.title,
    importedAt: doc.importedAt,
    total: doc.blocks.length,
    pending: count((s) => s === "pending"),
    invalid: count((s) => s === "invalid"),
    done: count((s) => DONE.includes(s)),
  };
}

function upsertSummary(docs: ProposalDocSummary[], doc: ProposalDocument): ProposalDocSummary[] {
  const s = summarize(doc);
  return docs.some((d) => d.docId === s.docId) ? docs.map((d) => (d.docId === s.docId ? s : d)) : [s, ...docs];
}

function setStatus(state: InboxState, blockRef: string, status: BlockStatus): InboxState {
  const found = Object.values(state.loaded).find((d) => d.blocks.some((b) => b.blockRef === blockRef));
  if (!found) return state;
  const doc: ProposalDocument = {
    ...found,
    blocks: found.blocks.map((b) => (b.blockRef === blockRef ? { ...b, status } : b)),
  };
  return { ...state, loaded: { ...state.loaded, [doc.docId]: doc }, docs: upsertSummary(state.docs, doc) };
}

export function inboxReducer(state: InboxState, action: InboxAction): InboxState {
  switch (action.type) {
    case "setDocs":
      return { ...state, docs: action.docs };
    case "imported":
      return {
        ...state,
        loaded: { ...state.loaded, [action.doc.docId]: action.doc },
        docs: upsertSummary(state.docs, action.doc),
        selectedRef: null,
        preview: null,
      };
    case "loadedDocs":
      return { ...state, loaded: { ...state.loaded, ...Object.fromEntries(action.docs.map((d) => [d.docId, d])) } };
    case "select":
      return { ...state, selectedRef: action.blockRef, preview: null };
    case "previewLoaded":
      return { ...state, preview: action.preview };
    case "previewCleared":
      return { ...state, preview: null };
    case "approved": {
      const next = setStatus(state, action.result.blockRef, action.result.status);
      return {
        ...next,
        preview: null,
        applyAudit:
          action.result.status === "applied"
            ? { ...next.applyAudit, [action.result.blockRef]: action.result.auditId }
            : next.applyAudit,
      };
    }
    case "rejected":
      return { ...setStatus(state, action.result.blockRef, action.result.status), preview: null };
    case "undone": {
      const next = setStatus(state, action.blockRef, action.result.status);
      const { [action.blockRef]: _drop, ...rest } = next.applyAudit;
      return { ...next, applyAudit: rest, preview: null };
    }
  }
}

/** Backend state machine (service.rs): approve from Pending|Failed|Undone, reject from Pending|Invalid|Failed. */
export const canApproveStatus = (s: BlockStatus) => s === "pending" || s === "failed" || s === "undone";
export const canRejectStatus = (s: BlockStatus) => s === "pending" || s === "invalid" || s === "failed";

export const isCurator =(b: ProposalBlock) => b.format === "skillCurator";

export interface ApproveDecision {
  allowed: boolean;
  /** Reasons shown above the disabled button. */
  reasons: CommandError[];
  acknowledgeOnly: boolean;
}

/**
 * Whether Approve is enabled. Learning blocks need a loaded preview that the
 * backend allows; curator blocks are acknowledge-only and need no preview.
 */
export function approveDecision(block: ProposalBlock, preview: ApplyPreview | null): ApproveDecision {
  if (isCurator(block)) {
    return { allowed: canApproveStatus(block.status), reasons: [], acknowledgeOnly: true };
  }
  if (!canApproveStatus(block.status) || !block.applicable) {
    return { allowed: false, reasons: [], acknowledgeOnly: false };
  }
  if (!preview || preview.blockRef !== block.blockRef) {
    return { allowed: false, reasons: [], acknowledgeOnly: false };
  }
  return { allowed: preview.allowed, reasons: preview.denyReasons, acknowledgeOnly: false };
}

export const approveLabelKey = (b: ProposalBlock) => (isCurator(b) ? "inbox.acknowledge" : "inbox.approve");

/** Backup file name shown in the confirmation dialog (T2 section 5.7). */
export function backupNamePattern(targetPath: string | null): string {
  const base = targetPath ? targetPath.split(/[\\/]/).pop() ?? targetPath : "";
  return `${base}.bak.YYYYMMDD-HHMMSS`;
}

/** Proposals still waiting for a decision (pending, invalid, failed) according to the document summaries. */
export const openCount = (docs: ProposalDocSummary[]): number => docs.reduce((n, d) => n + Math.max(0, d.total - d.done), 0);

/** A proposal that still needs a decision: not yet approved, rejected or acknowledged. These are what the main view lists. */
export const isOpenStatus = (s: BlockStatus) => s === "pending" || s === "invalid" || s === "failed";

export interface InboxItem { doc: ProposalDocument; block: ProposalBlock }

/** Every proposal of the documents read so far, documents newest first (as the list gives them), blocks in file order. */
export function inboxItems(state: InboxState): InboxItem[] {
  const out: InboxItem[] = [];
  for (const d of state.docs) {
    const doc = state.loaded[d.docId];
    if (doc) for (const block of doc.blocks) out.push({ doc, block });
  }
  return out;
}

export const findBlock = (state: InboxState, blockRef: string | null): InboxItem | null =>
  blockRef === null ? null : inboxItems(state).find((i) => i.block.blockRef === blockRef) ?? null;

export const STATUS_FILTERS = ["all", "applied", "acknowledged", "rejected", "undone"] as const;
export type StatusFilter = (typeof STATUS_FILTERS)[number];

const fold = (s: string) => s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/đ/g, "d").toLowerCase();

/**
 * History: the proposals already handled, narrowed by a status and by words. Every word must appear (accents and case
 * ignored) in the text `haystack` gives for the item.
 */
export function historyItems(items: InboxItem[], query: string, status: StatusFilter, haystack: (i: InboxItem) => string): InboxItem[] {
  const words = fold(query).split(/\s+/).filter(Boolean);
  return items.filter((i) => {
    if (isOpenStatus(i.block.status)) return false;
    if (status !== "all" && i.block.status !== status) return false;
    if (words.length === 0) return true;
    const text = fold(haystack(i));
    return words.every((w) => text.includes(w));
  });
}

/** One line telling what a proposal is about, for the list. */
export function blockSummary(b: ProposalBlock): string {
  const pick = b.format === "learningReviewer" ? [b.signal, b.newText, b.evidence] : b.fields.map((f) => f.value);
  const first = pick.find((v) => v && v.trim() !== "") ?? "";
  const one = first.replace(/\s+/g, " ").trim();
  return one.length > 110 ? `${one.slice(0, 107)}...` : one;
}
