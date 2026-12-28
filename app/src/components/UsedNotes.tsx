import { useEffect, useState } from "react";
import { memoryNoteArchive, memoryNotes } from "../api/commands";
import type { CommandError, MemoryNote } from "../api/types";
import { t, toCommandError } from "../i18n/vi";
import { ErrorPanel } from "./ErrorPanel";
import { announceMemory } from "./MemorySuggestionCard";
import "../styles/library.css";

/** Under an answer: the notes the agent says it relied on. Notes that no longer exist are left out. */
export function UsedNotes({ refs }: { refs: string[] }) {
  const [notes, setNotes] = useState<MemoryNote[]>([]);
  const [open, setOpen] = useState(false);
  const [gone, setGone] = useState<string[]>([]);
  const [error, setError] = useState<CommandError | null>(null);
  const key = refs.join(",");

  useEffect(() => {
    let live = true;
    memoryNotes().then((n) => {
      if (!live) return;
      const all = [...n.notes, ...n.archived];
      setNotes(key.split(",").flatMap((r) => all.find((x) => x.ref === r) ?? []));
      setGone(n.archived.filter((a) => !n.notes.some((x) => x.ref === a.ref)).map((a) => a.ref));
    }, () => undefined);
    return () => { live = false; };
  }, [key]);

  if (notes.length === 0) return null;

  const archive = async (note: MemoryNote) => {
    setError(null);
    try {
      await memoryNoteArchive(note.id, true);
      setGone((g) => [...g, note.ref]);
      announceMemory();
    } catch (e) {
      setError(toCommandError(e));
    }
  };

  return (
    <div className="used-notes">
      <button type="button" className="used-notes-head" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        <span aria-hidden="true">🧠 </span>{t("memory.used", { n: notes.length })} <span aria-hidden="true">{open ? "▴" : "▾"}</span>
      </button>
      {open && (
        <ul>
          {notes.map((n) => (
            <li key={n.ref}>
              <span>{n.text}</span>
              {gone.includes(n.ref)
                ? <span className="muted">{t("memory.usedArchived")}</span>
                : <button type="button" className="btn" onClick={() => void archive(n)}>{t("memory.usedWrong")}</button>}
            </li>
          ))}
        </ul>
      )}
      {error && <ErrorPanel error={error} />}
    </div>
  );
}
