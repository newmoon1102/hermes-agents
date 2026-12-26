import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ResultView } from "../components/ResultView";
import { parseSheetRows, splitRefs } from "../state/results";

const SHEET = `sheet "Sales", header row 1: 2 of 5 data rows match (Region eq north)
Completely empty rows are not in the file and not counted.
columns: Region | Item | Qty
R2 | North | Pen | 10
R6 | north | Pad | 7
... 3 more matching rows (narrow the conditions, or raise \`limit\` up to 300)`;

describe("results parsing", () => {
  it("reads_sheet_rows_into_columns_and_rows_and_keeps_the_footer", () => {
    const r = parseSheetRows(SHEET)!;
    expect(r.columns).toEqual(["Region", "Item", "Qty"]);
    expect(r.rows).toEqual([{ ref: "R2", cells: ["North", "Pen", "10"] }, { ref: "R6", cells: ["north", "Pad", "7"] }]);
    expect(r.footer.join(" ")).toContain("3 more matching rows");
    expect(r.heading).toContain('sheet "Sales"');
  });

  it("gives_up_on_totals_groups_and_rows_that_do_not_fit", () => {
    expect(parseSheetRows('sheet "S", header row 1: 5 of 5 data rows match\nresult sum of Qty: 25')).toBeNull();
    expect(parseSheetRows("columns: A | B\nR2 | x | y")).toBeNull();
    expect(parseSheetRows(SHEET.replace("R6 | north | Pad | 7", "R6 | a | b | c | d"))).toBeNull();
  });

  it("finds_file_line_references_and_leaves_other_text_alone", () => {
    const p = splitRefs("src/a/b.py:12: def x()\nsee C:\\w\\Main.java:7 and v1.2:3, http://x.com:80");
    expect(p.filter((x) => x.ref).map((x) => x.ref)).toEqual(["src/a/b.py:12", "C:\\w\\Main.java:7"]);
    expect(p.map((x) => x.text).join("")).toBe("src/a/b.py:12: def x()\nsee C:\\w\\Main.java:7 and v1.2:3, http://x.com:80");
  });
});

describe("ResultView", () => {
  it("shows_sheet_query_rows_as_a_table_with_the_raw_text_behind_a_toggle", () => {
    render(<ResultView name="sheet_query" output={SHEET} />);
    const table = screen.getByRole("table");
    expect(within(table).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["#", "Region", "Item", "Qty"]);
    expect(within(table).getAllByRole("row")).toHaveLength(3);
    expect(within(table).getByRole("cell", { name: "Pad" })).toBeInTheDocument();
    expect(screen.getAllByText(/3 more matching rows/).length).toBeGreaterThan(0);
    expect(screen.getByText("Văn bản gốc")).toBeInTheDocument();
  });

  it("falls_back_to_plain_text_for_other_sheet_query_results_and_other_tools", () => {
    const { rerender } = render(<ResultView name="sheet_query" output={"sheet \"S\", x\nresult sum of Qty: 25"} />);
    expect(screen.queryByRole("table")).toBeNull();
    expect(screen.getByLabelText("Kết quả")).toHaveTextContent("result sum of Qty: 25");
    rerender(<ResultView name="read_file" output="src/a.py:3 is text here" />);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("makes_code_references_buttons_that_copy_the_position", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    render(<ResultView name="code_calls" output={"callers of total:\n  src/cart.py:9 total (calls at line 11)"} />);
    fireEvent.click(screen.getByRole("button", { name: "src/cart.py:9" }));
    expect(writeText).toHaveBeenCalledWith("src/cart.py:9");
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Đã sao chép src/cart.py:9"));
  });
});
