import { readFileSync } from "node:fs";
import { emit } from "@tauri-apps/api/event";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentsPanel } from "../components/AgentsPanel";
import { ApprovalCard } from "../components/ApprovalCard";
import { StatusIndicator } from "../components/StatusIndicator";
import { TodoPanel } from "../components/TodoPanel";
import { isNearEnd } from "../hooks/useStickToEnd";
import { t } from "../i18n/vi";
import { defaultSettings } from "../test/fixtures";
import { ChatScreen } from "../screens/ChatScreen";
import { autoGrow } from "../state/autoGrow";
import { installIpc } from "../test/ipc";

const R = "run-1";
const SKILLS = [{ name: "review", description: "Review", sizeBytes: 1, updatedAt: null }];

function setup() {
  return installIpc((cmd) => {
    switch (cmd) {
      case "sessions_list": return [];
      case "skills_list": return SKILLS;
      case "agent_send": return { runId: R, sessionId: "s1" };
      default: return true;
    }
  });
}
const fire = (name: string, payload: object) => act(async () => { await emit(name, { runId: R, ...payload }); });
const input = () => screen.getByLabelText("Tin nhắn") as HTMLTextAreaElement;
const type = (v: string) => fireEvent.change(input(), { target: { value: v } });
const enter = (over: object = {}) => fireEvent.keyDown(input(), { key: "Enter", ...over });
const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 20)); });

async function ready() {
  const ipc = setup();
  render(<ChatScreen />);
  await settle();
  return ipc;
}
async function startRun() {
  const ipc = await ready();
  type("go");
  enter();
  await screen.findByRole("button", { name: "Dừng" });
  await settle();
  return ipc;
}

describe("composer keyboard", () => {
  it("Enter sends and clears the input", async () => {
    const ipc = await ready();
    type("xin chào");
    expect(enter()).toBe(false); // default prevented: no newline
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect(ipc.last("agent_send")?.args).toEqual({ req: { sessionId: null, text: "xin chào", model: null } });
    expect(input().value).toBe("");
  });

  it("Shift+Enter keeps the browser's newline and does not send", async () => {
    const ipc = await ready();
    type("a");
    expect(enter({ shiftKey: true })).toBe(true);
    await settle();
    expect(ipc.count("agent_send")).toBe(0);
  });

  it("Enter with menu items open picks the skill instead of sending; the next Enter sends", async () => {
    const ipc = await ready();
    type("/rev");
    await screen.findByRole("listbox");
    enter();
    await settle();
    expect(ipc.count("agent_send")).toBe(0);
    expect(input().value).toBe("/review ");
    enter();
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
  });

  it("Enter while composing (IME) does not send", async () => {
    const ipc = await ready();
    type("tiếng");
    expect(enter({ isComposing: true })).toBe(true);
    expect(enter({ keyCode: 229 })).toBe(true);
    await settle();
    expect(ipc.count("agent_send")).toBe(0);
  });

  it("holding Enter picks a skill once and never goes on to send it", async () => {
    const ipc = await ready();
    type("/rev");
    await screen.findByRole("listbox");
    expect(enter({ repeat: true })).toBe(false); // e.g. still held from before the menu opened
    expect(input().value).toBe("/rev");
    enter();
    expect(input().value).toBe("/review ");
    expect(enter({ repeat: true })).toBe(false);
    await settle();
    expect(ipc.count("agent_send")).toBe(0);
    enter();
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
  });

  it("Enter with blank text or during a run sends nothing and keeps the draft", async () => {
    const ipc = await startRun();
    type("câu tiếp theo");
    enter();
    await settle();
    expect(ipc.count("agent_send")).toBe(1);
    expect(input().value).toBe("câu tiếp theo");
    await fire("agent:done", { sessionId: "s1", stopReason: "end_turn", rounds: 1, usage: null });
    type("   ");
    enter();
    await settle();
    expect(ipc.count("agent_send")).toBe(1);
  });
});

describe("send / stop button", () => {
  it("is Send (disabled while blank) when idle and Stop while running, never both", async () => {
    await ready();
    expect(screen.getByRole("button", { name: "Gửi" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Dừng" })).toBeNull();
    type("go");
    expect(screen.getByRole("button", { name: "Gửi" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    expect(await screen.findByRole("button", { name: "Dừng" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Gửi" })).toBeNull();
    expect(input()).toHaveFocus();
  });

  it("the second click of a double click on Send does not stop the run", async () => {
    const ipc = await startRun();
    fireEvent.click(screen.getByRole("button", { name: "Dừng" }), { detail: 2 });
    await settle();
    expect(ipc.count("agent_stop")).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Dừng" }), { detail: 1 });
    await waitFor(() => expect(ipc.count("agent_stop")).toBe(1));
  });

  it("the second click of a double click never decides an approval", () => {
    const onDecide = vi.fn();
    const ap = { callId: "c1", name: "run_command", summary: "x", detail: null, sessionAllowKey: "k", decided: null };
    render(<ApprovalCard approval={ap} onDecide={onDecide} />);
    fireEvent.click(screen.getByRole("button", { name: "Cho phép một lần" }), { detail: 2 });
    expect(onDecide).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cho phép một lần" }), { detail: 1 });
    expect(onDecide).toHaveBeenCalledExactlyOnceWith("once");
  });
});

describe("autoGrow", () => {
  afterEach(() => document.body.replaceChildren());
  const box = (scrollHeight: number) => {
    const el = document.body.appendChild(document.createElement("textarea")); // computed styles need an attached element
    el.style.lineHeight = "20px";
    Object.defineProperty(el, "scrollHeight", { value: scrollHeight });
    return el;
  };
  it("follows the text height and caps at 8 rows, then scrolls", () => {
    const small = box(60);
    autoGrow(small);
    expect([small.style.height, small.style.overflowY]).toEqual(["60px", "hidden"]);
    const big = box(900);
    autoGrow(big);
    expect([big.style.height, big.style.overflowY]).toEqual(["160px", "auto"]);
  });
  it("takes at most a quarter of a short window", () => {
    vi.stubGlobal("innerHeight", 500);
    try {
      const el = box(900);
      autoGrow(el);
      expect([el.style.height, el.style.overflowY]).toEqual(["125px", "auto"]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
  it("leaves a hidden input at its automatic height", () => {
    const el = box(0);
    autoGrow(el);
    expect(el.style.height).toBe("auto");
  });
});

describe("scrolling", () => {
  afterEach(() => vi.restoreAllMocks());

  /** Gives the log a size: 1000px of content in a 200px window. */
  function sizeLog() {
    const log = screen.getByRole("log");
    Object.defineProperty(log, "scrollHeight", { value: 1000, configurable: true });
    Object.defineProperty(log, "clientHeight", { value: 200, configurable: true });
    return log;
  }
  const scrollTo = (log: HTMLElement, top: number) => { log.scrollTop = top; fireEvent.scroll(log); };

  it("near the end means within 80px", () => {
    expect(isNearEnd({ scrollHeight: 1000, clientHeight: 200, scrollTop: 720 })).toBe(true);
    expect(isNearEnd({ scrollHeight: 1000, clientHeight: 200, scrollTop: 719 })).toBe(false);
  });

  it("follows new content at the end, but leaves a reader who scrolled up alone and offers a button", async () => {
    await startRun();
    const log = sizeLog();
    scrollTo(log, 800);
    expect(screen.queryByRole("button", { name: /Mới nhất/ })).toBeNull();
    await fire("agent:delta", { seq: 1, text: "một" });
    expect(log.scrollTop).toBe(1000);

    scrollTo(log, 100);
    const jump = screen.getByRole("button", { name: /Mới nhất/ });
    await fire("agent:delta", { seq: 2, text: " hai" });
    expect(log.scrollTop).toBe(100);

    fireEvent.click(jump);
    expect(log.scrollTop).toBe(1000);
    expect(screen.queryByRole("button", { name: /Mới nhất/ })).toBeNull();
    expect(log).toHaveFocus();
  });

  it("a new user message scrolls to the end even after scrolling up", async () => {
    const ipc = await ready();
    const log = sizeLog();
    scrollTo(log, 800);
    scrollTo(log, 0);
    type("mới");
    expect(log.scrollTop).toBe(0); // typing does not move the reader
    enter();
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect(log.scrollTop).toBe(1000);
  });

  it("resumes following after an approval although other content pushed the end away meanwhile", async () => {
    await startRun();
    const log = sizeLog();
    scrollTo(log, 800);
    const grow = (h: number) => Object.defineProperty(log, "scrollHeight", { value: h, configurable: true });
    await fire("agent:tool", { callId: "p1", name: "write_file", phase: "awaitingApproval", input: {}, output: null, isError: false });
    await fire("agent:approval", { callId: "p1", name: "write_file", summary: "p1", detail: null, sessionAllowKey: "k" });
    const held = log.scrollTop;
    grow(2000);
    await fire("agent:tool", { callId: "x1", name: "read_file", phase: "done", input: {}, output: "ok", isError: false });
    fireEvent.scroll(log); // a scroll event without upward movement is not the reader leaving
    expect(log.scrollTop).toBe(held);
    type("nháp"); // typing must not pull the open card away either
    expect(log.scrollTop).toBe(held);
    expect(screen.getByRole("button", { name: /Mới nhất/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cho phép một lần" }));
    await fire("agent:delta", { seq: 1, text: "xong" });
    expect(log.scrollTop).toBe(2000);
  });

  it("a small move up stops following at once; moving back down near the end resumes it", async () => {
    await startRun();
    const log = sizeLog();
    scrollTo(log, 800);
    scrollTo(log, 760);
    await fire("agent:delta", { seq: 1, text: "a" });
    expect(log.scrollTop).toBe(760);
    scrollTo(log, 790);
    await fire("agent:delta", { seq: 2, text: "b" });
    expect(log.scrollTop).toBe(1000);
  });

  it("does not resume following if the reader scrolled up while the approval was open", async () => {
    await startRun();
    const log = sizeLog();
    scrollTo(log, 800);
    await fire("agent:approval", { callId: "p1", name: "write_file", summary: "p1", detail: null, sessionAllowKey: "k" });
    scrollTo(log, 300);
    fireEvent.click(screen.getByRole("button", { name: "Cho phép một lần" }));
    await fire("agent:delta", { seq: 1, text: "xong" });
    expect(log.scrollTop).toBe(300);
  });

  it("the scroll area contains its hidden role labels (they are absolutely positioned)", () => {
    const css = readFileSync("src/styles/chat.css", "utf8");
    expect(/^\.messages \{([^}]*)\}/m.exec(css)?.[1]).toContain("position: relative");
  });

  it("scrolls the first pending approval into view, and the next one only after a decision", async () => {
    const seen: string[] = [];
    const proto = HTMLElement.prototype as { scrollIntoView?: unknown };
    const before = proto.scrollIntoView;
    proto.scrollIntoView = function (this: HTMLElement) { seen.push(this.dataset.callId ?? "?"); };
    try {
      await startRun();
      for (const callId of ["c1", "c2"]) {
        await fire("agent:tool", { callId, name: "write_file", phase: "awaitingApproval", input: {}, output: null, isError: false });
        await fire("agent:approval", { callId, name: "write_file", summary: callId, detail: null, sessionAllowKey: "k" });
      }
      expect(seen).toEqual(["c1"]);
      fireEvent.click(within(screen.getAllByRole("group")[0]).getByRole("button", { name: "Cho phép một lần" }));
      await waitFor(() => expect(seen).toEqual(["c1", "c2"]));
    } finally {
      proto.scrollIntoView = before;
    }
  });
});

describe("empty state", () => {
  it("offers 3 examples that fill the input without sending", async () => {
    const ipc = await ready();
    const examples = within(screen.getByRole("list", { name: "Yêu cầu mẫu" })).getAllByRole("button");
    expect(examples).toHaveLength(3);
    fireEvent.click(examples[0]);
    expect(input().value).toBe(t("chat.example.summary"));
    expect(input()).toHaveFocus();
    fireEvent.click(examples[1]);
    expect(input().value).toBe(t("chat.example.todo"));
    await settle();
    expect(ipc.count("agent_send")).toBe(0);
  });

  it("shows the 4th card only when the task screen can be opened, and it opens it", async () => {
    await ready();
    expect(screen.queryByRole("button", { name: /Giao việc chạy nền/ })).toBeNull();
    cleanup();
    const onOpenTasks = vi.fn();
    render(<ChatScreen backend="api" settings={defaultSettings()} onOpenTasks={onOpenTasks} />);
    await settle();
    fireEvent.click(screen.getByRole("button", { name: /Giao việc chạy nền/ }));
    expect(onOpenTasks).toHaveBeenCalledTimes(1);
  });

  it("keeps text the user already typed, and goes away once there are messages", async () => {
    await ready();
    type("ghi chú của tôi");
    fireEvent.click(screen.getByRole("button", { name: new RegExp(t("chat.example.readmeTitle")) }));
    expect(input().value).toBe(`ghi chú của tôi\n${t("chat.example.readme")}`);
    enter();
    await screen.findByRole("button", { name: "Dừng" });
    expect(screen.queryByRole("list", { name: "Yêu cầu mẫu" })).toBeNull();
  });
});

describe("strips above the composer", () => {
  const todos = (["completed", "completed", "inProgress", "pending", "pending"] as const)
    .map((status, i) => ({ id: `${i}`, content: `việc ${i}`, status }));
  const agents = (["done", "started", "error"] as const).map((state, i) => ({ agentId: `${i}`, name: `phụ ${i}`, state, rounds: i }));

  it("shows progress as a bar and names the step in progress, only while the run is going", () => {
    const { container, rerender } = render(<TodoPanel items={todos} running />);
    const fill = () => container.querySelector<HTMLElement>(".todo-bar-fill")!;
    expect(fill().style.width).toBe("40%"); // 2 of 5 done
    expect(screen.getByRole("region", { name: "Việc cần làm" })).toHaveTextContent("Đang làm: việc 2");
    rerender(<TodoPanel items={todos} running={false} />);
    expect(screen.getByRole("region", { name: "Việc cần làm" })).not.toHaveTextContent("Đang làm:");
    expect(fill().style.width).toBe("40%");
  });

  it("fold to a one-line summary when the run ends and can be reopened", () => {
    const view = (running: boolean) => <><TodoPanel items={todos} running={running} /><AgentsPanel agents={agents} running={running} /></>;
    const { rerender } = render(view(true));
    expect(screen.getByText("việc 2")).toBeInTheDocument();
    expect(screen.getByText("phụ 1")).toBeInTheDocument();
    rerender(view(false));
    expect(screen.queryByText("việc 2")).toBeNull();
    expect(screen.queryByText("phụ 1")).toBeNull();
    expect(screen.getByRole("region", { name: "Việc cần làm" })).toHaveTextContent(/^Việc cần làm 2\/5$/);
    expect(screen.getByRole("region", { name: "Agent con" })).toHaveTextContent(/^Agent con 3$/);
    const open = screen.getByRole("button", { name: "Mở danh sách agent con" });
    expect(open).toHaveAttribute("aria-expanded", "false");
    expect(open).toHaveAccessibleDescription("Agent con 3");
    fireEvent.click(open);
    expect(screen.getByText("phụ 1")).toBeInTheDocument();
    expect(screen.queryByText("việc 2")).toBeNull();
  });

  it("stay folded while running once the user folded them", () => {
    const { rerender } = render(<TodoPanel items={todos} running />);
    fireEvent.click(screen.getByRole("button", { name: "Thu gọn danh sách việc" }));
    rerender(<TodoPanel items={[...todos]} running />);
    expect(screen.queryByText("việc 2")).toBeNull();
  });
});

describe("status indicator", () => {
  it("is an empty live region when idle and spells every state out", () => {
    const { rerender } = render(<StatusIndicator runState="idle" />);
    const status = screen.getByRole("status");
    expect(status).toBeEmptyDOMElement();
    for (const [state, text] of [
      ["connecting", "Đang kết nối…"], ["streaming", "Agent đang trả lời…"], ["awaitingApproval", "Đang chờ bạn duyệt"],
      ["awaitingInput", "Agent đang chờ câu trả lời của bạn"], ["stopped", "Đã dừng"], ["done", "Hoàn tất"], ["error", "Lượt chạy gặp lỗi"],
    ] as const) {
      rerender(<StatusIndicator runState={state} />);
      expect(screen.getByRole("status")).toBe(status);
      expect(status).toHaveTextContent(text);
    }
  });

  it("follows the run in the chat and the round limit notice stays visible", async () => {
    await startRun();
    expect(screen.getByTestId("chat-status")).toHaveTextContent("Đang kết nối…");
    await fire("agent:delta", { seq: 1, text: "x" });
    expect(screen.getByTestId("chat-status")).toHaveTextContent("Agent đang trả lời…");
    await fire("agent:done", { sessionId: "s1", stopReason: "round_limit", rounds: 25, usage: null });
    expect(screen.getByTestId("chat-status")).toHaveTextContent("Hoàn tất");
    expect(screen.getByText("Đã chạm giới hạn số vòng công cụ.")).toBeInTheDocument();
  });
});
