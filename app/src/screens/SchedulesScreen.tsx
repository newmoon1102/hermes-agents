import { useId, useState } from "react";
import { scheduleRunNow, scheduleRunRead, scheduleRuns, scheduleSave, schedulesList } from "../api/commands";
import type { CommandError, Schedule, ScheduleInput, ScheduleKind } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { PlainText } from "../components/PlainText";
import { useLoad } from "../hooks/useLoad";
import { t, toCommandError, type ViKey } from "../i18n/vi";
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

function ScheduleForm({ initial, onSaved }: { initial: Schedule | null; onSaved: () => void }) {
  const ids = { n: useId(), p: useId(), k: useId(), e: useId(), a: useId() };
  const [d, setD] = useState<Draft>(() => toDraft(initial));
  const [tried, setTried] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  const [ok, setOk] = useState(false);
  const errs = validateDraft(d);
  const set = (p: Partial<Draft>) => { setD((x) => ({ ...x, ...p })); setOk(false); };

  const submit = async () => {
    setTried(true); setError(null); setOk(false);
    if (errs.length > 0) return;
    const input: ScheduleInput = {
      id: d.id, name: d.name.trim(), prompt: d.prompt, kind: d.kind,
      everyMinutes: d.kind === "interval" ? Number(d.every) : null,
      dailyAt: d.kind === "daily" ? d.dailyAt : null, enabled: d.enabled,
    };
    try {
      const res = await scheduleSave(input);
      setD((x) => ({ ...x, id: res?.id ?? x.id }));
      setOk(true);
      onSaved();
    } catch (e) {
      setError(toCommandError(e));
    }
  };

  return (
    <form className="form" aria-label={t("schedules.formTitle")} noValidate onSubmit={(e) => { e.preventDefault(); void submit(); }}>
      <div className="field">
        <label htmlFor={ids.n}>{t("schedules.name")}</label>
        <input id={ids.n} value={d.name} onChange={(e) => set({ name: e.target.value })} />
      </div>
      <div className="field">
        <label htmlFor={ids.p}>{t("schedules.prompt")}</label>
        <textarea id={ids.p} className="lib-textarea short" value={d.prompt} onChange={(e) => set({ prompt: e.target.value })} />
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
      {tried && errs.map((k) => <p key={k} className="field-error" role="alert">{t(k)}</p>)}
      {ok && <p className="notice" role="status">{t("common.saved")}</p>}
      {error && <ErrorPanel error={error} />}
      <div className="lib-actions">
        <button type="submit" className="btn btn-primary">{t("schedules.save")}</button>
      </div>
    </form>
  );
}

function RunsPanel({ id }: { id: string }) {
  const load = useLoad(() => scheduleRuns(id), [id]);
  const [file, setFile] = useState<string | null>(null);
  return (
    <div>
      <h2>{t("schedules.runs")}</h2>
      <AsyncView load={load} isEmpty={(d) => d.length === 0} empty={<EmptyState>{t("schedules.runsEmpty")}</EmptyState>}>
        {(runs) => (
          <ul className="list" aria-label={t("schedules.runs")}>
            {runs.map((r) => (
              <li key={r.file}>
                <button type="button" className="list-item" aria-current={file === r.file} onClick={() => setFile(r.file)}>
                  <strong>{r.startedAt}</strong>
                  <span className="muted">{t("common.bytes", { n: r.sizeBytes })}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </AsyncView>
      {file ? <RunViewer key={file} id={id} file={file} /> : <p className="muted">{t("schedules.selectRun")}</p>}
    </div>
  );
}

function RunViewer({ id, file }: { id: string; file: string }) {
  const load = useLoad(() => scheduleRunRead(id, file), [id, file]);
  return (
    <AsyncView load={load} isEmpty={() => false} empty={null}>
      {(text) => <PlainText text={text} label={t("schedules.viewer")} />}
    </AsyncView>
  );
}

function ruleText(s: Schedule): string {
  return s.kind === "interval"
    ? t("schedules.every", { n: s.everyMinutes ?? 0 })
    : t("schedules.at", { time: s.dailyAt ?? "" });
}

export function SchedulesScreen() {
  const load = useLoad(schedulesList, []);
  const [editing, setEditing] = useState<Schedule | "new" | null>(null);
  const [runsFor, setRunsFor] = useState<string | null>(null);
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

  return (
    <section className="screen" aria-labelledby="schedules-title">
      <header className="screen-head"><h1 id="schedules-title">{t("schedules.title")}</h1></header>
      <p className="notice" role="note">{t("schedules.intro")}</p>
      <div className="lib-toolbar">
        <button type="button" className="btn" onClick={() => setEditing("new")}>{t("schedules.new")}</button>
      </div>
      {notice && <p className="notice" role="status">{t("schedules.started")}</p>}
      {error && <ErrorPanel error={error} />}
      <AsyncView load={load} isEmpty={(d) => d.length === 0} empty={<EmptyState>{t("schedules.empty")}</EmptyState>}>
        {(items) => (
          <div className="table-wrap">
            <table className="table" aria-label={t("schedules.table")}>
              <thead>
                <tr>
                  <th scope="col">{t("schedules.col.name")}</th>
                  <th scope="col">{t("schedules.col.schedule")}</th>
                  <th scope="col">{t("common.enabled")}</th>
                  <th scope="col">{t("schedules.col.last")}</th>
                  <th scope="col">{t("schedules.col.next")}</th>
                  <th scope="col">{t("schedules.col.status")}</th>
                  <th scope="col"><span className="visually-hidden">{t("common.edit")}</span></th>
                </tr>
              </thead>
              <tbody>
                {items.map((s) => (
                  <tr key={s.id}>
                    <th scope="row">{s.name}</th>
                    <td>{ruleText(s)}</td>
                    <td>{s.enabled ? t("common.yes") : t("common.no")}</td>
                    <td>{s.lastRunAt ?? t("common.none")}</td>
                    <td>{s.nextRunAt ?? t("common.none")}</td>
                    <td>
                      {s.lastStatus ? t(s.lastStatus === "ok" ? "schedules.status.ok" : "schedules.status.error") : t("schedules.status.none")}
                      {s.lastError && <div className="muted">{t("schedules.lastError", { e: s.lastError })}</div>}
                    </td>
                    <td>
                      <div className="lib-row-actions">
                        <button type="button" className="btn" aria-label={`${t("common.edit")} ${s.name}`} onClick={() => setEditing(s)}>{t("common.edit")}</button>
                        <button type="button" className="btn" aria-label={`${t("schedules.runNow")} ${s.name}`} onClick={() => void runNow(s.id)}>{t("schedules.runNow")}</button>
                        <button type="button" className="btn" aria-label={`${t("schedules.viewRuns")} ${s.name}`} onClick={() => setRunsFor(s.id)}>{t("schedules.viewRuns")}</button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </AsyncView>
      {editing !== null && (
        <div className="panel">
          <ScheduleForm
            key={editing === "new" ? "new" : editing.id}
            initial={editing === "new" ? null : editing}
            onSaved={() => load.reload()}
          />
        </div>
      )}
      {runsFor && <div className="panel"><RunsPanel key={runsFor} id={runsFor} /></div>}
    </section>
  );
}
