import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { installIpc } from "../test/ipc";
import { AuditScreen, canUndoEntry } from "../screens/AuditScreen";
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

describe("AuditScreen agent actions", () => {
  it("lists agent_* entries with Vietnamese labels and no undo", async () => {
    const actions = ["agent_write", "agent_command", "agent_skill", "agent_memory", "agent_denied"] as const;
    installIpc((cmd) => (cmd === "audit_list"
      ? { items: actions.map((a, i) => e(`id${i}`, a, { blockRef: null })), total: 5, path: "p" }
      : null));
    render(<AuditScreen />);
    for (const label of ["Agent ghi tệp", "Agent chạy lệnh", "Agent lưu kỹ năng", "Agent ghi bộ nhớ", "Agent bị từ chối"]) {
      expect(await screen.findByText(label)).toBeInTheDocument();
    }
    expect(screen.queryByRole("button", { name: "Hoàn tác" })).toBeNull();
  });
});

describe("AuditScreen detail button", () => {
  it("is an icon button: the name comes from aria-label and title, it shows an icon and no visible text, and it opens the detail", async () => {
    installIpc((cmd) => (cmd === "audit_list" ? { items: [e("id0", "agent_write", { blockRef: null })], total: 1, path: "p" } : null));
    render(<AuditScreen />);
    const btn = await screen.findByRole("button", { name: "Xem chi tiết" });
    expect(btn).toHaveAttribute("title", "Xem chi tiết");
    expect(btn.querySelector("svg")).not.toBeNull();
    expect(btn.textContent?.trim()).toBe("");
    fireEvent.click(btn);
    expect(await screen.findByText("Chi tiết")).toBeInTheDocument();
  });
});
