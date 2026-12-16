import type { ReactNode } from "react";
import type { LoadState } from "../hooks/useLoad";
import { ErrorPanel } from "./ErrorPanel";
import { Loading } from "./Loading";

interface Props<T> {
  load: LoadState<T> & { reload: () => void };
  isEmpty: (data: T) => boolean;
  empty: ReactNode;
  children: (data: T) => ReactNode;
}

/** Renders the loading, error, empty and ready states of a useLoad result. */
export function AsyncView<T>({ load, isEmpty, empty, children }: Props<T>) {
  if (load.status === "error") {
    return (
      <>
        <ErrorPanel error={load.error} onRetry={load.reload} />
        {load.data !== null && children(load.data)}
      </>
    );
  }
  if (load.data === null) return <Loading />;
  if (load.status === "loading") {
    return (
      <>
        <Loading rows={1} />
        {isEmpty(load.data) ? empty : children(load.data)}
      </>
    );
  }
  return <>{isEmpty(load.data) ? empty : children(load.data)}</>;
}
