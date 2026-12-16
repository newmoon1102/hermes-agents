import { useCallback, useEffect, useReducer, useRef } from "react";
import { taskApprove, taskStart, taskStatus, taskStop } from "../api/commands";
import { onTaskEnd, onTaskEvent } from "../api/events";
import type { ApprovalChoice, TaskStarted } from "../api/types";
import { initialTasks, tasksReducer, type TasksAction } from "../state/tasks";

/**
 * Task list + Hermes run event subscription. Lives in App so runs keep updating while another
 * screen is open. Events can arrive before `taskStart` resolves, so unknown run ids are buffered
 * and replayed once the run is registered.
 */
export function useTasks() {
  const [state, dispatch] = useReducer(tasksReducer, initialTasks);
  const known = useRef(new Set<string>());
  const pending = useRef(new Map<string, TasksAction[]>());

  useEffect(() => {
    const route = (runId: string, a: TasksAction) => {
      if (known.current.has(runId)) {
        dispatch(a);
        return;
      }
      const list = pending.current.get(runId) ?? [];
      list.push(a);
      pending.current.set(runId, list);
    };
    const unlisten = [
      onTaskEvent((e) => route(e.runId, { type: "event", runId: e.runId, seq: e.seq, event: e.event, data: e.data })),
      onTaskEnd((e) => route(e.runId, { type: "end", runId: e.runId, error: e.error })),
    ];
    return () => {
      unlisten.forEach((p) => void p.then((fn) => fn()).catch(() => undefined));
    };
  }, []);

  const refresh = useCallback(async (runId: string) => {
    const record = await taskStatus(runId);
    dispatch({ type: "status", runId, record });
  }, []);

  const start = useCallback(async (input: string, model: string | null): Promise<TaskStarted> => {
    const r = await taskStart(input, model);
    known.current.add(r.runId);
    dispatch({ type: "added", runId: r.runId, input: input.trim(), status: r.status });
    for (const a of pending.current.get(r.runId) ?? []) dispatch(a);
    pending.current.delete(r.runId);
    return r;
  }, []);

  const stop = useCallback(async (runId: string) => {
    dispatch({ type: "stopRequested", runId });
    try {
      await taskStop(runId);
    } catch (e) {
      await refresh(runId).catch(() => undefined);
      throw e;
    }
  }, [refresh]);

  const approve = useCallback(async (runId: string, choice: ApprovalChoice, requestId: string | null) => {
    dispatch({ type: "approvalSent", runId });
    try {
      await taskApprove(runId, choice, requestId);
    } catch (e) {
      await refresh(runId).catch(() => undefined); // restores the pending approval if it is still waiting
      throw e;
    }
  }, [refresh]);

  const clear = useCallback(() => dispatch({ type: "clear" }), []);

  return { state, start, stop, approve, refresh, clear };
}
