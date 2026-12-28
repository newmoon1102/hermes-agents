import { useEffect, useId, useRef, useState } from "react";
import { skillFiles, skillGet, skillSave, skillsList, skillsSearch } from "../api/commands";
import type { CommandError, SkillDoc, SkillHit } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { GrowingTextarea } from "../components/GrowingTextarea";
import { MasterDetail } from "../components/MasterDetail";
import { Icon, SkillDetail, SkillTree } from "../components/SkillBrowser";
import { SkillUpload } from "../components/SkillUpload";
import { ErrorPanel } from "../components/ErrorPanel";
import { clearInstallFailure, recordInstallFailure, useInstallFailures } from "../state/skillInstallErrors";
import { useLoad } from "../hooks/useLoad";
import { errorText, t, toCommandError } from "../i18n/vi";
import "../styles/library.css";

export const SKILL_NAME_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;

function SkillForm({ initial, draft, isNew, onSaved, onClean, onCancel }: {
  initial: SkillDoc | null; draft?: string; isNew: boolean; onSaved: (name: string) => void; onClean?: (clean: boolean) => void; onCancel?: () => void;
}) {
  const ids = { n: useId(), d: useId(), b: useId() };
  const [name, setName] = useState(initial?.name ?? "");
  const [description, setDescription] = useState(initial?.description ?? draft?.split("\n")[0].slice(0, 200) ?? "");
  const [body, setBody] = useState(initial?.body ?? draft ?? "");
  const [tried, setTried] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  const [ok, setOk] = useState(false);
  const [busy, setBusy] = useState(false);

  // Tells the parent whether everything in the form is saved, also when it is edited while saving.
  const edits = useRef(0);
  const edited = () => { edits.current += 1; onClean?.(false); };

  const nameBad = !SKILL_NAME_RE.test(name);
  const descBad = description.trim() === "";

  const submit = async () => {
    setTried(true); setOk(false); setError(null);
    if (nameBad || descBad) { document.getElementById(nameBad ? ids.n : ids.d)?.focus(); return; }
    setBusy(true);
    const saving = edits.current;
    try {
      await skillSave(name, description.trim(), body);
      setOk(true);
      if (edits.current === saving) onClean?.(true);
      onSaved(name);
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className="form" aria-label={t("skills.view")} noValidate onChange={edited} onSubmit={(e) => { e.preventDefault(); void submit(); }}>
      {onCancel && (
        <div className="pane-head skill-head">
          <div className="skill-head-row">
            <div className="skill-title"><h2>{name}</h2></div>
            <button type="button" className="btn" disabled={busy} onClick={onCancel}>{t("skills.cancelEdit")}</button>
            <button type="submit" className="btn btn-primary" disabled={busy}>{t("skills.save")}</button>
          </div>
          {error && <ErrorPanel error={error} />}
        </div>
      )}
      {initial && <p className="muted">{t("skills.path", { p: initial.path })}</p>}
      <div className="field">
        <label htmlFor={ids.n}>{t("skills.name")}</label>
        <input id={ids.n} value={name} readOnly={!isNew} aria-invalid={tried && nameBad} onChange={(e) => setName(e.target.value)} />
        <p className="muted">{t("skills.nameHint")}</p>
        {tried && nameBad && <p className="field-error" role="alert">{t("skills.invalidName")}</p>}
      </div>
      <div className="field">
        <label htmlFor={ids.d}>{t("skills.description")}</label>
        <GrowingTextarea id={ids.d} className="lib-textarea short" value={description} onChange={(e) => setDescription(e.target.value)} />
        {tried && descBad && <p className="field-error" role="alert">{t("skills.descriptionRequired")}</p>}
      </div>
      <div className="field">
        <label htmlFor={ids.b}>{t("skills.body")}</label>
        <GrowingTextarea id={ids.b} className="lib-textarea" value={body} onChange={(e) => setBody(e.target.value)} />
      </div>
      {!onCancel && (
        <div className="sticky-foot">
          {ok && <p className="notice" role="status">{t("common.saved")}</p>}
          {error && <ErrorPanel error={error} />}
          <button type="submit" className="btn btn-primary" disabled={busy}>{t("skills.save")}</button>
        </div>
      )}
    </form>
  );
}

function SkillEditor({ name, onSaved, onCancel }: { name: string; onSaved: (n: string) => void; onCancel: () => void }) {
  const load = useLoad(() => skillGet(name), [name]);
  return (
    <AsyncView load={load} isEmpty={() => false} empty={null}>
      {(doc) => <SkillForm key={doc.name + doc.path} initial={doc} isNew={false} onSaved={onSaved} onCancel={onCancel} />}
    </AsyncView>
  );
}

/** Search by name or text. Empty box: no search, `hits` is null. A newer query always wins over an older answer. */
function useSkillSearch(query: string) {
  const [state, setState] = useState<{ q: string; hits: SkillHit[] | null; failed: boolean }>({ q: "", hits: null, failed: false });
  const q = query.trim();
  useEffect(() => {
    if (q === "") return;
    let current = true;
    const timer = setTimeout(() => {
      skillsSearch(q).then(
        (hits) => { if (current) setState({ q, hits, failed: false }); },
        () => { if (current) setState({ q, hits: [], failed: true }); },
      );
    }, 250);
    return () => { current = false; clearTimeout(timer); };
  }, [q]);
  if (q === "") return { q, hits: null, pending: false, failed: false };
  return { q, hits: state.q === q ? state.hits : null, pending: state.q !== q, failed: state.q === q && state.failed };
}

const MATCH_KEY = { name: "skills.matchName", description: "skills.matchDescription", body: "skills.matchBody" } as const;

/** `prefill`: open a new skill with this request already written in it. */
export function SkillsScreen({ prefill }: { prefill?: string } = {}) {
  const list = useLoad(skillsList, []);
  const [query, setQuery] = useState("");
  const search = useSkillSearch(query);
  const [notice, setNotice] = useState<string | null>(null);
  const [selected, setSelectedState] = useState<string | "@new" | "@upload" | null>(prefill ? "@new" : null);
  const failures = useInstallFailures();
  // Id of the upload panel currently on screen (null when it is not shown). Completions from an older panel are "stale".
  const [uploadId, setUploadId] = useState(0);
  const activeUpload = useRef<number | null>(null);
  const seq = useRef(0);
  const [open, setOpen] = useState(Boolean(prefill));
  const openRef = useRef(open);
  openRef.current = open;
  const [newId, setNewId] = useState(0);
  const newSaved = useRef(false);
  // The picked skill's tree and file.
  const [expanded, setExpanded] = useState(true);
  const [file, setFile] = useState("SKILL.md");
  const [editing, setEditing] = useState(false);
  const [flash, setFlash] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const skill = selected !== null && selected !== "@new" && selected !== "@upload" ? selected : null;
  const tree = useLoad(async () => (skill ? { skill, files: await skillFiles(skill) } : null), [skill, version]);
  // The loader keeps its last answer while it loads the next one: only the picked skill's counts.
  const files = tree.data && tree.data.skill === skill ? tree.data.files : null;
  const filesError = tree.status === "error" ? tree.error : null;
  const resetView = () => { setExpanded(true); setFile("SKILL.md"); setEditing(false); setFlash(null); };

  const select = (v: string | "@new" | "@upload" | null) => {
    if (v !== "@upload") activeUpload.current = null;
    if (v !== selected) resetView();
    setSelectedState(v);
    setOpen(v !== null);
  };
  const openNew = () => {
    // A form that was saved is done: the next "new" starts empty.
    if (newSaved.current) { newSaved.current = false; setNewId((n) => n + 1); }
    select("@new");
  };
  const pickSkill = (name: string) => {
    // A second click on the shown skill folds its tree; after "back" it only shows the skill again.
    if (name === selected && open) setExpanded((x) => !x);
    select(name);
  };
  const pickFile = (path: string) => {
    setFile(path);
    setEditing(false);
    setFlash(null);
    setOpen(true);
  };
  const openUpload = () => {
    setOpen(true);
    if (activeUpload.current !== null) return;
    seq.current += 1;
    activeUpload.current = seq.current;
    setUploadId(seq.current);
    setSelectedState("@upload");
  };

  return (
    <section className="screen screen-fixed" aria-labelledby="skills-title">
      <header className="screen-head">
        <h1 id="skills-title">{t("skills.title")}</h1>
        <div className="skill-actions">
          <button type="button" className="btn skill-btn" onClick={openUpload}><Icon name="upload" />{t("skills.upload")}</button>
          <button type="button" className="btn btn-primary skill-btn" onClick={openNew}><Icon name="plus" />{t("skills.new")}</button>
        </div>
      </header>
      {notice && <p className="notice" role="status">{notice}</p>}
      {failures.map(({ name, error }) => (
        <div key={name} className="panel panel-error" role="alert">
          <p className="panel-title"><span aria-hidden="true">⚠ </span>{t("skills.upload.failed", { n: name })}</p>
          <p className="muted">{errorText(error.code)}</p>
          <p className="muted">{t("common.errorCode", { code: error.code })}</p>
          {error.message && <p className="muted">{error.message}</p>}
          {error.detail && <p className="muted">{t("common.detail", { detail: error.detail })}</p>}
          <button type="button" className="btn" aria-label={t("skills.upload.dismiss", { n: name })} onClick={() => clearInstallFailure(name)}>
            {t("common.close")}
          </button>
        </div>
      ))}
      <MasterDetail
        open={open} onBack={() => setOpen(false)} backLabel={t("skills.back")} detailKey={selected}
        toolbar={(list.data?.length ?? 0) > 0 && (
          <div className="lib-toolbar">
            <input
              type="search" value={query} aria-label={t("skills.search")} placeholder={t("skills.searchPlaceholder")} maxLength={200}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Escape") setQuery(""); }}
            />
          </div>
        )}
        list={
          <AsyncView load={list} isEmpty={(d) => d.length === 0} empty={<EmptyState>{t("skills.empty")}</EmptyState>}>
            {(items) => {
              const byName = new Map((search.hits ?? []).map((h) => [h.name, h]));
              const shown = search.hits === null ? items : items.filter((s) => byName.has(s.name));
              return (
                <>
                  {search.q !== "" && search.pending && <p className="muted" role="status">{t("skills.searching")}</p>}
                  {search.failed && <p className="field-error" role="alert">{t("skills.searchFailed")}</p>}
                  {search.q !== "" && !search.pending && !search.failed && shown.length === 0 && (
                    <p className="muted" role="status">{t("skills.noMatch", { q: search.q })}</p>
                  )}
                  {!(search.q !== "" && search.hits === null) && (
                    <ul className="list" aria-label={t("skills.list")}>
                      {shown.map((s) => {
                        const hit = byName.get(s.name);
                        return (
                          <li key={s.name} className="skill-item" data-selected={selected === s.name}>
                            <button type="button" className="list-item" aria-current={selected === s.name} aria-expanded={selected === s.name && expanded} onClick={() => pickSkill(s.name)}>
                              <strong><span className="skill-caret" aria-hidden="true">{selected === s.name && expanded ? "▾" : "▸"}</span>{s.name}</strong>
                              <span className="muted skill-clip">{s.description}</span>
                              {hit && hit.field !== "name" && (
                                <span className="skill-hit"><em>{t(MATCH_KEY[hit.field])}</em>{hit.snippet ? `: ${hit.snippet}` : ""}</span>
                              )}
                            </button>
                            {selected === s.name && expanded && files && <SkillTree key={s.name} skill={s.name} files={files} current={editing ? "SKILL.md" : file} onPick={pickFile} />}
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </>
              );
            }}
          </AsyncView>
        }
        detail={
          <>
            {selected === null && <p className="muted">{t("skills.select")}</p>}
            {selected === "@new" && <SkillForm key={`new-${newId}`} initial={null} draft={newId === 0 ? prefill : undefined} isNew onClean={(c) => { newSaved.current = c; }} onSaved={() => list.reload()} />}
            {selected === "@upload" && (() => {
              const id = uploadId;
              return (
                <SkillUpload key={id} onInstalled={(n) => {
                  list.reload();
                  clearInstallFailure(n);
                  // Switch to the new skill only if the panel that started this install is still the one on screen.
                  if (activeUpload.current === id) { 
                    activeUpload.current = null;
                    // After "back" the new skill waits in the hidden pane: say that it is there.
                    setNotice(openRef.current ? null : t("skills.upload.done", { n }));
                    resetView();
                    setSelectedState(n);
                  }
                  else { setNotice(t("skills.upload.done", { n })); }
                }} onFailed={(err, name) => { setNotice(null); recordInstallFailure(name, err); }} onClose={() => select(null)} />
              );
            })()}
            {skill !== null && editing && (
              <SkillEditor key={skill} name={skill} onCancel={() => setEditing(false)} onSaved={() => {
                setEditing(false);
                setFile("SKILL.md");
                setFlash(t("common.saved"));
                setVersion((n) => n + 1);
                list.reload();
              }} />
            )}
            {skill !== null && !editing && (
              <SkillDetail
                key={skill} name={skill} file={file} version={version} flash={flash} files={files} filesError={filesError}
                info={list.data?.find((x) => x.name === skill)}
                onEdit={() => { setFlash(null); setEditing(true); }}
                onFileSaved={() => {
                  setFlash(t("common.saved"));
                  setVersion((n) => n + 1);
                  list.reload();
                }}
                onDeleted={(n) => {
                  list.reload();
                  select(null);
                  setNotice(t("skills.deleted", { n }));
                }}
              />
            )}
          </>
        }
      />
    </section>
  );
}
