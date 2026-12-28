import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { CheckpointView } from "../api/types";
import { CheckpointPanel } from "../components/CheckpointPanel";
import { SettingsScreen } from "../screens/SettingsScreen";
import { addHook, validHook, validateSettings } from "../state/settings";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";
import { pickSection } from "../test/settings";

const view = (over: CheckpointView["states"] = []): CheckpointView => ({
  checkpoint: {
    id: "ab12", sessionId: "s1", ts: "2026-12-26T10:00:00+09:00", label: "sửa README", rewoundAt: null,
    files: [
      { path: "C:\\w\\README.md", existed: true, snapshot: "1.snap", hashBefore: "a", hashAfter: "b", rewound: null },
      { path: "C:\\w\\new.txt", existed: false, snapshot: null, hashBefore: null, hashAfter: "c", rewound: null },
    ],
  },
  states: over.length ? over : ["ready", "ready"],
});

describe("hooks in settings", () => {
  it("validates like Rust", () => {
    const s = addHook(defaultSettings());
    expect(s.hooks).toHaveLength(1);
    expect(validHook(s.hooks[0])).toBe(false); // empty command
    expect(validateSettings(s).hooks).toBe("settings.hooks.invalid");
    const ok = { ...s, hooks: [{ ...s.hooks[0], command: "npm test" }] };
    expect(validateSettings(ok)).toEqual({});
    for (const bad of [{ command: "a\nb" }, { matcher: "write file" }, { matcher: "" }, { timeoutSecs: 0 }, { timeoutSecs: 301 }]) {
      expect(validHook({ ...ok.hooks[0], ...bad })).toBe(false);
    }
  });

  it("adds a hook, saves it in the payload and removes it from the list", async () => {
    const h = installIpc((cmd, args) => {
      if (cmd === "settings_get") return defaultSettings();
      if (cmd === "settings_save") return (args as { settings: unknown }).settings;
      if (cmd === "secret_status") return { anthropicKey: { present: true, storage: "env" }, braveKey: { present: false, storage: "none" } };
      return null;
    });
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Hooks");
    const section = await screen.findByTestId("hooks-section");
    expect(within(section).getByText("Chưa có hook nào.")).toBeInTheDocument();
    fireEvent.click(within(section).getByRole("button", { name: "Thêm hook" }));
    fireEvent.change(within(section).getByLabelText("Lệnh"), { target: { value: "npm test" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(h.count("settings_save")).toBe(1));
    const saved = (h.last("settings_save")?.args as { settings: { hooks: unknown[] } }).settings;
    expect(saved.hooks).toEqual([{ name: "", event: "postToolUse", matcher: "write_file|edit_file|multi_edit|doc_edit|sheet_edit|pptx_edit", command: "npm test", timeoutSecs: 60, enabled: true }]);
    fireEvent.click(within(section).getByRole("button", { name: "Bỏ hook khỏi danh sách" }));
    expect(within(section).getByText("Chưa có hook nào.")).toBeInTheDocument();
  });

  it("does not save a hook without a command", async () => {
    const h = installIpc((cmd) => (cmd === "settings_get" ? defaultSettings() : cmd === "secret_status" ? { anthropicKey: { present: true, storage: "env" }, braveKey: { present: false, storage: "none" } } : null));
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Hooks");
    const section = await screen.findByTestId("hooks-section");
    fireEvent.click(within(section).getByRole("button", { name: "Thêm hook" }));
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    expect(await within(section).findByText(/Hook 1: cần lệnh một dòng/)).toBeInTheDocument();
    expect(h.count("settings_save")).toBe(0);
  });
});

describe("CheckpointPanel", () => {
  it("shows nothing when the chat has no checkpoint", async () => {
    installIpc((cmd) => (cmd === "checkpoint_list" ? [] : null));
    render(<CheckpointPanel sessionId="s1" disabled={false} refreshKey={0} />);
    await waitFor(() => expect(screen.queryByTestId("checkpoint-open")).toBeNull());
  });

  it("lists the files, asks twice and reports the result", async () => {
    let rewound = false;
    const h = installIpc((cmd) => {
      if (cmd === "checkpoint_list") return rewound ? [view(["done", "done"])] : [view()];
      if (cmd === "checkpoint_rewind") { rewound = true; return { restored: 1, skipped: 1, notes: ["new.txt: edited after this run"] }; }
      return null;
    });
    render(<CheckpointPanel sessionId="s1" disabled={false} refreshKey={0} />);
    fireEvent.click(await screen.findByTestId("checkpoint-open"));
    const item = await screen.findByTestId("checkpoint-item");
    expect(within(item).getByText("sửa README")).toBeInTheDocument();
    expect(within(item).getByText(/README.md — sẵn sàng quay lại/)).toBeInTheDocument();
    expect(within(item).getByText(/new.txt \(tạo mới\)/)).toBeInTheDocument();
    fireEvent.click(within(item).getByRole("button", { name: "Quay lại" }));
    expect(h.count("checkpoint_rewind")).toBe(0); // one click only asks
    fireEvent.click(within(item).getByRole("button", { name: "Xác nhận quay lại" }));
    expect(await screen.findByText("Đã khôi phục 1 tệp, bỏ qua 1.")).toBeInTheDocument();
    expect(screen.getByText("new.txt: edited after this run")).toBeInTheDocument();
    expect(h.last("checkpoint_rewind")?.args).toEqual({ sessionId: "s1", checkpointId: "ab12" });
    await waitFor(() => expect(within(screen.getByTestId("checkpoint-item")).queryByRole("button", { name: "Quay lại" })).toBeNull());
  });

  it("is disabled while the agent runs and shows an error from Rust", async () => {
    installIpc((cmd) => {
      if (cmd === "checkpoint_list") return [view()];
      if (cmd === "checkpoint_rewind") throw { code: "E_INVALID_STATE", message: "the session has a run in progress" };
      return null;
    });
    const { rerender } = render(<CheckpointPanel sessionId="s1" disabled refreshKey={0} />);
    expect(await screen.findByTestId("checkpoint-open")).toBeDisabled();
    rerender(<CheckpointPanel sessionId="s1" disabled={false} refreshKey={0} />);
    fireEvent.click(screen.getByTestId("checkpoint-open"));
    fireEvent.click(await screen.findByRole("button", { name: "Quay lại" }));
    fireEvent.click(screen.getByRole("button", { name: "Xác nhận quay lại" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không quay lại được: the session has a run in progress");
  });
});
