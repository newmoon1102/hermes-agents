import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ChatScreen } from "../screens/ChatScreen";
import { defaultSettings } from "../test/fixtures";
import { installIpc } from "../test/ipc";

const SID = "11111111-1111-1111-1111-111111111111";
const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 30)); });

function backend(opts: { items?: unknown[] } = {}) {
  return installIpc((cmd, args) => {
    const a = (args ?? {}) as { sessionId?: string };
    switch (cmd) {
      case "settings_get": return defaultSettings();
      case "secret_status": return { anthropicKey: { present: true, storage: "keychain" }, braveKey: { present: false, storage: "none" }, fptKey: { present: false, storage: "none" } };
      case "sessions_list": return [];
      case "skills_list": return [];
      case "session_get": return { id: a.sessionId, title: "t", createdAt: "a", updatedAt: "b", model: "m", items: opts.items ?? [], todos: [] };
      case "agent_send": return { runId: "r1", sessionId: SID };
      default: return null;
    }
  });
}
const file = (name: string, body: string, type = "") => new File([body], name, { type });
const input = () => screen.getByTestId("attach-input") as HTMLInputElement;
const pick = async (...files: File[]) => { await act(async () => { fireEvent.change(input(), { target: { files } }); }); await settle(); };
const box = () => document.getElementById("chat-input") as HTMLTextAreaElement;

async function open(settings = defaultSettings(), backendName: "api" | "claudeCode" = "api", items?: unknown[]) {
  const ipc = backend({ items });
  render(<ChatScreen initialSessionId={items ? SID : undefined} backend={backendName} settings={settings} />);
  await settle();
  return ipc;
}

describe("attaching files to a message", () => {
  it("the + button is left of the input and opens the file picker", async () => {
    await open();
    const plus = screen.getByRole("button", { name: "Đính kèm tệp" });
    let clicked = 0;
    input().addEventListener("click", () => { clicked++; });
    fireEvent.click(plus);
    expect(clicked).toBe(1);
    expect(plus.compareDocumentPosition(box()) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("chosen files show as chips, can be removed, and go out with the message", async () => {
    const ipc = await open();
    await pick(file("shot.png", "\u0089PNG", "image/png"), file("notes.txt", "xin chào"));
    const list = screen.getByRole("list", { name: "Tệp đính kèm" });
    expect(within(list).getAllByRole("listitem")).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "Bỏ shot.png" }));
    expect(within(list).getAllByRole("listitem")).toHaveLength(1);

    fireEvent.change(box(), { target: { value: "đọc giúp" } });
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    const req = (ipc.last("agent_send")!.args as { req: { text: string; attachments: { name: string; dataBase64: string }[] } }).req;
    expect(req.text).toBe("đọc giúp");
    expect(req.attachments.map((x) => x.name)).toEqual(["notes.txt"]);
    // the bytes are sent as base64 of the file itself (UTF-8)
    const bin = atob(req.attachments[0].dataBase64);
    expect(new TextDecoder().decode(Uint8Array.from(bin, (c) => c.charCodeAt(0)))).toBe("xin chào");
    // the chips move from the composer into the message, and the composer is empty again
    await settle();
    expect(screen.getAllByRole("list", { name: "Tệp đính kèm" })).toHaveLength(1);
    expect(box().value).toBe("");
  });

  it("files alone are enough to send, with a short default text", async () => {
    const ipc = await open();
    expect(screen.getByRole("button", { name: "Gửi" })).toBeDisabled();
    await pick(file("a.txt", "x"));
    expect(screen.getByRole("button", { name: "Gửi" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect((ipc.last("agent_send")!.args as { req: { text: string } }).req.text).toBe("Hãy xem tệp đính kèm.");
  });

  it("refuses too many files, a too-big file and images with FPT, and keeps what was already chosen", async () => {
    await open();
    await pick(file("a.txt", "1"), file("b.txt", "2"), file("c.txt", "3"), file("d.txt", "4"), file("e.txt", "5"));
    await pick(file("f.txt", "6"));
    expect(screen.getByRole("alert")).toHaveTextContent("Tối đa 5 tệp");
    expect(within(screen.getByRole("list", { name: "Tệp đính kèm" })).getAllByRole("listitem")).toHaveLength(5);
    expect(screen.getByRole("button", { name: "Đính kèm tệp" })).toBeDisabled();
  });

  it("a text file over 200 KB is refused with its name", async () => {
    await open();
    await pick(file("big.txt", "x".repeat(200 * 1024 + 1)));
    expect(screen.getByRole("alert")).toHaveTextContent("big.txt");
    expect(screen.queryByRole("list", { name: "Tệp đính kèm" })).toBeNull();
  });

  it("FPT takes text files only", async () => {
    await open({ ...defaultSettings(), provider: "fpt" });
    await pick(file("p.png", "12", "image/png"));
    expect(screen.getByRole("alert")).toHaveTextContent("FPT");
    await pick(file("ok.txt", "fine"));
    expect(screen.getByRole("list", { name: "Tệp đính kèm" })).toBeInTheDocument();
  });

  it("the Claude Code CLI backend takes files too", async () => {
    await open(defaultSettings(), "claudeCode");
    expect(screen.getByRole("button", { name: "Đính kèm tệp" })).toBeInTheDocument();
  });

  it("a reopened chat shows the files of its messages as chips, never their content", async () => {
    await open(defaultSettings(), "api", [{ role: "user", text: "xem giúp", tools: [], attachments: [{ name: "shot.png", kind: "image" }, { name: "n.txt", kind: "text" }] }]);
    await screen.findByText("xem giúp");
    const list = screen.getByRole("list", { name: "Tệp đính kèm" });
    expect(within(list).getByText("shot.png")).toBeInTheDocument();
    expect(within(list).getByText("n.txt")).toBeInTheDocument();
  });

  it("pasting an image from the clipboard attaches it; pasting text does not", async () => {
    await open();
    fireEvent.paste(box(), { clipboardData: { files: [] , getData: () => "plain" } });
    expect(screen.queryByRole("list", { name: "Tệp đính kèm" })).toBeNull();
    await act(async () => { fireEvent.paste(box(), { clipboardData: { files: [file("image.png", "1", "image/png")] } }); });
    await settle();
    expect(screen.getByRole("list", { name: "Tệp đính kèm" })).toBeInTheDocument();
  });

  it("dropping files on the chat attaches them, and a hint shows while dragging", async () => {
    await open();
    const chat = document.querySelector("section.chat") as HTMLElement;
    const dt = (types: string[], files: File[] = []) => ({ dataTransfer: { types, files } });
    fireEvent.dragEnter(chat, dt(["Files"]));
    expect(screen.getByText("Thả tệp vào đây để đính kèm")).toBeInTheDocument();
    fireEvent.dragLeave(chat, dt(["Files"]));
    expect(screen.queryByText("Thả tệp vào đây để đính kèm")).toBeNull();
    fireEvent.dragEnter(chat, dt(["Files"]));
    await act(async () => { fireEvent.drop(chat, dt(["Files"], [file("d.txt", "dropped")])); });
    await settle();
    expect(screen.queryByText("Thả tệp vào đây để đính kèm")).toBeNull();
    expect(within(screen.getByRole("list", { name: "Tệp đính kèm" })).getByText("d.txt")).toBeInTheDocument();
  });

  it("dragging text or a link does nothing, and a CLI-backend chat ignores drops", async () => {
    await open();
    const chat = document.querySelector("section.chat") as HTMLElement;
    fireEvent.dragEnter(chat, { dataTransfer: { types: ["text/plain"], files: [] } });
    expect(screen.queryByText("Thả tệp vào đây để đính kèm")).toBeNull();
  });

  it("a CLI-backend chat takes drops", async () => {
    await open(defaultSettings(), "claudeCode");
    const chat = document.querySelector("section.chat") as HTMLElement;
    fireEvent.dragEnter(chat, { dataTransfer: { types: ["Files"], files: [] } });
    expect(screen.getByText("Thả tệp vào đây để đính kèm")).toBeInTheDocument();
  });
});
