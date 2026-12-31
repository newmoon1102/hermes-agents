import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { CliLogin } from "../components/CliLogin";
import { installIpc } from "../test/ipc";

const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

describe("CliLogin", () => {
  it("waits for the browser, then offers to send again", async () => {
    let finish!: () => void;
    const ipc = installIpc((cmd) => (cmd === "cli_login" ? new Promise<void>((r) => { finish = r; }) : null));
    const resend = vi.fn();
    render(<CliLogin onResend={resend} />);
    click("Đăng nhập Claude Code");
    expect(screen.getByText("Đang chờ đăng nhập…")).toBeInTheDocument();
    await waitFor(() => expect(ipc.count("cli_login")).toBe(1));
    finish();
    fireEvent.click(await screen.findByRole("button", { name: "Gửi lại yêu cầu" }));
    expect(resend).toHaveBeenCalledOnce();
  });

  it("can be cancelled, and says why a sign-in failed", async () => {
    let stop!: (e: unknown) => void;
    let refuse = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "cli_login") {
        if (refuse) throw { code: "E_AUTH", message: "did not succeed", detail: null };
        return new Promise<void>((_, r) => { stop = r; });
      }
      if (cmd === "cli_login_cancel") stop({ code: "E_INVALID_STATE", message: "cancelled", detail: null });
      return null;
    });
    render(<CliLogin />);
    click("Đăng nhập Claude Code");
    click("Hủy");
    await screen.findByRole("button", { name: "Đăng nhập Claude Code" });
    expect(ipc.count("cli_login_cancel")).toBe(1);
    refuse = true;
    click("Đăng nhập Claude Code");
    expect(await screen.findByText(/Đăng nhập không thành công: did not succeed/)).toBeInTheDocument();
  });
});
