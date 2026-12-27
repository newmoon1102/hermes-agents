import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import {
  applyUndo, auditList, proposalApprove, proposalDocGet, proposalPreview,
  proposalReject, proposalsImport, proposalsList,
} from "../api/commands";
import type { CommandError, OldSpec, ProposalBlock, ProposalDocument } from "../api/types";
import { DiffView } from "../components/DiffView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { Loading } from "../components/Loading";
import { MasterDetail } from "../components/MasterDetail";
import { PlainText } from "../components/PlainText";
import { errorText, t, toCommandError, type ViKey } from "../i18n/vi";
import {
  approveDecision, approveLabelKey, backupNamePattern, blockSummary, canApproveStatus, canRejectStatus, findBlock,
  historyItems, inboxItems, initialInbox, inboxReducer, isCurator, isOpenStatus, openCount, STATUS_FILTERS, type InboxItem, type StatusFilter,
} from "../state/inbox";

const STATUS_ICON: Record<string, string> = {
  pending: "○", invalid: "✕", applied: "✓", acknowledged: "✓", rejected: "–", failed: "✕", undone: "↺",
};

function oldText(old: OldSpec | null): string | null {
  if (!old) return null;
  switch (old.kind) {
    case "exact": return old.text;
    case "sectionAfter": return t("inbox.old.sectionAfter", { heading: old.heading });
    case "newEntry": return t("inbox.old.newEntry");
    case "newFile": return t("inbox.old.newFile");
  }
}

function groupByDoc(items: InboxItem[]): [ProposalDocument, InboxItem[]][] {
  const out: [ProposalDocument, InboxItem[]][] = [];
  for (const it of items) {
    const last = out[out.length - 1];
    if (last && last[0].docId === it.doc.docId) last[1].push(it);
    else out.push([it.doc, [it]]);
  }
  return out;
}

function Field({ label, value }: { label: string; value: string | null }) {
  if (value === null || value === "") return null;
  return (
    <div className="field-block">
      <h4>{label}</h4>
      <PlainText text={value} />
    </div>
  );
}

/** The last two parts of a path ("rpa-bd-dd-jp/SKILL.md"): enough to tell skills apart, short enough for a card. */
const shortPath = (p: string) => {
  const parts = p.split(/[\\/]/).filter(Boolean);
  return parts.length > 2 ? `…/${parts.slice(-2).join("/")}` : p;
};

/** One proposal in a list: what it is, where it goes, what it is about, which document, and where it stands. */
function BlockCard({ item, current, onSelect }: { item: InboxItem; current: boolean; onSelect: () => void }) {
  const { block: b, doc } = item;
  const where = b.target ?? b.qualifier ?? "";
  return (
    <li>
      <button type="button" className="list-item inbox-card" aria-current={current ? "true" : undefined} onClick={onSelect}>
        <span className="inbox-card-top">
          <strong>{b.kind ? t(`inbox.kind.${b.kind}` as ViKey) : t("inbox.kind.unknown")}</strong>
          <span className={`chip chip-${b.status}`}>
            <span aria-hidden="true">{STATUS_ICON[b.status]} </span>
            {t(`inbox.status.${b.status}`)}
          </span>
        </span>
        {where && <span className="inbox-card-where" title={where}>{shortPath(where)}</span>}
        <span className="muted inbox-card-sum">{blockSummary(b)}</span>
        <span className="muted inbox-card-meta">{doc.title} · {b.blockId}</span>
      </button>
    </li>
  );
}

type Tab = "open" | "history";

export function InboxScreen({ onOpenCount }: { onOpenCount?: (n: number) => void } = {}) {
  const [state, dispatch] = useReducer(inboxReducer, initialInbox);
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<CommandError | null>(null);
  const [error, setError] = useState<CommandError | null>(null);
  const [tab, setTab] = useState<Tab>("open");
  const [query, setQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [importing, setImporting] = useState(false);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<CommandError | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [working, setWorking] = useState(false);
  const [reason, setReason] = useState("");
  const [message, setMessage] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  // Counts outcomes (message or error): each one is shown at the top of the detail.
  const [outcome, setOutcome] = useState(0);
  const dialogRef = useRef<HTMLDivElement>(null);
  const bgRef = useRef<HTMLElement>(null);
  const triggerRef = useRef<HTMLElement | null>(null);
  const wasOpen = useRef(false);

  const items = inboxItems(state);
  const selected = findBlock(state, state.selectedRef);
  const block: ProposalBlock | null = selected?.block ?? null;
  const openItems = items.filter((i) => isOpenStatus(i.block.status));
  const haystack = (i: InboxItem) =>
    [i.doc.title, i.block.blockId, i.block.kind ? t(`inbox.kind.${i.block.kind}` as ViKey) : i.block.kindRaw, t(`inbox.status.${i.block.status}`),
      i.block.target, i.block.qualifier, i.block.signal, i.block.newText, ...i.block.fields.map((f) => f.value)].filter(Boolean).join(" ");
  const history = historyItems(items, query, statusFilter, haystack);
  const handledCount = items.length - openItems.length;

  const loadList = useCallback(async () => {
    setListLoading(true);
    setListError(null);
    try {
      const docs = await proposalsList();
      dispatch({ type: "setDocs", docs });
      // The main view lists the proposals of every document, so each one is read (a few small files).
      const read = await Promise.allSettled(docs.map((d) => proposalDocGet(d.docId)));
      dispatch({ type: "loadedDocs", docs: read.flatMap((r) => (r.status === "fulfilled" ? [r.value] : [])) });
      const failed = read.find((r) => r.status === "rejected");
      if (failed && failed.status === "rejected") setListError(toCommandError(failed.reason));
    } catch (e) {
      setListError(toCommandError(e));
    } finally {
      setListLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadList();
  }, [loadList]);

  // The badge beside "Hộp đề xuất" in the sidebar follows what is listed here (after the first read, then each decision or import).
  useEffect(() => {
    if (!listLoading && !listError) onOpenCount?.(openCount(state.docs));
  }, [state.docs, listLoading, listError, onOpenCount]);

  useEffect(() => {
    if (message !== null || error !== null) setOutcome((n) => n + 1);
  }, [message, error]);

  // Modal behaviour: background is inert while open, focus moves into the dialog
  // and returns to the trigger on close.
  useEffect(() => {
    const bg = bgRef.current;
    if (confirming) {
      wasOpen.current = true;
      bg?.setAttribute("inert", "");
      bg?.setAttribute("aria-hidden", "true");
      dialogRef.current?.focus();
    } else if (wasOpen.current) {
      wasOpen.current = false;
      bg?.removeAttribute("inert");
      bg?.removeAttribute("aria-hidden");
      const trigger = triggerRef.current;
      if (trigger && trigger.isConnected) trigger.focus();
    }
  }, [confirming]);

  const onDialogKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      setConfirming(false);
      return;
    }
    if (e.key !== "Tab") return;
    const root = dialogRef.current;
    if (!root) return;
    const items = Array.from(root.querySelectorAll<HTMLElement>("button:not([disabled]), input:not([disabled]), [href]"));
    if (items.length === 0) {
      e.preventDefault();
      root.focus();
      return;
    }
    const first = items[0];
    const last = items[items.length - 1];
    const active = document.activeElement;
    if (e.shiftKey && (active === first || active === root || !root.contains(active))) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && (active === last || !root.contains(active))) {
      e.preventDefault();
      first.focus();
    }
  };

  const loadPreview = useCallback(async (b: ProposalBlock) => {
    setPreviewLoading(true);
    setPreviewError(null);
    try {
      dispatch({ type: "previewLoaded", preview: await proposalPreview(b.blockRef) });
    } catch (e) {
      setPreviewError(toCommandError(e));
    } finally {
      setPreviewLoading(false);
    }
  }, []);

  const doImport = async () => {
    setImporting(true);
    setError(null);
    setMessage(null);
    try {
      const doc = await proposalsImport(null);
      if (doc) {
        dispatch({ type: "imported", doc });
        setTab("open");
        setOpen(false);
      }
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setImporting(false);
    }
  };

  const selectBlock = (b: ProposalBlock) => {
    setConfirming(false);
    setMessage(null);
    setError(null);
    setPreviewError(null);
    setReason("");
    dispatch({ type: "select", blockRef: b.blockRef });
    setOpen(true);
    if (!isCurator(b) && canApproveStatus(b.status) && b.applicable) void loadPreview(b);
  };

  const decision = block ? approveDecision(block, state.preview) : null;

  const doApprove = async () => {
    if (!block || !decision?.allowed) return;
    setWorking(true);
    setError(null);
    try {
      const result = await proposalApprove(block.blockRef, state.preview?.hashBefore ?? null);
      dispatch({ type: "approved", result });
      setConfirming(false);
      setMessage(
        result.status === "acknowledged"
          ? t("inbox.result.acknowledged")
          : t("inbox.result.applied", { backup: result.backupPath ?? t("inbox.result.noBackup") }),
      );
    } catch (e) {
      const err = toCommandError(e);
      setConfirming(false);
      setError(err);
      if (err.code === "E_STALE") {
        setMessage(t("inbox.stalePreview"));
        void loadPreview(block);
      }
    } finally {
      setWorking(false);
    }
  };

  const doReject = async () => {
    if (!block) return;
    setWorking(true);
    setError(null);
    try {
      const result = await proposalReject(block.blockRef, reason.trim() === "" ? null : reason.trim());
      dispatch({ type: "rejected", result });
      setMessage(t("inbox.result.rejected"));
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setWorking(false);
    }
  };

  const doUndo = async () => {
    if (!block) return;
    setWorking(true);
    setError(null);
    try {
      let auditId = state.applyAudit[block.blockRef];
      if (!auditId) {
        const page = await auditList(200, null);
        const mine = page.items.filter((a) => a.blockRef === block.blockRef);
        // Newest first: a live `apply`, else an orphan `apply_intent` (apply entry could not be written).
        const latest = mine.find((a) => ["apply", "apply_failed", "apply_intent", "undo"].includes(a.action));
        const orphan = mine.find((a) => a.action === "apply_intent" && a.result === "ok");
        auditId =
          mine.find((a) => a.action === "apply" && a.result === "ok")?.id ??
          (latest && latest === orphan ? orphan.id : "");
      }
      if (!auditId) {
        setMessage(t("inbox.undoNotFound"));
        return;
      }
      const result = await applyUndo(auditId);
      dispatch({ type: "undone", blockRef: block.blockRef, result });
      setMessage(t("inbox.result.undone"));
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setWorking(false);
    }
  };

  const preview = state.preview && block && state.preview.blockRef === block.blockRef ? state.preview : null;
  const ack = block ? isCurator(block) : false;

  const content = (
    <section className="screen screen-fixed" aria-labelledby="inbox-title" ref={bgRef}>
      <header className="screen-head">
        <h1 id="inbox-title">{t("inbox.title")}</h1>
        <button type="button" className="btn btn-primary" disabled={importing} onClick={() => void doImport()}>
          {importing ? t("inbox.importing") : t("inbox.import")}
        </button>
      </header>
      {listLoading && state.docs.length === 0 && <Loading />}
      {listError && <ErrorPanel error={listError} onRetry={() => void loadList()} />}
      {!listLoading && !listError && state.docs.length === 0 && (
        <EmptyState>{t("inbox.empty")}</EmptyState>
      )}
      {/* With no detail on screen (none opened yet, or the list replaces it) the error goes above the list. */}
      {error && !open && <ErrorPanel error={error} />}

      {state.docs.length > 0 && (
        <MasterDetail
          open={open} onBack={() => setOpen(false)} backLabel={t("inbox.back")}
          detailKey={`${state.selectedRef ?? ""}/${outcome}`}
          toolbar={
            <div className="inbox-toolbar">
              <div role="tablist" aria-label={t("inbox.tabs")} className="inbox-tabs">
                <button type="button" role="tab" id="inbox-tab-open" aria-selected={tab === "open"} aria-controls="inbox-panel"
                  className="inbox-tab" onClick={() => setTab("open")}>
                  {t("inbox.tab.open")} <span className="count">{openItems.length}</span>
                </button>
                <button type="button" role="tab" id="inbox-tab-history" aria-selected={tab === "history"} aria-controls="inbox-panel"
                  className="inbox-tab" onClick={() => setTab("history")}>
                  {t("inbox.tab.history")} <span className="count">{handledCount}</span>
                </button>
              </div>
              {tab === "history" && (
                <div className="inbox-filters">
                  <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={t("inbox.search.placeholder")}
                    aria-label={t("inbox.search")} />
                  <select value={statusFilter} onChange={(e) => setStatusFilter(e.target.value as StatusFilter)} aria-label={t("inbox.filter.status")}>
                    {STATUS_FILTERS.map((f) => <option key={f} value={f}>{f === "all" ? t("inbox.filter.all") : t(`inbox.status.${f}`)}</option>)}
                  </select>
                </div>
              )}
            </div>
          }
          list={
            <div role="tabpanel" id="inbox-panel" aria-labelledby={`inbox-tab-${tab}`}>
              {listLoading && items.length === 0 && <Loading rows={3} />}
              {tab === "open" && (
                openItems.length === 0 ? (
                  !listLoading && (
                    <div className="inbox-clear">
                      <p>{t("inbox.open.none")}</p>
                      {handledCount > 0 && <button type="button" className="btn" onClick={() => setTab("history")}>{t("inbox.open.toHistory", { n: handledCount })}</button>}
                    </div>
                  )
                ) : (
                  groupByDoc(openItems).map(([doc, group]) => (
                    <section key={doc.docId} aria-label={doc.title} className="inbox-group">
                      <h2>{doc.title} <span className="muted">· {t(`inbox.format.${doc.format}`)} · {group.length}</span></h2>
                      {doc.issues.length > 0 && (
                        <ul className="issues">
                          {doc.issues.map((i, n) => <li key={n}>{t("inbox.issue.line", { line: i.line })}: {i.code} {i.message}</li>)}
                        </ul>
                      )}
                      <ul className="list">
                        {group.map((it) => (
                          <BlockCard key={it.block.blockRef} item={it} current={state.selectedRef === it.block.blockRef} onSelect={() => selectBlock(it.block)} />
                        ))}
                      </ul>
                    </section>
                  ))
                )
              )}
              {tab === "history" && (
                history.length === 0 ? (
                  !listLoading && <p className="muted">{handledCount === 0 ? t("inbox.history.empty") : t("inbox.history.noMatch")}</p>
                ) : (
                  <>
                    <p className="muted" role="status">{t("inbox.history.count", { n: history.length, total: handledCount })}</p>
                    <ul className="list">
                      {history.map((it) => (
                        <BlockCard key={it.block.blockRef} item={it} current={state.selectedRef === it.block.blockRef} onSelect={() => selectBlock(it.block)} />
                      ))}
                    </ul>
                  </>
                )
              )}
            </div>
          }
          detail={
            <>
              {error && open && <ErrorPanel error={error} />}
              {message && <p className="notice" role="status">{message}</p>}
              {!block && <EmptyState>{t("inbox.selectBlock")}</EmptyState>}
              {block && decision && (
                <article aria-label={block.blockId}>
                  {selected && <p className="muted inbox-from">{t("inbox.from", { title: selected.doc.title })}</p>}
                  <h2>
                    {block.blockId} · {block.kind ? t(`inbox.kind.${block.kind}` as ViKey) : block.kindRaw}
                    <span className={`chip chip-${block.status}`}>
                      <span aria-hidden="true">{STATUS_ICON[block.status]} </span>
                      {t(`inbox.status.${block.status}`)}
                    </span>
                    {ack && <span className="badge">{t("inbox.advisoryOnly")}</span>}
                  </h2>
                  {ack && <p className="muted">{t("inbox.advisoryHint")}</p>}

                  {block.issues.length > 0 && (
                    <div className="panel">
                      <h3>{t("inbox.issues")}</h3>
                      <ul className="issues">
                        {block.issues.map((i, n) => (
                          <li key={n}>
                            <strong>{t(i.severity === "error" ? "inbox.issue.error" : "inbox.issue.warning")}</strong>{" "}
                            ({t("inbox.issue.line", { line: i.line })}) {i.code}: {i.message}
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}

                  {block.format === "learningReviewer" ? (
                    <>
                      <Field label={t("inbox.field.target")} value={block.target} />
                      <Field label={t("inbox.field.signal")} value={block.signal} />
                      <Field label={t("inbox.field.evidence")} value={block.evidence} />
                      <Field label={t("inbox.field.old")} value={oldText(block.old)} />
                      <Field label={t("inbox.field.new")} value={block.newText} />
                    </>
                  ) : (
                    block.fields.map((f, i) => (
                      <Field key={i} label={f.labelNote ? `${f.label} (${f.labelNote})` : f.label} value={f.value} />
                    ))
                  )}

                  {block.status === "invalid" && <Field label={t("inbox.raw")} value={block.raw} />}

                  {!ack && canApproveStatus(block.status) && block.applicable && (
                    <div className="preview">
                      <h3>{t("inbox.preview")}</h3>
                      {previewLoading && <div role="status"><Loading rows={2} /><span className="visually-hidden">{t("inbox.previewLoading")}</span></div>}
                      {previewError && <ErrorPanel error={previewError} onRetry={() => void loadPreview(block)} />}
                      {preview && (
                        <>
                          <p className="path">{preview.targetPath ? t("inbox.targetPath", { path: preview.targetPath }) : t("inbox.noTarget")}</p>
                          {preview.matchCount !== null && <p className="muted">{t("inbox.matchCount", { n: preview.matchCount })}</p>}
                          {preview.warnings.map((w, i) => <p key={i} className="notice notice-warn">{w}</p>)}
                          {preview.hunks.length === 0 ? <p className="muted">{t("inbox.noChanges")}</p> : <DiffView hunks={preview.hunks} />}
                        </>
                      )}
                    </div>
                  )}

                  {decision.reasons.length > 0 && (
                    <div className="panel panel-error" role="alert">
                      <p className="panel-title">{t("inbox.denyTitle")}</p>
                      <ul>
                        {decision.reasons.map((r, i) => (
                          <li key={i}>
                            <strong>{r.code}</strong>: {errorText(r.code)}{r.message ? ` ${r.message}` : ""}
                            {r.detail ? ` (${r.detail})` : ""}
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}

                  {(canApproveStatus(block.status) || canRejectStatus(block.status)) && (
                    <div className="actions sticky-foot">
                      {canApproveStatus(block.status) && (
                        <button
                          type="button"
                          className="btn btn-primary"
                          disabled={!decision.allowed || working || previewLoading}
                          onClick={(e) => {
                            triggerRef.current = e.currentTarget;
                            setConfirming(true);
                          }}
                        >
                          {t(approveLabelKey(block))}
                        </button>
                      )}
                      {canRejectStatus(block.status) && (
                        <>
                          <label className="field-inline">
                            <span>{t("inbox.rejectReason")}</span>
                            <input type="text" value={reason} onChange={(e) => setReason(e.target.value)} />
                          </label>
                          <button type="button" className="btn" disabled={working} onClick={() => void doReject()}>
                            {t("inbox.reject")}
                          </button>
                        </>
                      )}
                    </div>
                  )}
                  {block.status === "applied" && (
                    <div className="actions sticky-foot">
                      <button type="button" className="btn" disabled={working} onClick={() => void doUndo()}>
                        {t("inbox.undo")}
                      </button>
                    </div>
                  )}

                </article>
              )}
            </>
          }
        />
      )}
    </section>
  );
  const dialog = confirming && block && (
    <div className="dialog-backdrop">
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="confirm-title"
        tabIndex={-1}
        ref={dialogRef}
        onKeyDown={onDialogKeyDown}
      >
        <h3 id="confirm-title">{ack ? t("inbox.confirm.titleAck") : t("inbox.confirm.title")}</h3>
        {ack ? (
          <p>{t("inbox.confirm.ackBody")}</p>
        ) : (
          <>
            <p className="path">{t("inbox.confirm.target", { path: preview?.targetPath ?? "" })}</p>
            <p className="path">{t("inbox.confirm.backup", { name: backupNamePattern(preview?.targetPath ?? null) })}</p>
            <p>{t("inbox.confirm.match", { n: preview?.matchCount ?? 0 })}</p>
          </>
        )}
        <div className="actions sticky-foot">
          <button type="button" className="btn btn-primary" disabled={working} onClick={() => void doApprove()}>
            {ack ? t("inbox.confirm.yesAck") : t("inbox.confirm.yes")}
          </button>
          <button type="button" className="btn" onClick={() => setConfirming(false)}>
            {t("common.cancel")}
          </button>
        </div>
      </div>
    </div>
  );
  return (
    <>
      {content}
      {dialog}
    </>
  );
}
