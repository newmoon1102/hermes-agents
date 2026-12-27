// The text kept for a failed scheduled run (see ERROR_REPORT_MARK in store/schedules.rs).

export interface RunErrorReport { code: string; message: string; detail: string }

const MARK = "ERROR-REPORT v1";

/** Reads a failed run's report; null when the text is an ordinary answer. */
export function parseRunError(text: string): RunErrorReport | null {
  const lines = text.split("\n");
  if (lines[0] !== MARK) return null;
  const field = (name: string) => lines.find((l) => l.startsWith(`${name}: `))?.slice(name.length + 2).trim() ?? "";
  return { code: field("code"), message: field("message"), detail: field("detail") };
}
