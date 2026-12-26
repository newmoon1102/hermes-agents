import { fireEvent, render, screen, within } from "@testing-library/react";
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
    const actions = ["agent_write", "agent_command", "agent_skill", "agent_memory", "agent_denied", "agent_git", "agent_mcp", "agent_hook", "agent_rewind"] as const;
    installIpc((cmd) => (cmd === "audit_list"
      ? { items: actions.map((a, i) => e(`id${i}`, a, { blockRef: null })), total: 9, path: "p" }
      : null));
    render(<AuditScreen />);
    for (const label of ["Agent ghi tệp", "Agent chạy lệnh", "Agent lưu kỹ năng", "Agent ghi bộ nhớ", "Agent bị từ chối", "Agent dùng git", "Agent dùng GitHub", "Hook đã chạy", "Khôi phục tệp"]) {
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

describe("AuditScreen feed", () => {
  const now = new Date();
  const iso = (daysAgo: number, h: number) => { const d = new Date(now); d.setDate(d.getDate() - daysAgo); d.setHours(h, 5, 9, 0); return d.toISOString(); };
  const feed = [
    e("a1", "agent_write", { blockRef: null, ts: iso(0, 10), targetPath: "C:\\proj\\src\\main.rs" }),
    e("a2", "agent_command", { blockRef: null, ts: iso(0, 9), result: "error", message: "exit 1: npm ERR", targetPath: null }),
    e("a3", "agent_search", { blockRef: null, ts: iso(1, 8), targetPath: null }),
    e("a4", "settings_change", { blockRef: null, ts: iso(5, 8), targetPath: null }),
  ];
  const open = async () => {
    installIpc((cmd) => (cmd === "audit_list" ? { items: feed, total: 4, path: "audit.jsonl" } : null));
    render(<AuditScreen />);
    await screen.findByText("Agent ghi tệp");
  };

  it("groups entries by day, splits the target into file name and folder, and shows the error text on the card", async () => {
    await open();
    const heads = screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent);
    expect(heads.slice(0, 2)).toEqual(["Hôm nay", "Hôm qua"]);
    expect(screen.getByText("main.rs")).toBeInTheDocument();
    expect(screen.getByText(/C:\\proj\\src/)).toBeInTheDocument();
    expect(screen.getByText("exit 1: npm ERR")).toBeInTheDocument();
    expect(screen.getByText(/1 lỗi/)).toBeInTheDocument();
  });

  it("filters by result and by kind, says how many are shown, and shows the empty hint when nothing matches", async () => {
    await open();
    const result = within(screen.getByRole("group", { name: "Lọc theo kết quả" }));
    fireEvent.click(result.getByRole("button", { name: "Lỗi" }));
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.getByText("Agent chạy lệnh")).toBeInTheDocument();
    expect(screen.getByText("Hiện 1 trong 4 bản ghi đã tải")).toBeInTheDocument();
    fireEvent.click(result.getByRole("button", { name: "Tất cả" }));
    const kind = within(screen.getByRole("group", { name: "Lọc theo loại" }));
    fireEvent.click(kind.getByRole("button", { name: "Web" }));
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.getByText("Agent tìm kiếm web")).toBeInTheDocument();
    fireEvent.click(result.getByRole("button", { name: "Lỗi" }));
    expect(screen.queryAllByRole("listitem")).toHaveLength(0);
    expect(screen.getByText(/Không có bản ghi nào khớp bộ lọc/)).toBeInTheDocument();
    expect(kind.getByRole("button", { name: "Web" })).toHaveAttribute("aria-pressed", "true");
  });

  it("shows the detail with labelled fields and the error text", async () => {
    await open();
    fireEvent.click(screen.getAllByRole("button", { name: "Xem chi tiết" })[1]);
    const detail = within(await screen.findByText("Chi tiết").then((h) => h.closest(".audit-detail") as HTMLElement));
    expect(detail.getByText("Agent chạy lệnh")).toBeInTheDocument();
    expect(detail.getByText("exit 1: npm ERR")).toBeInTheDocument();
    expect(detail.getByText("Người thực hiện")).toBeInTheDocument();
    expect(detail.getByText("Mã bản ghi")).toBeInTheDocument();
  });
});
