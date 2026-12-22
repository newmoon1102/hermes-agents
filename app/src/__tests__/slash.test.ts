import { describe, expect, it } from "vitest";
import type { SkillInfo } from "../api/types";
import { complete, filterSkills, parseInvocation, slashQuery } from "../state/slash";

const sk = (name: string): SkillInfo => ({ name, description: "", sizeBytes: 1, updatedAt: null });

describe("slashQuery", () => {
  it.each([
    ["/", 1, ""],
    ["/ab", 3, "ab"],
    ["/ab", 2, "a"],
    ["/ab cd", 3, "ab"],
    ["/ab cd", 1, ""],
    ["/ab\nrest", 3, "ab"],
  ])("%j cursor %i -> %j", (text, cursor, expected) => {
    expect(slashQuery(text, cursor)).toBe(expected);
  });

  it.each([
    ["", 0], ["hello", 3], [" /ab", 4], ["/ab cd", 6], ["/ab cd", 4], ["/ab", 0], ["/etc/hosts", 10], ["/ab\nrest", 7],
  ])("%j cursor %i -> null", (text, cursor) => {
    expect(slashQuery(text, cursor)).toBeNull();
  });
});

describe("filterSkills", () => {
  const all = ["deploy", "code-review", "review", "xreview", "alpha"].map(sk);
  it("prefix matches first, then substring", () => {
    expect(filterSkills(all, "rev").map((s) => s.name)).toEqual(["review", "code-review", "xreview"]);
  });
  it("empty query returns all up to 8", () => {
    const many = Array.from({ length: 12 }, (_, i) => sk(`s${i}`));
    expect(filterSkills(many, "")).toHaveLength(8);
  });
  it("no match -> empty; case-insensitive", () => {
    expect(filterSkills(all, "zzz")).toEqual([]);
    expect(filterSkills(all, "DEP").map((s) => s.name)).toEqual(["deploy"]);
  });
});

describe("parseInvocation", () => {
  const skills = [sk("review"), sk("deploy")];
  it("exact name followed by space, end or newline", () => {
    expect(parseInvocation("/review", skills)).toEqual({ name: "review" });
    expect(parseInvocation("/review hello", skills)).toEqual({ name: "review" });
    expect(parseInvocation("/review\nline two", skills)).toEqual({ name: "review" });
    expect(parseInvocation("  /deploy x  ", skills)).toEqual({ name: "deploy" });
  });
  it("paths, unknown, partial names and plain text are not invocations", () => {
    expect(parseInvocation("/etc/hosts", skills)).toBeNull();
    expect(parseInvocation("/foo bar", skills)).toBeNull();
    expect(parseInvocation("/revie", skills)).toBeNull();
    expect(parseInvocation("/Review", skills)).toBeNull();
    expect(parseInvocation("hi /review", skills)).toBeNull();
    expect(parseInvocation("/", skills)).toBeNull();
  });
});

describe("complete", () => {
  it("replaces the first token and adds one space", () => {
    expect(complete("/", "review")).toBe("/review ");
    expect(complete("/rev", "review")).toBe("/review ");
    expect(complete("/rev hello", "review")).toBe("/review hello");
    expect(complete("/rev\nmore", "review")).toBe("/review\nmore");
  });
});
