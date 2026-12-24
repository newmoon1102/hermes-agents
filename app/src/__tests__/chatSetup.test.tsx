import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AppSettings } from "../api/types";
import { ChatScreen } from "../screens/ChatScreen";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const slot = (present: boolean) => ({ present, storage: present ? "keychain" : "none" });

function backend(over: Partial<AppSettings>, keyPresent: boolean, pick: string | null = null) {
  const store = { settings: defaultSettings(over) };
  const ipc = installIpc(async (cmd) => {
    switch (cmd) {
      case "secret_status": return { anthropicKey: slot(keyPresent), braveKey: slot(false), fptKey: slot(false) };
      case "settings_get": return store.settings;
      case "workspace_pick":
        if (pick) store.settings = { ...store.settings, allowedRoots: [...store.settings.allowedRoots, pick] };
        return pick;
      case "sessions_list": return [];
      case "skills_list": return [];
      default: return null;
    }
  });
  return { ...ipc, store };
}
const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 20)); });
const bar = () => screen.queryByRole("region", { name: "Việc cần làm trước khi bắt đầu" });

describe("chat setup bar", () => {
  it("lists only what is missing: key and folder -> two steps", async () => {
    backend({ allowedRoots: [] }, false);
    render(<ChatScreen backend="api" settings={defaultSettings({ allowedRoots: [] })} />);
    await settle();
    expect(bar()).toHaveTextContent("Còn 2 bước để bắt đầu");
    expect(screen.getByRole("button", { name: "Mở Cài đặt" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Thêm thư mục" })).toBeInTheDocument();
  });

  it("with a key but no folder it shows one step, and the folder button picks and reports to the owner of the settings", async () => {
    const ipc = backend({ allowedRoots: [] }, true, "C:\\work\\alpha");
    const onSettings = vi.fn();
    render(<ChatScreen backend="api" settings={defaultSettings({ allowedRoots: [] })} onSettings={onSettings} />);
    await settle();
    expect(bar()).toHaveTextContent("Còn 1 bước để bắt đầu");
    expect(screen.queryByRole("button", { name: "Mở Cài đặt" })).toBeNull();
    fireEvent.click(within(bar()!).getByRole("button", { name: "Thêm thư mục" }));
    await waitFor(() => expect(onSettings).toHaveBeenCalled());
    expect(ipc.count("workspace_pick")).toBe(1);
    expect(onSettings.mock.calls[0][0].allowedRoots).toEqual(["C:\\work\\alpha"]);
  });

  it("is gone when both are set, and the key button leads to Settings", async () => {
    backend({}, true);
    render(<ChatScreen backend="api" settings={defaultSettings()} />);
    await settle();
    expect(bar()).toBeNull();
    const onOpen = vi.fn();
    backend({}, false);
    render(<ChatScreen backend="api" settings={defaultSettings()} onOpenSettings={onOpen} />);
    await settle();
    fireEvent.click(screen.getByRole("button", { name: "Mở Cài đặt" }));
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("an unknown key state shows no key hint, and the CLI backend never asks for a key", async () => {
    installIpc(async (cmd) => { if (cmd === "secret_status") throw { code: "E_INTERNAL", message: "x" }; return cmd === "sessions_list" || cmd === "skills_list" ? [] : null; });
    const { unmount } = render(<ChatScreen backend="api" settings={defaultSettings()} />);
    await settle();
    expect(bar()).toBeNull();
    unmount();
    backend({}, false);
    render(<ChatScreen backend="claudeCode" settings={defaultSettings({ backend: "claudeCode" })} />);
    await settle();
    expect(bar()).toBeNull();
  });
});
