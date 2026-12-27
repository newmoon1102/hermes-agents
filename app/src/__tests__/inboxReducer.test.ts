import { describe, expect, it } from "vitest";
import { approveDecision, approveLabelKey, inboxReducer, initialInbox, type InboxState } from "../state/inbox";
import { block, doc, preview } from "../test/fixtures";

const withDoc = (): InboxState =>
  inboxReducer(initialInbox, { type: "imported", doc: doc([block({ blockId: "P1" }), block({ blockId: "P2" })]) });

describe("inboxReducer", () => {
  it("import_adds_document", () => {
    const s = withDoc();
    expect(s.docs).toHaveLength(1);
    expect(s.docs[0]).toMatchObject({ docId: "d1", total: 2, pending: 2 });
    expect(s.loaded.d1?.blocks).toHaveLength(2);
  });

  it("approve_updates_status_applied", () => {
    const s = inboxReducer(withDoc(), {
      type: "approved",
      result: { auditId: "a1", blockRef: "d1#P1", status: "applied", targetPath: "t", backupPath: "b", hashBefore: "x", hashAfter: "y" },
    });
    expect(s.loaded.d1!.blocks[0]!.status).toBe("applied");
    expect(s.docs[0]).toMatchObject({ pending: 1, done: 1 });
    expect(s.applyAudit["d1#P1"]).toBe("a1");
  });

  it("reject_updates_status_rejected", () => {
    const s = inboxReducer(withDoc(), { type: "rejected", result: { auditId: "a2", blockRef: "d1#P2", status: "rejected" } });
    expect(s.loaded.d1!.blocks[1]!.status).toBe("rejected");
    expect(s.loaded.d1!.blocks[0]!.status).toBe("pending");
  });

  it("undo_sets_undone_and_forgets_audit", () => {
    let s = inboxReducer(withDoc(), {
      type: "approved",
      result: { auditId: "a1", blockRef: "d1#P1", status: "applied", targetPath: "t", backupPath: "b", hashBefore: "x", hashAfter: "y" },
    });
    s = inboxReducer(s, {
      type: "undone", blockRef: "d1#P1",
      result: { auditId: "a3", blockRef: "d1#P1", status: "undone", targetPath: "t", backupPath: null, hashBefore: null, hashAfter: null },
    });
    expect(s.loaded.d1!.blocks[0]!.status).toBe("undone");
    expect(s.applyAudit["d1#P1"]).toBeUndefined();
  });

  it("invalid_block_cannot_approve", () => {
    const b = block({ blockId: "P1", status: "invalid", applicable: false });
    expect(approveDecision(b, preview(b.blockRef)).allowed).toBe(false);
  });

  it("approve_needs_allowed_preview", () => {
    const b = block({ blockId: "P1" });
    expect(approveDecision(b, null).allowed).toBe(false);
    expect(approveDecision(b, preview(b.blockRef)).allowed).toBe(true);
    const denied = preview(b.blockRef, {
      allowed: false,
      denyReasons: [{ code: "E_READ_ONLY_TARGET", message: "", detail: null }],
    });
    const d = approveDecision(b, denied);
    expect(d.allowed).toBe(false);
    expect(d.reasons[0].code).toBe("E_READ_ONLY_TARGET");
  });

  it("curator_block_approve_label_is_acknowledge", () => {
    const b = block({ blockId: "A1", format: "skillCurator", kind: "merge", applicable: false });
    expect(approveLabelKey(b)).toBe("inbox.acknowledge");
    expect(approveDecision(b, null)).toMatchObject({ allowed: true, acknowledgeOnly: true });
    expect(approveLabelKey(block({ blockId: "P1" }))).toBe("inbox.approve");
  });
});
