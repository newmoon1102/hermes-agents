import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { RunStrips, RunTimeline, type RunTimelineProps } from "../components/RunTimeline";
import { useAgent } from "../hooks/useAgent";
import {
  agentReducer, initialAgentState, pendingCallId, type AgentEventAction, type AgentState, type PendingApproval, type ToolItem,
} from "../state/agent";
import { installIpc } from "../test/ipc";

const R = "run-task";
const S = "task-1";

const tool = (id: number, callId: string): ToolItem => ({
  kind: "tool", id, callId, name: "write_file", input: { path: "a.txt" }, phase: "awaitingApproval", output: null, isError: false,
});
const approval = (callId: string): PendingApproval => ({
  callId, name: "write_file", summary: `Write ${callId}`, detail: null, sessionAllowKey: "k", decided: null,
});

function show(run: Partial<AgentState>, props: Partial<RunTimelineProps> = {}) {
  const onApprove = vi.fn();
  const onAnswer = vi.fn(async () => true);
  const r = render(<RunTimeline run={{ ...initialAgentState, ...run }} onApprove={onApprove} onAnswer={onAnswer} {...props} />);
  return { ...r, onApprove, onAnswer };
}

describe("RunTimeline", () => {
  it("renders messages and tool cards in order, as text, without a composer", () => {
    const evil = "<b>bold</b>";
    const { container } = show({
      items: [
        { kind: "summary", id: 1, text: "earlier" },
        { kind: "user", id: 2, text: "do it" },
        { kind: "assistant", id: 3, text: evil, streaming: false, parts: [] },
        tool(4, "c1"),
        { kind: "assistant", id: 5, text: "finished", streaming: false, parts: [] },
      ],
    });
    expect(Array.from(container.querySelectorAll(".chat-col > *")).map((e) => e.className)).toEqual([
      "msg msg-summary", "msg msg-user", "msg msg-assistant", "tool-entry step-group", "msg msg-assistant",
    ]);
    expect(screen.getByText(evil)).toBeInTheDocument();
    expect(container.querySelector("b")).toBeNull();
    expect(screen.queryByRole("button", { name: /write_file/ })).toBeNull(); // folded
    fireEvent.click(screen.getByRole("button", { name: /Xem các bước xử lý/ }));
    expect(screen.getByRole("button", { name: /write_file/ })).toHaveAttribute("aria-expanded", "false");
    // the visible "Athena" label appears once per turn
    expect(container.querySelectorAll(".msg-assistant .msg-role:not(.visually-hidden)")).toHaveLength(1);
    expect(container.querySelectorAll(".msg-avatar")).toHaveLength(1); // the avatar goes with the visible label, and is decoration
    expect(container.querySelector(".msg-avatar")).toHaveAttribute("aria-hidden", "true");
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(container.querySelector("form, textarea, select")).toBeNull();
  });

  it("puts an approval under its tool card, orphans at the end, and reports the decision with its callId", () => {
    const { onApprove } = show({
      items: [tool(1, "c1"), { kind: "assistant", id: 2, text: "after", streaming: false, parts: [] }],
      approvals: { orphan: approval("orphan"), c1: approval("c1") },
    });
    const cards = screen.getAllByRole("group", { name: /Agent xin phép/ });
    expect(cards.map((c) => c.dataset.callId)).toEqual(["c1", "orphan"]);
    expect(cards[0].closest(".tool-entry")).not.toBeNull();
    fireEvent.click(within(cards[0]).getByRole("button", { name: "Cho phép một lần" }));
    fireEvent.click(within(cards[1]).getByRole("button", { name: "Từ chối" }));
    expect(onApprove.mock.calls).toEqual([["c1", "once"], ["orphan", "deny"]]);
  });

  it("shows the question and sends the answer with its callId", async () => {
    const { onAnswer } = show({ question: { callId: "q1", question: "Which one?", options: ["A", "B"], sending: false } });
    expect(screen.getByText("Which one?")).toBeInTheDocument();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "B" })); });
    expect(onAnswer).toHaveBeenCalledExactlyOnceWith("q1", "B");
  });

  it("shows the empty content only while there is nothing else", () => {
    const { container, unmount } = show({}, { emptyContent: <p>nothing yet</p> });
    expect(screen.getByText("nothing yet")).toBeInTheDocument();
    expect(container.firstElementChild).toHaveClass("chat-col-empty");
    unmount();
    show({ error: { code: "E_CONFIG", message: "boom", detail: "why" } }, { emptyContent: <p>nothing yet</p> });
    expect(screen.queryByText("nothing yet")).toBeNull();
    expect(screen.getByRole("alert")).toHaveTextContent("Lỗi: boom");
    expect(screen.getByTestId("error-detail")).toHaveTextContent("why");
  });

  it("RunStrips shows todos and sub agents", () => {
    render(<RunStrips running run={{
      todos: [{ id: "1", content: "step", status: "inProgress" }],
      subAgents: [{ agentId: "s1", name: "Alpha", state: "started", rounds: 1 }],
    }} />);
    expect(screen.getByTestId("todo-panel")).toHaveTextContent("step");
    expect(screen.getByTestId("agents-panel")).toHaveTextContent("Alpha");
  });

  it("pendingCallId: undecided approvals in display order, then the question", () => {
    const question = { callId: "q", question: "?", options: [], sending: false };
    const items = [tool(1, "c1"), tool(2, "c2")];
    const approvals = { c2: approval("c2"), c1: { ...approval("c1"), decided: "once" as const } };
    expect(pendingCallId({ items, approvals, question })).toBe("c2");
    expect(pendingCallId({ items, approvals: {}, question })).toBe("q");
    expect(pendingCallId({ items, approvals: {}, question: null })).toBeNull();
  });
});

const view = (items: unknown[], id = S) => ({ id, title: "T", createdAt: "a", updatedAt: "b", model: "m", items, todos: [] });
const savedRound = [
  { role: "user", text: "do it", tools: [] },
  { role: "assistant", text: "reading", tools: [{ callId: "c1", name: "read_file", input: {}, output: "ok", isError: false }] },
];
const texts = (s: AgentState) => s.items.map((i) => (i.kind === "tool" ? i.callId : i.text));
const delta = (seq: number, text: string, runId = R): AgentEventAction => ({ type: "delta", event: { runId, seq, text } });
const toolDone = (callId: string): AgentEventAction => ({
  type: "tool", event: { runId: R, callId, name: "read_file", phase: "done", input: {}, output: "ok", isError: false },
});
const done: AgentEventAction = { type: "done", event: { runId: R, sessionId: S, stopReason: "end_turn", rounds: 2, usage: null } };
const replay = (missed: AgentEventAction[], items: unknown[]) =>
  agentReducer(agentReducer(initialAgentState, { type: "attach", sessionId: S, missed }), { type: "attached", runId: R, view: view(items) as never });

describe("attach reducer", () => {
  it("does not repeat a saved round, and keeps what came after it", () => {
    const s = replay([delta(1, "reading"), toolDone("c1"), delta(2, "next")], savedRound);
    expect(texts(s)).toEqual(["do it", "reading", "c1", "next"]);
    expect(s.runState).toBe("streaming");
  });

  it("does not repeat the last reply of a run that ended while loading", () => {
    const s = replay([delta(1, "all "), delta(2, "done"), done], [...savedRound, { role: "assistant", text: "all done", tools: [] }]);
    expect(texts(s)).toEqual(["do it", "reading", "c1", "all done"]);
    expect(s.runState).toBe("done");
  });

  it("ignores buffered events of other runs", () => {
    expect(texts(replay([delta(1, "other", "run-x")], savedRound))).toEqual(["do it", "reading", "c1"]);
  });
});

describe("useAgent.attach", () => {
  it("shows the saved history, follows only its run, and acts on that run", async () => {
    let release = (_: unknown) => {};
    const ipc = installIpc((cmd) => {
      if (cmd === "session_get") return new Promise((r) => { release = r; });
      return cmd === "agent_approve" || cmd === "agent_answer" || cmd === "agent_stop" ? true : null;
    });
    const { result } = renderHook(() => useAgent());
    let attached!: Promise<unknown>;
    act(() => { attached = result.current.attach(R, S); });
    await waitFor(() => expect(ipc.count("session_get")).toBe(1));
    await act(async () => {
      await emit("agent:approval", { runId: R, callId: "c2", name: "write_file", summary: "w", detail: null, sessionAllowKey: "k" });
      await emit("agent:delta", { runId: "run-other", seq: 1, text: "not mine" });
    });
    expect(result.current.running).toBe(true);
    await act(async () => { release(view(savedRound)); expect(await attached).toBeNull(); });
    expect(texts(result.current.state)).toEqual(["do it", "reading", "c1"]);
    expect(result.current.state.approvals.c2).toBeDefined();

    await act(async () => { await result.current.approve("c2", "once"); await result.current.stop(); });
    expect(ipc.last("agent_approve")?.args).toEqual({ runId: R, callId: "c2", decision: "once" });
    expect(ipc.last("agent_stop")?.args).toEqual({ runId: R });
    expect(ipc.count("agent_send")).toBe(0);
  });

  it("still follows the run when its history cannot be read", async () => {
    installIpc((cmd) => {
      if (cmd === "session_get") throw { code: "E_NOT_FOUND", message: "session not found", detail: null };
      return null;
    });
    const { result } = renderHook(() => useAgent());
    let error: unknown;
    await act(async () => { error = await result.current.attach(R, S); });
    expect(error).toMatchObject({ code: "E_NOT_FOUND" });
    await act(async () => { await emit("agent:delta", { runId: R, seq: 1, text: "live" }); });
    expect(texts(result.current.state)).toEqual(["live"]);
  });

  it.each(["attach", "loadSession"] as const)("a slow attach never replaces a later %s", async (later) => {
    const release: Record<string, (v: unknown) => void> = {};
    installIpc((cmd, args) => (cmd === "session_get" ? new Promise((r) => { release[args?.sessionId as string] = r; }) : null));
    const { result } = renderHook(() => useAgent());
    const all: Promise<unknown>[] = [];
    act(() => { all.push(result.current.attach(R, S)); });
    await waitFor(() => expect(release[S]).toBeDefined());
    act(() => { all.push(later === "attach" ? result.current.attach("run-2", "task-2") : result.current.loadSession("task-2")); });
    await waitFor(() => expect(release["task-2"]).toBeDefined());
    await act(async () => {
      release["task-2"](view([{ role: "user", text: "second", tools: [] }], "task-2"));
      await all[1];
      release[S](view(savedRound));
      await all[0];
    });
    expect(texts(result.current.state)).toEqual(["second"]);
    expect(result.current.state.sessionId).toBe("task-2");
    expect(result.current.state.runId).toBe(later === "attach" ? "run-2" : null);
  });
});
