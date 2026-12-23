import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { TaskInput, TaskRecord } from "../api/types";
import { useTasks } from "../hooks/useTasks";
import { TasksScreen } from "../screens/TasksScreen";
import { toDraft, toInput, validateTask } from "../state/tasks";
import { defaultSettings, task } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const settings = defaultSettings({ backend: "claudeCode" });

function Host() {
  return <TasksScreen store={useTasks()} settings={settings} onSettings={() => undefined} />;
}

/** Opens the form: a new task, or the given draft. */
async function openForm(draft?: TaskRecord, refuse?: string) {
  const ipc = installIpc((cmd, args) => {
    switch (cmd) {
      case "task_list": return draft ? [draft] : [];
      case "skills_list": return [];
      case "task_save": return task("new", args!.input as Partial<TaskRecord>);
      case "task_submit":
        if (refuse) throw { code: "E_CONFIG", message: "x", detail: refuse };
        return task("new", { status: "queued" });
      default: return null;
    }
  });
  render(<Host />);
  fireEvent.click(await screen.findByRole("button", { name: draft ? /^Sửa nháp/ : "Giao việc đầu tiên" }));
  return ipc;
}
const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const RUN = "Sửa file và chạy lệnh, hỏi từng lần";
const EDIT = "Sửa file, không hỏi từng lần";

describe("Task form with the Claude Code CLI", () => {
  it("can assign, and says before it what the CLI does not do", async () => {
    await openForm();
    const assign = screen.getByRole("button", { name: "Giao việc" });
    expect(assign).toBeEnabled();
    expect(screen.getByRole("button", { name: "Lưu nháp" })).toBeEnabled();
    expect(assign).toHaveAccessibleDescription(/tự áp dụng mọi lần sửa file trong thư mục của việc, không có thẻ duyệt từng lần \(các lần sửa mà CLI báo lại được ghi vào Nhật ký; một dòng báo quá lớn có thể không được ghi\)/);
    expect(assign).toHaveAccessibleDescription(/Không có lệnh shell/);
    expect(assign).toHaveAccessibleDescription(/số vòng và token không áp dụng, chỉ giới hạn thời gian có hiệu lực/);
    expect(screen.getByRole("option", { name: "Mặc định của Claude Code CLI" })).toBeInTheDocument();
  });

  it("offers reading and editing without per-edit approval, and no shell", async () => {
    await openForm();
    expect(screen.getByRole("radio", { name: "Chỉ đọc" })).toBeEnabled();
    const edit = screen.getByRole("radio", { name: EDIT });
    expect(edit).toBeChecked();
    expect(edit).toHaveAccessibleDescription(/không chờ bạn duyệt/);
    const run = screen.getByRole("radio", { name: RUN });
    expect(run).toBeDisabled();
    expect(run).toHaveAccessibleDescription(/Không dùng được với Claude Code CLI/);
  });

  it("locks the limits that do not apply and sends their defaults", async () => {
    const ipc = await openForm(task("n", { skill: "demo", limits: { maxRounds: 50, maxMinutes: 30, maxTokens: 900000 } }));
    for (const [label, value] of [["Số vòng tối đa", "25"], ["Ngân sách token", "500000"]]) {
      expect(screen.getByLabelText(label)).toBeDisabled();
      expect(screen.getByLabelText(label)).toHaveValue(value);
      expect(screen.getByLabelText(label)).toHaveAccessibleDescription("Không áp dụng cho Claude Code CLI.");
    }
    const skill = screen.getByLabelText("Kỹ năng (tùy chọn)");
    expect(skill).toBeDisabled();
    expect(skill).toHaveAccessibleDescription(/không dùng kỹ năng của ứng dụng/);
    expect(screen.getByLabelText("Thời gian tối đa (phút)")).toBeEnabled();
    type("Thời gian tối đa (phút)", "45");
    click("Giao việc");
    expect(await screen.findByText("Đã giao việc.")).toBeInTheDocument();
    const input = ipc.last("task_save")!.args!.input as TaskInput;
    expect(input.limits).toEqual({ maxRounds: 25, maxMinutes: 45, maxTokens: 500000 });
    expect(input.permission).toBe("edit");
    expect(input.skill).toBeNull();
    expect(ipc.count("task_submit")).toBe(1);
  });

  it("asks for another level when a draft has shell commands, instead of changing it silently", async () => {
    const ipc = await openForm(task("n", { permission: "edit_and_run" }));
    expect(screen.getByRole("radio", { name: RUN })).toBeChecked();
    click("Giao việc");
    const group = screen.getByRole("radiogroup", { name: "Mức quyền" });
    expect(group).toBeInvalid();
    expect(group).toHaveFocus();
    expect(group).toHaveAccessibleDescription(/Hãy chọn mức quyền khác/);
    expect(ipc.count("task_save")).toBe(0);
    fireEvent.click(screen.getByRole("radio", { name: "Chỉ đọc" }));
    expect(group).toBeValid();
    click("Giao việc");
    await waitFor(() => expect(ipc.count("task_submit")).toBe(1));
    expect(ipc.last("task_save")?.args).toMatchObject({ input: { permission: "read_only" } });
  });

  it("explains task_cli_no_shell", async () => {
    await openForm(task("n"), "task_cli_no_shell");
    click("Giao việc");
    expect(await screen.findByRole("alert")).toHaveTextContent(/Claude Code CLI không có lệnh shell/);
  });

  it("applies these rules only to the CLI", () => {
    const d = { ...toDraft(null, ["/w"]), title: "t", request: "r", permission: "edit_and_run" as const, rounds: "7", tokens: "bad" };
    expect(Object.keys(validateTask(d, ["/w"]))).toEqual(["tokens"]);
    expect(Object.keys(validateTask({ ...d, minutes: "0" }, ["/w"], true))).toEqual(["permission", "minutes"]);
    expect(toInput({ ...d, tokens: "10000" }, null).limits).toEqual({ maxRounds: 7, maxMinutes: 120, maxTokens: 10000 });
  });
});
