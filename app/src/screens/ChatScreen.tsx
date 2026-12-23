import { useEffect, useId, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { sessionsList, skillsList } from "../api/commands";
import { AgentsPanel } from "../components/AgentsPanel";
import { ApprovalCard } from "../components/ApprovalCard";
import { ContextMeter } from "../components/ContextMeter";
import { PlainText } from "../components/PlainText";
import { SkillSlashMenu, slashOptionId } from "../components/SkillSlashMenu";
import { QuestionCard } from "../components/QuestionCard";
import { TodoPanel } from "../components/TodoPanel";
import { ToolCard } from "../components/ToolCard";
import { useAgent } from "../hooks/useAgent";
import { useLoad } from "../hooks/useLoad";
import { t } from "../i18n/vi";
import type { Backend, CommandError, SkillInfo } from "../api/types";
import { complete, filterSkills, parseInvocation, slashQuery } from "../state/slash";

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
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const listId = useId();
  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [cursor, setCursor] = useState(0);
  const [active, setActive] = useState(0);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const [skillsError, setSkillsError] = useState(false);
  const slashEnabled = backend !== "claudeCode";
  const mounted = useRef(true);
  const sending = useRef(false);
  const skillsReq = useRef(0);
  const skillsApplied = useRef(0);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  /** Slash-looking text whose send-time skill refresh failed; sending the same text again goes out as plain text. */
  const failedText = useRef<string | null>(null);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  /** Reloads the skill list; resolves to the fresh list, or null when loading failed. */
  const refreshSkills = async (): Promise<SkillInfo[] | null> => {
    const myReq = ++skillsReq.current;
    try {
      const list = await skillsList();
      if (!Array.isArray(list)) return null;
      // A response older than the last applied one is dropped, so a late answer never overwrites a newer list.
      if (mounted.current && myReq > skillsApplied.current) {
        skillsApplied.current = myReq;
        setSkills(list);
      }
      return list;
    } catch {
      return null;
    }
  };

  useEffect(() => {
    if (slashEnabled) void refreshSkills();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [slashEnabled]);

  const query = slashEnabled && dismissed !== draft ? slashQuery(draft, cursor) : null;
  const matches = useMemo(() => (query === null ? [] : filterSkills(skills, query)), [skills, query]);
  const menuOpen = query !== null;
  const listOpen = menuOpen && matches.length > 0;
  const activeIdx = Math.min(active, Math.max(matches.length - 1, 0));

  const pick = (name: string) => {
    const next = complete(draft, name);
    const pos = name.length + 2;
    setDismissed(null);
    setDraft(next);
    setCursor(pos);
    setActive(0);
    requestAnimationFrame?.(() => {
      const el = inputRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(pos, pos);
      }
    });
  };

  const onKeyDown = (ev: KeyboardEvent<HTMLTextAreaElement>) => {
    if (ev.nativeEvent.isComposing || ev.keyCode === 229) return;
    if (!menuOpen) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      setDismissed(draft);
      return;
    }
    if (!listOpen) return;
    if (ev.key === "ArrowDown") {
      ev.preventDefault();
      setActive((activeIdx + 1) % matches.length);
    } else if (ev.key === "ArrowUp") {
      ev.preventDefault();
      setActive((activeIdx - 1 + matches.length) % matches.length);
    } else if ((ev.key === "Enter" && !ev.shiftKey) ||
      (ev.key === "Tab" && !ev.shiftKey && !ev.ctrlKey && !ev.altKey && !ev.metaKey)
    ) {
      ev.preventDefault();
      pick(matches[activeIdx].name);
    }
  };

  useEffect(() => {
    endRef.current?.scrollIntoView?.({ block: "end" });
  }, [state.items, state.approvals, state.question]);

  const submit = async (ev: FormEvent) => {
    ev.preventDefault();
    // Capture everything the send depends on before any await.
    const text = draft.trim();
    if (!text || running || sending.current) return;
    const sessionId = state.sessionId;
    let known = skills;
    const looksSlash = slashEnabled ? /^\/([A-Za-z0-9_-]+)(\s|$)/.exec(text) : null;
    const retry = looksSlash !== null && failedText.current === text;
    let plainRetry = false;
    if (looksSlash && (retry || !skills.some((s) => s.name === looksSlash[1]))) {
      sending.current = true;
      const fresh = await refreshSkills();
      sending.current = false;
      if (!mounted.current) return;
      if (!fresh) {
        if (!retry) {
          failedText.current = text;
          setSkillsError(true);
          return;
        }
        plainRetry = true; // second failure for the same text: send it as a normal message
      } else {
        known = fresh;
      }
    }
    failedText.current = null;
    setSkillsError(false);
    if (draftRef.current.trim() === text) {
      setDraft("");
      setCursor(0);
    }
    const inv = slashEnabled && !plainRetry ? parseInvocation(text, known) : null;
    void agent.send(text, inv ? inv.name : undefined, sessionId);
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
      <AgentsPanel agents={state.subAgents} />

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
            {state.error.detail && <p className="muted" data-testid="error-detail">{state.error.detail}</p>}
          </div>
        )}
        <div ref={endRef} />
      </div>

      {statusLabel && <p className="chat-status" role="status">{statusLabel}</p>}
      {state.runState === "done" && state.stopReason === "round_limit" && <p role="status">{t("chat.roundLimit")}</p>}

      <form className="composer" onSubmit={(ev) => void submit(ev)}>
        <label htmlFor="chat-input">{t("chat.input")}</label>
        <textarea
          id="chat-input"
          ref={inputRef}
          rows={3}
          value={draft}
          placeholder={t("chat.inputPlaceholder")}
          {...(slashEnabled
            ? {
              "aria-autocomplete": "list" as const,
              "aria-controls": listOpen ? listId : undefined,
              "aria-activedescendant": listOpen ? slashOptionId(listId, activeIdx) : undefined,
            }
            : {})}
          onChange={(e) => {
            if (slashEnabled && draft === "" && e.target.value.startsWith("/")) void refreshSkills();
            setDismissed(null);
            setSkillsError(false);
            if (failedText.current !== null && failedText.current !== e.target.value.trim()) failedText.current = null;
            setDraft(e.target.value);
            setCursor(e.target.selectionStart ?? e.target.value.length);
            setActive(0);
          }}
          onSelect={(e) => setCursor(e.currentTarget.selectionStart ?? 0)}
          onKeyDown={onKeyDown}
        />
        {skillsError && <p role="alert">{t("chat.skillsLoadFailed")}</p>}
        {menuOpen && <SkillSlashMenu listId={listId} items={matches} activeIndex={activeIdx} onPick={pick} />}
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
