import { useId } from "react";
import type { TaskRecord } from "../api/types";
import { t, type ViKey } from "../i18n/vi";
import { baseName } from "../state/composerOptions";
import { formatTokens, isActive, reasonText } from "../state/tasks";

/** A button is shown only when its action is given and fits the status. */
export interface TaskActions {
  /** Opens the task's detail. */
  onOpen?: (task: TaskRecord) => void;
  onContinue?: (task: TaskRecord) => void;
  onEdit: (task: TaskRecord) => void;
  onStop: (task: TaskRecord) => void;
  onRun: (task: TaskRecord) => void;
  onArchive: (task: TaskRecord) => void;
}

function openKey(task: TaskRecord): ViKey {
  if (task.status === "waiting") return task.waiting?.kind === "question" ? "tasks.answer" : "tasks.review";
  return "tasks.open";
}

function when(iso: string | null): string {
  const d = new Date(iso ?? "");
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleString("vi-VN", { dateStyle: "short", timeStyle: "short" });
}

export function TaskCard({ task, defaultModel, busy, canRun, actions }: {
  task: TaskRecord;
  /** Shown when the task has no model of its own. */
  defaultModel: string | null;
  busy: boolean;
  canRun: boolean;
  actions: TaskActions;
}) {
  const titleId = useId();
  const { status, waiting, limits } = task;
  const draft = status === "draft";
  const active = isActive(status);
  const ended = !draft && !active;
  const model = task.model ?? defaultModel;
  const counters = t("tasks.progress", {
    n: task.rounds, max: limits.maxRounds, tokens: formatTokens(task.tokensIn + task.tokensOut),
  });
  const reason = ended ? reasonText(task.stopReason) : null;

  const button = (key: ViKey, action: ((task: TaskRecord) => void) | undefined, kind = "", disabled = false) => action && (
    <button
      type="button" className={`btn ${kind}`} aria-label={`${t(key)}: ${task.title}`}
      disabled={busy || disabled} onClick={() => action(task)}
    >
      {t(key)}
    </button>
  );

  return (
    <li className="tcard" data-status={status} data-task-id={task.id} aria-labelledby={titleId}>
      <div className="tcard-head">
        <h3 id={titleId}>{task.title}</h3>
        <span className={`pill tpill-${status}`}>{t(`tasks.status.${status}`)}</span>
      </div>
      <div className="tcard-chips">
        <span className="badge" title={task.workspace}>{baseName(task.workspace)}</span>
        {model && <span className="badge">{model}</span>}
      </div>
      {status === "running" && (
        <progress max={limits.maxRounds} value={Math.min(task.rounds, limits.maxRounds)} aria-label={t("tasks.progressLabel")} />
      )}
      {(status === "running" || status === "waiting" || ended) && <p className="muted">{counters}</p>}
      {waiting && (
        <p>{t(waiting.kind === "question" ? "tasks.waiting.question" : "tasks.waiting.approval", { summary: waiting.summary })}</p>
      )}
      {reason && <p>{reason}</p>}
      {ended && when(task.finishedAt) && <p className="muted">{t("tasks.finishedAt", { ts: when(task.finishedAt) })}</p>}
      <div className="tcard-actions">
        {draft ? button("tasks.editDraft", actions.onEdit) : button(openKey(task), actions.onOpen, status === "waiting" ? "btn-primary" : "")}
        {active && button("tasks.stop", actions.onStop, "btn-danger")}
        {ended && button("tasks.runAgain", actions.onRun, "", !canRun)}
        {ended && button("tasks.continue", actions.onContinue)}
        {!active && button("tasks.archive", actions.onArchive)}
      </div>
    </li>
  );
}
