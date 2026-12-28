import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { bytesToBase64 } from "../api/base64";
import type { SkillImportReport } from "../api/types";
import { SkillsScreen } from "../screens/SkillsScreen";
import { installIpc } from "../test/ipc";

const report = (o: Partial<SkillImportReport> = {}): SkillImportReport => ({
  name: "demo-skill", description: "Mô tả", files: [{ path: "SKILL.md", sizeBytes: 5 }, { path: "ref/a.md", sizeBytes: 7 }],
  totalBytes: 12, exists: false, installed: false, warnings: ["cảnh báo một"], ...o,
});
const mkFile = (name: string, content = "hello") => new File([content], name, { type: "text/markdown" });
const upload = async (file: File) => {
  fireEvent.click(await screen.findByRole("button", { name: "Tải lên skill" }));
  fireEvent.change(await screen.findByLabelText("Chọn tệp skill (.skill, .md, .zip)"), { target: { files: [file] } });
};

describe("bytesToBase64", () => {
  const enc = (s: string) => new TextEncoder().encode(s);
  it.each([
    ["empty", new Uint8Array(0), ""],
    ["1 byte", enc("f"), "Zg=="],
    ["2 bytes", enc("fo"), "Zm8="],
    ["3 bytes", enc("foo"), "Zm9v"],
    ["4 bytes", enc("foob"), "Zm9vYg=="],
    ["all byte values", Uint8Array.from([0, 255, 254, 63, 62]), "AP/+Pz4="],
  ])("%s", (_n, bytes, expected) => {
    expect(bytesToBase64(bytes)).toBe(expected);
  });
  it("large chunked input matches Buffer", () => {
    for (const len of [49152, 49153, 49154, 200_003]) {
      const b = new Uint8Array(len).map((_, i) => (i * 31 + 7) & 255);
      expect(bytesToBase64(b)).toBe(Buffer.from(b).toString("base64"));
    }
  });
});

describe("Skill upload flow", () => {
  const base = (cmd: string) => (cmd === "skills_list" ? [] : null);

  it("dry run preview then confirm refreshes list", async () => {
    const ipc = installIpc((cmd, args) => {
      if (cmd === "skill_import") return args?.dryRun ? report() : report({ installed: true });
      return base(cmd);
    });
    render(<SkillsScreen />);
    await upload(mkFile("demo.md", "hello"));
    await screen.findByText("Tên: demo-skill");
    expect(ipc.last("skill_import")?.args).toEqual({ fileName: "demo.md", dataBase64: "aGVsbG8=", overwrite: false, dryRun: true });
    expect(screen.getByText("Mô tả: Mô tả")).toBeInTheDocument();
    expect(screen.getByText("ref/a.md (7 B)")).toBeInTheDocument();
    expect(screen.getByText("cảnh báo một")).toBeInTheDocument();
    expect(screen.getByText(/Chỉ cài skill từ nguồn bạn tin cậy/)).toBeInTheDocument();
    const listsBefore = ipc.count("skills_list");
    fireEvent.click(screen.getByRole("button", { name: "Cài đặt skill" }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "skill_import")).toHaveLength(2));
    expect(ipc.last("skill_import")?.args).toEqual({ fileName: "demo.md", dataBase64: "aGVsbG8=", overwrite: false, dryRun: false });
    await waitFor(() => expect(ipc.count("skills_list")).toBeGreaterThan(listsBefore));
  });

  it("exists: overwrite checkbox gates confirm and passes overwrite true", async () => {
    const ipc = installIpc((cmd, args) => {
      if (cmd === "skill_import") return report({ exists: true, installed: !args?.dryRun });
      return base(cmd);
    });
    render(<SkillsScreen />);
    await upload(mkFile("demo.md"));
    const confirm = await screen.findByRole("button", { name: "Cài đặt skill" });
    expect(confirm).toBeDisabled();
    fireEvent.click(screen.getByLabelText("Cho phép ghi đè kỹ năng đã có"));
    expect(confirm).toBeEnabled();
    fireEvent.click(confirm);
    await waitFor(() => expect(ipc.last("skill_import")?.args).toMatchObject({ overwrite: true, dryRun: false }));
  });

  it("cancel does nothing further", async () => {
    const ipc = installIpc((cmd) => (cmd === "skill_import" ? report() : base(cmd)));
    render(<SkillsScreen />);
    await upload(mkFile("demo.md"));
    await screen.findByText("Tên: demo-skill");
    fireEvent.click(screen.getByRole("button", { name: "Hủy tải lên" }));
    expect(screen.queryByText("Tên: demo-skill")).not.toBeInTheDocument();
    expect(ipc.count("skill_import")).toBe(1);
  });

  it("rejects oversized file client-side", async () => {
    const ipc = installIpc(base);
    render(<SkillsScreen />);
    const big = mkFile("big.skill");
    Object.defineProperty(big, "size", { value: 4 * 1024 * 1024 + 1 });
    await upload(big);
    expect(await screen.findByText("Tệp quá lớn (tối đa 4 MiB).")).toBeInTheDocument();
    expect(ipc.count("skill_import")).toBe(0);
  });

  it("shows backend error", async () => {
    installIpc((cmd) => {
      if (cmd === "skill_import") throw { code: "invalidInput", message: "SKILL.md không hợp lệ" };
      return base(cmd);
    });
    render(<SkillsScreen />);
    await upload(mkFile("bad.skill"));
    expect(await screen.findByText(/SKILL\.md không hợp lệ/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Cài đặt skill" })).not.toBeInTheDocument();
  });

  it("renders hostile names and descriptions as plain text", async () => {
    installIpc((cmd) => (cmd === "skill_import"
      ? report({ name: "<img src=x onerror=alert(1)>", description: "<b>bold</b><script>x()</script>", files: [{ path: "<i>f</i>.md", sizeBytes: 1 }], warnings: ["<u>w</u>"] })
      : base(cmd)));
    const { container } = render(<SkillsScreen />);
    await upload(mkFile("x.md"));
    expect(await screen.findByText("Tên: <img src=x onerror=alert(1)>")).toBeInTheDocument();
    expect(screen.getByText("Mô tả: <b>bold</b><script>x()</script>")).toBeInTheDocument();
    expect(container.querySelector("img, script, b, i, u")).toBeNull();
  });
  const edit = async () => fireEvent.click(await screen.findByRole("button", { name: "Sửa SKILL.md" }));
  const doc = (name: string, body = "nội dung") => ({ name, description: "d " + name, body, path: `skills/${name}/SKILL.md`, updatedAt: null });

  it("a freshly installed skill named 'new' opens that skill, not the empty form", async () => {
    const ipc = installIpc((cmd, args) => {
      if (cmd === "skill_import") return report({ name: "new", installed: !args?.dryRun });
      if (cmd === "skill_get") return doc("new");
      return base(cmd);
    });
    render(<SkillsScreen />);
    await upload(mkFile("new.md"));
    fireEvent.click(await screen.findByRole("button", { name: "Cài đặt skill" }));
    await waitFor(() => expect(ipc.last("skill_file")?.args).toEqual({ name: "new", path: "SKILL.md" }));
    await edit();
    expect(await screen.findByDisplayValue("nội dung")).toBeInTheDocument();
  });

  it("completion after the user picked another skill keeps their edit and shows a notice", async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => { release = r; });
    const ipc = installIpc(async (cmd, args) => {
      if (cmd === "skills_list") return [{ name: "other", description: "o", updatedAt: null }];
      if (cmd === "skill_import") {
        if (!args?.dryRun) await gate;
        return report({ name: "demo-skill", installed: !args?.dryRun });
      }
      if (cmd === "skill_get") return doc(String(args?.name));
      return null;
    });
    render(<SkillsScreen />);
    await upload(mkFile("demo.md"));
    fireEvent.click(await screen.findByRole("button", { name: "Cài đặt skill" }));
    fireEvent.click(await screen.findByRole("button", { name: /other/ }));
    await edit();
    const body = await screen.findByDisplayValue("nội dung");
    fireEvent.change(body, { target: { value: "đang sửa dở" } });
    release();
    expect(await screen.findByText("Đã cài kỹ năng demo-skill.")).toBeInTheDocument();
    expect(screen.getByDisplayValue("đang sửa dở")).toBeInTheDocument();
    expect(ipc.calls.filter((c) => c.cmd === "skill_get" && (c.args as { name: string }).name === "demo-skill")).toHaveLength(0);
  });

  it("install failure after leaving the upload panel is shown on the Skills screen", async () => {
    let fail: () => void = () => {};
    const gate = new Promise<void>((_r, rej) => { fail = () => rej({ code: "io", message: "1 of 3 files written" }); });
    installIpc(async (cmd, args) => {
      if (cmd === "skills_list") return [{ name: "other", description: "o", updatedAt: null }];
      if (cmd === "skill_import") {
        if (!args?.dryRun) await gate;
        return report({ installed: false });
      }
      if (cmd === "skill_get") return doc(String(args?.name));
      return null;
    });
    render(<SkillsScreen />);
    await upload(mkFile("demo.md"));
    fireEvent.click(await screen.findByRole("button", { name: "Cài đặt skill" }));
    fireEvent.click(await screen.findByRole("button", { name: /other/ }));
    await edit();
    await screen.findByDisplayValue("nội dung");
    fail();
    expect(await screen.findByText(/1 of 3 files written/)).toBeInTheDocument();
    expect(screen.getByDisplayValue("nội dung")).toBeInTheDocument();
  });

  describe("install failure notice (F6)", () => {
    const failing = (failWith = { code: "io", message: "could not write 'ref/a.md': disk full" }) =>
      installIpc((cmd, args) => {
        if (cmd === "skills_list") return [{ name: "other", description: "o", updatedAt: null }];
        if (cmd === "skill_import") {
          if (args?.dryRun) return report({ name: "demo-skill" });
          throw failWith;
        }
        if (cmd === "skill_get") return doc(String(args?.name));
        return null;
      });
    const install = async () => {
      await upload(mkFile("demo.md"));
      fireEvent.click(await screen.findByRole("button", { name: "Cài đặt skill" }));
      return screen.findByRole("alert");
    };

    it("names the skill and is an alert", async () => {
      failing();
      render(<SkillsScreen />);
      const alert = await install();
      expect(alert).toHaveTextContent("Không cài được kỹ năng demo-skill.");
      expect(alert).toHaveTextContent(/disk full/);
    });

    it("stays visible after selecting another skill", async () => {
      failing();
      render(<SkillsScreen />);
      await install();
      fireEvent.click(await screen.findByRole("button", { name: /other/ }));
      await edit();
      await screen.findByDisplayValue("nội dung");
      expect(screen.getByRole("alert")).toHaveTextContent("Không cài được kỹ năng demo-skill.");
    });

    it("can be dismissed with a button", async () => {
      failing();
      render(<SkillsScreen />);
      await install();
      fireEvent.click(screen.getByRole("button", { name: "Đóng thông báo lỗi cài đặt demo-skill" }));
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });

    it("survives leaving and re-entering the Skills screen", async () => {
      failing();
      const first = render(<SkillsScreen />);
      await install();
      first.unmount();
      render(<SkillsScreen />);
      expect(await screen.findByRole("alert")).toHaveTextContent("Không cài được kỹ năng demo-skill.");
    });

    it("shows the failure when the install fails after the user left the screen and came back", async () => {
      let fail: (e: unknown) => void = () => {};
      const gate = new Promise<void>((_, rej) => { fail = rej; });
      installIpc(async (cmd, args) => {
        if (cmd === "skills_list") return [];
        if (cmd === "skill_import") {
          if (args?.dryRun) return report({ name: "demo-skill" });
          await gate;
        }
        return null;
      });
      const first = render(<SkillsScreen />);
      await upload(mkFile("demo.md"));
      fireEvent.click(await screen.findByRole("button", { name: "Cài đặt skill" }));
      first.unmount();
      fail({ code: "io", message: "disk full after 1 of 3 files" });
      await gate.catch(() => {});
      render(<SkillsScreen />);
      expect(await screen.findByRole("alert")).toHaveTextContent("Không cài được kỹ năng demo-skill.");
    });

    it("is cleared by a later successful install of the same skill", async () => {
      let ok = false;
      installIpc((cmd, args) => {
        if (cmd === "skills_list") return [];
        if (cmd === "skill_import") {
          if (args?.dryRun) return report({ name: "demo-skill" });
          if (!ok) throw { code: "io", message: "disk full" };
          return report({ name: "demo-skill", installed: true });
        }
        if (cmd === "skill_get") return doc("demo-skill");
        return null;
      });
      render(<SkillsScreen />);
      await install();
      ok = true;
      fireEvent.click(await screen.findByRole("button", { name: "Cài đặt skill" }));
      await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    });
  });

  it("a stale completion does not discard a second upload's preview", async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => { release = r; });
    installIpc(async (cmd, args) => {
      if (cmd === "skills_list") return [{ name: "other", description: "o", updatedAt: null }];
      if (cmd === "skill_import") {
        if (args?.fileName === "a.md") {
          if (!args?.dryRun) await gate;
          return report({ name: "skill-a", installed: !args?.dryRun });
        }
        return report({ name: "skill-b" });
      }
      if (cmd === "skill_get") return doc(String(args?.name));
      return null;
    });
    render(<SkillsScreen />);
    await upload(mkFile("a.md"));
    fireEvent.click(await screen.findByRole("button", { name: "Cài đặt skill" }));
    fireEvent.click(await screen.findByRole("button", { name: /other/ }));
    await edit();
    await screen.findByDisplayValue("nội dung");
    await upload(mkFile("b.md"));
    await screen.findByText("Tên: skill-b");
    release();
    expect(await screen.findByText("Đã cài kỹ năng skill-a.")).toBeInTheDocument();
    expect(screen.getByText("Tên: skill-b")).toBeInTheDocument();
  });

  it("chooser and confirm are disabled while installing; double click installs once", async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => { release = r; });
    const ipc = installIpc(async (cmd, args) => {
      if (cmd === "skill_import") {
        if (!args?.dryRun) await gate;
        return report({ installed: !args?.dryRun });
      }
      if (cmd === "skill_get") return doc("demo-skill");
      return base(cmd);
    });
    render(<SkillsScreen />);
    await upload(mkFile("demo.md"));
    const confirm = await screen.findByRole("button", { name: "Cài đặt skill" });
    fireEvent.click(confirm);
    fireEvent.click(confirm);
    await waitFor(() => expect(confirm).toBeDisabled());
    expect(screen.getByLabelText("Chọn tệp skill (.skill, .md, .zip)")).toBeDisabled();
    release();
    await waitFor(() => expect(ipc.last("skill_files")?.args).toEqual({ name: "demo-skill" }));
    expect(ipc.calls.filter((c) => c.cmd === "skill_import" && c.args?.dryRun === false)).toHaveLength(1);
  });

  it("renders a long warning list", async () => {
    const warnings = Array.from({ length: 60 }, (_, i) => `cảnh báo ${i}`);
    installIpc((cmd) => (cmd === "skill_import" ? report({ warnings }) : base(cmd)));
    render(<SkillsScreen />);
    await upload(mkFile("w.md"));
    expect(await screen.findByText("cảnh báo 59")).toBeInTheDocument();
    expect(screen.getByText("cảnh báo 0")).toBeInTheDocument();
  });
});
