import { describe, expect, it } from "vitest";
import { cacheStats, cacheText, taskCacheStats } from "../state/usage";

describe("cacheStats", () => {
  it("counts cached input into the total and rounds the rate", () => {
    expect(cacheStats({ input_tokens: 100, cache_read_input_tokens: 200, cache_creation_input_tokens: 0, output_tokens: 7 }))
      .toEqual({ input: 300, read: 200, created: 0, percent: 67 });
  });

  it("treats missing or malformed fields as 0", () => {
    expect(cacheStats({ input_tokens: 50 })).toEqual({ input: 50, read: 0, created: 0, percent: 0 });
    expect(cacheStats({ input_tokens: 50, cache_read_input_tokens: "9", cache_creation_input_tokens: null })?.percent).toBe(0);
  });

  it.each([[null], [undefined], ["x"], [[]], [{}], [{ output_tokens: 5 }], [{ input_tokens: 0 }], [{ input_tokens: -1 }], [{ input_tokens: NaN }]])(
    "is null without input tokens (%j)", (usage) => expect(cacheStats(usage)).toBeNull(),
  );
});

describe("taskCacheStats", () => {
  it("does not add the cached part to tokensIn again", () => {
    expect(taskCacheStats({ tokensIn: 1000, cacheRead: 900, cacheCreated: 50 })).toEqual({ input: 1000, read: 900, created: 50, percent: 90 });
  });

  it("is null without input and while both counters are 0 (old records), and reads a missing one as 0", () => {
    expect(taskCacheStats({ tokensIn: 1000 } as never)).toBeNull();
    expect(taskCacheStats({ tokensIn: 1000, cacheCreated: 40 } as never)?.percent).toBe(0);
    expect(taskCacheStats({ tokensIn: 0, cacheRead: 0, cacheCreated: 0 })).toBeNull();
  });
});

describe("cacheText", () => {
  it.each([[999, "999"], [1000, "1.0k"], [999_949, "999.9k"], [999_950, "1.0M"], [2_340_000, "2.3M"]])("writes %d as %s", (n, text) => {
    expect(cacheText({ input: n, read: 0, created: 0, percent: 0 })).toBe(`Bộ nhớ đệm: 0% trúng (0 / ${text} token đầu vào), ghi mới 0`);
  });
});
