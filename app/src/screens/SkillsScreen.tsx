import { useId, useState } from "react";
import { skillGet, skillSave, skillsList } from "../api/commands";
import type { CommandError, SkillDoc } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { ErrorPanel } from "../components/ErrorPanel";
import { useLoad } from "../hooks/useLoad";
import { t, toCommandError } from "../i18n/vi";
import "../styles/library.css";

export const SKILL_NAME_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;

function SkillForm({ initial, isNew, onSaved }: {
  initial: SkillDoc | null; isNew: boolean; onSaved: (name: string) => void;
}) {
  const ids = { n: useId(), d: useId(), b: useId() };
  const [name, setName] = useState(initial?.name ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const [body, setBody] = useState(initial?.body ?? "");
  const [tried, setTried] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  const [ok, setOk] = useState(false);
  const [busy, setBusy] = useState(false);

  const nameBad = !SKILL_NAME_RE.test(name);
  const descBad = description.trim() === "";

  const submit = async () => {
    setTried(true); setOk(false); setError(null);
    if (nameBad || descBad) return;
    setBusy(true);
    try {
      await skillSave(name, description.trim(), body);
      setOk(true);
      onSaved(name);
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className="form" aria-label={t("skills.view")} noValidate onSubmit={(e) => { e.preventDefault(); void submit(); }}>
      {initial && <p className="muted">{t("skills.path", { p: initial.path })}</p>}
      <div className="field">
        <label htmlFor={ids.n}>{t("skills.name")}</label>
        <input id={ids.n} value={name} readOnly={!isNew} aria-invalid={tried && nameBad} onChange={(e) => setName(e.target.value)} />
        <p className="muted">{t("skills.nameHint")}</p>
        {tried && nameBad && <p className="field-error" role="alert">{t("skills.invalidName")}</p>}
      </div>
      <div className="field">
        <label htmlFor={ids.d}>{t("skills.description")}</label>
        <textarea id={ids.d} className="lib-textarea short" value={description} onChange={(e) => setDescription(e.target.value)} />
        {tried && descBad && <p className="field-error" role="alert">{t("skills.descriptionRequired")}</p>}
      </div>
      <div className="field">
        <label htmlFor={ids.b}>{t("skills.body")}</label>
        <textarea id={ids.b} className="lib-textarea" value={body} onChange={(e) => setBody(e.target.value)} />
      </div>
      {ok && <p className="notice" role="status">{t("common.saved")}</p>}
      {error && <ErrorPanel error={error} />}
      <div className="lib-actions">
        <button type="submit" className="btn btn-primary" disabled={busy}>{t("skills.save")}</button>
      </div>
    </form>
  );
}

function SkillLoader({ name, onSaved }: { name: string; onSaved: (n: string) => void }) {
  const load = useLoad(() => skillGet(name), [name]);
  return (
    <AsyncView load={load} isEmpty={() => false} empty={null}>
      {(doc) => <SkillForm key={doc.name + doc.path} initial={doc} isNew={false} onSaved={onSaved} />}
    </AsyncView>
  );
}

export function SkillsScreen() {
  const list = useLoad(skillsList, []);
  const [selected, setSelected] = useState<string | "new" | null>(null);

  return (
    <section className="screen" aria-labelledby="skills-title">
      <header className="screen-head"><h1 id="skills-title">{t("skills.title")}</h1></header>
      <div className="lib-toolbar">
        <button type="button" className="btn" onClick={() => setSelected("new")}>{t("skills.new")}</button>
      </div>
      <div className="split">
        <div className="split-list">
          <AsyncView load={list} isEmpty={(d) => d.length === 0} empty={<EmptyState>{t("skills.empty")}</EmptyState>}>
            {(items) => (
              <ul className="list" aria-label={t("skills.list")}>
                {items.map((s) => (
                  <li key={s.name}>
                    <button type="button" className="list-item" aria-current={selected === s.name} onClick={() => setSelected(s.name)}>
                      <strong>{s.name}</strong>
                      <span className="muted">{s.description}</span>
                      {s.updatedAt && <span className="muted">{t("skills.updated", { ts: s.updatedAt })}</span>}
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </AsyncView>
        </div>
        <div className="panel">
          {selected === null && <p className="muted">{t("skills.select")}</p>}
          {selected === "new" && <SkillForm key="new" initial={null} isNew onSaved={() => list.reload()} />}
          {selected !== null && selected !== "new" && <SkillLoader key={selected} name={selected} onSaved={() => list.reload()} />}
        </div>
      </div>
    </section>
  );
}
