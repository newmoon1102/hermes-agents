import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { SkillsScreen } from "../screens/SkillsScreen";
import { installIpc } from "../test/ipc";

const info = (name: string) => ({ name, description: `mô tả ${name}`, sizeBytes: 10, updatedAt: "2026-12-26T15:46:29.014064400+09:00" });
const FILES: Record<string, string[]> = { alpha: ["SKILL.md", "LICENSE.txt", "scripts/run.py", "scripts/lib/util.py", "assets/logo.png"], beta: ["SKILL.md"] };

function backend() {
  return installIpc((cmd, args) => {
    const a = (args ?? {}) as { name: string; path?: string };
    switch (cmd) {
      case "skills_list": return [info("alpha"), info("beta")];
      case "skill_files": return FILES[a.name].map((path) => ({ path, sizeBytes: 2048 }));
      case "skill_file":
        if (a.path === "assets/logo.png") throw { code: "E_PARSE", message: "not text", detail: null };
        return `nội dung ${a.name}/${a.path}`;
      case "skill_get": return { name: a.name, description: "d", body: "thân", path: "p" };
      default: return null;
    }
  });
}

const tree = (name: string) => screen.findByRole("group", { name: `Thư mục của kỹ năng ${name}` });

describe("skills: folder tree", () => {
  async function open() {
    const ipc = backend();
    render(<SkillsScreen />);
    fireEvent.click(await screen.findByRole("button", { name: /alpha/ }));
    return { ipc, t: await tree("alpha") };
  }

  it("shows the whole folder, SKILL.md first, and the picked file on the right", async () => {
    const { ipc, t } = await open();
    expect(within(t).getAllByRole("button").map((b) => b.textContent?.replace(/[▾▸]/g, ""))).toEqual(
      ["SKILL.md", "assets", "logo.png", "scripts", "lib", "util.py", "run.py", "LICENSE.txt"]);
    expect(await screen.findByText("nội dung alpha/SKILL.md")).toBeInTheDocument();
    expect(screen.getByText(/5 file · Cập nhật: 26\/12\/2026/)).toBeInTheDocument();

    fireEvent.click(within(t).getByRole("button", { name: "util.py" }));
    expect(await screen.findByText("nội dung alpha/scripts/lib/util.py")).toBeInTheDocument();
    expect(ipc.last("skill_file")?.args).toEqual({ name: "alpha", path: "scripts/lib/util.py" });
    expect(screen.getByText("alpha/scripts/lib/util.py")).toBeInTheDocument();
    expect(screen.getByText(/2 KB · chỉ xem/)).toBeInTheDocument();
  });

  it("folds a folder, and folds the tree on a second click of its skill", async () => {
    const { t } = await open();
    fireEvent.click(within(t).getByRole("button", { name: /scripts/ }));
    expect(within(t).queryByRole("button", { name: "run.py" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /^alpha/ }));
    expect(screen.queryByRole("group", { name: "Thư mục của kỹ năng alpha" })).toBeNull();
  });

  it("says that a binary file cannot be shown", async () => {
    const { t } = await open();
    fireEvent.click(within(t).getByRole("button", { name: "logo.png" }));
    expect(await screen.findByText(/không phải file văn bản/)).toBeInTheDocument();
  });

  it("starts at SKILL.md in another skill and never shows the previous tree", async () => {
    const { t } = await open();
    fireEvent.click(within(t).getByRole("button", { name: "run.py" }));
    fireEvent.click(screen.getByRole("button", { name: /beta/ }));
    const other = await tree("beta");
    expect(within(other).getAllByRole("button")).toHaveLength(1);
    expect(await screen.findByText("nội dung beta/SKILL.md")).toBeInTheDocument();
  });

  it("Hủy leaves editing without saving", async () => {
    const { ipc } = await open();
    fireEvent.click(await screen.findByRole("button", { name: "Sửa SKILL.md" }));
    fireEvent.change(await screen.findByLabelText("Nội dung"), { target: { value: "x" } });
    fireEvent.click(screen.getByRole("button", { name: "Hủy" }));
    await waitFor(() => expect(screen.queryByLabelText("Nội dung")).toBeNull());
    expect(ipc.count("skill_save")).toBe(0);
  });
});
