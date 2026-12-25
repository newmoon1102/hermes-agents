import { useCallback, useEffect, useId, useState } from "react";
import { taskGit } from "../api/commands";
import type { CommandError, GitChange, GitOverview } from "../api/types";
import { t, toCommandError, type ViKey } from "../i18n/vi";
import { ErrorPanel } from "./ErrorPanel";

/** Plain-words label of the two status letters of `git status --porcelain` (staged, not staged). */
export function changeLabel(c: GitChange): ViKey {
  const s = c.status;
  if (s === "??") return "tasks.git.s.untracked";
  if (s.includes("U") || s === "AA" || s === "DD") return "tasks.git.s.conflict";
  if (s.includes("R") || s.includes("C")) return "tasks.git.s.renamed";
  if (s.includes("D")) return "tasks.git.s.deleted";
  if (s.includes("A")) return "tasks.git.s.added";
  if (s.includes("M")) return "tasks.git.s.modified";
  return "tasks.git.s.other";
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
                  <span className="badge" title={c.status.trim() || undefined}>{t(changeLabel(c))}</span> <span className="path">{c.path}</span>
                </li>
              ))}
            </ul>
            {ov.moreChanges > 0 && <p className="muted">{t("tasks.git.more", { n: ov.moreChanges })}</p>}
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
