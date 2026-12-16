// Typed event helpers for the 5 Tauri events (T2 section 3.2). Each returns an unlisten function.
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ChatDeltaEvent, ChatToolEvent, ChatDoneEvent, ChatErrorEvent, RunStatusEvent,
  TaskEventPayload, TaskEndPayload,
} from "./types";

export const EVENT_NAMES = {
  chatDelta: "chat:delta",
  chatTool: "chat:tool",
  chatDone: "chat:done",
  chatError: "chat:error",
  runStatus: "run:status",
} as const;

export const onChatDelta = (cb: (e: ChatDeltaEvent) => void): Promise<UnlistenFn> =>
  listen<ChatDeltaEvent>(EVENT_NAMES.chatDelta, (ev) => cb(ev.payload));
export const onChatTool = (cb: (e: ChatToolEvent) => void): Promise<UnlistenFn> =>
  listen<ChatToolEvent>(EVENT_NAMES.chatTool, (ev) => cb(ev.payload));
export const onChatDone = (cb: (e: ChatDoneEvent) => void): Promise<UnlistenFn> =>
  listen<ChatDoneEvent>(EVENT_NAMES.chatDone, (ev) => cb(ev.payload));
export const onChatError = (cb: (e: ChatErrorEvent) => void): Promise<UnlistenFn> =>
  listen<ChatErrorEvent>(EVENT_NAMES.chatError, (ev) => cb(ev.payload));
export const onRunStatus = (cb: (e: RunStatusEvent) => void): Promise<UnlistenFn> =>
  listen<RunStatusEvent>(EVENT_NAMES.runStatus, (ev) => cb(ev.payload));

export const onTaskEvent = (cb: (e: TaskEventPayload) => void): Promise<UnlistenFn> =>
  listen<TaskEventPayload>("task:event", (ev) => cb(ev.payload));
export const onTaskEnd = (cb: (e: TaskEndPayload) => void): Promise<UnlistenFn> =>
  listen<TaskEndPayload>("task:end", (ev) => cb(ev.payload));
