import { useId, useState } from "react";
import type { TodoItem } from "../api/types";
import { t } from "../i18n/vi";

const MARK = { pending: "[ ]", inProgress: "[>]", completed: "[x]" } as const;

/** Checklist of the agent's todo list; renders nothing when empty. Status is always spelled out as text. */
export function TodoPanel({ items }: { items: TodoItem[] }) {
  const [open, setOpen] = useState(true);
  const bodyId = useId();
  if (items.length === 0) return null;
  return (
    <section className="todo-panel" aria-label={t("todo.title")} data-testid="todo-panel">
      <button
        type="button"
        className="btn todo-head"
        aria-expanded={open}
        aria-controls={bodyId}
        aria-label={open ? t("todo.collapse") : t("todo.expand")}
        onClick={() => setOpen((v) => !v)}
      >
        {t("todo.title")} ({items.filter((i) => i.status === "completed").length}/{items.length})
      </button>
      {open && (
        <ul id={bodyId} className="todo-list">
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
