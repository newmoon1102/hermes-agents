import { useState } from "react";
import { t, toolLabel } from "../i18n/vi";
import type { ToolItem } from "../state/agent";
import { PlainText } from "./PlainText";
import { ResultView } from "./ResultView";

const SUMMARY_KEYS = ["command", "path", "pattern", "url", "name", "text", "target", "query", "question", "action"];

/** Short one-line summary of a tool input (text only). */
export function summarizeInput(input: unknown): string {
  let out = "";
  if (input && typeof input === "object" && !Array.isArray(input)) {
    const o = input as Record<string, unknown>;
    for (const k of SUMMARY_KEYS) {
      if (typeof o[k] === "string" && o[k]) {
        out = o[k] as string;
        break;
      }
    }
    if (!out) out = JSON.stringify(input);
  } else if (typeof input === "string") {
    out = input;
  } else if (input != null) {
    out = JSON.stringify(input);
  }
  out = out.replace(/\s+/g, " ").trim();
  return out.length > 80 ? `${out.slice(0, 77)}...` : out;
}

function inputText(input: unknown): string {
  if (typeof input === "string") return input;
  try {
    return JSON.stringify(input, null, 2) ?? "";
  } catch {
    return String(input);
  }
}

/** Summary shown in the card head; adds counts for multi_edit and todo_write. */
export function toolSummary(name: string, input: unknown): string {
  const o = input && typeof input === "object" && !Array.isArray(input) ? (input as Record<string, unknown>) : null;
  if (name === "multi_edit" && o && Array.isArray(o.edits)) {
    const path = typeof o.path === "string" ? summarizeInput({ path: o.path }) : "";
    return `${path} (${t("tool.editsCount", { n: o.edits.length })})`.trim();
  }
  const changed = name === "doc_edit" || name === "pptx_edit" ? o?.edits : name === "sheet_edit" ? o?.cells : undefined;
  if (o && Array.isArray(changed)) {
    const path = typeof o.path === "string" ? summarizeInput({ path: o.path }) : "";
    return `${path} (${t("tool.editsCount", { n: changed.length })})`.trim();
  }
  if (name === "git_commit" && o && Array.isArray(o.files) && typeof o.message === "string") {
    return summarizeInput(t("tool.gitCommitCount", { n: o.files.length, message: o.message.split("\n")[0] ?? "" }));
  }
  if (name === "todo_write" && o && Array.isArray(o.todos)) return t("tool.todoCount", { n: o.todos.length });
  return summarizeInput(input);
}

export const isFailed = (tool: ToolItem): boolean => tool.phase === "error" || tool.phase === "denied" || tool.isError;
export const isActive = (tool: ToolItem): boolean => tool.phase === "requested" || tool.phase === "running" || tool.phase === "awaitingApproval";

/** Status word of a step row ("Đã chạy", "Đang chạy", ...). A failed step keeps "Đã chạy" and gets the red "thất bại" tag. */
function stepStatus(tool: ToolItem): string {
  switch (tool.phase) {
    case "awaitingApproval": return t("tool.step.waiting");
    case "denied": return t("tool.step.denied");
    case "requested":
    case "running": return t("tool.step.running");
    default: return t("tool.step.done");
  }
}

/** One step of a run as a row: status word, what it is, a short summary, a red tag when it failed. Opens to the input and output. */
export function ToolCard({ tool }: { tool: ToolItem }) {
  const [open, setOpen] = useState(false);
  const bodyId = `tool-body-${tool.callId}`;
  const failed = isFailed(tool);
  const summary = toolSummary(tool.name, tool.input);
  return (
    <li className={`tool-card${failed ? " tool-card-failed" : ""}`} data-phase={tool.phase}>
      <button
        type="button"
        className="btn tool-card-head"
        aria-expanded={open}
        aria-controls={bodyId}
        aria-label={`${tool.agent ? `${t("agents.by", { name: tool.agent })} - ` : ""}${tool.name}: ${open ? t("tool.collapse") : t("tool.expand")}`}
        onClick={() => setOpen((v) => !v)}
      >
        <span className="step-status">{stepStatus(tool)}</span>
        <span className="tool-name" title={tool.name}>{toolLabel(tool.name)}</span>
        {tool.agent ? <span className="chip agent-chip">{t("agents.by", { name: tool.agent })}</span> : null}
        <span className="tool-summary">{summary}</span>
        {failed && tool.phase !== "denied" && <span className="step-failed">{t("tool.step.failed")}</span>}
      </button>
      {open && (
        <div id={bodyId} className="tool-card-body">
          <h4 className="tool-sub">{t("tool.input")}</h4>
          <PlainText text={inputText(tool.input)} label={t("tool.input")} />
          {tool.output !== null && (
            <>
              <h4 className="tool-sub">{tool.isError ? t("tool.error") : t("tool.output")}</h4>
              {tool.isError ? <PlainText text={tool.output} label={t("tool.output")} /> : <ResultView name={tool.name} output={tool.output} />}
            </>
          )}
        </div>
      )}
    </li>
  );
}
