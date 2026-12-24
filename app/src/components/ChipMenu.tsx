import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

export interface ChipOption {
  key: string;
  label: string;
  /** Second, quieter line. */
  note?: string;
  selected?: boolean;
  /** An action such as "add folder", set apart from the choices. */
  action?: boolean;
}

/** A quiet button with a listbox that opens upward. The owner holds the open state. */
export function ChipMenu(
  { name, icon, text, label, title, align, disabled, busy = false, open, options, header, footer, onToggle, onClose, onPick }: {
    /** Accessible name of the listbox. */
    name: string;
    icon?: ReactNode;
    text: string;
    label: string;
    title: string;
    align: "left" | "right";
    disabled: boolean;
    busy?: boolean;
    open: boolean;
    options: ChipOption[];
    header?: ReactNode;
    footer?: ReactNode;
    onToggle: () => void;
    onClose: () => void;
    onPick: (key: string) => void;
  },
) {
  const id = useId();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const chipRef = useRef<HTMLButtonElement | null>(null);
  const listRef = useRef<HTMLUListElement | null>(null);
  const [active, setActive] = useState(0);
  const [hang, setHang] = useState<number | null>(null);
  const activeIdx = Math.min(active, options.length - 1);
  const hasFooter = Boolean(footer);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    setActive(Math.max(options.findIndex((o) => o.selected), 0));
    listRef.current?.focus();
    const outside = (ev: MouseEvent) => {
      if (!rootRef.current?.contains(ev.target as Node)) closeRef.current();
    };
    document.addEventListener("mousedown", outside);
    return () => document.removeEventListener("mousedown", outside);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  // The right-hand menu opens above the whole card, but hangs from its own button: its right edge lines up with the button's.
  useLayoutEffect(() => {
    if (!open || align !== "right") return setHang(null);
    const card = rootRef.current?.closest(".composer");
    const chip = chipRef.current;
    if (!card || !chip) return setHang(null);
    setHang(Math.max(0, card.getBoundingClientRect().right - chip.getBoundingClientRect().right));
  }, [open, align]);

  useEffect(() => {
    if (open) listRef.current?.children[activeIdx]?.scrollIntoView?.({ block: "nearest" });
  }, [open, activeIdx, hasFooter]); // a footer that appears makes the list shorter

  const closeToChip = () => {
    onClose();
    chipRef.current?.focus();
  };

  const onListKey = (ev: KeyboardEvent) => {
    const last = options.length - 1;
    const next = {
      ArrowDown: activeIdx === last ? 0 : activeIdx + 1,
      ArrowUp: activeIdx === 0 ? last : activeIdx - 1,
      Home: 0,
      End: last,
    }[ev.key];
    if (next !== undefined) {
      ev.preventDefault();
      setActive(next);
    } else if (ev.key === "Enter" || ev.key === " ") {
      ev.preventDefault();
      if (!ev.repeat) onPick(options[activeIdx].key); // the key press that opened the menu may still be held
    }
  };

  return (
    <div
      ref={rootRef}
      className={`chip-menu chip-menu-${align}`}
      onKeyDown={(ev) => {
        if (open && ev.key === "Escape") {
          ev.preventDefault();
          closeToChip();
        }
      }}
      onBlur={(ev) => {
        // No new target = the window lost focus (native dialog): stay open.
        if (open && ev.relatedTarget && !ev.currentTarget.contains(ev.relatedTarget)) onClose();
      }}
    >
      <button
        ref={chipRef}
        type="button"
        className="option-chip"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? `${id}-list` : undefined}
        aria-label={label}
        aria-busy={busy || undefined}
        title={title}
        disabled={disabled}
        onMouseDown={(ev) => ev.preventDefault()} // focus stays in the input unless a menu opens
        onClick={() => (open ? closeToChip() : onToggle())}
      >
        {icon}
        <span className="option-chip-text">{text}</span>
        <svg className="option-chevron" viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round"><path d="m4 6 4 4 4-4" /></svg>
      </button>
      {open && (
        <div
          className="option-popup"
          style={hang === null ? undefined : { right: hang }}
          tabIndex={-1} // a click on plain text focuses the popup, not an ancestor outside it, which would close the menu
        >
          {header}
          <ul
            ref={listRef}
            id={`${id}-list`}
            className="option-list"
            role="listbox"
            aria-label={name}
            tabIndex={0}
            aria-activedescendant={`${id}-${activeIdx}`}
            onKeyDown={onListKey}
          >
            {options.map((o, i) => (
              <li
                key={o.key}
                id={`${id}-${i}`}
                role="option"
                aria-selected={o.selected ?? false}
                title={o.note}
                className={`option-item${i === activeIdx ? " active" : ""}${o.action ? " option-action" : ""}`}
                onMouseDown={(ev) => ev.preventDefault()}
                onMouseMove={() => setActive(i)}
                onClick={() => onPick(o.key)}
              >
                <span className="option-check" aria-hidden="true">{o.selected ? "✓" : ""}</span>
                <span className="option-body">
                  <span className="option-label">{o.label}</span>
                  {o.note && <span className="option-note">{o.note}</span>}
                </span>
              </li>
            ))}
          </ul>
          {footer}
        </div>
      )}
    </div>
  );
}
