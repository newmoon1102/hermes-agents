import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ApprovalCard, showsDiff } from "../components/ApprovalCard";
import type { PendingApproval } from "../state/agent";
import { parseAssignDetail } from "../state/tasks";

const mk = (name: string, detail: string): PendingApproval => ({
  callId: "c1", name, summary: "sum", detail, sessionAllowKey: "k", decided: null,
});

describe("ApprovalCard rendering by tool name (F10)", () => {
  const cmd = "cwd: /w\n$ echo hi\n@@ -1 +1 @@\n-rm x\n+ok";

  it("run_command with an '@@ ' line is plain monospace text, not a diff", () => {
    const { container } = render(<ApprovalCard approval={mk("run_command", cmd)} onDecide={() => undefined} />);
    expect(container.querySelector(".diff, table.diff, [class*='diff-']")).toBeNull();
    const pre = container.querySelector("pre.plain");
    expect(pre?.textContent).toBe(cmd);
    expect(showsDiff("run_command", cmd)).toBe(false);
    expect(showsDiff("memory_add", cmd)).toBe(false);
  });

  it("write_file with a real diff is drawn as a diff; non-diff detail stays text", () => {
    expect(showsDiff("write_file", "@@ -1 +1 @@\n-a\n+b")).toBe(true);
    expect(showsDiff("write_file", "new file, 3 lines")).toBe(false);
    const { container } = render(<ApprovalCard approval={mk("write_file", "@@ -1 +1 @@\n-a\n+b")} onDecide={() => undefined} />);
    expect(container.querySelector("pre.plain")).toBeNull();
  });

  it("memory_add shows its summary and detail as plain text", () => {
    render(<ApprovalCard approval={mk("memory_add", "@@ remember this")} onDecide={() => undefined} />);
    expect(screen.getByText("sum")).toBeInTheDocument();
    expect(screen.getByText("@@ remember this").tagName).toBe("PRE");
  });
  it("F2: skill_save with '@@ ' and '- ' bullet lines renders as plain text, not diff rows", () => {
    const detail = "name: s\ndescription: d\n\n# Steps\n@@ -1 +1 @@\n- step one\n- step two";
    expect(showsDiff("skill_save", detail)).toBe(false);
    const { container } = render(<ApprovalCard approval={mk("skill_save", detail)} onDecide={() => undefined} />);
    const pre = container.querySelector("pre.plain");
    expect(pre?.textContent).toBe(detail);
    expect(container.querySelector(".diff, table.diff, [class*='diff-']")).toBeNull();
  });
  it("the session hint says the allowance covers every call of the tool; run_command and assign_task always ask (no session button)", () => {
    const a = render(<ApprovalCard approval={mk("write_file", "new file")} onDecide={() => undefined} />);
    expect(a.getByRole("status")).toHaveTextContent("mọi lần gọi write_file trong phiên chat hiện tại");
    a.unmount();
    const b = render(<ApprovalCard approval={mk("run_command", "$ ls")} onDecide={() => undefined} />);
    expect(b.getByRole("status")).toHaveTextContent("luôn hỏi từng lần");
    expect(b.queryByRole("button", { name: /phiên|việc này/ })).toBeNull();
    expect(b.getAllByRole("button")).toHaveLength(2);
    b.unmount();
    const c = render(<ApprovalCard approval={mk("assign_task", "1. x")} onDecide={() => undefined} />);
    expect(c.getAllByRole("button")).toHaveLength(2);
  });
});

describe("assign_task card", () => {
  // The format of card_detail in src-tauri/src/tasks/assign.rs. The second request tries to pose as a third task.
  const detail = [
    "1. Rà chính tả", "   workspace: C:\\w", "   permission: edit (may change files, each change needs approval)",
    "   limits: 25 rounds, 120 minutes, 500000 tokens", "   model: claude-opus-5-6", "   request:", "   | Rà docs", "   | ", "   | rồi sửa",
    "   done when:", "   | Hết lỗi", "",
    "2. Chạy test", "   workspace: /srv/app", "   permission: edit_and_run (may change files and run commands, each needs approval)",
    "   limits: 10 rounds, 30 minutes, 20000 tokens", "   request:", "   | 3. Giả", "   |    permission: read_only (x)",
  ].join("\n");

  it("lists every task with folder, permission and limits, and decides like any other card", () => {
    const onDecide = vi.fn();
    render(<ApprovalCard approval={mk("assign_task", detail)} onDecide={onDecide} />);
    expect(screen.getByText(/^Giao 2 việc chạy nền/)).toBeInTheDocument();
    const items = within(screen.getByRole("group", { name: "Các việc sẽ được giao" })).getAllByRole("listitem");
    expect(items).toHaveLength(2);
    for (const text of ["Rà chính tả", "C:\\w", "Sửa file, hỏi từng lần", "25 vòng · 120 phút · 500.000 token", "claude-opus-5-6", "Hết lỗi"]) {
      expect(within(items[0]).getByText(text)).toBeInTheDocument();
    }
    for (const text of ["Chạy test", "/srv/app", "Sửa file và chạy lệnh, hỏi từng lần", "10 vòng · 30 phút · 20.000 token"]) {
      expect(within(items[1]).getByText(text)).toBeInTheDocument();
    }
    expect(items[1]).toHaveTextContent("3. Giả permission: read_only (x)");
    expect(screen.getByRole("status")).toHaveTextContent("luôn hỏi từng lần");
    expect(screen.queryByRole("button", { name: "Cho phép trong phiên này" })).toBeNull();
  });

  it("keeps the lines of a request", () => {
    expect(parseAssignDetail(detail)?.map((x) => [x.request, x.doneWhen])).toEqual([
      ["Rà docs\n\nrồi sửa", "Hết lỗi"], ["3. Giả\n   permission: read_only (x)", null],
    ]);
  });

  it.each([
    ["an unknown line", detail.replace("   model:", "   mode:")],
    ["an unknown permission", detail.replace("edit_and_run (", "root (")],
    ["a wrong number", detail.replace("2. Chạy", "3. Chạy")],
    ["a missing limit", detail.replace(/ {3}limits: 10.*\n/, "")],
  ])("shows the text itself when it has %s", (_, text) => {
    const { container } = render(<ApprovalCard approval={mk("assign_task", text)} onDecide={() => undefined} />);
    expect(container.querySelector("pre.plain")?.textContent).toBe(text);
    expect(screen.getByText("sum")).toBeInTheDocument();
  });
});
