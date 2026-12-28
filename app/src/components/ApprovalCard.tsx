import { createContext, useContext, type MouseEvent } from "react";
import type { ApprovalDecision, DiffHunk, DiffLine } from "../api/types";
import { t } from "../i18n/vi";
import type { PendingApproval } from "../state/agent";
import { parseAssignDetail, PERMISSION_LABEL, type AssignedTaskView } from "../state/tasks";
import { DiffView } from "./DiffView";
import { PlainText } from "./PlainText";

/** True when the text is a unified diff (has an @@ hunk header or ---/+++ file headers). */
export function looksLikeDiff(text: string): boolean {
  return /^@@ /m.test(text) || (/^--- /m.test(text) && /^\+\+\+ /m.test(text));
}

/** Parses unified diff text into hunks for DiffView. Never produces HTML. */
export function parseUnifiedDiff(text: string): DiffHunk[] {
  const hunks: DiffHunk[] = [];
  let cur: DiffHunk | null = null;
  const preamble: string[] = [];
  for (const raw of text.split("\n")) {
    if (raw.startsWith("@@")) {
      cur = { header: raw, lines: [] };
      hunks.push(cur);
    } else if (!cur) {
      if (raw !== "") preamble.push(raw);
    } else {
      let line: DiffLine;
      if (raw.startsWith("+")) line = { op: "add", oldLine: null, newLine: null, text: raw.slice(1) };
      else if (raw.startsWith("-")) line = { op: "remove", oldLine: null, newLine: null, text: raw.slice(1) };
      else line = { op: "context", oldLine: null, newLine: null, text: raw.startsWith(" ") ? raw.slice(1) : raw };
      cur.lines.push(line);
    }
  }
  if (preamble.length > 0) hunks.unshift({ header: preamble.join("\n"), lines: [] });
  return hunks;
}

const DIFF_TOOLS = new Set(["write_file", "edit_file", "multi_edit", "doc_edit", "sheet_edit", "pptx_edit"]);

/** The renderer is chosen by tool name, never by sniffing text the model controls. */
export function showsDiff(name: string, detail: string): boolean {
  return DIFF_TOOLS.has(name) && looksLikeDiff(detail);
}

/** What "allow for this session" covers: the chat session, or one run of a background task. */
export const ApprovalScope = createContext<"chat" | "task">("chat");

/** Tools whose card has no "allow for this session" button: they ask every time (mirrors `session_allowable` in Rust). */
export const ALWAYS_ASK = new Set(["run_command", "assign_task", "git_init", "git_commit", "git_branch", "git_publish", "github"]);

function sessionHint(name: string, scope: "chat" | "task"): string {
  if (ALWAYS_ASK.has(name)) return t("approval.alwaysAsk");
  return t(scope === "task" ? "approval.task.sessionHint" : "approval.sessionHint", { name });
}

const number = (n: number) => n.toLocaleString("vi-VN");

/** Every task of an `assign_task` call. All texts come from the model and are rendered as text. */
function AssignedTasks({ tasks }: { tasks: AssignedTaskView[] }) {
  return (
    <div className="approval-tasks" role="group" aria-label={t("approval.assign.list")} tabIndex={0}>
      <ol>
        {tasks.map((x, i) => (
          <li key={i}>
            <strong>{x.title}</strong>
            <dl>
              <dt>{t("tasks.filter.folder")}</dt><dd className="path">{x.workspace}</dd>
              <dt>{t("tasks.form.permission")}</dt><dd>{t(PERMISSION_LABEL[x.permission])}</dd>
              <dt>{t("tasks.form.limits")}</dt>
              <dd>{t("approval.assign.limits", { rounds: number(x.maxRounds), minutes: number(x.maxMinutes), tokens: number(x.maxTokens) })}</dd>
              {x.model !== null && <><dt>Model</dt><dd>{x.model}</dd></>}
              {x.skill !== null && <><dt>{t("nav.skills")}</dt><dd>{x.skill}</dd></>}
              <dt>{t("tasks.detail.request")}</dt><dd className="approval-task-text">{x.request}</dd>
              {x.doneWhen !== null && <><dt>{t("tasks.detail.doneWhen")}</dt><dd className="approval-task-text">{x.doneWhen}</dd></>}
            </dl>
          </li>
        ))}
      </ol>
    </div>
  );
}

export function ApprovalCard({
  approval, onDecide,
}: { approval: PendingApproval; onDecide: (decision: ApprovalDecision) => void }) {
  const disabled = approval.decided !== null;
  const scope = useContext(ApprovalScope);
  const assigned = approval.name === "assign_task" && approval.detail ? parseAssignDetail(approval.detail) : null;
  // A second click of a double click may land on the next card once this one goes away: never let it decide.
  const decide = (decision: ApprovalDecision) => (ev: MouseEvent) => {
    if (ev.detail <= 1) onDecide(decision);
  };
  const titleId = `approval-title-${approval.callId}`;
  const agentId = `approval-agent-${approval.callId}`;
  return (
    <section className="approval-card" role="group" aria-labelledby={approval.agent ? `${agentId} ${titleId}` : titleId} data-call-id={approval.callId}>
      <h3 id={titleId} className="approval-title">
        {t("approval.title")}: <span className="tool-name">{approval.name}</span>
      </h3>
      {approval.agent ? <p className="approval-agent"><span id={agentId} className="chip agent-chip">{t("agents.by", { name: approval.agent })}</span></p> : null}
      {approval.name === "web_fetch" ? (
        <p className="approval-summary">
          <span className="approval-url-label">{t("approval.fetchUrl")}: </span>
          <strong className="approval-url">{approval.summary}</strong>
        </p>
      ) : approval.name === "web_search" ? (
        <p className="approval-summary">
          <span className="approval-url-label">{t("approval.searchQuery")}: </span>
          <strong className="approval-url">{approval.summary}</strong>
        </p>
      ) : (
        <p className="approval-summary">{assigned ? t("approval.assign.summary", { n: assigned.length }) : approval.summary}</p>
      )}
      {assigned ? <AssignedTasks tasks={assigned} /> : approval.detail && (
        <div className="approval-detail">
          <h4 className="tool-sub">{t("approval.detail")}</h4>
          {showsDiff(approval.name, approval.detail)
            ? <DiffView hunks={parseUnifiedDiff(approval.detail)} />
            : <PlainText text={approval.detail} label={t("approval.detail")} />}
        </div>
      )}
      <div className="approval-actions">
        <button type="button" className="btn btn-primary" disabled={disabled} onClick={decide("once")}>
          {t("approval.once")}
        </button>
        {!ALWAYS_ASK.has(approval.name) && (
          <button type="button" className="btn" disabled={disabled} onClick={decide("session")}>
            {t(scope === "task" ? "approval.task.session" : "approval.session")}
          </button>
        )}
        <button type="button" className="btn btn-danger" disabled={disabled} onClick={decide("deny")}>
          {t("approval.deny")}
        </button>
      </div>
      <p className="approval-hint" role="status">
        {disabled ? t("approval.sent") : sessionHint(approval.name, scope)}
      </p>
    </section>
  );
}
