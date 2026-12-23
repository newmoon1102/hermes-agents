import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { AgentsPanel } from "../components/AgentsPanel";
import { ApprovalCard } from "../components/ApprovalCard";
import { ToolCard } from "../components/ToolCard";
import { ChatScreen } from "../screens/ChatScreen";
import { agentReducer, initialAgentState, type AgentAction, type AgentState, type ToolItem } from "../state/agent";
import { installIpc } from "../test/ipc";

const R = "run-1";
const run = (actions: AgentAction[], from: AgentState = initialAgentState) => actions.reduce(agentReducer, from);
const started: AgentAction[] = [{ type: "sending", text: "hi" }, { type: "runStarted", runId: R, sessionId: "s1" }];
const sub = (agentId: string, name: string, state: "started" | "done" | "error", rounds = 0, runId = R): AgentAction => ({
  type: "sub", event: { runId, agentId, name, state, rounds },
});
const tool = (callId: string, agent?: string | null, phase: ToolItem["phase"] = "requested"): AgentAction => ({
  type: "tool",
  event: { runId: R, callId, name: "write_file", phase, input: { path: "a.txt" }, output: null, isError: false, ...(agent === undefined ? {} : { agent }) },
});
const approval = (callId: string, agent?: string | null): AgentAction => ({
  type: "approval",
  event: { runId: R, callId, name: "write_file", summary: `Write ${callId}`, detail: null, sessionAllowKey: "k", ...(agent === undefined ? {} : { agent }) },
});

describe("sub agent reducer", () => {
  it("keeps the agent tag on tool items and approvals", () => {
    const s = run([...started, tool("s1:c1", "Tìm kiếm"), approval("s1:c1", "Tìm kiếm")]);
    expect((s.items[1] as ToolItem).agent).toBe("Tìm kiếm");
    expect(s.approvals["s1:c1"].agent).toBe("Tìm kiếm");
    // a later update without the tag keeps it
    const s2 = run([tool("s1:c1", undefined, "running")], s);
    expect((s2.items[1] as ToolItem).agent).toBe("Tìm kiếm");
  });

  it("old payloads without agent still work (null)", () => {
    const s = run([...started, tool("c1"), approval("c1")]);
    expect((s.items[1] as ToolItem).agent).toBeNull();
    expect(s.approvals.c1.agent).toBeNull();
  });

  it("sub events update the panel state in place", () => {
    const s = run([...started, sub("s1", "A", "started"), sub("s2", "B", "started"), sub("s1", "A", "done", 3), sub("s2", "B", "error", 10)]);
    expect(s.subAgents).toEqual([
      { agentId: "s1", name: "A", state: "done", rounds: 3 },
      { agentId: "s2", name: "B", state: "error", rounds: 10 },
    ]);
    // a late "started" does not undo a finished agent
    expect(run([sub("s1", "A", "started", 0)], s).subAgents[0].state).toBe("done");
  });

  it("two batches with run-unique ids are both listed; old rows keep their final state", () => {
    const s = run([...started, sub("s1", "A", "started"), sub("s2", "B", "started"), sub("s1", "A", "done", 2), sub("s2", "B", "error", 3),
      sub("s3", "C", "started"), sub("s4", "D", "started")]);
    expect(s.subAgents.map((a) => [a.agentId, a.state])).toEqual([["s1", "done"], ["s2", "error"], ["s3", "started"], ["s4", "started"]]);
    expect(run([sub("s1", "A", "started")], s).subAgents[0]).toMatchObject({ state: "done", rounds: 2 });
  });

  it.each([
    ["stopped", { type: "status", event: { runId: R, state: "stopped" } }],
    ["error", { type: "error", event: { runId: R, error: { code: "x", message: "m" } } }],
    ["done", { type: "done", event: { runId: R, sessionId: "s1", stopReason: "end_turn", rounds: 1 } }],
  ] as Array<[string, AgentAction]>)("settles running sub agents as stopped when the run ends (%s)", (_n, end) => {
    const s = run([...started, sub("s1", "A", "started"), sub("s2", "B", "done", 2), end]);
    expect(s.subAgents.map((a) => a.state)).toEqual(["stopped", "done"]);
    // a late "started" after the end is not shown as running
    expect(run([sub("s9", "Z", "started")], s).subAgents.at(-1)?.state).toBe("stopped");
  });

  it("ignores sub events of another run and resets on a new run", () => {
    const s = run([...started, sub("s1", "A", "started", 0, "other")]);
    expect(s.subAgents).toEqual([]);
    const s2 = run([sub("s1", "A", "started")], s);
    expect(s2.subAgents).toHaveLength(1);
    expect(run([{ type: "sending", text: "again" }], s2).subAgents).toEqual([]);
    expect(run([{ type: "newChat" }], s2).subAgents).toEqual([]);
  });

  it("two approvals of different sub agents stay pending together", () => {
    const s = run([...started, approval("s1:c1", "A"), approval("s2:c1", "B")]);
    expect(Object.keys(s.approvals).sort()).toEqual(["s1:c1", "s2:c1"]);
    const s2 = run([tool("s1:c1", "A", "running")], s);
    expect(Object.keys(s2.approvals)).toEqual(["s2:c1"]);
  });
});

describe("sub agent components", () => {
  it("ToolCard shows the agent label", () => {
    const item: ToolItem = { kind: "tool", id: 1, callId: "s1:c1", name: "write_file", input: {}, phase: "running", output: null, isError: false, agent: "Báo cáo" };
    render(<ul><ToolCard tool={item} /></ul>);
    expect(screen.getByText("Agent con: Báo cáo")).toBeInTheDocument();
  });

  it("ToolCard without agent shows no label", () => {
    const item: ToolItem = { kind: "tool", id: 1, callId: "c1", name: "write_file", input: {}, phase: "running", output: null, isError: false };
    render(<ul><ToolCard tool={item} /></ul>);
    expect(screen.queryByText(/Agent con/)).toBeNull();
  });

  it("ApprovalCard shows the agent label as plain text", () => {
    const ap = { callId: "s1:c1", name: "run_command", summary: "x", detail: null, sessionAllowKey: "k", decided: null, agent: "<b>A</b>" };
    const { container } = render(<ApprovalCard approval={ap} onDecide={() => undefined} />);
    expect(screen.getByText("Agent con: <b>A</b>")).toBeInTheDocument();
    expect(container.querySelector("b")).toBeNull();
  });

  it("two ApprovalCards for the same tool have different accessible names", () => {
    const mk = (agent: string) => ({ callId: `${agent}:c1`, name: "write_file", summary: "x", detail: null, sessionAllowKey: "k", decided: null, agent });
    render(<><ApprovalCard approval={mk("Alpha")} onDecide={() => undefined} /><ApprovalCard approval={mk("Beta")} onDecide={() => undefined} /></>);
    expect(screen.getByRole("group", { name: /Agent con: Alpha.*write_file/ })).toBeInTheDocument();
    expect(screen.getByRole("group", { name: /Agent con: Beta.*write_file/ })).toBeInTheDocument();
  });

  it("AgentsPanel shows the stopped state", () => {
    render(<AgentsPanel agents={[{ agentId: "s1", name: "A", state: "stopped", rounds: 1 }]} />);
    expect(screen.getByRole("listitem")).toHaveTextContent("Đã dừng");
  });

  it("AgentsPanel lists name and state; empty renders nothing", () => {
    const { container, rerender } = render(<AgentsPanel agents={[]} />);
    expect(container).toBeEmptyDOMElement();
    rerender(<AgentsPanel agents={[
      { agentId: "s1", name: "A", state: "started", rounds: 1 },
      { agentId: "s2", name: "B", state: "error", rounds: 10 },
    ]} />);
    const list = screen.getByRole("list", { name: "Agent con" });
    const items = within(list).getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(items[0]).toHaveTextContent("A");
    expect(items[0]).toHaveTextContent("Đang chạy");
    expect(items[1]).toHaveTextContent("Lỗi");
  });
});

describe("ChatScreen with sub agents", () => {
  it("two simultaneous approvals: approving one sends only its callId", async () => {
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "agent_send") return { runId: R, sessionId: "22222222-2222-2222-2222-222222222222" };
      if (cmd === "agent_approve") return true;
      return null;
    });
    const fire = (name: string, payload: unknown) => act(async () => { await emit(name, payload); });
    render(<ChatScreen />);
    await new Promise((r) => setTimeout(r, 20));
    fireEvent.change(screen.getByLabelText("Tin nhắn"), { target: { value: "go" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Dừng" })).toBeInTheDocument());

    await fire("agent:sub", { runId: R, agentId: "s1", name: "Alpha", state: "started", rounds: 0 });
    await fire("agent:sub", { runId: R, agentId: "s2", name: "Beta", state: "started", rounds: 0 });
    expect(screen.getByTestId("agents-panel")).toHaveTextContent("Alpha");
    expect(screen.getByTestId("agents-panel")).toHaveTextContent("Beta");

    for (const [id, who] of [["s1:c1", "Alpha"], ["s2:c1", "Beta"]]) {
      await fire("agent:tool", { runId: R, callId: id, name: "write_file", phase: "requested", input: { path: `${who}.txt` }, output: null, isError: false, agent: who });
      await fire("agent:approval", { runId: R, callId: id, name: "write_file", summary: `Write ${who}`, detail: null, sessionAllowKey: "k", agent: who });
    }
    const groups = await screen.findAllByRole("group", { name: /Agent xin phép/ });
    expect(groups).toHaveLength(2);
    expect(within(groups[0]).getByText("Agent con: Alpha")).toBeInTheDocument();
    expect(within(groups[1]).getByText("Agent con: Beta")).toBeInTheDocument();

    fireEvent.click(within(groups[1]).getByRole("button", { name: "Cho phép một lần" }));
    await waitFor(() => expect(ipc.count("agent_approve")).toBe(1));
    expect(ipc.last("agent_approve")?.args).toEqual({ runId: R, callId: "s2:c1", decision: "once" });
    expect(within(groups[1]).getByRole("button", { name: "Từ chối" })).toBeDisabled();
    expect(within(groups[0]).getByRole("button", { name: "Từ chối" })).toBeEnabled();
  });
});
