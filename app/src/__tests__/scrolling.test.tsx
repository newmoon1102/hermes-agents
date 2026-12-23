import { readFileSync } from "node:fs";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import { MasterDetail } from "../components/MasterDetail";
import { InboxScreen } from "../screens/InboxScreen";
import { SchedulesScreen } from "../screens/SchedulesScreen";
import { SettingsScreen } from "../screens/SettingsScreen";
import { SkillsScreen } from "../screens/SkillsScreen";
import { block, defaultSettings, doc, preview, summary, task } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const secrets = { anthropicKey: { present: true, storage: "keychain" }, braveKey: { present: false, storage: "none" } };

function shell(cmd: string) {
  switch (cmd) {
    case "settings_get": case "settings_save": return defaultSettings();
    case "secret_status": return secrets;
    case "sessions_list": case "skills_list": case "schedules_list": return [];
    default: return null;
  }
}
const size = (el: Element, scrollHeight: number, clientHeight: number) => {
  Object.defineProperty(el, "scrollHeight", { value: scrollHeight, configurable: true });
  Object.defineProperty(el, "clientHeight", { value: clientHeight, configurable: true });
};

afterEach(() => vi.restoreAllMocks());

describe("App scrolling", () => {
  it("starts a new screen at the top", async () => {
    installIpc(shell);
    render(<App />);
    const main = screen.getByRole("main");
    fireEvent.click(screen.getByRole("button", { name: "Cài đặt" }));
    await screen.findByLabelText("Mô hình Claude");
    main.scrollTop = 500;
    fireEvent.click(screen.getByRole("button", { name: "Phiên" }));
    expect(main.scrollTop).toBe(0);
  });

  it("scrolls the screen with PageDown/PageUp from the navigation, but not in the chat", async () => {
    installIpc(shell);
    render(<App />);
    const main = screen.getByRole("main");
    size(main, 3000, 800);
    const nav = screen.getByRole("button", { name: "Cài đặt" });
    fireEvent.keyDown(nav, { key: "PageDown" });
    expect(main.scrollTop).toBe(0);
    fireEvent.click(nav);
    await screen.findByLabelText("Mô hình Claude");
    fireEvent.keyDown(nav, { key: "PageDown" });
    expect(main.scrollTop).toBe(700);
    fireEvent.keyDown(nav, { key: "PageUp" });
    expect(main.scrollTop).toBe(0);
    fireEvent.keyDown(screen.getByLabelText("Mô hình Claude"), { key: "PageDown" });
    expect(main.scrollTop).toBe(0);
  });

  it("prefers a pane that can scroll over the main area", async () => {
    installIpc(shell);
    render(<App />);
    const nav = screen.getByRole("button", { name: "Phiên" });
    fireEvent.click(nav);
    const pane = await screen.findByRole("group", { name: "Khung danh sách" });
    size(pane, 2000, 400);
    fireEvent.keyDown(nav, { key: "PageDown" });
    expect(pane.scrollTop).toBe(350);
    expect(screen.getByRole("main").scrollTop).toBe(0);
  });
});

describe("MasterDetail", () => {
  const ui = (over: { open?: boolean; detailKey?: string; listKey?: string; onBack?: () => void } = {}) => (
    <MasterDetail
      open={over.open ?? false} onBack={over.onBack ?? (() => undefined)} backLabel="Quay lại"
      detailKey={over.detailKey ?? "a"} listKey={over.listKey}
      list={<button type="button">Mục A</button>} detail={<p>Nội dung</p>}
    />
  );
  const list = () => screen.getByRole("group", { name: "Khung danh sách", hidden: true });
  const detail = () => screen.getByRole("group", { name: "Khung chi tiết", hidden: true });

  it("moves only the detail to its top for another item, and the list for another query", () => {
    const { rerender } = render(ui());
    list().scrollTop = 300; detail().scrollTop = 900;
    rerender(ui({ open: true }));
    expect(detail().scrollTop).toBe(900);
    rerender(ui({ open: true, detailKey: "b" }));
    expect(detail().scrollTop).toBe(0);
    expect(list().scrollTop).toBe(300);
    rerender(ui({ open: true, detailKey: "b", listKey: "q" }));
    expect(list().scrollTop).toBe(0);
  });

  it("has focusable, labelled panes", () => {
    render(ui());
    expect(list()).toHaveAttribute("tabindex", "0");
    expect(detail()).toHaveAttribute("tabindex", "0");
  });

  it("leaves the focus alone side by side", () => {
    const { rerender } = render(ui());
    const item = screen.getByRole("button", { name: "Mục A" });
    item.focus();
    rerender(ui({ open: true }));
    expect(item).toHaveFocus();
  });

  it("moves the focus with the visible pane when one replaces the other", () => {
    const { rerender } = render(ui());
    const item = screen.getByRole("button", { name: "Mục A" });
    item.focus();
    fireEvent.click(item);
    list().parentElement!.style.display = "none";
    rerender(ui({ open: true }));
    expect(detail()).toHaveFocus();
    list().parentElement!.style.display = "";
    detail().parentElement!.style.display = "none";
    rerender(ui({ open: false }));
    expect(item).toHaveFocus();
  });
});

describe("Screens", () => {
  it("shows the result of a decision at the top of the proposal", async () => {
    const d = doc([block({ blockId: "P1" })]);
    installIpc((cmd) => {
      if (cmd === "proposals_list") return [summary(d)];
      if (cmd === "proposal_doc_get") return d;
      if (cmd === "proposal_preview") return preview("d1#P1");
      if (cmd === "proposal_reject") return { auditId: "a", blockRef: "d1#P1", status: "rejected" };
      return null;
    });
    render(<InboxScreen />);
    fireEvent.click(await screen.findByRole("button", { name: /Review 1/ }));
    fireEvent.click(await screen.findByRole("button", { name: /^P1/ }));
    const pane = screen.getByRole("group", { name: "Khung chi tiết" });
    pane.scrollTop = 800;
    fireEvent.click(await screen.findByRole("button", { name: "Từ chối" }));
    await waitFor(() => expect(pane.scrollTop).toBe(0));
  });

  it("shows an error of opening a document although no detail is open", async () => {
    const d = doc([block({ blockId: "P1" })]);
    installIpc((cmd) => {
      if (cmd === "proposals_list") return [summary(d)];
      throw { code: "E_IO", message: "hỏng", detail: null };
    });
    render(<InboxScreen />);
    fireEvent.click(await screen.findByRole("button", { name: /Review 1/ }));
    const alert = await screen.findByRole("alert");
    expect(screen.getByRole("group", { name: "Khung chi tiết" })).not.toContainElement(alert);
  });

  it("goes to the first field a refused settings save complains about", async () => {
    installIpc(shell);
    render(<SettingsScreen onSaved={() => undefined} />);
    const rounds = await screen.findByLabelText(/^Số vòng/);
    fireEvent.change(rounds, { target: { value: "9999" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(rounds).toHaveFocus());
  });

  it("offers an empty form for the next new schedule after one was saved", async () => {
    installIpc((cmd, args) => {
      if (cmd === "schedules_list") return [];
      if (cmd === "schedule_save") return { ...(args!.input as object), id: "k1" };
      return null;
    });
    render(<SchedulesScreen />);
    fireEvent.click(screen.getByRole("button", { name: "Lịch mới" }));
    const form = () => within(screen.getByRole("form", { name: "Thông tin lịch" }));
    fireEvent.change(form().getByLabelText("Tên lịch"), { target: { value: "Sáng" } });
    fireEvent.click(screen.getByRole("button", { name: "Lịch mới" }));
    expect(form().getByLabelText("Tên lịch")).toHaveValue("Sáng");
    fireEvent.change(form().getByLabelText("Yêu cầu cho agent"), { target: { value: "Tóm tắt" } });
    fireEvent.click(form().getByRole("button", { name: "Lưu lịch" }));
    await form().findByText("Đã lưu.");
    fireEvent.click(screen.getByRole("button", { name: "Lịch mới" }));
    expect(form().getByLabelText("Tên lịch")).toHaveValue("");
  });
});

describe("Page keys on every kind of screen", () => {
  it("scrolls the memory editor, also with Home, End, Space and from <main>", async () => {
    installIpc((cmd) => cmd === "memory_get"
      ? [{ name: "MEMORY", content: "x", charCount: 1, charLimit: 10, exists: true }] : shell(cmd));
    render(<App />);
    const nav = screen.getByRole("button", { name: "Bộ nhớ" });
    fireEvent.click(nav);
    const editor = await screen.findByLabelText("Nội dung MEMORY");
    size(editor, 2000, 400);
    fireEvent.keyDown(nav, { key: "PageDown" });
    expect(editor.scrollTop).toBe(350);
    fireEvent.keyDown(nav, { key: " " });
    expect(editor.scrollTop).toBe(350);
    const main = screen.getByRole("main");
    fireEvent.keyDown(main, { key: " " });
    expect(editor.scrollTop).toBe(700);
    fireEvent.keyDown(main, { key: "Home" });
    expect(editor.scrollTop).toBe(0);
    fireEvent.keyDown(main, { key: "End" });
    expect(editor.scrollTop).toBe(2000);
    fireEvent.keyDown(editor, { key: "Home" });
    expect(editor.scrollTop).toBe(2000);
  });
});

describe("Schedule form and results", () => {
  const schedule = {
    id: "k1", name: "Sáng", prompt: "p", kind: "interval", everyMinutes: 60, dailyAt: null, enabled: true,
    lastRunAt: null, nextRunAt: null, lastStatus: null, lastError: null,
  };
  const setup = async () => {
    const ipc = installIpc((cmd, args) => {
      if (cmd === "schedules_list") return [schedule];
      if (cmd === "schedule_runs") return [{ file: "a.md", startedAt: "2026-12-01T10:00:00Z", sizeBytes: 1 }];
      if (cmd === "schedule_run_read") return "kết quả";
      if (cmd === "schedule_save") return { ...(args!.input as object), id: "k2" };
      return null;
    });
    render(<SchedulesScreen />);
    await screen.findByRole("table");
    return ipc;
  };
  const form = () => within(screen.getByRole("form", { name: "Thông tin lịch" }));

  it("keeps unsaved text while results are viewed, and loads the results again each time", async () => {
    const ipc = await setup();
    fireEvent.click(screen.getByRole("button", { name: "Sửa Sáng" }));
    fireEvent.change(form().getByLabelText("Tên lịch"), { target: { value: "Đang sửa" } });
    fireEvent.click(screen.getByRole("button", { name: "Xem kết quả Sáng" }));
    await screen.findByText("2026-12-01T10:00:00Z");
    expect(screen.queryByRole("form", { name: "Thông tin lịch" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Xem kết quả Sáng" }));
    await waitFor(() => expect(ipc.count("schedule_runs")).toBe(2));
    fireEvent.click(screen.getByRole("button", { name: "Sửa Sáng" }));
    expect(form().getByLabelText("Tên lịch")).toHaveValue("Đang sửa");
  });

  it("gives the panes of the results their own names", async () => {
    await setup();
    fireEvent.click(screen.getByRole("button", { name: "Xem kết quả Sáng" }));
    await screen.findByText("2026-12-01T10:00:00Z");
    const names = screen.getAllByRole("group").map((g) => g.getAttribute("aria-label"));
    expect(names).toEqual(["Khung danh sách", "Khung các lần chạy", "Khung nội dung kết quả"]);
  });

  it("keeps edits made after the first save of a new schedule", async () => {
    await setup();
    fireEvent.click(screen.getByRole("button", { name: "Lịch mới" }));
    fireEvent.change(form().getByLabelText("Tên lịch"), { target: { value: "A" } });
    fireEvent.change(form().getByLabelText("Yêu cầu cho agent"), { target: { value: "B" } });
    fireEvent.click(form().getByRole("button", { name: "Lưu lịch" }));
    await form().findByText("Đã lưu.");
    fireEvent.change(form().getByLabelText("Yêu cầu cho agent"), { target: { value: "B sửa" } });
    fireEvent.click(screen.getByRole("button", { name: "Lịch mới" }));
    expect(form().getByLabelText("Yêu cầu cho agent")).toHaveValue("B sửa");
  });
});

describe("Skills", () => {
  const report = { name: "demo", description: "d", files: [], totalBytes: 1, exists: false, installed: true, warnings: [] };

  it("keeps edits made after, or during, the first save of a new skill", async () => {
    let finish: (v: unknown) => void = () => undefined;
    installIpc((cmd) => {
      if (cmd === "skills_list") return [];
      if (cmd === "skill_save") return new Promise((r) => { finish = r; });
      return null;
    });
    render(<SkillsScreen />);
    const add = screen.getByRole("button", { name: "Kỹ năng mới" });
    fireEvent.click(add);
    fireEvent.change(screen.getByLabelText("Tên kỹ năng"), { target: { value: "demo" } });
    fireEvent.change(screen.getByLabelText("Mô tả"), { target: { value: "d" } });
    const save = screen.getByRole("button", { name: "Lưu kỹ năng" });
    fireEvent.click(save);
    fireEvent.change(screen.getByLabelText("Nội dung"), { target: { value: "sửa khi đang lưu" } });
    await waitFor(() => expect(save).toBeDisabled());
    finish({});
    await screen.findByText("Đã lưu.");
    fireEvent.click(add);
    expect(screen.getByLabelText("Nội dung")).toHaveValue("sửa khi đang lưu");
    fireEvent.click(save);
    await waitFor(() => expect(save).toBeDisabled());
    finish({});
    await waitFor(() => expect(save).toBeEnabled());
    fireEvent.click(add);
    expect(screen.getByLabelText("Nội dung")).toHaveValue("");
  });

  it.each([[true, 1], [false, 0]])("confirms an install that ends after going back (%s)", async (back, notices) => {
    let finish: (v: unknown) => void = () => undefined;
    installIpc((cmd, args) => {
      if (cmd === "skills_list") return [];
      if (cmd === "skill_get") return { name: "demo", description: "d", body: "", path: "p" };
      if (cmd === "skill_import") return args!.dryRun ? report : new Promise((r) => { finish = r; });
      return null;
    });
    render(<SkillsScreen />);
    fireEvent.click(screen.getByRole("button", { name: "Tải lên skill" }));
    fireEvent.change(screen.getByLabelText(/Chọn tệp skill/), { target: { files: [new File(["x"], "demo.md")] } });
    fireEvent.click(await screen.findByRole("button", { name: "Cài đặt skill" }));
    if (back) fireEvent.click(screen.getByRole("button", { name: "Quay lại danh sách kỹ năng" }));
    await screen.findByText("Đang kiểm tra tệp…");
    finish(report);
    await screen.findByLabelText("Tên kỹ năng");
    expect(screen.queryAllByText("Đã cài kỹ năng demo.")).toHaveLength(notices);
  });
});

describe("Task detail", () => {
  it("scrolls in its own pane, also with the page keys from the navigation", async () => {
    installIpc((cmd) => {
      if (cmd === "task_list") return [task("d", { status: "done", finalText: "xong" })];
      if (cmd === "session_get") return { id: "task-d", title: "", createdAt: "", updatedAt: "", model: "m", todos: [], items: [] };
      return shell(cmd);
    });
    render(<App />);
    const nav = screen.getByRole("button", { name: "Giao việc" });
    fireEvent.click(nav);
    fireEvent.click(await screen.findByRole("button", { name: "Mở: Việc d" }));
    const pane = screen.getByRole("group", { name: "Dòng thời gian: Việc d" });
    size(pane, 2000, 400);
    fireEvent.keyDown(nav, { key: "PageDown" });
    expect(pane.scrollTop).toBe(350);
    expect(screen.getByRole("main").scrollTop).toBe(0);
    // jsdom has no layout: check the rules. The layout at 1200x800 and 800x600 is measured in Chromium.
    expect(pane.closest(".screen-fixed")).not.toBeNull();
    const css = readFileSync("src/styles/tasks.css", "utf8");
    expect(css).toMatch(/\.screen-fixed > \.tdetail \{ flex: 1 1 0;/);
    expect(css).toMatch(/@media \(max-width: 900px\) \{[^@]*\.tdetail-side \{ position: static; order: -1;/);
  });
});
