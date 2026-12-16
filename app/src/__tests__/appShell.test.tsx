import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";
import { installIpc } from "../test/ipc";

const probe = { ok: true, status: 200, latencyMs: 3, errorCode: null, message: null };
const settings = {
  apiBaseUrl: "http://127.0.0.1:8642", dashboardBaseUrl: null, dashboardAuth: { kind: "none", name: null }, allowRemote: false,
  hermesHome: "C:\\h", profile: null, allowedRoots: ["C:\\h"], model: null, sendFullHistory: true, connectTimeoutSecs: 10,
  streamIdleTimeoutSecs: 120, theme: "system", endpoints: {
    health: "/health", models: "/v1/models", chatCompletions: "/v1/chat/completions", sessions: "/api/sessions",
    sessionMessages: "/api/sessions/{id}/messages", jobs: "/api/jobs", skills: "/v1/skills", dashStatus: "/api/status",
    dashSessions: "/api/sessions", dashSessionMessages: "/api/sessions/{id}/messages", dashCron: "/api/cron/jobs",
    dashSkills: "/api/skills", dashMemory: "/api/memory",
  },
};

function handler(cmd: string) {
  switch (cmd) {
    case "settings_get": case "settings_save": return settings;
    case "secret_status": return { apiKey: { present: true, storage: "keychain" }, dashboardToken: { present: false, storage: "none" }, anthropicKey: { present: false, storage: "none" } };
    case "connection_test": return { health: probe, auth: probe, models: ["m"], dashboard: null, hermesHome: { path: "C:\\h", exists: true, found: [] }, checkedAt: "t" };
    case "sessions_list": return { items: [], dataSource: "apiServer", warnings: [] };
    case "skills_list": return { root: "C:\\h\\skills", items: [], apiNames: null, warnings: [] };
    case "memory_read": return { files: [], warnings: [] };
    case "cron_list": return { items: [], dataSource: "disk", warnings: [] };
    case "proposals_list": return [];
    case "audit_list": return { items: [], total: 0, path: "a.jsonl" };
    default: return null;
  }
}

describe("App shell", () => {
  it("reaches all 9 screens from the sidebar", async () => {
    installIpc(handler);
    render(<App />);
    const nav = screen.getByRole("navigation", { name: "Điều hướng chính" });
    const items = within(nav).getAllByRole("button");
    expect(items).toHaveLength(9);
    const screens: [string, RegExp][] = [
      ["Trò chuyện", /Bắt đầu cuộc trò chuyện/],
      ["Giao việc", /Chưa có việc nào trong phiên/],
      ["Phiên", /Chưa có phiên nào/],
      ["Kỹ năng", /Không tìm thấy skill/],
      ["Bộ nhớ", /Chưa có bộ nhớ/],
      ["Cron", /Chưa có cron job/],
      ["Hộp đề xuất", /Chưa có đề xuất/],
      ["Nhật ký", /Chưa có thao tác nào/],
    ];
    for (const [name, text] of screens) {
      fireEvent.click(within(nav).getByRole("button", { name }));
      expect(await screen.findByText(text)).toBeInTheDocument();
      expect(within(nav).getByRole("button", { name })).toHaveAttribute("aria-current", "page");
    }
    fireEvent.click(within(nav).getByRole("button", { name: "Cài đặt" }));
    expect(await screen.findByLabelText("API base URL")).toHaveValue("http://127.0.0.1:8642");
    await waitFor(() => expect(screen.getByText("Đã kết nối")).toBeInTheDocument());
  });

  it("shows the offline banner with the URL", async () => {
    installIpc((cmd) => {
      if (cmd === "connection_test") throw { code: "E_UNREACHABLE", message: "", detail: null };
      return handler(cmd);
    });
    render(<App />);
    const banner = await screen.findByTestId("status-banner");
    await waitFor(() => expect(banner).toHaveTextContent("Không kết nối được tới Hermes tại http://127.0.0.1:8642"));
  });
});
