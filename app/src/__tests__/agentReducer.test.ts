import { describe, expect, it } from "vitest";
import type { AssistantItem, ToolItem } from "../state/agent";
import { agentReducer, initialAgentState, isRunning, type AgentAction, type AgentState } from "../state/agent";

const R = "run-1";
const run = (actions: AgentAction[], from: AgentState = initialAgentState) => actions.reduce(agentReducer, from);
const started: AgentAction[] = [
  { type: "sending", text: "hi" },
  { type: "runStarted", runId: R, sessionId: "s1" },
];
const delta = (seq: number, text: string, runId = R): AgentAction => ({ type: "delta", event: { runId, seq, text } });
const tool = (phase: ToolItem["phase"], over: Partial<{ output: string | null; isError: boolean; runId: string }> = {}): AgentAction => ({
  type: "tool",
  event: { runId: over.runId ?? R, callId: "c1", name: "write_file", phase, input: { path: "a.txt" }, output: over.output ?? null, isError: over.isError ?? false },
});
const approval = (): AgentAction => ({
  type: "approval",
  event: { runId: R, callId: "c1", name: "write_file", summary: "Write a.txt", detail: "@@ -1 +1 @@\n-a\n+b", sessionAllowKey: "k" },
});

describe("agentReducer", () => {
  it("sending adds the user message and marks the run as connecting", () => {
    const s = run(started);
    expect(s.items).toEqual([{ kind: "user", id: 1, text: "hi" }]);
    expect(s.runState).toBe("connecting");
    expect(s.sessionId).toBe("s1");
    expect(isRunning(s)).toBe(true);
  });

  it("orders deltas by seq and ignores duplicates", () => {
    const s = run([...started, delta(2, "lo"), delta(1, "hel"), delta(1, "hel"), delta(3, "!")]);
    const a = s.items[1] as AssistantItem;
    expect(a.text).toBe("hello!");
    expect(a.streaming).toBe(true);
    expect(s.runState).toBe("streaming");
  });

  it("ignores events of another run", () => {
    const s = run([...started, delta(1, "x", "other"), tool("running", { runId: "other" })]);
    expect(s.items).toHaveLength(1);
  });

  it("buffers events before runStarted and replays only those of the returned runId (F2)", () => {
    const sched = (n: number): AgentAction => delta(n, `sched${n}`, "sched-1");
    let s = run([{ type: "sending", text: "hi" }, sched(1), delta(1, "early"), sched(2), {
      type: "approval", event: { runId: "sched-1", callId: "x", name: "run_command", summary: "s", detail: null, sessionAllowKey: "k" },
    }]);
    expect(s.runId).toBeNull();
    expect(s.items).toHaveLength(1);
    s = run([{ type: "runStarted", runId: R, sessionId: "s1" }, sched(3), delta(2, " late")], s);
    expect(s.runId).toBe(R);
    expect((s.items[1] as AssistantItem).text).toBe("early late");
    expect(s.items).toHaveLength(2);
    expect(s.approvals).toEqual({});
  });

  it("a scheduled run's events never become the chat's run: approvals and Stop use the right runId (F2)", () => {
    const foreign: AgentAction = {
      type: "approval", event: { runId: "sched-1", callId: "c9", name: "write_file", summary: "s", detail: null, sessionAllowKey: "k" },
    };
    const s = run([{ type: "sending", text: "hi" }, delta(1, "x", "sched-1"), foreign,
      { type: "runStarted", runId: R, sessionId: "s1" }, foreign, tool("requested"), approval()]);
    expect(s.runId).toBe(R);
    expect(Object.keys(s.approvals)).toEqual(["c1"]);
    expect(s.items.map((i) => i.kind)).toEqual(["user", "tool"]);
  });

  it("events with no run in flight are ignored", () => {
    expect(run([delta(1, "x")]).items).toHaveLength(0);
  });

  it("a tool entry closes the streaming bubble and later text opens a new one", () => {
    const s = run([...started, delta(1, "a"), tool("requested"), delta(2, "b")]);
    expect(s.items.map((i) => i.kind)).toEqual(["user", "assistant", "tool", "assistant"]);
    expect((s.items[1] as AssistantItem).streaming).toBe(false);
    expect((s.items[3] as AssistantItem).text).toBe("b");
  });

  it("tool phases advance and never regress; output is kept", () => {
    const s = run([...started, tool("requested"), tool("running"), tool("done", { output: "ok" }), tool("running")]);
    const t = s.items[1] as ToolItem;
    expect(t.phase).toBe("done");
    expect(t.output).toBe("ok");
    expect(s.items.filter((i) => i.kind === "tool")).toHaveLength(1);
  });

  it("approval lifecycle: pending, decided, removed when the tool runs", () => {
    let s = run([...started, tool("requested"), approval(), tool("awaitingApproval")]);
    expect(s.runState).toBe("awaitingApproval");
    expect(s.approvals.c1.decided).toBeNull();
    s = agentReducer(s, { type: "approvalSent", callId: "c1", decision: "once" });
    expect(s.approvals.c1.decided).toBe("once");
    s = agentReducer(s, { type: "approvalFailed", callId: "c1" });
    expect(s.approvals.c1.decided).toBeNull();
    s = run([tool("running"), { type: "status", event: { runId: R, state: "streaming", at: "t" } }], s);
    expect(s.approvals).toEqual({});
    expect(s.runState).toBe("streaming");
  });

  it("a denied tool removes its approval and is shown as denied", () => {
    const s = run([...started, tool("requested"), approval(), tool("denied", { output: "The user denied this action.", isError: true })]);
    expect(s.approvals).toEqual({});
    expect((s.items[1] as ToolItem).phase).toBe("denied");
  });

  it("done finalizes the bubble and records the session", () => {
    const s = run([...started, delta(1, "x"), { type: "done", event: { runId: R, sessionId: "s9", stopReason: "end_turn", rounds: 2, usage: null } }]);
    expect((s.items[1] as AssistantItem).streaming).toBe(false);
    expect(s.runState).toBe("done");
    expect(s.sessionId).toBe("s9");
    expect(s.rounds).toBe(2);
    expect(isRunning(s)).toBe(false);
    // a late status does not revive the run
    expect(agentReducer(s, { type: "status", event: { runId: R, state: "streaming", at: "t" } }).runState).toBe("done");
  });

  it("error finalizes the bubble, clears approvals and stores the error", () => {
    const err = { code: "E_HTTP" as const, message: "boom", detail: null };
    const s = run([...started, delta(1, "x"), tool("requested"), approval(), { type: "error", event: { runId: R, error: err } }]);
    expect(s.runState).toBe("error");
    expect(s.error).toEqual(err);
    expect(s.approvals).toEqual({});
  });

  it("stopped status finalizes the stream", () => {
    const s = run([...started, delta(1, "x"), { type: "status", event: { runId: R, state: "stopped", at: "t" } }]);
    expect(s.runState).toBe("stopped");
    expect((s.items[1] as AssistantItem).streaming).toBe(false);
  });

  it("sendFailed stores the error", () => {
    const s = run([{ type: "sending", text: "x" }, { type: "sendFailed", error: { code: "E_CONFIG", message: "no key", detail: null } }]);
    expect(s.runState).toBe("error");
    expect(s.error?.code).toBe("E_CONFIG");
  });

  it("loadHistory turns a SessionView into items and sets the session", () => {
    const s = run([{
      type: "loadHistory",
      view: {
        id: "s5", title: "t", createdAt: "a", updatedAt: "b", model: "m", todos: [{ id: "1", content: "x", status: "pending" }],
        items: [
          { role: "user", text: "q", tools: [] },
          { role: "assistant", text: "a", tools: [
            { callId: "x", name: "read_file", input: { path: "p" }, output: "out", isError: false },
            { callId: "y", name: "run_command", input: {}, output: "bad", isError: true },
          ] },
        ],
      },
    }]);
    expect(s.sessionId).toBe("s5");
    expect(s.todos).toEqual([{ id: "1", content: "x", status: "pending" }]);
    expect(s.items.map((i) => i.kind)).toEqual(["user", "assistant", "tool", "tool"]);
    expect((s.items[2] as ToolItem).phase).toBe("done");
    expect((s.items[3] as ToolItem).phase).toBe("error");
    expect(s.runState).toBe("idle");
    expect(run([{ type: "newChat" }], s)).toEqual(initialAgentState);
  });
});
