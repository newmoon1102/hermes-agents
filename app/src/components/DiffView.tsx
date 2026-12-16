import type { DiffHunk, DiffOp } from "../api/types";
import { t } from "../i18n/vi";

const MARK: Record<DiffOp, string> = { add: "+", remove: "-", context: " " };
const LABEL: Record<DiffOp, "diff.added" | "diff.removed" | "diff.context"> = {
  add: "diff.added",
  remove: "diff.removed",
  context: "diff.context",
};

/** Unified diff. Each line carries a +/- marker and an accessible label, never colour alone. */
export function DiffView({ hunks }: { hunks: DiffHunk[] }) {
  return (
    <div className="diff" role="group" aria-label={t("diff.label")}>
      {hunks.map((h, i) => (
        <div key={i} className="diff-hunk">
          <div className="diff-header">{h.header}</div>
          {h.lines.map((l, j) => (
            <div key={j} className={`diff-line diff-${l.op}`} data-op={l.op}>
              <span className="diff-num" aria-hidden="true">{l.oldLine ?? ""}</span>
              <span className="diff-num" aria-hidden="true">{l.newLine ?? ""}</span>
              <span className="diff-mark" aria-label={t(LABEL[l.op])}>{MARK[l.op]}</span>
              <span className="diff-text">{l.text}</span>
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}
