import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { MessageText } from "../components/MessageText";
import { Markdown, parseBlocks } from "../components/Markdown";

const SAMPLE = [
  "## Báo cáo tiến độ dự án OKR (24/12/2026)",
  "",
  "**Tổng quan:** 3/10 công việc *hoàn thành* (30%). Code `chưa` kiểm chứng.",
  "",
  "| Việc | Nội dung | Thực tế |",
  "|---|---|---|",
  "| T1 | Định nghĩa yêu cầu v2 | Có file |",
  "| T3 | Thiết kế chi tiết | **chưa gộp** thành 1 file |",
  "",
  "- một",
  "  - con",
  "- hai",
  "",
  "1. bước A",
  "2. bước B",
].join("\n");

describe("Markdown", () => {
  it("renders the agent report from the screenshot as headings, bold, a table and lists", () => {
    const { container } = render(<Markdown text={SAMPLE} />);
    expect(screen.getByRole("heading", { level: 3, name: /Báo cáo tiến độ/ })).toBeInTheDocument();
    expect(container.querySelector("strong")?.textContent).toBe("Tổng quan:");
    expect(container.querySelector("em")?.textContent).toBe("hoàn thành");
    expect(container.querySelector("p code")?.textContent).toBe("chưa");
    const rows = container.querySelectorAll("tbody tr");
    expect(rows).toHaveLength(2);
    expect(container.querySelectorAll("th")).toHaveLength(3);
    expect(rows[1].querySelector("strong")?.textContent).toBe("chưa gộp");
    expect(container.querySelectorAll("ul > li")).toHaveLength(3); // một, con (nested), hai
    expect(container.querySelector("ul ul li")?.textContent).toBe("con");
    expect(container.querySelectorAll("ol > li")).toHaveLength(2);
    expect(container.textContent).not.toContain("**");
    expect(container.textContent).not.toContain("|---|");
  });

  it("keeps fenced code verbatim, also while the closing fence has not arrived", () => {
    const { container } = render(<Markdown text={"Chạy:\n```bash\nnpm test **x**\n# not a heading"} />);
    const code = container.querySelector("pre code")!;
    expect(code.textContent).toBe("npm test **x**\n# not a heading");
    expect(container.querySelector("h2, h3")).toBeNull();
  });

  it("never turns text into HTML or live links", () => {
    const evil = '<img src=x onerror="alert(1)"> <script>alert(1)</script> [click](javascript:alert(1)) [ok](https://example.com/a)';
    const { container } = render(<Markdown text={evil} />);
    expect(container.querySelector("img, script, a")).toBeNull();
    expect(container.textContent).toContain("<img src=x");
    expect(container.textContent).not.toContain("javascript:alert");
    expect(container.textContent).toContain("ok (https://example.com/a)");
  });

  it("leaves a lone pipe or star alone and keeps single line breaks", () => {
    const { container } = render(<Markdown text={"a | b\n2 * 3 * 4\nline two"} />);
    expect(container.querySelector("table, em")).toBeNull();
    expect(container.querySelectorAll("br")).toHaveLength(2);
  });

  it("parses a quote and a rule", () => {
    expect(parseBlocks("> hỏi\n\n---\n\nxong").map((b) => b.t)).toEqual(["quote", "hr", "p"]);
  });
});

describe("MessageText", () => {
  it("shows plain text as typed unless markdown is asked for", () => {
    const { container, rerender } = render(<MessageText text={"**x** # y"} />);
    expect(container.textContent).toBe("**x** # y");
    expect(container.querySelector("strong")).toBeNull();
    rerender(<MessageText text={"**x** # y"} markdown />);
    expect(container.querySelector("strong")?.textContent).toBe("x");
  });
});
