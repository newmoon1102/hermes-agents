import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { GitOverview } from "../api/types";
import { TaskGit, changeLabel } from "../components/TaskGit";
import { installIpc } from "../test/ipc";

const ov = (over: Partial<GitOverview> = {}): GitOverview => ({
  gitMissing: false, isRepo: true, branch: "main", detached: false, upstream: "origin/main", ahead: 2, behind: 0,
  changes: [{ status: " M", path: "src/a.rs" }, { status: "??", path: "new file.txt" }, { status: "R ", path: "old.rs -> new.rs" }],
  moreChanges: 0, recent: [{ hash: "abc1234", date: "2026-01-02T03:04:05+00:00", author: "Ann", subject: "Sửa lỗi A" }], ...over,
});

function backend(first: GitOverview | { fail: true }) {
  let current: GitOverview | { fail: true } = first;
  const ipc = installIpc((cmd) => {
    if (cmd !== "task_git") return null;
    if ("fail" in current) throw { code: "E_CONFIG", message: "the chosen working folder is not one of the allowed folders in Settings", detail: "workspace_not_allowed" };
    return current;
  });
  return { ...ipc, set: (v: GitOverview | { fail: true }) => { current = v; } };
}

describe("TaskGit", () => {
  it("shows the branch, the uncommitted changes in plain words and the recent commits, and says it is read-only", async () => {
    const ipc = backend(ov());
    render(<TaskGit taskId="t1" refreshKey="done|1" />);
    expect(await screen.findByText("Nhánh: main")).toBeInTheDocument();
    expect(ipc.last("task_git")?.args).toEqual({ id: "t1" });
    expect(screen.getByText(/theo dõi origin\/main, đi trước 2/)).toBeInTheDocument();
    expect(screen.getByText("Thay đổi chưa commit (3)")).toBeInTheDocument();
    expect(screen.getByText("src/a.rs")).toBeInTheDocument();
    expect(screen.getByText("sửa")).toBeInTheDocument();
    expect(screen.getByText("mới")).toBeInTheDocument();
    expect(screen.getByText("đổi tên")).toBeInTheDocument();
    expect(screen.getByText("old.rs -> new.rs")).toBeInTheDocument();
    expect(screen.getByText(/Sửa lỗi A/)).toBeInTheDocument();
    expect(screen.getByText(/Chỉ đọc: app không commit/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /commit|push|đẩy/i })).toBeNull();
  });

  it("says so when the folder has no changes, is not a repository, or git is missing", async () => {
    const ipc = backend(ov({ changes: [], recent: [], upstream: null, ahead: 0 }));
    const { rerender } = render(<TaskGit taskId="t1" refreshKey="a" />);
    expect(await screen.findByText("Không có thay đổi chưa commit trong thư mục này.")).toBeInTheDocument();
    ipc.set(ov({ isRepo: false, branch: null }));
    rerender(<TaskGit taskId="t1" refreshKey="b" />);
    expect(await screen.findByText("Thư mục này chưa phải kho git.")).toBeInTheDocument();
    ipc.set(ov({ isRepo: false, gitMissing: true }));
    rerender(<TaskGit taskId="t1" refreshKey="c" />);
    expect(await screen.findByText(/Máy chưa có git/)).toBeInTheDocument();
  });

  it("reads again when the task changes state and on the button; a detached HEAD and extra changes are shown", async () => {
    const ipc = backend(ov({ detached: true, branch: null, upstream: null, ahead: 0, moreChanges: 7 }));
    const { rerender } = render(<TaskGit taskId="t1" refreshKey="running" />);
    expect(await screen.findByText("Nhánh: (HEAD tách rời)")).toBeInTheDocument();
    expect(screen.getByText("Thay đổi chưa commit (10)")).toBeInTheDocument();
    expect(screen.getByText("…và 7 tệp nữa")).toBeInTheDocument();
    expect(ipc.count("task_git")).toBe(1);
    rerender(<TaskGit taskId="t1" refreshKey="done" />);
    await waitFor(() => expect(ipc.count("task_git")).toBe(2));
    fireEvent.click(screen.getByRole("button", { name: "Làm mới" }));
    await waitFor(() => expect(ipc.count("task_git")).toBe(3));
  });

  it("shows the error when the folder is no longer allowed, with a retry", async () => {
    const ipc = backend({ fail: true });
    render(<TaskGit taskId="t1" refreshKey="a" />);
    expect(await screen.findByRole("alert")).toHaveTextContent("workspace_not_allowed");
    ipc.set(ov());
    fireEvent.click(screen.getByRole("button", { name: "Thử lại" }));
    expect(await screen.findByText("Nhánh: main")).toBeInTheDocument();
  });

  it("maps the status letters to words", () => {
    const l = (status: string) => changeLabel({ status, path: "x" });
    expect([l(" M"), l("M "), l("A "), l(" D"), l("??"), l("R "), l("UU"), l("AA"), l("!!")]).toEqual([
      "tasks.git.s.modified", "tasks.git.s.modified", "tasks.git.s.added", "tasks.git.s.deleted", "tasks.git.s.untracked",
      "tasks.git.s.renamed", "tasks.git.s.conflict", "tasks.git.s.conflict", "tasks.git.s.other",
    ]);
  });
});
