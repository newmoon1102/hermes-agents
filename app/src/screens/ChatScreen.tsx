import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { sessionsList, skillsList } from "../api/commands";
import { AgentsPanel } from "../components/AgentsPanel";
import { ApprovalCard } from "../components/ApprovalCard";
import { ChatWelcome, EXAMPLE_KEYS } from "../components/ChatWelcome";
import { ComposerOptions } from "../components/ComposerOptions";
import { ContextMeter } from "../components/ContextMeter";
import { MessageText } from "../components/MessageText";
import { SkillSlashMenu, slashOptionId } from "../components/SkillSlashMenu";
import { QuestionCard } from "../components/QuestionCard";
import { StatusIndicator } from "../components/StatusIndicator";
import { TodoPanel } from "../components/TodoPanel";
import { ToolCard } from "../components/ToolCard";
import { useAgent } from "../hooks/useAgent";
import { useComposerOptions } from "../hooks/useComposerOptions";
import { useLoad } from "../hooks/useLoad";
import { useStickToEnd } from "../hooks/useStickToEnd";
import { t } from "../i18n/vi";
import type { AppSettings, Backend, CommandError, SkillInfo } from "../api/types";
import { autoGrow } from "../state/autoGrow";
import { complete, filterSkills, parseInvocation, slashQuery } from "../state/slash";

/** `detail` marker of the backend (WORKSPACE_NOT_ALLOWED in commands/agent.rs); not text for the user. */
const WORKSPACE_NOT_ALLOWED = "workspace_not_allowed";

function errorText(e: CommandError, backend: Backend): string {
  if (e.code === "E_AUTH" && backend === "claudeCode") return t("chat.cliLogin");
  if (e.code === "E_CONFIG" && backend === "claudeCode") return t("chat.cliConfigError", { message: e.message });
  if (e.code === "E_CONFIG" && e.detail === WORKSPACE_NOT_ALLOWED) return t("chat.folderNotAllowed");
  if (e.code === "E_CONFIG" || e.code === "E_AUTH") return t("chat.noKey");
  return t("chat.errorBubble", { message: e.message });
}

export function ChatScreen(
  { initialSessionId = null, backend = "api", settings = null, onSettings }: {
    initialSessionId?: string | null;
    backend?: Backend;
    /** Folder and model choices appear once the settings are loaded. */
    settings?: AppSettings | null;
    /** The settings changed on the backend (a folder was added). */
    onSettings?: (s: AppSettings) => void;
  } = {},
) {
  const agent = useAgent(initialSessionId);
  const { state, running } = agent;
  const choice = useComposerOptions(settings, onSettings);
  const showOptions = settings !== null && backend === "api"; // the CLI ignores both choices
  const [draft, setDraft] = useState("");
  const [loadError, setLoadError] = useState<CommandError | null>(null);
  const sessions = useLoad(() => sessionsList(null), [state.runState === "done" ? state.sessionId : null]);
  const itemIds = new Set(state.items.map((i) => (i.kind === "tool" ? i.callId : "")));
  const orphanApprovals = Object.values(state.approvals).filter((a) => !itemIds.has(a.callId));

  /** The card the user has to act on next: the first undecided approval in display order, else the open question. */
  const pendingId = (
    state.items.map((i) => (i.kind === "tool" ? state.approvals[i.callId] : undefined)).concat(orphanApprovals)
      .find((a) => a && a.decided === null)?.callId
  ) ?? state.question?.callId ?? null;
  const { scrollRef, away, following, toEnd, settle, onScroll, keepPlace, readerOpened } = useStickToEnd(pendingId !== null);
  const hintId = useId();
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
    if (menuOpen && ev.key === "Escape") {
      ev.preventDefault();
      setDismissed(draft);
      return;
    }
    if (ev.key === "Enter" && !ev.shiftKey && ev.repeat) {
      ev.preventDefault(); // a held key acts once: it must not pick a skill and then send it
      return;
    }
    if (!listOpen) {
      if (ev.key === "Enter" && !ev.shiftKey) {
        ev.preventDefault();
        void submit();
      }
      return;
    }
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

  const lastUserId = state.items.reduce((id, i) => (i.kind === "user" ? i.id : id), 0);
  const seenUser = useRef(0);
  const seenPending = useRef<string | null>(null);

  useLayoutEffect(() => {
    const newUser = seenUser.current !== lastUserId;
    const newPending = seenPending.current !== pendingId;
    seenUser.current = lastUserId;
    seenPending.current = pendingId;
    if (newUser) {
      toEnd();
    } else if (pendingId !== null) {
      // Bring a new card into view, then hold still: content must not move under the pointer while a decision is open.
      if (newPending) {
        const cards = scrollRef.current?.querySelectorAll<HTMLElement>("[data-call-id]") ?? [];
        Array.from(cards).find((c) => c.dataset.callId === pendingId)?.scrollIntoView?.({ block: "nearest" });
      }
      settle();
    } else if (following()) {
      toEnd();
    } else {
      settle();
    }
  }, [state.items, state.approvals, state.question, state.error, pendingId, lastUserId, scrollRef, following, toEnd, settle]);

  useLayoutEffect(() => {
    // Measuring collapses the input for a moment, which can clamp the conversation's scroll position.
    const fit = () => keepPlace(() => {
      if (inputRef.current) autoGrow(inputRef.current);
    });
    fit();
    window.addEventListener("resize", fit);
    return () => window.removeEventListener("resize", fit);
  }, [draft, keepPlace]);

  /** Fills the input with an example; text the user already typed is kept above it. */
  const pickExample = (example: string) => {
    const replace = draft.trim() === "" || EXAMPLE_KEYS.some((k) => t(k) === draft);
    const next = replace ? example : `${draft}\n${example}`;
    setDismissed(null);
    setSkillsError(false);
    failedText.current = null;
    setDraft(next);
    setCursor(next.length);
    inputRef.current?.focus();
  };

  const submit = async () => {
    // Capture everything the send depends on before any await.
    const text = draft.trim();
    if (!text || running || sending.current) return;
    const sessionId = state.sessionId;
    const options = showOptions ? { model: choice.model, workspace: choice.workspace } : {};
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
    void agent.send(text, inv ? inv.name : undefined, sessionId, options);
  };

  const onSelect = async (id: string) => {
    setLoadError(null);
    toEnd(); // a freshly opened session starts at its latest message
    if (id === "") {
      agent.newChat();
      return;
    }
    setLoadError(await agent.loadSession(id));
  };

  const list = sessions.data ?? [];

  /** Tool-only stretches between two assistant texts do not repeat the visible "Agent" label. */
  const labelled = new Set<number>();
  let inTurn = false;
  for (const it of state.items) {
    if (it.kind === "user") inTurn = false;
    else if (it.kind === "assistant" && !inTurn) {
      inTurn = true;
      labelled.add(it.id);
    }
  }
  const empty = state.items.length === 0 && orphanApprovals.length === 0 && !state.question && !state.error;
  const roundLimit = state.runState === "done" && state.stopReason === "round_limit";

  return (
    <section className="chat" aria-labelledby="chat-title">
      <header className="chat-head">
        <h1 id="chat-title">{t("chat.title")}</h1>
        <div className="chat-session">
          <label className="visually-hidden" htmlFor="chat-session-select">{t("chat.sessionSelect")}</label>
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
        {state.context && <ContextMeter context={state.context} />}
      </header>

      <div className="chat-notices">
        {backend === "claudeCode" && <p className="notice" role="note" data-testid="cli-banner">{t("chat.cliBanner")}</p>}
        {sessions.status === "error" && <p className="notice notice-warn" role="status">{t("chat.sessionsFailed")}</p>}
        {loadError && <p className="notice notice-error" role="alert">{t("chat.errorBubble", { message: loadError.message })}</p>}
      </div>

      <div className="chat-body">
        <div
          ref={scrollRef}
          className="messages"
          role="log"
          aria-label={t("chat.messages")}
          aria-live="polite"
          tabIndex={0}
          onScroll={onScroll}
          onClick={(ev) => {
            if ((ev.target as Element).closest(".tool-card-head, summary")) readerOpened();
          }}
        >
          <div className={empty ? "chat-col chat-col-empty" : "chat-col"}>
            {empty && <ChatWelcome onPick={pickExample} />}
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
                    <MessageText text={it.text} />
                  </details>
                );
              }
              const user = it.kind === "user";
              return (
                <article key={it.id} className={`msg ${user ? "msg-user" : "msg-assistant"}`} aria-busy={!user && it.streaming}>
                  <p className={labelled.has(it.id) ? "msg-role" : "msg-role visually-hidden"}>
                    {user ? t("chat.role.user") : t("chat.role.assistant")}
                  </p>
                  <MessageText text={it.text} />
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
                {state.error.detail && state.error.detail !== WORKSPACE_NOT_ALLOWED && <p className="error-detail" data-testid="error-detail">{state.error.detail}</p>}
              </div>
            )}
          </div>
        </div>
        {away && (
          <button
            type="button"
            className="btn chat-latest"
            onClick={() => {
              toEnd();
              // This button goes away: hand keyboard focus to the conversation.
              scrollRef.current?.focus({ preventScroll: true });
            }}
          >
            {t("chat.latest")}
          </button>
        )}
      </div>

      <div className="chat-foot">
        <div className="strips">
          <TodoPanel items={state.todos} running={running} />
          <AgentsPanel agents={state.subAgents} running={running} />
        </div>
        {roundLimit && <p className="notice notice-warn" role="status">{t("chat.roundLimit")}</p>}
        {skillsError && <p className="notice notice-error" role="alert">{t("chat.skillsLoadFailed")}</p>}

        <form
          className="composer"
          onSubmit={(ev) => {
            ev.preventDefault();
            inputRef.current?.focus(); // the send button is about to be replaced by Stop
            void submit();
          }}
        >
          <label className="visually-hidden" htmlFor="chat-input">{t("chat.input")}</label>
          <textarea
            id="chat-input"
            ref={inputRef}
            rows={1}
            value={draft}
            placeholder={t("chat.inputPlaceholder")}
            aria-describedby={hintId}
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
          {menuOpen && <SkillSlashMenu listId={listId} items={matches} activeIndex={activeIdx} onPick={pick} />}
          <div className="composer-bar">
            <StatusIndicator runState={state.runState} />
            {running ? (
              <button
                key="stop"
                type="button"
                className="icon-btn icon-stop"
                aria-label={t("chat.stop")}
                title={t("chat.stop")}
                onClick={(ev) => {
                  if (ev.detail > 1) return; // second half of a double click on Send
                  inputRef.current?.focus();
                  void agent.stop();
                }}
              >
                <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><rect x="3.5" y="3.5" width="9" height="9" rx="1.5" fill="currentColor" /></svg>
              </button>
            ) : (
              <button
                key="send"
                type="submit"
                className="icon-btn icon-send"
                aria-label={t("chat.send")}
                title={t("chat.send")}
                disabled={draft.trim() === ""}
              >
                <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><path d="M8 13V3M3.5 7.5 8 3l4.5 4.5" /></svg>
              </button>
            )}
          </div>
        </form>
        {showOptions && (
          <ComposerOptions
            choice={choice}
            roots={settings.allowedRoots}
            defaultModel={settings.anthropicModel}
            disabled={running}
            onOpen={() => setDismissed(draft)} // the skill list would lie under the menu
            onDone={() => inputRef.current?.focus()}
          />
        )}
        <p id={hintId} className="chat-hint">{slashEnabled ? t("chat.hint") : t("chat.hintNoSkill")}</p>
      </div>
    </section>
  );
}
