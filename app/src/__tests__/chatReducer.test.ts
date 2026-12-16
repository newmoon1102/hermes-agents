import { describe, expect, it } from "vitest";
import { chatReducer, initialChat, streamingText, type ChatAction, type ChatState } from "../state/chat";

const run = (actions: ChatAction[], from: ChatState = initialChat) => actions.reduce(chatReducer, from);
const err = { code: "E_UNREACHABLE" as const, message: "no", detail: null };

describe("chatReducer", () => {
  it("appends_deltas_in_seq_order", () => {
    const s = run([
      { type: "userSend", text: "hi" },
      { type: "started", streamId: "s1" },
      { type: "delta", streamId: "s1", seq: 2, text: " chào" },
      { type: "delta", streamId: "s1", seq: 1, text: "Xin" },
      { type: "delta", streamId: "s1", seq: 3, text: "!" },
      { type: "delta", streamId: "s1", seq: 3, text: "!" },
    ]);
    expect(streamingText(s)).toBe("Xin chào!");
    expect(s.phase).toBe("streaming");
  });

  it("ignores_events_for_other_stream", () => {
    const s = run([
      { type: "userSend", text: "hi" },
      { type: "started", streamId: "s1" },
      { type: "delta", streamId: "other", seq: 1, text: "X" },
      { type: "done", streamId: "other", sessionId: null },
      { type: "error", streamId: "other", error: err },
    ]);
    expect(streamingText(s)).toBe("");
    expect(s.phase).toBe("connecting");
    expect(s.error).toBeNull();
  });

  it("done_sets_idle", () => {
    const s = run([
      { type: "userSend", text: "hi" },
      { type: "started", streamId: "s1" },
      { type: "delta", streamId: "s1", seq: 1, text: "ok" },
      { type: "done", streamId: "s1", sessionId: "sess" },
    ]);
    expect(s.phase).toBe("idle");
    expect(s.sessionId).toBe("sess");
    expect(s.messages.map((m) => [m.role, m.content])).toEqual([["user", "hi"], ["assistant", "ok"]]);
  });

  it("error_sets_error_with_code", () => {
    const s = run([{ type: "userSend", text: "hi" }, { type: "error", streamId: null, error: err }]);
    expect(s.phase).toBe("error");
    expect(s.error?.code).toBe("E_UNREACHABLE");
  });

  it("stop_sets_stopped", () => {
    const s = run([
      { type: "userSend", text: "hi" },
      { type: "started", streamId: "s1" },
      { type: "delta", streamId: "s1", seq: 1, text: "part" },
      { type: "stop" },
      { type: "delta", streamId: "s1", seq: 2, text: "late" },
    ]);
    expect(s.phase).toBe("stopped");
    expect(s.messages[s.messages.length - 1].content).toBe("part");
    expect(streamingText(s)).toBe("");
  });

  it("adopts_stream_id_when_event_arrives_before_started", () => {
    const s = run([
      { type: "userSend", text: "hi" },
      { type: "delta", streamId: "s9", seq: 1, text: "a" },
      { type: "started", streamId: "s9" },
    ]);
    expect(s.streamId).toBe("s9");
    expect(streamingText(s)).toBe("a");
  });

  it("retry_returns_to_connecting_after_error", () => {
    const s = run([
      { type: "userSend", text: "hi" },
      { type: "error", streamId: null, error: err },
      { type: "retry" },
    ]);
    expect(s.phase).toBe("connecting");
    expect(s.error).toBeNull();
    expect(s.messages).toHaveLength(1);
  });
});
