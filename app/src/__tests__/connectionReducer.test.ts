import { describe, expect, it } from "vitest";
import type { ConnectionReport, ProbeResult, SecretStatus } from "../api/types";
import { connectionReducer, initialConnection } from "../state/connection";

const ok: ProbeResult = { ok: true, status: 200, latencyMs: 5, errorCode: null, message: null };
const bad = (code: ProbeResult["errorCode"]): ProbeResult => ({ ok: false, status: null, latencyMs: null, errorCode: code, message: null });
const report = (health: ProbeResult, auth: ProbeResult): ConnectionReport => ({
  health, auth, models: [], dashboard: null, checkedAt: "now",
  hermesHome: { path: "p", exists: true, found: [] },
});
const withKey: SecretStatus = {
  apiKey: { present: true, storage: "keychain" }, dashboardToken: { present: false, storage: "none" },
  anthropicKey: { present: false, storage: "none" },
};
const noKey: SecretStatus = { ...withKey, apiKey: { present: false, storage: "none" } };

describe("connectionReducer", () => {
  it("unreachable_maps_offline", () => {
    const s = connectionReducer(initialConnection, { type: "report", report: report(bad("E_UNREACHABLE"), bad("E_UNREACHABLE")), secrets: withKey });
    expect(s.status).toBe("offline");
  });
  it("auth_maps_authError", () => {
    const s = connectionReducer(initialConnection, { type: "report", report: report(ok, bad("E_AUTH")), secrets: withKey });
    expect(s.status).toBe("authError");
  });
  it("online_when_health_and_auth_ok", () => {
    expect(connectionReducer(initialConnection, { type: "report", report: report(ok, ok), secrets: withKey }).status).toBe("online");
  });
  it("unconfigured_without_key", () => {
    expect(connectionReducer(initialConnection, { type: "report", report: report(ok, bad("E_AUTH")), secrets: noKey }).status).toBe("unconfigured");
  });
  it("failed_command_maps_status", () => {
    const e = (code: "E_AUTH" | "E_CONFIG" | "E_IO") => connectionReducer(initialConnection, { type: "failed", error: { code, message: "", detail: null } }).status;
    expect(e("E_AUTH")).toBe("authError");
    expect(e("E_CONFIG")).toBe("unconfigured");
    expect(e("E_IO")).toBe("offline");
  });
});
