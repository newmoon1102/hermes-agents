import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ChatScreen } from "../screens/ChatScreen";
import { installIpc } from "../test/ipc";

const SKILLS = [
  { name: "review", description: "Review code <b>bold</b>", sizeBytes: 1, updatedAt: null },
  { name: "code-review", description: "Second", sizeBytes: 1, updatedAt: null },
  { name: "deploy", description: "Ship it", sizeBytes: 1, updatedAt: null },
];

function setup() {
  return installIpc((cmd) => {
    switch (cmd) {
      case "sessions_list": return [];
      case "skills_list": return SKILLS;
      case "agent_send": return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      default: return null;
    }
  });
}

const opts = () => within(screen.getByRole("listbox")).getAllByRole("option");
const input = () => screen.getByLabelText("Tin nhắn") as HTMLTextAreaElement;
const type = (v: string) => fireEvent.change(input(), { target: { value: v } });

async function ready(ipc: ReturnType<typeof setup>, backend: "api" | "claudeCode" = "api") {
  const view = render(<ChatScreen backend={backend} />);
  if (backend === "api") await waitFor(() => expect(ipc.count("skills_list")).toBe(1));
  await new Promise((r) => setTimeout(r, 20));
  return view;
}

describe("slash menu in ChatScreen", () => {
  it("typing / shows a listbox with a11y attributes", async () => {
    await ready(setup());
    expect(input()).not.toHaveAttribute("role");
    expect(input()).not.toHaveAttribute("aria-expanded");
    expect(input()).not.toHaveAttribute("aria-activedescendant");
    type("/");
    const list = await screen.findByRole("listbox", { name: "Gợi ý skill" });
    const opts = within(list).getAllByRole("option");
    expect(opts).toHaveLength(3);
    expect(opts[0]).toHaveAttribute("aria-selected", "true");
    expect(input()).not.toHaveAttribute("aria-expanded");
    expect(input()).toHaveAttribute("aria-autocomplete", "list");
    expect(input()).toHaveAttribute("aria-controls", list.id);
    expect(input()).toHaveAttribute("aria-activedescendant", opts[0].id);
  });

  it("filters by prefix then substring and shows an empty note", async () => {
    await ready(setup());
    type("/rev");
    await screen.findByRole("listbox");
    expect(opts().map((o) => o.textContent)).toEqual([
      "/reviewReview code <b>bold</b>", "/code-reviewSecond",
    ]);
    type("/zzz");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.getByText("Không có skill phù hợp")).toBeInTheDocument();
  });

  it("renders skill description as plain text", async () => {
    const { container } = await ready(setup());
    type("/");
    await screen.findByRole("listbox");
    expect(container.querySelector(".slash-menu b")).toBeNull();
    expect(screen.getByText("Review code <b>bold</b>")).toBeInTheDocument();
  });

  it("ArrowDown + Enter completes without sending", async () => {
    const ipc = setup();
    await ready(ipc);
    type("/");
    await screen.findByRole("listbox");
    fireEvent.keyDown(input(), { key: "ArrowDown" });
    expect(opts()[1]).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(input(), { key: "Enter" });
    expect(input().value).toBe("/code-review ");
    expect(ipc.count("agent_send")).toBe(0);
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("ArrowUp wraps and Tab completes", async () => {
    await ready(setup());
    type("/");
    await screen.findByRole("listbox");
    fireEvent.keyDown(input(), { key: "ArrowUp" });
    fireEvent.keyDown(input(), { key: "Tab" });
    expect(input().value).toBe("/deploy ");
  });

  it("Esc closes the menu until the text changes", async () => {
    await ready(setup());
    type("/re");
    await screen.findByRole("listbox");
    fireEvent.keyDown(input(), { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
    type("/rev");
    expect(await screen.findByRole("listbox")).toBeInTheDocument();
  });

  it("click completes", async () => {
    await ready(setup());
    type("/dep");
    fireEvent.click(within(await screen.findByRole("listbox")).getByRole("option", { name: /deploy/ }));
    expect(input().value).toBe("/deploy ");
  });

  it("no menu when the cursor is outside the first token", async () => {
    await ready(setup());
    type("/rev hello");
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("send `/review hello` passes skill", async () => {
    const ipc = setup();
    await ready(ipc);
    type("/review hello");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect(ipc.last("agent_send")?.args).toEqual({
      req: { sessionId: null, text: "/review hello", model: null, skill: "review" },
    });
  });

  it("`/name` alone sends with skill", async () => {
    const ipc = setup();
    await ready(ipc);
    type("/deploy");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect((ipc.last("agent_send")?.args as { req: { skill?: string } }).req.skill).toBe("deploy");
  });

  it("paths and unknown names send without skill", async () => {
    const ipc = setup();
    await ready(ipc);
    type("/etc/hosts");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    const req = (ipc.last("agent_send")?.args as { req: Record<string, unknown> }).req;
    expect(req).toEqual({ sessionId: null, text: "/etc/hosts", model: null });
    expect("skill" in req && req.skill).toBeFalsy();
  });

  it("claudeCode backend hides the menu and never sends skill", async () => {
    const ipc = setup();
    await ready(ipc, "claudeCode");
    expect(ipc.count("skills_list")).toBe(0);
    type("/review hi");
    expect(screen.queryByRole("listbox")).toBeNull();
    type("/");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(input()).not.toHaveAttribute("aria-autocomplete");
    type("/review hi");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    const req = (ipc.last("agent_send")?.args as { req: Record<string, unknown> }).req;
    expect(req.skill).toBeUndefined();
  });

  it("F3: Esc, clear, then / reopens the menu", async () => {
    await ready(setup());
    type("/re");
    await screen.findByRole("listbox");
    fireEvent.keyDown(input(), { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
    type("");
    type("/re");
    expect(await screen.findByRole("listbox")).toBeInTheDocument();
  });

  it("F4: Shift/Ctrl/Alt/Meta+Tab never complete, plain Tab does", async () => {
    await ready(setup());
    type("/");
    await screen.findByRole("listbox");
    for (const mod of ["shiftKey", "ctrlKey", "altKey", "metaKey"]) {
      fireEvent.keyDown(input(), { key: "Tab", [mod]: true });
      expect(input().value).toBe("/");
    }
    fireEvent.keyDown(input(), { key: "Tab" });
    expect(input().value).toBe("/review ");
  });

  it("F4: Tab with no open menu items does not complete", async () => {
    await ready(setup());
    type("/zzz");
    fireEvent.keyDown(input(), { key: "Tab" });
    expect(input().value).toBe("/zzz");
  });

  it("F5: Enter/Tab/Esc/arrows are ignored while composing", async () => {
    const ipc = setup();
    await ready(ipc);
    type("/");
    await screen.findByRole("listbox");
    fireEvent.keyDown(input(), { key: "ArrowDown", isComposing: true });
    expect(opts()[0]).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(input(), { key: "Enter", isComposing: true });
    fireEvent.keyDown(input(), { key: "Tab", keyCode: 229 });
    expect(input().value).toBe("/");
    fireEvent.keyDown(input(), { key: "Escape", isComposing: true });
    expect(screen.getByRole("listbox")).toBeInTheDocument();
    fireEvent.keyDown(input(), { key: "Escape", keyCode: 229 });
    expect(screen.getByRole("listbox")).toBeInTheDocument();
    expect(ipc.count("agent_send")).toBe(0);
  });

  it("F2: a skill installed after mount works without remounting", async () => {
    let list = SKILLS;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") return list;
      if (cmd === "agent_send") return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    list = [...SKILLS, { name: "fresh", description: "New", sizeBytes: 1, updatedAt: null }];
    type("/fre");
    expect(await screen.findByRole("option", { name: /fresh/ })).toBeInTheDocument();
    expect(ipc.count("skills_list")).toBe(2);
    type("");
    list = [...list, { name: "later", description: "L", sizeBytes: 1, updatedAt: null }];
    type("/later go");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect((ipc.last("agent_send")?.args as { req: { skill?: string } }).req.skill).toBe("later");
  });

  it("F2: refresh failure at send keeps the text and shows an error", async () => {
    let fail = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") {
        if (fail) throw { code: "E_IO", message: "x" };
        return SKILLS;
      }
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    fail = true;
    type("/newone hi");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không tải được danh sách skill");
    expect(input().value).toBe("/newone hi");
    expect(ipc.count("agent_send")).toBe(0);
  });

  it("F1: text typed while the send-time refresh is pending is kept; the captured text is sent", async () => {
    let release: (v: unknown) => void = () => undefined;
    let hold = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") return hold ? new Promise((r) => { release = r; }) : SKILLS;
      if (cmd === "agent_send") return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    type("/tmp is full");
    await waitFor(() => expect(ipc.count("skills_list")).toBe(2));
    await new Promise((r) => setTimeout(r, 20));
    hold = true;
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("skills_list")).toBe(3));
    type("/tmp is full, and more text");
    release(SKILLS);
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect((ipc.last("agent_send")?.args as { req: { text: string } }).req.text).toBe("/tmp is full");
    expect(input().value).toBe("/tmp is full, and more text");
  });

  it("F1: the textarea is cleared when it still holds the sent text", async () => {
    let release: (v: unknown) => void = () => undefined;
    let hold = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") return hold ? new Promise((r) => { release = r; }) : SKILLS;
      if (cmd === "agent_send") return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    type("/tmp is full");
    await waitFor(() => expect(ipc.count("skills_list")).toBe(2));
    await new Promise((r) => setTimeout(r, 20));
    hold = true;
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("skills_list")).toBe(3));
    release(SKILLS);
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    await waitFor(() => expect(input().value).toBe(""));
  });

  it("F1: a session switch while the refresh is pending still sends to the original session", async () => {
    const OLD = "11111111-1111-1111-1111-111111111111";
    let release: (v: unknown) => void = () => undefined;
    let hold = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [{ id: OLD, title: "Old chat", createdAt: "a", updatedAt: "b", model: "m", messageCount: 2 }];
      if (cmd === "session_get") return { id: OLD, title: "Old chat", createdAt: "a", updatedAt: "b", model: "m", items: [] };
      if (cmd === "skills_list") return hold ? new Promise((r) => { release = r; }) : SKILLS;
      if (cmd === "agent_send") return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    type("/tmp is full");
    await waitFor(() => expect(ipc.count("skills_list")).toBe(2));
    await new Promise((r) => setTimeout(r, 20));
    hold = true;
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("skills_list")).toBe(3));
    await screen.findByRole("option", { name: "Old chat" });
    fireEvent.change(screen.getByLabelText(/Phiên/i), { target: { value: OLD } });
    await waitFor(() => expect(ipc.count("session_get")).toBe(1));
    release(SKILLS);
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect((ipc.last("agent_send")?.args as { req: { sessionId: string | null } }).req.sessionId).toBeNull();
  });

  it("F2: after a failed refresh the the same text refreshes again and is sent as plain text only if that fails too", async () => {
    let fail = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") {
        if (fail) throw { code: "E_IO", message: "x" };
        return SKILLS;
      }
      if (cmd === "agent_send") return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    fail = true;
    type("/help");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không tải được danh sách skill");
    expect(ipc.count("agent_send")).toBe(0);
    const before = ipc.count("skills_list");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect(ipc.count("skills_list")).toBe(before + 1);
    expect(ipc.last("agent_send")?.args).toEqual({ req: { sessionId: null, text: "/help", model: null } });
  });

  it("F1: after a failed refresh, sending the same text again refreshes and invokes the skill when it now loads", async () => {
    let fail = false;
    let installed = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") {
        if (fail) throw { code: "E_IO", message: "x" };
        return installed ? [...SKILLS, { name: "newone", description: "n", sizeBytes: 1, updatedAt: null }] : SKILLS;
      }
      if (cmd === "agent_send") return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    fail = true;
    type("/newone now");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await screen.findByRole("alert");
    fail = false;
    installed = true;
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    expect(ipc.last("agent_send")?.args).toEqual({ req: { sessionId: null, text: "/newone now", model: null, skill: "newone" } });
  });

  it("F3: a failed newer request does not discard a good older answer", async () => {
    let n = 0;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") {
        n++;
        if (n === 2) throw { code: "E_IO", message: "x" };
        return SKILLS;
      }
      return null;
    });
    render(<ChatScreen backend="api" />);
    await waitFor(() => expect(ipc.count("skills_list")).toBe(1));
    await new Promise((r) => setTimeout(r, 20));
    type("/");
    await waitFor(() => expect(ipc.count("skills_list")).toBe(2));
    await screen.findByRole("listbox");
    expect(opts()).toHaveLength(3);
  });

  it("double submit while the send-time refresh is pending sends once", async () => {
    let release: () => void = () => {};
    let slow = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") {
        if (slow) return new Promise((res) => { release = () => res(SKILLS); });
        return SKILLS;
      }
      if (cmd === "agent_send") return { runId: "r1", sessionId: "22222222-2222-2222-2222-222222222222" };
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    type("/nothere");
    await new Promise((r) => setTimeout(r, 20));
    slow = true;
    const before = ipc.count("skills_list");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("skills_list")).toBe(before + 1));
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    release();
    await waitFor(() => expect(ipc.count("agent_send")).toBe(1));
    await new Promise((r) => setTimeout(r, 30));
    expect(ipc.count("agent_send")).toBe(1);
  });

  it("F2: changing the text forgets the remembered failure", async () => {
    let fail = false;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") {
        if (fail) throw { code: "E_IO", message: "x" };
        return SKILLS;
      }
      return null;
    });
    await ready(ipc as ReturnType<typeof setup>);
    fail = true;
    type("/help");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await screen.findByRole("alert");
    type("/help me");
    type("/help");
    fireEvent.click(screen.getByRole("button", { name: "Gửi" }));
    await waitFor(() => expect(ipc.count("skills_list")).toBe(4));
    expect(ipc.count("agent_send")).toBe(0);
  });
  it("F3: an older skills_list answer arriving last does not overwrite the newer list", async () => {
    const OLD = [{ name: "oldskill", description: "old", sizeBytes: 1, updatedAt: null }];
    const releases: Array<() => void> = [];
    let n = 0;
    const ipc = installIpc((cmd) => {
      if (cmd === "sessions_list") return [];
      if (cmd === "skills_list") {
        const mine = ++n;
        // 1st call (mount) is slow and stale; later calls answer at once with the new list.
        if (mine === 1) return new Promise((res) => { releases.push(() => res(OLD)); });
        return SKILLS;
      }
      return null;
    });
    render(<ChatScreen backend="api" />);
    await waitFor(() => expect(ipc.count("skills_list")).toBe(1));
    type("/");
    await waitFor(() => expect(ipc.count("skills_list")).toBeGreaterThanOrEqual(2));
    await screen.findByRole("listbox");
    expect(opts().map((o) => o.textContent)).toContain("/deploy" + "Ship it");
    releases[0]();
    await new Promise((r) => setTimeout(r, 20));
    expect(opts().map((o) => o.textContent)).toContain("/deploy" + "Ship it");
    expect(screen.queryByText("/oldskill")).toBeNull();
  });
});
