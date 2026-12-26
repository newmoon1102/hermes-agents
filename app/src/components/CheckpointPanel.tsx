import { useEffect, useRef, useState } from "react";
import { checkpointList, checkpointRewind } from "../api/commands";
import type { CheckpointView } from "../api/types";
import { useLoad } from "../hooks/useLoad";
import { t, toCommandError } from "../i18n/vi";
import { Timestamp } from "./Timestamp";

const base = (p: string) => p.split(/[\\/]/).pop() || p;

/**
 * "Quay lại": the button in the chat header (shown once the chat has a run that changed files) and the dialog that lists
 * those runs. Going back asks once more, then reports what was restored and what was left alone.
 */
export function CheckpointPanel({ sessionId, disabled, refreshKey }: { sessionId: string | null; disabled: boolean; refreshKey: unknown }) {
  const list = useLoad(() => (sessionId ? checkpointList(sessionId) : Promise.resolve([] as CheckpointView[])), [sessionId, refreshKey]);
  const [open, setOpen] = useState(false);
  const [confirm, setConfirm] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ text: string; notes: string[]; error: boolean } | null>(null);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const items = list.data ?? [];

  useEffect(() => {
    if (open) dialogRef.current?.focus();
  }, [open]);

  if (!sessionId || items.length === 0) return null;

  const close = () => { setOpen(false); setConfirm(null); setMessage(null); };
  const rewind = async (id: string) => {
    if (busy) return;
    setBusy(true);
    try {
      const r = await checkpointRewind(sessionId, id);
      setMessage({ text: t("checkpoint.result", { restored: r.restored, skipped: r.skipped }), notes: r.notes, error: false });
    } catch (e) {
      setMessage({ text: t("checkpoint.failed", { message: toCommandError(e).message }), notes: [], error: true });
    } finally {
      setBusy(false);
      setConfirm(null);
      list.reload();
    }
  };

  return (
    <>
      <button type="button" className="btn" disabled={disabled} onClick={() => setOpen(true)} data-testid="checkpoint-open">
        {t("checkpoint.button", { n: items.length })}
      </button>
      {open && (
        <div className="dialog-backdrop">
          <div className="dialog" role="dialog" aria-modal="true" aria-labelledby="checkpoint-title" tabIndex={-1} ref={dialogRef}
            onKeyDown={(e) => { if (e.key === "Escape") close(); }}>
            <h3 id="checkpoint-title">{t("checkpoint.title")}</h3>
            <p className="muted">{t("checkpoint.intro")}</p>
            {message && (
              <div role={message.error ? "alert" : "status"} className={message.error ? "notice notice-error" : "notice"}>
                <p>{message.text}</p>
                {message.notes.length > 0 && <ul>{message.notes.map((n, i) => <li key={i}>{n}</li>)}</ul>}
              </div>
            )}
            <ul className="checkpoint-list">
              {items.map(({ checkpoint: c, states }) => {
                const ready = states.some((s) => s === "ready");
                return (
                  <li key={c.id} className="checkpoint-item" data-testid="checkpoint-item">
                    <div><strong>{c.label || "…"}</strong></div>
                    <div className="muted"><Timestamp value={c.ts} /> · {t("checkpoint.files", { n: c.files.length })}</div>
                    <ul>
                      {c.files.map((f, i) => (
                        <li key={f.path} title={f.path}>
                          {base(f.path)}{!f.existed ? ` (${t("checkpoint.created")})` : ""} — {t(`checkpoint.state.${states[i] ?? "missing"}`)}
                        </li>
                      ))}
                    </ul>
                    {ready && (confirm === c.id ? (
                      <div className="field-row">
                        <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void rewind(c.id)}>{t("checkpoint.confirm")}</button>
                        <button type="button" className="btn" disabled={busy} onClick={() => setConfirm(null)}>{t("checkpoint.cancel")}</button>
                      </div>
                    ) : (
                      <button type="button" className="btn" disabled={busy} onClick={() => setConfirm(c.id)}>{t("checkpoint.rewind")}</button>
                    ))}
                  </li>
                );
              })}
            </ul>
            <div className="field-row"><button type="button" className="btn" onClick={close}>{t("checkpoint.close")}</button></div>
          </div>
        </div>
      )}
    </>
  );
}
