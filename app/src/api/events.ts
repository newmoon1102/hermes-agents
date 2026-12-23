// Typed event helpers for the agent:* and task:update Tauri events. Each returns an unlisten function.
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AgentApprovalEvent, AgentDeltaEvent, AgentDoneEvent, AgentErrorEvent, AgentQuestionEvent, AgentStatusEvent, AgentToolEvent,
  ContextEvent, SubAgentEvent, TaskUpdateEvent, TodosEvent,
} from "./types";

export const EVENT_NAMES = {
  status: "agent:status",
  delta: "agent:delta",
  tool: "agent:tool",
  approval: "agent:approval",
  done: "agent:done",
  error: "agent:error",
  context: "agent:context",
  todos: "agent:todos",
  question: "agent:question",
  sub: "agent:sub",
  taskUpdate: "task:update",
} as const;

export const onAgentStatus = (cb: (e: AgentStatusEvent) => void): Promise<UnlistenFn> =>
  listen<AgentStatusEvent>(EVENT_NAMES.status, (ev) => cb(ev.payload));
export const onAgentDelta = (cb: (e: AgentDeltaEvent) => void): Promise<UnlistenFn> =>
  listen<AgentDeltaEvent>(EVENT_NAMES.delta, (ev) => cb(ev.payload));
export const onAgentTool = (cb: (e: AgentToolEvent) => void): Promise<UnlistenFn> =>
  listen<AgentToolEvent>(EVENT_NAMES.tool, (ev) => cb(ev.payload));
export const onAgentApproval = (cb: (e: AgentApprovalEvent) => void): Promise<UnlistenFn> =>
  listen<AgentApprovalEvent>(EVENT_NAMES.approval, (ev) => cb(ev.payload));
export const onAgentDone = (cb: (e: AgentDoneEvent) => void): Promise<UnlistenFn> =>
  listen<AgentDoneEvent>(EVENT_NAMES.done, (ev) => cb(ev.payload));
export const onAgentError = (cb: (e: AgentErrorEvent) => void): Promise<UnlistenFn> =>
  listen<AgentErrorEvent>(EVENT_NAMES.error, (ev) => cb(ev.payload));
export const onAgentContext = (cb: (e: ContextEvent) => void): Promise<UnlistenFn> =>
  listen<ContextEvent>(EVENT_NAMES.context, (ev) => cb(ev.payload));
export const onAgentTodos = (cb: (e: TodosEvent) => void): Promise<UnlistenFn> =>
  listen<TodosEvent>(EVENT_NAMES.todos, (ev) => cb(ev.payload));
export const onAgentQuestion = (cb: (e: AgentQuestionEvent) => void): Promise<UnlistenFn> =>
  listen<AgentQuestionEvent>(EVENT_NAMES.question, (ev) => cb(ev.payload));
export const onAgentSub = (cb: (e: SubAgentEvent) => void): Promise<UnlistenFn> =>
  listen<SubAgentEvent>(EVENT_NAMES.sub, (ev) => cb(ev.payload));
export const onTaskUpdate = (cb: (e: TaskUpdateEvent) => void): Promise<UnlistenFn> =>
  listen<TaskUpdateEvent>(EVENT_NAMES.taskUpdate, (ev) => cb(ev.payload));
