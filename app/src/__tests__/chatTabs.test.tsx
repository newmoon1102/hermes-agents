import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ChatTabs } from "../screens/ChatTabs";
import { installIpc } from "../test/ipc";

const fire = (name: string, payload: unknown) => act(async () => { await emit(name, payload); });

function mock() {
  let n = 0;
  return installIpc((cmd) => {
    switch (cmd) {
      case "agent_send": n += 1; return { runId: `run-${n}`, sessionId: `0000000${n}-0000-0000-0000-000000000000` };
      case "sessions_list": case "skills_list": case "checkpoint_list": return [];
      case "secret_status": return null;
      default: return null;
    }
  });
}

/** The chat pane on screen. */
const pane = () => within(document.querySelector<HTMLElement>(".chat-pane:not([hidden])")!);
const say = (text: string) => {
  fireEvent.change(pane().getByRole("textbox"), { target: { value: text } });
  fireEvent.click(pane().getByRole("button", { name: "Gửi" }));
};
const newChat = () => fireEvent.click(pane().getByRole("button", { name: "Trò chuyện mới" }));
const tabs = () => within(screen.getByRole("group", { name: "Các cuộc trò chuyện đang mở" }));

describe("chat tabs", () => {
  it("runs two chats at once and keeps their replies apart", async () => {
    const ipc = mock();
    render(<ChatTabs />);
    say("câu một");
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect(screen.queryByRole("group", { name: "Các cuộc trò chuyện đang mở" })).toBeNull();
    newChat(); // while the first one runs
    say("câu hai");
    await waitFor(() => expect(ipc.count("agent_send")).toBe(2));
    expect(ipc.last("agent_send")?.args).toEqual({ req: { sessionId: null, text: "câu hai", model: null } });

    await fire("agent:delta", { runId: "run-1", seq: 1, text: "trả lời một" });
    await fire("agent:delta", { runId: "run-2", seq: 1, text: "trả lời hai" });
    expect(pane().getByText("trả lời hai")).toBeInTheDocument();
    expect(pane().queryByText("trả lời một")).toBeNull();

    // The first one finishes while the second is shown.
    await fire("agent:done", { runId: "run-1", sessionId: "00000001-0000-0000-0000-000000000000", stopReason: "end_turn", rounds: 1 });
    fireEvent.click(tabs().getByRole("button", { name: "câu một (vừa xong)" }));
    expect(pane().getByText("trả lời một")).toBeInTheDocument();
    expect(tabs().getByRole("button", { name: "câu hai (đang chạy)" })).toBeInTheDocument();
    expect(tabs().getByRole("button", { name: "Đóng tab câu hai" })).toBeDisabled();

    fireEvent.click(tabs().getByRole("button", { name: "Đóng tab câu một" }));
    expect(screen.queryByRole("group", { name: "Các cuộc trò chuyện đang mở" })).toBeNull();
    expect(pane().getByText("trả lời hai")).toBeInTheDocument();
  });

  it("does not open a second empty chat", async () => {
    mock();
    render(<ChatTabs />);
    newChat();
    expect(document.querySelectorAll(".chat-pane")).toHaveLength(1);
  });
});
