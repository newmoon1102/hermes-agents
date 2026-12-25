import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ChatScreen } from "../screens/ChatScreen";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const SID = "11111111-1111-1111-1111-111111111111";
const OTHER = "22222222-2222-2222-2222-222222222222";
const row = (id: string, title: string) => ({ id, title, createdAt: "a", updatedAt: "b", model: "m", messageCount: 2 });

/** Backend double that keeps a list like the Rust store: a rename changes the title, an archive removes the row. */
function backend(fail: { rename?: boolean; archive?: boolean } = {}) {
  const list = [row(SID, "Old chat"), row(OTHER, "Another")];
  const ipc = installIpc((cmd, args) => {
    const a = (args ?? {}) as { sessionId?: string; title?: string };
    switch (cmd) {
      case "settings_get": return defaultSettings();
      case "secret_status": return { anthropicKey: { present: true, storage: "keychain" }, braveKey: { present: false, storage: "none" }, fptKey: { present: false, storage: "none" } };
      case "sessions_list": return list.map((x) => ({ ...x }));
      case "skills_list": return [];
      case "session_get": return { id: a.sessionId, title: "Old chat", createdAt: "a", updatedAt: "b", model: "m", items: [{ role: "user", text: "q", tools: [] }] };
      case "agent_send": return { runId: "r1", sessionId: SID };
      case "session_rename": {
        if (fail.rename) throw { code: "E_INVALID_STATE", message: "the title must be 1 to 80 characters on one line", detail: null };
        const r = list.find((x) => x.id === a.sessionId)!;
        r.title = a.title!;
        return { ...r };
      }
      case "session_archive": {
        if (fail.archive) throw { code: "E_BUSY", message: "the chat is running; stop it first", detail: null };
        list.splice(list.findIndex((x) => x.id === a.sessionId), 1);
        return null;
      }
      default: return null;
    }
  });
  return ipc;
}
const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 20)); });
async function open(fail?: { rename?: boolean; archive?: boolean }) {
  const ipc = backend(fail);
  render(<ChatScreen initialSessionId={SID} backend="api" settings={defaultSettings()} />);
  await settle();
  await screen.findByText("q");
  return ipc;
}
const renameBtn = () => screen.getByRole("button", { name: "Đổi tên cuộc trò chuyện" });
const deleteBtn = () => screen.getByRole("button", { name: "Xóa cuộc trò chuyện" });
const picker = () => screen.getByLabelText("Chọn phiên") as HTMLSelectElement;

describe("session bar: rename and delete", () => {
  it("both icons are off for a new chat and on for an open one", async () => {
    await open();
    expect(renameBtn()).toBeEnabled();
    expect(deleteBtn()).toBeEnabled();
    fireEvent.change(picker(), { target: { value: "" } });
    await settle();
    expect(renameBtn()).toBeDisabled();
    expect(deleteBtn()).toBeDisabled();
  });

  it("renames with Enter: sends the trimmed title, reloads the list and shows the new title", async () => {
    const ipc = await open();
    fireEvent.click(renameBtn());
    const input = screen.getByLabelText("Tên mới của cuộc trò chuyện") as HTMLInputElement;
    expect(input.value).toBe("Old chat");
    fireEvent.change(input, { target: { value: "  Kế hoạch tuần  " } });
    const before = ipc.count("sessions_list");
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(ipc.last("session_rename")?.args).toEqual({ sessionId: SID, title: "Kế hoạch tuần" }));
    await waitFor(() => expect(ipc.count("sessions_list")).toBeGreaterThan(before));
    await waitFor(() => expect(within(picker()).getByRole("option", { name: "Kế hoạch tuần" })).toBeInTheDocument());
    expect(screen.queryByLabelText("Tên mới của cuộc trò chuyện")).toBeNull();
  });

  it("Escape and an unchanged title send nothing", async () => {
    const ipc = await open();
    fireEvent.click(renameBtn());
    fireEvent.change(screen.getByLabelText("Tên mới của cuộc trò chuyện"), { target: { value: "x" } });
    fireEvent.keyDown(screen.getByLabelText("Tên mới của cuộc trò chuyện"), { key: "Escape" });
    expect(screen.queryByLabelText("Tên mới của cuộc trò chuyện")).toBeNull();
    fireEvent.click(renameBtn());
    fireEvent.click(screen.getByRole("button", { name: "Lưu" }));
    expect(ipc.count("session_rename")).toBe(0);
  });

  it("a refused rename shows the reason and keeps the field open", async () => {
    await open({ rename: true });
    fireEvent.click(renameBtn());
    fireEvent.change(screen.getByLabelText("Tên mới của cuộc trò chuyện"), { target: { value: "New" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("the title must be 1 to 80 characters");
    expect(screen.getByLabelText("Tên mới của cuộc trò chuyện")).toBeInTheDocument();
  });

  it("delete asks first, says the file is kept, and Hủy changes nothing", async () => {
    const ipc = await open();
    fireEvent.click(deleteBtn());
    const ask = screen.getByRole("group", { name: "Xóa cuộc trò chuyện" });
    expect(ask).toHaveTextContent('Xóa "Old chat" khỏi danh sách?');
    expect(ask).toHaveTextContent("Dữ liệu vẫn được giữ");
    fireEvent.click(within(ask).getByRole("button", { name: "Hủy" }));
    expect(ipc.count("session_archive")).toBe(0);
    expect(picker().value).toBe(SID);
  });

  it("confirming removes the chat from the list and opens a new chat", async () => {
    const ipc = await open();
    fireEvent.click(deleteBtn());
    fireEvent.click(within(screen.getByRole("group", { name: "Xóa cuộc trò chuyện" })).getByRole("button", { name: "Xóa" }));
    await waitFor(() => expect(ipc.last("session_archive")?.args).toEqual({ sessionId: SID }));
    await waitFor(() => expect(within(picker()).queryByRole("option", { name: "Old chat" })).toBeNull());
    expect(picker().value).toBe("");
    expect(within(picker()).getByRole("option", { name: "Another" })).toBeInTheDocument();
  });

  it("a refused delete shows the reason and keeps the chat", async () => {
    await open({ archive: true });
    fireEvent.click(deleteBtn());
    fireEvent.click(within(screen.getByRole("group", { name: "Xóa cuộc trò chuyện" })).getByRole("button", { name: "Xóa" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("the chat is running");
    fireEvent.click(screen.getByRole("button", { name: "Hủy" }));
    expect(picker().value).toBe(SID);
    expect(within(picker()).getByRole("option", { name: "Old chat" })).toBeInTheDocument();
  });

  it("the icons are off while the agent runs", async () => {
    await open();
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "hi" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await screen.findByRole("button", { name: "Dừng" });
    expect(renameBtn()).toBeDisabled();
    expect(deleteBtn()).toBeDisabled();
  });
});

describe("working badge", () => {
  it("shows 'Agent đang làm việc' while the agent runs and not before or after", async () => {
    await open();
    expect(screen.queryByTestId("working-badge")).toBeNull();
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "hi" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await screen.findByRole("button", { name: "Dừng" });
    expect(screen.getByTestId("working-badge")).toHaveTextContent("Agent đang làm việc");
    const stop = screen.getByRole("button", { name: "Dừng" });
    expect(stop).toHaveTextContent("Dừng"); // a labelled button, not a bare icon
    expect(stop).toHaveClass("stop-btn");
    await act(async () => { await emit("agent:done", { runId: "r1", sessionId: SID, stopReason: "end_turn", rounds: 1, usage: null }); });
    await waitFor(() => expect(screen.queryByTestId("working-badge")).toBeNull());
  });
});
