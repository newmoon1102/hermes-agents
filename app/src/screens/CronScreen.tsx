import { useState } from "react";
import { cronList, cronOutputs, hermesFileRead } from "../api/commands";
import type { CronJob, FileEntry } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { Loading } from "../components/Loading";
import { PlainText } from "../components/PlainText";
import { useLoad } from "../hooks/useLoad";
import { t } from "../i18n/vi";

/** Output paths from the backend may be relative to the job output dir; make them relative to HERMES_HOME. */
export function outputPath(jobId: string, relPath: string): string {
  return relPath.startsWith("cron/") ? relPath : `cron/output/${jobId}/${relPath}`;
}

export function CronScreen() {
  const list = useLoad(cronList, []);
  const [job, setJob] = useState<CronJob | null>(null);
  const [out, setOut] = useState<FileEntry | null>(null);
  const outputs = useLoad(() => (job ? cronOutputs(job.id) : Promise.resolve([] as FileEntry[])), [job?.id]);
  const content = useLoad(
    () => (job && out ? hermesFileRead(outputPath(job.id, out.relPath)) : Promise.resolve(null)),
    [job?.id, out?.relPath],
  );

  return (
    <section className="screen" aria-labelledby="cron-title">
      <header className="screen-head"><h1 id="cron-title">{t("cron.title")}</h1></header>
      <AsyncView
        load={list}
        isEmpty={(d) => d.items.length === 0}
        empty={<EmptyState>{t("cron.empty")}</EmptyState>}
      >
        {(d) => (
          <>
            {d.warnings.map((w, i) => <p key={i} className="muted">{w}</p>)}
            <div className="table-wrap">
              <table className="table" aria-label={t("cron.table")}>
                <thead>
                  <tr>
                    <th scope="col">{t("cron.col.name")}</th>
                    <th scope="col">{t("cron.col.schedule")}</th>
                    <th scope="col">{t("cron.col.enabled")}</th>
                    <th scope="col">{t("cron.col.last")}</th>
                    <th scope="col">{t("cron.col.next")}</th>
                    <th scope="col">{t("cron.col.source")}</th>
                    <th scope="col"><span className="visually-hidden">{t("cron.viewOutputs")}</span></th>
                  </tr>
                </thead>
                <tbody>
                  {d.items.map((j) => (
                    <tr key={j.id} aria-selected={job?.id === j.id}>
                      <th scope="row">{j.name ?? t("cron.unnamed")}</th>
                      <td><code>{j.schedule ?? ""}</code></td>
                      <td>
                        {j.enabled === null ? t("common.unknown") : j.enabled ? t("cron.enabled") : t("cron.disabled")}
                      </td>
                      <td>{j.lastRunAt ?? ""}</td>
                      <td>{j.nextRunAt ?? ""}</td>
                      <td><span className="badge">{t(`common.source.${d.dataSource}`)}</span></td>
                      <td>
                        <button type="button" className="btn" onClick={() => { setJob(j); setOut(null); }}>
                          {t("cron.viewOutputs")}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            {job && (
              <div className="split">
                <div className="split-list">
                  <h2>{t("cron.outputs", { job: job.name ?? job.id })}</h2>
                  {outputs.status === "loading" && <Loading />}
                  {outputs.status === "error" && <ErrorPanel error={outputs.error} onRetry={outputs.reload} />}
                  {outputs.status === "ready" && outputs.data.length === 0 && <EmptyState>{t("cron.outputsEmpty")}</EmptyState>}
                  {outputs.status === "ready" && (
                    <ul className="list">
                      {outputs.data.map((o) => (
                        <li key={o.relPath}>
                          <button type="button" className="list-item" aria-current={out?.relPath === o.relPath ? "true" : undefined} onClick={() => setOut(o)}>
                            <strong>{o.relPath}</strong>
                            <span className="muted">{o.modifiedAt ?? ""}</span>
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
                <div className="split-detail" aria-label={t("cron.viewer")}>
                  {!out && <EmptyState>{t("cron.selectOutput")}</EmptyState>}
                  {out && content.status === "loading" && <Loading />}
                  {out && content.status === "error" && <ErrorPanel error={content.error} onRetry={content.reload} />}
                  {out && content.status === "ready" && content.data && <PlainText text={content.data.content} label={t("cron.viewer")} />}
                </div>
              </div>
            )}
          </>
        )}
      </AsyncView>
    </section>
  );
}
