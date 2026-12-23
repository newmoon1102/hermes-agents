import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ApprovalCard, showsDiff } from "../components/ApprovalCard";
import type { PendingApproval } from "../state/agent";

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
  it("the session hint says the allowance covers every call of the tool; run_command gets the stronger warning", () => {
    const a = render(<ApprovalCard approval={mk("write_file", "new file")} onDecide={() => undefined} />);
    expect(a.getByRole("status")).toHaveTextContent("mọi lần gọi write_file trong phiên chat hiện tại");
    a.unmount();
    const b = render(<ApprovalCard approval={mk("run_command", "$ ls")} onDecide={() => undefined} />);
    expect(b.getByRole("status")).toHaveTextContent("mọi lệnh shell trong phiên chat hiện tại");
  });
});
