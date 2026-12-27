import { describe, expect, it } from "vitest";
import { parseRunError } from "../state/runReport";

describe("parseRunError", () => {
  it("reads_the_report_and_ignores_ordinary_answers", () => {
    expect(parseRunError("ERROR-REPORT v1\ncode: E_AUTH\nmessage: rejected\ndetail: authentication_error: invalid x-api-key\n"))
      .toEqual({ code: "E_AUTH", message: "rejected", detail: "authentication_error: invalid x-api-key" });
    expect(parseRunError("ERROR-REPORT v1\ncode: E_IO\nmessage: m\ndetail: \n")?.detail).toBe("");
    expect(parseRunError("Báo cáo hôm nay\ncode: E_AUTH")).toBeNull();
    expect(parseRunError("ERROR-REPORT v1 is a phrase")).toBeNull();
  });
});
