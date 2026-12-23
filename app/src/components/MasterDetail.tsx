import { useEffect, useLayoutEffect, useRef, type ReactNode } from "react";
import { t } from "../i18n/vi";

interface Props {
  /** Stays above the list; does not scroll. */
  toolbar?: ReactNode;
  list: ReactNode;
  detail: ReactNode;
  /** Where only one pane fits, the detail replaces the list while this is true. */
  open: boolean;
  onBack: () => void;
  backLabel: string;
  /** The detail pane goes back to its top when this changes. */
  detailKey: string | number | null;
  /** The list pane goes back to its top when this changes. */
  listKey?: string;
  /** "narrow": side by side in a wide window. "table": only in a very wide one. "always": one pane at a time. */
  stack?: "narrow" | "table" | "always";
  /** No own scrolling or frame for the detail: its content brings its own panes. */
  bare?: boolean;
  /** Names of the panes, needed where two of these are on screen. */
  listLabel?: string;
  detailLabel?: string;
}

const isHidden = (el: HTMLElement | null) => el !== null && getComputedStyle(el).display === "none";

/** A list and its detail, each with its own scroll area, or one of them at a time when space is short. */
export function MasterDetail({
  toolbar, list, detail, open, onBack, backLabel, detailKey, listKey, stack = "narrow", bare = false,
  listLabel = t("pane.list"), detailLabel = t("pane.detail"),
}: Props) {
  const listCol = useRef<HTMLDivElement>(null);
  const detailCol = useRef<HTMLDivElement>(null);
  const listPane = useRef<HTMLDivElement>(null);
  const detailPane = useRef<HTMLDivElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const wasOpen = useRef(open);

  useLayoutEffect(() => {
    if (detailPane.current) detailPane.current.scrollTop = 0;
  }, [detailKey]);
  useLayoutEffect(() => {
    if (listPane.current) listPane.current.scrollTop = 0;
  }, [listKey]);

  // Focus follows the pane that replaced the other one; side by side it stays where it is.
  useEffect(() => {
    if (wasOpen.current === open) return;
    wasOpen.current = open;
    const gone = open ? listCol.current : detailCol.current;
    if (!isHidden(gone)) return;
    const active = document.activeElement;
    if (active && active !== document.body && !gone?.contains(active)) return;
    if (open) {
      const inner = Array.from(detailPane.current?.querySelectorAll<HTMLElement>("[data-page-scroll]") ?? [])
        .find((p) => !isHidden(p.parentElement));
      (inner ?? detailPane.current)?.focus({ preventScroll: true });
      return;
    }
    const pane = listPane.current;
    const back = opener.current?.isConnected
      ? opener.current
      : pane?.querySelector<HTMLElement>('[aria-current="true"], [aria-selected="true"] button');
    (back ?? pane)?.focus();
  }, [open]);

  return (
    <div className="md" data-open={open} data-stack={stack}>
      <div
        className="md-list" ref={listCol}
        onClickCapture={(e) => { opener.current = (e.target as HTMLElement).closest("button"); }}
      >
        {toolbar}
        <div className="md-pane" ref={listPane} role="group" aria-label={listLabel} tabIndex={0} data-page-scroll>
          {list}
        </div>
      </div>
      <div className="md-detail" ref={detailCol}>
        <button type="button" className="btn md-back" onClick={onBack}>
          <span aria-hidden="true">‹ </span>{backLabel}
        </button>
        <div
          className={bare ? "md-bare" : "md-pane panel"} ref={detailPane}
          role={bare ? undefined : "group"} aria-label={bare ? undefined : detailLabel} tabIndex={bare ? -1 : 0} data-page-scroll={bare ? undefined : true}
        >
          {detail}
        </div>
      </div>
    </div>
  );
}
