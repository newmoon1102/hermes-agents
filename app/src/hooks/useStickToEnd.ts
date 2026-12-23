import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

/** The reader counts as "at the end" within this distance (px). */
export const NEAR_END_PX = 80;

export function isNearEnd(el: Pick<HTMLElement, "scrollHeight" | "scrollTop" | "clientHeight">): boolean {
  return el.scrollHeight - el.scrollTop - el.clientHeight <= NEAR_END_PX;
}

export interface StickToEnd {
  scrollRef: RefObject<HTMLDivElement | null>;
  /** True while the end is out of sight (show the jump button). */
  away: boolean;
  /** Whether new content should be followed: until the reader scrolls up, and again once back at the end. */
  following: () => boolean;
  /** Goes to the end and follows it from now on. */
  toEnd: () => void;
  /** Call after content or position changed by the app: updates the jump button, never the follow intent. */
  settle: () => void;
  /** Use as onScroll: moving up stops following, moving down to the end resumes it. */
  onScroll: () => void;
  /** Runs a change that resizes the area itself, then keeps the end in view if it was, or else the same position. */
  keepPlace: (change: () => void) => void;
  /** Call when the reader opens something in the area: if that pushes the end away, they are reading, not following. */
  readerOpened: () => void;
}

/**
 * Follows the end of a scroll area until the reader scrolls up. Content that grows never stops the following by itself.
 * While `hold` is true (a decision is open) nothing is followed, but the intent is kept for afterwards.
 */
export function useStickToEnd(hold: boolean): StickToEnd {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const follow = useRef(true);
  const atEnd = useRef(true);
  const lastTop = useRef(0);
  const holdRef = useRef(hold);
  holdRef.current = hold;
  const [away, setAway] = useState(false);

  const settle = useCallback(() => {
    const el = scrollRef.current;
    if (!el || el.scrollHeight === 0) return; // hidden (another screen is shown): keep what we knew
    atEnd.current = isNearEnd(el);
    lastTop.current = el.scrollTop;
    setAway(!atEnd.current);
  }, []);

  const onScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el || el.scrollHeight === 0) return;
    const left = el.scrollHeight - el.scrollTop - el.clientHeight;
    // Any move up counts, even inside the near-end zone: otherwise a slow scroll is pulled back while text streams in.
    // (Content that shrinks also lowers scrollTop, but leaves the reader exactly at the end.)
    if (el.scrollTop < lastTop.current && left > 1) follow.current = false;
    else if (isNearEnd(el)) follow.current = true;
    settle();
  }, [settle]);

  const pin = useCallback(() => {
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
    settle();
  }, [settle]);

  const toEnd = useCallback(() => {
    follow.current = true;
    pin();
  }, [pin]);

  const following = useCallback(() => follow.current, []);

  /** During a hold the end is kept only if it is in sight; otherwise the open card must not be scrolled away. */
  const wantsEnd = useCallback(() => (holdRef.current ? atEnd.current : follow.current), []);

  const keepPlace = useCallback((change: () => void) => {
    const el = scrollRef.current;
    const top = el?.scrollTop ?? 0;
    change();
    if (wantsEnd()) {
      pin();
    } else if (el) {
      el.scrollTop = top;
      settle();
    }
  }, [pin, settle, wantsEnd]);

  const readerOpened = useCallback(() => {
    if (!atEnd.current) return;
    requestAnimationFrame(() => {
      const el = scrollRef.current;
      if (el && el.scrollHeight > 0 && !isNearEnd(el)) follow.current = false;
    });
  }, []);

  // The area shrinks when the composer grows; the content grows when a tool card is opened.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      if (entries.some((e) => e.target === el) && wantsEnd()) pin();
      else settle(); // also takes the browser's scroll anchoring as the new baseline, so it is not mistaken for the reader
    });
    ro.observe(el);
    if (el.firstElementChild) ro.observe(el.firstElementChild);
    return () => ro.disconnect();
  }, [pin, settle, wantsEnd]);

  return { scrollRef, away, following, toEnd, settle, onScroll, keepPlace, readerOpened };
}
