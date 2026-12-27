// Reads the text a tool gave back, to show it better (a table, copyable references). Display only: the text itself is never changed.

export interface SheetRows { heading: string; columns: string[]; rows: { ref: string; cells: string[] }[]; footer: string[] }

/** `sheet_query` row listings ("columns: A | B" then "R2 | x | y" lines) as a table; null for anything else (totals, groups, errors) or a row that does not fit the columns. */
export function parseSheetRows(output: string): SheetRows | null {
  const lines = output.split("\n");
  const at = lines.findIndex((l) => l.startsWith("columns: "));
  if (at < 1 || !lines[0]?.startsWith("sheet ")) return null;
  const columns = (lines[at] ?? "").slice("columns: ".length).split(" | ");
  const rows: SheetRows["rows"] = [];
  const footer: string[] = [];
  for (const l of lines.slice(at + 1)) {
    const m = /^R(\d+) \| ?(.*)$/.exec(l);
    if (m) {
      const cells = (m[2] ?? "").split(" | ");
      if (cells.length !== columns.length) return null;
      rows.push({ ref: `R${m[1]}`, cells });
    } else if (l.trim() !== "") footer.push(l);
  }
  if (rows.length === 0) return null;
  return { heading: lines.slice(0, at).filter((l) => l.trim() !== "").join(" "), columns, rows, footer };
}

export type Piece = { text: string; ref?: string };

const REF = /(?<![\w./\\:-])((?:[A-Za-z]:)?[\w./\\-]*[\w-]\.[A-Za-z][A-Za-z0-9]{0,5}:\d+)(?![\w])/g;

/** Splits text into plain pieces and `path/to/file.ext:123` references (code tools name where things are that way). */
export function splitRefs(text: string): Piece[] {
  const out: Piece[] = [];
  let last = 0;
  for (const m of text.matchAll(REF)) {
    const i = m.index ?? 0;
    if (i > last) out.push({ text: text.slice(last, i) });
    out.push({ text: m[1] ?? "", ref: m[1] ?? "" });
    last = i + (m[0]?.length ?? 0);
  }
  if (last < text.length) out.push({ text: text.slice(last) });
  return out;
}

export const REF_TOOLS = new Set(["code_map", "code_symbols", "code_refs", "code_impact", "code_calls", "code_trace", "doc_search"]);
