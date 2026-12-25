import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { applyUndo, auditList } from "../api/commands";
import type { AuditAction, AuditEntry, CommandError } from "../api/types";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { Loading } from "../components/Loading";
import { MasterDetail } from "../components/MasterDetail";
import { t, toCommandError, type ViKey } from "../i18n/vi";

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


/** What an entry is about, for the icon and the filter. */
export type AuditCategory = "file" | "command" | "knowledge" | "web" | "proposal" | "other";
export const AUDIT_CATEGORIES: AuditCategory[] = ["file", "command", "knowledge", "web", "proposal", "other"];
const CATEGORY: Record<AuditAction, AuditCategory> = {
  apply: "file", apply_intent: "file", apply_failed: "file", undo: "file", agent_write: "file",
  agent_command: "command", agent_git: "command",
  agent_skill: "knowledge", agent_memory: "knowledge", skill_import: "knowledge",
  agent_fetch: "web", agent_search: "web",
  import: "proposal", reject: "proposal", acknowledge: "proposal",
  settings_change: "other", agent_denied: "other",
};
export const categoryOf = (a: AuditAction): AuditCategory => CATEGORY[a] ?? "other";

type ResultFilter = "all" | "ok" | "error";

const ICON_PATHS: Record<AuditCategory, ReactNode> = {
  file: <><path d="M4 1.8h5.2L12.2 4.8v9.4H4Z" /><path d="M9 1.8v3.2h3.2" /></>,
  command: <><path d="M2.2 3.2h11.6v9.6H2.2Z" /><path d="m4.8 6.2 2 1.8-2 1.8M8.4 10h2.8" /></>,
  knowledge: <><path d="M3 2.6h7.2a2 2 0 0 1 2 2v8.8H5a2 2 0 0 1-2-2Z" /><path d="M3 11.4a2 2 0 0 1 2-2h7.2" /></>,
  web: <><circle cx="8" cy="8" r="6" /><path d="M2 8h12M8 2c2 1.8 2 10.2 0 12M8 2c-2 1.8-2 10.2 0 12" /></>,
  proposal: <><path d="M2 9.2 3.8 3h8.4L14 9.2v3.6H2Z" /><path d="M2 9.2h3.6l.8 1.6h3.2l.8-1.6H14" /></>,
  other: <><path d="M2.5 4.5h7M12 4.5h1.5M2.5 11.5H4M6.5 11.5h7" /><circle cx="10.6" cy="4.5" r="1.4" /><circle cx="5.2" cy="11.5" r="1.4" /></>,
};

function CategoryIcon({ category }: { category: AuditCategory }) {
  return (
    <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" focusable="false" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round">
      {ICON_PATHS[category]}
    </svg>
  );
}

const pad = (n: number) => String(n).padStart(2, "0");
const dayKey = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const dayLabel = (d: Date, now: Date): string => {
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (dayKey(d) === dayKey(now)) return t("audit.today");
  if (dayKey(d) === dayKey(yesterday)) return t("audit.yesterday");
  return `${pad(d.getDate())}/${pad(d.getMonth() + 1)}/${d.getFullYear()}`;
};
/** Local time of an ISO timestamp; the raw text if it does not parse. */
const timeOf = (ts: string): string => {
  const d = new Date(ts);
  return Number.isNaN(d.getTime()) ? ts : `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
};
/** Last path segment and the folder before it ("\\" and "/" both count). */
export function splitPath(p: string): { name: string; dir: string } {
  const cut = Math.max(p.lastIndexOf("/"), p.lastIndexOf("\\"));
  return cut < 0 ? { name: p, dir: "" } : { name: p.slice(cut + 1) || p, dir: p.slice(0, cut) };
}

function ResultBadge({ result }: { result: AuditEntry["result"] }) {
  return (
    <span className={`badge badge-${result}`}>
      <span aria-hidden="true">{result === "ok" ? "✓ " : "✕ "}</span>
      {t(`audit.result.${result}`)}
    </span>
  );
}

const FIELDS: { key: keyof AuditEntry; label: ViKey; mono: boolean }[] = [
  { key: "actor", label: "audit.field.actor", mono: false },
  { key: "blockRef", label: "audit.field.block", mono: true },
  { key: "targetPath", label: "audit.field.target", mono: true },
  { key: "sourcePath", label: "audit.field.source", mono: true },
  { key: "backupPath", label: "audit.field.backup", mono: true },
  { key: "hashBefore", label: "audit.field.hashBefore", mono: true },
  { key: "hashAfter", label: "audit.field.hashAfter", mono: true },
  { key: "reason", label: "audit.field.reason", mono: false },
  { key: "errorCode", label: "audit.field.errorCode", mono: true },
];

export function AuditScreen() {
  const [items, setItems] = useState<AuditEntry[]>([]);
  const [total, setTotal] = useState(0);
  const [path, setPath] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<CommandError | null>(null);
  const [sel, setSel] = useState<AuditEntry | null>(null);
  const [open, setOpen] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [resultFilter, setResultFilter] = useState<ResultFilter>("all");
  const [category, setCategory] = useState<AuditCategory | "all">("all");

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
  const failed = useMemo(() => items.filter((a) => a.result === "error").length, [items]);

  // Entries stay in their loaded order, so `canUndoEntry` keeps using the index in the full list.
  const groups = useMemo(() => {
    const now = new Date();
    const out: { key: string; label: string; rows: { a: AuditEntry; i: number }[] }[] = [];
    items.forEach((a, i) => {
      if (resultFilter !== "all" && a.result !== resultFilter) return;
      if (category !== "all" && categoryOf(a.action) !== category) return;
      const d = new Date(a.ts);
      const valid = !Number.isNaN(d.getTime());
      const key = valid ? dayKey(d) : "?";
      let g = out[out.length - 1];
      if (!g || g.key !== key) {
        g = { key, label: valid ? dayLabel(d, now) : a.ts, rows: [] };
        out.push(g);
      }
      g.rows.push({ a, i });
    });
    return out;
  }, [items, resultFilter, category]);
  const shown = groups.reduce((n, g) => n + g.rows.length, 0);
  const filtered = resultFilter !== "all" || category !== "all";

  const chip = (active: boolean, label: string, onClick: () => void, key?: string) => (
    <button key={key} type="button" className={`audit-chip${active ? " audit-chip-on" : ""}`} aria-pressed={active} onClick={onClick}>{label}</button>
  );

  return (
    <section className="screen screen-fixed audit-screen" aria-labelledby="audit-title">
      <header className="screen-head">
        <h1 id="audit-title">{t("audit.title")}</h1>
        <button type="button" className="btn" onClick={() => void load(null, true)}>{t("common.refresh")}</button>
      </header>
      {error && <ErrorPanel error={error} onRetry={() => void load(null, true)} />}
      {note && <p className="notice" role="status">{note}</p>}
      {loading && items.length === 0 && !error && <Loading />}
      {!loading && !error && items.length === 0 && <EmptyState>{t("audit.empty")}</EmptyState>}
      {items.length > 0 && (
        <MasterDetail
          stack="narrow" open={open} onBack={() => setOpen(false)} backLabel={t("audit.back")} detailKey={sel?.id ?? null}
          listKey={`${resultFilter}/${category}`}
          toolbar={
            <div className="audit-toolbar">
              <p className="audit-summary muted wrap-any">
                {t("audit.total", { n: total })}
                {failed > 0 && <> · <span className="audit-failed">{t("audit.failedCount", { n: failed })}</span></>}
                {" · "}{t("audit.path", { v: path })}
              </p>
              <div className="audit-chips" role="group" aria-label={t("audit.filter.result")}>
                {chip(resultFilter === "all", t("audit.filter.all"), () => setResultFilter("all"))}
                {chip(resultFilter === "ok", t("audit.result.ok"), () => setResultFilter("ok"))}
                {chip(resultFilter === "error", t("audit.result.error"), () => setResultFilter("error"))}
              </div>
              <div className="audit-chips" role="group" aria-label={t("audit.filter.category")}>
                {chip(category === "all", t("audit.filter.allKinds"), () => setCategory("all"))}
                {AUDIT_CATEGORIES.map((c) => chip(category === c, t(`audit.cat.${c}`), () => setCategory(c), c))}
              </div>
              {filtered && <p className="muted" role="status">{t("audit.shown", { n: shown, m: items.length })}</p>}
            </div>
          }
          list={
            <>
              {shown === 0 && <EmptyState>{t("audit.noMatch")}</EmptyState>}
              {groups.map((g) => (
                <section key={g.key} className="audit-day" aria-label={g.label}>
                  <h2 className="audit-day-head">{g.label}</h2>
                  <ul className="audit-list" aria-label={t("audit.table")}>
                    {g.rows.map(({ a, i }) => {
                      const cat = categoryOf(a.action);
                      const target = a.targetPath ? splitPath(a.targetPath) : null;
                      return (
                        <li key={a.id} className={`audit-item audit-${a.result}`} aria-current={sel?.id === a.id ? "true" : undefined}>
                          <span className={`audit-ico audit-ico-${cat}`} title={t(`audit.cat.${cat}`)}><CategoryIcon category={cat} /></span>
                          <div className="audit-main">
                            <div className="audit-line">
                              <span className="audit-action">{t(`audit.action.${a.action}`)}</span>
                              <ResultBadge result={a.result} />
                              <time className="audit-time muted" dateTime={a.ts} title={a.ts}>{timeOf(a.ts)}</time>
                            </div>
                            {target && (
                              <p className="audit-target path" title={a.targetPath ?? undefined}>
                                <strong>{target.name}</strong>{target.dir && <span className="muted"> · {target.dir}</span>}
                              </p>
                            )}
                            {a.blockRef && <p className="audit-block muted">{t("audit.field.block")}: <span className="path">{a.blockRef}</span></p>}
                            {a.result === "error" && a.message && <p className="audit-err wrap-any">{a.message}</p>}
                          </div>
                          <div className="audit-actions">
                            <button type="button" className="btn btn-icon" title={t("audit.view")} aria-label={t("audit.view")} onClick={() => { setSel(a); setOpen(true); }}>
                              <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" focusable="false" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round"><path d="M1.2 8s2.4-4.6 6.8-4.6S14.8 8 14.8 8s-2.4 4.6-6.8 4.6S1.2 8 1.2 8Z" /><circle cx="8" cy="8" r="2.1" /></svg>
                            </button>
                            {canUndoEntry(items, i) && (
                              <button type="button" className="btn" onClick={() => void undo(a)}>{t("audit.undo")}</button>
                            )}
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              ))}
              {hasMore && (
                <button type="button" className="btn load-more" disabled={loading} onClick={() => void load(items[items.length - 1].id, false)}>
                  {t("common.loadMore")}
                </button>
              )}
            </>
          }
          detail={
            <>
              {!sel && <EmptyState>{t("audit.select")}</EmptyState>}
              {sel && (
                <div className="audit-detail">
                  <div className="audit-detail-head">
                    <span className={`audit-ico audit-ico-${categoryOf(sel.action)}`}><CategoryIcon category={categoryOf(sel.action)} /></span>
                    <div>
                      <h2>{t("audit.detail")}</h2>
                      <p className="audit-line"><span className="audit-action">{t(`audit.action.${sel.action}`)}</span> <ResultBadge result={sel.result} /></p>
                    </div>
                  </div>
                  {sel.message && <p className={sel.result === "error" ? "audit-err wrap-any" : "wrap-any"}>{sel.message}</p>}
                  <dl className="audit-kv">
                    <div className="audit-kv-row"><dt>{t("audit.field.time")}</dt><dd><time dateTime={sel.ts}>{sel.ts}</time></dd></div>
                    {FIELDS.map((f) => {
                      const v = sel[f.key];
                      return v ? <div key={f.key} className="audit-kv-row"><dt>{t(f.label)}</dt><dd className={f.mono ? "path" : undefined}>{String(v)}</dd></div> : null;
                    })}
                    <div className="audit-kv-row"><dt>{t("audit.field.id")}</dt><dd className="path">{sel.id}</dd></div>
                  </dl>
                </div>
              )}
            </>
          }
        />
      )}
    </section>
  );
}
