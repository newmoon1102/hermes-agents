import { useId, useRef, useState } from "react";
import { skillImport } from "../api/commands";
import { bytesToBase64 } from "../api/base64";
import type { CommandError, SkillImportReport } from "../api/types";
import { ErrorPanel } from "./ErrorPanel";
import { t, toCommandError } from "../i18n/vi";

export const MAX_UPLOAD_BYTES = 4 * 1024 * 1024;

async function readBytes(file: File): Promise<Uint8Array> {
  if (typeof file.arrayBuffer === "function") return new Uint8Array(await file.arrayBuffer());
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(new Uint8Array(r.result as ArrayBuffer));
    r.onerror = () => reject(r.error);
    r.readAsArrayBuffer(file);
  });
}

interface Pending { fileName: string; data: string; report: SkillImportReport; }

/** Upload a .skill/.md file: dry-run preview, then confirm. All file-derived text is rendered as text. */
export function SkillUpload({ onInstalled, onFailed, onClose }: {
  onInstalled: (name: string) => void; onFailed?: (error: CommandError, name: string) => void; onClose: () => void;
}) {
  const inputId = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<CommandError | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);
  const [overwrite, setOverwrite] = useState(false);
  const running = useRef(false);

  const reset = () => {
    setPending(null); setOverwrite(false); setError(null); setMessage(null);
    if (inputRef.current) inputRef.current.value = "";
  };

  const onFile = async (file: File | undefined) => {
    reset();
    if (!file) return;
    if (file.size > MAX_UPLOAD_BYTES) { setMessage(t("skills.upload.tooBig")); return; }
    setBusy(true);
    try {
      let data: string;
      try {
        const bytes = await readBytes(file);
        if (bytes.length > MAX_UPLOAD_BYTES) { setMessage(t("skills.upload.tooBig")); return; }
        data = bytesToBase64(bytes);
      } catch {
        setMessage(t("skills.upload.readFailed"));
        return;
      }
      const report = await skillImport(file.name, data, false, true);
      setPending({ fileName: file.name, data, report });
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setBusy(false);
    }
  };

  const confirm = async () => {
    if (!pending || running.current) return;
    running.current = true;
    setBusy(true); setError(null);
    try {
      const done = await skillImport(pending.fileName, pending.data, overwrite, false);
      setPending(null); setOverwrite(false);
      setMessage(t("skills.upload.done", { n: done.name }));
      onInstalled(done.name);
    } catch (e) {
      const err = toCommandError(e);
      // With a screen-level handler the failure is shown there (naming the skill); otherwise show it inline.
      if (onFailed) onFailed(err, pending.report.name); else setError(err);
    } finally {
      running.current = false;
      setBusy(false);
    }
  };

  const cancel = () => { reset(); onClose(); };
  const r = pending?.report;

  return (
    <div className="skill-preview">
      <h2>{t("skills.upload.title")}</h2>
      <div className="field">
        <label htmlFor={inputId}>{t("skills.upload.input")}</label>
        <input id={inputId} ref={inputRef} type="file" accept=".skill,.md,.zip" disabled={busy}
          onChange={(e) => { void onFile(e.target.files?.[0]); }} />
        <p className="muted">{t("skills.upload.hint")}</p>
      </div>
      {busy && <p className="muted" role="status">{t("skills.upload.checking")}</p>}
      {message && <p className="notice" role="status">{message}</p>}
      {error && <ErrorPanel error={error} />}
      {r && (
        <section aria-label={t("skills.upload.preview")} className="skill-preview">
          <h3>{t("skills.upload.preview")}</h3>
          <p>{t("skills.upload.name", { n: r.name })}</p>
          <p>{t("skills.upload.desc", { d: r.description })}</p>
          <p>{t("skills.upload.files", { n: String(r.files.length), size: String(r.totalBytes) })}</p>
          <ul className="skill-files" aria-label={t("skills.upload.files", { n: String(r.files.length), size: String(r.totalBytes) })}>
            {r.files.map((f) => <li key={f.path}>{f.path} ({f.sizeBytes} B)</li>)}
          </ul>
          {r.warnings.length > 0 && (
            <div className="notice notice-warn" role="status">
              <strong>{t("common.warnings")}</strong>
              <ul>{r.warnings.map((w, i) => <li key={i}>{w}</li>)}</ul>
            </div>
          )}
          <p className="skill-trust">{t("skills.upload.trust")}</p>
          {r.exists && (
            <>
              <p className="notice notice-warn">{t("skills.upload.exists")}</p>
              <label>
                <input type="checkbox" checked={overwrite} onChange={(e) => setOverwrite(e.target.checked)} />{" "}
                {t("skills.upload.overwrite")}
              </label>
            </>
          )}
          <div className="lib-actions">
            <button type="button" className="btn btn-primary" disabled={busy || (r.exists && !overwrite)} onClick={() => void confirm()}>
              {t("skills.upload.confirm")}
            </button>
            <button type="button" className="btn" disabled={busy} onClick={cancel}>{t("skills.upload.cancel")}</button>
          </div>
        </section>
      )}
    </div>
  );
}
