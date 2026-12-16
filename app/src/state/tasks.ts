import type { CommandError } from "../api/types";

export type TaskPhase =
  | "starting" | "queued" | "running" | "waiting_for_approval" | "stopping"
  | "completed" | "failed" | "cancelled" | "interrupted";

export const TERMINAL: TaskPhase[] = ["completed", "failed", "cancelled", "interrupted"];
export const isTerminal = (p: TaskPhase) => TERMINAL.includes(p);

export interface TaskStep {
  id: string;
  kind: "tool" | "note";
  tool: string;
  preview: string;
  status: "running" | "done" | "error";
  duration: number | null;
}
export interface TaskApproval {
  requestId: string | null;
  command: string;
  description: string;
  choices: string[];
}
export interface TaskItem {
  runId: string;
  input: string;
  phase: TaskPhase;
  /** Text streamed as message.delta, shown while the run is going. */
  output: string;
  /** Final answer from run.completed (or the status record). */
  finalOutput: string | null;
  steps: TaskStep[];
  approval: TaskApproval | null;
  error: string | null;
  /** The event stream closed abnormally while the run was not finished. */
  streamError: CommandError | null;
  lastSeq: number;
  nextStep: number;
}
export interface TasksState { tasks: TaskItem[]; }

export type TasksAction =
  | { type: "added"; runId: string; input: string; status: string }
  | { type: "event"; runId: string; seq: number | null; event: string; data: Record<string, unknown> }
  | { type: "end"; runId: string; error: CommandError | null }
  | { type: "status"; runId: string; record: Record<string, unknown> }
  | { type: "approvalSent"; runId: string }
  | { type: "stopRequested"; runId: string }
  | { type: "clear" };

export const initialTasks: TasksState = { tasks: [] };

const PHASES: TaskPhase[] = ["queued", "running", "waiting_for_approval", "stopping", "completed", "failed", "cancelled", "interrupted"];
const asPhase = (s: unknown): TaskPhase | null => (typeof s === "string" && (PHASES as string[]).includes(s) ? (s as TaskPhase) : null);
const str = (v: unknown): string => (typeof v === "string" ? v : "");

function update(state: TasksState, runId: string, fn: (t: TaskItem) => TaskItem): TasksState {
  let hit = false;
  const tasks = state.tasks.map((t) => {
    if (t.runId !== runId) return t;
    hit = true;
    return fn(t);
  });
  return hit ? { tasks } : state;
}

/** A terminal phase never goes back to a live one (late or replayed events are ignored). */
function move(t: TaskItem, phase: TaskPhase): TaskItem {
  return isTerminal(t.phase) && !isTerminal(phase) ? t : { ...t, phase };
}

function applyEvent(t: TaskItem, event: string, d: Record<string, unknown>): TaskItem {
  switch (event) {
    case "run.queued":
      return move(t, "queued");
    case "run.started":
      return move(t, "running");
    case "run.stopping":
      return move(t, "stopping");
    case "message.delta":
      return { ...t, output: t.output + str(d.delta) };
    case "message.interim": {
      const text = str(d.text).trim();
      if (!text) return t;
      const step: TaskStep = { id: `n${t.nextStep}`, kind: "note", tool: "", preview: text, status: "done", duration: null };
      return { ...t, steps: [...t.steps, step], nextStep: t.nextStep + 1 };
    }
    case "tool.started": {
      const id = str(d.tool_call_id) || `s${t.nextStep}`;
      const step: TaskStep = { id, kind: "tool", tool: str(d.tool), preview: str(d.preview), status: "running", duration: null };
      return move({ ...t, steps: [...t.steps, step], nextStep: t.nextStep + 1 }, "running");
    }
    case "tool.completed": {
      const callId = str(d.tool_call_id);
      const tool = str(d.tool);
      let idx = callId ? t.steps.findIndex((s) => s.id === callId) : -1;
      if (idx < 0) idx = t.steps.map((s) => s.status === "running" && s.tool === tool).lastIndexOf(true);
      if (idx < 0) return t;
      const steps = t.steps.slice();
      const prev = steps[idx];
      steps[idx] = {
        ...prev,
        status: d.error === true ? "error" : "done",
        duration: typeof d.duration === "number" ? d.duration : null,
        preview: str(d.preview) || prev.preview,
      };
      return { ...t, steps };
    }
    case "approval.request":
      return move({ ...t, approval: parseApproval(d) }, "waiting_for_approval");
    case "approval.responded":
      return move({ ...t, approval: null }, "running");
    case "run.completed":
      return { ...t, phase: "completed", approval: null, finalOutput: str(d.output) || t.output || null, steps: closeSteps(t.steps) };
    case "run.failed":
      return { ...t, phase: "failed", approval: null, error: str(d.error) || "failed", steps: closeSteps(t.steps) };
    case "run.cancelled":
      return { ...t, phase: "cancelled", approval: null, steps: closeSteps(t.steps) };
    case "run.interrupted":
      return { ...t, phase: "interrupted", approval: null, error: str(d.error) || null, steps: closeSteps(t.steps) };
    default:
      return t; // reasoning.available, subagent.*, replay.truncated: not shown
  }
}

/** `approval.request` event (or the `approval` field of a status record) -> prompt data. */
function parseApproval(d: unknown): TaskApproval | null {
  if (!d || typeof d !== "object") return null;
  const o = d as Record<string, unknown>;
  const choices = Array.isArray(o.choices) ? o.choices.filter((c): c is string => typeof c === "string") : ["once", "deny"];
  return { requestId: str(o.request_id) || null, command: str(o.command), description: str(o.description), choices };
}

const closeSteps = (steps: TaskStep[]): TaskStep[] =>
  steps.map((s) => (s.status === "running" ? { ...s, status: "done" } : s));

export function tasksReducer(state: TasksState, a: TasksAction): TasksState {
  switch (a.type) {
    case "added": {
      if (state.tasks.some((t) => t.runId === a.runId)) return state;
      const t: TaskItem = {
        runId: a.runId, input: a.input, phase: asPhase(a.status) ?? "queued", output: "", finalOutput: null,
        steps: [], approval: null, error: null, streamError: null, lastSeq: -1, nextStep: 0,
      };
      return { tasks: [t, ...state.tasks] };
    }
    case "event":
      return update(state, a.runId, (t) => {
        if (a.seq !== null && a.seq <= t.lastSeq) return t; // replayed after a reconnect
        const next = applyEvent(t, a.event, a.data);
        return a.seq !== null ? { ...next, lastSeq: a.seq } : next;
      });
    case "end":
      return update(state, a.runId, (t) => (a.error && !isTerminal(t.phase) ? { ...t, streamError: a.error } : t));
    case "status":
      return update(state, a.runId, (t) => {
        const phase = asPhase(a.record.status);
        if (!phase) return t;
        const out = str(a.record.output);
        const next = { ...t, streamError: isTerminal(phase) ? null : t.streamError };
        const moved = move(next, phase);
        return {
          ...moved,
          finalOutput: isTerminal(phase) && out ? out : moved.finalOutput,
          error: phase === "failed" ? str(a.record.error) || moved.error : moved.error,
          steps: isTerminal(phase) ? closeSteps(moved.steps) : moved.steps,
          approval: phase === "waiting_for_approval" ? parseApproval(a.record.approval) ?? moved.approval : null,
        };
      });
    case "approvalSent":
      return update(state, a.runId, (t) => ({ ...t, approval: null }));
    case "stopRequested":
      return update(state, a.runId, (t) => move(t, "stopping"));
    case "clear":
      return { tasks: state.tasks.filter((t) => !isTerminal(t.phase) && t.phase !== "starting") };
  }
}
