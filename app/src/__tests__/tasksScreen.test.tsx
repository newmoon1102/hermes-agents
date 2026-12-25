import { readFileSync } from "node:fs";
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";
import type { AppSettings, TaskInput, TaskRecord, TaskUpdateEvent } from "../api/types";
import { useTasks } from "../hooks/useTasks";
import { TasksScreen } from "../screens/TasksScreen";
import { reasonText, toDraft, validateTask } from "../state/tasks";
import { defaultSettings, task } from "../test/fixtures";
import { installIpc } from "../test/ipc";

type Over = (cmd: string, args: Record<string, unknown> | undefined) => unknown;

/** A small in-memory backend. `over` answers first; undefined falls through. */
function backend(tasks: TaskRecord[], settings: AppSettings = defaultSettings(), over: Over = () => undefined) {
  const db = new Map(tasks.map((x) => [x.id, x]));
  const change = (id: unknown, p: Partial<TaskRecord>) => {
    const next = { ...db.get(id as string)!, ...p };
    db.set(next.id, next);
    return next;
  };
  const ipc = installIpc((cmd, args) => {
    const own = over(cmd, args);
    if (own !== undefined) return own;
    switch (cmd) {
      case "settings_get": return settings;
      case "secret_status": return { anthropicKey: { present: true, storage: "keychain" }, braveKey: { present: false, storage: "none" } };
      case "sessions_list": return [];
      case "skills_list": return [{ name: "demo", description: "d", sizeBytes: 1, updatedAt: null }];
      case "task_list": return [...db.values()].filter((x) => !x.archived);
      case "task_get": return db.get(args!.id as string);
      case "task_save": {
        const { id, limits, ...rest } = args!.input as TaskInput;
        const saved = task(id ?? "new", { ...rest, limits: limits as TaskRecord["limits"] } as Partial<TaskRecord>);
        db.set(saved.id, saved);
        return saved;
      }
      case "task_submit": return change(args!.id, { status: "queued" });
      case "task_stop": return change(args!.id, { status: "stopped", waiting: null, stopReason: "user" });
      case "task_archive": return change(args!.id, { archived: true });
      case "task_stop_all": {
        const active = [...db.values()].filter((x) => ["queued", "running", "waiting"].includes(x.status));
        active.forEach((x) => change(x.id, { status: "stopped", waiting: null, stopReason: "user" }));
        return active.length;
      }
      default: return null;
    }
  });
  return { ...ipc, change };
}

const update = (id: string, over: Partial<TaskUpdateEvent>) =>
  act(async () => { await emit("task:update", { id, status: "running", rounds: 0, tokensIn: 0, tokensOut: 0, ...over }); });

function Host({ settings, onOpenTask, onContinueInChat }: {
  settings: AppSettings; onOpenTask?: (t: TaskRecord) => void; onContinueInChat?: (t: TaskRecord) => void;
}) {
  return <TasksScreen store={useTasks()} settings={settings} onSettings={() => undefined} onOpenTask={onOpenTask} onContinueInChat={onContinueInChat} />;
}

const column = (name: RegExp) => within(screen.getByRole("region", { name }));
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });

const waiting = task("w", { status: "waiting", runId: "r1", waiting: { kind: "approval", callId: "c1", summary: "edit_file a.md" } });
const running = task("r", { status: "running", rounds: 14, tokensIn: 30000, tokensOut: 8000, model: "claude-sonnet-5-6" });
const mixed = [
  waiting, running, task("q", { status: "queued", workspace: "D:\\khac" }),
  task("d", { status: "done", stopReason: "end_turn" }), task("f", { status: "failed", stopReason: "error:E_AUTH" }),
  task("s", { status: "stopped", stopReason: "max_rounds" }), task("i", { status: "interrupted" }), task("n"),
];

async function openList(tasks: TaskRecord[], settings?: AppSettings, over?: Over) {
  const ipc = backend(tasks, settings, over);
  render(<Host settings={settings ?? defaultSettings()} />);
  await screen.findByRole("heading", { level: 2, name: /^Chờ bạn/ });
  return ipc;
}
async function openForm(settings = defaultSettings(), over?: Over) {
  const ipc = backend([], settings, over);
  render(<Host settings={settings} />);
  fireEvent.click(await screen.findByRole("button", { name: "Giao việc đầu tiên" }));
  return ipc;
}

describe("Navigation badge", () => {
  it("counts the waiting tasks and follows task:update on any screen", async () => {
    const ipc = backend([waiting, running]);
    render(<App />);
    expect(await screen.findByRole("button", { name: /Giao việc.*1 việc đang chờ bạn/ })).toBeInTheDocument();
    ipc.change("r", { status: "waiting", waiting: { kind: "question", callId: "c2", summary: "Gộp?" } });
    await update("r", { status: "waiting", waiting: { kind: "question", callId: "c2", summary: "Gộp?" } });
    expect(screen.getByRole("button", { name: /2 việc đang chờ bạn/ })).toBeInTheDocument();
    ipc.change("r", { status: "done", waiting: null });
    ipc.change("w", { status: "stopped", waiting: null });
    await update("r", { status: "done" });
    await update("w", { status: "stopped" });
    expect(screen.getByRole("button", { name: "Giao việc" })).toBeInTheDocument();
  });
});

describe("Task list", () => {
  it("puts each status in its column, with the status as text", async () => {
    await openList(mixed);
    expect(column(/^Chờ bạn/).getByText("Cần duyệt: edit_file a.md")).toBeInTheDocument();
    const run = column(/^Đang chạy/);
    expect(run.getAllByRole("listitem")).toHaveLength(2);
    expect(run.getByText("Vòng 14/25 · 38k token")).toBeInTheDocument();
    expect(run.getByRole("progressbar")).toHaveAttribute("value", "14");
    expect(run.getByText("Hàng đợi: 1 việc (tối đa 2 việc cùng lúc).")).toBeInTheDocument();
    expect(run.getByText("claude-sonnet-5-6")).toBeInTheDocument();
    const recent = column(/^Gần đây/);
    for (const s of ["Hoàn thành", "Lỗi", "Đã dừng", "Bị gián đoạn"]) expect(recent.getByText(s)).toBeInTheDocument();
    expect(recent.getByText("Dừng vì chạm giới hạn số vòng.")).toBeInTheDocument();
    expect(column(/^Nháp/).getAllByRole("listitem")).toHaveLength(1);
  });

  it("moves a card on task:update and then shows the full record", async () => {
    const ipc = await openList([running]);
    await update("r", { status: "running", rounds: 15, tokensIn: 40000 });
    expect(screen.getByText("Vòng 15/25 · 40k token")).toBeInTheDocument();
    expect(ipc.count("task_get")).toBe(0);
    ipc.change("r", { status: "done", title: "Tên đầy đủ" });
    await update("r", { status: "done", rounds: 16 });
    expect(await column(/^Gần đây/).findByText("Tên đầy đủ")).toBeInTheDocument();
    expect(column(/^Đang chạy/).queryAllByRole("listitem")).toHaveLength(0);
  });

  it("adds a task it does not know yet", async () => {
    const ipc = await openList([running]);
    ipc.change("x", task("x", { status: "queued", source: "chat:s1" }));
    await update("x", { status: "queued" });
    expect(await screen.findByText("Việc x")).toBeInTheDocument();
  });

  it("applies an event that arrives while the list is loading", async () => {
    let finish: (v: unknown) => void = () => undefined;
    const ipc = backend([], undefined, (cmd) => (cmd === "task_list" ? new Promise((r) => { finish = r; }) : undefined));
    ipc.change("r", { ...running, status: "waiting", waiting: waiting.waiting });
    render(<Host settings={defaultSettings()} />);
    await waitFor(() => expect(ipc.count("task_list")).toBe(1));
    await update("r", { status: "waiting", waiting: waiting.waiting });
    await act(async () => finish([running]));
    expect(column(/^Chờ bạn/).getByText("Việc r")).toBeInTheDocument();
  });

  it("filters by status and by folder", async () => {
    await openList(mixed);
    click(/^Lỗi 1$/);
    expect(screen.getByRole("button", { name: /^Lỗi 1$/ })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.getByText("Việc f")).toBeInTheDocument();
    click(/^Tất cả 8$/);
    fireEvent.change(screen.getByLabelText("Thư mục"), { target: { value: "D:\\khac" } });
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.getByText("Việc q")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^Lỗi 0$/ })).toBeInTheDocument();
  });

  it("stops all tasks only after a confirmation", async () => {
    const ipc = await openList(mixed);
    click("Dừng tất cả");
    expect(screen.getByRole("button", { name: "Không dừng" })).toHaveFocus();
    expect(screen.getByText(/^Dừng cả 3 việc/)).toBeInTheDocument();
    click("Không dừng");
    expect(ipc.count("task_stop_all")).toBe(0);
    expect(screen.getByRole("button", { name: "Dừng tất cả" })).toHaveFocus();
    click("Dừng tất cả");
    click("Dừng 3 việc");
    expect(await screen.findByText("Đã dừng 3 việc.")).toBeInTheDocument();
    expect(ipc.count("task_stop_all")).toBe(1);
    await waitFor(() => expect(column(/^Đang chạy/).queryAllByRole("listitem")).toHaveLength(0));
  });

  it("stops, runs again and archives from the cards", async () => {
    const ipc = await openList([running, task("d", { status: "done" })]);
    click("Dừng: Việc r");
    expect(await screen.findByText("Bạn đã dừng việc này.")).toBeInTheDocument();
    expect(ipc.last("task_stop")?.args).toEqual({ id: "r" });
    click("Chạy lại: Việc d");
    expect(await column(/^Đang chạy/).findByText("Việc d")).toBeInTheDocument();
    expect(ipc.last("task_submit")?.args).toEqual({ id: "d" });
    click("Lưu trữ: Việc r");
    await waitFor(() => expect(screen.queryByText("Việc r")).toBeNull());
    expect(ipc.last("task_archive")?.args).toEqual({ id: "r" });
  });

  it("shows a refused action", async () => {
    await openList([task("d", { status: "done" })], undefined, (cmd) => {
      if (cmd === "task_submit") throw { code: "E_CONFIG", message: "no", detail: "workspace_not_allowed" };
    });
    click("Chạy lại: Việc d");
    expect(await screen.findByRole("alert")).toHaveTextContent("không còn trong danh sách được phép");
  });

  it("hands tasks to the open and continue callbacks, and has no dead buttons without them", async () => {
    backend([waiting, task("d", { status: "done" })]);
    const opened: string[] = [];
    const { unmount } = render(<Host settings={defaultSettings()} onOpenTask={(x) => opened.push(x.id)} onContinueInChat={(x) => opened.push(x.sessionId)} />);
    fireEvent.click(await screen.findByRole("button", { name: "Xem và duyệt: Việc w" }));
    click("Tiếp tục trong Chat: Việc d");
    expect(opened).toEqual(["w", "task-d"]);
    unmount();
    render(<Host settings={defaultSettings()} />);
    await screen.findByText("Việc d");
    expect(screen.queryByRole("button", { name: /^(Mở|Xem và duyệt|Tiếp tục)/ })).toBeNull();
  });

  it.each([
    [true, "denied", 1], [true, "granted", 0], [true, "unknown", 0], [false, "denied", 0],
  ])("explains refused notifications (wanted: %s, permission: %s)", async (notifyTasks, permission, notes) => {
    const ipc = await openList([running], defaultSettings({ notifyTasks }), (cmd) => (cmd === "task_notify_check" ? { permission } : undefined));
    await waitFor(() => expect(ipc.count("task_notify_check")).toBe(notifyTasks ? 1 : 0));
    await act(async () => undefined);
    expect(screen.queryAllByText(/^Hệ điều hành không cho/)).toHaveLength(notes);
  });

  it("explains itself when empty", async () => {
    backend([]);
    render(<Host settings={defaultSettings()} />);
    expect(await screen.findByText(/^Giao một việc có đầu bài rõ/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Dừng tất cả" })).toBeNull();
    click("Giao việc đầu tiên");
    expect(screen.getByRole("heading", { level: 1, name: "Giao việc mới" })).toBeInTheDocument();
  });

  it("shows a failed load with a retry", async () => {
    let fail = true;
    backend([running], undefined, (cmd) => { if (cmd === "task_list" && fail) throw { code: "E_IO", message: "hỏng", detail: null }; });
    render(<Host settings={defaultSettings()} />);
    fireEvent.click(await screen.findByRole("button", { name: "Thử lại" }).then((b) => { fail = false; return b; }));
    expect(await screen.findByText("Việc r")).toBeInTheDocument();
  });

  it("stacks the columns below 900px and scrolls in its own pane", async () => {
    await openList(mixed);
    expect(document.querySelector(".tasks-pane > .tasks-cols")).not.toBeNull();
    expect(screen.getByRole("group", { name: "Khung các việc" })).toHaveAttribute("data-page-scroll");
    // jsdom has no layout: check the rule itself. The real layout is measured in Chromium (see the change record).
    const css = readFileSync("src/styles/tasks.css", "utf8");
    expect(css).toMatch(/@media \(max-width: 900px\) \{\s*\.tasks-cols, \.tform-pane \{ grid-template-columns: minmax\(0, 1fr\); \}/);
  });
});

describe("Task form", () => {
  it("starts with the defaults of the contract and never offers all folders", async () => {
    await openForm(defaultSettings({ allowedRoots: ["C:\\a", "C:\\b"] }));
    expect(screen.getByRole("radio", { name: "Sửa file, hỏi từng lần" })).toBeChecked();
    expect(screen.getByLabelText("Số vòng tối đa")).toHaveValue("25");
    expect(screen.getByLabelText("Thời gian tối đa (phút)")).toHaveValue("120");
    expect(screen.getByLabelText("Ngân sách token")).toHaveValue("500000");
    const folder = screen.getByLabelText("Thư mục làm việc");
    expect(folder).toHaveValue("");
    expect(within(folder).getAllByRole("option").map((o) => o.textContent)).toEqual(["Chọn thư mục", "a (C:\\a)", "b (C:\\b)"]);
  });

  it("shows the errors at their fields, focuses the first and sends nothing", async () => {
    const ipc = await openForm(defaultSettings({ allowedRoots: ["C:\\a", "C:\\b"] }));
    type("Số vòng tối đa", "101");
    fireEvent.click(screen.getByRole("button", { name: "Lưu nháp" }));
    const title = screen.getByLabelText("Tên việc");
    expect(title).toHaveFocus();
    expect(title).toHaveAccessibleDescription("Cần nhập tên việc.");
    expect(screen.getByLabelText("Yêu cầu cho agent")).toBeInvalid();
    expect(screen.getByLabelText("Thư mục làm việc")).toHaveAccessibleDescription("Cần chọn một thư mục làm việc.");
    expect(screen.getByLabelText("Số vòng tối đa")).toHaveAccessibleDescription(/Nhập số nguyên từ 1 đến 100\./);
    expect(ipc.count("task_save")).toBe(0);
    type("Tên việc", "A");
    expect(title).toBeValid();
  });

  it("mirrors the limits of the backend", () => {
    const roots = ["/w"];
    const ok = { ...toDraft(null, roots), title: "t", request: "r" };
    const bad = (p: Partial<typeof ok>) => Object.keys(validateTask({ ...ok, ...p }, roots));
    expect(bad({})).toEqual([]);
    expect(bad({ title: "😀".repeat(120), request: "x".repeat(8000), doneWhen: ` ${"x".repeat(1000)} ` })).toEqual([]);
    expect(bad({ title: "x".repeat(121) })).toEqual(["title"]);
    expect(bad({ title: "  ", request: " " })).toEqual(["title", "request"]);
    expect(bad({ request: "x".repeat(8001) })).toEqual(["request"]);
    expect(bad({ doneWhen: "x".repeat(1001) })).toEqual(["doneWhen"]);
    expect(bad({ workspace: "/other" })).toEqual(["workspace"]);
    expect(bad({ model: "?other", customModel: "có dấu" })).toEqual(["customModel"]);
    for (const [field, min, max] of [["rounds", 1, 100], ["minutes", 1, 480], ["tokens", 10000, 2000000]] as const) {
      expect(bad({ [field]: String(min) })).toEqual([]);
      expect(bad({ [field]: String(max) })).toEqual([]);
      for (const v of [String(min - 1), String(max + 1), "", "1.5", "-1", "1e4"]) expect(bad({ [field]: v })).toEqual([field]);
    }
  });

  it("saves and then submits the task", async () => {
    const ipc = await openForm();
    type("Tên việc", " Rà lỗi ");
    type("Yêu cầu cho agent", "Rà chính tả");
    type("Kỹ năng (tùy chọn)", "");
    await screen.findByRole("option", { name: "demo" });
    type("Kỹ năng (tùy chọn)", "demo");
    type("Model", "claude-haiku-5-5");
    type("Ngân sách token", "10000");
    expect(screen.queryByText(/^Lệnh shell có thể/)).toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: "Sửa file và chạy lệnh, hỏi từng lần" }));
    expect(screen.getByText(/^Lệnh shell có thể/)).toBeInTheDocument();
    click("Giao việc");
    expect(await screen.findByText("Đã giao việc.")).toBeInTheDocument();
    expect(ipc.last("task_save")?.args).toEqual({
      input: {
        id: null, title: "Rà lỗi", request: "Rà chính tả", doneWhen: null, workspace: "C:\\w", model: "claude-haiku-5-5",
        skill: "demo", permission: "edit_and_run", branchMode: "current", limits: { maxRounds: 25, maxMinutes: 120, maxTokens: 10000 },
      },
    });
    expect(ipc.last("task_submit")?.args).toEqual({ id: "new" });
    expect(column(/^Đang chạy/).getByText("Rà lỗi")).toBeInTheDocument();
  });

  describe("repository choice", () => {
    const repos = [
      { path: "C:\\w", name: "w", branch: "main", detached: false, changes: 0, root: "C:\\w" },
      { path: "C:\\w\\app", name: "app", branch: "feature/x", detached: false, changes: 3, root: "C:\\w" },
    ];
    const withRepos = (extra: Over = () => undefined): Over => (cmd, args) => (cmd === "workspace_repos" ? repos : extra(cmd, args));

    it("lists the repositories with branch and changes", async () => {
      await openForm(defaultSettings(), withRepos());
      const select = await screen.findByLabelText("Repo git (tùy chọn)");
      expect(within(select).getAllByRole("option").map((o) => o.textContent)).toEqual([
        "Không chọn repo: dùng thư mục ở trên", "w · main", "app · feature/x · 3 thay đổi",
      ]);
      // The only allowed folder is already chosen, and it is a repository.
      expect(select).toHaveValue("C:\\w");
      expect(screen.getByRole("group", { name: "Nhánh làm việc" })).toBeInTheDocument();
    });

    it("shows no repository choice when there are none", async () => {
      await openForm(defaultSettings(), (cmd) => (cmd === "workspace_repos" ? [] : undefined));
      await screen.findByLabelText("Tên việc");
      expect(screen.queryByLabelText("Repo git (tùy chọn)")).toBeNull();
    });

    it("a repository below an allowed folder is added to the allowed folders, then chosen", async () => {
      const ipc = await openForm(defaultSettings(), withRepos((cmd, args) => (cmd === "settings_save" ? (args as { settings: unknown }).settings : undefined)));
      const select = await screen.findByLabelText("Repo git (tùy chọn)");
      fireEvent.change(select, { target: { value: "C:\\w\\app" } });
      await waitFor(() => expect(ipc.count("settings_save")).toBe(1));
      const saved = (ipc.last("settings_save")?.args as { settings: AppSettings }).settings;
      expect(saved.allowedRoots).toEqual(["C:\\w", "C:\\w\\app"]);
      expect(await screen.findByRole("group", { name: "Nhánh làm việc" })).toBeInTheDocument();
      expect(screen.getByText("Repo đang có 3 thay đổi chưa commit: agent sẽ làm chồng lên đó.")).toBeInTheDocument();
    });

    it("a repository that is already an allowed folder needs no settings change, and a new branch is sent with the task", async () => {
      const ipc = await openForm(defaultSettings(), withRepos());
      fireEvent.change(await screen.findByLabelText("Repo git (tùy chọn)"), { target: { value: "C:\\w" } });
      expect(ipc.count("settings_save")).toBe(0);
      const group = await screen.findByRole("group", { name: "Nhánh làm việc" });
      expect(within(group).getByRole("radio", { name: /Nhánh hiện tại \(main\)/ })).toBeChecked();
      fireEvent.click(within(group).getByRole("radio", { name: /Nhánh riêng cho việc này/ }));
      type("Tên việc", "Sửa lỗi");
      type("Yêu cầu cho agent", "Làm đi");
      click("Lưu nháp");
      await waitFor(() => expect(ipc.count("task_save")).toBe(1));
      const input = (ipc.last("task_save")?.args as { input: TaskInput }).input;
      expect([input.workspace, input.branchMode, input.permission]).toEqual(["C:\\w", "new", "edit"]);
    });

    it("a worktree of its own can be chosen and is sent with the task", async () => {
      const ipc = await openForm(defaultSettings(), withRepos());
      fireEvent.change(await screen.findByLabelText("Repo git (tùy chọn)"), { target: { value: "C:\\w" } });
      const group = await screen.findByRole("group", { name: "Nhánh làm việc" });
      fireEvent.click(within(group).getByRole("radio", { name: /Thư mục làm việc riêng/ }));
      expect(within(group).getByRole("radio", { name: /Thư mục làm việc riêng/ })).toBeChecked();
      type("Tên việc", "Song song");
      type("Yêu cầu cho agent", "Làm đi");
      click("Lưu nháp");
      await waitFor(() => expect(ipc.count("task_save")).toBe(1));
      expect((ipc.last("task_save")?.args as { input: TaskInput }).input.branchMode).toBe("worktree");
    });

    it("a read-only task cannot have its own branch", async () => {
      const ipc = await openForm(defaultSettings(), withRepos());
      fireEvent.change(await screen.findByLabelText("Repo git (tùy chọn)"), { target: { value: "C:\\w" } });
      const group = await screen.findByRole("group", { name: "Nhánh làm việc" });
      fireEvent.click(within(group).getByRole("radio", { name: /Nhánh riêng cho việc này/ }));
      fireEvent.click(screen.getByRole("radio", { name: /^Chỉ đọc/ }));
      expect(within(group).getByRole("radio", { name: /Nhánh riêng cho việc này/ })).toBeDisabled();
      type("Tên việc", "Xem");
      type("Yêu cầu cho agent", "Đọc");
      click("Lưu nháp");
      await waitFor(() => expect(ipc.count("task_save")).toBe(1));
      expect((ipc.last("task_save")?.args as { input: TaskInput }).input.branchMode).toBe("current");
    });
  });

  it("saves a draft without submitting, and edits it later under the same id", async () => {
    const ipc = await openForm();
    type("Tên việc", "Nháp A");
    type("Yêu cầu cho agent", "x");
    click("Lưu nháp");
    expect(await screen.findByText("Đã lưu nháp.")).toBeInTheDocument();
    expect(ipc.count("task_submit")).toBe(0);
    click("Sửa nháp: Nháp A");
    expect(screen.getByLabelText("Tên việc")).toHaveValue("Nháp A");
    click("Lưu nháp");
    await waitFor(() => expect(ipc.count("task_save")).toBe(2));
    expect(ipc.last("task_save")?.args).toMatchObject({ input: { id: "new" } });
  });

  it.each([
    ["workspace_not_allowed", /không còn trong danh sách được phép/],
    ["task_cli_no_shell", /Claude Code CLI không có lệnh shell/],
  ])("explains %s and keeps the text; a retry updates the same draft", async (detail, text) => {
    const ipc = await openForm(undefined, (cmd) => { if (cmd === "task_submit") throw { code: "E_CONFIG", message: "x", detail }; });
    type("Tên việc", "A");
    type("Yêu cầu cho agent", "B");
    click("Giao việc");
    expect(await screen.findByRole("alert")).toHaveTextContent(text);
    expect(screen.getByLabelText("Tên việc")).toHaveValue("A");
    expect(screen.getByText("Việc đã được lưu thành bản nháp.")).toBeInTheDocument();
    click("Giao việc");
    await waitFor(() => expect(ipc.count("task_save")).toBe(2));
    expect(ipc.last("task_save")?.args).toMatchObject({ input: { id: "new" } });
  });

  it("adds a folder with the native dialog and selects it", async () => {
    const settings = defaultSettings({ allowedRoots: [] });
    backend([], settings, (cmd) => {
      if (cmd === "workspace_pick") return "C:\\moi";
      if (cmd === "settings_get") return defaultSettings({ allowedRoots: ["C:\\moi"] });
    });
    render(<App />);
    click("Giao việc");
    fireEvent.click(await screen.findByRole("button", { name: "Giao việc đầu tiên" }));
    const form = within(await screen.findByRole("form", { name: "Thông tin việc" }));
    fireEvent.click(form.getByRole("button", { name: "Thêm thư mục…" }));
    await waitFor(() => expect(form.getByLabelText("Thư mục làm việc")).toHaveValue("C:\\moi"));
  });

  it("runs a task again on the Claude Code backend, with the CLI notice in the list", async () => {
    const ipc = await openList([task("d", { status: "done" })], defaultSettings({ backend: "claudeCode" }));
    expect(screen.getByRole("note")).toHaveTextContent(/không có thẻ duyệt từng lần/);
    click("Chạy lại: Việc d");
    expect(await screen.findByText("Đã giao việc.")).toBeInTheDocument();
    expect(ipc.last("task_submit")?.args).toEqual({ id: "d" });
  });

  it("shows no maximum and no progress bar on the Claude Code backend", async () => {
    await openList([
      task("r", { status: "running" }), task("d", { status: "done", rounds: 7, tokensIn: 30000, tokensOut: 8000 }),
      task("f", { status: "failed", stopReason: "error:E_AUTH" }),
    ], defaultSettings({ backend: "claudeCode" }));
    expect(column(/^Đang chạy/).getByText("Số vòng và token chỉ có khi việc kết thúc.")).toBeInTheDocument();
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.getByText("7 vòng · 38k token")).toBeInTheDocument();
    expect(screen.getByText(/chạy lệnh `claude` trong terminal để đăng nhập/)).toBeInTheDocument();
    expect(screen.queryByText("claude-opus-5-5")).toBeNull();
    expect(column(/^Chờ bạn/).queryAllByRole("listitem")).toHaveLength(0);
  });
});

describe("reasonText", () => {
  it("is null for a normal end and readable otherwise", () => {
    expect(reasonText("end_turn")).toBeNull();
    expect(reasonText("error:E_AUTH")).toBe("Khóa API bị từ chối.");
    expect(reasonText("error:refusal")).toBe("Lý do dừng: error:refusal");
    expect(reasonText("constructor")).toBe("Lý do dừng: constructor");
  });
});
