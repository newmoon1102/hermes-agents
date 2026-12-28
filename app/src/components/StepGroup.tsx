import { useEffect, useRef, useState } from "react";
import type { ApprovalDecision } from "../api/types";
import { t, toolLabel } from "../i18n/vi";
import type { PendingApproval, ToolItem } from "../state/agent";
import { ApprovalCard } from "./ApprovalCard";
import { MemorySuggestionCard, suggestionId } from "./MemorySuggestionCard";
import { isActive, isFailed, ToolCard } from "./ToolCard";

/** "12s", "4m 46s", "1h 02m". */
export function formatElapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

interface Props {
  /** The tool calls that follow each other without a message in between. */
  tools: ToolItem[];
  approvals: Record<string, PendingApproval>;
  onApprove: (callId: string, decision: ApprovalDecision) => void;
}

/**
 * The steps of a run folded into one line: "Đang chạy lệnh 4m 46s" while something runs, "Đã chạy 5 bước" after.
 * A click opens the list of steps; each step opens to its input and output. Approval cards stay outside the fold,
 * so a request that waits for the user is never hidden.
 */
export function StepGroup({ tools, approvals, onApprove }: Props) {
  const [open, setOpen] = useState(false);
  const active = tools.filter(isActive);
  const running = active.length > 0;
  const waiting = active.some((x) => x.phase === "awaitingApproval");
  const failed = tools.filter(isFailed).length;
  const current = active[active.length - 1] ?? tools[tools.length - 1];

  // Time is shown only for a group that was seen running: a saved session has no start time to show.
  const start = useRef<number | null>(null);
  const end = useRef<number | null>(null);
  const [now, setNow] = useState(() => Date.now());
  if (running) {
    start.current ??= Date.now();
    end.current = null;
  } else if (start.current !== null && end.current === null) {
    end.current = Date.now();
  }
  useEffect(() => {
    if (!running) return;
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [running]);
  const elapsed = start.current === null ? null : formatElapsed((end.current ?? now) - start.current);

  const what = toolLabel(current.name);
  const label = waiting ? t("tool.group.waiting", { what }) : running ? t("tool.group.running", { what }) : t("tool.group.done", { n: tools.length });
  const listId = `steps-${tools[0].callId}`;
  const pending = tools.map((x) => approvals[x.callId]).filter((a): a is PendingApproval => a !== undefined);

  return (
    <div className="tool-entry step-group" data-running={running || undefined} data-failed={failed > 0 || undefined}>
      <button
        type="button"
        className="step-head"
        aria-expanded={open}
        aria-controls={listId}
        aria-label={`${label}${elapsed ? ` ${elapsed}` : ""}: ${open ? t("tool.group.close") : t("tool.group.open")}`}
        onClick={() => setOpen((v) => !v)}
      >
        <span className={`step-ico${running ? " step-ico-run" : failed > 0 ? " step-ico-fail" : " step-ico-ok"}`} aria-hidden="true">
          {running ? <i /> : failed > 0 ? "!" : "✓"}
        </span>
        <span className="step-title">{label}</span>
        {!running && failed > 0 && <span className="step-failed">{t("tool.group.failedCount", { n: failed })}</span>}
        {elapsed && <span className="step-time">{elapsed}</span>}
        <span className="step-caret" aria-hidden="true" />
      </button>
      {open && (
        <ul id={listId} className="tool-list step-list" aria-label={t("tool.timeline")}>
          {tools.map((x) => <ToolCard key={x.id} tool={x} />)}
        </ul>
      )}
      {tools.map((x) => {
        const id = x.name === "memory_suggest" && !x.isError ? suggestionId(x) : null;
        return id ? <MemorySuggestionCard key={id} id={id} /> : null;
      })}
      {pending.map((ap) => <ApprovalCard key={ap.callId} approval={ap} onDecide={(d) => onApprove(ap.callId, d)} />)}
    </div>
  );
}
