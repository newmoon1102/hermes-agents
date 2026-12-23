import { useCallback, useEffect, useLayoutEffect, useRef, type TextareaHTMLAttributes } from "react";

const sizedByCss = () => typeof CSS !== "undefined" && CSS.supports?.("field-sizing", "content");

/**
 * A textarea as tall as its text, so that the pane around it is the only thing that scrolls.
 * CSS `field-sizing: content` does the work; webviews without it get the height measured here.
 */
export function GrowingTextarea({ className = "", ...rest }: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  const ref = useRef<HTMLTextAreaElement>(null);

  const fit = useCallback(() => {
    const el = ref.current;
    if (!el || sizedByCss()) return;
    const pane = el.closest<HTMLElement>("[data-page-scroll]");
    const top = pane?.scrollTop ?? 0;
    el.style.height = "auto";
    if (el.scrollHeight > 0) el.style.height = `${el.scrollHeight + el.offsetHeight - el.clientHeight}px`;
    if (pane) pane.scrollTop = top;
  }, []);

  useLayoutEffect(fit, [fit, rest.value]);

  // Another width wraps the text differently.
  useEffect(() => {
    const el = ref.current;
    if (!el || sizedByCss() || typeof ResizeObserver === "undefined") return;
    let width = el.clientWidth;
    const watch = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      fit();
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, [fit]);

  return <textarea ref={ref} className={`growing ${className}`} {...rest} />;
}
