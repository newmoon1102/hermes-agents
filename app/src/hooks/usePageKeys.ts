import { useEffect } from "react";

/** The last visible area that can scroll: the detail comes after the list in the document. */
function pageScroller(main: HTMLElement): HTMLElement {
  const panes = Array.from(main.querySelectorAll<HTMLElement>("[data-page-scroll]"));
  return panes.reverse().find((p) => p.clientHeight > 0 && p.scrollHeight > p.clientHeight) ?? main;
}

/** Where a key leads, or null when it is not a scroll key. */
function target(e: KeyboardEvent, el: HTMLElement): number | null {
  const page = 0.875 * el.clientHeight;
  switch (e.key) {
    case "PageDown": return el.scrollTop + page;
    case "PageUp": return el.scrollTop - page;
    case " ": return el.scrollTop + (e.shiftKey ? -page : page);
    case "Home": return 0;
    case "End": return el.scrollHeight;
    default: return null;
  }
}

/**
 * Scroll keys for the screen while the focus is on something that does not scroll itself: the
 * navigation right after changing screen, nothing at all, <main> after the skip link, or the frame
 * around inner panes. Everywhere else the browser already does it.
 */
export function usePageKeys(enabled: boolean): void {
  useEffect(() => {
    if (!enabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey) return;
      const at = e.target as HTMLElement;
      const inNav = !!at.closest?.(".sidebar nav");
      if (!inNav && at !== document.body && !at.matches?.("#main, .md-bare")) return;
      if (inNav && e.key === " ") return; // presses the button
      if (document.querySelector('[aria-modal="true"]')) return;
      const main = document.getElementById("main");
      if (!main) return;
      const el = pageScroller(main);
      const to = target(e, el);
      if (to === null) return;
      e.preventDefault();
      el.scrollTop = Math.max(0, to);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [enabled]);
}
