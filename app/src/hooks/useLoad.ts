import { useCallback, useEffect, useRef, useState } from "react";
import type { CommandError } from "../api/types";
import { toCommandError } from "../i18n/vi";

export type LoadState<T> =
  | { status: "loading"; data: T | null; error: null }
  | { status: "ready"; data: T; error: null }
  | { status: "error"; data: T | null; error: CommandError };

/** Runs an async loader on mount and whenever `deps` change; keeps the last good data on error. */
export function useLoad<T>(fn: () => Promise<T>, deps: unknown[]): LoadState<T> & { reload: () => void } {
  const [state, setState] = useState<LoadState<T>>({ status: "loading", data: null, error: null });
  const seq = useRef(0);
  const fnRef = useRef(fn);
  fnRef.current = fn;

  const run = useCallback(() => {
    const mine = ++seq.current;
    setState((s) => ({ status: "loading", data: s.data, error: null }));
    fnRef.current().then(
      (data) => {
        if (mine === seq.current) setState({ status: "ready", data, error: null });
      },
      (e: unknown) => {
        if (mine === seq.current) setState((s) => ({ status: "error", data: s.data, error: toCommandError(e) }));
      },
    );
  }, []);

  useEffect(() => {
    run();
    return () => {
      seq.current++;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  return { ...state, reload: run } as LoadState<T> & { reload: () => void };
}
