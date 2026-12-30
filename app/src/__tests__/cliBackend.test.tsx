import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ChatScreen } from "../screens/ChatScreen";
import { SettingsScreen } from "../screens/SettingsScreen";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";
import { pickSection } from "../test/settings";

function settingsIpc(check: unknown, initial = defaultSettings()) {
  return installIpc((cmd, args) => {
    switch (cmd) {
      case "settings_get": return initial;
      case "settings_save": return (args as { settings: unknown }).settings;
      case "secret_status": return { anthropicKey: { present: false, storage: "none" } };
      case "cli_check": return check;
      default: return null;
    }
  });
}

describe("Settings backend section", () => {
  it("renders_backend_section_with_api_default", async () => {
    settingsIpc(null);
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Backend");
    expect(await screen.findByRole("radio", { name: /^API \(Anthropic hoặc FPT/ })).toBeChecked();
    expect(screen.getByRole("radio", { name: "Claude Code CLI" })).not.toBeChecked();
    expect(screen.queryByRole("button", { name: "Kiểm tra Claude Code" })).toBeNull();
  });

  it("claudeCode_shows_mode_path_and_check_button", async () => {
    settingsIpc(null);
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Backend");
    fireEvent.click(await screen.findByRole("radio", { name: "Claude Code CLI" }));
    expect(screen.getByLabelText("Chế độ Claude Code")).toBeInTheDocument();
    expect(screen.getByLabelText(/Đường dẫn tới claude/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Kiểm tra Claude Code" })).toBeInTheDocument();
    expect(screen.getByText(/đều chờ bạn duyệt/)).toBeInTheDocument();
  });

  it("cli_check_found_shows_path_and_version", async () => {
    const ipc = settingsIpc({ found: true, path: "/usr/bin/claude", version: "2.1.0", message: null });
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Backend");
    fireEvent.click(await screen.findByRole("radio", { name: "Claude Code CLI" }));
    fireEvent.click(screen.getByRole("button", { name: "Kiểm tra Claude Code" }));
    expect(await screen.findByText(/\/usr\/bin\/claude.*2\.1\.0/)).toBeInTheDocument();
    expect(ipc.count("cli_check")).toBe(1);
  });

  it("cli_check_not_found_shows_message", async () => {
    settingsIpc({ found: false, path: null, version: null, message: "claude not on PATH" });
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Backend");
    fireEvent.click(await screen.findByRole("radio", { name: "Claude Code CLI" }));
    fireEvent.click(screen.getByRole("button", { name: "Kiểm tra Claude Code" }));
    expect(await screen.findByText(/Không tìm thấy Claude Code\. claude not on PATH/)).toBeInTheDocument();
  });

  it("check_button_disabled_while_cliPath_dirty", async () => {
    const ipc = settingsIpc({ found: true, path: "/x", version: "1", message: null });
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Backend");
    fireEvent.click(await screen.findByRole("radio", { name: "Claude Code CLI" }));
    const btn = screen.getByRole("button", { name: "Kiểm tra Claude Code" });
    expect(btn).toBeEnabled();
    fireEvent.change(screen.getByLabelText(/Đường dẫn tới claude/), { target: { value: "/opt/claude" } });
    expect(btn).toBeDisabled();
    expect(screen.getByText("Lưu trước khi kiểm tra.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(ipc.count("settings_save")).toBe(1));
    await waitFor(() => expect(screen.getByRole("button", { name: "Kiểm tra Claude Code" })).toBeEnabled());
    expect(screen.queryByText("Lưu trước khi kiểm tra.")).toBeNull();
  });

  it("save_sends_new_backend_fields", async () => {
    const ipc = settingsIpc(null);
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Backend");
    fireEvent.click(await screen.findByRole("radio", { name: "Claude Code CLI" }));
    fireEvent.change(screen.getByLabelText("Chế độ Claude Code"), { target: { value: "acceptEdits" } });
    fireEvent.change(screen.getByLabelText(/Đường dẫn tới claude/), { target: { value: "/opt/claude" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(ipc.count("settings_save")).toBe(1));
    const sent = (ipc.last("settings_save")?.args as { settings: Record<string, unknown> }).settings;
    expect(sent).toMatchObject({ backend: "claudeCode", cliMode: "acceptEdits", cliPath: "/opt/claude" });
  });
});

const fire = (name: string, payload: unknown) => act(async () => { await emit(name, payload); });

describe("Chat CLI banner", () => {
  it("shows_banner_only_for_claudeCode", async () => {
    installIpc((cmd) => (cmd === "sessions_list" ? [] : null));
    const { rerender } = render(<ChatScreen backend="api" />);
    expect(screen.queryByTestId("cli-banner")).toBeNull();
    rerender(<ChatScreen backend="claudeCode" />);
    expect(screen.getByTestId("cli-banner")).toHaveTextContent(/Claude Code CLI/);
  });

  it("e_auth_in_claudeCode_shows_login_hint", async () => {
    installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "agent_send") return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      return null;
    });
    render(<ChatScreen backend="claudeCode" />);
    await new Promise((r) => setTimeout(r, 20));
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "hi" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await screen.findByRole("button", { name: "Dừng" });
    await fire("agent:error", { runId: "r1", error: { code: "E_AUTH", message: "not logged in", detail: null } });
    expect(await screen.findByText(/chưa đăng nhập hoặc phiên đăng nhập đã hết hạn/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Đăng nhập Claude Code" })).toBeInTheDocument();
    expect(screen.queryByText(/Chưa có khóa API/)).toBeNull();
  });

  it("e_config_in_claudeCode_shows_backend_message_not_no_key", async () => {
    installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "agent_send") return { runId: "r2", sessionId: "33333333-3333-3333-3333-333333333333" };
      return null;
    });
    render(<ChatScreen backend="claudeCode" />);
    await new Promise((r) => setTimeout(r, 20));
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "hi" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await screen.findByRole("button", { name: "Dừng" });
    await fire("agent:error", { runId: "r2", error: { code: "E_CONFIG", message: "claude not found", detail: null } });
    expect(await screen.findByText(/claude not found/)).toBeInTheDocument();
    expect(screen.queryByText(/Chưa có khóa API/)).toBeNull();
  });
});
