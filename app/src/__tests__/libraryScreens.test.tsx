import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { MemoryDoc, Schedule } from "../api/types";
import { MemoryScreen } from "../screens/MemoryScreen";
import { SchedulesScreen } from "../screens/SchedulesScreen";
import { SessionsScreen } from "../screens/SessionsScreen";
import { SkillsScreen } from "../screens/SkillsScreen";
import { installIpc } from "../test/ipc";

const SID = "11111111-1111-4111-8111-111111111111";
const session = { id: SID, title: "Phiên thử", createdAt: "c", updatedAt: "u1", model: "m", messageCount: 2 };
const view = {
  ...session,
  items: [
    { role: "user", text: "xin chào", tools: [] },
    { role: "assistant", text: "trả lời", tools: [{ callId: "c1", name: "read_file", input: { path: "a" }, output: "NỘI DUNG FILE", isError: false }] },
  ],
};

describe("SessionsScreen", () => {
  it("lists, searches, shows transcript with collapsed tools, opens in chat, no delete", async () => {
    const ipc = installIpc((cmd) => (cmd === "sessions_list" ? [session] : cmd === "session_get" ? view : null));
    const onOpen = vi.fn();
    render(<SessionsScreen onOpenInChat={onOpen} />);
    fireEvent.click(await screen.findByRole("button", { name: /Phiên thử/ }));
    expect(await screen.findByText("xin chào")).toBeInTheDocument();
    expect(ipc.last("session_get")?.args).toEqual({ sessionId: SID });
    const details = document.querySelector("details") as HTMLDetailsElement;
    expect(details.open).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Tiếp tục trong Chat" }));
    expect(onOpen).toHaveBeenCalledWith(SID);
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: " abc " } });
    await waitFor(() => expect(ipc.last("sessions_list")?.args).toEqual({ query: "abc" }));
    expect(screen.queryByRole("button", { name: /xóa|delete/i })).toBeNull();
  });
});

const memDocs: MemoryDoc[] = [
  { name: "MEMORY", content: "abc", charCount: 3, charLimit: 8000, exists: true },
  { name: "USER", content: "u", charCount: 1, charLimit: 4000, exists: true },
];

describe("MemoryScreen", () => {
  it("shows counter, saves with name+content, guards dirty tab switch", async () => {
    const ipc = installIpc((cmd, args) => {
      if (cmd === "memory_get") return memDocs;
      if (cmd === "memory_save") return { ...memDocs[0], content: args?.content, charCount: 5 };
      return null;
    });
    render(<MemoryScreen />);
    fireEvent.click(screen.getByRole("button", { name: "Sửa dạng văn bản" }));
    const ta = (await screen.findByLabelText(/Nội dung MEMORY/)) as HTMLTextAreaElement;
    expect(screen.getByText("Dung lượng: 3/8000 ký tự")).toBeInTheDocument();
    fireEvent.change(ta, { target: { value: "abcde" } });
    expect(screen.getByText("Dung lượng: 5/8000 ký tự")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: /USER/ }));
    expect(screen.getByText(/Bỏ thay đổi và chuyển tệp/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Ở lại chỉnh sửa" }));
    fireEvent.click(screen.getByRole("button", { name: "Lưu bộ nhớ" }));
    await screen.findByText("Đã lưu.");
    expect(ipc.last("memory_save")?.args).toEqual({ name: "MEMORY", content: "abcde" });
    fireEvent.click(screen.getByRole("tab", { name: /USER/ }));
    expect(await screen.findByLabelText(/Nội dung USER/)).toHaveValue("u");
  });

  it("shows the ELimit error from the command", async () => {
    installIpc((cmd) => {
      if (cmd === "memory_get") return memDocs;
      throw { code: "E_LIMIT", message: "MEMORY vượt 8000", detail: null };
    });
    render(<MemoryScreen />);
    fireEvent.click(screen.getByRole("button", { name: "Sửa dạng văn bản" }));
    fireEvent.change(await screen.findByLabelText(/Nội dung MEMORY/), { target: { value: "xyz" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu bộ nhớ" }));
    const alert = await screen.findByRole("alert");
    expect(within(alert).getByText("Vượt quá giới hạn cho phép.")).toBeInTheDocument();
    expect(within(alert).getByText("MEMORY vượt 8000")).toBeInTheDocument();
  });
});

describe("SkillsScreen", () => {
  const info = [{ name: "demo", description: "mô tả demo", sizeBytes: 10, updatedAt: null }];
  const handler = (cmd: string) => {
    if (cmd === "skills_list") return info;
    if (cmd === "skill_get") return { name: "demo", description: "mô tả demo", body: "thân", path: "skills/demo/SKILL.md" };
    if (cmd === "skill_save") return { name: "demo", description: "d", body: "b", path: "p" };
    return null;
  };

  it("views and saves an existing skill", async () => {
    const ipc = installIpc(handler);
    render(<SkillsScreen />);
    fireEvent.click(await screen.findByRole("button", { name: /demo/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Sửa SKILL.md" }));
    const body = await screen.findByLabelText("Nội dung");
    expect(body).toHaveValue("thân");
    fireEvent.change(body, { target: { value: "mới" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu kỹ năng" }));
    await screen.findByText("Đã lưu.");
    expect(ipc.last("skill_save")?.args).toEqual({ name: "demo", description: "mô tả demo", body: "mới" });
  });

  it("blocks invalid skill names and saves a valid new one", async () => {
    const ipc = installIpc(handler);
    render(<SkillsScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "Kỹ năng mới" }));
    fireEvent.change(screen.getByLabelText("Tên kỹ năng"), { target: { value: "Bad_Name" } });
    fireEvent.change(screen.getByLabelText("Mô tả"), { target: { value: "d" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu kỹ năng" }));
    expect(await screen.findByText("Tên kỹ năng không hợp lệ.")).toBeInTheDocument();
    expect(ipc.count("skill_save")).toBe(0);
    fireEvent.change(screen.getByLabelText("Tên kỹ năng"), { target: { value: "good-name1" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu kỹ năng" }));
    await waitFor(() => expect(ipc.last("skill_save")?.args).toEqual({ name: "good-name1", description: "d", body: "" }));
  });
});

describe("SchedulesScreen", () => {
  const sched: Schedule = {
    id: "s1", name: "Báo cáo", prompt: "tóm tắt", kind: "interval", everyMinutes: 30, dailyAt: null, enabled: true,
    lastRunAt: "2026-12-21T01:00", nextRunAt: "2026-12-21T01:30", lastStatus: "ok", lastError: null,
  };
  const handler = (cmd: string, args?: Record<string, unknown>) => {
    switch (cmd) {
      case "schedules_list": return [sched];
      case "schedule_save": return { ...sched, id: "s1" };
      case "schedule_run_now": return { runId: "r", sessionId: "x" };
      case "schedule_runs": return [{ file: "20261221T010000.md", startedAt: "2026-12-21T01:00", sizeBytes: 12 }];
      case "schedule_run_read": return `kết quả ${String(args?.file)}`;
      default: return null;
    }
  };

  it("renders table, note, runs and viewer; run now", async () => {
    const ipc = installIpc(handler);
    render(<SchedulesScreen />);
    expect(await screen.findByText("Báo cáo")).toBeInTheDocument();
    expect(screen.getByText("Mỗi 30 phút")).toBeInTheDocument();
    expect(screen.getByText("Thành công")).toBeInTheDocument();
    expect(screen.getByRole("note")).toHaveTextContent("chỉ đọc");
    fireEvent.click(screen.getByRole("button", { name: "Chạy ngay Báo cáo" }));
    await screen.findByText("Đã bắt đầu chạy lịch này.");
    expect(ipc.last("schedule_run_now")?.args).toEqual({ id: "s1" });
    fireEvent.click(screen.getByRole("button", { name: "Xem kết quả Báo cáo" }));
    fireEvent.click(await screen.findByRole("button", { name: /2026-12-21T01:00\s*12 byte/ }));
    expect(await screen.findByText("kết quả 20261221T010000.md")).toBeInTheDocument();
    expect(ipc.last("schedule_run_read")?.args).toEqual({ id: "s1", file: "20261221T010000.md" });
  });

  it("a_failed_run_is_listed_with_a_tag_and_opens_as_an_error_report", async () => {
    const report = "ERROR-REPORT v1\ncode: E_HTTP\nmessage: Anthropic returned an error\ndetail: invalid_request_error: model: claude-x not found\n";
    installIpc((cmd, args) => {
      if (cmd === "schedule_runs") return [{ file: "20261222T010000.md", startedAt: "2026-12-22T01:00", sizeBytes: 140, failed: true }, { file: "20261221T010000.md", startedAt: "2026-12-21T01:00", sizeBytes: 12 }];
      if (cmd === "schedule_run_read") return args?.file === "20261222T010000.md" ? report : "kết quả tốt";
      return handler(cmd, args);
    });
    render(<SchedulesScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "Xem kết quả Báo cáo" }));
    const failed = await screen.findByRole("button", { name: /2026-12-22T01:00\s*Lỗi/ });
    fireEvent.click(failed);
    const article = await screen.findByRole("article", { name: "Lần chạy này bị lỗi" });
    expect(article).toHaveTextContent("E_HTTP");
    expect(article).toHaveTextContent("Anthropic returned an error");
    expect(within(article).getByLabelText("Chi tiết từ nhà cung cấp")).toHaveTextContent("invalid_request_error: model: claude-x not found");
    expect(article).toHaveTextContent("tên mô hình không đúng");
    // an ordinary run still shows its text
    fireEvent.click(screen.getByRole("button", { name: /2026-12-21T01:00\s*12 byte/ }));
    expect(await screen.findByText("kết quả tốt")).toBeInTheDocument();
    expect(screen.queryByRole("article", { name: "Lần chạy này bị lỗi" })).toBeNull();
  });

  it("an_error_report_without_detail_says_so_and_an_unknown_code_gets_the_general_advice", async () => {
    installIpc((cmd, args) => {
      if (cmd === "schedule_runs") return [{ file: "20261222T010000.md", startedAt: "2026-12-22T01:00", sizeBytes: 60, failed: true }];
      if (cmd === "schedule_run_read") return "ERROR-REPORT v1\ncode: E_IO\nmessage: disk full\ndetail: \n";
      return handler(cmd, args);
    });
    render(<SchedulesScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "Xem kết quả Báo cáo" }));
    fireEvent.click(await screen.findByRole("button", { name: /2026-12-22T01:00/ }));
    const article = await screen.findByRole("article", { name: "Lần chạy này bị lỗi" });
    expect(article).toHaveTextContent("Nhà cung cấp không gửi thêm chi tiết.");
    expect(article).toHaveTextContent("Đọc thông báo và chi tiết ở trên");
  });

  it("delete_asks_first_says_data_is_kept_then_archives_and_reloads", async () => {
    let listed = [sched];
    const ipc = installIpc((cmd, args) => (cmd === "schedules_list" ? listed : cmd === "schedule_archive" ? ((listed = []), null) : handler(cmd, args)));
    render(<SchedulesScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "Xóa Báo cáo" }));
    const ask = screen.getByRole("group", { name: "Xóa Báo cáo" });
    expect(ask).toHaveTextContent("Dữ liệu và kết quả các lần chạy trước vẫn được giữ");
    expect(ipc.count("schedule_archive")).toBe(0);
    // cancel changes nothing
    fireEvent.click(within(ask).getByRole("button", { name: "Hủy" }));
    expect(screen.queryByRole("group", { name: "Xóa Báo cáo" })).toBeNull();
    expect(ipc.count("schedule_archive")).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Xóa Báo cáo" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Xóa Báo cáo" })).getByRole("button", { name: "Xóa lịch" }));
    await waitFor(() => expect(ipc.last("schedule_archive")?.args).toEqual({ id: "s1" }));
    expect(await screen.findByText("Đã xóa lịch “Báo cáo”. Dữ liệu được giữ lại.")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByText("Mỗi 30 phút")).toBeNull());
  });

  it("delete_failure_is_shown_and_the_schedule_stays", async () => {
    installIpc((cmd, args) => { if (cmd === "schedule_archive") throw { code: "E_IO", message: "hỏng", detail: null }; return handler(cmd, args); });
    render(<SchedulesScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "Xóa Báo cáo" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Xóa Báo cáo" })).getByRole("button", { name: "Xóa lịch" }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(screen.getByText("Mỗi 30 phút")).toBeInTheDocument();
  });

  it("validates interval range and saves a valid edit", async () => {
    const ipc = installIpc(handler);
    render(<SchedulesScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "Sửa Báo cáo" }));
    const every = screen.getByLabelText(/Mỗi bao nhiêu phút/);
    fireEvent.change(every, { target: { value: "4" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu lịch" }));
    expect(await screen.findByText(/từ 5 đến 10080/)).toBeInTheDocument();
    fireEvent.change(every, { target: { value: "10081" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu lịch" }));
    expect(ipc.count("schedule_save")).toBe(0);
    fireEvent.change(every, { target: { value: "5" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu lịch" }));
    await waitFor(() => expect(ipc.last("schedule_save")?.args).toEqual({
      input: { id: "s1", name: "Báo cáo", prompt: "tóm tắt", kind: "interval", everyMinutes: 5, dailyAt: null, enabled: true },
    }));
  });

  it("creates a daily schedule and rejects bad time", async () => {
    const ipc = installIpc(handler);
    render(<SchedulesScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "Lịch mới" }));
    fireEvent.change(screen.getByLabelText("Tên lịch"), { target: { value: "Sáng" } });
    fireEvent.change(screen.getByLabelText("Yêu cầu cho agent"), { target: { value: "chào" } });
    fireEvent.change(screen.getByLabelText("Kiểu lịch"), { target: { value: "daily" } });
    fireEvent.change(screen.getByLabelText(/Giờ chạy/), { target: { value: "25:99" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu lịch" }));
    expect(await screen.findByText(/HH:MM \(00:00/)).toBeInTheDocument();
    expect(ipc.count("schedule_save")).toBe(0);
    fireEvent.change(screen.getByLabelText(/Giờ chạy/), { target: { value: "07:30" } });
    fireEvent.click(screen.getByRole("button", { name: "Lưu lịch" }));
    await waitFor(() => expect(ipc.last("schedule_save")?.args).toEqual({
      input: { id: null, name: "Sáng", prompt: "chào", kind: "daily", everyMinutes: null, dailyAt: "07:30", enabled: true },
    }));
  });
});
