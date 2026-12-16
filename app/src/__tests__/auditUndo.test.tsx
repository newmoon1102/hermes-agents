import { describe, expect, it } from "vitest";
import { canUndoEntry } from "../screens/AuditScreen";
import type { AuditEntry } from "../api/types";

const e = (id: string, action: AuditEntry["action"], over: Partial<AuditEntry> = {}): AuditEntry =>
  ({ id, ts: "t", actor: "u", action, blockRef: "d1#P1", result: "ok", ...over }) as AuditEntry;

describe("canUndoEntry", () => {
  it("offers undo for a successful apply", () => {
    expect(canUndoEntry([e("a", "apply"), e("i", "apply_intent")], 0)).toBe(true);
  });
  it("offers undo for an orphan apply_intent (apply entry never written)", () => {
    expect(canUndoEntry([e("i", "apply_intent")], 0)).toBe(true);
  });
  it("hides undo for an intent that has a later apply / failure / undo", () => {
    for (const later of ["apply", "apply_failed", "undo"] as const) {
      expect(canUndoEntry([e("l", later), e("i", "apply_intent")], 1)).toBe(false);
    }
  });
  it("an entry for another block does not supersede the intent", () => {
    expect(canUndoEntry([e("x", "apply", { blockRef: "d1#P2" }), e("i", "apply_intent")], 1)).toBe(true);
  });
  it("hides undo for failed results and other actions", () => {
    expect(canUndoEntry([e("i", "apply_intent", { result: "error" })], 0)).toBe(false);
    expect(canUndoEntry([e("r", "reject")], 0)).toBe(false);
  });
});
