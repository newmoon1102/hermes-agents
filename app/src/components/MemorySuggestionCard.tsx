import { useEffect, useState } from "react";
import { memoryDecide, memoryNotes, memorySuggestion } from "../api/commands";
import type { CommandError, MemorySuggestion, NoteDraft } from "../api/types";
import { t, toCommandError } from "../i18n/vi";
import type { ToolItem } from "../state/agent";
import { ErrorPanel } from "./ErrorPanel";
import { NoteForm, scopeLabel } from "./noteUi";
import "../styles/library.css";

/** Told to the sidebar, which counts what waits. */
export const MEMORY_CHANGED = "athena:memory-changed";
export const announceMemory = () => window.dispatchEvent(new Event(MEMORY_CHANGED));

export const suggestionId = (tool: ToolItem) => tool.output?.match(/memory-suggestion:([0-9a-f]{16})/)?.[1] ?? null;

/** Under the step group of a chat: what the agent wants to remember, to save, change or drop. It never blocks the run. */
export function MemorySuggestionCard({ id }: { id: string }) {
  const [item, setItem] = useState<MemorySuggestion | null>(null);
  const [folders, setFolders] = useState<string[]>([]);
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);

  useEffect(() => {
    let live = true;
    memorySuggestion(id).then((s) => { if (live) { setItem(s); announceMemory(); } }, () => undefined);
    return () => { live = false; };
  }, [id]);

  if (!item) return null;

  const decide = async (save: boolean, changed?: NoteDraft) => {
    setBusy(true); setError(null);
    try {
      await memoryDecide(id, save, changed);
      setItem({ ...item, ...changed, status: save ? "saved" : "rejected" });
      setEditing(false);
      announceMemory();
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setBusy(false);
    }
  };
  const edit = () => {
    memoryNotes().then((n) => { setFolders(n.folders); setEditing(true); }, (e) => setError(toCommandError(e)));
  };

  return (
    <div className="memory-suggest" role="group" aria-label={t("memory.suggested")}>
      <p><span aria-hidden="true">🧠 </span>{t("memory.suggested")}: “{item.text}” <span className="badge">{scopeLabel(item.scope)}</span></p>
      {[item.replaces, ...(item.alsoReplaces ?? [])].map((old) => old && <p key={old} className="muted">{t("memory.replaces")}: <s>{old}</s></p>)}
      {item.status !== "pending" ? (
        <p className="muted" role="status">{t(item.status === "saved" ? "memory.suggest.saved" : "memory.suggest.rejected")}</p>
      ) : editing ? (
        <NoteForm initial={item} folders={folders} busy={busy} onSave={(d) => void decide(true, d)} onCancel={() => setEditing(false)} />
      ) : (
        <div className="note-row">
          <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void decide(true)}>{t("common.save")}</button>
          <button type="button" className="btn" disabled={busy} onClick={edit}>{t("memory.editThenSave")}</button>
          <button type="button" className="btn" disabled={busy} onClick={() => void decide(false)}>{t("memory.reject")}</button>
        </div>
      )}
      {error && <ErrorPanel error={error} />}
    </div>
  );
}
