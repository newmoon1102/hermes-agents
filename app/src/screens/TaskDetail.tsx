import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { CommandError, TaskRecord } from "../api/types";
import { ApprovalScope } from "../components/ApprovalCard";
import { ErrorPanel } from "../components/ErrorPanel";
import { MessageText } from "../components/MessageText";
import { RunTimeline } from "../components/RunTimeline";
import type { TaskActions } from "../components/TaskCard";
import { TaskError } from "../components/TaskForm";
import { TaskGit } from "../components/TaskGit";
import { useAgent } from "../hooks/useAgent";
import { useStickToEnd } from "../hooks/useStickToEnd";
import { t } from "../i18n/vi";
import { pendingCallId } from "../state/agent";
import { baseName } from "../state/composerOptions";
import { changedFiles, elapsedText, formatTokens, isActive, PERMISSION_LABEL, reasonText, waitingAction } from "../state/tasks";
import { cacheText, taskCacheStats } from "../state/usage";

/** How long a waiting task may miss its card before it is fetched from the record (see below). */
const CARD_GRACE_MS = 500;

interface Props {
  task: TaskRecord;
  /** Shown when the task has no model of its own. */
  defaultModel: string | null;
  busy: boolean;
  /** The backend is the Claude Code CLI now (the record does not say which one ran the task). */
  cli: boolean;
  actions: TaskActions;
  notice: string | null;
  error: CommandError | null;
  onBack: () => void;
}

function Fact({ title, className = "", children }: { title: string; className?: string; children: ReactNode }) {
  const id = useId();
  return (
    <section className={`panel ${className}`} aria-labelledby={id}>
      <h2 id={id}>{title}</h2>
      {children}
    </section>
  );
}

/** One task: its timeline (live, or from the saved session), the cards that wait for the user, and its facts. */
export function TaskDetail({ task, defaultModel, busy, cli, actions, notice, error, onBack }: Props) {
  const { status, waiting, limits, runId, sessionId } = task;
  const agent = useAgent();
  const { state, attach, loadSession } = agent;
  const active = isActive(status);
  const live = (status === "running" || status === "waiting") && runId !== null;
  const lockId = useId();

  // ---- What the timeline follows: the run while it is alive, else the saved session. ----
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<CommandError | null>(null);
  const [attempt, setAttempt] = useState(0);
  const missed = useRef(waitingAction(waiting));
  missed.current = waitingAction(waiting);
  useEffect(() => {
    let current = true;
    setLoading(true);
    setLoadError(null);
    const card = missed.current;
    void (live ? attach(runId, sessionId, card ? [card] : []) : loadSession(sessionId)).then((e) => {
      if (!current) return;
      setLoading(false);
      // No session yet: a task that has not run, or whose first round is not saved.
      setLoadError(e?.code === "E_NOT_FOUND" ? null : e);
    });
    return () => { current = false; };
  }, [live, runId, sessionId, active, attempt, attach, loadSession]);

  // The card is sent once. If it opened between reading the task and listening, take it from the record.
  const pendingId = pendingCallId(state);
  const seen = useRef(new Set<string>());
  useEffect(() => {
    for (const id of Object.keys(state.approvals)) seen.current.add(id);
    if (state.question) seen.current.add(state.question.callId);
  }, [state.approvals, state.question]);
  const waitingId = waiting?.callId ?? null;
  const following = live && !state.starting && state.runId === runId;
  useEffect(() => {
    if (!following || waitingId === null) return;
    const timer = setTimeout(() => {
      if (seen.current.has(waitingId) || !missed.current) return;
      seen.current.add(waitingId);
      void attach(runId!, sessionId, [missed.current]);
    }, CARD_GRACE_MS);
    return () => clearTimeout(timer);
  }, [following, waitingId, runId, sessionId, attach]);
  const cardLost = following && waiting !== null && !waiting.event && !seen.current.has(waiting.callId) && pendingId === null;

  // ---- Scrolling: a live run is followed like the chat; a finished one starts at its top. ----
  const stick = useStickToEnd(pendingId !== null || !live);
  const { scrollRef, away, toEnd, settle, onScroll, readerOpened } = stick;
  const seenPending = useRef<string | null>(null);
  useLayoutEffect(() => {
    const fresh = pendingId !== null && seenPending.current !== pendingId;
    seenPending.current = pendingId;
    if (fresh) {
      const cards = scrollRef.current?.querySelectorAll<HTMLElement>("[data-call-id]") ?? [];
      Array.from(cards).find((c) => c.dataset.callId === pendingId)?.scrollIntoView?.({ block: "nearest" });
    }
    if (pendingId === null && live && stick.following()) toEnd();
    else settle();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state.items, state.approvals, state.question, state.error, pendingId, live]);

  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!live) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 15_000);
    return () => clearInterval(timer);
  }, [live]);

  const model = task.model ?? defaultModel;
  const elapsed = elapsedText(task.startedAt, task.finishedAt, now);
  const files = useMemo(() => changedFiles(state.items, task.workspace), [state.items, task.workspace]);
  const compacted = state.items.some((i) => i.kind === "summary");
  const cache = taskCacheStats(task);
  const reason = active ? null : reasonText(task.stopReason, cli);

  const empty = status === "queued" ? t("tasks.detail.queued")
    : loading ? t("common.loading")
      : live ? t("tasks.detail.starting")
        : loadError ? null : t("tasks.detail.noSteps");

  return (
    <section className="screen screen-fixed" aria-labelledby="tasks-title">
      <header className="screen-head">
        <button type="button" className="btn" aria-label={t("tasks.back")} title={t("tasks.back")} onClick={onBack}>
          <span aria-hidden="true">‹ </span>{t("common.back")}
        </button>
        <div className="tdetail-title">
          <h1 id="tasks-title">{task.title}</h1>
          <span className={`pill tpill-${status}`} role="status">{t(`tasks.status.${status}`)}</span>
        </div>
        <div className="tdetail-actions">
          {active && (
            <button type="button" className="btn btn-danger" disabled={busy} onClick={() => actions.onStop(task)}>{t("tasks.stop")}</button>
          )}
          {!active && (
            <button type="button" className="btn" disabled={busy} onClick={() => actions.onRun(task)}>{t("tasks.runAgain")}</button>
          )}
          {actions.onContinue && (
            <button
              type="button" className="btn" disabled={busy || active} title={active ? t("tasks.detail.continueLocked") : undefined}
              aria-describedby={active ? lockId : undefined} onClick={() => actions.onContinue?.(task)}
            >
              {t("tasks.continue")}
            </button>
          )}
          {active && <span id={lockId} className="visually-hidden">{t("tasks.detail.continueLocked")}</span>}
          {!active && (
            <button type="button" className="btn" disabled={busy} onClick={() => actions.onArchive(task)}>{t("tasks.archive")}</button>
          )}
        </div>
      </header>

      <ul className="tdetail-chips" aria-label={t("tasks.detail.chips")}>
        <li className="badge" title={task.workspace}>{t("tasks.detail.folder", { name: baseName(task.workspace) })}</li>
        {model && <li className="badge">{t("tasks.detail.model", { name: model })}</li>}
        {task.skill && <li className="badge">{t("tasks.detail.skill", { name: task.skill })}</li>}
        <li className="badge">{t("tasks.detail.permission", { name: t(PERMISSION_LABEL[task.permission]) })}</li>
        {!cli && <li className="badge">{t("tasks.detail.round", { n: task.rounds, max: limits.maxRounds })}</li>}
        {elapsed && <li className="badge">{t(active ? "tasks.detail.elapsedLive" : "tasks.detail.elapsedEnded", { time: elapsed })}</li>}
        {!cli && <li className="badge">{t("tasks.detail.tokens", { n: formatTokens(task.tokensIn + task.tokensOut), max: formatTokens(limits.maxTokens) })}</li>}
        {/* No maximum with the CLI, and nothing to show until it reports its usage at the end. */}
        {cli && task.rounds > 0 && <li className="badge">{t("tasks.progressCli", { n: task.rounds, tokens: formatTokens(task.tokensIn + task.tokensOut) })}</li>}
        {cache && <li className="badge" title={cacheText(cache)}>{t("cache.badge", { percent: cache.percent })}</li>}
      </ul>

      {cli && <p className="notice notice-warn" role="note">{t("tasks.cliNotice")}</p>}
      {notice && <p className="notice" role="status">{notice}</p>}
      {error && <TaskError error={error} />}
      {loadError && <ErrorPanel error={loadError} onRetry={() => setAttempt((n) => n + 1)} />}

      <div className="tdetail">
        <div
          ref={scrollRef} className="messages tdetail-scroll" role="group" aria-label={t("tasks.detail.timeline", { title: task.title })}
          tabIndex={0} data-page-scroll onScroll={onScroll}
          onClick={(ev) => { if ((ev.target as Element).closest(".tool-card-head, .step-head, summary")) readerOpened(); }}
        >
          {/* First child: useStickToEnd watches its height. */}
          <div className="tdetail-log" role="log" aria-live="polite">
            <ApprovalScope value="task">
              <RunTimeline
                run={state} onApprove={(callId, d) => void agent.approve(callId, d)} onAnswer={agent.answer}
                emptyContent={empty && <p className="muted">{empty}</p>}
              />
            </ApprovalScope>
          </div>

          <aside className="tdetail-side" aria-label={t("tasks.detail.info")} tabIndex={0}>
            {!active && (
              <Fact title={t(task.finalText ? "tasks.detail.report" : "tasks.detail.result")}>
                {reason && <p>{reason}</p>}
                {task.finalText ? <MessageText text={task.finalText} markdown /> : <p className="muted">{t("tasks.detail.noReport")}</p>}
              </Fact>
            )}
            {waiting && (
              <Fact title={t("tasks.detail.waiting")} className="tdetail-waiting">
                <p>{t(waiting.kind === "question" ? "tasks.waiting.question" : "tasks.waiting.approval", { summary: waiting.summary })}</p>
                {waiting.kind === "approval" && task.permission === "run_ask_once" && <p className="muted">{t("tasks.permission.askOnceCard")}</p>}
                {cardLost && <p className="field-error" role="alert">{t("tasks.detail.noCard")}</p>}
                <p className="muted">{t("tasks.detail.waitingNote", { n: limits.maxMinutes })}</p>
              </Fact>
            )}
            <Fact title={t("tasks.detail.request")}><MessageText text={task.request} /></Fact>
            {task.doneWhen && <Fact title={t("tasks.detail.doneWhen")}><MessageText text={task.doneWhen} /></Fact>}
            <Fact title={t("tasks.detail.files", { n: files.length })}>
              {files.length === 0 ? <p>{t("tasks.detail.filesNone")}</p> : (
                <ul>{files.map((f) => <li key={f} className="path">{f}</li>)}</ul>
              )}
              <p className="muted">{t("tasks.detail.filesNote")}{compacted && ` ${t("tasks.detail.filesPartial")}`}</p>
            </Fact>
            <TaskGit taskId={task.id} refreshKey={`${status}|${task.finishedAt ?? ""}`} />
          </aside>
        </div>
        {live && away && (
          <button
            type="button" className="btn chat-latest"
            onClick={() => { toEnd(); scrollRef.current?.focus({ preventScroll: true }); }}
          >
            {t("chat.latest")}
          </button>
        )}
      </div>
    </section>
  );
}
