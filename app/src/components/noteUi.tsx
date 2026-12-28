import { useId, useState } from "react";
import type { NoteDraft, NoteKind } from "../api/types";
import { t } from "../i18n/vi";

export const KINDS: NoteKind[] = ["preference", "project", "lesson"];

/** The last part of a folder path, which is how folders are named on this screen. */
export const folderName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

export const scopeLabel = (scope: string | null) =>
  scope === null ? t("memory.everywhere") : t("memory.folder", { name: folderName(scope) });

interface Props {
  initial: NoteDraft;
  /** Folders a note can be limited to. */
  folders: string[];
  busy: boolean;
  onSave: (draft: NoteDraft) => void;
  onCancel: () => void;
}

export function NoteForm({ initial, folders, busy, onSave, onCancel }: Props) {
  const [draft, setDraft] = useState(initial);
  const id = useId();
  const scopes = initial.scope !== null && !folders.includes(initial.scope) ? [...folders, initial.scope] : folders;
  return (
    <form className="note-form" onSubmit={(e) => { e.preventDefault(); onSave(draft); }}>
      <label htmlFor={id}>{t("memory.noteText")}</label>
      <textarea
        id={id} className="lib-textarea short" maxLength={2000} value={draft.text}
        onChange={(e) => setDraft({ ...draft, text: e.target.value })}
      />
      <div className="note-row">
        <label>
          {t("memory.filterKind")}{" "}
          <select value={draft.kind} onChange={(e) => setDraft({ ...draft, kind: e.target.value as NoteKind })}>
            {KINDS.map((k) => <option key={k} value={k}>{t(`memory.kind.${k}`)}</option>)}
          </select>
        </label>
        <label>
          {t("memory.filterScope")}{" "}
          <select value={draft.scope ?? ""} onChange={(e) => setDraft({ ...draft, scope: e.target.value || null })}>
            <option value="">{t("memory.everywhere")}</option>
            {scopes.map((f) => <option key={f} value={f}>{scopeLabel(f)}</option>)}
          </select>
        </label>
        <button type="submit" className="btn btn-primary" disabled={busy || !draft.text.trim()}>{t("common.save")}</button>
        <button type="button" className="btn" onClick={onCancel}>{t("common.cancel")}</button>
      </div>
    </form>
  );
}
