import { useEffect, useRef, useState, type FormEvent } from "react";
import { sessionsList } from "../api/commands";
import { ApprovalCard } from "../components/ApprovalCard";
import { ContextMeter } from "../components/ContextMeter";
import { PlainText } from "../components/PlainText";
import { QuestionCard } from "../components/QuestionCard";
import { TodoPanel } from "../components/TodoPanel";
import { ToolCard } from "../components/ToolCard";
import { useAgent } from "../hooks/useAgent";
import { useLoad } from "../hooks/useLoad";
import { t } from "../i18n/vi";
import type { Backend, CommandError } from "../api/types";

function errorText(e: CommandError, backend: Backend): string {
  if (e.code === "E_AUTH" && backend === "claudeCode") return t("chat.cliLogin");
  if (e.code === "E_CONFIG" && backend === "claudeCode") return t("chat.cliConfigError", { message: e.message });
  if (e.code === "E_CONFIG" || e.code === "E_AUTH") return t("chat.noKey");
  return t("chat.errorBubble", { message: e.message });
}

export function ChatScreen(
  { initialSessionId = null, backend = "api" }: { initialSessionId?: string | null; backend?: Backend } = {},
) {
  const agent = useAgent(initialSessionId);
  const { state, running } = agent;
  const [draft, setDraft] = useState("");
  const [loadError, setLoadError] = useState<CommandError | null>(null);
  const sessions = useLoad(() => sessionsList(null), [state.runState === "done" ? state.sessionId : null]);
  const endRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    endRef.current?.scrollIntoView?.({ block: "end" });
  }, [state.items, state.approvals, state.question]);

  const submit = (ev: FormEvent) => {
    ev.preventDefault();
    const text = draft.trim();
    if (!text || running) return;
    setDraft("");
    void agent.send(text);
  };

  const onSelect = async (id: string) => {
    setLoadError(null);
    if (id === "") {
      agent.newChat();
      return;
    }
    setLoadError(await agent.loadSession(id));
  };

  const statusLabel =
    state.runState === "connecting" ? t("chat.connecting")
    : state.runState === "streaming" ? t("chat.streaming")
    : state.runState === "awaitingApproval" ? t("chat.awaitingApproval")
    : state.runState === "awaitingInput" ? t("chat.awaitingInput")
    : state.runState === "stopped" ? t("chat.stopped")
    : state.runState === "done" ? t("chat.done")
    : "";

  const itemIds = new Set(state.items.filter((i) => i.kind === "tool").map((i) => (i.kind === "tool" ? i.callId : "")));
  const orphanApprovals = Object.values(state.approvals).filter((a) => !itemIds.has(a.callId));
  const list = sessions.data ?? [];

  return (
    <section className="screen chat" aria-labelledby="chat-title">
      <header className="screen-head">
        <h1 id="chat-title">{t("chat.title")}</h1>
        <div className="chat-session">
          <label htmlFor="chat-session-select">{t("chat.sessionSelect")}</label>{" "}
          <select
            id="chat-session-select"
            value={state.sessionId && list.some((s) => s.id === state.sessionId) ? state.sessionId : ""}
            disabled={running}
            onChange={(e) => void onSelect(e.target.value)}
          >
            <option value="">{t("chat.newChat")}</option>
            {list.map((s) => (
              <option key={s.id} value={s.id}>{s.title || t("sessions.untitled")}</option>
            ))}
          </select>
        </div>
      </header>

      {backend === "claudeCode" && <p className="notice" role="note" data-testid="cli-banner">{t("chat.cliBanner")}</p>}
      {sessions.status === "error" && <p role="status">{t("chat.sessionsFailed")}</p>}
      {loadError && <p role="alert">{t("chat.errorBubble", { message: loadError.message })}</p>}

      {state.context && <ContextMeter context={state.context} />}
      <TodoPanel items={state.todos} />

      <div className="messages" role="log" aria-label={t("chat.messages")} aria-live="polite">
        {state.items.length === 0 && <p className="empty-hint">{t("chat.empty")}</p>}
        {state.items.map((it) => {
          if (it.kind === "tool") {
            const ap = state.approvals[it.callId];
            return (
              <div key={it.id} className="tool-entry">
                <ul className="tool-list" aria-label={t("tool.timeline")}>
                  <ToolCard tool={it} />
                </ul>
                {ap && <ApprovalCard approval={ap} onDecide={(d) => void agent.approve(ap.callId, d)} />}
              </div>
            );
          }
          if (it.kind === "summary") {
            return (
              <details key={it.id} className="msg msg-summary" data-testid="summary-note">
                <summary>{t("chat.summary")}</summary>
                <PlainText text={it.text} />
              </details>
            );
          }
          const user = it.kind === "user";
          return (
            <article key={it.id} className={`msg ${user ? "msg-user" : "msg-assistant"}`} aria-busy={!user && it.streaming}>
              <p className="msg-role">{user ? t("chat.role.user") : t("chat.role.assistant")}</p>
              <PlainText text={it.text} />
            </article>
          );
        })}
        {orphanApprovals.map((ap) => (
          <ApprovalCard key={ap.callId} approval={ap} onDecide={(d) => void agent.approve(ap.callId, d)} />
        ))}
        {state.question && (
          <QuestionCard
            key={state.question.callId}
            question={state.question}
            onAnswer={(a) => agent.answer(state.question!.callId, a)}
          />
        )}
        {state.error && (
          <div className="msg bubble-error" role="alert">
            <p>{errorText(state.error, backend)}</p>
          </div>
        )}
        <div ref={endRef} />
      </div>

      {statusLabel && <p className="chat-status" role="status">{statusLabel}</p>}
      {state.runState === "done" && state.stopReason === "round_limit" && <p role="status">{t("chat.roundLimit")}</p>}

      <form className="composer" onSubmit={submit}>
        <label htmlFor="chat-input">{t("chat.input")}</label>
        <textarea
          id="chat-input"
          rows={3}
          value={draft}
          placeholder={t("chat.inputPlaceholder")}
          onChange={(e) => setDraft(e.target.value)}
        />
        <div className="composer-actions">
          {running && (
            <button type="button" className="btn btn-danger" onClick={() => void agent.stop()}>
              {t("chat.stop")}
            </button>
          )}
          <button type="submit" className="btn btn-primary" disabled={running || draft.trim() === ""}>
            {t("chat.send")}
          </button>
        </div>
      </form>
    </section>
  );
}
