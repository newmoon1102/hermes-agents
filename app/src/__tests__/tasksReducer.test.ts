import { describe, expect, it } from "vitest";
import { initialTasks, tasksReducer, type TasksAction, type TasksState } from "../state/tasks";

const ev = (event: string, data: Record<string, unknown> = {}, seq: number | null = null): TasksAction => ({
  type: "event", runId: "r1", seq, event, data,
});
const run = (...as: TasksAction[]): TasksState => as.reduce(tasksReducer, tasksReducer(initialTasks, { type: "added", runId: "r1", input: "làm X", status: "started" }));
const task = (s: TasksState) => s.tasks[0];

describe("tasksReducer", () => {
  it("adds a task (newest first) with a sane phase for the 'started' admission status", () => {
    const s = tasksReducer(tasksReducer(initialTasks, { type: "added", runId: "a", input: "1", status: "started" }), { type: "added", runId: "b", input: "2", status: "queued" });
    expect(s.tasks.map((t) => t.runId)).toEqual(["b", "a"]);
    expect(s.tasks[1].phase).toBe("queued");
    expect(tasksReducer(s, { type: "added", runId: "a", input: "dup", status: "queued" })).toBe(s);
  });

  it("follows tool steps and the final output", () => {
    const s = run(
      ev("run.started", {}, 0),
      ev("tool.started", { tool: "terminal", preview: "ls", tool_call_id: "c1" }, 1),
      ev("message.delta", { delta: "Xin " }, 2),
      ev("message.delta", { delta: "chào" }, 3),
      ev("tool.completed", { tool: "terminal", duration: 0.25, error: false, preview: "ok", tool_call_id: "c1" }, 4),
      ev("run.completed", { output: "Xin chào", completed: true }, 5),
    );
    expect(task(s).phase).toBe("completed");
    expect(task(s).output).toBe("Xin chào");
    expect(task(s).finalOutput).toBe("Xin chào");
    expect(task(s).steps).toEqual([{ id: "c1", kind: "tool", tool: "terminal", preview: "ok", status: "done", duration: 0.25 }]);
  });

  it("matches tool.completed without a call id to the latest running step of that tool", () => {
    const s = run(
      ev("tool.started", { tool: "web", preview: "a" }),
      ev("tool.started", { tool: "web", preview: "b" }),
      ev("tool.completed", { tool: "web", error: true, duration: 1 }),
    );
    expect(task(s).steps.map((x) => x.status)).toEqual(["running", "error"]);
  });

  it("approval request waits, response resumes", () => {
    const waiting = run(ev("approval.request", { command: "rm x", description: "xóa", choices: ["once", "deny"], request_id: "q1" }));
    expect(task(waiting).phase).toBe("waiting_for_approval");
    expect(task(waiting).approval).toEqual({ requestId: "q1", command: "rm x", description: "xóa", choices: ["once", "deny"] });
    const resumed = tasksReducer(waiting, ev("approval.responded", { choice: "once" }));
    expect(task(resumed).phase).toBe("running");
    expect(task(resumed).approval).toBeNull();
  });

  it("ignores replayed events (seq <= last) after a reconnect", () => {
    const s = run(ev("message.delta", { delta: "a" }, 3), ev("message.delta", { delta: "a" }, 3), ev("message.delta", { delta: "b" }, 4));
    expect(task(s).output).toBe("ab");
  });

  it("a terminal phase is never reverted by a late live event", () => {
    const s = run(ev("run.failed", { error: "boom" }), ev("run.started"), ev("tool.started", { tool: "x" }));
    expect(task(s).phase).toBe("failed");
    expect(task(s).error).toBe("boom");
  });

  it("failed/cancelled/interrupted close running steps and clear the approval", () => {
    const s = run(ev("tool.started", { tool: "x" }), ev("approval.request", { command: "c" }), ev("run.cancelled"));
    expect(task(s).phase).toBe("cancelled");
    expect(task(s).steps[0].status).toBe("done");
    expect(task(s).approval).toBeNull();
  });

  it("stream end with an error is recorded only while the run is not finished", () => {
    const err = { code: "E_TIMEOUT", message: "m", detail: null } as const;
    const live = run(ev("run.started"), { type: "end", runId: "r1", error: err });
    expect(task(live).streamError).toEqual(err);
    const finished = run(ev("run.completed", { output: "x" }), { type: "end", runId: "r1", error: err });
    expect(task(finished).streamError).toBeNull();
  });

  it("a status record resolves a lost stream and restores a pending approval", () => {
    const lost = run(ev("run.started"), { type: "end", runId: "r1", error: { code: "E_PROTOCOL", message: "m", detail: null } });
    const done = tasksReducer(lost, { type: "status", runId: "r1", record: { status: "completed", output: "kết quả" } });
    expect(task(done).phase).toBe("completed");
    expect(task(done).finalOutput).toBe("kết quả");
    expect(task(done).streamError).toBeNull();
    const sent = run(ev("approval.request", { command: "c1" }), { type: "approvalSent", runId: "r1" });
    expect(task(sent).approval).toBeNull();
    const back = tasksReducer(sent, { type: "status", runId: "r1", record: { status: "waiting_for_approval", approval: { command: "c1", choices: ["once", "deny"], request_id: "q" } } });
    expect(task(back).approval?.requestId).toBe("q");
  });

  it("stopRequested moves a live task to stopping; clear drops only finished ones", () => {
    const s = run(ev("run.started"));
    expect(task(tasksReducer(s, { type: "stopRequested", runId: "r1" })).phase).toBe("stopping");
    const mixed = tasksReducer(tasksReducer(run(ev("run.completed", { output: "x" })), { type: "added", runId: "r2", input: "2", status: "queued" }), { type: "clear" });
    expect(mixed.tasks.map((t) => t.runId)).toEqual(["r2"]);
  });
});
