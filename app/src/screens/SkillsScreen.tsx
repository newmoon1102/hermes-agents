import { useMemo, useState } from "react";
import { hermesFileRead, skillsList } from "../api/commands";
import type { SkillEntry } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { Loading } from "../components/Loading";
import { PlainText } from "../components/PlainText";
import { useLoad } from "../hooks/useLoad";
import { t } from "../i18n/vi";

export function SkillsScreen({ hermesHome, onOpenSettings }: { hermesHome: string; onOpenSettings: () => void }) {
  const list = useLoad(skillsList, []);
  const [sel, setSel] = useState<SkillEntry | null>(null);
  const file = useLoad(() => (sel ? hermesFileRead(sel.relPath) : Promise.resolve(null)), [sel?.relPath]);

  const groups = useMemo(() => {
    const m = new Map<string, SkillEntry[]>();
    for (const s of list.data?.items ?? []) {
      const k = s.category ?? "";
      m.set(k, [...(m.get(k) ?? []), s]);
    }
    return [...m.entries()].sort(([a], [b]) => a.localeCompare(b));
  }, [list.data]);

  return (
    <section className="screen" aria-labelledby="skills-title">
      <header className="screen-head"><h1 id="skills-title">{t("skills.title")}</h1></header>
      <AsyncView
        load={list}
        isEmpty={(d) => d.items.length === 0}
        empty={
          <EmptyState action={<button type="button" className="btn" onClick={onOpenSettings}>{t("common.openSettings")}</button>}>
            {t("skills.empty", { home: hermesHome })}
          </EmptyState>
        }
      >
        {(d) => (
          <div className="split">
            <nav className="split-list" aria-label={t("skills.tree")}>
              <p className="muted">{t("skills.root", { root: d.root })}</p>
              {d.warnings.map((w, i) => <p key={i} className="muted">{w}</p>)}
              {groups.map(([cat, items]) => (
                <details key={cat} open>
                  <summary>{cat === "" ? t("skills.uncategorized") : cat}</summary>
                  <ul className="list">
                    {items.map((s) => (
                      <li key={s.relPath}>
                        <button
                          type="button"
                          className="list-item"
                          aria-current={sel?.relPath === s.relPath ? "true" : undefined}
                          onClick={() => setSel(s)}
                        >
                          <strong>{s.name}</strong>
                          <span className="muted">
                            {s.readOnly && <span className="badge">{t("common.readOnly")}</span>}
                            {s.enabled !== null && (
                              <span className="badge">{s.enabled ? t("skills.enabled") : t("skills.disabled")}</span>
                            )}
                          </span>
                        </button>
                      </li>
                    ))}
                  </ul>
                </details>
              ))}
            </nav>
            <div className="split-detail" aria-label={t("skills.content")}>
              {!sel && <EmptyState>{t("skills.select")}</EmptyState>}
              {sel && (
                <>
                  <h2>{sel.name}</h2>
                  {sel.description && <p>{sel.description}</p>}
                  <p className="muted">
                    {sel.version && t("skills.version", { v: sel.version })} {t("skills.path", { p: sel.relPath })}
                  </p>
                  {file.status === "loading" && <Loading />}
                  {file.status === "error" && <ErrorPanel error={file.error} onRetry={file.reload} />}
                  {file.status === "ready" && file.data && (
                    <>
                      {file.data.truncated && <p className="notice notice-warn">{t("common.truncated")}</p>}
                      <PlainText text={file.data.content} label={t("skills.content")} />
                    </>
                  )}
                </>
              )}
            </div>
          </div>
        )}
      </AsyncView>
    </section>
  );
}
