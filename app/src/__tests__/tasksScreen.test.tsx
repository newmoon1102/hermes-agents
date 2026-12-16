import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { TasksScreen } from "../screens/TasksScreen";
import { useTasks } from "../hooks/useTasks";
import { installIpc } from "../test/ipc";

function Harness({ hermes = true }: { hermes?: boolean }) {
  const tasks = useTasks();
  return <TasksScreen tasks={tasks} hermesEnabled={hermes} offline={false} />;
}

const ev = (event: string, data: Record<string, unknown>, seq: number) => ({ runId: "run_1", seq, event, data: { event, run_id: "run_1", ...data } });

async function start(text: string) {
  fireEvent.change(screen.getByLabelText("Nội dung việc cần làm"), { target: { value: text } });
  fireEvent.click(screen.getByRole("button", { name: "Giao việc" }));
}

describe("TasksScreen", () => {
  it("starts a run, shows progress, asks for approval and shows the result", async () => {
    const ipc = installIpc((cmd) => {
      if (cmd === "task_start") return { runId: "run_1", status: "started" };
      if (cmd === "task_approve") return { resolved: 1 };
      return null;
    });
    render(<Harness />);
    await start("dọn thư mục tạm");
    await waitFor(() => expect(ipc.last("task_start")?.args).toEqual({ input: "dọn thư mục tạm", model: null }));
    expect(await screen.findByText("dọn thư mục tạm")).toBeInTheDocument();

    await act(async () => {
      await emit("task:event", ev("run.started", {}, 0));
      await emit("task:event", ev("tool.started", { tool: "terminal", preview: "ls /tmp", tool_call_id: "c1" }, 1));
      await emit("task:event", ev("approval.request", { command: "rm -rf /tmp/x", description: "Xóa file", choices: ["once", "deny"] }, 2));
    });
    expect(await screen.findByText("Hermes xin phép thực hiện")).toBeInTheDocument();
    expect(screen.getByText("rm -rf /tmp/x")).toBeInTheDocument();
    expect(screen.getByText("Chờ bạn duyệt")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Cho phép một lần" }));
    await waitFor(() => expect(ipc.last("task_approve")?.args).toEqual({ runId: "run_1", choice: "once", requestId: null }));
    await waitFor(() => expect(screen.queryByText("Hermes xin phép thực hiện")).not.toBeInTheDocument());

    await act(async () => {
      await emit("task:event", ev("approval.responded", { choice: "once" }, 3));
      await emit("task:event", ev("tool.completed", { tool: "terminal", duration: 0.5, error: false, preview: "ok", tool_call_id: "c1" }, 4));
      await emit("task:event", ev("run.completed", { output: "Đã dọn xong", completed: true }, 5));
    });
    expect(await screen.findByText("Hoàn thành")).toBeInTheDocument();
    expect(screen.getByText("Đã dọn xong")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Dừng" })).not.toBeInTheDocument();
  });

  it("events that arrive before task_start resolves are not lost", async () => {
    let release: (v: { runId: string; status: string }) => void = () => undefined;
    const pending = new Promise<{ runId: string; status: string }>((r) => { release = r; });
    installIpc((cmd) => (cmd === "task_start" ? pending : null));
    render(<Harness />);
    await start("việc nhanh");
    await act(async () => {
      await emit("task:event", ev("run.started", {}, 0));
      await emit("task:event", ev("run.completed", { output: "xong rất nhanh" }, 1));
    });
    await act(async () => { release({ runId: "run_1", status: "started" }); });
    expect(await screen.findByText("xong rất nhanh")).toBeInTheDocument();
    expect(screen.getByText("Hoàn thành")).toBeInTheDocument();
  });

  it("Stop calls task_stop for a running task", async () => {
    const ipc = installIpc((cmd) => (cmd === "task_start" ? { runId: "run_1", status: "started" } : { status: "stopping" }));
    render(<Harness />);
    await start("việc dài");
    await act(async () => { await emit("task:event", ev("run.started", {}, 0)); });
    fireEvent.click(await screen.findByRole("button", { name: "Dừng" }));
    await waitFor(() => expect(ipc.last("task_stop")?.args).toEqual({ runId: "run_1" }));
    expect(await screen.findByText("Đang dừng")).toBeInTheDocument();
  });

  it("explains that tasks need Hermes when the Claude provider is selected", () => {
    installIpc(() => null);
    render(<Harness hermes={false} />);
    expect(screen.getByText(/Giao việc chạy trên Hermes/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Nội dung việc cần làm")).toBeNull();
  });

  it("shows a start error from the backend", async () => {
    installIpc((cmd) => {
      if (cmd === "task_start") throw { code: "E_AUTH", message: "Hermes rejected the API key", detail: null };
      return null;
    });
    render(<Harness />);
    await start("x");
    expect(await screen.findByRole("alert")).toBeInTheDocument();
  });
});
