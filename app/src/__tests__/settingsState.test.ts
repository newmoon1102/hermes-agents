import { describe, expect, it } from "vitest";
import type { AppSettings } from "../api/types";
import { addRoot, removeRoot, validateSettings } from "../state/settings";

const base: AppSettings = {
  anthropicModel: "claude-opus-5-5", allowedRoots: ["C:\\w"], shellEnabled: true, shellTimeoutSecs: 60,
  maxToolRounds: 25, connectTimeoutSecs: 10, streamIdleTimeoutSecs: 120, injectMemory: true,
  schedulesEnabled: true, theme: "system", backend: "api", cliMode: "readOnly", cliPath: "",
  contextBudgetTokens: 150000, webFetchEnabled: true, webSearchEnabled: true, notifyTasks: true,
};

describe("settings validation", () => {
  it("accepts_defaults", () => expect(validateSettings(base)).toEqual({}));
  it("rejects_empty_model", () =>
    expect(validateSettings({ ...base, anthropicModel: "  " }).anthropicModel).toBe("settings.invalidModel"));
  it("enforces_shell_timeout_and_round_ranges", () => {
    expect(validateSettings({ ...base, shellTimeoutSecs: 0 }).shellTimeoutSecs).toBe("settings.invalidRange");
    expect(validateSettings({ ...base, shellTimeoutSecs: 301 }).shellTimeoutSecs).toBe("settings.invalidRange");
    expect(validateSettings({ ...base, shellTimeoutSecs: 300 })).toEqual({});
    expect(validateSettings({ ...base, maxToolRounds: 101 }).maxToolRounds).toBe("settings.invalidRange");
    expect(validateSettings({ ...base, maxToolRounds: NaN }).maxToolRounds).toBe("settings.invalidNumber");
  });
  it("rejects_bad_network_numbers", () => {
    const e = validateSettings({ ...base, connectTimeoutSecs: 0, streamIdleTimeoutSecs: 1.5 });
    expect(e.connectTimeoutSecs).toBe("settings.invalidNumber");
    expect(e.streamIdleTimeoutSecs).toBe("settings.invalidNumber");
  });
  it("adds_and_removes_roots_without_duplicates", () => {
    const a = addRoot(base, " C:\\x ");
    expect(a.allowedRoots).toEqual(["C:\\w", "C:\\x"]);
    expect(addRoot(a, "C:\\x").allowedRoots).toHaveLength(2);
    expect(addRoot(a, "   ")).toBe(a);
    expect(removeRoot(a, "C:\\w").allowedRoots).toEqual(["C:\\x"]);
  });
});
