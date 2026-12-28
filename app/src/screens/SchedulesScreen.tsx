import { useId, useRef, useState } from "react";
import { scheduleArchive, scheduleRunNow, scheduleRunRead, scheduleRuns, scheduleSave, schedulesList } from "../api/commands";
import type { CommandError, ErrorCode, Schedule, ScheduleInput, ScheduleKind } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { GrowingTextarea } from "../components/GrowingTextarea";
import { MasterDetail } from "../components/MasterDetail";
import { PlainText } from "../components/PlainText";
import { Timestamp } from "../components/Timestamp";
import { useLoad } from "../hooks/useLoad";
import { errorText, t, toCommandError, vi, type ViKey } from "../i18n/vi";
import { parseRunError, type RunErrorReport } from "../state/runReport";
import "../styles/library.css";

export const INTERVAL_MIN = 5;
export const INTERVAL_MAX = 10080;
const TIME_RE = /^([01]\d|2[0-3]):[0-5]\d$/;

interface Draft { id: string | null; name: string; prompt: string; kind: ScheduleKind; every: string; dailyAt: string; enabled: boolean }

function toDraft(s: Schedule | null): Draft {
  return {
    id: s?.id ?? null, name: s?.name ?? "", prompt: s?.prompt ?? "", kind: s?.kind ?? "interval",
    every: String(s?.everyMinutes ?? 60), dailyAt: s?.dailyAt ?? "09:00", enabled: s?.enabled ?? true,
  };
}

export function validateDraft(d: Draft): ViKey[] {
  const errs: ViKey[] = [];
  if (d.name.trim() === "") errs.push("schedules.invalidName");
  if (d.prompt.trim() === "") errs.push("schedules.invalidPrompt");
  if (d.kind === "interval") {
    const n = Number(d.every);
    if (!/^\d+$/.test(d.every.trim()) || n < INTERVAL_MIN || n > INTERVAL_MAX) errs.push("schedules.invalidInterval");
  } else if (!TIME_RE.test(d.dailyAt)) {
    errs.push("schedules.invalidTime");
  }
  return errs;
}

function ScheduleForm({ initial, prompt, onSaved, onClean }: {
  initial: Schedule | null; prompt?: string; onSaved: () => void; onClean?: (clean: boolean) => void;
}) {
  const ids = { n: useId(), p: useId(), k: useId(), e: useId(), a: useId() };
  const [d, setD] = useState<Draft>(() => (initial === null && prompt ? { ...toDraft(null), prompt } : toDraft(initial)));
  const [tried, setTried] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  const [ok, setOk] = useState(false);
  const errs = validateDraft(d);
  // Tells the parent whether everything in the form is saved, also when it is edited while saving.
  const edits = useRef(0);
  const edited = () => { edits.current += 1; onClean?.(false); };
  const set = (p: Partial<Draft>) => { setD((x) => ({ ...x, ...p })); setOk(false); };

  const submit = async () => {
    setTried(true); setError(null); setOk(false);
    if (errs.length > 0) return;
    const input: ScheduleInput = {
      id: d.id, name: d.name.trim(), prompt: d.prompt, kind: d.kind,
      everyMinutes: d.kind === "interval" ? Number(d.every) : null,
      dailyAt: d.kind === "daily" ? d.dailyAt : null, enabled: d.enabled,
    };
    const saving = edits.current;
    try {
      const res = await scheduleSave(input);
      setD((x) => ({ ...x, id: res?.id ?? x.id }));
      setOk(true);
      if (edits.current === saving) onClean?.(true);
      onSaved();
    } catch (e) {
      setError(toCommandError(e));
    }
  };

  return (
    <form className="form" aria-label={t("schedules.formTitle")} noValidate onChange={edited} onSubmit={(e) => { e.preventDefault(); void submit(); }}>
      <div className="field">
        <label htmlFor={ids.n}>{t("schedules.name")}</label>
        <input id={ids.n} value={d.name} onChange={(e) => set({ name: e.target.value })} />
      </div>
      <div className="field">
        <label htmlFor={ids.p}>{t("schedules.prompt")}</label>
        <GrowingTextarea id={ids.p} className="lib-textarea short" value={d.prompt} onChange={(e) => set({ prompt: e.target.value })} />
      </div>
      <div className="field">
        <label htmlFor={ids.k}>{t("schedules.kind")}</label>
        <select id={ids.k} value={d.kind} onChange={(e) => set({ kind: e.target.value as ScheduleKind })}>
          <option value="interval">{t("schedules.kind.interval")}</option>
          <option value="daily">{t("schedules.kind.daily")}</option>
        </select>
      </div>
      {d.kind === "interval" ? (
        <div className="field">
          <label htmlFor={ids.e}>{t("schedules.everyMinutes")}</label>
          <input id={ids.e} inputMode="numeric" value={d.every} onChange={(e) => set({ every: e.target.value })} />
        </div>
      ) : (
        <div className="field">
          <label htmlFor={ids.a}>{t("schedules.dailyAt")}</label>
          <input id={ids.a} value={d.dailyAt} placeholder="HH:MM" onChange={(e) => set({ dailyAt: e.target.value })} />
        </div>
      )}
      <label className="check">
        <input type="checkbox" checked={d.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
        {t("schedules.enabled")}
      </label>
      <div className="sticky-foot">
        {tried && errs.map((k) => <p key={k} className="field-error" role="alert">{t(k)}</p>)}
        {ok && <p className="notice" role="status">{t("common.saved")}</p>}
        {error && <ErrorPanel error={error} />}
        <button type="submit" className="btn btn-primary">{t("schedules.save")}</button>
      </div>
    </form>
  );
}

function RunsPanel({ id }: { id: string }) {
  const load = useLoad(() => scheduleRuns(id), [id]);
  const [file, setFile] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  return (
    <div className="runs">
      <h2>{t("schedules.runs")}</h2>
      <MasterDetail
        open={open} onBack={() => setOpen(false)} backLabel={t("schedules.runsBack")}
        listLabel={t("schedules.runsPane")} detailLabel={t("schedules.resultPane")} detailKey={file}
        list={
          <AsyncView load={load} isEmpty={(d) => d.length === 0} empty={<EmptyState>{t("schedules.runsEmpty")}</EmptyState>}>
            {(runs) => (
              <ul className="list" aria-label={t("schedules.runs")}>
                {runs.map((r) => (
                  <li key={r.file}>
                    <button type="button" className="list-item" aria-current={file === r.file} onClick={() => { setFile(r.file); setOpen(true); }}>
                      <strong>{r.startedAt}{r.failed && <span className="chip chip-failed"><span aria-hidden="true">✕ </span>{t("schedules.run.failed")}</span>}</strong>
                      {!r.failed && <span className="muted">{t("common.bytes", { n: r.sizeBytes })}</span>}
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </AsyncView>
        }
        detail={file ? <RunViewer key={file} id={id} file={file} /> : <p className="muted">{t("schedules.selectRun")}</p>}
      />
    </div>
  );
}

/** What a failed run says: the error in plain words, the message, the provider's own detail, and what to do about it. */
function RunError({ report }: { report: RunErrorReport }) {
  const code = report.code as ErrorCode;
  const fixKey = `schedules.error.fix.${report.code}` as ViKey;
  return (
    <article className="run-error" aria-label={t("schedules.error.title")}>
      <h3>{t("schedules.error.title")}</h3>
      <h4>{t("schedules.error.what")}</h4>
      <p><strong>{report.code}</strong>: {errorText(code)}</p>
      <h4>{t("schedules.error.message")}</h4>
      <p>{report.message}</p>
      <h4>{t("schedules.error.detail")}</h4>
      {report.detail ? <PlainText text={report.detail} label={t("schedules.error.detail")} /> : <p className="muted">{t("schedules.error.noDetail")}</p>}
      <h4>{t("schedules.error.fix")}</h4>
      <p>{fixKey in vi ? t(fixKey) : t("schedules.error.fix.other")}</p>
    </article>
  );
}

function RunViewer({ id, file }: { id: string; file: string }) {
  const load = useLoad(() => scheduleRunRead(id, file), [id, file]);
  return (
    <AsyncView load={load} isEmpty={() => false} empty={null}>
      {(text) => {
        const report = parseRunError(text);
        return report ? <RunError report={report} /> : <PlainText text={text} label={t("schedules.viewer")} />;
      }}
    </AsyncView>
  );
}

function ruleText(s: Schedule): string {
  return s.kind === "interval"
    ? t("schedules.every", { n: s.everyMinutes ?? 0 })
    : t("schedules.at", { time: s.dailyAt ?? "" });
}

/** `prefill`: open a new schedule with this prompt already written. */
export function SchedulesScreen({ prefill }: { prefill?: string } = {}) {
  const load = useLoad(schedulesList, []);
  const [editing, setEditing] = useState<Schedule | "new" | null>(prefill ? "new" : null);
  // `seq` makes each opening load the runs again.
  const [runsFor, setRunsFor] = useState<{ id: string; seq: number } | null>(null);
  const [view, setView] = useState<"form" | "runs">("form");
  const [open, setOpen] = useState(Boolean(prefill));
  const [newId, setNewId] = useState(0);
  const newSaved = useRef(false);
  const [notice, setNotice] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);

  const runNow = async (id: string) => {
    setError(null); setNotice(false);
    try {
      await scheduleRunNow(id);
      setNotice(true);
      load.reload();
    } catch (e) {
      setError(toCommandError(e));
    }
  };

  const [deleting, setDeleting] = useState<string | null>(null);
  const [deleted, setDeleted] = useState<string | null>(null);
  const remove = async (s: Schedule) => {
    setError(null); setNotice(false); setDeleted(null);
    try {
      await scheduleArchive(s.id);
      setDeleting(null);
      setDeleted(s.name);
      // What was open for the deleted schedule closes.
      if (editing !== null && editing !== "new" && editing.id === s.id) { setEditing(null); setOpen(false); }
      if (runsFor?.id === s.id) { setRunsFor(null); setOpen(false); }
      load.reload();
    } catch (e) {
      setDeleting(null);
      setError(toCommandError(e));
    }
  };

  const edit = (s: Schedule | "new") => {
    // A form that was saved is done: the next "new" starts empty.
    if (s === "new" && newSaved.current) { newSaved.current = false; setNewId((n) => n + 1); }
    setEditing(s); setView("form"); setOpen(true);
  };
  const showRuns = (id: string) => {
    setRunsFor((r) => ({ id, seq: (r?.seq ?? 0) + 1 })); setView("runs"); setOpen(true);
  };

  return (
    <section className="screen screen-fixed" aria-labelledby="schedules-title">
      <header className="screen-head"><h1 id="schedules-title">{t("schedules.title")}</h1></header>
      {notice && <p className="notice" role="status">{t("schedules.started")}</p>}
      {deleted !== null && <p className="notice" role="status">{t("schedules.deleted", { n: deleted })}</p>}
      {error && <ErrorPanel error={error} />}
      <MasterDetail
        stack="always" bare={view === "runs"}
        open={open} onBack={() => setOpen(false)} backLabel={t("schedules.back")}
        detailKey={view === "runs" ? `runs-${runsFor?.seq}` : editing === "new" ? `new-${newId}` : (editing?.id ?? null)}
        toolbar={
          <>
            <p className="notice" role="note">{t("schedules.intro")}</p>
            <div className="lib-toolbar">
              <button type="button" className="btn" onClick={() => edit("new")}>{t("schedules.new")}</button>
            </div>
          </>
        }
        list={
          <AsyncView load={load} isEmpty={(d) => d.length === 0} empty={<EmptyState>{t("schedules.empty")}</EmptyState>}>
            {(items) => (
              <table className="table" aria-label={t("schedules.table")}>
                <thead>
                  <tr>
                    <th scope="col">{t("schedules.col.name")}</th>
                    <th scope="col">{t("schedules.col.schedule")}</th>
                    <th scope="col">{t("common.enabled")}</th>
                    <th scope="col">{t("schedules.col.last")}</th>
                    <th scope="col">{t("schedules.col.next")}</th>
                    <th scope="col">{t("schedules.col.status")}</th>
                  </tr>
                </thead>
                {/* Two rows per schedule: its data, then its actions and last error over the full width. */}
                {items.map((s) => (
                  <tbody key={s.id}>
                    <tr className="row-main">
                      <th scope="row" rowSpan={2}>{s.name}</th>
                      <td>{ruleText(s)}</td>
                      <td>{s.enabled ? t("common.yes") : t("common.no")}</td>
                      <td>{s.lastRunAt ? <Timestamp value={s.lastRunAt} /> : t("common.none")}</td>
                      <td>{s.nextRunAt ? <Timestamp value={s.nextRunAt} /> : t("common.none")}</td>
                      <td>
                        {s.lastStatus ? t(s.lastStatus === "ok" ? "schedules.status.ok" : "schedules.status.error") : t("schedules.status.none")}
                      </td>
                    </tr>
                    <tr>
                      <td colSpan={5}>
                        {s.lastError && <div className="muted row-error">{t("schedules.lastError", { e: s.lastError })}</div>}
                        <div className="lib-row-actions">
                          <button type="button" className="btn" aria-label={`${t("common.edit")} ${s.name}`} onClick={() => edit(s)}>{t("common.edit")}</button>
                          <button type="button" className="btn" aria-label={`${t("schedules.runNow")} ${s.name}`} onClick={() => void runNow(s.id)}>{t("schedules.runNow")}</button>
                          <button type="button" className="btn" aria-label={`${t("schedules.viewRuns")} ${s.name}`} onClick={() => showRuns(s.id)}>{t("schedules.viewRuns")}</button>
                          {deleting !== s.id && (
                            <button type="button" className="btn btn-danger" aria-label={`${t("schedules.delete")} ${s.name}`} onClick={() => { setDeleting(s.id); setDeleted(null); }}>{t("schedules.delete")}</button>
                          )}
                        </div>
                        <div className="lib-row-actions">
                          {deleting === s.id && (
                            <div role="group" aria-label={`${t("schedules.delete")} ${s.name}`} className="skill-delete-ask">
                              <p>{t("schedules.deleteAsk", { n: s.name })}</p>
                              <button type="button" className="btn btn-danger" onClick={() => void remove(s)}>{t("schedules.deleteYes")}</button>
                              <button type="button" className="btn" autoFocus onClick={() => setDeleting(null)}>{t("schedules.deleteCancel")}</button>
                            </div>
                          )}
                        </div>
                      </td>
                    </tr>
                  </tbody>
                ))}
              </table>
            )}
          </AsyncView>
        }
        detail={
          <>
            {editing !== null && (
              // Stays mounted behind the results, so that unsaved text is not lost.
              <div hidden={view !== "form"}>
                <ScheduleForm
              prompt={newId === 0 ? prefill : undefined}
                  key={editing === "new" ? `new-${newId}` : editing.id}
                  initial={editing === "new" ? null : editing}
                  onClean={(c) => { if (editing === "new") newSaved.current = c; }}
                  onSaved={() => load.reload()}
                />
              </div>
            )}
            {view === "runs" && runsFor && <RunsPanel key={runsFor.seq} id={runsFor.id} />}
          </>
        }
      />
    </section>
  );
}
