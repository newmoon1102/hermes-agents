import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ApprovalCard } from "../components/ApprovalCard";
import { ToolCard } from "../components/ToolCard";
import { ChatScreen } from "../screens/ChatScreen";
import { SettingsScreen } from "../screens/SettingsScreen";
import { agentReducer, initialAgentState, type AgentAction, type AgentState, type PendingApproval, type ToolItem } from "../state/agent";
import { validateSettings } from "../state/settings";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const R = "run-1";
const run = (actions: AgentAction[], from: AgentState = initialAgentState) => actions.reduce(agentReducer, from);
const started: AgentAction[] = [{ type: "sending", text: "hi" }, { type: "runStarted", runId: R, sessionId: "s1" }];
const ctx = (state: "ok" | "clearing" | "compacting" | "compacted", used: number, runId = R, note: string | null = null): AgentAction => ({
  type: "context", event: { runId, usedTokens: used, budgetTokens: 100000, state, note },
});
const todos = (items: Array<[string, "pending" | "inProgress" | "completed"]>, runId = R): AgentAction => ({
  type: "todos", event: { runId, items: items.map(([id, status]) => ({ id, content: `việc ${id}`, status })) },
});

describe("agent reducer: context and todos", () => {
  it("context goes ok -> compacting -> compacted", () => {
    let s = run([...started, ctx("ok", 50000)]);
    expect(s.context).toEqual({ usedTokens: 50000, budgetTokens: 100000, state: "ok", note: null });
    s = run([ctx("compacting", 110000)], s);
    expect(s.context?.state).toBe("compacting");
    s = run([ctx("compacted", 20000, R, "đã tóm tắt")], s);
    expect(s.context).toEqual({ usedTokens: 20000, budgetTokens: 100000, state: "compacted", note: "đã tóm tắt" });
  });

  it("todos replace the whole list", () => {
    let s = run([...started, todos([["1", "inProgress"], ["2", "pending"]])]);
    expect(s.todos.map((i) => i.id)).toEqual(["1", "2"]);
    s = run([todos([["3", "completed"]])], s);
    expect(s.todos).toEqual([{ id: "3", content: "việc 3", status: "completed" }]);
  });

  it("loading a session sets todos from the view; newChat clears", () => {
    const s = run([{
      type: "loadHistory",
      view: { id: "s9", title: "t", createdAt: "a", updatedAt: "b", model: "m", items: [], todos: [{ id: "a", content: "x", status: "completed" }] },
    }]);
    expect(s.todos).toHaveLength(1);
    expect(run([{ type: "newChat" }], s).todos).toEqual([]);
  });

  it("ignores context and todos events of another run", () => {
    const s = run([...started, ctx("ok", 1, "other"), todos([["1", "pending"]], "other")]);
    expect(s.context).toBeNull();
    expect(s.todos).toEqual([]);
  });
});

const fire = (name: string, payload: unknown) => act(async () => { await emit(name, payload); });

async function startChat() {
  installIpc((cmd) => {
    if (cmd === "sessions_list") return [];
    if (cmd === "agent_send") return { runId: R, sessionId: "s1" };
    return null;
  });
  render(<ChatScreen />);
  await new Promise((r) => setTimeout(r, 20));
  fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "go" } });
  fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Dừng" })).toBeInTheDocument());
}

describe("ChatScreen: context meter, banner, todo panel", () => {
  it("renders the meter with percent and clamps the bar above 100%", async () => {
    await startChat();
    expect(screen.queryByTestId("context-meter")).toBeNull();
    await fire("agent:context", { runId: R, usedTokens: 42000, budgetTokens: 100000, state: "ok", note: null });
    const bar = await screen.findByRole("progressbar");
    expect(bar).toHaveAttribute("aria-valuenow", "42");
    expect(screen.getByText(/42% ngữ cảnh/)).toBeInTheDocument();
    expect(screen.queryByTestId("context-banner")).toBeNull();
    await fire("agent:context", { runId: R, usedTokens: 150000, budgetTokens: 100000, state: "ok", note: null });
    await waitFor(() => expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "100"));
    expect(screen.getByText(/150% ngữ cảnh/)).toBeInTheDocument();
    expect((bar.firstChild as HTMLElement).style.width).toBe("100%");
  });

  it("shows a banner while clearing/compacting/compacted", async () => {
    await startChat();
    await fire("agent:context", { runId: R, usedTokens: 70000, budgetTokens: 100000, state: "compacting", note: "ghi chú <b>x</b>" });
    const banner = await screen.findByTestId("context-banner");
    expect(banner.textContent).toContain("Đang tóm tắt");
    expect(banner.textContent).toContain("ghi chú <b>x</b>");
    expect(banner.querySelector("b")).toBeNull();
    await fire("agent:context", { runId: R, usedTokens: 20000, budgetTokens: 100000, state: "compacted", note: null });
    await waitFor(() => expect(screen.getByTestId("context-banner").textContent).toContain("Đã tóm tắt"));
  });

  it("todo panel is absent when empty, shows statuses as text, and collapses", async () => {
    await startChat();
    expect(screen.queryByTestId("todo-panel")).toBeNull();
    await fire("agent:todos", { runId: R, items: [
      { id: "1", content: "đọc mã", status: "completed" },
      { id: "2", content: "sửa lỗi", status: "inProgress" },
      { id: "3", content: "chạy test", status: "pending" },
    ] });
    expect(await screen.findByText("đọc mã")).toBeInTheDocument();
    const active = screen.getByText("sửa lỗi").closest("li");
    expect(active).toHaveAttribute("data-status", "inProgress");
    expect(active).toHaveTextContent("Đang làm");
    expect(screen.getByText("đọc mã").closest("li")).toHaveTextContent("Đã xong");
    expect(screen.getByText("chạy test").closest("li")).toHaveTextContent("Chờ làm");
    fireEvent.click(screen.getByRole("button", { name: "Thu gọn danh sách việc" }));
    expect(screen.queryByText("sửa lỗi")).toBeNull();
    await fire("agent:todos", { runId: R, items: [] });
    await waitFor(() => expect(screen.queryByTestId("todo-panel")).toBeNull());
  });
});

const mk = (name: string, summary: string, detail: string | null): PendingApproval => ({
  callId: "c1", name, summary, detail, sessionAllowKey: "k", decided: null,
});
const toolItem = (name: string, input: unknown): ToolItem => ({
  kind: "tool", id: 1, callId: "t1", name, input, phase: "done", output: "ok", isError: false,
});

describe("ToolCard / ApprovalCard for new tools", () => {
  it("multi_edit approval renders as a diff", () => {
    const { container } = render(
      <ApprovalCard approval={mk("multi_edit", "Edit a.txt", "@@ -1,2 +1,2 @@\n-a\n+b\n c")} onDecide={() => undefined} />,
    );
    expect(container.querySelector(".diff")).not.toBeNull();
    expect(container.querySelector("pre.plain")).toBeNull();
  });

  it("web_fetch approval shows the URL as plain text, never as a diff", () => {
    const url = "https://example.com/a?x=%0A@@ -1 +1 @@";
    const detail = `${url}\n@@ -1 +1 @@\n-a\n+b`;
    const { container } = render(<ApprovalCard approval={mk("web_fetch", `Fetch ${url}`, detail)} onDecide={() => undefined} />);
    expect(container.querySelector(".diff")).toBeNull();
    expect(container.querySelector("pre.plain")?.textContent).toBe(detail);
    expect(container.querySelector(".approval-url")?.textContent).toBe(`Fetch ${url}`);
    expect(container.querySelector("a")).toBeNull();
  });

  it("tool cards summarise multi_edit, web_fetch, glob_files and todo_write", () => {
    const { rerender } = render(<ul><ToolCard tool={toolItem("multi_edit", { path: "a.ts", edits: [{}, {}, {}] })} /></ul>);
    expect(screen.getByText(/a\.ts \(3 chỉnh sửa\)/)).toBeInTheDocument();
    rerender(<ul><ToolCard tool={toolItem("web_fetch", { url: "https://example.com/x" })} /></ul>);
    expect(screen.getByText("https://example.com/x")).toBeInTheDocument();
    rerender(<ul><ToolCard tool={toolItem("glob_files", { pattern: "**/*.rs" })} /></ul>);
    expect(screen.getByText("**/*.rs")).toBeInTheDocument();
    rerender(<ul><ToolCard tool={toolItem("git_info", { action: "diff" })} /></ul>);
    expect(screen.getByText("diff")).toBeInTheDocument();
    rerender(<ul><ToolCard tool={toolItem("git_commit", { files: ["a.rs", "b.rs"], message: "Sửa lỗi A\n\nChi tiết" })} /></ul>);
    expect(screen.getByText("2 tệp: Sửa lỗi A")).toBeInTheDocument();
    rerender(<ul><ToolCard tool={toolItem("git_branch", { name: "feature/x" })} /></ul>);
    expect(screen.getByText("feature/x")).toBeInTheDocument();
    rerender(<ul><ToolCard tool={toolItem("todo_write", { todos: [{}, {}] })} /></ul>);
    expect(screen.getByText("2 mục việc")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /todo_write/ })).toHaveAttribute("aria-expanded", "false");
  });
});

describe("Settings: context budget and web fetch", () => {
  it("validates contextBudgetTokens bounds", () => {
    const base = defaultSettings();
    expect(validateSettings(base)).toEqual({});
    expect(validateSettings({ ...base, contextBudgetTokens: 19999 }).contextBudgetTokens).toBe("settings.invalidRange");
    expect(validateSettings({ ...base, contextBudgetTokens: 900001 }).contextBudgetTokens).toBe("settings.invalidRange");
    expect(validateSettings({ ...base, contextBudgetTokens: 20000 })).toEqual({});
    expect(validateSettings({ ...base, contextBudgetTokens: 900000 })).toEqual({});
    expect(validateSettings({ ...base, contextBudgetTokens: NaN }).contextBudgetTokens).toBe("settings.invalidNumber");
  });

  function ipc() {
    return installIpc((cmd, args) => {
      switch (cmd) {
        case "settings_get": return defaultSettings();
        case "settings_save": return (args as { settings: unknown }).settings;
        case "secret_status": return { anthropicKey: { present: true, storage: "env" } };
        default: return null;
      }
    });
  }

  it("blocks save on an out-of-range budget, then saves the new payload", async () => {
    const h = ipc();
    render(<SettingsScreen onSaved={() => undefined} />);
    const budget = await screen.findByLabelText(/Ngân sách ngữ cảnh/);
    expect(budget).toHaveValue(150000);
    fireEvent.change(budget, { target: { value: "100" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    expect(await screen.findByText(/ngoài khoảng cho phép \(20000–900000\)/)).toBeInTheDocument();
    expect(h.count("settings_save")).toBe(0);

    fireEvent.change(budget, { target: { value: "200000" } });
    fireEvent.click(screen.getByLabelText(/Cho phép agent tải nội dung trang web/));
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(h.count("settings_save")).toBe(1));
    const saved = (h.last("settings_save")?.args as { settings: { contextBudgetTokens: number; webFetchEnabled: boolean } }).settings;
    expect(saved.contextBudgetTokens).toBe(200000);
    expect(saved.webFetchEnabled).toBe(false);
  });
});

describe("T9 r2 F4/F5: banner reset, skipped note, summary history", () => {
  const done: AgentAction = { type: "done", event: { runId: R, sessionId: "s1", stopReason: "end_turn", rounds: 1, usage: null } };
  it("clearing/compacting banner state is settled when the run is done or errors", () => {
    let s = run([...started, ctx("clearing", 70000, R, "x"), done]);
    expect(s.context).toEqual({ usedTokens: 70000, budgetTokens: 100000, state: "ok", note: null });
    s = run([...started, ctx("compacting", 80000), { type: "error", event: { runId: R, error: { code: "x", message: "m" } as never } }]);
    expect(s.context?.state).toBe("ok");
    s = run([...started, ctx("compacted", 20000), done]);
    expect(s.context?.state).toBe("compacted");
  });
  it("skipped note is shown as a quiet line, ok without note shows nothing", async () => {
    await startChat();
    await fire("agent:context", { runId: R, usedTokens: 90000, budgetTokens: 100000, state: "ok", note: "Compaction skipped: <b>x</b>" });
    const el = await screen.findByTestId("context-skipped");
    expect(el.textContent).toContain("Compaction skipped: <b>x</b>");
    expect(el.querySelector("b")).toBeNull();
    expect(screen.queryByTestId("context-banner")).toBeNull();
  });
  it("history kind summary is a collapsed plain-text note, not a user bubble", () => {
    const s = run([{
      type: "loadHistory",
      view: { id: "s9", title: "t", createdAt: "", updatedAt: "", model: "m", todos: [], items: [
        { role: "user", text: "<b>tóm tắt</b>", tools: [], kind: "summary" },
        { role: "user", text: "hỏi", tools: [] },
      ] },
    }]);
    expect(s.items.map((i) => i.kind)).toEqual(["summary", "user"]);
  });
  it("ChatScreen renders a summary as a collapsed details note with plain text", async () => {
    installIpc((cmd) => {
      if (cmd === "sessions_list") return [{ id: "s9", title: "Old", createdAt: "a", updatedAt: "b", model: "m", messageCount: 2 }];
      if (cmd === "session_get") return {
        id: "s9", title: "Old", createdAt: "a", updatedAt: "b", model: "m", todos: [],
        items: [{ role: "user", text: "<b>tóm tắt</b>", tools: [], kind: "summary" }, { role: "assistant", text: "trả lời", tools: [] }],
      };
      return null;
    });
    render(<ChatScreen />);
    await screen.findByRole("option", { name: "Old" });
    fireEvent.change(screen.getByLabelText("Chọn phiên"), { target: { value: "s9" } });
    const note = await screen.findByTestId("summary-note");
    expect(note.tagName).toBe("DETAILS");
    expect((note as HTMLDetailsElement).open).toBe(false);
    expect(note.textContent).toContain("Tóm tắt cuộc trò chuyện trước đó");
    expect(note.textContent).toContain("<b>tóm tắt</b>");
    expect(note.querySelector("b")).toBeNull();
    expect(note.className).not.toContain("msg-user");
  });
});
