import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createElement } from "react";
import { describe, expect, it, vi } from "vitest";
import type { AppSettings } from "../api/types";
import { SettingsScreen } from "../screens/SettingsScreen";
import { addRoot, removeRoot, validateSettings } from "../state/settings";
import { installIpc } from "../test/ipc";

const base: AppSettings = {
  anthropicModel: "claude-opus-5-5", allowedRoots: ["C:\\w"], shellEnabled: true, shellTimeoutSecs: 60,
  maxToolRounds: 25, connectTimeoutSecs: 10, streamIdleTimeoutSecs: 120, injectMemory: true,
  schedulesEnabled: true, theme: "system", backend: "api", cliMode: "readOnly", cliPath: "",
  contextBudgetTokens: 150000, webFetchEnabled: true, webSearchEnabled: true, notifyTasks: true, taskCache1h: true,
};

describe("settings validation", () => {
  it("accepts_defaults", () => expect(validateSettings(base)).toEqual({}));
  it("rejects_empty_model", () =>
    expect(validateSettings({ ...base, anthropicModel: "  " }).anthropicModel).toBe("settings.invalidModel"));
  it("enforces_shell_timeout_and_round_ranges", () => {
    expect(validateSettings({ ...base, shellTimeoutSecs: 0 }).shellTimeoutSecs).toBe("settings.invalidRange");
    expect(validateSettings({ ...base, shellTimeoutSecs: 301 }).shellTimeoutSecs).toBe("settings.invalidRange");
    expect(validateSettings({ ...base, shellTimeoutSecs: 300 })).toEqual({});
    expect(validateSettings({ ...base, maxToolRounds: 101 }).maxToolRounds).toBe("settings.invalidRange");
    expect(validateSettings({ ...base, maxToolRounds: NaN }).maxToolRounds).toBe("settings.invalidNumber");
  });
  it("rejects_bad_network_numbers", () => {
    const e = validateSettings({ ...base, connectTimeoutSecs: 0, streamIdleTimeoutSecs: 1.5 });
    expect(e.connectTimeoutSecs).toBe("settings.invalidNumber");
    expect(e.streamIdleTimeoutSecs).toBe("settings.invalidNumber");
  });
  it("adds_and_removes_roots_without_duplicates", () => {
    const a = addRoot(base, " C:\\x ");
    expect(a.allowedRoots).toEqual(["C:\\w", "C:\\x"]);
    expect(addRoot(a, "C:\\x").allowedRoots).toHaveLength(2);
    expect(addRoot(a, "   ")).toBe(a);
    expect(removeRoot(a, "C:\\w").allowedRoots).toEqual(["C:\\x"]);
  });
});

describe("1-hour cache for tasks in Settings", () => {
  it.each([[true, false], [false, true]])("loads and saves the switch (%s -> %s)", async (from, to) => {
    const onSaved = vi.fn();
    const ipc = installIpc((cmd, args) => {
      if (cmd === "settings_get") return { ...base, taskCache1h: from };
      return cmd === "settings_save" ? args!.settings : null;
    });
    render(createElement(SettingsScreen, { onSaved }));
    const box = await screen.findByRole("checkbox", { name: "Giữ bộ nhớ đệm 1 giờ cho việc nền" });
    expect((box as HTMLInputElement).checked).toBe(from);
    expect(box).toHaveAccessibleDescription(/quá 5 phút.*2 lần.*1,25 lần.*Không áp dụng cho Chat/);
    fireEvent.click(box);
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith({ ...base, taskCache1h: to }));
    expect(ipc.last("settings_save")?.args).toEqual({ settings: { ...base, taskCache1h: to } });
  });
});

describe("task notifications in Settings", () => {
  const open = async (notifyTasks: boolean, permission: string) => {
    const onSaved = vi.fn();
    const ipc = installIpc((cmd, args) => {
      if (cmd === "settings_get") return { ...base, notifyTasks };
      if (cmd === "settings_save") return args!.settings;
      if (cmd === "task_notify_check") return { permission };
      return null;
    });
    render(createElement(SettingsScreen, { onSaved }));
    return { ipc, onSaved, toggle: await screen.findByLabelText("Thông báo khi việc cần bạn hoặc đã xong") };
  };
  const denied = () => screen.queryByText(/^Hệ điều hành không cho/);

  it.each([[true, false], [false, true]])("saves the switch (%s -> %s)", async (from, to) => {
    const { ipc, onSaved, toggle } = await open(from, "granted");
    expect((toggle as HTMLInputElement).checked).toBe(from);
    fireEvent.click(toggle);
    expect(ipc.count("settings_save")).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith({ ...base, notifyTasks: to }));
    expect(ipc.last("settings_save")?.args).toEqual({ settings: { ...base, notifyTasks: to } });
    expect(denied()).toBeNull();
  });

  it("explains a refusal of the operating system only while the switch is on", async () => {
    const { toggle } = await open(true, "denied");
    await waitFor(() => expect(denied()).toBeInTheDocument());
    fireEvent.click(toggle);
    expect(denied()).toBeNull();
  });
});
