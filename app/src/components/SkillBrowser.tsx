/** The file tree of one skill and the pane that shows the picked file, with the skill's actions. */
import { useState } from "react";
import { skillArchive, skillExport, skillFile, skillFileSave } from "../api/commands";
import type { CommandError, SkillExportReport, SkillFile, SkillInfo } from "../api/types";
import { useLoad } from "../hooks/useLoad";
import { t, toCommandError } from "../i18n/vi";
import { ErrorPanel } from "./ErrorPanel";
import { Loading } from "./Loading";

const PATHS = {
  plus: "M12 5v14M5 12h14",
  upload: "M12 16V4M7 9l5-5 5 5M4 20h16",
  download: "M12 4v12M7 11l5 5 5-5M4 20h16",
  edit: "M4 20l4-1L19 8l-3-3L5 16zM14 7l3 3",
  trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13",
  folder: "M3 6h6l2 2h10v11H3z",
  file: "M6 3h8l4 4v14H6zM14 3v4h4",
};

export function Icon({ name }: { name: keyof typeof PATHS }) {
  return (
    <svg className="skill-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={PATHS[name]} />
    </svg>
  );
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function formatDay(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleDateString("vi-VN", { day: "2-digit", month: "2-digit", year: "numeric" });
}

interface Dir { dirs: Map<string, Dir>; files: { name: string; path: string }[]; }

function toTree(files: SkillFile[]): Dir {
  const root: Dir = { dirs: new Map(), files: [] };
  for (const f of files) {
    const parts = f.path.split("/");
    let dir = root;
    for (const part of parts.slice(0, -1)) {
      let next = dir.dirs.get(part);
      if (!next) { next = { dirs: new Map(), files: [] }; dir.dirs.set(part, next); }
      dir = next;
    }
    dir.files.push({ name: parts[parts.length - 1], path: f.path });
  }
  return root;
}

export function SkillTree({ skill, files, current, onPick }: { skill: string; files: SkillFile[]; current: string; onPick: (path: string) => void }) {
  const [closed, setClosed] = useState<Set<string>>(new Set());
  const toggle = (key: string) => setClosed((c) => {
    const next = new Set(c);
    if (!next.delete(key)) next.add(key);
    return next;
  });
  const file = (f: { name: string; path: string }, depth: number) => (
    <button key={f.path} type="button" className="skill-node" style={{ paddingLeft: `${0.5 + depth * 1.1}rem` }} aria-current={current === f.path} onClick={() => onPick(f.path)}>
      <span className="skill-caret" />
      <Icon name="file" />
      <span className="skill-node-name">{f.name}</span>
    </button>
  );
  const level = (dir: Dir, prefix: string, depth: number) => {
    // SKILL.md leads, then folders, then the other files.
    const first = prefix === "" ? dir.files.filter((f) => f.path === "SKILL.md") : [];
    const rest = dir.files.filter((f) => !first.includes(f));
    return (
      <>
        {first.map((f) => file(f, depth))}
        {[...dir.dirs].sort(([a], [b]) => a.localeCompare(b)).map(([name, child]) => {
          const key = `${prefix}${name}/`;
          const open = !closed.has(key);
          return (
            <div key={key}>
              <button type="button" className="skill-node skill-folder" style={{ paddingLeft: `${0.5 + depth * 1.1}rem` }} aria-expanded={open} onClick={() => toggle(key)}>
                <span className="skill-caret" aria-hidden="true">{open ? "▾" : "▸"}</span>
                <Icon name="folder" />
                <span className="skill-node-name">{name}</span>
              </button>
              {open && level(child, key, depth + 1)}
            </div>
          );
        })}
        {rest.map((f) => file(f, depth))}
      </>
    );
  };
  return <div className="skill-tree" role="group" aria-label={t("skills.tree", { n: skill })}>{level(toTree(files), "", 0)}</div>;
}

/** The path bar and content of one file. A text file other than `SKILL.md` (which has its own form) can be edited. */
function FileView({ skill, path, size, onSaved }: { skill: string; path: string; size: number | undefined; onSaved: () => void }) {
  const load = useLoad(() => skillFile(skill, path), []);
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  const editable = path !== "SKILL.md";
  const save = async () => {
    if (draft === null) return;
    setBusy(true);
    setError(null);
    try {
      await skillFileSave(skill, path, draft);
      onSaved();
    } catch (e) {
      setError(toCommandError(e));
      setBusy(false);
    }
  };
  const text = load.status === "error" ? null : load.data;
  const readOnly = load.status === "error" && (load.error.code === "E_PARSE" || load.error.code === "E_LIMIT");

  return (
    <>
      <div className="skill-pathbar">
        <code>{skill}/{path}</code>
        <span>{size === undefined ? "" : formatSize(size)}{readOnly ? ` · ${t("skills.readOnly")}` : ""}</span>
        {editable && text !== null && draft === null && (
          <button type="button" className="btn skill-btn" onClick={() => setDraft(text)}><Icon name="edit" />{t("skills.editFile")}</button>
        )}
        {draft !== null && (
          <span className="skill-actions">
            <button type="button" className="btn" disabled={busy} onClick={() => { setDraft(null); setError(null); }}>{t("skills.cancelEdit")}</button>
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void save()}>{t("skills.saveFile")}</button>
          </span>
        )}
      </div>
      {error && <ErrorPanel error={error} />}
      {draft !== null ? (
        <textarea className="skill-file-edit" aria-label={t("skills.fileContent", { p: path })} spellCheck={false} value={draft} onChange={(e) => setDraft(e.target.value)} />
      ) : load.status === "error" ? (
        load.error.code === "E_PARSE" ? <p className="muted skill-noview">{t("skills.binary")}</p>
          : load.error.code === "E_LIMIT" ? <p className="muted skill-noview">{t("skills.tooBig")}</p>
          : <ErrorPanel error={load.error} onRetry={load.reload} />
      ) : text === null ? <Loading /> : <pre className="skill-source">{text}</pre>}
    </>
  );
}

interface DetailProps {
  name: string;
  info: SkillInfo | undefined;
  files: SkillFile[] | null;
  filesError: CommandError | null;
  file: string;
  /** Changes after a save, so that the file is read again. */
  version: number;
  flash: string | null;
  onEdit: () => void;
  onFileSaved: () => void;
  onDeleted: (name: string) => void;
}

export function SkillDetail({ name, info, files, filesError, file, version, flash, onEdit, onFileSaved, onDeleted }: DetailProps) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [more, setMore] = useState(false);
  const [exported, setExported] = useState<SkillExportReport | null>(null);
  const [error, setError] = useState<CommandError | null>(null);

  const act = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    setExported(null);
    try {
      await work();
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setBusy(false);
    }
  };
  const doExport = () => act(async () => setExported(await skillExport(name)));
  const doDelete = () => act(async () => { await skillArchive(name); onDeleted(name); });

  const entry = files?.find((f) => f.path === file);
  const about = [files ? t("skills.fileCount", { n: files.length }) : null, info?.updatedAt ? t("skills.updated", { ts: formatDay(info.updatedAt) }) : null];

  return (
    <div className="skill-view">
      <div className="pane-head skill-head">
        <div className="skill-head-row">
          <div className="skill-title">
            <h2>{name}</h2>
            <span className="muted">{about.filter(Boolean).join(" · ")}</span>
          </div>
          <button type="button" className="btn skill-btn" onClick={onEdit}><Icon name="edit" />{t("skills.edit")}</button>
          <button type="button" className="btn skill-btn" disabled={busy} title={t("skills.exportHint")} onClick={() => void doExport()}><Icon name="download" />{t("skills.export")}</button>
          <button type="button" className="btn btn-danger btn-icon" aria-label={t("skills.delete")} title={t("skills.delete")} onClick={() => setAsking(true)}><Icon name="trash" /></button>
        </div>
        {asking && (
          <div role="group" aria-label={t("skills.delete")} className="skill-delete-ask">
            <p>{t("skills.deleteAsk", { n: name })}</p>
            <button type="button" className="btn" disabled={busy} autoFocus onClick={() => { setAsking(false); setError(null); }}>{t("skills.deleteCancel")}</button>
            <button type="button" className="btn btn-danger" disabled={busy} onClick={() => void doDelete()}>{t("skills.deleteYes")}</button>
          </div>
        )}
        {flash && <p className="notice" role="status">{flash}</p>}
        {exported && (
          <div className="notice" role="status">
            <p>{t("skills.exported", { p: exported.path, n: exported.files.length })}</p>
            {exported.warnings.length > 0 && <ul>{exported.warnings.map((w) => <li key={w}>{w}</li>)}</ul>}
          </div>
        )}
        {error && <ErrorPanel error={error} />}
      </div>
      {info && (
        <div className="skill-about">
          <p className={more ? undefined : "skill-clip"}>{info.description}</p>
          <button type="button" className="skill-link" aria-expanded={more} onClick={() => setMore(!more)}>{t(more ? "skills.less" : "skills.more")}</button>
        </div>
      )}
      {filesError && <ErrorPanel error={filesError} />}
      <FileView key={`${file}#${version}`} skill={name} path={file} size={entry?.sizeBytes} onSaved={onFileSaved} />
    </div>
  );
}
