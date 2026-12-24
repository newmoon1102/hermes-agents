// Pure reducer over the agent:* events (T1 contract section 4) building the chat transcript.
import type {
  AgentApprovalEvent, AgentDeltaEvent, AgentDoneEvent, AgentErrorEvent, AgentQuestionEvent, AgentStatusEvent, AgentToolEvent,
  ApprovalDecision, CommandError, ContextEvent, SubAgentEvent, SubAgentState, TodoItem, TodosEvent, RunState, SessionView, ToolPhase, ViewAttachment,
} from "../api/types";

export interface UserItem { kind: "user"; id: number; text: string; attachments?: ViewAttachment[] }
/** The agent's own compaction note, shown collapsed; never a user bubble. */
export interface SummaryItem { kind: "summary"; id: number; text: string }
export interface AssistantItem {
  kind: "assistant"; id: number; text: string; streaming: boolean;
  /** seq -> text chunks of a streaming bubble, joined in seq order. */
  parts: Array<[number, string]>;
}
export interface ToolItem {
  kind: "tool"; id: number; callId: string; name: string; input: unknown;
  phase: ToolPhase; output: string | null; isError: boolean;
  /** Sub agent name, or null for the main agent. */
  agent?: string | null;
}
export type ChatItem = UserItem | SummaryItem | AssistantItem | ToolItem;

export interface PendingApproval {
  callId: string; name: string; summary: string; detail: string | null; sessionAllowKey: string;
  /** Sub agent name, or null for the main agent. */
  agent?: string | null;
  /** Set once the user clicked; the card's buttons are then disabled. */
  decided: ApprovalDecision | null;
}

export interface PendingQuestion {
  callId: string; question: string; options: string[];
  /** True while the answer is being sent; the card is then disabled. */
  sending: boolean;
}

/** "stopped" is display-only: the run ended while the sub agent was still running. */
export type SubAgentDisplayState = SubAgentState | "stopped";
export interface SubAgentInfo { agentId: string; name: string; state: SubAgentDisplayState; rounds: number }

export interface ContextInfo { usedTokens: number; budgetTokens: number; state: ContextEvent["state"]; note: string | null }

export interface AgentState {
  context: ContextInfo | null;
  todos: TodoItem[];
  /** Sub agents of the current run, in start order. */
  subAgents: SubAgentInfo[];
  items: ChatItem[];
  approvals: Record<string, PendingApproval>;
  /** The ask_user question waiting for an answer, if any. */
  question: PendingQuestion | null;
  runId: string | null;
  /** True between `sending` and the first run id (events may arrive before agent_send resolves). */
  starting: boolean;
  sessionId: string | null;
  runState: RunState | "idle";
  seenSeq: Record<number, true>;
  stopReason: string | null;
  rounds: number | null;
  /** Raw token usage of the finished run (see state/usage.ts). */
  usage: unknown | null;
  error: CommandError | null;
  nextId: number;
  /** agent:* actions received while `starting`; replayed on runStarted if their runId matches. */
  buffered: AgentEventAction[];
}

export const initialAgentState: AgentState = {
  context: null, todos: [], subAgents: [], items: [], approvals: {}, question: null, runId: null, starting: false, sessionId: null, runState: "idle",
  seenSeq: {}, stopReason: null, rounds: null, usage: null, error: null, nextId: 1, buffered: [],
};

export type AgentAction =
  | { type: "sending"; text: string; attachments?: ViewAttachment[] }
  | { type: "runStarted"; runId: string; sessionId: string }
  | { type: "sendFailed"; error: CommandError }
  | { type: "status"; event: AgentStatusEvent }
  | { type: "delta"; event: AgentDeltaEvent }
  | { type: "tool"; event: AgentToolEvent }
  | { type: "approval"; event: AgentApprovalEvent }
  | { type: "done"; event: AgentDoneEvent }
  | { type: "error"; event: AgentErrorEvent }
  | { type: "context"; event: ContextEvent }
  | { type: "todos"; event: TodosEvent }
  | { type: "question"; event: AgentQuestionEvent }
  | { type: "sub"; event: SubAgentEvent }
  | { type: "questionSending"; callId: string }
  | { type: "questionAnswered"; callId: string }
  | { type: "questionFailed"; callId: string }
  | { type: "approvalSent"; callId: string; decision: ApprovalDecision }
  | { type: "approvalFailed"; callId: string }
  | { type: "loadHistory"; view: SessionView }
  /** Start following a run that already exists; its events are buffered until `attached`. */
  | { type: "attach"; sessionId: string; missed: AgentEventAction[] }
  /** The saved part of the run is known (null = it could not be read): show it, then replay the buffered events. */
  | { type: "attached"; runId: string; view: SessionView | null }
  | { type: "newChat" };

export type AgentEventAction = Extract<AgentAction, { type: "status" | "delta" | "tool" | "approval" | "done" | "error" | "context" | "todos" | "question" | "sub" }>;

export function isRunning(s: AgentState): boolean {
  return s.runState === "connecting" || s.runState === "streaming" || s.runState === "awaitingApproval" || s.runState === "awaitingInput";
}

/** Undecided or sent approvals whose tool call has no card in the transcript. */
export function orphanApprovals(s: Pick<AgentState, "items" | "approvals">): PendingApproval[] {
  const callIds = new Set(s.items.map((i) => (i.kind === "tool" ? i.callId : "")));
  return Object.values(s.approvals).filter((a) => !callIds.has(a.callId));
}

/** The card the user has to act on next: the first undecided approval in display order, else the open question. */
export function pendingCallId(s: Pick<AgentState, "items" | "approvals" | "question">): string | null {
  const shown = s.items.map((i) => (i.kind === "tool" ? s.approvals[i.callId] : undefined)).concat(orphanApprovals(s));
  return shown.find((a) => a && a.decided === null)?.callId ?? s.question?.callId ?? null;
}

const PHASE_RANK: Record<ToolPhase, number> = {
  requested: 0, awaitingApproval: 1, running: 2, done: 3, denied: 3, error: 3,
};

function joinParts(parts: Array<[number, string]>): string {
  return parts.map((p) => p[1]).join("");
}

/** Closes the streaming bubble (if any) so later deltas open a new one after a tool entry. */
function finalize(items: ChatItem[]): ChatItem[] {
  return items.map((it) => (it.kind === "assistant" && it.streaming ? { ...it, streaming: false } : it));
}

/** Only events of the run this chat started are accepted; the run id comes from the agentSend result. */
function accepts(s: AgentState, runId: string): boolean {
  return s.runId !== null && s.runId === runId;
}

function terminal(state: AgentState["runState"]): boolean {
  return state === "done" || state === "stopped" || state === "error";
}

/** A finished run can no longer be clearing or compacting: settle in-progress states to "ok" (usage kept). */
function settleContext(c: ContextInfo | null): ContextInfo | null {
  if (!c || (c.state !== "clearing" && c.state !== "compacting")) return c;
  return { ...c, state: "ok", note: null };
}

/** A finished run cannot have running sub agents: settle those still "started" as stopped. */
function settleSubs(list: SubAgentInfo[]): SubAgentInfo[] {
  return list.some((a) => a.state === "started") ? list.map((a) => (a.state === "started" ? { ...a, state: "stopped" as const } : a)) : list;
}

function dropResolvedApprovals(a: Record<string, PendingApproval>, keep: (id: string) => boolean) {
  const out: Record<string, PendingApproval> = {};
  for (const k of Object.keys(a)) if (keep(k)) out[k] = a[k];
  return out;
}

/** State showing a saved session, with no run. */
function fromView(view: SessionView): AgentState {
  let id = 1;
  const items: ChatItem[] = [];
  for (const m of view.items) {
    if (m.kind === "summary") {
      items.push({ kind: "summary", id: id++, text: m.text });
      continue;
    }
    if (m.role === "user") {
      items.push({ kind: "user", id: id++, text: m.text, ...(m.attachments?.length ? { attachments: m.attachments } : {}) });
      continue;
    }
    if (m.text) items.push({ kind: "assistant", id: id++, text: m.text, streaming: false, parts: [] });
    for (const tl of m.tools) {
      items.push({
        kind: "tool", id: id++, callId: tl.callId, name: tl.name, input: tl.input,
        phase: tl.isError ? "error" : "done", output: tl.output, isError: tl.isError,
      });
    }
  }
  return { ...initialAgentState, items, nextId: id, sessionId: view.id, todos: view.todos ?? [] };
}

/**
 * Removes buffered text and tool events that the saved items already cover, so nothing shows twice. Sessions are saved
 * after each complete round: a buffered event of a saved tool call means everything before it is saved too.
 */
function unsaved(events: AgentEventAction[], items: ChatItem[]): AgentEventAction[] {
  const savedCalls = new Set(items.map((i) => (i.kind === "tool" ? i.callId : "")));
  let from = 0;
  events.forEach((e, i) => {
    if (e.type === "tool" && savedCalls.has(e.event.callId)) from = i + 1;
  });
  const rest = events.filter((e, i) => i >= from || (e.type !== "delta" && e.type !== "tool" && e.type !== "approval" && e.type !== "question"));
  // The last reply has no tool call to match on: once the run is done, compare its text.
  const last = items[items.length - 1];
  if (last?.kind !== "assistant" || !rest.some((e) => e.type === "done")) return rest;
  const text = rest.flatMap((e) => (e.type === "delta" ? [e.event] : [])).sort((a, b) => a.seq - b.seq).map((d) => d.text).join("");
  return last.text.endsWith(text) ? rest.filter((e) => e.type !== "delta") : rest;
}

export function agentReducer(state: AgentState, action: AgentAction): AgentState {
  if (isEventAction(action) && state.runId === null) {
    // Before agentSend returns we cannot know which run is ours: buffer, never adopt.
    return state.starting ? { ...state, buffered: [...state.buffered, action] } : state;
  }
  return reduce(state, action);
}

function isEventAction(a: AgentAction): a is AgentEventAction {
  return a.type === "status" || a.type === "delta" || a.type === "tool"
    || a.type === "approval" || a.type === "done" || a.type === "error" || a.type === "context" || a.type === "todos" || a.type === "question" || a.type === "sub";
}

function reduce(state: AgentState, action: AgentAction): AgentState {
  switch (action.type) {
    case "sending": {
      const items = [...finalize(state.items), { kind: "user" as const, id: state.nextId, text: action.text, ...(action.attachments?.length ? { attachments: action.attachments } : {}) }];
      return {
        ...state, items, nextId: state.nextId + 1, runId: null, starting: true, runState: "connecting", buffered: [],
        seenSeq: {}, approvals: {}, question: null, error: null, stopReason: null, rounds: null, usage: null, context: null, subAgents: [],
      };
    }
    case "runStarted": {
      const buffered = state.buffered.filter((b) => b.event.runId === action.runId);
      const base: AgentState = { ...state, runId: action.runId, sessionId: action.sessionId, starting: false, buffered: [] };
      return buffered.reduce(reduce, base);
    }
    case "sendFailed":
      return { ...state, buffered: [], starting: false, runState: "error", error: action.error, items: finalize(state.items) };
    case "status": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      const s = state;
      if (terminal(s.runState)) return s;
      if (e.state === "stopped") {
        return { ...s, runState: "stopped", items: finalize(s.items), approvals: {}, question: null, context: settleContext(s.context), subAgents: settleSubs(s.subAgents) };
      }
      return { ...s, runState: e.state };
    }
    case "delta": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      const s = state;
      if (s.seenSeq[e.seq]) return s;
      const seenSeq = { ...s.seenSeq, [e.seq]: true as const };
      const last = s.items[s.items.length - 1];
      let items: ChatItem[];
      if (last && last.kind === "assistant" && last.streaming) {
        const parts = [...last.parts, [e.seq, e.text] as [number, string]].sort((a, b) => a[0] - b[0]);
        items = [...s.items.slice(0, -1), { ...last, parts, text: joinParts(parts) }];
      } else {
        const parts: Array<[number, string]> = [[e.seq, e.text]];
        items = [...s.items, { kind: "assistant", id: s.nextId, text: e.text, streaming: true, parts }];
        return { ...s, items, seenSeq, nextId: s.nextId + 1, runState: terminal(s.runState) ? s.runState : "streaming" };
      }
      return { ...s, items, seenSeq, runState: terminal(s.runState) ? s.runState : "streaming" };
    }
    case "tool": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      const s = state;
      const idx = s.items.findIndex((it) => it.kind === "tool" && it.callId === e.callId);
      let items: ChatItem[];
      let nextId = s.nextId;
      if (idx === -1) {
        items = [...finalize(s.items), {
          kind: "tool", id: nextId, callId: e.callId, name: e.name, input: e.input,
          phase: e.phase, output: e.output, isError: e.isError, agent: e.agent ?? null,
        }];
        nextId += 1;
      } else {
        const cur = s.items[idx] as ToolItem;
        const advance = PHASE_RANK[e.phase] >= PHASE_RANK[cur.phase];
        const next: ToolItem = {
          ...cur,
          phase: advance ? e.phase : cur.phase,
          input: e.input ?? cur.input,
          output: e.output ?? cur.output,
          isError: advance ? e.isError || cur.isError : cur.isError,
          agent: e.agent ?? cur.agent ?? null,
        };
        items = s.items.map((it, i) => (i === idx ? next : it));
      }
      const resolved = e.phase !== "requested" && e.phase !== "awaitingApproval";
      const approvals = resolved ? dropResolvedApprovals(s.approvals, (k) => k !== e.callId) : s.approvals;
      const question = resolved && s.question?.callId === e.callId ? null : s.question;
      return { ...s, items, nextId, approvals, question };
    }
    case "approval": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      const s = state;
      const tool = s.items.find((it) => it.kind === "tool" && it.callId === e.callId) as ToolItem | undefined;
      if (tool && PHASE_RANK[tool.phase] >= PHASE_RANK.running) return s;
      const prev = s.approvals[e.callId];
      return {
        ...s,
        runState: terminal(s.runState) ? s.runState : "awaitingApproval",
        approvals: {
          ...s.approvals,
          [e.callId]: {
            callId: e.callId, name: e.name, summary: e.summary, detail: e.detail,
            sessionAllowKey: e.sessionAllowKey, agent: e.agent ?? null, decided: prev?.decided ?? null,
          },
        },
      };
    }
    case "done": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      const s = state;
      return {
        ...s, runState: "done", sessionId: e.sessionId, items: finalize(s.items), approvals: {}, question: null,
        stopReason: e.stopReason, rounds: e.rounds, usage: e.usage ?? null, starting: false, context: settleContext(s.context), subAgents: settleSubs(s.subAgents),
      };
    }
    case "error": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      const s = state;
      return { ...s, runState: "error", error: e.error, items: finalize(s.items), approvals: {}, question: null, starting: false, context: settleContext(s.context), subAgents: settleSubs(s.subAgents) };
    }
    case "context": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      return {
        ...state,
        context: { usedTokens: e.usedTokens, budgetTokens: e.budgetTokens, state: e.state, note: e.note },
      };
    }
    case "todos": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      return { ...state, todos: e.items };
    }
    case "question": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      if (terminal(state.runState)) return state;
      const prev = state.question?.callId === e.callId ? state.question : null;
      return {
        ...state, runState: "awaitingInput",
        question: { callId: e.callId, question: e.question, options: e.options, sending: prev?.sending ?? false },
      };
    }
    case "sub": {
      const e = action.event;
      if (!accepts(state, e.runId)) return state;
      const idx = state.subAgents.findIndex((a) => a.agentId === e.agentId);
      const late = terminal(state.runState) && e.state === "started";
      const info: SubAgentInfo = { agentId: e.agentId, name: e.name, state: late ? "stopped" : e.state, rounds: e.rounds };
      if (idx === -1) return { ...state, subAgents: [...state.subAgents, info] };
      // A late "started" never undoes a finished sub agent.
      if (e.state === "started" && state.subAgents[idx].state !== "started") return state;
      if (late) return state;
      return { ...state, subAgents: state.subAgents.map((a, i) => (i === idx ? info : a)) };
    }
    case "questionSending": {
      if (state.question?.callId !== action.callId) return state;
      return { ...state, question: { ...state.question, sending: true } };
    }
    case "questionFailed": {
      if (state.question?.callId !== action.callId) return state;
      return { ...state, question: { ...state.question, sending: false } };
    }
    case "questionAnswered": {
      if (state.question?.callId !== action.callId) return state;
      return { ...state, question: null };
    }
    case "approvalSent": {
      const cur = state.approvals[action.callId];
      if (!cur) return state;
      return { ...state, approvals: { ...state.approvals, [action.callId]: { ...cur, decided: action.decision } } };
    }
    case "approvalFailed": {
      const cur = state.approvals[action.callId];
      if (!cur) return state;
      return { ...state, approvals: { ...state.approvals, [action.callId]: { ...cur, decided: null } } };
    }
    case "loadHistory": {
      return fromView(action.view);
    }
    case "attach":
      return { ...initialAgentState, sessionId: action.sessionId, starting: true, runState: "connecting", buffered: action.missed };
    case "attached": {
      if (!state.starting) return state;
      const saved = action.view ? fromView(action.view) : initialAgentState;
      const base: AgentState = { ...saved, sessionId: state.sessionId, runId: action.runId, runState: "streaming" };
      return unsaved(state.buffered.filter((b) => b.event.runId === action.runId), saved.items).reduce(reduce, base);
    }
    case "newChat":
      return { ...initialAgentState };
  }
}
