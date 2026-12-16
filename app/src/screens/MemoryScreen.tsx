import { useState } from "react";
import { memoryRead } from "../api/commands";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { PlainText } from "../components/PlainText";
import { useLoad } from "../hooks/useLoad";
import { t } from "../i18n/vi";

export function MemoryScreen() {
  const load = useLoad(memoryRead, []);
  const [tab, setTab] = useState(0);

  return (
    <section className="screen" aria-labelledby="memory-title">
      <header className="screen-head"><h1 id="memory-title">{t("memory.title")}</h1></header>
      <AsyncView
        load={load}
        isEmpty={(d) => d.files.length === 0 || d.files.every((f) => !f.exists)}
        empty={<EmptyState>{t("memory.empty")}</EmptyState>}
      >
        {(d) => {
          const f = d.files[Math.min(tab, d.files.length - 1)];
          const over = f.charCount > f.charLimit;
          return (
            <>
              {d.warnings.map((w, i) => <p key={i} className="muted">{w}</p>)}
              <div role="tablist" aria-label={t("memory.tabs")} className="tabs">
                {d.files.map((x, i) => (
                  <button
                    key={x.name}
                    type="button"
                    role="tab"
                    id={`memtab-${i}`}
                    aria-selected={i === tab}
                    aria-controls="memory-panel"
                    className="tab"
                    onClick={() => setTab(i)}
                  >
                    {x.name}
                  </button>
                ))}
              </div>
              <div role="tabpanel" id="memory-panel" aria-labelledby={`memtab-${tab}`}>
                {!f.exists ? (
                  <EmptyState>{t("memory.missing", { path: f.path })}</EmptyState>
                ) : (
                  <>
                    <label className="gauge">
                      <span>{t("memory.gauge", { used: f.charCount, limit: f.charLimit })}</span>
                      <progress
                        aria-label={t("memory.gaugeLabel", { name: f.name })}
                        value={Math.min(f.charCount, f.charLimit)}
                        max={f.charLimit}
                      />
                    </label>
                    {over && <p className="notice notice-warn">{t("memory.overLimit")}</p>}
                    <h2>{t("memory.entries", { n: f.entries.length })}</h2>
                    {f.entries.length === 0 && <p className="muted">{t("memory.noEntries")}</p>}
                    <ol className="entries">
                      {f.entries.map((e, i) => (
                        <li key={i}><PlainText text={e} /></li>
                      ))}
                    </ol>
                  </>
                )}
              </div>
            </>
          );
        }}
      </AsyncView>
    </section>
  );
}
