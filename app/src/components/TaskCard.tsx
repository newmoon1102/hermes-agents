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

export function TaskCard({ task, defaultModel, busy, cli, actions }: {
  task: TaskRecord;
  /** Shown when the task has no model of its own. */
  defaultModel: string | null;
  busy: boolean;
  /** The backend is the Claude Code CLI now: no round and token limits, and their counts come only at the end. */
  cli: boolean;
  actions: TaskActions;
}) {
  const titleId = useId();
  const { status, waiting, limits } = task;
  const draft = status === "draft";
  const active = isActive(status);
  const ended = !draft && !active;
  const model = task.model ?? defaultModel;
  const counters = cli && active && task.rounds === 0 ? t("tasks.progressCliLater") : t(cli ? "tasks.progressCli" : "tasks.progress", {
    n: task.rounds, max: limits.maxRounds, tokens: formatTokens(task.tokensIn + task.tokensOut),
  });
  const reason = ended ? reasonText(task.stopReason, cli) : null;

  const button = (key: ViKey, action: ((task: TaskRecord) => void) | undefined, kind = "") => action && (
    <button
      type="button" className={`btn ${kind}`} aria-label={`${t(key)}: ${task.title}`}
      disabled={busy} onClick={() => action(task)}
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
        {task.branch && (
          <span className="badge" title={task.worktree ? t("tasks.worktreeBadgeTitle", { path: task.worktree }) : t("tasks.branchBadgeTitle")}>
            {task.worktree ? `${t("tasks.worktreeBadge")} · ${task.branch}` : task.branch}
          </span>
        )}
        {model && <span className="badge">{model}</span>}
      </div>
      {status === "running" && !cli && (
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
        {ended && button("tasks.runAgain", actions.onRun)}
        {ended && button("tasks.continue", actions.onContinue)}
        {!active && button("tasks.archive", actions.onArchive)}
      </div>
    </li>
  );
}
