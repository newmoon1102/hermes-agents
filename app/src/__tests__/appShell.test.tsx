import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";
import { installIpc } from "../test/ipc";

const settings = {
  anthropicModel: "claude-opus-5-5", allowedRoots: ["C:\\w"], shellEnabled: true, shellTimeoutSecs: 60,
  maxToolRounds: 25, connectTimeoutSecs: 10, streamIdleTimeoutSecs: 120, injectMemory: true,
  schedulesEnabled: true, theme: "system", backend: "api", cliMode: "readOnly", cliPath: "", hooks: [],
};

function handler(cmd: string) {
  switch (cmd) {
    case "settings_get": case "settings_save": return settings;
    case "secret_status": return { anthropicKey: { present: true, storage: "keychain" } };
    case "proposals_list": return [];
    case "audit_list": return { items: [], total: 0, path: "a.jsonl" };
    default: return null;
  }
}

describe("App shell", () => {
  it("reaches all 9 screens from the sidebar in contract order", async () => {
    installIpc(handler);
    render(<App />);
    const nav = screen.getByRole("navigation", { name: "Điều hướng chính" });
    const items = within(nav).getAllByRole("button");
    expect(items.map((b) => b.textContent?.replace(/^\S+\s/, ""))).toEqual([
      "Trò chuyện", "Giao việc", "Phiên làm việc", "Bộ nhớ", "Kỹ năng", "Lịch chạy", "Hộp đề xuất", "Nhật ký", "Cài đặt",
    ]);
    const screens: [string, RegExp][] = [
      ["Giao việc", /^Giao việc$/],
      ["Phiên làm việc", /^Phiên làm việc$/],
      ["Bộ nhớ", /^Bộ nhớ$/],
      ["Kỹ năng", /^Kỹ năng$/],
      ["Lịch chạy", /^Lịch chạy$/],
    ];
    for (const [name, title] of screens) {
      fireEvent.click(within(nav).getByRole("button", { name }));
      expect(await screen.findByRole("heading", { level: 1, name: title })).toBeInTheDocument();
      expect(within(nav).getByRole("button", { name })).toHaveAttribute("aria-current", "page");
    }
    fireEvent.click(within(nav).getByRole("button", { name: "Hộp đề xuất" }));
    expect(await screen.findByText(/Chưa có đề xuất/)).toBeInTheDocument();
    fireEvent.click(within(nav).getByRole("button", { name: "Nhật ký" }));
    expect(await screen.findByText(/Chưa có thao tác nào/)).toBeInTheDocument();
    fireEvent.click(within(nav).getByRole("button", { name: "Cài đặt" }));
    expect(await screen.findByLabelText("Mô hình")).toHaveValue("claude-opus-5-5");
    expect(screen.getByText("C:\\w")).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: "Cài đặt" })).toHaveAttribute("aria-current", "page");
  });

  it("shows the Chat screen first", async () => {
    installIpc(handler);
    render(<App />);
    expect(await screen.findByRole("heading", { level: 1, name: "Trò chuyện" })).toBeInTheDocument();
  });
});
