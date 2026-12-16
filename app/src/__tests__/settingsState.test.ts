import { describe, expect, it } from "vitest";
import type { AppSettings } from "../api/types";
import { addRoot, removeRoot, validateSettings } from "../state/settings";

const base = {
  apiBaseUrl: "http://127.0.0.1:8642", dashboardBaseUrl: null, allowRemote: false, allowedRoots: ["C:\\h"],
  connectTimeoutSecs: 10, streamIdleTimeoutSecs: 120,
} as unknown as AppSettings;

describe("settings validation", () => {
  it("accepts_loopback_defaults", () => expect(validateSettings(base)).toEqual({}));
  it("rejects_remote_without_allow", () =>
    expect(validateSettings({ ...base, apiBaseUrl: "http://example.com" }).apiBaseUrl).toBe("settings.remoteNeedsHttps"));
  it("requires_https_for_remote", () => {
    expect(validateSettings({ ...base, allowRemote: true, apiBaseUrl: "http://example.com" }).apiBaseUrl).toBe("settings.remoteNeedsHttps");
    expect(validateSettings({ ...base, allowRemote: true, apiBaseUrl: "https://example.com" })).toEqual({});
  });
  it("rejects_garbage_and_bad_numbers", () => {
    const e = validateSettings({ ...base, apiBaseUrl: "nope", connectTimeoutSecs: 0 });
    expect(e.apiBaseUrl).toBe("settings.invalidUrl");
    expect(e.connectTimeoutSecs).toBe("settings.invalidNumber");
  });
  it("adds_and_removes_roots_without_duplicates", () => {
    const a = addRoot(base, " C:\\x ");
    expect(a.allowedRoots).toEqual(["C:\\h", "C:\\x"]);
    expect(addRoot(a, "C:\\x").allowedRoots).toHaveLength(2);
    expect(removeRoot(a, "C:\\h").allowedRoots).toEqual(["C:\\x"]);
  });
});
