import { useEffect, useId, useState } from "react";
import { memoryGet, memorySave } from "../api/commands";
import type { CommandError, MemoryDoc, MemoryName } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { useLoad } from "../hooks/useLoad";
import { t, toCommandError } from "../i18n/vi";
import "../styles/library.css";

export function MemoryScreen() {
  const areaId = useId();
  const load = useLoad(memoryGet, []);
  const [active, setActive] = useState<MemoryName>("MEMORY");
  const [drafts, setDrafts] = useState<Partial<Record<MemoryName, string>>>({});
  const [saved, setSaved] = useState<Partial<Record<MemoryName, MemoryDoc>>>({});
  const [pending, setPending] = useState<MemoryName | null>(null);
  const [error, setError] = useState<CommandError | null>(null);
  const [ok, setOk] = useState(false);
  const [busy, setBusy] = useState(false);

  const docs = load.data;
  const doc = docs?.find((d) => d.name === active);
  const base = doc ? (saved[active] ?? doc) : null;
  const draft = drafts[active] ?? base?.content ?? "";
  const dirty = base !== null && draft !== base.content;
  const anyDirty = (Object.keys(drafts) as MemoryName[]).some((n) => {
    const d = docs?.find((x) => x.name === n);
    return d !== undefined && drafts[n] !== undefined && drafts[n] !== (saved[n] ?? d).content;
  });

  useEffect(() => {
    if (!anyDirty) return;
    const h = (e: BeforeUnloadEvent) => { e.preventDefault(); };
    window.addEventListener("beforeunload", h);
    return () => window.removeEventListener("beforeunload", h);
  }, [anyDirty]);

  const switchTo = (n: MemoryName) => {
    if (n === active) return;
    if (dirty) { setPending(n); return; }
    setActive(n); setError(null); setOk(false);
  };
  const discardAndSwitch = () => {
    if (!pending) return;
    setDrafts((d) => ({ ...d, [active]: undefined }));
    setActive(pending); setPending(null); setError(null); setOk(false);
  };

  const save = async () => {
    if (!base) return;
    setBusy(true); setError(null); setOk(false);
    try {
      const res = await memorySave(active, draft);
      setSaved((s) => ({ ...s, [active]: res }));
      setDrafts((d) => ({ ...d, [active]: undefined }));
      setOk(true);
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setBusy(false);
    }
  };

  const used = [...draft].length;
  const limit = base?.charLimit ?? 0;

  return (
    <section className="screen screen-fixed" aria-labelledby="memory-title">
      <header className="screen-head"><h1 id="memory-title">{t("memory.title")}</h1></header>
      <AsyncView load={load} isEmpty={(d) => d.length === 0} empty={<EmptyState>{t("memory.empty")}</EmptyState>}>
        {(list) => (
          <>
            <div className="tabs" role="tablist" aria-label={t("memory.tabs")}>
              {list.map((d) => (
                <button
                  key={d.name} type="button" role="tab" className="tab" aria-selected={d.name === active}
                  onClick={() => switchTo(d.name)}
                >
                  {t(d.name === "MEMORY" ? "memory.MEMORY" : "memory.USER")}
                </button>
              ))}
            </div>
            {pending && (
              <div className="notice notice-warn" role="alert">
                <p>{t("memory.unsavedSwitch")}</p>
                <button type="button" className="btn" onClick={discardAndSwitch}>{t("memory.discard")}</button>{" "}
                <button type="button" className="btn" onClick={() => setPending(null)}>{t("memory.stay")}</button>
              </div>
            )}
            {base && (
              <div role="tabpanel" className="memory-panel">
                <p className="muted">{t("memory.hint")}</p>
                {!base.exists && <p className="muted">{t("memory.missing")}</p>}
                <label htmlFor={areaId}>{t("memory.editor", { name: base.name })}</label>
                <textarea
                  id={areaId} className="lib-textarea" value={draft} data-page-scroll
                  onChange={(e) => { setDrafts((d) => ({ ...d, [active]: e.target.value })); setOk(false); }}
                />
                <div className="gauge">
                  <progress
                    value={Math.min(used, limit)} max={limit || 1}
                    aria-label={t("memory.gaugeLabel", { name: base.name })}
                  />
                  <span className={used > limit ? "lib-over" : "muted"}>
                    {t("memory.gauge", { used, limit })}
                  </span>
                  {used > limit && <span className="field-error">{t("memory.overLimit")}</span>}
                </div>
                {dirty && <p className="muted" role="status">{t("memory.dirty")}</p>}
                {ok && <p className="notice" role="status">{t("common.saved")}</p>}
                {error && <ErrorPanel error={error} />}
                <div className="lib-actions">
                  <button type="button" className="btn btn-primary" disabled={busy || !dirty} onClick={() => void save()}>
                    {t("memory.save")}
                  </button>
                </div>
              </div>
            )}
          </>
        )}
      </AsyncView>
    </section>
  );
}
