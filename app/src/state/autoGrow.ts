export const MAX_ROWS = 8;
/** Largest share of the window height the input may take, so a short window keeps room for the conversation. */
const MAX_WINDOW_SHARE = 0.25;
const FALLBACK_LINE_PX = 21;

/** Sizes a textarea to its text, up to `maxRows` lines or a quarter of the window; beyond that it scrolls. */
export function autoGrow(el: HTMLTextAreaElement, maxRows: number = MAX_ROWS): void {
  el.style.height = "auto";
  const wanted = el.scrollHeight;
  if (wanted === 0) return; // hidden: cannot be measured
  const css = getComputedStyle(el);
  const px = (v: string) => Number.parseFloat(v) || 0;
  const rows = Math.ceil((px(css.lineHeight) || FALLBACK_LINE_PX) * maxRows + px(css.paddingTop) + px(css.paddingBottom));
  const max = Math.min(rows, Math.floor(window.innerHeight * MAX_WINDOW_SHARE));
  el.style.height = `${Math.min(wanted, max)}px`;
  el.style.overflowY = wanted > max ? "auto" : "hidden";
}
