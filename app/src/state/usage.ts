// Pure helpers over the token usage of a run: how much of the input came from the prompt cache.
import type { TaskRecord } from "../api/types";
import { t } from "../i18n/vi";

export interface CacheStats {
  /** All input tokens, cached ones included. */
  input: number;
  read: number;
  created: number;
  /** Share of the input read from the cache, 0-100, rounded. */
  percent: number;
}

const count = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) && v > 0 ? v : 0);

function stats(input: number, read: number, created: number): CacheStats | null {
  if (input === 0) return null;
  return { input, read, created, percent: Math.min(100, Math.round((read / input) * 100)) };
}

/** From the raw usage object of the API (`agent:done`), whose `input_tokens` leaves out cached input; null without input tokens. */
export function cacheStats(usage: unknown): CacheStats | null {
  if (typeof usage !== "object" || usage === null) return null;
  const u = usage as Record<string, unknown>;
  const read = count(u.cache_read_input_tokens);
  const created = count(u.cache_creation_input_tokens);
  return stats(count(u.input_tokens) + read + created, read, created);
}

/** From the counters of a task, whose `tokensIn` already includes cached input. Null while both cache counters are 0: records saved before the counters existed look the same as a run that never
 *  used the cache (for instance a prefix below the model's minimum), and "0%" would be wrong for the old ones. */
export const taskCacheStats = (task: Pick<TaskRecord, "tokensIn" | "cacheRead" | "cacheCreated">): CacheStats | null =>
  count(task.cacheRead) + count(task.cacheCreated) === 0 ? null : stats(count(task.tokensIn), count(task.cacheRead), count(task.cacheCreated));

/** One decimal from 1000 on, so that a small cache write next to a large input stays visible. */
function shortCount(n: number): string {
  if (n < 1000) return String(n);
  return n < 999_950 ? `${(n / 1000).toFixed(1)}k` : `${(n / 1_000_000).toFixed(1)}M`;
}

export const cacheText = (s: CacheStats): string =>
  t("cache.line", { percent: s.percent, read: shortCount(s.read), input: shortCount(s.input), created: shortCount(s.created) });
