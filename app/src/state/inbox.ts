import type {
  ApplyPreview, ApplyResult, BlockStatus, CommandError, DecisionResult,
  ProposalBlock, ProposalDocSummary, ProposalDocument,
} from "../api/types";

export interface InboxState {
  docs: ProposalDocSummary[];
  doc: ProposalDocument | null;
  selectedRef: string | null;
  preview: ApplyPreview | null;
  /** blockRef -> auditId of the apply, remembered so Undo works without a lookup. */
  applyAudit: Record<string, string>;
}

export type InboxAction =
  | { type: "setDocs"; docs: ProposalDocSummary[] }
  | { type: "imported"; doc: ProposalDocument }
  | { type: "openDoc"; doc: ProposalDocument }
  | { type: "select"; blockRef: string | null }
  | { type: "previewLoaded"; preview: ApplyPreview }
  | { type: "previewCleared" }
  | { type: "approved"; result: ApplyResult }
  | { type: "rejected"; result: DecisionResult }
  | { type: "undone"; blockRef: string; result: ApplyResult };

export const initialInbox: InboxState = {
  docs: [],
  doc: null,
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
  if (!state.doc) return state;
  const doc: ProposalDocument = {
    ...state.doc,
    blocks: state.doc.blocks.map((b) => (b.blockRef === blockRef ? { ...b, status } : b)),
  };
  return { ...state, doc, docs: upsertSummary(state.docs, doc) };
}

export function inboxReducer(state: InboxState, action: InboxAction): InboxState {
  switch (action.type) {
    case "setDocs":
      return { ...state, docs: action.docs };
    case "imported":
      return {
        ...state,
        doc: action.doc,
        docs: upsertSummary(state.docs, action.doc),
        selectedRef: null,
        preview: null,
      };
    case "openDoc":
      return { ...state, doc: action.doc, selectedRef: null, preview: null };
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
