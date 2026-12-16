import type { ChatMessage, CommandError, RunState } from "../api/types";

export type ChatPhase = "idle" | "connecting" | "streaming" | "stopped" | "error";

export interface UiMessage {
  id: string;
  role: ChatMessage["role"];
  content: string;
}

export interface ChatState {
  messages: UiMessage[];
  phase: ChatPhase;
  streamId: string | null;
  /** Deltas of the in-flight assistant message, kept ordered by seq. */
  parts: { seq: number; text: string }[];
  tools: string[];
  error: CommandError | null;
  sessionId: string | null;
  nextId: number;
}

export type ChatAction =
  | { type: "userSend"; text: string }
  | { type: "started"; streamId: string }
  | { type: "delta"; streamId: string; seq: number; text: string }
  | { type: "tool"; streamId: string; text: string }
  | { type: "done"; streamId: string; sessionId: string | null }
  | { type: "error"; streamId: string | null; error: CommandError }
  | { type: "runStatus"; streamId: string; state: RunState }
  | { type: "stop" }
  | { type: "setSession"; sessionId: string | null }
  | { type: "retry" }
  | { type: "loadHistory"; messages: ChatMessage[] }
  | { type: "reset" };

export const initialChat: ChatState = {
  messages: [],
  phase: "idle",
  streamId: null,
  parts: [],
  tools: [],
  error: null,
  sessionId: null,
  nextId: 1,
};

export const isBusy = (s: ChatState) => s.phase === "connecting" || s.phase === "streaming";

/** Events are accepted for the active stream; before chat_send returns, the first stream id is adopted. */
function accepts(state: ChatState, streamId: string | null): boolean {
  if (!isBusy(state)) return false;
  if (state.streamId === null) return true;
  return streamId === null || streamId === state.streamId;
}

function insertPart(parts: ChatState["parts"], seq: number, text: string) {
  if (parts.some((p) => p.seq === seq)) return parts;
  return [...parts, { seq, text }].sort((a, b) => a.seq - b.seq);
}

/** Flushes the in-flight assistant text into the message list. */
function commitParts(state: ChatState): ChatState {
  const text = state.parts.map((p) => p.text).join("");
  if (!text) return { ...state, parts: [] };
  return {
    ...state,
    parts: [],
    messages: [...state.messages, { id: `m${state.nextId}`, role: "assistant", content: text }],
    nextId: state.nextId + 1,
  };
}

export function streamingText(state: ChatState): string {
  return state.parts.map((p) => p.text).join("");
}

export function toRequestMessages(messages: UiMessage[], full: boolean): ChatMessage[] {
  // Tool-role messages lack tool_call_id and empty assistant stubs carry only
  // tool calls; both make OpenAI-compatible endpoints answer HTTP 400.
  const list = messages
    .filter((m) => m.role !== "tool" && !(m.role === "assistant" && m.content.trim() === ""))
    .map((m) => ({ role: m.role, content: m.content }));
  return full ? list : list.slice(-1);
}

export function chatReducer(state: ChatState, action: ChatAction): ChatState {
  switch (action.type) {
    case "userSend":
      if (isBusy(state)) return state;
      return {
        ...state,
        phase: "connecting",
        streamId: null,
        parts: [],
        tools: [],
        error: null,
        messages: [...state.messages, { id: `m${state.nextId}`, role: "user", content: action.text }],
        nextId: state.nextId + 1,
      };
    case "started":
      if (state.phase !== "connecting" && state.phase !== "streaming") return state;
      return { ...state, streamId: state.streamId ?? action.streamId };
    case "delta":
      if (!accepts(state, action.streamId)) return state;
      return {
        ...state,
        phase: "streaming",
        streamId: state.streamId ?? action.streamId,
        parts: insertPart(state.parts, action.seq, action.text),
      };
    case "tool":
      if (!accepts(state, action.streamId)) return state;
      return { ...state, streamId: state.streamId ?? action.streamId, tools: [...state.tools, action.text] };
    case "done":
      if (!accepts(state, action.streamId)) return state;
      return {
        ...commitParts(state),
        phase: "idle",
        streamId: null,
        sessionId: action.sessionId ?? state.sessionId,
      };
    case "error":
      if (state.phase === "idle" || state.phase === "stopped") return state;
      if (state.streamId !== null && action.streamId !== null && action.streamId !== state.streamId) return state;
      return { ...commitParts(state), phase: "error", streamId: null, error: action.error };
    case "runStatus":
      if (!accepts(state, action.streamId)) return state;
      if (action.state === "streaming") return { ...state, phase: "streaming", streamId: state.streamId ?? action.streamId };
      return { ...state, streamId: state.streamId ?? action.streamId };
    case "stop":
      if (!isBusy(state)) return state;
      return { ...commitParts(state), phase: "stopped", streamId: null };
    case "setSession":
      return { ...initialChat, sessionId: action.sessionId };
    case "retry": {
      const last = state.messages[state.messages.length - 1];
      if (state.phase !== "error" || !last || last.role !== "user") return state;
      return { ...state, phase: "connecting", streamId: null, parts: [], tools: [], error: null };
    }
    case "loadHistory":
      return {
        ...state,
        messages: action.messages.map((m, i) => ({ id: `h${i}`, role: m.role, content: m.content })),
        nextId: action.messages.length + 1,
      };
    case "reset":
      return initialChat;
  }
}
