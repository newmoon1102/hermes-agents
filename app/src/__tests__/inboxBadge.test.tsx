import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";
import { openCount } from "../state/inbox";
import { block, defaultSettings, doc, preview, summary } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const d = doc([block({ blockId: "P1" }), block({ blockId: "P2" }), block({ blockId: "P3", status: "applied" }), block({ blockId: "P4", status: "failed" })]);
const sum = { ...summary(d), total: 4, pending: 2, invalid: 0, done: 1 };

function ipc(list = [sum]) {
  return installIpc((cmd) => {
    switch (cmd) {
      case "settings_get": return defaultSettings();
      case "secret_status": return {};
      case "task_list": return [];
      case "sessions_list": return [];
      case "proposals_list": return list;
      case "proposal_doc_get": return d;
      case "proposal_preview": return preview("d1#P1");
      case "proposal_reject": return { auditId: "a", blockRef: "d1#P1", status: "rejected" };
      default: return null;
    }
  });
}

const nav = () => screen.getByRole("navigation", { name: /./ });

describe("inbox badge in the sidebar", () => {
  it("counts_pending_invalid_and_failed_proposals", () => {
    expect(openCount([sum])).toBe(3);
    expect(openCount([])).toBe(0);
    expect(openCount([{ ...sum, total: 2, done: 2 }])).toBe(0);
  });

  it("shows_the_number_waiting_beside_the_tab_and_follows_a_decision", async () => {
    ipc();
    render(<App />);
    const tab = await screen.findByRole("button", { name: /Hộp đề xuất.*3 đề xuất cần xử lý/ });
    expect(tab).toHaveTextContent("3");
    fireEvent.click(tab);
    fireEvent.click(await screen.findByRole("button", { name: /· P1$/ }));
    await screen.findByRole("group", { name: "So sánh thay đổi" });
    fireEvent.click(screen.getByRole("button", { name: "Từ chối" }));
    await screen.findByText("Đã từ chối.");
    await waitFor(() => expect(within(nav()).getByRole("button", { name: /Hộp đề xuất.*2 đề xuất cần xử lý/ })).toBeInTheDocument());
  });

  it("is_not_shown_when_nothing_waits", async () => {
    ipc([{ ...sum, total: 1, pending: 0, done: 1 }]);
    render(<App />);
    await waitFor(() => expect(screen.getByRole("button", { name: /^📥 Hộp đề xuất$|^Hộp đề xuất$/ })).toBeInTheDocument());
    expect(screen.queryByText(/đề xuất cần xử lý/)).toBeNull();
  });
});
