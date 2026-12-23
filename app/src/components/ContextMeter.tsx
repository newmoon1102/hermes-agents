import { t } from "../i18n/vi";
import type { ContextInfo } from "../state/agent";

/** Percent of the budget in use, rounded, never below 0; the bar width is clamped to 100 but the text is not. */
export function contextPercent(c: ContextInfo): number {
  if (c.budgetTokens <= 0) return 0;
  return Math.max(0, Math.round((c.usedTokens / c.budgetTokens) * 100));
}

export function ContextMeter({ context }: { context: ContextInfo }) {
  const percent = contextPercent(context);
  const width = Math.min(100, percent);
  const label = t("context.meter", { percent });
  const banner =
    context.state === "clearing" ? t("context.state.clearing")
    : context.state === "compacting" ? t("context.state.compacting")
    : context.state === "compacted" ? t("context.state.compacted")
    : null;
  // "ok" with a note = a skipped clearing/compaction: a quiet line, not a progress notice.
  const skipped = context.state === "ok" && context.note ? t("context.state.skipped", { note: context.note }) : null;
  const usage = t("context.usage", { used: context.usedTokens, budget: context.budgetTokens });
  return (
    <div className="context-meter" data-testid="context-meter">
      <div className="context-chip" title={usage}>
        <div
          className="context-bar"
          role="progressbar"
          aria-label={t("context.label")}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={width}
          aria-valuetext={label}
        >
          <div className="context-bar-fill" style={{ width: `${width}%` }} />
        </div>
        <p className="muted context-text">
          {label} <span className="context-usage">({usage})</span>
        </p>
      </div>
      {skipped && (
        <p className="muted context-skipped" role="status" data-testid="context-skipped">{skipped}</p>
      )}
      {banner && (
        <p className="notice context-banner" role="status" data-testid="context-banner">
          {banner}{context.note ? ` ${context.note}` : ""}
        </p>
      )}
    </div>
  );
}
