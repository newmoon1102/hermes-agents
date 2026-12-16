import { useCallback, useEffect, useId, useReducer, useRef, useState } from "react";
import { chatSend, chatStop, sessionMessages, sessionsList } from "../api/commands";
import { onChatDelta, onChatDone, onChatError, onChatTool, onRunStatus } from "../api/events";
import type { ChatRole } from "../api/types";
import { OfflineNotice } from "../components/OfflineNotice";
import { ErrorPanel } from "../components/ErrorPanel";
import { PlainText } from "../components/PlainText";
import { t, toCommandError } from "../i18n/vi";
import { useLoad } from "../hooks/useLoad";
import { chatReducer, initialChat, isBusy, streamingText, toRequestMessages } from "../state/chat";
import type { ConnStatus } from "../state/connection";

interface Props {
  status: ConnStatus;
  /** "anthropic": chat goes to api.anthropic.com; Hermes sessions do not apply. */
  provider?: "hermes" | "anthropic";
  sendFullHistory?: boolean;
  initialSessionId?: string | null;
}

const ROLES: ChatRole[] = ["system", "user", "assistant", "tool"];

export function ChatScreen({ status, provider = "hermes", sendFullHistory = true, initialSessionId = null }: Props) {
  const claude = provider === "anthropic";
  const [state, dispatch] = useReducer(chatReducer, { ...initialChat, sessionId: initialSessionId });
  const [input, setInput] = useState("");
  const inputId = useId();
  const sessionId = useId();
  const listRef = useRef<HTMLDivElement>(null);
  /** Each chat_send gets a number; the attempt in flight is `attempt.current`. */
  const attempt = useRef(0);
  /** Attempts whose Stop was pressed before chat_send returned a stream id. */
  const stoppedAttempts = useRef(new Set<number>());
  const offline = status === "offline";
  const busy = isBusy(state);
  const sessions = useLoad(
    () => (claude ? Promise.resolve({ items: [], dataSource: "apiServer", warnings: [] } as unknown as Awaited<ReturnType<typeof sessionsList>>) : sessionsList(null)),
    [claude],
  );
  const streaming = streamingText(state);

  // Subscribe to stream events once.
  useEffect(() => {
    const unlisten: Promise<() => void>[] = [
      onChatDelta((e) => dispatch({ type: "delta", streamId: e.streamId, seq: e.seq, text: e.text })),
      onChatTool((e) =>
        dispatch({
          type: "tool",
          streamId: e.streamId,
          text: typeof e.raw === "string" ? e.raw : JSON.stringify(e.raw),
        }),
      ),
      onChatDone((e) => dispatch({ type: "done", streamId: e.streamId, sessionId: e.sessionId })),
      onChatError((e) => dispatch({ type: "error", streamId: e.streamId, error: e.error })),
      onRunStatus((e) => dispatch({ type: "runStatus", streamId: e.streamId, state: e.state })),
    ];
    return () => {
      unlisten.forEach((p) => void p.then((fn) => fn()).catch(() => undefined));
    };
  }, []);

  useEffect(() => {
    listRef.current?.scrollTo?.({ top: listRef.current.scrollHeight });
  }, [state.messages.length, streaming]);

  const pickSession = useCallback(async (id: string | null) => {
    dispatch({ type: "setSession", sessionId: id });
    if (!id) return;
    try {
      const res = await sessionMessages(id);
      dispatch({
        type: "loadHistory",
        messages: res.items.map((m) => ({
          role: (ROLES as string[]).includes(m.role) ? (m.role as ChatRole) : "assistant",
          content: m.content,
        })),
      });
    } catch (e) {
      dispatch({ type: "error", streamId: null, error: toCommandError(e) });
    }
  }, []);

  useEffect(() => {
    if (initialSessionId) void pickSession(initialSessionId);
  }, [initialSessionId, pickSession]);

  const start = async (history: { role: ChatRole; content: string }[]) => {
    const mine = ++attempt.current;
    try {
      const { streamId } = await chatSend({
        messages: toRequestMessages(history.map((m, i) => ({ id: String(i), ...m })), sendFullHistory),
        sessionId: state.sessionId,
        model: null,
      });
      if (stoppedAttempts.current.delete(mine)) {
        try {
          await chatStop(streamId);
        } catch {
          /* already stopped locally */
        }
        return;
      }
      dispatch({ type: "started", streamId });
    } catch (e) {
      // A stopped or superseded attempt must not fail the newer one.
      if (stoppedAttempts.current.delete(mine) || attempt.current !== mine) return;
      dispatch({ type: "error", streamId: null, error: toCommandError(e) });
    }
  };

  const onSend = () => {
    const text = input.trim();
    if (!text || busy || offline) return;
    setInput("");
    dispatch({ type: "userSend", text });
    void start([...state.messages, { role: "user", content: text }]);
  };

  const onRetry = () => {
    dispatch({ type: "retry" });
    void start(state.messages);
  };

  const onStop = async () => {
    const id = state.streamId;
    dispatch({ type: "stop" });
    if (!id) {
      // chat_send for the current attempt has not returned yet: stop that stream when it does.
      stoppedAttempts.current.add(attempt.current);
      return;
    }
    {
      try {
        await chatStop(id);
      } catch {
        /* the stream is already marked stopped locally */
      }
    }
  };

  const items = sessions.data?.items ?? [];
  const showEmpty = state.messages.length === 0 && !busy && !state.error;

  return (
    <section className="screen chat" aria-labelledby="chat-title">
      <header className="screen-head">
        <h1 id="chat-title">{t("chat.title")}</h1>
        {claude && <p className="muted">{t("chat.viaClaude")}</p>}
        {!claude && <div className="field-inline">
          <label htmlFor={sessionId}>{t("chat.session")}</label>
          <select
            id={sessionId}
            value={state.sessionId ?? ""}
            disabled={busy}
            onChange={(e) => void pickSession(e.target.value || null)}
          >
            <option value="">{t("chat.newSession")}</option>
            {items.map((s) => (
              <option key={s.id} value={s.id}>
                {s.title ?? s.id}
              </option>
            ))}
            {state.sessionId && !items.some((s) => s.id === state.sessionId) && (
              <option value={state.sessionId}>{state.sessionId}</option>
            )}
          </select>
        </div>}
      </header>
      {sessions.status === "error" && <p className="muted">{t("chat.sessionsFailed")}</p>}
      {offline && <OfflineNotice />}

      <div className="messages" ref={listRef} role="log" aria-live="polite" aria-label={t("chat.messages")}>
        {showEmpty && <p className="empty-hint">{t("chat.empty")}</p>}
        {state.messages.map((m) => (
          <article key={m.id} className={`msg msg-${m.role}`}>
            <h2 className="msg-role">{t(`chat.role.${m.role}`)}</h2>
            <PlainText text={m.content} />
          </article>
        ))}
        {state.phase === "connecting" && (
          <p className="muted" role="status">{t("chat.connecting")}</p>
        )}
        {state.phase === "streaming" && (
          <article className="msg msg-assistant" aria-busy="true">
            <h2 className="msg-role">{t("chat.role.assistant")}</h2>
            <PlainText text={streaming} />
          </article>
        )}
        {state.tools.length > 0 && busy && (
          <ul className="chips" aria-label={t("chat.role.tool")}>
            {state.tools.map((x, i) => (
              <li key={i} className="chip">{t("chat.toolProgress", { text: x })}</li>
            ))}
          </ul>
        )}
        {state.phase === "stopped" && <p className="muted" role="status">{t("chat.stopped")}</p>}
        {state.phase === "error" && state.error && (
          <div className="bubble-error">
            <ErrorPanel error={state.error} />
            <button type="button" className="btn" onClick={onRetry}>{t("chat.retry")}</button>
          </div>
        )}
      </div>

      <form
        className="composer"
        onSubmit={(e) => {
          e.preventDefault();
          onSend();
        }}
      >
        <label htmlFor={inputId} className="visually-hidden">{t("chat.input")}</label>
        <textarea
          id={inputId}
          value={input}
          rows={3}
          placeholder={t("chat.inputPlaceholder")}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              onSend();
            }
          }}
        />
        <div className="composer-actions">
          {offline && <span className="muted">{t("chat.offlineSend")}</span>}
          {busy && (
            <button type="button" className="btn btn-danger" onClick={() => void onStop()}>
              {t("chat.stop")}
            </button>
          )}
          <button type="submit" className="btn btn-primary" disabled={busy || offline || input.trim() === ""}>
            {t("chat.send")}
          </button>
        </div>
      </form>
    </section>
  );
}
