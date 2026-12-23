import { t, type ViKey } from "../i18n/vi";
import type { AgentState } from "../state/agent";

type RunState = AgentState["runState"];

const LABELS: Record<RunState, ViKey | null> = {
  idle: null,
  connecting: "chat.connecting",
  streaming: "chat.streaming",
  awaitingApproval: "chat.awaitingApproval",
  awaitingInput: "chat.awaitingInput",
  stopped: "chat.stopped",
  done: "chat.done",
  error: "chat.runFailed",
};

/** Compact run status next to the send button. Always mounted so screen readers announce changes; the text carries the meaning. */
export function StatusIndicator({ runState }: { runState: RunState }) {
  const key = LABELS[runState];
  const busy = runState === "connecting" || runState === "streaming";
  return (
    <p className="chat-status" role="status" data-testid="chat-status" data-state={runState}>
      {key && (
        <>
          <span className={busy ? "status-mark status-spinner" : "status-mark status-dot"} aria-hidden="true" />
          <span className="status-text">{t(key)}</span>
        </>
      )}
    </p>
  );
}
