import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { StepGroup, formatElapsed } from "../components/StepGroup";
import type { PendingApproval, ToolItem } from "../state/agent";

const tool = (id: number, over: Partial<ToolItem> = {}): ToolItem => ({
  kind: "tool", id, callId: `c${id}`, name: "run_command", input: { command: `grep -rn foo src/Sidebar.tsx` },
  phase: "done", output: "ok", isError: false, ...over,
});
const show = (tools: ToolItem[], approvals: Record<string, PendingApproval> = {}, onApprove = vi.fn()) =>
  render(<StepGroup tools={tools} approvals={approvals} onApprove={onApprove} />);

afterEach(() => vi.useRealTimers());

describe("formatElapsed", () => {
  it("writes seconds, minutes and hours", () => {
    expect([0, 12_000, 59_999, 286_000, 3_720_000].map(formatElapsed)).toEqual(["0s", "12s", "59s", "4m 46s", "1h 02m"]);
  });
});

describe("StepGroup", () => {
  it("is one folded line while a step runs: spinner, what runs, elapsed time; a click lists the steps", () => {
    vi.useFakeTimers();
    show([tool(1), tool(2, { phase: "running", output: null })]);
    const head = screen.getByRole("button", { name: /Đang chạy lệnh 0s/ });
    expect(head).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("list")).toBeNull();
    act(() => { vi.advanceTimersByTime(286_000); });
    expect(head).toHaveTextContent("Đang chạy lệnh");
    expect(head).toHaveTextContent("4m 46s");
    fireEvent.click(head);
    const rows = within(screen.getByRole("list", { name: "Công cụ đã dùng" })).getAllByRole("listitem");
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("Đã chạy");
    expect(rows[1]).toHaveTextContent("Đang chạy");
    fireEvent.click(head);
    expect(screen.queryByRole("list")).toBeNull();
  });

  it("summarises a finished group, counts failures in red, and keeps the final time", () => {
    vi.useFakeTimers();
    const { rerender } = show([tool(1, { phase: "running", output: null })]);
    act(() => { vi.advanceTimersByTime(65_000); });
    rerender(<StepGroup tools={[tool(1, { phase: "error", isError: true, output: "boom" }), tool(2)]} approvals={{}} onApprove={vi.fn()} />);
    const head = screen.getByRole("button", { name: /Đã chạy 2 bước/ });
    expect(head).toHaveTextContent("1 thất bại");
    expect(head).toHaveTextContent("1m 05s");
    act(() => { vi.advanceTimersByTime(60_000); });
    expect(head).toHaveTextContent("1m 05s"); // stopped
    fireEvent.click(head);
    const first = screen.getAllByRole("listitem")[0];
    expect(first.querySelector(".step-failed")).toHaveTextContent("thất bại");
  });

  it("shows no time for steps that were never seen running (a saved session) and opens a step to its input and output", () => {
    show([tool(1)]);
    const head = screen.getByRole("button", { name: /Đã chạy 1 bước/ });
    expect(head.querySelector(".step-time")).toBeNull();
    fireEvent.click(head);
    const row = screen.getByRole("button", { name: /run_command: Mở rộng/ });
    expect(row).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(row);
    expect(screen.getByText("Đầu vào")).toBeInTheDocument();
    expect(screen.getByText("Kết quả")).toBeInTheDocument();
  });

  it("never folds an approval request away: the card is visible while the group is closed", () => {
    const ap: PendingApproval = { callId: "c1", name: "run_command", summary: "Chạy grep", detail: null, sessionAllowKey: "k", decided: null } as PendingApproval;
    show([tool(1, { phase: "awaitingApproval", output: null })], { c1: ap });
    expect(screen.getByRole("button", { name: /Chờ duyệt: lệnh/ })).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText("Chạy grep")).toBeInTheDocument();
  });
});
