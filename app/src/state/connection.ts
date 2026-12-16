import type { CommandError, ConnectionReport, SecretStatus } from "../api/types";

export type ConnStatus = "unknown" | "checking" | "online" | "authError" | "offline" | "unconfigured";

export interface ConnectionState {
  status: ConnStatus;
  report: ConnectionReport | null;
  error: CommandError | null;
  checkedAt: string | null;
}

export type ConnectionAction =
  | { type: "checkStart" }
  | { type: "report"; report: ConnectionReport; secrets: SecretStatus | null }
  | { type: "failed"; error: CommandError };

export const initialConnection: ConnectionState = {
  status: "unknown",
  report: null,
  error: null,
  checkedAt: null,
};

const OFFLINE_CODES = ["E_UNREACHABLE", "E_TIMEOUT"];

export function deriveStatus(report: ConnectionReport, secrets: SecretStatus | null): ConnStatus {
  const h = report.health;
  if (!h.ok && (h.errorCode === null || OFFLINE_CODES.includes(h.errorCode))) return "offline";
  if (secrets && !secrets.apiKey.present) return "unconfigured";
  if (report.auth.errorCode === "E_AUTH") return "authError";
  if (!report.auth.ok) {
    return report.auth.errorCode && OFFLINE_CODES.includes(report.auth.errorCode) ? "offline" : "authError";
  }
  return "online";
}

export function statusFromError(error: CommandError): ConnStatus {
  if (error.code === "E_AUTH") return "authError";
  if (error.code === "E_CONFIG" || error.code === "E_URL_NOT_ALLOWED") return "unconfigured";
  return "offline";
}

export function connectionReducer(state: ConnectionState, action: ConnectionAction): ConnectionState {
  switch (action.type) {
    case "checkStart":
      return { ...state, status: state.status === "unknown" ? "checking" : state.status };
    case "report":
      return {
        status: deriveStatus(action.report, action.secrets),
        report: action.report,
        error: null,
        checkedAt: action.report.checkedAt,
      };
    case "failed":
      return { ...state, status: statusFromError(action.error), error: action.error };
  }
}
