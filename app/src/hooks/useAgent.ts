import { useCallback, useEffect, useReducer, useRef } from "react";
import { agentAnswer, agentApprove, agentSend, agentStop, sessionGet } from "../api/commands";
import {
  onAgentApproval, onAgentContext, onAgentDelta, onAgentDone, onAgentError, onAgentQuestion, onAgentStatus, onAgentSub, onAgentTodos, onAgentTool,
} from "../api/events";
import type { ApprovalDecision, AttachmentInput, CommandError, SessionView, ViewAttachment } from "../api/types";
import { toCommandError } from "../i18n/vi";
import { agentReducer, initialAgentState, isRunning, type AgentEventAction, type AgentState } from "../state/agent";

export interface SendOptions {
  /** null / absent = the default model of Settings. */
  model?: string | null;
  /** null / absent = every configured folder. */
  workspace?: string | null;
  effort?: string | null;
  /** Files sent with this message; `shown` is what the chat displays for them. */
  attachments?: AttachmentInput[];
  shown?: ViewAttachment[];
}

export interface UseAgent {
  state: AgentState;
  running: boolean;
  /** `targetSession`: undefined = the session shown now; null = a new session; string = that session. */
  send: (text: string, skill?: string | null, targetSession?: string | null, options?: SendOptions) => Promise<void>;
  stop: () => Promise<void>;
  approve: (callId: string, decision: ApprovalDecision) => Promise<void>;
  /** Resolves true when the backend accepted the answer, false when sending failed or the backend reported the question is no longer pending. */
  answer: (callId: string, text: string) => Promise<boolean>;
  newChat: () => void;
  /** Shows a saved session, read-only until something is sent. */
  loadSession: (id: string) => Promise<CommandError | null>;
  /**
   * Follows a run started elsewhere (e.g. a background task): shows the saved part of its session, then its live events.
   * `stop`, `approve` and `answer` then act on that run. Use it only while the run is alive; for a finished one use
   * `loadSession`. Events sent before this call are not replayed by the backend (an already open approval or question
   * included): pass them in `missed`, oldest first, if the caller recorded them.
   * Resolves to the error when the saved part could not be read; live events are followed anyway.
   */
  attach: (runId: string, sessionId: string, missed?: AgentEventAction[]) => Promise<CommandError | null>;
}

/** Wires the agent:* listeners to the reducer (runId filtering happens in the reducer) and exposes actions. */
export function useAgent(initialSessionId?: string | null): UseAgent {
  const [state, dispatch] = useReducer(agentReducer, initialAgentState);
  const stateRef = useRef(state);
  stateRef.current = state;
  /** Settles once all listeners are registered. */
  const listening = useRef<Promise<unknown>>(Promise.resolve());
  /** Counts changes of what is shown, so a slow `attach` never replaces a later choice. */
  const shown = useRef(0);
  /** Counts `attach` calls, so a slow `loadSession` never replaces a run attached later. */
  const attaches = useRef(0);

  useEffect(() => {
    const subs = [
      onAgentStatus((event) => dispatch({ type: "status", event })),
      onAgentDelta((event) => dispatch({ type: "delta", event })),
      onAgentTool((event) => dispatch({ type: "tool", event })),
      onAgentApproval((event) => dispatch({ type: "approval", event })),
      onAgentDone((event) => dispatch({ type: "done", event })),
      onAgentError((event) => dispatch({ type: "error", event })),
      onAgentContext((event) => dispatch({ type: "context", event })),
      onAgentTodos((event) => dispatch({ type: "todos", event })),
      onAgentQuestion((event) => dispatch({ type: "question", event })),
      onAgentSub((event) => dispatch({ type: "sub", event })),
    ];
    listening.current = Promise.allSettled(subs);
    return () => {
      for (const p of subs) {
        p.then((un) => un()).catch(() => undefined);
      }
    };
  }, []);

  const loadSession = useCallback(async (id: string): Promise<CommandError | null> => {
    shown.current += 1;
    const attachesBefore = attaches.current;
    try {
      const view = await sessionGet(id);
      if (attaches.current === attachesBefore) dispatch({ type: "loadHistory", view });
      return null;
    } catch (e) {
      return toCommandError(e);
    }
  }, []);

  const attach = useCallback(async (runId: string, sessionId: string, missed: AgentEventAction[] = []): Promise<CommandError | null> => {
    attaches.current += 1;
    const mine = ++shown.current;
    dispatch({ type: "attach", sessionId, missed });
    await listening.current; // listen first, read second: nothing falls in between
    let view: SessionView | null = null;
    let error: CommandError | null = null;
    try {
      view = await sessionGet(sessionId);
    } catch (e) {
      error = toCommandError(e);
    }
    if (shown.current !== mine) return null;
    dispatch({ type: "attached", runId, view });
    return error;
  }, []);

  useEffect(() => {
    if (initialSessionId) void loadSession(initialSessionId);
  }, [initialSessionId, loadSession]);

  const send = useCallback(async (text: string, skill?: string | null, targetSession?: string | null, options: SendOptions = {}) => {
    const trimmed = text.trim();
    if (!trimmed || isRunning(stateRef.current)) return;
    const sessionId = targetSession === undefined ? stateRef.current.sessionId : targetSession;
    dispatch({ type: "sending", text: trimmed, attachments: options.shown });
    try {
      const started = await agentSend({
        sessionId, text: trimmed, model: options.model ?? null,
        ...(skill ? { skill } : {}),
        ...(options.workspace ? { workspace: options.workspace } : {}),
        ...(options.effort ? { effort: options.effort } : {}),
        ...(options.attachments?.length ? { attachments: options.attachments } : {}),
      });
      dispatch({ type: "runStarted", runId: started.runId, sessionId: started.sessionId });
    } catch (e) {
      dispatch({ type: "sendFailed", error: toCommandError(e) });
    }
  }, []);

  const stop = useCallback(async () => {
    const runId = stateRef.current.runId;
    if (!runId) return;
    try {
      await agentStop(runId);
    } catch {
      /* the status/done events report the outcome */
    }
  }, []);

  const approve = useCallback(async (callId: string, decision: ApprovalDecision) => {
    const runId = stateRef.current.runId;
    if (!runId) return;
    dispatch({ type: "approvalSent", callId, decision });
    try {
      await agentApprove(runId, callId, decision);
    } catch {
      dispatch({ type: "approvalFailed", callId });
    }
  }, []);

  const answer = useCallback(async (callId: string, text: string) => {
    const runId = stateRef.current.runId;
    if (!runId) return false;
    dispatch({ type: "questionSending", callId });
    try {
      const accepted = await agentAnswer(runId, callId, text);
      if (accepted === false) {
        // The run or the question no longer exists: keep the card (a done/error event closes it) and the typed text.
        dispatch({ type: "questionFailed", callId });
        return false;
      }
      dispatch({ type: "questionAnswered", callId });
      return true;
    } catch {
      dispatch({ type: "questionFailed", callId });
      return false;
    }
  }, []);

  const newChat = useCallback(() => {
    shown.current += 1;
    dispatch({ type: "newChat" });
  }, []);

  return { state, running: isRunning(state), send, stop, approve, answer, newChat, loadSession, attach };
}
