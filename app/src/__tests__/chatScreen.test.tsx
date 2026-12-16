import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ChatScreen } from "../screens/ChatScreen";
import { installIpc } from "../test/ipc";

const emptySessions = { items: [], dataSource: "apiServer", warnings: [] };

async function send(text: string) {
  fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: text } });
  fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
}

describe("ChatScreen", () => {
  it("renders_streamed_text then finishes on done", async () => {
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return emptySessions;
      if (cmd === "chat_send") return { streamId: "s1" };
      return null;
    });
    render(<ChatScreen status="online" />);
    expect(screen.getByText("Bắt đầu cuộc trò chuyện với Hermes")).toBeInTheDocument();
    await send("Chào Hermes");
    await waitFor(() => expect(ipc.count("chat_send")).toBe(1));
    expect(ipc.last("chat_send")?.args).toEqual({
      req: { messages: [{ role: "user", content: "Chào Hermes" }], sessionId: null, model: null },
    });
    // Stop is visible while the stream is in flight.
    expect(await screen.findByRole("button", { name: "Dừng" })).toBeInTheDocument();

    await act(async () => {
      await emit("run:status", { streamId: "s1", state: "streaming", at: "t" });
      await emit("chat:delta", { streamId: "s1", seq: 2, text: " chào" });
      await emit("chat:delta", { streamId: "s1", seq: 1, text: "Xin" });
      await emit("chat:delta", { streamId: "s1", seq: 3, text: "!" });
      await emit("chat:delta", { streamId: "other", seq: 4, text: "BỎ QUA" });
    });
    expect(await screen.findByText("Xin chào!")).toBeInTheDocument();
    expect(screen.queryByText(/BỎ QUA/)).not.toBeInTheDocument();

    await act(async () => {
      await emit("chat:done", { streamId: "s1", finishReason: "stop", sessionId: "sess-1", usage: null });
    });
    await waitFor(() => expect(screen.queryByRole("button", { name: "Dừng" })).not.toBeInTheDocument());
    expect(screen.getByText("Xin chào!")).toBeInTheDocument();
  });

  it("stop_calls_chat_stop and ignores late tokens", async () => {
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return emptySessions;
      if (cmd === "chat_send") return { streamId: "s1" };
      if (cmd === "chat_stop") return true;
      return null;
    });
    render(<ChatScreen status="online" />);
    await send("dài dòng");
    await screen.findByRole("button", { name: "Dừng" });
    await act(async () => {
      await emit("chat:delta", { streamId: "s1", seq: 1, text: "một phần" });
    });
    await screen.findByText("một phần");
    fireEvent.click(screen.getByRole("button", { name: "Dừng" }));
    await waitFor(() => expect(ipc.last("chat_stop")?.args).toEqual({ streamId: "s1" }));
    expect(await screen.findByText("Đã dừng")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Dừng" })).not.toBeInTheDocument();
    await act(async () => {
      await emit("chat:delta", { streamId: "s1", seq: 2, text: "muộn" });
    });
    expect(screen.queryByText(/muộn/)).not.toBeInTheDocument();
    expect(screen.getByText("một phần")).toBeInTheDocument();
  });

  it("shows_unreachable_error and re-enables Send", async () => {
    installIpc((cmd) => {
      if (cmd === "sessions_list") return emptySessions;
      if (cmd === "chat_send") throw { code: "E_UNREACHABLE", message: "connection refused", detail: null };
      return null;
    });
    render(<ChatScreen status="online" />);
    await send("xin chào");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Không kết nối được tới Hermes");
    expect(alert).toHaveTextContent("E_UNREACHABLE");
    expect(screen.getByRole("button", { name: "Thử lại" })).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "lại" } });
    expect(screen.getByRole("button", { name: "Gửi" })).toBeEnabled();
  });

  it("offline_status disables Send and keeps the draft", async () => {
    const ipc = installIpc((cmd) => (cmd === "sessions_list" ? emptySessions : null));
    render(<ChatScreen status="offline" />);
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "nháp" } });
    expect(screen.getByRole("button", { name: "Gửi" })).toBeDisabled();
    expect(screen.getByLabelText("Tin nhắn")).toHaveValue("nháp");
    expect(screen.getByText(/Đang ngoại tuyến/)).toBeInTheDocument();
    expect(ipc.count("chat_send")).toBe(0);
  });

  it("session_owned error uses the CLI/TUI message", async () => {
    installIpc((cmd) => {
      if (cmd === "sessions_list") return emptySessions;
      if (cmd === "chat_send") throw { code: "E_SESSION_OWNED", message: "", detail: null };
      return null;
    });
    render(<ChatScreen status="online" />);
    await send("x");
    expect(await screen.findByText("Phiên này thuộc CLI/TUI, hãy tạo phiên mới.")).toBeInTheDocument();
  });
  it("stop pressed before chat_send resolves calls chat_stop once the stream id arrives", async () => {
    let release: (v: { streamId: string }) => void = () => undefined;
    const pending = new Promise<{ streamId: string }>((r) => { release = r; });
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return emptySessions;
      if (cmd === "chat_send") return pending;
      if (cmd === "chat_stop") return true;
      return null;
    });
    render(<ChatScreen status="online" />);
    await send("chậm");
    fireEvent.click(await screen.findByRole("button", { name: "Dừng" }));
    expect(await screen.findByText("Đã dừng")).toBeInTheDocument();
    expect(ipc.count("chat_stop")).toBe(0);
    await act(async () => { release({ streamId: "late-1" }); });
    await waitFor(() => expect(ipc.last("chat_stop")?.args).toEqual({ streamId: "late-1" }));
    expect(ipc.count("chat_stop")).toBe(1);
  });

  it("stop then a quick resend: the first (late) stream is stopped, the second stays live", async () => {
    const resolvers: Array<(v: { streamId: string }) => void> = [];
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return emptySessions;
      if (cmd === "chat_send") return new Promise<{ streamId: string }>((r) => { resolvers.push(r); });
      if (cmd === "chat_stop") return true;
      return null;
    });
    render(<ChatScreen status="online" />);
    await send("một");
    fireEvent.click(await screen.findByRole("button", { name: "Dừng" }));
    await screen.findByText("Đã dừng");
    await send("hai");
    await waitFor(() => expect(resolvers.length).toBe(2));
    await act(async () => { resolvers[0]({ streamId: "first" }); });
    await act(async () => { resolvers[1]({ streamId: "second" }); });
    await waitFor(() => expect(ipc.count("chat_stop")).toBe(1));
    expect(ipc.last("chat_stop")?.args).toEqual({ streamId: "first" });
  });

  it("claude provider: no Hermes session lookup, chat enabled even while Hermes is offline", async () => {
    const ipc = installIpc((cmd) => {
      if (cmd === "chat_send") return { streamId: "c1" };
      return null;
    });
    render(<ChatScreen status="online" provider="anthropic" />);
    expect(screen.getByText("Đang chat trực tiếp với Claude (API Anthropic).")).toBeInTheDocument();
    expect(screen.queryByLabelText("Phiên")).toBeNull();
    await send("chào Claude");
    await waitFor(() => expect(ipc.count("chat_send")).toBe(1));
    expect(ipc.count("sessions_list")).toBe(0);
    expect(ipc.last("chat_send")?.args).toMatchObject({ req: { sessionId: null } });
  });

  it("loaded history drops tool-role messages and empty assistant stubs from the request", async () => {
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return emptySessions;
      if (cmd === "session_messages") {
        return {
          sessionId: "sess-9", dataSource: "apiServer",
          items: [
            { role: "user", content: "hỏi", createdAt: null, raw: null },
            { role: "assistant", content: "", createdAt: null, raw: null },
            { role: "tool", content: "{\"ok\":true}", createdAt: null, raw: null },
            { role: "assistant", content: "trả lời", createdAt: null, raw: null },
          ],
        };
      }
      if (cmd === "chat_send") return { streamId: "s1" };
      return null;
    });
    render(<ChatScreen status="online" initialSessionId="sess-9" />);
    await screen.findByText("trả lời");
    await send("tiếp");
    await waitFor(() => expect(ipc.count("chat_send")).toBe(1));
    expect(ipc.last("chat_send")?.args).toEqual({
      req: {
        messages: [
          { role: "user", content: "hỏi" },
          { role: "assistant", content: "trả lời" },
          { role: "user", content: "tiếp" },
        ],
        sessionId: "sess-9", model: null,
      },
    });
  });
});
