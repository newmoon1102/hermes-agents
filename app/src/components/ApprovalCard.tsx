import type { MouseEvent } from "react";
import type { ApprovalDecision, DiffHunk, DiffLine } from "../api/types";
import { t } from "../i18n/vi";
import type { PendingApproval } from "../state/agent";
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

const DIFF_TOOLS = new Set(["write_file", "edit_file", "multi_edit"]);

/** The renderer is chosen by tool name, never by sniffing text the model controls. */
export function showsDiff(name: string, detail: string): boolean {
  return DIFF_TOOLS.has(name) && looksLikeDiff(detail);
}

export function ApprovalCard({
  approval, onDecide,
}: { approval: PendingApproval; onDecide: (decision: ApprovalDecision) => void }) {
  const disabled = approval.decided !== null;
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
        <p className="approval-summary">{approval.summary}</p>
      )}
      {approval.detail && (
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
        <button type="button" className="btn" disabled={disabled} onClick={decide("session")}>
          {t("approval.session")}
        </button>
        <button type="button" className="btn btn-danger" disabled={disabled} onClick={decide("deny")}>
          {t("approval.deny")}
        </button>
      </div>
      <p className="approval-hint" role="status">
        {disabled ? t("approval.sent") : (approval.name === "run_command" ? t("approval.sessionHintCommand") : t("approval.sessionHint", { name: approval.name }))}
      </p>
    </section>
  );
}
