import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";
import type { AgentApprovalEvent, AppSettings, SessionView, TaskRecord, TaskUpdateEvent, ViewTool } from "../api/types";
import type { ChatItem } from "../state/agent";
import { changedFiles, elapsedText, reasonText } from "../state/tasks";
import { defaultSettings, task } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const R = "run-9";
const DIFF = "@@ -1 +1 @@\n-Cai dat\n+Cài đặt";
const approval: AgentApprovalEvent = { runId: R, callId: "c9", name: "edit_file", summary: "Sửa a.md", detail: DIFF, sessionAllowKey: "k" };
const waiting = (over: Partial<TaskRecord> = {}) => task("w", {
  status: "waiting", runId: R, rounds: 9, tokensIn: 50000, tokensOut: 2000, request: "Rà chính tả", doneWhen: "Hết lỗi",
  startedAt: new Date(Date.now() - 7 * 60_000).toISOString(),
  waiting: { kind: "approval", callId: "c9", summary: "Sửa a.md", event: approval }, ...over,
});
const running = (over: Partial<TaskRecord> = {}) => waiting({ status: "running", waiting: null, ...over });
const done = (over: Partial<TaskRecord> = {}) => running({
  status: "done", stopReason: "end_turn", finalText: "Đã sửa <b>2</b> lỗi.", finishedAt: new Date().toISOString(), ...over,
});
const call = (callId: string, name: string, input: unknown, isError = false): ViewTool => ({ callId, name, input, output: "ok", isError });
const session = (tools: ViewTool[], text = "Bước đã lưu"): SessionView => ({
  id: "task-w", title: "t", createdAt: "a", updatedAt: "b", model: "m", todos: [], items: [{ role: "assistant", text, tools }],
});

function backend(first: TaskRecord, opts: { settings?: AppSettings; over?: (cmd: string, args?: Record<string, unknown>) => unknown } = {}) {
  let record = first;
  const change = (p: Partial<TaskRecord>) => (record = { ...record, ...p });
  const ipc = installIpc((cmd, args) => {
    const own = opts.over?.(cmd, args);
    if (own !== undefined) return own;
    switch (cmd) {
      case "settings_get": return opts.settings ?? defaultSettings();
      case "sessions_list": case "skills_list": return [];
      case "task_list": return record.archived ? [] : [record];
      case "task_get": return record;
      case "task_stop": return change({ status: "stopped", waiting: null, stopReason: "user" });
      case "task_submit": return change({ status: "queued", runId: null, startedAt: null, finishedAt: null });
      case "task_archive": return change({ archived: true });
      case "session_get": return session([]);
      case "agent_approve": case "agent_answer": return true;
      default: return null;
    }
  });
  return { ...ipc, change };
}

const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
const fire = (name: string, payload: unknown) => act(async () => { await emit(name, payload); });
const update = (over: Partial<TaskUpdateEvent>) => fire("task:update", { id: "w", status: "running", rounds: 9, tokensIn: 0, tokensOut: 0, runId: R, ...over });
const timeline = () => within(screen.getByRole("group", { name: "Dòng thời gian: Việc w" }));
const card = () => screen.findByRole("group", { name: /Agent xin phép thực hiện/ });

async function open(first: TaskRecord, opts?: Parameters<typeof backend>[1]) {
  const ipc = backend(first, opts);
  render(<App />);
  fireEvent.click(within(await screen.findByRole("navigation")).getByRole("button", { name: /^\S*\s*Giao việc/ }));
  fireEvent.click(await screen.findByRole("button", { name: /^(Mở|Xem và duyệt|Trả lời): Việc w$/ }));
  await waitFor(() => expect(ipc.count("session_get")).toBeGreaterThan(0));
  return ipc;
}

describe("A waiting task", () => {
  it("shows the full approval card from waiting.event, and approves with the task's runId", async () => {
    const ipc = await open(waiting());
    const c = within(await card());
    expect(c.getByText("edit_file")).toBeInTheDocument();
    expect(c.getByText("Cài đặt")).toBeInTheDocument();
    expect(c.getByText("Cai dat")).toBeInTheDocument();
    expect(c.getAllByRole("button").map((b) => b.textContent)).toEqual(["Cho phép một lần", "Cho phép trong việc này", "Từ chối"]);
    expect(c.getByRole("status")).not.toHaveTextContent("phiên chat");
    expect(ipc.last("session_get")?.args).toEqual({ sessionId: "task-w" });
    fireEvent.click(c.getByRole("button", { name: "Cho phép một lần" }));
    await waitFor(() => expect(ipc.last("agent_approve")?.args).toEqual({ runId: R, callId: "c9", decision: "once" }));
  });

  it.each([["Từ chối", "deny"], ["Cho phép trong việc này", "session"]])("sends %s as %s", async (label, decision) => {
    const ipc = await open(waiting());
    fireEvent.click(within(await card()).getByRole("button", { name: label }));
    await waitFor(() => expect(ipc.last("agent_approve")?.args).toEqual({ runId: R, callId: "c9", decision }));
  });

  it("shows a question with its options and answers with the runId", async () => {
    const ipc = await open(waiting({
      waiting: { kind: "question", callId: "q1", summary: "Gộp?", event: { runId: R, callId: "q1", question: "Gộp hai file?", options: ["Có", "Không"] } },
    }));
    const q = within(await screen.findByRole("group", { name: "Agent hỏi bạn" }));
    expect(q.getByText("Gộp hai file?")).toBeInTheDocument();
    fireEvent.click(q.getByRole("button", { name: "Có" }));
    await waitFor(() => expect(ipc.last("agent_answer")?.args).toEqual({ runId: R, callId: "q1", answer: "Có" }));
  });

  it("explains the wait, and says so when the card could not be kept", async () => {
    await open(waiting({ waiting: { kind: "approval", callId: "c9", summary: "Sửa a.md", event: null } }));
    const info = within(screen.getByRole("complementary", { name: "Thông tin việc" }));
    expect(info.getByText("Cần duyệt: Sửa a.md")).toBeInTheDocument();
    expect(info.getByText(/vẫn tính vào giới hạn 120 phút/)).toBeInTheDocument();
    expect(await info.findByRole("alert")).toHaveTextContent("quá lớn để hiện lại");
    expect(screen.queryByRole("button", { name: "Cho phép một lần" })).toBeNull();
  });

  it("takes the card from the record when its event was missed, without bringing a decided one back", async () => {
    const ipc = await open(running());
    await screen.findByText("Bước đã lưu");
    ipc.change({ status: "waiting", waiting: waiting().waiting });
    await update({ status: "waiting", waiting: waiting().waiting });
    fireEvent.click(await within(await card()).findByRole("button", { name: "Cho phép một lần" }));
    await fire("agent:tool", { runId: R, callId: "c9", name: "edit_file", phase: "running", input: { path: "a.md" }, output: null, isError: false });
    await act(async () => { await new Promise((r) => setTimeout(r, 700)); }); // the record still says "waiting"
    expect(screen.queryByRole("button", { name: "Cho phép một lần" })).toBeNull();
  });
});

describe("The cache badge", () => {
  const badge = () => screen.queryByText(/^Bộ nhớ đệm:/);

  it("shows the hit rate of the record and follows task:update", async () => {
    await open(running({ tokensIn: 15000, cacheRead: 12300, cacheCreated: 1200 }));
    expect(badge()).toHaveTextContent("Bộ nhớ đệm: 82% trúng");
    expect(badge()).toHaveAttribute("title", "Bộ nhớ đệm: 82% trúng (12.3k / 15.0k token đầu vào), ghi mới 1.2k");
    await update({ tokensIn: 20000, cacheRead: 18000, cacheCreated: 1200 });
    expect(badge()).toHaveTextContent("90% trúng");
    await update({ tokensIn: 20000, cacheRead: undefined, cacheCreated: undefined }); // no cache fields (old record): hidden
    expect(badge()).toBeNull();
  });

  it("is hidden while there are no input tokens", async () => {
    await open(running({ tokensIn: 0, tokensOut: 0 }));
    expect(badge()).toBeNull();
  });

  it("also shows for a finished task on the CLI backend", async () => {
    await open(done({ tokensIn: 1000, cacheRead: 500 }), { settings: defaultSettings({ backend: "claudeCode" }) });
    expect(badge()).toHaveTextContent("50% trúng");
  });
});

describe("A running task", () => {
  it("shows its facts, follows live events, and cannot be continued in Chat", async () => {
    await open(running());
    expect(screen.getByRole("heading", { level: 1, name: "Việc w" })).toBeInTheDocument();
    expect(within(screen.getByRole("list", { name: "Cấu hình và tiến độ" })).getAllByRole("listitem").map((x) => x.textContent)).toEqual([
      "Thư mục: w", "Model: claude-opus-5-5", "Quyền: Sửa file, hỏi từng lần", "Vòng 9/25", "Đã chạy 7 phút", "52k/500k token",
    ]);
    expect(screen.getByText("Rà chính tả")).toBeInTheDocument();
    expect(screen.getByText("Hết lỗi")).toBeInTheDocument();
    await screen.findByText("Bước đã lưu");
    await fire("agent:delta", { runId: R, seq: 1, text: "đang đọc" });
    await fire("agent:delta", { runId: "other", seq: 2, text: "việc khác" });
    expect(timeline().getByText("đang đọc")).toBeInTheDocument();
    expect(timeline().queryByText("việc khác")).toBeNull();
    const chat = screen.getByRole("button", { name: "Tiếp tục trong Chat" });
    expect(chat).toBeDisabled();
    expect(chat).toHaveAccessibleDescription(/khi việc đã kết thúc/);
    expect(screen.queryByRole("button", { name: "Lưu trữ" })).toBeNull();
  });

  it("reads the saved session and shows the report when task:update reports the end", async () => {
    const ipc = await open(running());
    await screen.findByText("Bước đã lưu");
    const before = ipc.count("session_get");
    ipc.change(done());
    await update({ status: "done", stopReason: "end_turn" });
    expect(await screen.findByText("Đã sửa <b>2</b> lỗi.")).toBeInTheDocument();
    expect(ipc.count("session_get")).toBe(before + 1);
    expect(screen.getByRole("button", { name: "Tiếp tục trong Chat" })).toBeEnabled();
  });

  it("stops with task_stop", async () => {
    const ipc = await open(running());
    click("Dừng");
    expect(await screen.findByText("Bạn đã dừng việc này.")).toBeInTheDocument();
    expect(ipc.last("task_stop")?.args).toEqual({ id: "w" });
    expect(screen.queryByRole("button", { name: "Dừng" })).toBeNull();
  });

  it("follows the new run after running again", async () => {
    const ipc = await open(done());
    click("Chạy lại");
    await waitFor(() => expect(screen.getByRole("button", { name: "Dừng" })).toBeInTheDocument());
    expect(ipc.last("task_submit")?.args).toEqual({ id: "w" });
    ipc.change({ status: "running", runId: "run-10" });
    const before = ipc.count("session_get");
    await update({ status: "running", runId: "run-10" });
    await waitFor(() => expect(ipc.count("session_get")).toBe(before + 1));
    await fire("agent:delta", { runId: "run-10", seq: 1, text: "lượt mới" });
    expect(await timeline().findByText("lượt mới")).toBeInTheDocument();
  });

  it("says that a queued task has not started", async () => {
    await open(waiting({ status: "queued", waiting: null, runId: null, startedAt: null }), {
      over: (cmd) => { if (cmd === "session_get") throw { code: "E_NOT_FOUND", message: "none", detail: null }; },
    });
    expect(timeline().getByText(/trong hàng đợi/)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("A finished task", () => {
  const tools = [
    call("1", "write_file", { path: "C:\\w\\docs\\a.md" }), call("2", "edit_file", { path: "docs/a.md" }),
    call("3", "multi_edit", { path: "b.md" }), call("4", "edit_file", { path: "denied.md" }, true), call("5", "read_file", { path: "r.md" }),
  ];

  it("shows the report as text, the saved timeline and the derived files", async () => {
    await open(done(), { over: (cmd) => (cmd === "session_get" ? session(tools) : undefined) });
    expect(screen.getByRole("region", { name: "Báo cáo cuối" })).toHaveTextContent("Đã sửa <b>2</b> lỗi.");
    expect(await timeline().findByText("Bước đã lưu")).toBeInTheDocument();
    fireEvent.click(timeline().getByRole("button", { name: /Xem các bước xử lý/ }));
    expect(timeline().getByRole("button", { name: /^read_file/ })).toBeInTheDocument();
    const files = within(screen.getByRole("region", { name: "Tệp đã đổi (2)" }));
    expect(files.getAllByRole("listitem").map((x) => x.textContent)).toEqual(["docs/a.md", "b.md"]);
    expect(files.getByText("Suy ra từ các lệnh ghi, không gồm file bị lệnh shell đổi.")).toBeInTheDocument();
  });

  it("opens its session in Chat", async () => {
    const ipc = await open(done());
    const before = ipc.count("session_get");
    click("Tiếp tục trong Chat");
    expect(await screen.findByRole("heading", { level: 1, name: "Trò chuyện" })).toBeVisible();
    await waitFor(() => expect(ipc.count("session_get")).toBe(before + 1));
    expect(ipc.last("session_get")?.args).toEqual({ sessionId: "task-w" });
    expect(screen.queryByRole("heading", { level: 1, name: "Việc w" })).toBeNull();
  });

  it("goes back to the list after archiving", async () => {
    const ipc = await open(done());
    click("Lưu trữ");
    expect(await screen.findByText("Đã lưu trữ “Việc w”.")).toBeInTheDocument();
    expect(ipc.last("task_archive")?.args).toEqual({ id: "w" });
    expect(screen.getByRole("heading", { level: 1, name: "Giao việc" })).toBeInTheDocument();
  });

  it("returns the focus to the card, and the navigation leads to the list", async () => {
    await open(done());
    expect(screen.getByRole("group", { name: "Dòng thời gian: Việc w" })).toHaveFocus();
    click("Quay lại danh sách việc");
    const opener = screen.getByRole("button", { name: "Mở: Việc w" });
    expect(opener).toHaveFocus();
    fireEvent.click(opener);
    fireEvent.click(within(screen.getByRole("navigation")).getByRole("button", { name: /Giao việc/ }));
    expect(screen.getByRole("button", { name: "Mở: Việc w" })).toBeInTheDocument();
  });

  it("shows a refused action and a failed load with a retry", async () => {
    let fail = true;
    await open(done({ finalText: null, stopReason: "error:max_tokens", status: "failed" }), {
      over: (cmd) => {
        if (cmd === "session_get" && fail) throw { code: "E_IO", message: "hỏng", detail: null };
        if (cmd === "task_submit") throw { code: "E_CONFIG", message: "x", detail: "workspace_not_allowed" };
      },
    });
    expect(screen.getByText(/bị cắt giữa chừng/)).toBeInTheDocument();
    expect(screen.getByText(/không có báo cáo cuối/)).toBeInTheDocument();
    const retry = await screen.findByRole("button", { name: "Thử lại" });
    fail = false;
    fireEvent.click(retry);
    expect(await screen.findByText("Bước đã lưu")).toBeInTheDocument();
    click("Chạy lại");
    expect(await screen.findByRole("alert")).toHaveTextContent("không còn trong danh sách được phép");
  });
});

describe("With the Claude Code CLI backend", () => {
  const settings = defaultSettings({ backend: "claudeCode" });

  it("shows the notice and no waiting UI while the task runs, and stops it", async () => {
    const ipc = await open(running({ rounds: 0, tokensIn: 0, tokensOut: 0 }), { settings });
    expect(screen.getByRole("note")).toHaveTextContent(/đều chờ bạn duyệt/);
    expect(within(screen.getByRole("list", { name: "Cấu hình và tiến độ" })).getAllByRole("listitem").map((x) => x.textContent))
      .toEqual(["Thư mục: w", "Quyền: Sửa file, hỏi từng lần", "Đã chạy 7 phút"]);
    await screen.findByText("Bước đã lưu");
    await fire("agent:tool", { runId: R, callId: "t1", name: "Edit", phase: "done", input: { file_path: "C:\\w\\a.md" }, output: "ok", isError: false });
    expect(await screen.findByRole("region", { name: "Tệp đã đổi (1)" })).toHaveTextContent("a.md");
    expect(screen.queryByRole("group", { name: /Agent xin phép thực hiện|Agent hỏi bạn/ })).toBeNull();
    expect(screen.queryByRole("region", { name: "Việc đang chờ bạn" })).toBeNull();
    click("Dừng");
    expect(await screen.findByText("Bạn đã dừng việc này.")).toBeInTheDocument();
    expect(ipc.last("task_stop")?.args).toEqual({ id: "w" });
  });

  it("shows the report, the saved timeline and the files of the CLI's Edit and Write calls", async () => {
    await open(done(), {
      settings,
      over: (cmd) => (cmd === "session_get" ? session([
        call("1", "Edit", { file_path: "C:\\w\\docs\\a.md" }), call("2", "Write", { file_path: "C:\\w\\b.md" }), call("3", "Read", { file_path: "C:\\w\\r.md" }),
      ]) : undefined),
    });
    expect(screen.getByRole("region", { name: "Báo cáo cuối" })).toHaveTextContent("Đã sửa <b>2</b> lỗi.");
    expect(await timeline().findByText("Bước đã lưu")).toBeInTheDocument();
    const files = within(screen.getByRole("region", { name: "Tệp đã đổi (2)" }));
    expect(files.getAllByRole("listitem").map((x) => x.textContent)).toEqual(["docs/a.md", "b.md"]);
    expect(screen.getByText("9 vòng · 52k token")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Tiếp tục trong Chat" })).toBeEnabled();
  });

  it("explains why a task with shell commands cannot run", async () => {
    await open(done({ permission: "edit_and_run", status: "failed", finalText: null, stopReason: "error:task_cli_no_shell" }), {
      settings, over: (cmd) => { if (cmd === "task_submit") throw { code: "E_CONFIG", message: "x", detail: "task_cli_no_shell" }; },
    });
    expect(screen.getByRole("region", { name: "Kết quả" })).toHaveTextContent("Claude Code CLI không chạy được lệnh shell");
    click("Chạy lại");
    expect(await screen.findByRole("alert")).toHaveTextContent("Claude Code CLI không chạy được lệnh shell");
  });
});

describe("Detail logic", () => {
  const item = (path: unknown): ChatItem => ({ kind: "tool", id: 1, callId: "c", name: "write_file", input: { path }, phase: "done", output: null, isError: false });

  it("lists a file once, and keeps the full path outside the folder", () => {
    expect(changedFiles([item("/w/a.md"), item("./a.md"), item("a.md"), item("/w2/a.md"), item(3)], "/w/")).toEqual(["a.md", "/w2/a.md"]);
    expect(changedFiles([{ ...item("a.md"), phase: "running" } as ChatItem], "/w")).toEqual([]);
  });

  it("words the elapsed time", () => {
    const at = (min: number) => new Date(min * 60_000).toISOString();
    expect(elapsedText(null, null, 0)).toBeNull();
    expect(elapsedText(at(0), null, 30_000)).toBe("dưới 1 phút");
    expect(elapsedText(at(0), at(59), 0)).toBe("59 phút");
    expect(elapsedText(at(0), at(125), 0)).toBe("2 giờ 5 phút");
  });

  it("does not mistake a reply that was cut off for the token budget", () => {
    expect(reasonText("max_tokens")).toBe("Dừng vì chạm giới hạn token.");
    expect(reasonText("error:max_tokens")).toMatch(/không phải do ngân sách token/);
  });
});
