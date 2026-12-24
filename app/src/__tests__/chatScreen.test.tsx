import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ChatScreen } from "../screens/ChatScreen";
import { installIpc } from "../test/ipc";

const R = "run-1";
const EVIL = "<script>alert(1)</script>";

function setup() {
  return installIpc((cmd) => {
    switch (cmd) {
      case "sessions_list":
        return [{ id: "11111111-1111-1111-1111-111111111111", title: "Old chat", createdAt: "a", updatedAt: "b", model: "m", messageCount: 2 }];
      case "agent_send": return { runId: R, sessionId: "22222222-2222-2222-2222-222222222222" };
      case "agent_approve": return true;
      case "agent_stop": return true;
      case "session_get":
        return {
          id: "11111111-1111-1111-1111-111111111111", title: "Old chat", createdAt: "a", updatedAt: "b", model: "m",
          items: [{ role: "user", text: "earlier question", tools: [] }, { role: "assistant", text: "earlier answer", tools: [] }],
        };
      default: return null;
    }
  });
}

const fire = (name: string, payload: unknown) => act(async () => { await emit(name, payload); });

async function send(text: string) {
  fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: text } });
  fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Dừng" })).toBeInTheDocument());
}

describe("ChatScreen", () => {
  it("send -> deltas -> tool card -> approval click -> done", async () => {
    const ipc = setup();
    const { container } = render(<ChatScreen />);
    await screen.findByText("Old chat");
    await waitFor(() => expect(ipc.count("sessions_list")).toBeGreaterThan(0));
    await new Promise((r) => setTimeout(r, 20)); // let listeners register

    await send(`hello ${EVIL}`);
    expect(ipc.last("agent_send")?.args).toEqual({ req: { sessionId: null, text: `hello ${EVIL}`, model: null } });
    // user text is plain text, not markup
    expect(container.querySelector("script")).toBeNull();
    expect(screen.getByText(`hello ${EVIL}`)).toBeInTheDocument();

    await fire("agent:delta", { runId: R, seq: 2, text: "world" });
    await fire("agent:delta", { runId: R, seq: 1, text: "hello " });
    expect(await screen.findByText("hello world")).toBeInTheDocument();

    await fire("agent:tool", { runId: R, callId: "c1", name: "write_file", phase: "requested", input: { path: "a.txt", content: "x" }, output: null, isError: false });
    fireEvent.click(await screen.findByRole("button", { name: /Xem các bước xử lý/ })); // the steps are folded into one line
    const toggle = await screen.findByRole("button", { name: /write_file/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText("a.txt")).toBeInTheDocument();

    await fire("agent:approval", { runId: R, callId: "c1", name: "write_file", summary: "Write a.txt", detail: "@@ -1 +1 @@\n-a\n+b", sessionAllowKey: "k" });
    await fire("agent:tool", { runId: R, callId: "c1", name: "write_file", phase: "awaitingApproval", input: { path: "a.txt" }, output: null, isError: false });
    const group = await screen.findByRole("group", { name: /Agent xin phép/ });
    expect(within(group).getByText("Write a.txt")).toBeInTheDocument();

    fireEvent.click(within(group).getByRole("button", { name: "Cho phép trong phiên này" }));
    await waitFor(() => expect(ipc.count("agent_approve")).toBe(1));
    expect(ipc.last("agent_approve")?.args).toEqual({ runId: R, callId: "c1", decision: "session" });
    expect(within(group).getByRole("button", { name: "Từ chối" })).toBeDisabled();
    expect(within(group).getByRole("button", { name: "Cho phép một lần" })).toBeDisabled();

    await fire("agent:tool", { runId: R, callId: "c1", name: "write_file", phase: "done", input: { path: "a.txt" }, output: `wrote ${EVIL}`, isError: false });
    expect(screen.queryByRole("group", { name: /Agent xin phép/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /write_file/ }));
    expect(await screen.findByText(`wrote ${EVIL}`)).toBeInTheDocument();
    expect(container.querySelector("script")).toBeNull();

    await fire("agent:done", { runId: R, sessionId: "22222222-2222-2222-2222-222222222222", stopReason: "end_turn", rounds: 1, usage: null });
    await waitFor(() => expect(screen.queryByRole("button", { name: "Dừng" })).toBeNull());
    expect(screen.getByText("Hoàn tất")).toBeInTheDocument();
  });

  it("shows the cache line at the end of a run, until the next one starts", async () => {
    setup();
    render(<ChatScreen />);
    await new Promise((r) => setTimeout(r, 20));
    await send("hi");
    await fire("agent:delta", { runId: R, seq: 1, text: "reply" });
    expect(screen.queryByTestId("cache-line")).toBeNull();
    const usage = { input_tokens: 1500, cache_read_input_tokens: 12300, cache_creation_input_tokens: 1200, output_tokens: 9 };
    await fire("agent:done", { runId: R, sessionId: "s", stopReason: "end_turn", rounds: 1, usage });
    const line = screen.getByTestId("cache-line");
    expect(line).toHaveTextContent("Bộ nhớ đệm: 82% trúng (12.3k / 15.0k token đầu vào), ghi mới 1.2k");
    expect(screen.getByText("reply").compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await send("again");
    expect(screen.queryByTestId("cache-line")).toBeNull();
    await fire("agent:done", { runId: R, sessionId: "s", stopReason: "end_turn", rounds: 1, usage: { output_tokens: 3 } });
    expect(screen.queryByTestId("cache-line")).toBeNull();
  });

  it("ignores events from another run", async () => {
    setup();
    render(<ChatScreen />);
    await new Promise((r) => setTimeout(r, 20));
    await send("hi");
    await fire("agent:delta", { runId: "other", seq: 1, text: "intruder" });
    expect(screen.queryByText("intruder")).toBeNull();
  });

  it("shows the error detail (HTTP status and API message) under the error", async () => {
    setup();
    render(<ChatScreen />);
    await new Promise((r) => setTimeout(r, 20));
    await send("hi");
    await fire("agent:error", { runId: R, error: { code: "E_HTTP", message: "Anthropic returned an error", detail: "HTTP 400: invalid_request_error: model: bad" } });
    expect(await screen.findByText(/Anthropic returned an error/)).toBeInTheDocument();
    expect(screen.getByTestId("error-detail")).toHaveTextContent("HTTP 400: invalid_request_error: model: bad");
  });

  it("Stop calls agent_stop with the run id", async () => {
    const ipc = setup();
    render(<ChatScreen />);
    await new Promise((r) => setTimeout(r, 20));
    await send("hi");
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    await act(async () => { await Promise.resolve(); });
    fireEvent.click(screen.getByRole("button", { name: "Dừng" }));
    await waitFor(() => expect(ipc.last("agent_stop")?.args).toEqual({ runId: R }));
  });

  it("missing API key error shows the Settings hint", async () => {
    installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "agent_send") throw { code: "E_CONFIG", message: "no key", detail: null };
      return null;
    });
    render(<ChatScreen />);
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "hi" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    expect(await screen.findByText(/Vào Cài đặt/)).toBeInTheDocument();
  });

  it("picking a saved session loads it and continues with that sessionId", async () => {
    const ipc = setup();
    render(<ChatScreen />);
    await screen.findByRole("option", { name: "Old chat" });
    fireEvent.change(screen.getByLabelText("Chọn phiên"), { target: { value: "11111111-1111-1111-1111-111111111111" } });
    expect(await screen.findByText("earlier answer")).toBeInTheDocument();
    expect(ipc.last("session_get")?.args).toEqual({ sessionId: "11111111-1111-1111-1111-111111111111" });
    await new Promise((r) => setTimeout(r, 20));
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "more" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect(ipc.last("agent_send")?.args).toEqual({ req: { sessionId: "11111111-1111-1111-1111-111111111111", text: "more", model: null } });
  });

  it("initialSessionId loads that session on mount", async () => {
    const ipc = setup();
    render(<ChatScreen initialSessionId="11111111-1111-1111-1111-111111111111" />);
    expect(await screen.findByText("earlier question")).toBeInTheDocument();
    expect(ipc.count("session_get")).toBe(1);
  });

  it("shows an assign_task approval as a list of tasks and sends the decision", async () => {
    const ipc = setup();
    render(<ChatScreen />);
    await screen.findByText("Old chat");
    await new Promise((r) => setTimeout(r, 20)); // let listeners register
    await send("giao giúp tôi");
    const detail = "1. Rà lỗi\n   workspace: /w\n   permission: read_only (cannot change files)\n   limits: 25 rounds, 120 minutes, 500000 tokens\n   request:\n   | Đọc hết";
    await fire("agent:approval", { runId: R, callId: "a1", name: "assign_task", summary: 'Assign 1 background task(s): "Rà lỗi"', detail, sessionAllowKey: "assign_task" });
    const list = within(await screen.findByRole("group", { name: "Các việc sẽ được giao" }));
    expect(list.getByRole("listitem")).toHaveTextContent(/Rà lỗi.*\/w.*Chỉ đọc.*25 vòng · 120 phút · 500\.000 token.*Đọc hết/);
    fireEvent.click(screen.getByRole("button", { name: "Từ chối" }));
    await waitFor(() => expect(ipc.last("agent_approve")?.args).toEqual({ runId: R, callId: "a1", decision: "deny" }));
  });
});
