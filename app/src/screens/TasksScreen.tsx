import { useEffect, useId, useRef, useState } from "react";
import { settingsGet, taskArchive, taskStop, taskStopAll, taskSubmit } from "../api/commands";
import type { AppSettings, CommandError, TaskRecord } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { Loading } from "../components/Loading";
import { TaskCard, type TaskActions } from "../components/TaskCard";
import { TaskError, TaskForm } from "../components/TaskForm";
import { useNotifyDenied, type TasksStore } from "../hooks/useTasks";
import { t, toCommandError, type ViKey } from "../i18n/vi";
import { defaultModelOf } from "../state/composerOptions";
import { columns, FILTERS, folderOptions, isActive, matches, type TaskColumn, type TaskFilter } from "../state/tasks";
import { TaskDetail } from "./TaskDetail";
import "../styles/tasks.css";

const COLUMNS: { id: TaskColumn; title: ViKey }[] = [
  { id: "waiting", title: "tasks.status.waiting" },
  { id: "running", title: "tasks.status.running" },
  { id: "recent", title: "tasks.column.recent" },
  { id: "drafts", title: "tasks.status.draft" },
];

const detailPane = () => document.querySelector<HTMLElement>(".tdetail-scroll");

interface Props {
  store: TasksStore;
  settings: AppSettings | null;
  onSettings: (s: AppSettings) => void;
  /** Opens a task's detail; without it the cards have no "open" button. */
  onOpenTask?: (task: TaskRecord) => void;
  /** The task whose detail is shown in place of the list. */
  openTaskId?: string | null;
  onCloseTask?: () => void;
  /** Continues a finished task's session in Chat; without it the cards have no such button. */
  onContinueInChat?: (task: TaskRecord) => void;
}

export function TasksScreen({ store, settings, onSettings, onOpenTask, openTaskId = null, onCloseTask, onContinueInChat }: Props) {
  const { load, run } = store;
  const [form, setForm] = useState<{ draft: TaskRecord | null } | null>(null);
  const [filter, setFilter] = useState<TaskFilter>("all");
  const [folder, setFolder] = useState("");
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [stoppingAll, setStoppingAll] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<CommandError | null>(null);
  const [settingsError, setSettingsError] = useState<CommandError | null>(null);
  const folderId = useId();
  const paneRef = useRef<HTMLDivElement>(null);
  const newRef = useRef<HTMLButtonElement>(null);
  const stopAllRef = useRef<HTMLButtonElement>(null);
  const keepRef = useRef<HTMLButtonElement>(null);
  const acted = useRef(false);

  const notifyDenied = useNotifyDenied(settings?.notifyTasks ?? false);
  const opened = load.data?.find((x) => x.id === openTaskId) ?? null; // null again once it is archived

  // App reads the settings at start; if that failed, the form needs them now.
  const loadSettings = () => {
    setSettingsError(null);
    settingsGet().then(onSettings, (e: unknown) => setSettingsError(toCommandError(e)));
  };
  const missing = form !== null && settings === null;
  useEffect(() => {
    if (missing) loadSettings();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [missing]);

  // A button that was used may be gone with its card: keep the keyboard focus on this screen.
  useEffect(() => {
    if (!acted.current || busy.size > 0 || stoppingAll) return;
    acted.current = false;
    const at = document.activeElement;
    if (!at || at === document.body) (paneRef.current ?? detailPane())?.focus({ preventScroll: true });
  }, [busy, stoppingAll]);

  const openedId = opened?.id ?? null;
  const lastOpened = useRef<string | null>(null);
  useEffect(() => {
    if (openedId !== null) {
      detailPane()?.focus({ preventScroll: true });
    } else if (lastOpened.current !== null) {
      const card = [...(paneRef.current?.querySelectorAll<HTMLElement>("[data-task-id]") ?? [])].find((c) => c.dataset.taskId === lastOpened.current);
      (card?.querySelector<HTMLElement>(".tcard-actions button") ?? paneRef.current)?.focus();
    }
    lastOpened.current = openedId;
  }, [openedId]);

  const wasForm = useRef(false);
  useEffect(() => {
    if (wasForm.current && form === null) newRef.current?.focus();
    wasForm.current = form !== null;
  }, [form]);

  const wasConfirming = useRef(false);
  useEffect(() => {
    if (confirming) keepRef.current?.focus();
    else if (wasConfirming.current) stopAllRef.current?.focus();
    wasConfirming.current = confirming;
  }, [confirming]);

  const clear = () => { setNotice(null); setError(null); };
  const openForm = (draft: TaskRecord | null) => { clear(); setConfirming(false); setForm({ draft }); };

  const act = async (task: TaskRecord, command: () => Promise<TaskRecord>, done?: string) => {
    clear();
    setBusy((s) => new Set(s).add(task.id));
    try {
      await run(command);
      if (done) setNotice(done);
    } catch (e) {
      setError(toCommandError(e));
      load.reload(); // refused: the card may show an outdated status
    } finally {
      acted.current = true;
      setBusy((s) => new Set([...s].filter((id) => id !== task.id)));
    }
  };

  const stopAll = async () => {
    clear();
    setStoppingAll(true);
    try {
      setNotice(t("tasks.notice.stoppedAll", { n: await taskStopAll() }));
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      load.reload();
      acted.current = true;
      setStoppingAll(false);
      setConfirming(false);
    }
  };

  if (form) {
    return (
      <section className="screen screen-fixed" aria-labelledby="tasks-title">
        <header className="screen-head tasks-form-head">
          <button type="button" className="btn" onClick={() => setForm(null)}>
            <span aria-hidden="true">‹ </span>{t("tasks.back")}
          </button>
          <h1 id="tasks-title">{t(form.draft ? "tasks.form.editTitle" : "tasks.form.newTitle")}</h1>
        </header>
        {settings ? (
          <TaskForm
            initial={form.draft} settings={settings} onSettings={onSettings} run={run}
            onDone={(result) => { setForm(null); setNotice(t(`tasks.notice.${result}`)); }}
            onCancel={() => setForm(null)}
          />
        ) : settingsError ? <ErrorPanel error={settingsError} onRetry={loadSettings} /> : <Loading />}
      </section>
    );
  }

  const all = load.data ?? [];
  const active = all.filter((x) => isActive(x.status)).length;
  const folders = folderOptions(all);
  const chosen = folders.some((f) => f.path === folder) ? folder : ""; // its last task may be archived by now
  const inFolder = all.filter((x) => chosen === "" || x.workspace === chosen);
  const cli = settings?.backend === "claudeCode";
  const defaultModel = cli ? null : settings ? defaultModelOf(settings) : null; // the CLI picks its own default
  const actions: TaskActions = {
    onOpen: onOpenTask && ((task) => { clear(); setConfirming(false); onOpenTask(task); }),
    onContinue: onContinueInChat,
    onEdit: openForm,
    onStop: (task) => void act(task, () => taskStop(task.id)),
    onRun: (task) => void act(task, () => taskSubmit(task.id), t("tasks.notice.assigned")),
    onArchive: (task) => void act(task, () => taskArchive(task.id), t("tasks.notice.archived", { title: task.title })),
  };

  if (opened) {
    return (
      <TaskDetail
        key={opened.id} task={opened} defaultModel={defaultModel} cli={cli}
        busy={busy.has(opened.id)} actions={actions} notice={notice} error={error}
        onBack={() => { clear(); onCloseTask?.(); }}
      />
    );
  }

  const toolbar = (
    <div className="tasks-toolbar">
      <div className="tasks-filters" role="group" aria-label={t("tasks.filter.label")}>
        {(Object.keys(FILTERS) as TaskFilter[]).map((f) => (
          <button key={f} type="button" className="tasks-filter" aria-pressed={filter === f} onClick={() => setFilter(f)}>
            {t(FILTERS[f].label)} <span>{inFolder.filter((x) => matches(x, f)).length}</span>
          </button>
        ))}
      </div>
      <div className="tasks-tools">
        <label htmlFor={folderId}>{t("tasks.filter.folder")}</label>
        <select id={folderId} value={chosen} onChange={(e) => setFolder(e.target.value)}>
          <option value="">{t("tasks.filter.allFolders")}</option>
          {folders.map((f) => <option key={f.path} value={f.path} title={f.path}>{f.label}</option>)}
        </select>
        {!confirming && (
          <button ref={stopAllRef} type="button" className="btn btn-danger" disabled={active === 0} onClick={() => { clear(); setConfirming(true); }}>
            {t("tasks.stopAll")}
          </button>
        )}
      </div>
      {confirming && (
        <div
          className="tasks-confirm panel" role="group" aria-label={t("tasks.stopAll")}
          onKeyDown={(e) => { if (e.key === "Escape") setConfirming(false); }}
        >
          <p id="tasks-stop-question">{t("tasks.stopAll.confirm", { n: active })}</p>
          <button ref={keepRef} type="button" className="btn" aria-describedby="tasks-stop-question" onClick={() => setConfirming(false)}>
            {t("tasks.stopAll.no")}
          </button>
          <button type="button" className="btn btn-danger" disabled={stoppingAll || active === 0} onClick={() => void stopAll()}>
            {t("tasks.stopAll.yes", { n: active })}
          </button>
        </div>
      )}
    </div>
  );

  const board = () => {
    const cols = columns(inFolder.filter((x) => matches(x, filter)));
    const only = FILTERS[filter].column;
    // Drafts are not one of the three columns: they get their own block, when there are any.
    const shown = COLUMNS.filter(({ id }) => (only ? id === only : id !== "drafts" || cols.drafts.length > 0));
    const queued = cols.running.filter((x) => x.status === "queued").length;
    return (
      <div className={`tasks-cols${only ? " tasks-single" : ""}`}>
        {shown.map(({ id, title }) => (
          <section key={id} className={`tasks-col tasks-col-${id}`} aria-labelledby={`tasks-col-${id}`}>
            <h2 id={`tasks-col-${id}`}>{t(title)} <span className="tasks-count">{cols[id].length}</span></h2>
            {id === "running" && (
              <p className="muted">{queued > 0 ? t("tasks.queue.waiting", { n: queued }) : t("tasks.queue.idle")}</p>
            )}
            {cols[id].length === 0 ? <p className="muted tasks-none">{t("tasks.column.empty")}</p> : (
              <ul className="tasks-cards">
                {cols[id].map((task) => (
                  <TaskCard
                    key={task.id} task={task} defaultModel={defaultModel}
                    busy={busy.has(task.id) || stoppingAll} cli={cli} actions={actions}
                  />
                ))}
              </ul>
            )}
          </section>
        ))}
      </div>
    );
  };

  return (
    <section className="screen screen-fixed" aria-labelledby="tasks-title">
      <header className="screen-head">
        <h1 id="tasks-title">{t("tasks.title")}</h1>
        <button ref={newRef} type="button" className="btn btn-primary" onClick={() => openForm(null)}>{t("tasks.new")}</button>
      </header>
      {cli && <p className="notice notice-warn" role="note">{t("tasks.cliNotice")}</p>}
      {notifyDenied && <p className="notice notice-warn" role="note">{t("tasks.notifyDenied")}</p>}
      {notice && <p className="notice" role="status">{notice}</p>}
      {error && <TaskError error={error} />}
      {all.length > 0 && toolbar}
      <div ref={paneRef} className="tasks-pane" role="group" aria-label={t("tasks.pane")} tabIndex={0} data-page-scroll>
        <AsyncView
          load={load} isEmpty={(d) => d.length === 0}
          empty={
            <EmptyState action={<button type="button" className="btn btn-primary" onClick={() => openForm(null)}>{t("tasks.first")}</button>}>
              {t("tasks.empty")}
            </EmptyState>
          }
        >
          {board}
        </AsyncView>
      </div>
    </section>
  );
}
