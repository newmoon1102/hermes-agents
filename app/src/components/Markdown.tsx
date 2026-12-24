import type { ReactNode } from "react";

/**
 * A small Markdown renderer for agent replies. It builds React elements only (never HTML strings), so model text
 * cannot inject markup or scripts. Supported: headings, paragraphs, bold, italic, strikethrough, inline code, code
 * fences, bullet and numbered lists (nested by indent), block quotes, tables, rules. Links are shown as text followed
 * by the address (http/https only) and are not clickable: a click must never navigate the app window. Unclosed
 * constructs while streaming (an open ``` fence, a half table) render as far as they go.
 */

type Block =
  | { t: "h"; level: number; text: string }
  | { t: "p"; lines: string[] }
  | { t: "code"; lang: string; text: string }
  | { t: "hr" }
  | { t: "quote"; blocks: Block[] }
  | { t: "list"; ordered: boolean; items: { text: string; children: Block[] }[] }
  | { t: "table"; head: string[]; rows: string[][]; align: ("left" | "right" | "center" | undefined)[] };

const FENCE = /^\s{0,3}(`{3,}|~{3,})\s*([\w+#.-]*)\s*$/;
const HEADING = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const HR = /^\s{0,3}([-*_])(\s*\1){2,}\s*$/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
const SEPARATOR = /^\s*\|?\s*:?-{1,}:?\s*(\|\s*:?-{1,}:?\s*)*\|?\s*$/;

const splitRow = (line: string): string[] => {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  if (s.endsWith("|") && !s.endsWith("\\|")) s = s.slice(0, -1);
  return s.split(/(?<!\\)\|/).map((c) => c.trim().replace(/\\\|/g, "|"));
};

const startsBlock = (line: string, next: string | undefined): boolean =>
  FENCE.test(line) || HEADING.test(line) || HR.test(line) || ITEM.test(line) || /^\s{0,3}>/.test(line) ||
  (line.includes("|") && next !== undefined && next.includes("-") && SEPARATOR.test(next) && next.includes("|"));

export function parseBlocks(src: string): Block[] {
  const lines = src.replace(/\r\n?/g, "\n").split("\n");
  const out: Block[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (line.trim() === "") { i++; continue; }
    const fence = FENCE.exec(line);
    if (fence) {
      const mark = fence[1];
      const body: string[] = [];
      i++;
      while (i < lines.length && !new RegExp(`^\\s{0,3}${mark[0]}{${mark.length},}\\s*$`).test(lines[i])) body.push(lines[i++]);
      i++; // the closing fence (absent while streaming)
      out.push({ t: "code", lang: fence[2], text: body.join("\n") });
      continue;
    }
    const h = HEADING.exec(line);
    if (h) { out.push({ t: "h", level: h[1].length, text: h[2] }); i++; continue; }
    if (HR.test(line)) { out.push({ t: "hr" }); i++; continue; }
    if (/^\s{0,3}>/.test(line)) {
      const inner: string[] = [];
      while (i < lines.length && /^\s{0,3}>/.test(lines[i])) inner.push(lines[i++].replace(/^\s{0,3}>\s?/, ""));
      out.push({ t: "quote", blocks: parseBlocks(inner.join("\n")) });
      continue;
    }
    if (line.includes("|") && i + 1 < lines.length && lines[i + 1].includes("|") && lines[i + 1].includes("-") && SEPARATOR.test(lines[i + 1])) {
      const head = splitRow(line);
      const align = splitRow(lines[i + 1]).map((c) => (c.startsWith(":") && c.endsWith(":") ? "center" : c.endsWith(":") ? "right" : c.startsWith(":") ? "left" : undefined));
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].trim() !== "" && lines[i].includes("|")) rows.push(splitRow(lines[i++]));
      out.push({ t: "table", head, rows, align });
      continue;
    }
    const item = ITEM.exec(line);
    if (item) {
      const base = item[1].length;
      const ordered = /\d/.test(item[2]);
      const items: { text: string; children: Block[] }[] = [];
      while (i < lines.length) {
        const m = ITEM.exec(lines[i]);
        if (!m || m[1].length !== base || /\d/.test(m[2]) !== ordered) break;
        const text = [m[3]];
        const nested: string[] = [];
        i++;
        while (i < lines.length) {
          const l = lines[i];
          const nm = ITEM.exec(l);
          if (l.trim() === "") {
            // a blank line ends the item unless an indented line follows
            if (i + 1 < lines.length && /^\s{2,}\S/.test(lines[i + 1]) && (ITEM.exec(lines[i + 1])?.[1].length ?? 99) > base) { nested.push(""); i++; continue; }
            break;
          }
          if (nm && nm[1].length <= base) break;
          if (nm || /^\s{2,}\S/.test(l)) { nested.push(l); i++; continue; }
          if (startsBlock(l, lines[i + 1])) break;
          text.push(l.trim()); // lazy continuation
          i++;
        }
        const cut = Math.min(...nested.filter((l) => l.trim() !== "").map((l) => l.length - l.trimStart().length), 99);
        items.push({ text: text.join("\n"), children: nested.length ? parseBlocks(nested.map((l) => l.slice(Math.min(cut, l.length))).join("\n")) : [] });
        while (i < lines.length && lines[i].trim() === "" && i + 1 < lines.length && ITEM.exec(lines[i + 1])?.[1].length === base) i++;
      }
      out.push({ t: "list", ordered, items });
      continue;
    }
    const para: string[] = [];
    while (i < lines.length && lines[i].trim() !== "" && (para.length === 0 || !startsBlock(lines[i], lines[i + 1]))) para.push(lines[i++]);
    out.push({ t: "p", lines: para });
  }
  return out;
}

const SAFE_URL = /^https?:\/\/[^\s<>"']+$/i;
const INLINE = /(`+)([\s\S]*?[^`])\1(?!`)|\*\*([\s\S]+?)\*\*|__([\s\S]+?)__|~~([\s\S]+?)~~|(?<![\w*])\*(?!\s)([^*\n]+?)\*(?!\w)|(?<![\w_])_(?!\s)([^_\n]+?)_(?![\w_])|\[([^\]\n]+)\]\(([^)\s]+)\)/g;

export function renderInline(text: string, keyBase = "i"): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0;
  let n = 0;
  for (const m of text.matchAll(INLINE)) {
    const at = m.index ?? 0;
    if (at > last) out.push(text.slice(last, at));
    const key = `${keyBase}-${n++}`;
    if (m[2] !== undefined) out.push(<code key={key}>{m[2].trim()}</code>);
    else if (m[3] !== undefined || m[4] !== undefined) out.push(<strong key={key}>{renderInline(m[3] ?? m[4], key)}</strong>);
    else if (m[5] !== undefined) out.push(<del key={key}>{renderInline(m[5], key)}</del>);
    else if (m[6] !== undefined || m[7] !== undefined) out.push(<em key={key}>{renderInline(m[6] ?? m[7], key)}</em>);
    else if (m[8] !== undefined) {
      out.push(SAFE_URL.test(m[9])
        ? <span key={key}>{renderInline(m[8], key)} <span className="md-url">({m[9]})</span></span>
        : <span key={key}>{renderInline(m[8], key)}</span>);
    }
    last = at + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

const withBreaks = (lines: string[], key: string): ReactNode[] => {
  const out: ReactNode[] = [];
  lines.forEach((l, idx) => {
    if (idx > 0) out.push(<br key={`${key}-br${idx}`} />);
    out.push(...renderInline(l, `${key}-${idx}`));
  });
  return out;
};

function renderBlocks(blocks: Block[], key: string): ReactNode[] {
  return blocks.map((b, idx) => {
    const k = `${key}-${idx}`;
    switch (b.t) {
      case "h": {
        const H = `h${Math.min(6, b.level + 1)}` as "h2";
        return <H key={k} className="md-h">{renderInline(b.text, k)}</H>;
      }
      case "p": return <p key={k}>{withBreaks(b.lines, k)}</p>;
      case "hr": return <hr key={k} />;
      case "code": return <pre key={k} className="md-code" data-lang={b.lang || undefined}><code>{b.text}</code></pre>;
      case "quote": return <blockquote key={k}>{renderBlocks(b.blocks, k)}</blockquote>;
      case "list": {
        const L = b.ordered ? "ol" : "ul";
        return (
          <L key={k}>
            {b.items.map((it, j) => <li key={`${k}-${j}`}>{withBreaks(it.text.split("\n"), `${k}-${j}`)}{renderBlocks(it.children, `${k}-${j}`)}</li>)}
          </L>
        );
      }
      case "table":
        return (
          <div key={k} className="md-table-wrap">
            <table>
              <thead><tr>{b.head.map((c, j) => <th key={j} style={{ textAlign: b.align[j] }}>{renderInline(c, `${k}-h${j}`)}</th>)}</tr></thead>
              <tbody>
                {b.rows.map((r, ri) => (
                  <tr key={ri}>{b.head.map((_, j) => <td key={j} style={{ textAlign: b.align[j] }}>{renderInline(r[j] ?? "", `${k}-${ri}-${j}`)}</td>)}</tr>
                ))}
              </tbody>
            </table>
          </div>
        );
    }
  });
}

/** Rendered Markdown. Untrusted text: elements only, no HTML. */
export function Markdown({ text }: { text: string }) {
  return <div className="msg-text msg-md">{renderBlocks(parseBlocks(text), "md")}</div>;
}
