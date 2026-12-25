import { useCallback, useEffect, useId, useState } from "react";
import { taskGit } from "../api/commands";
import type { CommandError, GitChange, GitOverview } from "../api/types";
import { t, toCommandError, type ViKey } from "../i18n/vi";
import { ErrorPanel } from "./ErrorPanel";

export type GitLetter = "M" | "A" | "D" | "R" | "U" | "!" | string;

/** The letter git shows for a change (colour comes from `.gs-<letter>`) and its plain-words name. */
export function changeKind(c: GitChange): { letter: GitLetter; label: ViKey } {
  const s = c.status;
  if (s === "??") return { letter: "U", label: "tasks.git.s.untracked" };
  if (s.includes("U") || s === "AA" || s === "DD") return { letter: "!", label: "tasks.git.s.conflict" };
  if (s.includes("R") || s.includes("C")) return { letter: "R", label: "tasks.git.s.renamed" };
  if (s.includes("D")) return { letter: "D", label: "tasks.git.s.deleted" };
  if (s.includes("A")) return { letter: "A", label: "tasks.git.s.added" };
  if (s.includes("M")) return { letter: "M", label: "tasks.git.s.modified" };
  return { letter: s.trim().charAt(0) || "?", label: "tasks.git.s.other" };
}

/** Name for screen readers and the tooltip: the change, and whether it is staged. */
export function changeTitle(c: GitChange): string {
  const { label } = changeKind(c);
  if (c.status === "??") return t(label);
  const staged = c.status.charAt(0) !== " ";
  const unstaged = c.status.charAt(1) !== " ";
  const where = staged && unstaged ? "tasks.git.both" : staged ? "tasks.git.staged" : "tasks.git.unstaged";
  return `${t(label)} (${t(where)})`;
}

function ChangeBadge({ change }: { change: GitChange }) {
  const { letter } = changeKind(change);
  const title = changeTitle(change);
  const cls = letter.length === 1 && "MADRU!".includes(letter) ? (letter === "!" ? "conflict" : letter) : "other";
  return <span className={`gs gs-${cls}`} role="img" aria-label={title} title={title}>{letter}</span>;
}

/**
 * Read-only git facts about the task's working folder: branch, uncommitted changes, recent commits.
 * Read again when `refreshKey` changes (the task changed state) and on the button.
 */
export function TaskGit({ taskId, refreshKey }: { taskId: string; refreshKey: string }) {
  const titleId = useId();
  const [ov, setOv] = useState<GitOverview | null>(null);
  const [error, setError] = useState<CommandError | null>(null);
  const [loading, setLoading] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const reload = useCallback(() => setAttempt((n) => n + 1), []);

  useEffect(() => {
    let current = true;
    setLoading(true);
    taskGit(taskId).then(
      (o) => { if (current) { setOv(o); setError(null); setLoading(false); } },
      (e) => { if (current) { setError(toCommandError(e)); setLoading(false); } },
    );
    return () => { current = false; };
  }, [taskId, refreshKey, attempt]);

  if (error) return <ErrorPanel error={error} onRetry={reload} />;
  const head = (
    <div className="tgit-head">
      <h2 id={titleId}>{t("tasks.git.title")}</h2>
      <button type="button" className="btn" disabled={loading} onClick={reload}>{t("tasks.git.refresh")}</button>
    </div>
  );
  let body;
  if (!ov) body = <p className="muted" role="status">{t("tasks.git.loading")}</p>;
  else if (ov.gitMissing) body = <p className="muted">{t("tasks.git.missing")}</p>;
  else if (!ov.isRepo) body = <p className="muted">{t("tasks.git.notRepo")}</p>;
  else {
    const track = [
      ov.upstream ? t("tasks.git.tracking", { upstream: ov.upstream }) : "",
      ov.ahead > 0 ? t("tasks.git.ahead", { n: ov.ahead }) : "",
      ov.behind > 0 ? t("tasks.git.behind", { n: ov.behind }) : "",
    ].filter(Boolean).join(", ");
    body = (
      <>
        <p>
          <strong>{ov.detached || !ov.branch ? t("tasks.git.detached") : t("tasks.git.branch", { name: ov.branch })}</strong>
          {track && <span className="muted"> ({track})</span>}
        </p>
        {ov.changes.length === 0 ? <p>{t("tasks.git.clean")}</p> : (
          <>
            <p className="muted">{t("tasks.git.changes", { n: ov.changes.length + ov.moreChanges })}</p>
            <ul className="tgit-changes">
              {ov.changes.map((c) => (
                <li key={`${c.status}${c.path}`}>
                  <ChangeBadge change={c} /> <span className="path">{c.path}</span>
                </li>
              ))}
            </ul>
            {ov.moreChanges > 0 && <p className="muted">{t("tasks.git.more", { n: ov.moreChanges })}</p>}
            <p className="muted tgit-legend">{t("tasks.git.legend")}</p>
          </>
        )}
        {ov.recent.length > 0 && (
          <>
            <p className="muted">{t("tasks.git.recent")}</p>
            <ul className="tgit-log">
              {ov.recent.map((c) => <li key={c.hash}><span className="path">{c.hash}</span> {c.subject}</li>)}
            </ul>
          </>
        )}
        <p className="muted">{t("tasks.git.note")}</p>
      </>
    );
  }
  return <section className="panel tgit" aria-labelledby={titleId}>{head}{body}</section>;
}
