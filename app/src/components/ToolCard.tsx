import { useState } from "react";
import { t } from "../i18n/vi";
import type { ToolItem } from "../state/agent";
import { PlainText } from "./PlainText";

const SUMMARY_KEYS = ["command", "path", "pattern", "name", "text", "target"];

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

/** Collapsible card for one tool call; collapsed by default. All content is rendered as text. */
export function ToolCard({ tool }: { tool: ToolItem }) {
  const [open, setOpen] = useState(false);
  const bodyId = `tool-body-${tool.callId}`;
  const failed = tool.phase === "error" || tool.phase === "denied" || tool.isError;
  return (
    <li className={`tool-card${failed ? " tool-card-failed" : ""}`} data-phase={tool.phase}>
      <button
        type="button"
        className="btn tool-card-head"
        aria-expanded={open}
        aria-controls={bodyId}
        aria-label={`${tool.name}: ${open ? t("tool.collapse") : t("tool.expand")}`}
        onClick={() => setOpen((v) => !v)}
      >
        <span className="tool-name">{tool.name}</span>
        <span className="tool-summary">{summarizeInput(tool.input)}</span>
        <span className="chip tool-chip">{t(`tool.phase.${tool.phase}`)}</span>
      </button>
      {open && (
        <div id={bodyId} className="tool-card-body">
          <h4 className="tool-sub">{t("tool.input")}</h4>
          <PlainText text={inputText(tool.input)} label={t("tool.input")} />
          {tool.output !== null && (
            <>
              <h4 className="tool-sub">{tool.isError ? t("tool.error") : t("tool.output")}</h4>
              <PlainText text={tool.output} label={t("tool.output")} />
            </>
          )}
        </div>
      )}
    </li>
  );
}
