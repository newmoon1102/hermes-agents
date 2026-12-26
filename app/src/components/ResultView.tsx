import { useState } from "react";
import { t } from "../i18n/vi";
import { parseSheetRows, REF_TOOLS, splitRefs } from "../state/results";
import { PlainText } from "./PlainText";

function Refs({ text, label }: { text: string; label: string }) {
  const [done, setDone] = useState("");
  const pieces = splitRefs(text);
  if (!pieces.some((p) => p.ref)) return <PlainText text={text} label={label} />;
  const copy = (ref: string) => {
    const w = navigator.clipboard?.writeText(ref);
    void (w ? w.then(() => setDone(ref), () => setDone("")) : Promise.resolve());
  };
  return (
    <>
      <pre className="plain" tabIndex={0} aria-label={label}>
        {pieces.map((p, i) => p.ref
          ? <button key={i} type="button" className="ref-chip" title={t("result.copyRef")} onClick={() => copy(p.ref as string)}>{p.text}</button>
          : <span key={i}>{p.text}</span>)}
      </pre>
      <p className="muted result-hint" role="status">{done ? t("result.copied", { ref: done }) : t("result.refHint")}</p>
    </>
  );
}

/** The output of a tool: a table for sheet_query row listings, copyable file:line references for the code tools, plain text otherwise. */
export function ResultView({ name, output }: { name: string; output: string }) {
  const label = t("tool.output");
  const sheet = name === "sheet_query" ? parseSheetRows(output) : null;
  if (sheet) {
    return (
      <>
        <p className="muted result-hint">{sheet.heading}</p>
        <div className="result-table-wrap" tabIndex={0} role="region" aria-label={label}>
          <table className="result-table">
            <thead><tr><th scope="col">#</th>{sheet.columns.map((c, i) => <th key={i} scope="col">{c}</th>)}</tr></thead>
            <tbody>
              {sheet.rows.map((r) => (
                <tr key={r.ref}><th scope="row">{r.ref}</th>{r.cells.map((c, i) => <td key={i}>{c}</td>)}</tr>
              ))}
            </tbody>
          </table>
        </div>
        {sheet.footer.map((l, i) => <p key={i} className="muted result-hint">{l}</p>)}
        <details className="result-raw">
          <summary>{t("result.raw")}</summary>
          <PlainText text={output} label={t("result.raw")} />
        </details>
      </>
    );
  }
  if (REF_TOOLS.has(name)) return <Refs text={output} label={label} />;
  return <PlainText text={output} label={label} />;
}
