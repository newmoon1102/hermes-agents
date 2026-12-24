import { useEffect, useId, useRef } from "react";
import type { TodoItem } from "../api/types";
import { useRunDisclosure } from "../hooks/useRunDisclosure";
import { t } from "../i18n/vi";

const MARK = { pending: "[ ]", inProgress: "[>]", completed: "[x]" } as const;

/** Collapsible strip with the checklist of the agent's todo list; renders nothing when empty. Status is always spelled out as text. */
export function TodoPanel({ items, running = true }: { items: TodoItem[]; running?: boolean }) {
  const [open, toggle] = useRunDisclosure(running);
  const bodyId = useId();
  const sumId = useId();
  const listRef = useRef<HTMLUListElement | null>(null);
  const currentItem = items.find((i) => i.status === "inProgress");
  const current = currentItem?.id;
  const done = items.filter((i) => i.status === "completed").length;

  // The list is short and scrolls: keep the step in progress visible.
  useEffect(() => {
    const row = listRef.current?.querySelector<HTMLElement>("[aria-current]");
    if (open && row && listRef.current) listRef.current.scrollTop = row.offsetTop - row.offsetHeight;
  }, [open, current]);

  if (items.length === 0) return null;
  return (
    <section className="strip todo-panel" aria-label={t("todo.title")} data-testid="todo-panel">
      <button
        type="button"
        className="btn strip-head"
        aria-expanded={open}
        aria-controls={open ? bodyId : undefined}
        aria-label={open ? t("todo.collapse") : t("todo.expand")}
        aria-describedby={sumId}
        onClick={toggle}
      >
        <span id={sumId}>{t("todo.title")} {done}/{items.length}</span>
        <span className="todo-bar" aria-hidden="true"><span className="todo-bar-fill" style={{ width: `${Math.round((done / items.length) * 100)}%` }} /></span>
        {running && currentItem && <span className="todo-now" aria-hidden="true">{t("todo.now", { text: currentItem.content })}</span>}
      </button>
      {open && (
        <ul ref={listRef} id={bodyId} className="strip-list todo-list" aria-label={t("todo.title")} tabIndex={0}>
          {items.map((it) => (
            <li key={it.id} className={`todo-item todo-${it.status}`} data-status={it.status}
              aria-current={it.status === "inProgress" ? "step" : undefined}>
              <span className="todo-mark" aria-hidden="true">{MARK[it.status]}</span>{" "}
              <span className="chip todo-chip">{t(`todo.status.${it.status}`)}</span>{" "}
              <span className={it.status === "inProgress" ? "todo-text todo-active" : "todo-text"}>{it.content}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
