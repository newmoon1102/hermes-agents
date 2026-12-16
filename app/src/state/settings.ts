import type { AppSettings } from "../api/types";
import type { ViKey } from "../i18n/vi";

export type FieldErrors = Partial<Record<string, ViKey>>;

const LOOPBACK = ["127.0.0.1", "::1", "[::1]", "localhost"];

function checkUrl(value: string, allowRemote: boolean): ViKey | null {
  let u: URL;
  try {
    u = new URL(value);
  } catch {
    return "settings.invalidUrl";
  }
  if (u.protocol !== "http:" && u.protocol !== "https:") return "settings.invalidUrl";
  if (!LOOPBACK.includes(u.hostname) && (!allowRemote || u.protocol !== "https:")) {
    return "settings.remoteNeedsHttps";
  }
  return null;
}

/** Client-side hints only; the Rust side is authoritative. */
export function validateSettings(s: AppSettings): FieldErrors {
  const errors: FieldErrors = {};
  const api = checkUrl(s.apiBaseUrl, s.allowRemote);
  if (api) errors.apiBaseUrl = api;
  if (s.dashboardBaseUrl && s.dashboardBaseUrl.trim() !== "") {
    const d = checkUrl(s.dashboardBaseUrl, s.allowRemote);
    if (d) errors.dashboardBaseUrl = d;
  }
  if (!Number.isInteger(s.connectTimeoutSecs) || s.connectTimeoutSecs <= 0) errors.connectTimeoutSecs = "settings.invalidNumber";
  if (!Number.isInteger(s.streamIdleTimeoutSecs) || s.streamIdleTimeoutSecs <= 0) errors.streamIdleTimeoutSecs = "settings.invalidNumber";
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
