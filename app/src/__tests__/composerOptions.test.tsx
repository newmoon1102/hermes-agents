import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it } from "vitest";
import App from "../App";
import type { AppSettings } from "../api/types";
import { ChatScreen } from "../screens/ChatScreen";
import { baseName, effectiveWorkspace, isModelId, MODEL_KEY, WORKSPACE_KEY } from "../state/composerOptions";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const A = "C:\\work\\alpha";
const B = "/home/me/beta";

/** Backend double: `pick` answers the native dialog; a picked folder joins the stored settings like in Rust. */
function backend(over: Partial<AppSettings> = {}, pick: () => string | null | Promise<string | null> = () => null) {
  const store = { settings: defaultSettings({ allowedRoots: [A, B], ...over }) };
  const ipc = installIpc(async (cmd, args) => {
    switch (cmd) {
      case "settings_get": return store.settings;
      case "settings_save": return (store.settings = (args as { settings: AppSettings }).settings);
      case "sessions_list": return [];
      case "skills_list": return [{ name: "review", description: "Review", sizeBytes: 1, updatedAt: null }];
      case "agent_send": return { runId: "r1", sessionId: "s1" };
      case "workspace_pick": {
        const p = await pick();
        if (p && !store.settings.allowedRoots.includes(p)) {
          store.settings = { ...store.settings, allowedRoots: [...store.settings.allowedRoots, p] };
        }
        return p;
      }
      default: return null;
    }
  });
  return { ...ipc, store };
}

function Host({ initial }: { initial: AppSettings }) {
  const [settings, setSettings] = useState(initial);
  return <ChatScreen backend={settings.backend} settings={settings} onSettings={setSettings} />;
}

const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 20)); });
async function open(over: Partial<AppSettings> = {}, pick?: () => string | null | Promise<string | null>) {
  const ipc = backend(over, pick);
  const view = render(<Host initial={ipc.store.settings} />);
  await settle();
  return { ...ipc, ...view };
}
const input = () => screen.getByLabelText("Tin nhắn");
const folderChip = () => screen.getByRole("button", { name: /^(Thư mục làm việc:|Chọn thư mục)/ });
const modelChip = () => screen.getByRole("button", { name: /^Model:/ });
const list = () => screen.getByRole("listbox");
const option = (name: string | RegExp) => within(list()).getByRole("option", { name });
const key = (k: string, over: object = {}) => fireEvent.keyDown(list(), { key: k, ...over });
const activeText = () => document.getElementById(list().getAttribute("aria-activedescendant")!)?.textContent;
async function send(ipc: { last: (c: string) => { args: unknown } | undefined; count: (c: string) => number }) {
  const n = ipc.count("agent_send");
  fireEvent.change(input(), { target: { value: "xin chào" } });
  fireEvent.keyDown(input(), { key: "Enter" });
  await waitFor(() => expect(ipc.count("agent_send")).toBe(n + 1));
  return (ipc.last("agent_send")!.args as { req: Record<string, unknown> }).req;
}

beforeEach(() => localStorage.clear());

describe("composer options: helpers", () => {
  it("base names, model ids and the folder fallback", () => {
    expect([A, B, "/x/y/", "\\\\srv\\share"].map(baseName)).toEqual(["alpha", "beta", "y", "share"]);
    expect(["claude-opus-5-6", "a.b_c:d@1", "x".repeat(100)].every(isModelId)).toBe(true);
    expect(["", "a b", "x".repeat(101), "mô-hình", "a/b", "a\n"].some(isModelId)).toBe(false);
    expect(effectiveWorkspace(B, [A, B])).toBe(B);
    expect(effectiveWorkspace("/gone", [A, B])).toBeNull();
    expect(effectiveWorkspace("", [A, B])).toBeNull();
    expect(effectiveWorkspace("/gone", [A])).toBe(A);
    expect(effectiveWorkspace(B, [])).toBeNull();
  });
});

describe("composer options: folder", () => {
  it("sends a message with no working folder at all: nothing blocks it and the request carries no folder", async () => {
    const ipc = await open({ allowedRoots: [] });
    expect(folderChip()).toHaveTextContent("Chọn thư mục");
    expect(screen.queryByRole("alert")).toBeNull();
    const req = await send(ipc);
    expect(req.text).toBe("xin chào");
    expect(req.workspace).toBeUndefined();
  });

  it("shows a single folder by name with its full path, and sends it with the default model", async () => {
    const ipc = await open({ allowedRoots: [A] });
    fireEvent.click(folderChip());
    expect(within(list()).queryByRole("option", { name: /Tất cả/ })).toBeNull();
    key("Escape");
    expect(folderChip()).toHaveTextContent(/^alpha$/);
    expect(folderChip()).toHaveAccessibleName(`Thư mục làm việc: ${A}`);
    expect(folderChip()).toHaveAttribute("title", A);
    expect(await send(ipc)).toEqual({ sessionId: null, text: "xin chào", model: null, workspace: A });
  });

  it("choosing a folder changes the chip, the request and the stored choice; focus goes back to the input", async () => {
    const ipc = await open();
    fireEvent.click(folderChip());
    expect(option(/Tất cả thư mục/)).toHaveAttribute("aria-selected", "true");
    expect(option(/^beta/)).toHaveAttribute("aria-selected", "false");
    fireEvent.click(option(/^beta/));
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(input()).toHaveFocus();
    expect(folderChip()).toHaveTextContent("beta");
    expect(localStorage.getItem(WORKSPACE_KEY)).toBe(B);
    expect(ipc.count("agent_send")).toBe(0);
    expect((await send(ipc)).workspace).toBe(B);
  });

  it("with several folders a run sees all of them until one is picked, and can go back to all", async () => {
    const ipc = await open();
    expect(folderChip()).toHaveTextContent(/^Tất cả thư mục \(2\)$/);
    expect(await send(ipc)).toEqual({ sessionId: null, text: "xin chào", model: null });
  });

  it("picking all folders again clears the stored folder", async () => {
    localStorage.setItem(WORKSPACE_KEY, B);
    const ipc = await open();
    fireEvent.click(folderChip());
    fireEvent.click(option(/Tất cả thư mục/));
    expect(folderChip()).toHaveTextContent("Tất cả thư mục (2)");
    expect(localStorage.getItem(WORKSPACE_KEY)).toBeNull();
    expect(await send(ipc)).not.toHaveProperty("workspace");
  });

  it("restores the stored folder, and falls back to all folders when it is no longer allowed", async () => {
    localStorage.setItem(WORKSPACE_KEY, B);
    const first = await open();
    expect(folderChip()).toHaveTextContent("beta");
    first.unmount();
    localStorage.setItem(WORKSPACE_KEY, "/gone");
    const ipc = await open();
    expect(folderChip()).toHaveTextContent("Tất cả thư mục (2)");
    expect(await send(ipc)).not.toHaveProperty("workspace");
  });

  it("adds a folder through the native picker and selects it", async () => {
    const ipc = await open({}, () => "/data/gamma");
    fireEvent.click(folderChip());
    fireEvent.click(option("Thêm thư mục…"));
    await waitFor(() => expect(folderChip()).toHaveTextContent("gamma"));
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(input()).toHaveFocus();
    fireEvent.click(folderChip());
    expect(within(list()).getAllByRole("option")).toHaveLength(5);
    expect(option(/gamma/)).toHaveAttribute("aria-selected", "true");
    expect((await send(ipc)).workspace).toBe("/data/gamma");
  });

  it("without folders the chip opens the picker directly, once, and nothing is sent as workspace when cancelled", async () => {
    let answer!: (v: null) => void;
    const ipc = await open({ allowedRoots: [] }, () => new Promise((r) => { answer = r; }));
    expect(folderChip()).toHaveTextContent("Chọn thư mục");
    fireEvent.click(folderChip());
    fireEvent.click(folderChip());
    await settle();
    expect(ipc.count("workspace_pick")).toBe(1);
    expect(screen.queryByRole("listbox")).toBeNull();
    await act(async () => answer(null));
    expect(folderChip()).toHaveTextContent("Chọn thư mục");
    expect(await send(ipc)).toEqual({ sessionId: null, text: "xin chào", model: null });
  });

  it.each([[[A]], [[]]])("shows a picker error in the menu (folders: %j)", async (allowedRoots) => {
    await open({ allowedRoots }, () => Promise.reject({ code: "E_CONFIG", message: "allowed root is too broad", detail: null }));
    fireEvent.click(folderChip());
    if (allowedRoots.length > 0) fireEvent.click(option("Thêm thư mục…"));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Không thêm được thư mục này");
    expect(alert).toHaveTextContent("allowed root is too broad");
    expect(list()).toBeInTheDocument();
  });

  it.each(["error", "added"])("a picker that ends during a run (%s) opens no menu and takes no focus, then or later", async (outcome) => {
    let finish!: () => void;
    const ipc = await open({ allowedRoots: [] }, () => new Promise((resolve, reject) => {
      finish = () => (outcome === "added" ? resolve("/data/gamma") : reject({ code: "E_CONFIG", message: "too broad", detail: null }));
    }));
    fireEvent.click(folderChip());
    await send(ipc);
    const log = screen.getByRole("log");
    log.focus();
    await act(async () => finish());
    await settle();
    await act(async () => { await emit("agent:done", { runId: "r1", sessionId: "s1", stopReason: "end_turn", rounds: 1, usage: null }); });
    expect(folderChip()).toBeEnabled();
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(log).toHaveFocus();
    expect(folderChip()).toHaveTextContent(outcome === "added" ? "gamma" : "Chọn thư mục");
  });

  it("a refused folder is explained as such, without the backend's marker", async () => {
    installIpc((cmd) => {
      if (cmd === "agent_send") throw { code: "E_CONFIG", message: "reworded", detail: "workspace_not_allowed" };
      return cmd === "sessions_list" || cmd === "skills_list" ? [] : null;
    });
    render(<Host initial={defaultSettings({ allowedRoots: [A] })} />);
    await settle();
    fireEvent.change(input(), { target: { value: "xin chào" } });
    fireEvent.keyDown(input(), { key: "Enter" });
    expect(await screen.findByText(/không còn trong danh sách được phép/)).toBeInTheDocument();
    expect(screen.queryByText(/workspace_not_allowed/)).toBeNull();
    expect(screen.queryByText(/Chưa có khóa API/)).toBeNull();
  });

  it("a folder added here survives a theme change, which saves the whole settings object", async () => {
    const ipc = backend({}, () => "/data/gamma");
    render(<App />);
    await screen.findByRole("button", { name: /^Thư mục làm việc:/ });
    fireEvent.click(folderChip());
    fireEvent.click(option("Thêm thư mục…"));
    await waitFor(() => expect(folderChip()).toHaveTextContent("gamma"));
    fireEvent.click(screen.getByRole("button", { name: /^Giao diện:/ }));
    await waitFor(() => expect(ipc.count("settings_save")).toBe(1));
    expect(ipc.store.settings.allowedRoots).toEqual([A, B, "/data/gamma"]);
  });
});

describe("composer options: model", () => {
  it("a preset is sent and stored; the default goes back to null", async () => {
    const ipc = await open();
    expect(modelChip()).toHaveTextContent("claude-opus-5-5");
    fireEvent.click(modelChip());
    expect(within(list()).getAllByRole("option").map((o) => o.textContent?.replace("✓", ""))).toEqual([
      "Mặc định (claude-opus-5-5)", "claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5", "claude-fable-5-2", "Khác…",
    ]);
    expect(option(/Mặc định/)).toHaveAttribute("aria-selected", "true");
    fireEvent.click(option("claude-sonnet-5-6"));
    expect(modelChip()).toHaveTextContent("claude-sonnet-5-6");
    expect(localStorage.getItem(MODEL_KEY)).toBe("claude-sonnet-5-6");
    fireEvent.click(modelChip());
    fireEvent.click(option(/Mặc định/));
    expect(localStorage.getItem(MODEL_KEY)).toBeNull();
    fireEvent.click(modelChip());
    fireEvent.click(option("claude-haiku-5-5"));
    expect((await send(ipc)).model).toBe("claude-haiku-5-5");
  });

  it("refuses an invalid custom model and accepts a valid one", async () => {
    const ipc = await open();
    fireEvent.click(modelChip());
    fireEvent.click(option("Khác…"));
    const field = screen.getByLabelText("Tên model");
    expect(field).toHaveFocus();
    fireEvent.change(field, { target: { value: "mô hình" } });
    fireEvent.click(screen.getByRole("button", { name: "Áp dụng" }));
    expect(screen.getByRole("alert")).toHaveTextContent("1-100 ký tự");
    expect(field).toHaveAttribute("aria-invalid", "true");
    expect(modelChip()).toHaveTextContent("claude-opus-5-5");
    expect(localStorage.getItem(MODEL_KEY)).toBeNull();
    fireEvent.change(field, { target: { value: " my-model:1 " } });
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Áp dụng" }));
    expect(modelChip()).toHaveTextContent("my-model:1");
    expect(input()).toHaveFocus();
    fireEvent.click(modelChip());
    expect(option("Khác…")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByLabelText("Tên model")).toHaveValue("my-model:1");
    expect(list()).toHaveFocus();
    expect((await send(ipc)).model).toBe("my-model:1");
  });

  it("restores a stored model and ignores a corrupted one", async () => {
    localStorage.setItem(MODEL_KEY, "claude-fable-5-2");
    const first = await open();
    expect(modelChip()).toHaveTextContent("claude-fable-5-2");
    first.unmount();
    localStorage.setItem(MODEL_KEY, "bad model");
    const ipc = await open();
    expect(modelChip()).toHaveTextContent("claude-opus-5-5");
    expect((await send(ipc)).model).toBeNull();
  });
});

describe("composer options: menu behaviour", () => {
  it("arrows wrap, Home/End jump, Enter and Space choose, a held Enter does not", async () => {
    await open();
    expect(modelChip()).toHaveAttribute("aria-haspopup", "listbox");
    expect(modelChip()).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(modelChip());
    expect(modelChip()).toHaveAttribute("aria-expanded", "true");
    expect(list()).toHaveFocus();
    expect(activeText()).toContain("Mặc định");
    key("ArrowUp");
    expect(activeText()).toBe("Khác…");
    key("ArrowDown");
    expect(activeText()).toContain("Mặc định");
    key("End");
    expect(activeText()).toBe("Khác…");
    key("Home");
    key("ArrowDown");
    expect(activeText()).toBe("claude-opus-5-6");
    key("Enter", { repeat: true });
    expect(list()).toBeInTheDocument();
    key("Enter");
    expect(modelChip()).toHaveTextContent("claude-opus-5-6");
    fireEvent.click(folderChip());
    key("End");
    key("ArrowUp");
    key(" ");
    expect(folderChip()).toHaveTextContent("beta");
  });

  it("Escape closes and focuses the chip; a click outside or the other chip closes too", async () => {
    await open();
    fireEvent.click(folderChip());
    key("Escape");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(folderChip()).toHaveFocus();
    fireEvent.click(modelChip());
    fireEvent.click(option("Khác…"));
    fireEvent.keyDown(screen.getByLabelText("Tên model"), { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(modelChip()).toHaveFocus();
    fireEvent.click(folderChip());
    fireEvent.click(modelChip());
    expect(screen.getAllByRole("listbox")).toHaveLength(1);
    expect(list()).toHaveAccessibleName("Model");
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("a click on plain text in the menu keeps it open", async () => {
    localStorage.setItem(WORKSPACE_KEY, B);
    await open();
    render(<main tabIndex={-1} />);
    fireEvent.click(folderChip());
    const path = screen.getByText(B, { selector: ".path" });
    fireEvent.mouseDown(path);
    // What a browser does next and jsdom does not: focus the nearest focusable ancestor.
    const target = path.closest<HTMLElement>("[tabindex]") ?? screen.getAllByRole("main")[0];
    act(() => target.focus());
    expect(list()).toBeInTheDocument();
    fireEvent.keyDown(target, { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("closes the skill list so that only one list is open, and keeps the draft", async () => {
    await open();
    fireEvent.change(input(), { target: { value: "/re" } });
    expect(await screen.findByRole("listbox", { name: "Gợi ý skill" })).toBeInTheDocument();
    fireEvent.click(modelChip());
    expect(list()).toHaveAccessibleName("Model");
    expect(input()).toHaveValue("/re");
  });

  it("both chips are disabled and an open menu closes while a run is active", async () => {
    const ipc = await open();
    fireEvent.change(input(), { target: { value: "go" } });
    fireEvent.click(folderChip());
    fireEvent.keyDown(input(), { key: "Enter" });
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect(folderChip()).toBeDisabled();
    expect(modelChip()).toBeDisabled();
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("is shown for the CLI backend too: the stored choices are sent and the default model is the CLI's own", async () => {
    localStorage.setItem(MODEL_KEY, "claude-haiku-5-5");
    localStorage.setItem(WORKSPACE_KEY, B);
    const ipc = await open({ backend: "claudeCode" });
    expect(screen.getByTestId("cli-banner")).toBeInTheDocument();
    expect(modelChip()).toHaveAccessibleName("Model: claude-haiku-5-5");
    expect(folderChip()).toBeInTheDocument();
    expect(await send(ipc)).toMatchObject({ text: "xin chào", model: "claude-haiku-5-5", workspace: B });
  });

  it("names the CLI's own model as the default for the CLI backend, not the API one", async () => {
    await open({ backend: "claudeCode" });
    expect(modelChip()).toHaveAccessibleName("Model: Model mặc định");
    fireEvent.click(modelChip());
    expect(option("Mặc định của Claude Code")).toHaveAttribute("aria-selected", "true");
    expect(within(list()).queryByText(/^Mặc định \(/)).toBeNull();
  });
});

describe("composer options: effort (Claude Code)", () => {
  const chip = () => screen.getByRole("button", { name: /^Mức suy luận:/ });

  it("is offered for the CLI backend only, is remembered and is sent with the message", async () => {
    localStorage.clear();
    const ipc = backend({ backend: "claudeCode" });
    render(<ChatScreen backend="claudeCode" settings={{ ...defaultSettings(), backend: "claudeCode" }} />);
    await settle();
    fireEvent.click(chip());
    fireEvent.click(option("Cao"));
    expect(chip()).toHaveTextContent("Cao");
    expect(localStorage.getItem("hermes.chat.effort")).toBe("high");
    fireEvent.change(input(), { target: { value: "hi" } });
    await send(ipc);
    expect((ipc.last("agent_send")?.args as { req: { effort?: string } }).req.effort).toBe("high");
  });

  it("is not offered on the API backend", async () => {
    await open();
    expect(screen.queryByRole("button", { name: /^Mức suy luận:/ })).toBeNull();
  });
});
