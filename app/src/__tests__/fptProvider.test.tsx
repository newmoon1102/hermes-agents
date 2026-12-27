import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSettings, SecretSlot } from "../api/types";
import { TaskForm } from "../components/TaskForm";
import { ChatScreen } from "../screens/ChatScreen";
import { SettingsScreen } from "../screens/SettingsScreen";
import { FPT_MODELS, isModelId, MODEL_KEY, MODEL_KEYS, MODEL_PRESETS, modelPresets } from "../state/composerOptions";
import { validateSettings } from "../state/settings";
import { toDraft, validateTask } from "../state/tasks";
import { defaultSettings, task } from "../test/fixtures";
import { installIpc } from "../test/ipc";
import { pickSection } from "../test/settings";

const none: SecretSlot = { present: false, storage: "none" };
const stored: SecretSlot = { present: true, storage: "keychain" };
const fpt = (over: Partial<AppSettings> = {}) => defaultSettings({ provider: "fpt", ...over });

beforeEach(() => localStorage.clear());

describe("FPT provider: helpers", () => {
  it("validates the base URL and the model for either provider", () => {
    for (const provider of ["anthropic", "fpt"] as const) {
      const s = defaultSettings({ provider });
      expect(validateSettings(s)).toEqual({});
      for (const fptBaseUrl of ["https://a.example:8443/v1", "https://a.example/", "http://127.0.0.1:9000", "http://localhost"])
        expect(validateSettings({ ...s, fptBaseUrl })).toEqual({});
      for (const fptBaseUrl of [
        "", "a.example", "http://a.example", "http://localhost.evil.example", "https://u:p@a.example", "https://a.example?x=1", "https://a.example/#f",
        "https://a.example/a b", "https://a.example/%41", "ftp://a.example", `https://a.example/${"x".repeat(200)}`,
      ]) expect(validateSettings({ ...s, fptBaseUrl })).toEqual({ fptBaseUrl: "settings.invalidFptBaseUrl" });
      for (const fptModel of ["", "a b", " a", "x".repeat(101)])
        expect(validateSettings({ ...s, fptModel })).toEqual({ fptModel: "composer.badModel" });
    }
  });

  it("offers the models of the provider that a run really uses", () => {
    expect(modelPresets(defaultSettings())).toEqual(MODEL_PRESETS);
    expect(modelPresets(fpt())).toEqual(FPT_MODELS);
    expect(modelPresets(fpt({ fptModel: "gpt-oss-20b" }))).toEqual(["gpt-oss-20b", ...FPT_MODELS]);
    expect(modelPresets(fpt({ backend: "claudeCode" }))).toEqual(MODEL_PRESETS);
    expect(FPT_MODELS.every(isModelId)).toBe(true);
  });

  it("accepts a slash in a typed model name only for FPT", () => {
    const d = { ...toDraft(null, ["/w"]), title: "a", request: "b", model: "?other", customModel: "org/model" };
    expect(validateTask(d, ["/w"], false, "fpt")).toEqual({});
    expect(validateTask(d, ["/w"])).toHaveProperty("customModel");
  });
});

describe("FPT provider: Settings", () => {
  async function open(settings: AppSettings, fptKey = none) {
    const secrets = { anthropicKey: none, braveKey: none, fptKey };
    const ipc = installIpc((cmd, args) => {
      switch (cmd) {
        case "settings_get": return settings;
        case "settings_save": return args!.settings;
        case "secret_status": return secrets;
        case "secret_set": return { ...secrets, fptKey: stored };
        case "secret_clear": return { ...secrets, fptKey: none };
        default: return null;
      }
    });
    render(<SettingsScreen onSaved={vi.fn()} />);
    return { ipc, select: await screen.findByLabelText("Nhà cung cấp") };
  }
  const KEY = "Khóa API FPT Smart Cloud (chỉ ghi)";
  const save = () => fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
  const keyField = () => within(screen.getByLabelText(KEY).closest<HTMLElement>(".field")!);

  it("shows the FPT fields and what is sent where once FPT is chosen, and saves them", async () => {
    const { ipc, select } = await open(defaultSettings());
    expect(select).toHaveValue("anthropic");
    // The FPT key sits in "Khóa bí mật", right below the Anthropic key, whatever provider is chosen.
    expect(screen.getAllByLabelText(/Khóa API .* \(chỉ ghi\)/)).toHaveLength(3);
    expect(screen.getAllByLabelText(/Khóa API .* \(chỉ ghi\)/)[1]).toBe(screen.getByLabelText(KEY));
    expect(screen.getByLabelText(KEY).closest("fieldset")).toBe(screen.getByLabelText("Khóa API Anthropic (chỉ ghi)").closest("fieldset"));
    expect(screen.queryByText("Nhà cung cấp mô hình (API)")).toBeNull();
    expect(screen.getByText(/nhập khóa API Anthropic/)).toBeInTheDocument();
    fireEvent.change(select, { target: { value: "fpt" } });
    expect(screen.getByText(/nhập khóa API FPT Smart Cloud/)).toBeInTheDocument();
    expect(select).toHaveAccessibleDescription(/Claude Code CLI bỏ qua/);
    await pickSection("Mô hình");
    const notes = screen.getByRole("list", { name: /Cần biết khi dùng FPT/ });
    expect(notes).toHaveTextContent(/nội dung file agent đọc và kết quả công cụ được gửi tới FPT.*chưa được kiểm chứng.*Không có bộ nhớ đệm/);
    // One model field for every provider: its value and suggestions follow the provider.
    expect(screen.getAllByLabelText("Mô hình")).toHaveLength(1);
    expect(screen.queryByText("Mô hình Claude")).toBeNull();
    fireEvent.change(select, { target: { value: "anthropic" } });
    const claude = screen.getByLabelText<HTMLInputElement>("Mô hình");
    expect(claude).toHaveValue("claude-opus-5-5");
    expect([...claude.list!.options].map((o) => o.value)).toEqual([...MODEL_PRESETS]);
    fireEvent.change(select, { target: { value: "fpt" } });
    expect(screen.getByLabelText("Địa chỉ API của FPT")).toHaveValue("https://mkp-api.fptcloud.com");
    const model = screen.getByLabelText<HTMLInputElement>("Mô hình");
    expect(model).toHaveValue("Llama-3.3-70B-Instruct");
    expect([...model.list!.options].map((o) => o.value)).toEqual(FPT_MODELS);
    fireEvent.change(model, { target: { value: "QwQ-32B" } });
    fireEvent.change(screen.getByLabelText("Địa chỉ API của FPT"), { target: { value: "https://mkp-api.fptcloud.jp" } });
    save();
    await waitFor(() => expect(ipc.last("settings_save")?.args).toEqual({
      settings: fpt({ fptModel: "QwQ-32B", fptBaseUrl: "https://mkp-api.fptcloud.jp" }),
    }));
  });

  it.each(["button", "Enter"])("stores the key with the %s without saving the settings, never shows it again, and clears it", async (how) => {
    const { ipc } = await open(fpt());
    await pickSection("Khóa bí mật");
    const input = screen.getByLabelText(KEY);
    expect(input).toHaveAttribute("type", "password");
    await waitFor(() => expect(input).toHaveAccessibleDescription(/Chưa có/));
    expect(keyField().getByRole("button", { name: "Xóa khóa" })).toBeDisabled();
    fireEvent.change(input, { target: { value: "fpt-secret" } });
    if (how === "button") fireEvent.click(keyField().getByRole("button", { name: "Lưu khóa" }));
    else expect(fireEvent.keyDown(input, { key: "Enter" })).toBe(false); // default prevented: no form submit
    await waitFor(() => expect(input).toHaveAccessibleDescription(/Đã lưu trong Keychain/));
    expect(ipc.last("secret_set")?.args).toEqual({ slot: "fptKey", value: "fpt-secret" });
    expect(input).toHaveValue("");
    expect(document.body.innerHTML).not.toContain("fpt-secret");
    expect(ipc.count("settings_save")).toBe(0);
    expect(screen.queryByText(/^Lần đầu sử dụng/)).toBeNull(); // the Anthropic key is not needed
    fireEvent.click(keyField().getByRole("button", { name: "Xóa khóa" }));
    await waitFor(() => expect(input).toHaveAccessibleDescription(/Chưa có/));
    expect(ipc.last("secret_clear")?.args).toEqual({ slot: "fptKey" });
  });

  it("does not count the FPT key for Anthropic", async () => {
    await open(defaultSettings(), stored);
    expect(await screen.findByText(/nhập khóa API Anthropic/)).toBeInTheDocument();
  });

  it("refuses a bad URL and model, and keeps them visible after switching to Anthropic", async () => {
    const { ipc, select } = await open(fpt(), stored);
    fireEvent.change(screen.getByLabelText("Địa chỉ API của FPT"), { target: { value: "http://a.example" } });
    fireEvent.change(screen.getByLabelText("Mô hình"), { target: { value: "" } });
    fireEvent.change(select, { target: { value: "anthropic" } });
    expect(screen.queryByLabelText("Địa chỉ API của FPT")).toBeNull();
    save();
    const url = await screen.findByLabelText("Địa chỉ API của FPT");
    await waitFor(() => expect(url).toHaveFocus());
    expect(url).toBeInvalid();
    expect(url).toHaveAccessibleDescription(/Nhập địa chỉ dạng https/);
    expect(screen.getByLabelText("Mô hình")).toBeInvalid();
    expect(ipc.count("settings_save")).toBe(0);
  });
});

describe("FPT provider: model choice", () => {
  const chip = () => screen.getByRole("button", { name: /^Model:/ });
  const names = () => within(screen.getByRole("listbox")).getAllByRole("option").map((o) => o.textContent?.replace("✓", ""));

  function chat(fail?: string) {
    const ipc = installIpc((cmd) => {
      if (cmd === "agent_send") {
        if (fail) throw { code: fail, message: "x", detail: null };
        return { runId: "r1", sessionId: "s1" };
      }
      return cmd === "sessions_list" || cmd === "skills_list" ? [] : null;
    });
    return ipc;
  }
  const send = () => {
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "xin chào" } });
    fireEvent.keyDown(screen.getByLabelText("Tin nhắn"), { key: "Enter" });
  };

  it("the chat menu follows the provider and each provider keeps its own choice", async () => {
    localStorage.setItem(MODEL_KEY, "claude-haiku-5-5");
    const ipc = chat();
    const view = render(<ChatScreen settings={fpt({ fptModel: "gpt-oss-20b" })} />);
    expect(chip()).toHaveTextContent("gpt-oss-20b");
    fireEvent.click(chip());
    expect(names()).toEqual(["Mặc định (gpt-oss-20b)", "gpt-oss-20b", ...FPT_MODELS, "Khác…"]);
    fireEvent.click(screen.getByRole("option", { name: "Khác…" }));
    fireEvent.change(screen.getByLabelText("Tên model"), { target: { value: "org/m" } });
    fireEvent.click(screen.getByRole("button", { name: "Áp dụng" }));
    expect(chip()).toHaveTextContent("org/m");
    expect([MODEL_KEYS.fpt, MODEL_KEY].map((k) => localStorage.getItem(k))).toEqual(["org/m", "claude-haiku-5-5"]);
    view.rerender(<ChatScreen settings={defaultSettings()} />);
    expect(chip()).toHaveTextContent("claude-haiku-5-5");
    view.rerender(<ChatScreen settings={fpt()} />);
    send();
    await waitFor(() => expect(ipc.last("agent_send")?.args).toMatchObject({ req: { model: "org/m" } }));
  });

  it.each(["E_CONFIG", "E_AUTH"])("%s names the FPT key", async (code) => {
    chat(code);
    render(<ChatScreen settings={fpt()} />);
    send();
    expect(await screen.findByText(/^Chưa có khóa API FPT Smart Cloud/)).toBeInTheDocument();
  });

  it("the task form offers the FPT models, and Claude models with the CLI", async () => {
    installIpc((cmd) => (cmd === "skills_list" ? [] : null));
    const form = (settings: AppSettings, model: string) => render(
      <TaskForm initial={task("a", { model })} settings={settings} onSettings={vi.fn()} run={vi.fn()} onDone={vi.fn()} onCancel={vi.fn()} />,
    );
    const options = () => [...screen.getByLabelText<HTMLSelectElement>("Model").options].map((o) => o.text);
    const view = form(fpt(), "QwQ-32B");
    expect(options()).toEqual(["Mặc định (Llama-3.3-70B-Instruct)", ...FPT_MODELS, "Khác…"]);
    expect(screen.getByLabelText("Model")).toHaveValue("QwQ-32B");
    view.unmount();
    form(fpt({ backend: "claudeCode" }), "claude-haiku-5-5");
    expect(options()).toEqual(["Mặc định của Claude Code CLI", ...MODEL_PRESETS, "Khác…"]);
    expect(screen.getByLabelText("Model")).toHaveValue("claude-haiku-5-5");
    await screen.findByRole("option", { name: "Không dùng" });
  });
});
