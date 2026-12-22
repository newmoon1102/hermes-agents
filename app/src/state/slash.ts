import type { SkillInfo } from "../api/types";

const MAX_ITEMS = 8;
const QUERY_CHARS = /^[A-Za-z0-9_-]*$/;

/** End index (exclusive) of the first whitespace-delimited token of `text`. */
function firstTokenEnd(text: string): number {
  const m = /\s/.exec(text);
  return m ? m.index : text.length;
}

/**
 * The skill query typed so far, or null when the menu must not show.
 * Active only when the text starts with "/" and the cursor sits inside the first token (after the slash).
 */
export function slashQuery(text: string, cursor: number): string | null {
  if (!text.startsWith("/")) return null;
  const end = firstTokenEnd(text);
  if (cursor < 1 || cursor > end) return null;
  const query = text.slice(1, cursor);
  return QUERY_CHARS.test(query) ? query : null;
}

/** Prefix matches first, then substring matches (name or description-free: name only), max 8. */
export function filterSkills(skills: SkillInfo[], query: string): SkillInfo[] {
  const q = query.toLowerCase();
  const prefix: SkillInfo[] = [];
  const inner: SkillInfo[] = [];
  for (const s of skills) {
    const n = s.name.toLowerCase();
    if (n.startsWith(q)) prefix.push(s);
    else if (n.includes(q)) inner.push(s);
  }
  return [...prefix, ...inner].slice(0, MAX_ITEMS);
}

/** `/name` followed by whitespace or end, where `name` exactly matches an installed skill. */
export function parseInvocation(text: string, skills: SkillInfo[]): { name: string } | null {
  const m = /^\/(\S+)(?:\s|$)/.exec(text.trim());
  if (!m) return null;
  const name = m[1];
  return skills.some((s) => s.name === name) ? { name } : null;
}

/** Replaces the first token with `/name ` (no doubled space when whitespace already follows). */
export function complete(text: string, name: string): string {
  const rest = text.slice(firstTokenEnd(text));
  return `/${name}${/^\s/.test(rest) ? "" : " "}${rest}`;
}
