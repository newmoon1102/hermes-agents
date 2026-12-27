import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { AuditEntry } from "../api/types";
import { InboxScreen } from "../screens/InboxScreen";
import { block, doc, preview, summary } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const document_ = globalThis.document;

const p1 = block({ blockId: "P1" });
const p2 = block({ blockId: "P2", target: "skills/synced/x/SKILL.md" });
const a1 = block({ blockId: "A1", format: "skillCurator", kind: "merge", applicable: false, target: null, fields: [
  { label: "Members", labelNote: null, value: "a, b", line: 3 },
] });
const p3 = block({ blockId: "P3", status: "applied" });
const p4 = block({ blockId: "P4", status: "failed" });
const p5 = block({ blockId: "P5", status: "undone" });
const p6 = block({ blockId: "P6", status: "invalid", applicable: false });
const p7 = block({ blockId: "P7", status: "rejected" });
const document = doc([p1, p2, a1, p3, p4, p5, p6, p7]);

const applyEntry: AuditEntry = {
  id: "audit-apply-9", ts: "t", actor: "u@local", action: "apply", blockRef: "d1#P3", sourcePath: null, sourceSha256: null,
  targetPath: "C:\\t.md", hashBefore: "a", hashAfter: "b", backupPath: "C:\\t.md.bak.1", reason: null, result: "ok", errorCode: null, message: null,
};

function setup() {
  return installIpc((cmd, args) => {
    switch (cmd) {
      case "proposals_list": return [summary(document)];
      case "proposal_doc_get": return document;
      case "proposal_preview":
        if (args?.blockRef === "d1#P2") {
          return preview("d1#P2", {
            allowed: false, hashBefore: null, hunks: [], matchCount: null,
            denyReasons: [{ code: "E_READ_ONLY_TARGET", message: "skill đồng bộ", detail: null }],
          });
        }
        return preview(String(args?.blockRef));
      case "proposal_approve":
        return { auditId: "audit-1", blockRef: args?.blockRef, status: args?.blockRef === "d1#A1" ? "acknowledged" : "applied",
          targetPath: "C:\\agent\\skills\\demo\\SKILL.md", backupPath: "C:\\agent\\skills\\demo\\SKILL.md.bak.20261216-100000", hashBefore: "h1", hashAfter: "h2" };
      case "proposal_reject": return { auditId: "audit-2", blockRef: args?.blockRef, status: "rejected" };
      case "audit_list": return { items: [applyEntry], total: 1, path: "audit.jsonl" };
      case "apply_undo": return { auditId: "audit-3", blockRef: "d1#P3", status: "undone", targetPath: null, backupPath: null, hashBefore: null, hashAfter: null };
      default: return null;
    }
  });
}

const HANDLED = ["P3", "P5", "P7"];
const card = (id: string) => new RegExp(`· ${id}$`);

/** Opens a proposal from the main view, or from the history tab when it has already been handled. */
async function openBlock(id: string) {
  if (HANDLED.includes(id)) fireEvent.click(await screen.findByRole("tab", { name: /Lịch sử/ }));
  fireEvent.click(await screen.findByRole("button", { name: card(id) }));
}

describe("InboxScreen lists", () => {
  it("main_view_lists_only_proposals_that_still_need_a_decision", async () => {
    setup();
    render(<InboxScreen />);
    await screen.findByRole("button", { name: card("P1") });
    for (const id of ["P1", "P2", "A1", "P4", "P6"]) expect(screen.getByRole("button", { name: card(id) })).toBeInTheDocument();
    for (const id of HANDLED) expect(screen.queryByRole("button", { name: card(id) })).toBeNull();
    expect(screen.getByRole("tab", { name: /Cần xử lý/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tab", { name: /Cần xử lý/ })).toHaveTextContent("5");
    expect(screen.getByRole("tab", { name: /Lịch sử/ })).toHaveTextContent("3");
    // each card says what it is, where it goes and which document it is from
    const p2 = screen.getByRole("button", { name: card("P2") });
    expect(p2).toHaveTextContent("Sửa (patch)");
    expect(p2).toHaveTextContent("…/x/SKILL.md");
    expect(p2).toHaveTextContent("Người dùng sửa lại cách làm");
    expect(p2).toHaveTextContent("Review 1 · P2");
  });

  it("history_holds_the_handled_ones_and_can_be_searched_and_filtered", async () => {
    setup();
    render(<InboxScreen />);
    fireEvent.click(await screen.findByRole("tab", { name: /Lịch sử/ }));
    expect(await screen.findByRole("button", { name: card("P3") })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: card("P5") })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: card("P7") })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: card("P1") })).toBeNull();
    expect(screen.getByText("3 trên 3 đề xuất đã xử lý")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Lọc theo trạng thái"), { target: { value: "rejected" } });
    expect(screen.getByRole("button", { name: card("P7") })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: card("P3") })).toBeNull();
    fireEvent.change(screen.getByLabelText("Lọc theo trạng thái"), { target: { value: "all" } });

    // accents and case are ignored; every word must match
    fireEvent.change(screen.getByLabelText("Tìm trong lịch sử"), { target: { value: "p5 HOAN TAC" } });
    expect(screen.getByRole("button", { name: card("P5") })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: card("P3") })).toBeNull();
    fireEvent.change(screen.getByLabelText("Tìm trong lịch sử"), { target: { value: "không có gì như vậy" } });
    expect(screen.getByText("Không có đề xuất đã xử lý nào khớp.")).toBeInTheDocument();
  });

  it("a_proposal_leaves_the_main_view_once_handled_and_shows_up_in_history", async () => {
    setup();
    render(<InboxScreen />);
    fireEvent.click(await screen.findByRole("button", { name: card("P1") }));
    await screen.findByRole("group", { name: "So sánh thay đổi" });
    fireEvent.click(screen.getByRole("button", { name: "Từ chối" }));
    await screen.findByText("Đã từ chối.");
    expect(screen.queryByRole("button", { name: card("P1") })).toBeNull();
    expect(screen.getByRole("tab", { name: /Cần xử lý/ })).toHaveTextContent("4");
    fireEvent.click(screen.getByRole("tab", { name: /Lịch sử/ }));
    expect(await screen.findByRole("button", { name: card("P1") })).toBeInTheDocument();
  });

  it("says_so_when_nothing_is_left_and_offers_the_history", async () => {
    const done = doc([block({ blockId: "P1", status: "applied" })]);
    installIpc((cmd) => (cmd === "proposals_list" ? [summary(done)] : cmd === "proposal_doc_get" ? done : null));
    render(<InboxScreen />);
    expect(await screen.findByText("Không còn đề xuất nào cần xử lý.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Xem lịch sử \(1 đề xuất đã xử lý\)/ }));
    expect(await screen.findByRole("button", { name: card("P1") })).toBeInTheDocument();
  });
});

describe("InboxScreen", () => {
  it("shows_empty_state", async () => {
    installIpc((cmd) => (cmd === "proposals_list" ? [] : null));
    render(<InboxScreen />);
    expect(await screen.findByText(/Chưa có đề xuất/)).toBeInTheDocument();
  });

  it("approve_with_confirm: diff and target first, explicit confirm, then applied", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P1");
    const diff = await screen.findByRole("group", { name: "So sánh thay đổi" });
    expect(within(diff).getByLabelText("thêm")).toHaveTextContent("+");
    expect(within(diff).getByLabelText("xóa")).toHaveTextContent("-");
    expect(screen.getByText(/C:\\agent\\skills\\demo\\SKILL\.md/)).toBeInTheDocument();

    const approve = screen.getByRole("button", { name: "Duyệt" });
    expect(approve).toBeEnabled();
    fireEvent.click(approve);
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent("SKILL.md.bak.YYYYMMDD-HHMMSS");
    expect(dialog).toHaveTextContent("C:\\agent\\skills\\demo\\SKILL.md");
    // Nothing written until the explicit confirm click.
    expect(ipc.count("proposal_approve")).toBe(0);

    fireEvent.click(within(dialog).getByRole("button", { name: "Xác nhận áp dụng" }));
    await waitFor(() => expect(ipc.count("proposal_approve")).toBe(1));
    expect(ipc.last("proposal_approve")?.args).toEqual({ blockRef: "d1#P1", expectedHashBefore: "h1" });
    expect(await screen.findByText(/Đã áp dụng\. Sao lưu:/)).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("refused_proposal_disabled with the reason shown", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P2");
    const alert = await screen.findByText(/Không thể áp dụng vì/);
    const panel = alert.closest("div") as HTMLElement;
    expect(panel).toHaveTextContent("E_READ_ONLY_TARGET");
    expect(panel).toHaveTextContent("Đích này chỉ đọc");
    expect(screen.getByRole("button", { name: "Duyệt" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Duyệt" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(ipc.count("proposal_approve")).toBe(0);
  });

  it("reject calls proposal_reject only", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P1");
    await screen.findByRole("group", { name: "So sánh thay đổi" });
    fireEvent.change(screen.getByLabelText("Lý do từ chối (tùy chọn)"), { target: { value: "không cần" } });
    fireEvent.click(screen.getByRole("button", { name: "Từ chối" }));
    await waitFor(() => expect(ipc.count("proposal_reject")).toBe(1));
    expect(ipc.last("proposal_reject")?.args).toEqual({ blockRef: "d1#P1", reason: "không cần" });
    expect(ipc.count("proposal_approve")).toBe(0);
    expect(await screen.findByText("Đã từ chối.")).toBeInTheDocument();
  });

  it("undo finds the apply audit entry and calls apply_undo", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P3");
    fireEvent.click(await screen.findByRole("button", { name: "Hoàn tác" }));
    await waitFor(() => expect(ipc.count("apply_undo")).toBe(1));
    expect(ipc.last("apply_undo")?.args).toEqual({ auditId: "audit-apply-9" });
    expect(await screen.findByText("Đã hoàn tác.")).toBeInTheDocument();
  });

  it("undo after approve in the same session reuses the apply audit id", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P1");
    await screen.findByRole("group", { name: "So sánh thay đổi" });
    fireEvent.click(screen.getByRole("button", { name: "Duyệt" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Xác nhận áp dụng" }));
    fireEvent.click(await screen.findByRole("button", { name: "Hoàn tác" }));
    await waitFor(() => expect(ipc.count("apply_undo")).toBe(1));
    expect(ipc.last("apply_undo")?.args).toEqual({ auditId: "audit-1" });
    expect(ipc.count("audit_list")).toBe(0);
  });

  it("curator block is acknowledge-only: no preview, no file diff", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("A1");
    expect(await screen.findByText("Chỉ tham khảo")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Duyệt" })).not.toBeInTheDocument();
    expect(ipc.count("proposal_preview")).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Ghi nhận" }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent("không sửa file nào");
    fireEvent.click(within(dialog).getByRole("button", { name: "Xác nhận ghi nhận" }));
    await waitFor(() => expect(ipc.last("proposal_approve")?.args).toEqual({ blockRef: "d1#A1", expectedHashBefore: null }));
    expect(await screen.findByText("Đã ghi nhận.")).toBeInTheDocument();
  });

  it("failed block can be retried (preview + approve) and rejected", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P4");
    await screen.findByRole("group", { name: "So sánh thay đổi" });
    expect(ipc.last("proposal_preview")?.args).toEqual({ blockRef: "d1#P4" });
    expect(screen.getByRole("button", { name: "Duyệt" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Từ chối" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Duyệt" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Xác nhận áp dụng" }));
    await waitFor(() => expect(ipc.last("proposal_approve")?.args).toEqual({ blockRef: "d1#P4", expectedHashBefore: "h1" }));
  });

  it("undone block can be approved again but not rejected", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P5");
    await screen.findByRole("group", { name: "So sánh thay đổi" });
    expect(ipc.count("proposal_preview")).toBe(1);
    expect(screen.getByRole("button", { name: "Duyệt" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Từ chối" })).not.toBeInTheDocument();
  });

  it("invalid block can only be rejected; rejected block has no actions", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P6");
    expect(await screen.findByRole("button", { name: "Từ chối" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Duyệt" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: /Lịch sử/ }));
    fireEvent.click(await screen.findByRole("button", { name: card("P7") }));
    expect(screen.queryByRole("button", { name: "Từ chối" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Duyệt" })).not.toBeInTheDocument();
    expect(ipc.count("proposal_preview")).toBe(0);
  });

  it("confirm dialog is modal: inert background, Tab trapped, Escape closes, focus restored", async () => {
    const ipc = setup();
    render(<InboxScreen />);
    await openBlock("P1");
    await screen.findByRole("group", { name: "So sánh thay đổi" });
    const trigger = screen.getByRole("button", { name: "Duyệt" });
    trigger.focus();
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog");
    const background = document_.querySelector("section.screen") as HTMLElement;
    expect(background).toHaveAttribute("inert");
    expect(dialog.closest("section")).toBeNull();
    await waitFor(() => expect(dialog).toHaveFocus());

    const yes = within(dialog).getByRole("button", { name: "Xác nhận áp dụng" });
    const cancel = within(dialog).getByRole("button", { name: "Hủy" });
    cancel.focus();
    fireEvent.keyDown(cancel, { key: "Tab" });
    expect(yes).toHaveFocus();
    fireEvent.keyDown(yes, { key: "Tab", shiftKey: true });
    expect(cancel).toHaveFocus();

    fireEvent.keyDown(cancel, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(background).not.toHaveAttribute("inert");
    expect(trigger).toHaveFocus();
    expect(ipc.count("proposal_approve")).toBe(0);
  });
});
