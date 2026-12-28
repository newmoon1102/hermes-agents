import { useEffect, useState } from "react";
import { memoryDecide, memoryNoteArchive, memoryNoteSave, memoryNotes, memoryTidy } from "../api/commands";
import type { CommandError, MemoryHint, MemoryNote, MemoryNotes, NoteDraft, NoteKind } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { MemoryHints, type Prefill } from "../components/MemoryHints";
import { MemoryRaw } from "../components/MemoryRaw";
import { announceMemory } from "../components/MemorySuggestionCard";
import { KINDS, NoteForm, scopeLabel } from "../components/noteUi";
import { useLoad } from "../hooks/useLoad";
import { t, toCommandError } from "../i18n/vi";
import "../styles/library.css";

type Tab = "active" | "pending" | "hints" | "archive";
/** The note or suggestion being edited ("new" for a note that does not exist yet). */
type Editing = string | null;

const EVERY = "*";

function sourceLine(n: MemoryNote): string {
  const source = n.from
    ? t("memory.fromChat", { title: n.from })
    : t(n.source === "user" ? "memory.source.user" : n.source === "suggestion" ? "memory.source.suggestion" : "memory.source.hand");
  return n.added ? `${t("memory.added", { date: n.added })} · ${source}` : source;
}

export function MemoryScreen({ onPrefill }: { onPrefill?: (p: Prefill) => void } = {}) {
  const [raw, setRaw] = useState(false);
  const [adding, setAdding] = useState(false);
  return (
    <section className={raw ? "screen screen-fixed" : "screen"} aria-labelledby="memory-title">
      <header className="screen-head">
        <h1 id="memory-title">{t("memory.title")}</h1>
        <div className="note-row">
          <button type="button" className="btn" onClick={() => { setRaw(!raw); setAdding(false); }}>
            {t(raw ? "memory.rawBack" : "memory.raw")}
          </button>
          {!raw && <button type="button" className="btn btn-primary" onClick={() => setAdding(true)}>{t("memory.addNote")}</button>}
        </div>
      </header>
      {raw ? <MemoryRaw /> : <Notes adding={adding} onAdded={() => setAdding(false)} onPrefill={onPrefill} />}
    </section>
  );
}

function Notes({ adding, onAdded, onPrefill }: { adding: boolean; onAdded: () => void; onPrefill?: (p: Prefill) => void }) {
  const load = useLoad(memoryNotes, []);
  const [fresh, setFresh] = useState<MemoryNotes | null>(null);
  const [tab, setTab] = useState<Tab>("active");
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState(EVERY);
  const [kind, setKind] = useState<NoteKind | typeof EVERY>(EVERY);
  const [editing, setEditing] = useState<Editing>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);

  const [hints, setHints] = useState<MemoryHint[]>([]);
  // Hints are a help, not the screen: without them the notes still show.
  const readHints = () => memoryTidy().then((h) => setHints(Array.isArray(h) ? h : []), () => undefined);
  useEffect(() => { void readHints(); }, []);

  /** Run a change, then read the notes again. */
  const change = async (what: () => Promise<void>, done?: () => void) => {
    setBusy(true); setError(null);
    try {
      await what();
      done?.();
    } catch (e) {
      setError(toCommandError(e));
    }
    try {
      setFresh(await memoryNotes());
      await readHints();
      announceMemory();
    } catch (e) {
      setError(toCommandError(e));
    }
    setBusy(false);
  };

  const matches = (n: { text: string; kind: NoteKind; scope: string | null }) =>
    (kind === EVERY || n.kind === kind) &&
    (scope === EVERY || (n.scope ?? "") === scope) &&
    n.text.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase());

  return (
    <AsyncView load={load} isEmpty={() => false} empty={null}>
      {(first) => {
        const data = fresh ?? first;
        const scopes = [...new Set([...data.folders, ...data.notes.flatMap((n) => (n.scope === null ? [] : [n.scope]))])];
        const shown = data.notes.filter(matches);
        const groups = [...new Set(shown.map((n) => n.scope))].sort((a, b) => (a === null ? -1 : b === null ? 1 : a.localeCompare(b)));
        const counts: Record<Tab, number> = { active: data.notes.length, pending: data.pending.length, hints: hints.length, archive: data.archived.length };
        const blank: NoteDraft = { kind: "project", scope: null, text: "" };
        return (
          <>
            {adding && (
              <div className="note-card">
                <NoteForm
                  initial={blank} folders={data.folders} busy={busy} onCancel={onAdded}
                  onSave={(d) => void change(() => memoryNoteSave(null, d), onAdded)}
                />
              </div>
            )}
            <div className="tabs" role="tablist" aria-label={t("memory.tabs")}>
              {(["active", "pending", "hints", "archive"] as Tab[]).map((x) => (
                <button key={x} type="button" role="tab" className="tab" aria-selected={tab === x} onClick={() => { setTab(x); setEditing(null); }}>
                  {t(`memory.tab.${x}`)} <span className="badge">{counts[x]}</span>
                </button>
              ))}
            </div>
            {error && <ErrorPanel error={error} />}

            {tab === "active" && (
              <div role="tabpanel" className="note-list">
                <div className="lib-toolbar">
                  <input type="search" aria-label={t("memory.search")} placeholder={t("memory.search")} value={query} onChange={(e) => setQuery(e.target.value)} />
                  <label>
                    {t("memory.filterScope")}{" "}
                    <select value={scope} onChange={(e) => setScope(e.target.value)}>
                      <option value={EVERY}>{t("memory.all")}</option>
                      <option value="">{t("memory.everywhere")}</option>
                      {scopes.map((f) => <option key={f} value={f}>{scopeLabel(f)}</option>)}
                    </select>
                  </label>
                  <label>
                    {t("memory.filterKind")}{" "}
                    <select value={kind} onChange={(e) => setKind(e.target.value as NoteKind | typeof EVERY)}>
                      <option value={EVERY}>{t("memory.all")}</option>
                      {KINDS.map((k) => <option key={k} value={k}>{t(`memory.kind.${k}`)}</option>)}
                    </select>
                  </label>
                </div>
                {data.inject ? (
                  <div className="gauge">
                    <progress value={data.used} max={data.budget} aria-label={t("memory.sentUsage", { used: data.used, budget: data.budget })} />
                    <span className="muted">{t("memory.sentUsage", { used: data.used, budget: data.budget })}</span>
                  </div>
                ) : <p className="notice notice-warn">{t("memory.injectOff")}</p>}
                {shown.length === 0 && <EmptyState>{t("memory.noNotes")}</EmptyState>}
                {groups.map((g) => (
                  <section key={g ?? ""} className="note-list" aria-label={scopeLabel(g)}>
                    <h2 className="note-group">{scopeLabel(g)}</h2>
                    {shown.filter((n) => n.scope === g).map((n) => (
                      <article key={n.id} className="note-card">
                        {editing === n.id ? (
                          <NoteForm
                            initial={n} folders={data.folders} busy={busy} onCancel={() => setEditing(null)}
                            onSave={(d) => void change(() => memoryNoteSave(n.id, d), () => setEditing(null))}
                          />
                        ) : (
                          <>
                            <span className="badge">{t(`memory.kind.${n.kind}`)}</span>
                            <div className="note-body">
                              <p>{n.text}</p>
                              <p className="note-meta">{sourceLine(n)}{n.uses > 0 ? ` · ${t("memory.uses", { n: n.uses })}` : ""}</p>
                              {n.cut && <p className="note-meta lib-over">{t("memory.sentPart")}</p>}
                              {data.inject && !n.sent && (
                                <p className="note-meta lib-over">
                                  {t(n.scope !== null && !data.folders.includes(n.scope) ? "memory.notSentFolder" : "memory.notSentBudget")}
                                </p>
                              )}
                            </div>
                            <div className="note-row">
                              <button type="button" className="btn" onClick={() => setEditing(n.id)}>{t("common.edit")}</button>
                              <button type="button" className="btn" disabled={busy} onClick={() => void change(() => memoryNoteArchive(n.id, true))}>{t("memory.archive")}</button>
                            </div>
                          </>
                        )}
                      </article>
                    ))}
                  </section>
                ))}
              </div>
            )}

            {tab === "pending" && (
              <div role="tabpanel" className="note-list">
                <p className="notice">{t("memory.pendingHint")}</p>
                {data.pending.length === 0 && <EmptyState>{t("memory.noPending")}</EmptyState>}
                {data.pending.map((s) => (
                  <article key={s.id} className="note-card">
                    {editing === s.id ? (
                      <NoteForm
                        initial={s} folders={data.folders} busy={busy} onCancel={() => setEditing(null)}
                        onSave={(d) => void change(() => memoryDecide(s.id, true, d), () => setEditing(null))}
                      />
                    ) : (
                      <>
                        <span className="badge">{s.replaces ? t("memory.replaces") : t(`memory.kind.${s.kind}`)}</span>
                        <div className="note-body">
                          <p className="note-meta">{s.why}</p>
                          {[s.replaces, ...(s.alsoReplaces ?? [])].map((old) => old && <p key={old} className="muted"><s>{old}</s></p>)}
                          <p><strong>{s.text}</strong></p>
                          <p className="note-meta">{scopeLabel(s.scope)}{s.replaces ? ` · ${t("memory.oldKept")}` : ""}</p>
                        </div>
                        <div className="note-row">
                          <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void change(() => memoryDecide(s.id, true))}>{t("common.save")}</button>
                          <button type="button" className="btn" onClick={() => setEditing(s.id)}>{t("memory.editThenSave")}</button>
                          <button type="button" className="btn" disabled={busy} onClick={() => void change(() => memoryDecide(s.id, false))}>{t("memory.reject")}</button>
                        </div>
                      </>
                    )}
                  </article>
                ))}
              </div>
            )}

            {tab === "hints" && (
              <div role="tabpanel" className="note-list">
                <MemoryHints hints={hints} busy={busy} change={(what) => void change(what)} onPrefill={onPrefill} />
              </div>
            )}

            {tab === "archive" && (
              <div role="tabpanel" className="note-list">
                {data.archived.length === 0 && <EmptyState>{t("memory.noArchive")}</EmptyState>}
                {data.archived.map((n) => (
                  <article key={n.id} className="note-card">
                    <span className="badge">{t(`memory.kind.${n.kind}`)}</span>
                    <div className="note-body">
                      <p>{n.text}</p>
                      <p className="note-meta">{scopeLabel(n.scope)} · {sourceLine(n)}</p>
                    </div>
                    <button type="button" className="btn" disabled={busy} onClick={() => void change(() => memoryNoteArchive(n.id, false))}>{t("memory.restore")}</button>
                  </article>
                ))}
              </div>
            )}
          </>
        );
      }}
    </AsyncView>
  );
}
