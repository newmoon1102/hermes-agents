import { memoryNoteArchive, memoryTidyDismiss } from "../api/commands";
import type { MemoryHint } from "../api/types";
import { t } from "../i18n/vi";
import { EmptyState } from "./EmptyState";
import { scopeLabel } from "./noteUi";

/** Where a repeated request can be turned into something the app does by itself. */
export type Prefill = { screen: "schedules" | "skills"; prompt: string };

interface Props {
  hints: MemoryHint[];
  busy: boolean;
  change: (what: () => Promise<void>) => void;
  onPrefill?: (p: Prefill) => void;
}

export function MemoryHints({ hints, busy, change, onPrefill }: Props) {
  const button = (label: string, onClick: () => void, primary = false) => (
    <button type="button" className={primary ? "btn btn-primary" : "btn"} disabled={busy} onClick={onClick}>{label}</button>
  );
  const archive = (id: string) => button(t("memory.archive"), () => change(() => memoryNoteArchive(id, true)), true);
  return (
    <>
      <p className="notice">{t("memory.hintsIntro")}</p>
      {hints.length === 0 && <EmptyState>{t("memory.noHints")}</EmptyState>}
      {hints.map((h) => (
        <article key={h.key} className="note-card">
          <span className="badge">{t(`memory.hintKind.${h.type}`)}</span>
          <div className="note-body">
            {h.type === "duplicate" ? (
              <>
                <p>{h.keep.text}</p>
                <p className="muted"><s>{h.old.text}</s></p>
                <p className="note-meta">{scopeLabel(h.keep.scope)} · {t("memory.duplicateWhy")}</p>
              </>
            ) : h.type === "repeat" ? (
              <>
                <p>{h.prompt}</p>
                <p className="note-meta">{t("memory.repeatWhy", { n: h.count })}</p>
              </>
            ) : (
              <>
                <p>{h.note.text}</p>
                <p className="note-meta">{scopeLabel(h.note.scope)} · {t(h.type === "orphan" ? "memory.orphanWhy" : "memory.unusedWhy")}</p>
              </>
            )}
          </div>
          <div className="note-row">
            {h.type === "duplicate" && archive(h.old.id)}
            {(h.type === "orphan" || h.type === "unused") && archive(h.note.id)}
            {h.type === "repeat" && (
              <>
                {button(t("memory.makeSchedule"), () => onPrefill?.({ screen: "schedules", prompt: h.prompt }), true)}
                {button(t("memory.makeSkill"), () => onPrefill?.({ screen: "skills", prompt: h.prompt }))}
              </>
            )}
            {button(t("memory.dismiss"), () => change(() => memoryTidyDismiss(h.key)))}
          </div>
        </article>
      ))}
    </>
  );
}
