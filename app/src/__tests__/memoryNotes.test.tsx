import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { MemoryNotes, MemorySuggestion } from "../api/types";
import { SchedulesScreen } from "../screens/SchedulesScreen";
import { SkillsScreen } from "../screens/SkillsScreen";
import { StepGroup } from "../components/StepGroup";
import { UsedNotes } from "../components/UsedNotes";
import { splitUsed } from "../state/usedNotes";
import { MemoryScreen } from "../screens/MemoryScreen";
import type { ToolItem } from "../state/agent";
import { installIpc } from "../test/ipc";

const note = { ref: "0000000a", uses: 0, file: "MEMORY" as const, kind: "project" as const, added: "2026-12-20", source: "user", from: null };
const suggestion: MemorySuggestion = {
  id: "00000000000000a1", created: "c", kind: "lesson", scope: "/w/app", text: "chạy test offline", why: "bạn nhắc", replaces: null, from: null, status: "pending",
};
const data: MemoryNotes = {
  notes: [
    { ...note, id: "n1", scope: null, text: "ghi chú chung", sent: true, cut: false },
    { ...note, id: "n2", scope: "/w/old", text: "ghi chú thư mục cũ", sent: false, cut: false },
  ],
  archived: [{ ...note, id: "a1", scope: null, text: "ghi chú cũ" }],
  pending: [suggestion], used: 13, budget: 8000, folders: ["/w/app"], inject: true,
};

describe("memory notes screen", () => {
  it("groups by folder, says what is not sent, archives and decides", async () => {
    const ipc = installIpc((cmd) => (cmd === "memory_notes" ? data : null));
    render(<MemoryScreen />);
    const common = await screen.findByRole("region", { name: "Chung (mọi thư mục)" });
    expect(within(common).getByText("ghi chú chung")).toBeInTheDocument();
    expect(screen.getByText("Không gửi: thư mục này không có trong Cài đặt")).toBeInTheDocument();
    fireEvent.click(within(common).getByRole("button", { name: "Lưu trữ" }));
    await screen.findByText("ghi chú chung");
    expect(ipc.last("memory_note_archive")?.args).toEqual({ id: "n1", archived: true });
    fireEvent.click(screen.getByRole("tab", { name: /Chờ duyệt/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Lưu" }));
    await screen.findByText("chạy test offline");
    expect(ipc.last("memory_decide")?.args).toEqual({ id: suggestion.id, save: true });
  });

  it("adds a note for one folder", async () => {
    const ipc = installIpc((cmd) => (cmd === "memory_notes" ? data : null));
    render(<MemoryScreen />);
    await screen.findByText("ghi chú chung");
    fireEvent.click(screen.getByRole("button", { name: "+ Thêm ghi nhớ" }));
    const form = screen.getByLabelText("Nội dung ghi nhớ").closest("form") as HTMLElement;
    fireEvent.change(within(form).getByLabelText("Nội dung ghi nhớ"), { target: { value: "dùng py -3" } });
    fireEvent.change(within(form).getByLabelText("Phạm vi"), { target: { value: "/w/app" } });
    fireEvent.click(within(form).getByRole("button", { name: "Lưu" }));
    await screen.findByText("ghi chú chung");
    expect(ipc.last("memory_note_save")?.args).toEqual({ id: null, kind: "project", scope: "/w/app", text: "dùng py -3" });
  });
});

describe("suggestion in the chat", () => {
  it("shows outside the folded steps and saves on click", async () => {
    const ipc = installIpc((cmd) => (cmd === "memory_suggestion" ? suggestion : null));
    const tool: ToolItem = {
      kind: "tool", id: 1, callId: "c1", name: "memory_suggest", input: {}, phase: "done",
      output: `Queued as memory-suggestion:${suggestion.id}.`, isError: false,
    };
    render(<StepGroup tools={[tool]} approvals={{}} onApprove={() => undefined} />);
    const card = await screen.findByRole("group", { name: "Đề xuất ghi nhớ" });
    fireEvent.click(within(card).getByRole("button", { name: "Lưu" }));
    await within(card).findByText("Đã lưu vào bộ nhớ.");
    expect(ipc.last("memory_decide")?.args).toEqual({ id: suggestion.id, save: true });
  });
});

describe("notes an answer used", () => {
  it("takes the marker line out, also half written", () => {
    expect(splitUsed("Xong.\n[[memory:0000000a, #0000000b]]")).toEqual({ body: "Xong.", refs: ["0000000a", "0000000b"] });
    expect(splitUsed("Xong.\n[[mem", true).body).toBe("Xong.");
    expect(splitUsed("mảng a[[0]]", true).body).toBe("mảng a[[0]]");
    expect(splitUsed("Xong.\n[[memory:0000000a]]\nvà thêm").refs).toEqual([]);
  });

  it("lists them and archives the one that is wrong", async () => {
    const ipc = installIpc((cmd) => (cmd === "memory_notes" ? data : null));
    render(<UsedNotes refs={["0000000a", "ffffffff"]} />);
    fireEvent.click(await screen.findByRole("button", { name: /đã dùng 1 ghi nhớ/ }));
    fireEvent.click(screen.getByRole("button", { name: "Không đúng nữa? Lưu trữ" }));
    await screen.findByText("đã lưu trữ");
    expect(ipc.last("memory_note_archive")?.args).toEqual({ id: "n1", archived: true });
  });
});

describe("memory hints", () => {
  it("offers a schedule for a repeated request and archives an orphan", async () => {
    const hints = [
      { type: "repeat", key: "k1", prompt: "tổng hợp lỗi trong log", count: 3 },
      { type: "orphan", key: "k2", note: data.notes[1] },
    ];
    const ipc = installIpc((cmd) => (cmd === "memory_notes" ? data : cmd === "memory_tidy" ? hints : null));
    let prefill: unknown = null;
    render(<MemoryScreen onPrefill={(p) => { prefill = p; }} />);
    fireEvent.click(await screen.findByRole("tab", { name: /Gợi ý 2/ }));
    fireEvent.click(screen.getByRole("button", { name: "Tạo lịch chạy" }));
    expect(prefill).toEqual({ screen: "schedules", prompt: "tổng hợp lỗi trong log" });
    fireEvent.click(screen.getByRole("button", { name: "Lưu trữ" }));
    await screen.findByText("tổng hợp lỗi trong log");
    expect(ipc.last("memory_note_archive")?.args).toEqual({ id: "n2", archived: true });
  });

  it("opens a new schedule and a new skill with the request written in", async () => {
    installIpc(() => []);
    const first = render(<SchedulesScreen prefill="tổng hợp lỗi trong log" />);
    expect(await screen.findByDisplayValue("tổng hợp lỗi trong log")).toBeInTheDocument();
    first.unmount();
    render(<SkillsScreen prefill="tổng hợp lỗi trong log" />);
    expect((await screen.findAllByDisplayValue("tổng hợp lỗi trong log")).length).toBe(2);
  });
});
