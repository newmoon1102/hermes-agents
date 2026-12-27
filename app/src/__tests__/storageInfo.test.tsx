import { render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { SettingsScreen } from "../screens/SettingsScreen";
import { storageSizeText } from "../state/attachments";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";
import { pickSection } from "../test/settings";

const area = (key: string, bytes: number, files: number, truncated = false) => ({ key, path: `C:\\data\\agent\\${key}`, bytes, files, truncated });

describe("Settings storage section", () => {
  it("formats_sizes", () => {
    expect([0, 1023, 1024, 1536, 5 * 1024 * 1024, 3 * 1024 ** 3].map(storageSizeText)).toEqual(["0 B", "1023 B", "1.0 KB", "1.5 KB", "5.0 MB", "3.00 GB"]);
  });

  it("lists_each_folder_with_size_files_path_and_a_total_and_offers_no_delete", async () => {
    installIpc((cmd) => {
      if (cmd === "settings_get") return defaultSettings();
      if (cmd === "storage_info") return [area("doc_cache", 2 * 1024 * 1024, 12), area("code_cache", 4096, 3), area("checkpoints", 0, 0), area("sessions", 1024, 2, true)];
      return null;
    });
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Dung lượng lưu trữ");
    const box = screen.getByRole("group", { name: "Dung lượng lưu trữ" });
    expect(within(box).getByText(/Bộ nhớ đệm tài liệu/)).toBeInTheDocument();
    expect(box).toHaveTextContent("2.0 MB, 12 tệp");
    expect(box).toHaveTextContent("4.0 KB, 3 tệp");
    expect(box).toHaveTextContent("C:\\data\\agent\\code_cache");
    expect(box).toHaveTextContent("quá nhiều tệp");
    expect(box).toHaveTextContent("Tổng: 2.0 MB");
    expect(box).toHaveTextContent("không bao giờ tự xóa");
    expect(within(box).queryByRole("button", { name: /xóa|dọn/i })).toBeNull();
    expect(within(box).getByRole("button", { name: "Tính lại" })).toBeInTheDocument();
  });

  it("is_left_out_when_the_command_fails_or_returns_nothing", async () => {
    installIpc((cmd) => (cmd === "settings_get" ? defaultSettings() : null));
    render(<SettingsScreen onSaved={() => undefined} />);
    await screen.findByText("Cài đặt");
    await waitFor(() => expect(screen.queryByText("Dung lượng lưu trữ")).toBeNull());
  });
});
