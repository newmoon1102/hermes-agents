import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ApprovalCard } from "../components/ApprovalCard";
import { QuestionCard } from "../components/QuestionCard";
import { ToolCard } from "../components/ToolCard";
import { ChatScreen } from "../screens/ChatScreen";
import { SettingsScreen } from "../screens/SettingsScreen";
import { agentReducer, initialAgentState, isRunning, type AgentAction, type AgentState, type PendingQuestion, type ToolItem } from "../state/agent";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";
import { pickSection } from "../test/settings";

const R = "run-1";
const run = (actions: AgentAction[], from: AgentState = initialAgentState) => actions.reduce(agentReducer, from);
const started: AgentAction[] = [{ type: "sending", text: "hi" }, { type: "runStarted", runId: R, sessionId: "s1" }];
const question = (runId = R, callId = "q1", options: string[] = ["A", "B"]): AgentAction => ({
  type: "question", event: { runId, callId, question: "Chọn?", options },
});
const fire = (name: string, payload: unknown) => act(async () => { await emit(name, payload); });

describe("agent reducer: question lifecycle", () => {
  it("event sets question and awaitingInput; run counts as running", () => {
    const s = run([...started, question()]);
    expect(s.question).toEqual({ callId: "q1", question: "Chọn?", options: ["A", "B"], sending: false });
    expect(s.runState).toBe("awaitingInput");
    expect(isRunning(s)).toBe(true);
  });

  it("ignores a question of another run", () => {
    expect(run([...started, question("other")]).question).toBeNull();
  });

  it("sending then failed re-enables; answered clears", () => {
    let s = run([...started, question(), { type: "questionSending", callId: "q1" }]);
    expect(s.question?.sending).toBe(true);
    s = run([{ type: "questionFailed", callId: "q1" }], s);
    expect(s.question?.sending).toBe(false);
    s = run([{ type: "questionAnswered", callId: "q1" }], s);
    expect(s.question).toBeNull();
  });

  it("is cleared by stop, done, error and a resolved tool event for the call", () => {
    const base = run([...started, question()]);
    const done: AgentAction = { type: "done", event: { runId: R, sessionId: "s1", stopReason: "end_turn", rounds: 1, usage: null } };
    const err: AgentAction = { type: "error", event: { runId: R, error: { code: "E_IO", message: "m", detail: null } } };
    const stopped: AgentAction = { type: "status", event: { runId: R, state: "stopped", at: "t" } };
    const toolDone: AgentAction = {
      type: "tool", event: { runId: R, callId: "q1", name: "ask_user", phase: "done", input: {}, output: "User answered: A", isError: false },
    };
    for (const a of [done, err, stopped, toolDone]) expect(run([a], base).question).toBeNull();
    const running: AgentAction = { type: "status", event: { runId: R, state: "streaming", at: "t" } };
    expect(run([running], base).question).not.toBeNull();
  });

  it("a new send clears a stale question", () => {
    expect(run([{ type: "sending", text: "x" }], run([...started, question()])).question).toBeNull();
  });
});

describe("QuestionCard", () => {
  const q = (over: Partial<PendingQuestion> = {}): PendingQuestion => ({ callId: "q1", question: "Chọn?", options: ["Có", "Không"], sending: false, ...over });

  it("option buttons send that option", () => {
    const sent: string[] = [];
    render(<QuestionCard question={q()} onAnswer={(a) => sent.push(a)} />);
    fireEvent.click(screen.getByRole("button", { name: "Không" }));
    expect(sent).toEqual(["Không"]);
  });

  it("free text sends trimmed text on button and on Enter; empty is blocked", () => {
    const sent: string[] = [];
    render(<QuestionCard question={q({ options: [] })} onAnswer={(a) => sent.push(a)} />);
    const input = screen.getByLabelText("Câu trả lời của bạn");
    const send = screen.getByRole("button", { name: "Gửi câu trả lời" });
    expect(send).toBeDisabled();
    fireEvent.change(input, { target: { value: "  một  " } });
    fireEvent.click(send);
    fireEvent.change(input, { target: { value: "hai" } });
    fireEvent.submit(input.closest("form")!);
    expect(sent).toEqual(["một", "hai"]);
  });

  it("is disabled while sending and renders model text as text only", () => {
    const sent: string[] = [];
    render(<QuestionCard question={q({ sending: true, question: "<b>bold</b>", options: ["<i>x</i>"] })} onAnswer={(a) => sent.push(a)} />);
    expect(screen.getByRole("button", { name: "<i>x</i>" })).toBeDisabled();
    expect(screen.getByLabelText("Câu trả lời của bạn")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Gửi câu trả lời" })).toBeDisabled();
    expect(screen.getByText("<b>bold</b>")).toBeInTheDocument();
    expect(document.querySelector("b")).toBeNull();
    expect(document.querySelector("i")).toBeNull();
  });
});

describe("QuestionCard: failed send", () => {
  const q = (): PendingQuestion => ({ callId: "q1", question: "Chọn?", options: ["Có"], sending: false });

  it("keeps the typed text, shows an inline error and stays usable when onAnswer resolves false or rejects", async () => {
    let mode: "false" | "reject" = "false";
    const onAnswer = async () => { if (mode === "reject") throw new Error("x"); return false; };
    render(<QuestionCard question={q()} onAnswer={onAnswer} />);
    const input = screen.getByLabelText("Câu trả lời của bạn");
    fireEvent.change(input, { target: { value: "giữ lại" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi câu trả lời" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không gửi được câu trả lời");
    expect(input).toHaveValue("giữ lại");
    expect(input).not.toBeDisabled();
    expect(screen.getByRole("button", { name: "Gửi câu trả lời" })).not.toBeDisabled();
    mode = "reject";
    fireEvent.click(screen.getByRole("button", { name: "Có" }));
    await waitFor(() => expect(screen.getByRole("alert")).toBeInTheDocument());
    expect(input).toHaveValue("giữ lại");
  });

  it("clears the error on the next attempt", async () => {
    let ok = false;
    render(<QuestionCard question={q()} onAnswer={async () => ok} />);
    fireEvent.click(screen.getByRole("button", { name: "Có" }));
    await screen.findByRole("alert");
    ok = true;
    fireEvent.click(screen.getByRole("button", { name: "Có" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("limits input to 4000 chars and shows a limit notice at the cap", () => {
    render(<QuestionCard question={q()} onAnswer={() => undefined} />);
    const input = screen.getByLabelText("Câu trả lời của bạn");
    expect(input).toHaveAttribute("maxLength", "4000");
    expect(screen.queryByText(/ký tự/)).toBeNull();
    fireEvent.change(input, { target: { value: "a".repeat(3900) } });
    expect(screen.getByText("3900/4000 ký tự")).toBeInTheDocument();
    fireEvent.change(input, { target: { value: "a".repeat(4000) } });
    expect(screen.getByText("Đã đạt giới hạn 4000 ký tự.")).toBeInTheDocument();
  });
});

describe("ChatScreen: question card calls agent_answer", () => {
  it("shows the card on agent:question and sends runId/callId/answer", async () => {
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "agent_send") return { runId: R, sessionId: "s1" };
      if (cmd === "agent_answer") return true;
      return null;
    });
    render(<ChatScreen />);
    await new Promise((r) => setTimeout(r, 20));
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "go" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Dừng" })).toBeInTheDocument());
    await fire("agent:question", { runId: R, callId: "q1", question: "Dùng gì?", options: ["npm", "pnpm"] });
    expect(await screen.findByText("Dùng gì?")).toBeInTheDocument();
    expect(screen.getByText("Agent đang chờ câu trả lời của bạn")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "pnpm" }));
    await waitFor(() => expect(ipc.count("agent_answer")).toBe(1));
    expect(ipc.last("agent_answer")?.args).toEqual({ runId: R, callId: "q1", answer: "pnpm" });
    await waitFor(() => expect(screen.queryByText("Dùng gì?")).toBeNull());
  });
});

describe("ChatScreen: agent_answer returns false", () => {
  it("keeps the card and typed text, shows the inline error and re-enables controls", async () => {
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "agent_send") return { runId: R, sessionId: "s1" };
      if (cmd === "agent_answer") return false;
      return null;
    });
    render(<ChatScreen />);
    await new Promise((r) => setTimeout(r, 20));
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "go" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Dừng" })).toBeInTheDocument());
    await fire("agent:question", { runId: R, callId: "q1", question: "Dùng gì?", options: [] });
    const input = await screen.findByLabelText("Câu trả lời của bạn");
    fireEvent.change(input, { target: { value: "pnpm" } });
    fireEvent.submit(input.closest("form") as HTMLFormElement);
    await waitFor(() => expect(ipc.count("agent_answer")).toBe(1));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không gửi được câu trả lời");
    expect(screen.getByText("Dùng gì?")).toBeInTheDocument();
    expect(input).toHaveValue("pnpm");
    expect(input).not.toBeDisabled();
  });
});

describe("Settings: Brave key and web search", () => {
  function ipc(brave = { present: false, storage: "none" }) {
    return installIpc((cmd, args) => {
      switch (cmd) {
        case "settings_get": return defaultSettings();
        case "settings_save": return (args as { settings: unknown }).settings;
        case "secret_status": return { anthropicKey: { present: true, storage: "env" }, braveKey: brave };
        case "secret_set": return { anthropicKey: { present: true, storage: "env" }, braveKey: { present: true, storage: "keychain" } };
        default: return null;
      }
    });
  }

  it("Brave key field is write-only: password input, empty after saving, value not re-displayed", async () => {
    const h = ipc();
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Khóa bí mật");
    const input = await screen.findByLabelText("Khóa API Brave Search (chỉ ghi)");
    expect(input).toHaveAttribute("type", "password");
    fireEvent.change(input, { target: { value: "BSA-secret" } });
    fireEvent.click(within(input.closest<HTMLElement>(".field")!).getByRole("button", { name: "Lưu khóa" }));
    await waitFor(() => expect(h.count("secret_set")).toBe(1));
    expect(h.last("secret_set")?.args).toEqual({ slot: "braveKey", value: "BSA-secret" });
    await waitFor(() => expect(input).toHaveValue(""));
    expect(await screen.findAllByText(/Đã lưu trong Keychain/)).toHaveLength(1);
    expect(document.body.textContent).not.toContain("BSA-secret");
  });

  it("webSearchEnabled checkbox is saved in the settings payload and note is shown", async () => {
    const h = ipc();
    render(<SettingsScreen onSaved={() => undefined} />);
    const box = await screen.findByLabelText("Cho phép agent tìm kiếm web");
    expect(box).toBeChecked();
    expect(screen.getByText(/API không có khóa Brave: dùng tìm kiếm của Anthropic, không cần duyệt/)).toBeInTheDocument();
    fireEvent.click(box);
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(h.count("settings_save")).toBe(1));
    const saved = (h.last("settings_save")?.args as { settings: { webSearchEnabled: boolean } }).settings;
    expect(saved.webSearchEnabled).toBe(false);
  });
});

describe("Settings: GitHub MCP", () => {
  function ipc() {
    return installIpc((cmd, args) => {
      switch (cmd) {
        case "settings_get": return defaultSettings();
        case "settings_save": return (args as { settings: unknown }).settings;
        case "secret_status": return { anthropicKey: { present: true, storage: "env" }, braveKey: { present: false, storage: "none" } };
        case "secret_set": return { anthropicKey: { present: true, storage: "env" }, braveKey: { present: false, storage: "none" }, githubKey: { present: true, storage: "keychain" } };
        default: return null;
      }
    });
  }

  it("is off by default, shows its options only when on, and saves them", async () => {
    const h = ipc();
    render(<SettingsScreen onSaved={() => undefined} />);
    const box = await screen.findByLabelText("Cho phép agent dùng GitHub (MCP)");
    expect(box).not.toBeChecked();
    expect(screen.queryByLabelText("Địa chỉ máy chủ MCP của GitHub")).toBeNull();
    fireEvent.click(box);
    const url = await screen.findByLabelText("Địa chỉ máy chủ MCP của GitHub");
    expect(url).toHaveValue("https://api.githubcopilot.com/mcp/");
    fireEvent.click(screen.getByLabelText("Cho phép công cụ có ghi (tạo issue, bình luận…)"));
    fireEvent.click(screen.getByRole("button", { name: "Lưu cài đặt" }));
    await waitFor(() => expect(h.count("settings_save")).toBe(1));
    const saved = (h.last("settings_save")?.args as { settings: { githubMcpEnabled: boolean; githubMcpWrites: boolean; githubMcpUrl: string } }).settings;
    expect([saved.githubMcpEnabled, saved.githubMcpWrites, saved.githubMcpUrl]).toEqual([true, true, "https://api.githubcopilot.com/mcp/"]);
  });

  it("the token field is write-only and goes to its own slot", async () => {
    const h = ipc();
    render(<SettingsScreen onSaved={() => undefined} />);
    await pickSection("Khóa bí mật");
    const input = await screen.findByLabelText("Token GitHub (chỉ ghi)");
    expect(input).toHaveAttribute("type", "password");
    fireEvent.change(input, { target: { value: "ghp_secret" } });
    fireEvent.click(within(input.closest<HTMLElement>(".field")!).getByRole("button", { name: "Lưu khóa" }));
    await waitFor(() => expect(h.count("secret_set")).toBe(1));
    expect(h.last("secret_set")?.args).toEqual({ slot: "githubKey", value: "ghp_secret" });
    await waitFor(() => expect(input).toHaveValue(""));
    expect(document.body.textContent).not.toContain("ghp_secret");
  });
});

describe("web_search cards", () => {
  it("reducer keeps a web_search tool item requested -> done with no approval", () => {
    const ev = (phase: "requested" | "done"): AgentAction => ({
      type: "tool", event: { runId: R, callId: "w1", name: "web_search", phase, input: { query: "tauri" }, output: phase === "done" ? "1. t" : null, isError: false },
    });
    const s = run([...started, ev("requested"), ev("done")]);
    const tools = s.items.filter((i): i is ToolItem => i.kind === "tool");
    expect(tools).toHaveLength(1);
    expect(tools[0]).toMatchObject({ name: "web_search", phase: "done", output: "1. t" });
    expect(Object.keys(s.approvals)).toHaveLength(0);
  });

  const item = (name: string, input: unknown): ToolItem => ({
    kind: "tool", id: 1, callId: "c1", name, input, phase: "done", output: "1. t\n   u\n   s", isError: false,
  });

  it("ToolCard summarizes web_search by query and ask_user by question, as text", () => {
    const { rerender } = render(<ul><ToolCard tool={item("web_search", { query: "<b>tauri</b> 2", count: 3 })} /></ul>);
    expect(screen.getByText("<b>tauri</b> 2")).toBeInTheDocument();
    expect(document.querySelector("b")).toBeNull();
    rerender(<ul><ToolCard tool={item("ask_user", { question: "Chọn cái nào?" })} /></ul>);
    expect(screen.getByText("Chọn cái nào?")).toBeInTheDocument();
  });

  it("ApprovalCard shows the web_search query as plain text and decides", () => {
    const decided: string[] = [];
    render(
      <ApprovalCard
        approval={{ callId: "c1", name: "web_search", summary: "Search: <u>x</u>", detail: null, sessionAllowKey: "k", decided: null }}
        onDecide={(d) => decided.push(d)}
      />,
    );
    expect(screen.getByText("Search: <u>x</u>")).toBeInTheDocument();
    expect(screen.getByText(/Từ khóa tìm kiếm/)).toBeInTheDocument();
    expect(document.querySelector("u")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Cho phép một lần" }));
    expect(decided).toEqual(["once"]);
  });
});
