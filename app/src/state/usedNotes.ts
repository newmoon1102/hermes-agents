/**
 * An answer that relied on memory notes ends with a line `[[memory:ref,ref]]`. The line is for the app: it is taken
 * out of the text and shown as a list of those notes. While the answer streams, a half-written line is hidden too.
 */
const LINE = /\n*\[\[memory:\s*([#0-9a-f,\s]*)\]\]\s*$/;
const HALF = /\n+\[(\[(m(e(m(o(r(y(:[#0-9a-f, ]*\]?)?)?)?)?)?)?)?)?$/;

export function splitUsed(text: string, streaming = false): { body: string; refs: string[] } {
  const found = LINE.exec(text);
  if (!found) return { body: streaming ? text.replace(HALF, "") : text, refs: [] };
  const refs = found[1].split(",").map((r) => r.trim().replace(/^#/, "")).filter((r) => /^[0-9a-f]{8}$/.test(r));
  return { body: text.slice(0, found.index), refs: [...new Set(refs)] };
}
