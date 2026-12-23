import type { AppSettings } from "../api/types";
import type { ViKey } from "../i18n/vi";

export type FieldErrors = Partial<Record<string, ViKey>>;

export const LIMITS = {
  shellTimeoutSecs: { min: 1, max: 300 },
  maxToolRounds: { min: 1, max: 100 },
  contextBudgetTokens: { min: 20000, max: 900000 },
  sandboxMemoryMb: { min: 128, max: 16384 },
} as const;

/** An image reference for `docker run`: it can never start with "-" and so be read as an option. */
const IMAGE = /^[A-Za-z0-9][A-Za-z0-9._/:@-]*$/;

const posInt = (n: number) => Number.isInteger(n) && n > 0;

/** Client-side hints only; the Rust side is authoritative. */
export function validateSettings(s: AppSettings): FieldErrors {
  const errors: FieldErrors = {};
  if (s.anthropicModel.trim() === "") errors.anthropicModel = "settings.invalidModel";
  for (const k of ["shellTimeoutSecs", "maxToolRounds", "contextBudgetTokens", "sandboxMemoryMb"] as const) {
    const v = s[k];
    if (!Number.isInteger(v)) errors[k] = "settings.invalidNumber";
    else if (v < LIMITS[k].min || v > LIMITS[k].max) errors[k] = "settings.invalidRange";
  }
  if (!posInt(s.connectTimeoutSecs)) errors.connectTimeoutSecs = "settings.invalidNumber";
  if (!posInt(s.streamIdleTimeoutSecs)) errors.streamIdleTimeoutSecs = "settings.invalidNumber";
  if (s.cliPath.length > 500 || /[\0\r\n]/.test(s.cliPath)) errors.cliPath = "settings.invalidCliPath";
  if (s.shellSandbox && (s.sandboxImage.length > 200 || !IMAGE.test(s.sandboxImage))) errors.sandboxImage = "settings.invalidSandboxImage";
  return errors;
}

export function addRoot(s: AppSettings, root: string): AppSettings {
  const r = root.trim();
  if (r === "" || s.allowedRoots.includes(r)) return s;
  return { ...s, allowedRoots: [...s.allowedRoots, r] };
}

export function removeRoot(s: AppSettings, root: string): AppSettings {
  return { ...s, allowedRoots: s.allowedRoots.filter((x) => x !== root) };
}
