import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { SettingsScreen } from "../screens/SettingsScreen";
import { sectionOfError, sectionSummary, SETTINGS_GROUPS } from "../state/settingsSections";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";
import { pickSection } from "../test/settings";

const keys = { anthropicKey: { present: true, storage: "keychain" }, braveKey: { present: false, storage: "none" } };

function open(over = {}, secrets: unknown = keys) {
  return installIpc((cmd, args) => {
    if (cmd === "settings_get") return defaultSettings(over);
    if (cmd === "settings_save") return (args as { settings: unknown }).settings;
    if (cmd === "secret_status") return secrets;
    return null;
  });
}

const visible = (name: string) => screen.queryByRole("group", { name });

describe("Settings: grouped list and one section at a time", () => {
  it("groups_cover_every_section_once", () => {
    const all = SETTINGS_GROUPS.flatMap((g) => g.sections);
    expect(new Set(all).size).toBe(all.length);
    expect(all).toHaveLength(12);
    expect(SETTINGS_GROUPS).toHaveLength(4);
  });

  it("lists_the_groups_with_a_summary_of_each_section_and_shows_only_the_picked_one", async () => {
    open();
    render(<SettingsScreen onSaved={() => undefined} />);
    const nav = await screen.findByRole("group", { name: "Các mục cài đặt" });
    for (const g of ["Tài khoản và mô hình", "Agent làm việc", "An toàn và tự động", "Hệ thống"]) expect(within(nav).getByRole("heading", { name: g })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: /^Mô hình\s*claude-opus-5-5/ })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: /^Thư mục làm việc\s*1 thư mục/ })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: /^Khóa bí mật\s*Đã lưu: Anthropic/ })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: /^Sandbox shell\s*Tắt/ })).toBeInTheDocument();
    // a key is saved and a folder is chosen: the model section is the one on screen
    expect(visible("Mô hình")).toBeInTheDocument();
    expect(visible("Mạng")).toBeNull();
    expect(visible("Khóa bí mật")).toBeNull();
    await pickSection("Mạng");
    expect(visible("Mạng")).toBeInTheDocument();
    expect(visible("Mô hình")).toBeNull();
    expect(within(nav).getByRole("button", { name: /^Mạng/ })).toHaveAttribute("aria-current", "true");
  });

  it("a_new_user_lands_on_the_first_thing_to_fill_in", async () => {
    open({ allowedRoots: [] }, { anthropicKey: { present: false, storage: "none" } });
    render(<SettingsScreen onSaved={() => undefined} />);
    await screen.findByRole("group", { name: "Các mục cài đặt" });
    expect(visible("Khóa bí mật")).toBeInTheDocument();
    expect(visible("Thư mục làm việc")).toBeNull();
  });

  it("edits_in_one_section_are_kept_when_another_is_open_and_all_are_saved_together", async () => {
    const h = open();
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Mạng");
    fireEvent.change(await screen.findByLabelText(/Thời gian chờ kết nối/), { target: { value: "20" } });
    await pickSection("Giao diện");
    fireEvent.change(screen.getByLabelText("Chủ đề màu"), { target: { value: "dark" } });
    await pickSection("Mạng");
    expect(screen.getByLabelText(/Thời gian chờ kết nối/)).toHaveValue(20);
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(h.count("settings_save")).toBe(1));
    const saved = (h.last("settings_save")?.args as { settings: { connectTimeoutSecs: number; theme: string } }).settings;
    expect([saved.connectTimeoutSecs, saved.theme]).toEqual([20, "dark"]);
  });

  it("a_refused_value_opens_its_section_marks_it_in_the_list_and_focuses_the_field", async () => {
    const h = open();
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Mạng");
    const field = await screen.findByLabelText(/Thời gian chờ kết nối/);
    fireEvent.change(field, { target: { value: "0" } });
    await pickSection("Giao diện"); // leave it: the error is now in a section that is not on screen
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(visible("Mạng")).toBeInTheDocument());
    await waitFor(() => expect(screen.getByLabelText(/Thời gian chờ kết nối/)).toHaveFocus());
    expect(h.count("settings_save")).toBe(0);
    expect(screen.getByRole("button", { name: /^Mạng\s*Có lỗi/ })).toBeInTheDocument();
  });

  it("summaries_and_error_sections", () => {
    const s = defaultSettings({ hooks: [], shellSandbox: true, sandboxEngine: "podman", provider: "fpt", fptModel: "QwQ-32B" });
    expect(sectionSummary("sandbox", s, null, null)).toBe("Bật (podman)");
    expect(sectionSummary("model", s, null, null)).toBe("FPT · QwQ-32B");
    expect(sectionSummary("hooks", s, null, null)).toBe("Chưa có hook");
    expect(sectionSummary("secrets", s, null, null)).toBe("Không rõ");
    expect(sectionOfError(["streamIdleTimeoutSecs", "maxToolRounds"])).toBe("tools");
    expect(sectionOfError(["nothing"])).toBeNull();
  });
});
