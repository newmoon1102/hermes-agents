import { useCallback, useEffect, useReducer, useRef } from "react";
import { agentAnswer, agentApprove, agentSend, agentStop, sessionGet } from "../api/commands";
import {
  onAgentApproval, onAgentContext, onAgentDelta, onAgentDone, onAgentError, onAgentQuestion, onAgentStatus, onAgentSub, onAgentTodos, onAgentTool,
} from "../api/events";
import type { ApprovalDecision, CommandError } from "../api/types";
import { toCommandError } from "../i18n/vi";
import { agentReducer, initialAgentState, isRunning, type AgentState } from "../state/agent";

export interface SendOptions {
  /** null / absent = the default model of Settings. */
  model?: string | null;
  /** null / absent = every configured folder. */
  workspace?: string | null;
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
  loadSession: (id: string) => Promise<CommandError | null>;
}

/** Wires the agent:* listeners to the reducer (runId filtering happens in the reducer) and exposes actions. */
export function useAgent(initialSessionId?: string | null): UseAgent {
  const [state, dispatch] = useReducer(agentReducer, initialAgentState);
  const stateRef = useRef(state);
  stateRef.current = state;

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
    return () => {
      for (const p of subs) {
        p.then((un) => un()).catch(() => undefined);
      }
    };
  }, []);

  const loadSession = useCallback(async (id: string): Promise<CommandError | null> => {
    try {
      const view = await sessionGet(id);
      dispatch({ type: "loadHistory", view });
      return null;
    } catch (e) {
      return toCommandError(e);
    }
  }, []);

  useEffect(() => {
    if (initialSessionId) void loadSession(initialSessionId);
  }, [initialSessionId, loadSession]);

  const send = useCallback(async (text: string, skill?: string | null, targetSession?: string | null, options: SendOptions = {}) => {
    const trimmed = text.trim();
    if (!trimmed || isRunning(stateRef.current)) return;
    const sessionId = targetSession === undefined ? stateRef.current.sessionId : targetSession;
    dispatch({ type: "sending", text: trimmed });
    try {
      const started = await agentSend({
        sessionId, text: trimmed, model: options.model ?? null,
        ...(skill ? { skill } : {}),
        ...(options.workspace ? { workspace: options.workspace } : {}),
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

  const newChat = useCallback(() => dispatch({ type: "newChat" }), []);

  return { state, running: isRunning(state), send, stop, approve, answer, newChat, loadSession };
}
