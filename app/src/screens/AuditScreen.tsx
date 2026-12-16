import { useCallback, useEffect, useState } from "react";
import { applyUndo, auditList } from "../api/commands";
import type { AuditEntry, CommandError } from "../api/types";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { Loading } from "../components/Loading";
import { t, toCommandError } from "../i18n/vi";

const PAGE = 50;

/**
 * Undo is offered for a successful `apply`, and for a successful `apply_intent` whose outcome was
 * never recorded (audit write failed after the file was written). `items` is newest first, so
 * "later" entries for the same block are the ones before `index`.
 */
export function canUndoEntry(items: AuditEntry[], index: number): boolean {
  const a = items[index];
  if (a.result !== "ok") return false;
  if (a.action === "apply") return true;
  if (a.action !== "apply_intent" || !a.blockRef) return false;
  return !items.slice(0, index).some(
    (e) => e.blockRef === a.blockRef && ["apply", "apply_failed", "apply_intent", "undo"].includes(e.action),
  );
}

export function AuditScreen() {
  const [items, setItems] = useState<AuditEntry[]>([]);
  const [total, setTotal] = useState(0);
  const [path, setPath] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<CommandError | null>(null);
  const [sel, setSel] = useState<AuditEntry | null>(null);
  const [note, setNote] = useState<string | null>(null);

  const load = useCallback(async (before: string | null, replace: boolean) => {
    setLoading(true);
    setError(null);
    try {
      const page = await auditList(PAGE, before);
      setItems((cur) => (replace ? page.items : [...cur, ...page.items]));
      setTotal(page.total);
      setPath(page.path);
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load(null, true);
  }, [load]);

  const undo = async (entry: AuditEntry) => {
    setNote(null);
    try {
      await applyUndo(entry.id);
      setNote(t("audit.undone"));
      await load(null, true);
    } catch (e) {
      setError(toCommandError(e));
    }
  };

  const hasMore = items.length < total && items.length > 0;

  return (
    <section className="screen" aria-labelledby="audit-title">
      <header className="screen-head">
        <h1 id="audit-title">{t("audit.title")}</h1>
        <button type="button" className="btn" onClick={() => void load(null, true)}>{t("common.refresh")}</button>
      </header>
      {error && <ErrorPanel error={error} onRetry={() => void load(null, true)} />}
      {note && <p className="notice" role="status">{note}</p>}
      {loading && items.length === 0 && !error && <Loading />}
      {!loading && !error && items.length === 0 && <EmptyState>{t("audit.empty")}</EmptyState>}
      {items.length > 0 && (
        <div className="split">
          <div className="split-list wide">
            <p className="muted">{t("audit.total", { n: total })} · {t("audit.path", { v: path })}</p>
            <div className="table-wrap">
              <table className="table" aria-label={t("audit.table")}>
                <thead>
                  <tr>
                    <th scope="col">{t("audit.col.ts")}</th>
                    <th scope="col">{t("audit.col.action")}</th>
                    <th scope="col">{t("audit.col.block")}</th>
                    <th scope="col">{t("audit.col.target")}</th>
                    <th scope="col">{t("audit.col.result")}</th>
                    <th scope="col"><span className="visually-hidden">{t("audit.view")}</span></th>
                  </tr>
                </thead>
                <tbody>
                  {items.map((a) => (
                    <tr key={a.id} aria-selected={sel?.id === a.id}>
                      <td>{a.ts}</td>
                      <td>{t(`audit.action.${a.action}`)}</td>
                      <td>{a.blockRef ?? ""}</td>
                      <td className="path">{a.targetPath ?? ""}</td>
                      <td>
                        <span className={`badge badge-${a.result}`}>
                          <span aria-hidden="true">{a.result === "ok" ? "✓ " : "✕ "}</span>
                          {t(`audit.result.${a.result}`)}
                        </span>
                      </td>
                      <td>
                        <button type="button" className="btn" onClick={() => setSel(a)}>{t("audit.view")}</button>
                        {canUndoEntry(items, items.indexOf(a)) && (
                          <button type="button" className="btn" onClick={() => void undo(a)}>{t("audit.undo")}</button>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            {hasMore && (
              <button type="button" className="btn" disabled={loading} onClick={() => void load(items[items.length - 1].id, false)}>
                {t("common.loadMore")}
              </button>
            )}
          </div>
          <div className="split-detail" aria-label={t("audit.detail")}>
            {!sel && <EmptyState>{t("audit.select")}</EmptyState>}
            {sel && (
              <dl className="kv">
                <dt>{t("audit.detail")}</dt>
                <dd>{sel.id}</dd>
                <dd>{t("audit.actor", { v: sel.actor })}</dd>
                {sel.sourcePath && <dd>{t("audit.source", { v: sel.sourcePath })}</dd>}
                {sel.hashBefore && <dd className="path">{t("audit.hashBefore", { v: sel.hashBefore })}</dd>}
                {sel.hashAfter && <dd className="path">{t("audit.hashAfter", { v: sel.hashAfter })}</dd>}
                {sel.backupPath && <dd className="path">{t("audit.backup", { v: sel.backupPath })}</dd>}
                {sel.reason && <dd>{t("audit.reason", { v: sel.reason })}</dd>}
                {sel.message && <dd>{t("audit.message", { v: sel.message })}</dd>}
              </dl>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
