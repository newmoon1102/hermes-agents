import { useId, useRef, useState, type KeyboardEvent } from "react";
import { sessionArchive, sessionRename } from "../api/commands";
import type { SessionSummary } from "../api/types";
import { t, toCommandError } from "../i18n/vi";

const TITLE_MAX = 80; // the Rust side checks the same limit

const pencil = <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round"><path d="M2.5 13.5 3 10l7.6-7.6a1.4 1.4 0 0 1 2 2L5 12z" /></svg>;
const trash = <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round"><path d="M2.5 4.2h11M6.2 4.2V2.8h3.6v1.4M4 4.2l.6 9h6.8l.6-9M6.6 6.8v4.2M9.4 6.8v4.2" /></svg>;

/**
 * The chat picker with its edit actions: pick a chat, rename it, or take it out of the list ("Xóa").
 * "Xóa" hides the chat; the app never deletes files, and the confirmation says so.
 */
export function SessionBar(
  { sessions, currentId, disabled, onSelect, onChanged, onGone }: {
    sessions: SessionSummary[];
    /** The open chat, if it is one of `sessions`. */
    currentId: string | null;
    /** While the agent runs nothing can be switched or edited. */
    disabled: boolean;
    onSelect: (id: string) => void;
    /** A chat was renamed: reload the list. */
    onChanged: () => void;
    /** The open chat left the list: start a new one. */
    onGone: () => void;
  },
) {
  const selectId = useId();
  const [mode, setMode] = useState<"view" | "rename" | "delete">("view");
  const [draft, setDraft] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const current = currentId ? sessions.find((s) => s.id === currentId) ?? null : null;
  const title = current ? current.title || t("sessions.untitled") : "";

  const leave = () => { setMode("view"); setError(null); };
  const fail = (e: unknown) => setError(t("chat.editFailed", { message: toCommandError(e).message }));

  const save = async () => {
    if (!current || busy) return;
    const next = draft.trim();
    if (next === "" || next === current.title) return leave(); // nothing to change
    setBusy(true);
    try {
      await sessionRename(current.id, next);
      leave();
      onChanged();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    if (!current || busy) return;
    setBusy(true);
    try {
      await sessionArchive(current.id);
      leave();
      onGone();
      onChanged();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };

  const onKey = (ev: KeyboardEvent<HTMLInputElement>) => {
    if (ev.key === "Enter") { ev.preventDefault(); void save(); }
    if (ev.key === "Escape") { ev.preventDefault(); leave(); }
  };

  return (
    <div className="chat-session">
      {mode === "view" && (
        <>
          <label className="visually-hidden" htmlFor={selectId}>{t("chat.sessionSelect")}</label>
          <select id={selectId} value={current ? current.id : ""} disabled={disabled} onChange={(e) => onSelect(e.target.value)}>
            <option value="">{t("chat.newChat")}</option>
            {sessions.map((s) => (
              <option key={s.id} value={s.id}>{s.title || t("sessions.untitled")}</option>
            ))}
          </select>
          <button
            type="button" className="btn btn-icon" aria-label={t("chat.rename")} title={t("chat.rename")}
            disabled={disabled || !current}
            onClick={() => { setDraft(current?.title ?? ""); setError(null); setMode("rename"); setTimeout(() => inputRef.current?.select(), 0); }}
          >{pencil}</button>
          <button
            type="button" className="btn btn-icon btn-danger" aria-label={t("chat.delete")} title={t("chat.delete")}
            disabled={disabled || !current}
            onClick={() => { setError(null); setMode("delete"); }}
          >{trash}</button>
        </>
      )}
      {mode === "rename" && (
        <>
          <label className="visually-hidden" htmlFor={`${selectId}-name`}>{t("chat.renameField")}</label>
          <input
            id={`${selectId}-name`} ref={inputRef} type="text" className="chat-rename" value={draft} maxLength={TITLE_MAX}
            autoFocus autoComplete="off" onChange={(e) => setDraft(e.target.value)} onKeyDown={onKey}
          />
          <button type="button" className="btn btn-primary" disabled={busy || draft.trim() === ""} onClick={() => void save()}>{t("chat.renameSave")}</button>
          <button type="button" className="btn" disabled={busy} onClick={leave}>{t("chat.renameCancel")}</button>
        </>
      )}
      {mode === "delete" && (
        <div className="chat-delete" role="group" aria-label={t("chat.delete")}>
          <span>{t("chat.deleteAsk", { title })}</span>
          <button type="button" className="btn btn-danger" disabled={busy} onClick={() => void remove()}>{t("chat.deleteYes")}</button>
          <button type="button" className="btn" disabled={busy} autoFocus onClick={leave}>{t("chat.renameCancel")}</button>
        </div>
      )}
      {error && <p className="field-error" role="alert">{error}</p>}
    </div>
  );
}
