import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { SkillsScreen } from "../screens/SkillsScreen";
import { installIpc } from "../test/ipc";

const info = (name: string, description: string) => ({ name, description, sizeBytes: 10, updatedAt: null });
const ALL = [info("code-review", "Reviews a pull request"), info("report-writer", "Writes weekly reports")];

function backend(opts: { failArchive?: boolean; failSearch?: boolean } = {}) {
  let list = [...ALL];
  return installIpc((cmd, args) => {
    const a = (args ?? {}) as { name?: string; query?: string };
    switch (cmd) {
      case "skills_list": return list.map((x) => ({ ...x }));
      case "skill_get": return { name: a.name, description: "d", body: "b", path: `skills/${a.name}/SKILL.md` };
      case "skills_search":
        if (opts.failSearch) throw { code: "E_IO", message: "boom", detail: null };
        if (a.query === "blockers") return [{ name: "report-writer", field: "body", snippet: "…list BLOCKERS in a table…" }];
        if (a.query === "code") return [{ name: "code-review", field: "name" }];
        return [];
      case "skill_archive":
        if (opts.failArchive) throw { code: "E_IO", message: "disk", detail: null };
        list = list.filter((x) => x.name !== a.name);
        return null;
      default: return null;
    }
  });
}
const wait = (ms = 330) => act(async () => { await new Promise((r) => setTimeout(r, ms)); });
const box = () => screen.getByRole("searchbox", { name: "Tìm kỹ năng" });
const items = () => within(screen.getByRole("list", { name: "Danh sách kỹ năng" })).getAllByRole("listitem");

describe("skills: search", () => {
  it("shows every skill with an empty box, filters by name or text, and shows where the text matched", async () => {
    const ipc = backend();
    render(<SkillsScreen />);
    await screen.findByText("code-review");
    expect(items()).toHaveLength(2);
    expect(ipc.count("skills_search")).toBe(0);

    fireEvent.change(box(), { target: { value: " blockers " } });
    await wait();
    expect(ipc.last("skills_search")?.args).toEqual({ query: "blockers" });
    expect(items()).toHaveLength(1);
    expect(screen.getByText("report-writer")).toBeInTheDocument();
    expect(screen.getByText(/list BLOCKERS in a table/)).toBeInTheDocument();
    expect(screen.getByText("Nội dung")).toBeInTheDocument();

    fireEvent.change(box(), { target: { value: "code" } });
    await wait();
    expect(items().map((li) => li.textContent)).toEqual([expect.stringContaining("code-review")]);

    fireEvent.change(box(), { target: { value: "" } });
    expect(items()).toHaveLength(2);
  });

  it("says so when nothing matches, and Escape clears the box", async () => {
    backend();
    render(<SkillsScreen />);
    await screen.findByText("code-review");
    fireEvent.change(box(), { target: { value: "zzz" } });
    await wait();
    expect(screen.getByText("Không có kỹ năng nào khớp “zzz”.")).toBeInTheDocument();
    expect(screen.queryByRole("list", { name: "Danh sách kỹ năng" })).toBeInTheDocument();
    fireEvent.keyDown(box(), { key: "Escape" });
    expect(items()).toHaveLength(2);
  });

  it("a failed search is shown as an error, not as 'no match'", async () => {
    backend({ failSearch: true });
    render(<SkillsScreen />);
    await screen.findByText("code-review");
    fireEvent.change(box(), { target: { value: "x" } });
    await wait();
    expect(screen.getByRole("alert")).toHaveTextContent("Không tìm được");
    expect(screen.queryByText(/khớp/)).toBeNull();
  });
});

describe("skills: delete", () => {
  const open = async () => {
    const ipc = backend();
    render(<SkillsScreen />);
    fireEvent.click(await screen.findByRole("button", { name: /code-review/ }));
    await screen.findByRole("button", { name: "Sửa SKILL.md" });
    return ipc;
  };

  it("asks first, says the folder is kept, and does nothing on Cancel", async () => {
    const ipc = await open();
    fireEvent.click(screen.getByRole("button", { name: "Xóa kỹ năng" }));
    const ask = screen.getByRole("group", { name: "Xóa kỹ năng" });
    expect(ask).toHaveTextContent("skills-archive");
    expect(ask).toHaveTextContent("không bị xóa khỏi ổ đĩa");
    fireEvent.click(within(ask).getByRole("button", { name: "Hủy" }));
    expect(ipc.count("skill_archive")).toBe(0);
    expect(screen.getByRole("button", { name: "Xóa kỹ năng" })).toBeInTheDocument();
  });

  it("confirming archives it, takes it out of the list and closes the editor", async () => {
    const ipc = await open();
    fireEvent.click(screen.getByRole("button", { name: "Xóa kỹ năng" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Xóa kỹ năng" })).getByRole("button", { name: "Xóa" }));
    await waitFor(() => expect(ipc.last("skill_archive")?.args).toEqual({ name: "code-review" }));
    await screen.findByText(/Đã xóa kỹ năng “code-review”/);
    await waitFor(() => expect(items()).toHaveLength(1));
    expect(screen.queryByRole("button", { name: "Sửa SKILL.md" })).toBeNull();
  });

  it("a failure keeps the skill and shows the error", async () => {
    installIpc((cmd, args) => {
      if (cmd === "skills_list") return ALL;
      if (cmd === "skill_get") return { name: (args as { name: string }).name, description: "d", body: "b", path: "p" };
      if (cmd === "skill_archive") throw { code: "E_IO", message: "disk", detail: null };
      return null;
    });
    render(<SkillsScreen />);
    fireEvent.click(await screen.findByRole("button", { name: /code-review/ }));
    await screen.findByRole("button", { name: "Sửa SKILL.md" });
    fireEvent.click(screen.getByRole("button", { name: "Xóa kỹ năng" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Xóa kỹ năng" })).getByRole("button", { name: "Xóa" }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(items()).toHaveLength(2);
  });

  it("a new, unsaved skill has no delete button", async () => {
    backend();
    render(<SkillsScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "Kỹ năng mới" }));
    expect(screen.queryByRole("button", { name: "Xóa kỹ năng" })).toBeNull();
  });
});

describe("skills: export", () => {
  async function open(answer: unknown) {
    const ipc = installIpc((cmd) => {
      if (cmd === "skills_list") return ALL;
      if (cmd === "skill_get") return { name: "code-review", description: "d", body: "b", path: "p" };
      if (cmd === "skill_export") return answer;
      return null;
    });
    render(<SkillsScreen />);
    fireEvent.click(await screen.findByRole("button", { name: /code-review/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Xuất .skill" }));
    await waitFor(() => expect(ipc.last("skill_export")?.args).toEqual({ name: "code-review" }));
  }

  it("shows where the package was saved and what was left out", async () => {
    await open({ path: "D:\\x\\code-review.skill", files: ["SKILL.md"], sizeBytes: 10, warnings: ["'a b' was not exported"] });
    const done = (await screen.findByText(/Đã xuất 1 file/)).parentElement!;
    expect(done).toHaveTextContent("D:\\x\\code-review.skill");
    expect(done).toHaveTextContent("'a b' was not exported");
  });

  it("says nothing when the save dialog is cancelled", async () => {
    await open(null);
    await waitFor(() => expect(screen.getByRole("button", { name: "Xuất .skill" })).toBeEnabled());
    expect(screen.queryByText(/Đã xuất/)).toBeNull();
  });
});
