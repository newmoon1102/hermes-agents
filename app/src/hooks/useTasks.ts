import { useCallback, useEffect, useRef, useState } from "react";
import { taskGet, taskList, taskNotifyCheck } from "../api/commands";
import { onTaskUpdate } from "../api/events";
import type { TaskRecord, TaskUpdateEvent } from "../api/types";
import { toCommandError } from "../i18n/vi";
import { patchTask, putTask } from "../state/tasks";
import type { LoadState } from "./useLoad";

export interface TasksStore {
  load: LoadState<TaskRecord[]> & { reload: () => void };
  /** Runs a command that returns the changed record, and shows that record in the list. */
  run: (command: () => Promise<TaskRecord>) => Promise<TaskRecord>;
}

/** True when the user wants notifications (`wanted`) but the operating system is known to refuse them. */
export function useNotifyDenied(wanted: boolean): boolean {
  const [denied, setDenied] = useState(false);
  useEffect(() => {
    if (!wanted) return;
    let current = true;
    taskNotifyCheck().then(
      (r) => { if (current) setDenied(r?.permission === "denied"); },
      () => undefined, // unknown: nothing to explain
    );
    return () => { current = false; };
  }, [wanted]);
  return wanted && denied;
}

/**
 * The tasks that are not archived, kept current by `task:update`. Mounted once, in App: the badge needs it on
 * every screen. Events carry only status and counters, so a change of status reads the full record again.
 */
export function useTasks(): TasksStore {
  const [state, setState] = useState<LoadState<TaskRecord[]>>({ status: "loading", data: null, error: null });
  const list = useRef<TaskRecord[] | null>(null);
  const alive = useRef(false);
  // Replies and events arrive in any order: an event newer than the request behind a reply is applied on top of it.
  const clock = useRef(0);
  const events = useRef(new Map<string, { at: number; ev: TaskUpdateEvent }>());
  const versions = useRef(new Map<string, number>()); // per task: a reply to an outdated task_get is dropped
  const puts = useRef(0);
  const loads = useRef(0);

  const show = useCallback((data: TaskRecord[]) => {
    list.current = data;
    setState({ status: "ready", data, error: null });
  }, []);

  const bump = (id: string) => {
    const v = (versions.current.get(id) ?? 0) + 1;
    versions.current.set(id, v);
    return v;
  };

  const reload = useCallback(() => {
    const mine = ++loads.current;
    const since = clock.current;
    const putsBefore = puts.current;
    if (list.current === null) setState({ status: "loading", data: null, error: null });
    taskList().then(
      (data) => {
        if (!alive.current || mine !== loads.current) return;
        show(data ?? []);
        if (puts.current !== putsBefore) reload(); // a record changed meanwhile: this list may predate it
        else for (const { at, ev } of [...events.current.values()]) if (at > since) onEvent(ev);
      },
      (e: unknown) => {
        if (alive.current && mine === loads.current) setState({ status: "error", data: list.current, error: toCommandError(e) });
      },
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const put = useCallback((task: TaskRecord, since: number) => {
    puts.current++;
    const newer = events.current.get(task.id);
    const current = newer && newer.at > since ? patchTask(task, newer.ev) : task;
    if (list.current) show(putTask(list.current, current));
    else reload();
  }, [reload, show]);

  const refresh = useCallback((id: string) => {
    const version = bump(id);
    const since = clock.current;
    taskGet(id).then(
      (task) => {
        if (task && alive.current && versions.current.get(id) === version) put(task, since);
      },
      () => undefined, // the next event or reload tries again
    );
  }, [put]);

  const onEvent = useCallback((ev: TaskUpdateEvent) => {
    if (!list.current) return; // applied when the list arrives
    const task = list.current.find((x) => x.id === ev.id);
    if (task) show(list.current.map((x) => (x === task ? patchTask(x, ev) : x)));
    if (!task || task.status !== ev.status || (ev.waiting && ev.waiting.callId !== task.waiting?.callId)) refresh(ev.id);
  }, [refresh, show]);

  useEffect(() => {
    alive.current = true;
    let current = true;
    const listening = onTaskUpdate((ev) => {
      if (!current) return;
      events.current.set(ev.id, { at: ++clock.current, ev });
      onEvent(ev);
    });
    // Listen first, so that no change falls between the list and the first event.
    listening.catch(() => undefined).then(() => { if (current) reload(); });
    return () => {
      current = false;
      alive.current = false;
      listening.then((off) => off()).catch(() => undefined);
    };
  }, [onEvent, reload]);

  const run = useCallback(async (command: () => Promise<TaskRecord>) => {
    const since = clock.current;
    const task = await command();
    if (alive.current) {
      bump(task.id);
      put(task, since);
    }
    return task;
  }, [put]);

  return { load: { ...state, reload }, run };
}
