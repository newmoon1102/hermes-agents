import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type DragEvent, type KeyboardEvent } from "react";
import { secretStatus, sessionsList, skillsList } from "../api/commands";
import { ChatSetup } from "../components/ChatSetup";
import { ChatWelcome, EXAMPLE_KEYS } from "../components/ChatWelcome";
import { ComposerOptions } from "../components/ComposerOptions";
import { CheckpointPanel } from "../components/CheckpointPanel";
import { ContextMeter } from "../components/ContextMeter";
import { SessionBar } from "../components/SessionBar";
import { RunStrips, RunTimeline } from "../components/RunTimeline";
import { CliQuotaLine } from "../components/CliQuotaLine";
import { LIMIT_PREFIX, resetTime } from "../state/quota";
import { SkillSlashMenu, slashOptionId } from "../components/SkillSlashMenu";
import { StatusIndicator } from "../components/StatusIndicator";
import { useAgent } from "../hooks/useAgent";
import { CliLogin } from "../components/CliLogin";
import { useComposerOptions } from "../hooks/useComposerOptions";
import { useLoad } from "../hooks/useLoad";
import { useStickToEnd } from "../hooks/useStickToEnd";
import { t } from "../i18n/vi";
import type { AppSettings, Backend, CommandError, Provider, SkillInfo } from "../api/types";
import { pendingCallId } from "../state/agent";
import { autoGrow } from "../state/autoGrow";
import { defaultModelOf, modelPresets, modelProvider } from "../state/composerOptions";
import { PendingChips } from "../components/AttachmentChips";
import { firstProblem, MAX_FILES, readPending, release, sizeText, toInputs, toShown, type AttachProblem, type PendingFile } from "../state/attachments";
import { complete, filterSkills, parseInvocation, slashQuery } from "../state/slash";
import { cacheStats, cacheText } from "../state/usage";

/** `detail` marker of the backend (WORKSPACE_NOT_ALLOWED in commands/agent.rs); not text for the user. */
const WORKSPACE_NOT_ALLOWED = "workspace_not_allowed";

function errorText(e: CommandError, backend: Backend, provider: Provider): string {
  if (e.detail?.startsWith(LIMIT_PREFIX)) return t("chat.cliLimit", { at: resetTime(Number(e.detail.slice(LIMIT_PREFIX.length))) });
  if (e.code === "E_AUTH" && backend === "claudeCode") return t("chat.cliLogin");
  if (e.code === "E_CONFIG" && backend === "claudeCode") return t("chat.cliConfigError", { message: e.message });
  if (e.code === "E_CONFIG" && e.detail === WORKSPACE_NOT_ALLOWED) return t("chat.folderNotAllowed");
  if (e.code === "E_CONFIG" || e.code === "E_AUTH") return t(provider === "fpt" ? "chat.noKeyFpt" : "chat.noKey");
  return t("chat.errorBubble", { message: e.message });
}

/** What the tab of a chat shows. */
export interface ChatInfo {
  sessionId: string | null;
  title: string;
  running: boolean;
  /** An approval or a question waits for the user. */
  waiting: boolean;
  /** Nothing in it yet: it can be reused for another chat. */
  blank: boolean;
}

export interface ChatScreenProps {
  initialSessionId?: string | null;
  backend?: Backend;
  /** Folder and model choices appear once the settings are loaded. */
  settings?: AppSettings | null;
  /** The settings changed on the backend (a folder was added). */
  onSettings?: (s: AppSettings) => void;
  /** Leads to the Settings screen (the key is entered there). */
  onOpenSettings?: () => void;
  /** Leads to the "Giao việc" screen (the last welcome card). */
  onOpenTasks?: () => void;
  /** False while another screen or chat tab is shown; the key is looked up again when this one comes back. */
  visible?: boolean;
  /** Another chat tab is the current one. */
  inactive?: boolean;
  /** No further tab can be opened. */
  full?: boolean;
  onInfo?: (info: ChatInfo) => void;
  /** With tabs: "new chat" opens one and leaves this chat (and its run) as it is. */
  onNewChat?: () => void;
  /** With tabs: true when another tab already shows the session, which it then brings up. */
  onShowElsewhere?: (sessionId: string) => boolean;
}

export function ChatScreen(
  { initialSessionId = null, backend = "api", settings = null, onSettings, onOpenSettings, onOpenTasks, visible = true, inactive = false, full = false, onInfo, onNewChat, onShowElsewhere }: ChatScreenProps = {},
) {
  const agent = useAgent(initialSessionId);
  const { state, running } = agent;
  const choice = useComposerOptions(settings, onSettings);
  const showOptions = settings !== null; // the CLI runs in the chosen folder and takes the chosen model too
  const [keyPresent, setKeyPresent] = useState<boolean | null>(null);
  const keyProvider = modelProvider(settings);
  useEffect(() => {
    if (!visible || backend !== "api") return;
    let live = true;
    secretStatus().then(
      (st) => live && setKeyPresent((keyProvider === "fpt" ? st?.fptKey : st?.anthropicKey)?.present ?? null),
      () => live && setKeyPresent(null), // unknown: show no hint rather than a wrong one
    );
    return () => { live = false; };
  }, [visible, backend, keyProvider]);
  const needKey = backend === "api" && keyPresent === false;
  const needFolder = settings !== null && settings.allowedRoots.length === 0;
  const [draft, setDraft] = useState("");
  const [loadError, setLoadError] = useState<CommandError | null>(null);
  const [listVersion, setListVersion] = useState(0); // a chat was renamed or removed
  const sessions = useLoad(() => sessionsList(null), [state.runState === "done" ? state.sessionId : null, listVersion]);

  /** The card the user has to act on next: the first undecided approval in display order, else the open question. */
  const pendingId = pendingCallId(state);
  const { scrollRef, away, following, toEnd, settle, onScroll, keepPlace, readerOpened } = useStickToEnd(pendingId !== null);
  const hintId = useId();
  const uid = useId();
  // One chat at a time owns the plain ids.
  const titleId = inactive ? `${uid}-title` : "chat-title";
  const inputId = inactive ? `${uid}-input` : "chat-input";
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const listId = useId();
  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [cursor, setCursor] = useState(0);
  const [active, setActive] = useState(0);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const [skillsError, setSkillsError] = useState(false);
  const [files, setFiles] = useState<PendingFile[]>([]);
  const filesRef = useRef<PendingFile[]>([]);
  filesRef.current = files;
  const [attachError, setAttachError] = useState<AttachProblem | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const [dropping, setDropping] = useState(false);
  const dragDepth = useRef(0);
  const mounted = useRef(true);
  const sending = useRef(false);
  const skillsReq = useRef(0);
  const skillsApplied = useRef(0);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  /** Slash-looking text whose send-time skill refresh failed; sending the same text again goes out as plain text. */
  const failedText = useRef<string | null>(null);
  /** What the last send carried, to send it again after signing in. */
  const lastSent = useRef<{ text: string; skill: string | undefined; options: Parameters<ReturnType<typeof useAgent>["send"]>[3] } | null>(null);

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
    void refreshSkills();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const query = dismissed !== draft ? slashQuery(draft, cursor) : null;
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

  const clearFiles = () => {
    filesRef.current.forEach(release);
    setFiles([]);
    setAttachError(null);
  };
  useEffect(() => () => filesRef.current.forEach(release), []);

  const addFiles = async (list: File[]) => {
    if (list.length === 0 || running) return;
    const problem = firstProblem(filesRef.current, list, modelProvider(settings));
    if (problem) {
      setAttachError(problem);
      return;
    }
    const read = await readPending(list);
    if (!mounted.current) {
      if (Array.isArray(read)) read.forEach(release);
      return;
    }
    if (!Array.isArray(read)) {
      setAttachError(read);
      return;
    }
    setAttachError(null);
    setFiles((cur) => [...cur, ...read]);
  };
  const removeFile = (id: number) => {
    setFiles((cur) => {
      cur.filter((f) => f.id === id).forEach(release);
      return cur.filter((f) => f.id !== id);
    });
    setAttachError(null);
    inputRef.current?.focus();
  };

  const submit = async () => {
    // Capture everything the send depends on before any await.
    const typed = draft.trim();
    const sentFiles = filesRef.current;
    const text = typed || (sentFiles.length > 0 ? t("attach.only") : "");
    if (!text || running || sending.current) return;
    const sessionId = state.sessionId;
    const options = {
      ...(showOptions ? { model: choice.model, workspace: choice.workspace, effort: backend === "claudeCode" ? choice.effort : null } : {}),
      ...(sentFiles.length > 0 ? { attachments: toInputs(sentFiles), shown: toShown(sentFiles) } : {}),
    };
    let known = skills;
    const looksSlash = typed ? /^\/([A-Za-z0-9_-]+)(\s|$)/.exec(text) : null;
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
    if (draftRef.current.trim() === typed) {
      setDraft("");
      setCursor(0);
    }
    if (sentFiles.length > 0) {
      setFiles([]);
      setAttachError(null);
    }
    const inv = !plainRetry ? parseInvocation(text, known) : null;
    lastSent.current = { text, skill: inv ? inv.name : undefined, options };
    void agent.send(text, inv ? inv.name : undefined, sessionId, options);
  };

  const onSelect = async (id: string) => {
    if (id !== "" && onShowElsewhere?.(id)) return;
    setLoadError(null);
    clearFiles();
    toEnd(); // a freshly opened session starts at its latest message
    if (id === "") {
      agent.newChat();
      return;
    }
    setLoadError(await agent.loadSession(id));
  };

  const list = sessions.data ?? [];

  const firstUser = state.items.find((i) => i.kind === "user");
  const title = list.find((x) => x.id === state.sessionId)?.title || (firstUser?.kind === "user" ? firstUser.text.slice(0, 60) : "");
  const waiting = pendingId !== null;
  const blank = state.sessionId === null && state.items.length === 0 && !running && draft === "" && files.length === 0;
  useEffect(() => {
    onInfo?.({ sessionId: state.sessionId, title, running, waiting, blank });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state.sessionId, title, running, waiting, blank]);

  // A hidden chat cannot be measured or scrolled: catch up when it is shown again.
  const wasVisible = useRef(visible);
  useLayoutEffect(() => {
    if (visible && !wasVisible.current) {
      if (inputRef.current) autoGrow(inputRef.current);
      if (following()) toEnd();
      if (onInfo) sessions.reload(); // another tab may have added or renamed a chat
    }
    wasVisible.current = visible;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [visible]);

  const cache = cacheStats(state.usage);
  const roundLimit = state.runState === "done" && state.stopReason === "round_limit";

  return (
    <section
      className={dropping ? "chat chat-dropping" : "chat"}
      aria-labelledby={titleId}
      onDragEnter={(e: DragEvent<HTMLElement>) => { if (hasFiles(e)) { e.preventDefault(); dragDepth.current++; setDropping(!running); } }}
      onDragOver={(e: DragEvent<HTMLElement>) => { if (hasFiles(e)) e.preventDefault(); }} // without this the browser refuses the drop
      onDragLeave={(e: DragEvent<HTMLElement>) => { if (hasFiles(e) && --dragDepth.current <= 0) { dragDepth.current = 0; setDropping(false); } }}
      onDrop={(e: DragEvent<HTMLElement>) => {
        if (!hasFiles(e)) return;
        e.preventDefault();
        dragDepth.current = 0;
        setDropping(false);
        void addFiles(Array.from(e.dataTransfer.files));
      }}
    >
      {dropping && <div className="drop-hint" aria-hidden="true">{t("attach.drop")}</div>}
      <header className="chat-head">
        <h1 id={titleId}>{t("chat.title")}</h1>
        <SessionBar
          sessions={list}
          currentId={state.sessionId && list.some((x) => x.id === state.sessionId) ? state.sessionId : null}
          disabled={running}
          onSelect={(id) => void onSelect(id)}
          onChanged={() => setListVersion((v) => v + 1)}
          onGone={() => void onSelect("")}
        />
        {running && (
          <span className="chat-badge" data-testid="working-badge" data-state={state.runState}>
            <span className={state.runState === "connecting" || state.runState === "streaming" ? "status-mark status-spinner" : "status-mark status-dot"} aria-hidden="true" />
            {t("chat.working")}
          </span>
        )}
        {state.context && <ContextMeter context={state.context} />}
        <CheckpointPanel sessionId={state.sessionId} disabled={running} refreshKey={running} />
        <button type="button" className="btn chat-new" disabled={onNewChat ? full : running} title={full ? t("chat.tab.full") : undefined} onClick={() => (onNewChat ? onNewChat() : void onSelect(""))}>{t("chat.newChatButton")}</button>
      </header>

      <div className="chat-notices">
        {backend === "claudeCode" && <p className="notice" role="note" data-testid="cli-banner">{t("chat.cliBanner")}</p>}
        {backend === "claudeCode" && <CliQuotaLine refreshKey={running} />}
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
            if ((ev.target as Element).closest(".tool-card-head, .step-head, summary")) readerOpened();
          }}
        >
          <RunTimeline
            run={state}
            onApprove={(callId, d) => void agent.approve(callId, d)}
            onAnswer={agent.answer}
            emptyContent={
              <ChatWelcome
                onPick={pickExample}
                onOpenTasks={onOpenTasks}
                setup={
                  <ChatSetup
                    needKey={needKey}
                    needFolder={needFolder}
                    onOpenSettings={() => onOpenSettings?.()}
                    onPickFolder={async () => {
                      const r = await choice.addFolder();
                      return typeof r === "string" ? null : r;
                    }}
                  />
                }
              />
            }
            endContent={cache && <p className="muted" data-testid="cache-line">{cacheText(cache)}</p>}
            describeError={(e) => ({
              text: errorText(e, backend, modelProvider(settings)),
              detail: e.detail && e.detail !== WORKSPACE_NOT_ALLOWED ? e.detail : null,
              extra: e.code === "E_AUTH" && backend === "claudeCode"
                ? <CliLogin onResend={lastSent.current ? () => { const l = lastSent.current!; void agent.send(l.text, l.skill, state.sessionId, l.options); } : undefined} />
                : null,
            })}
          />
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
        <RunStrips run={state} running={running} />
        {roundLimit && <p className="notice notice-warn" role="status">{t("chat.roundLimit")}</p>}
        {skillsError && <p className="notice notice-error" role="alert">{t("chat.skillsLoadFailed")}</p>}
        {attachError && <p className="notice notice-error" role="alert">{attachErrorText(attachError)}</p>}

        <div className="composer">
        <form
          className="composer-form"
          onSubmit={(ev) => {
            ev.preventDefault();
            inputRef.current?.focus(); // the send button is about to be replaced by Stop
            void submit();
          }}
        >
          <PendingChips files={files} onRemove={removeFile} disabled={running} />
          <button
            type="button"
            className="attach-btn"
            aria-label={t("attach.button")}
            title={`${t("attach.button")} · ${t("attach.tip")}`}
            disabled={running || files.length >= MAX_FILES}
            onClick={() => fileInput.current?.click()}
          >
            <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round"><path d="M8 3v10M3 8h10" /></svg>
          </button>
          <input
            ref={fileInput}
            type="file"
            multiple
            hidden
            tabIndex={-1}
            data-testid="attach-input"
            onChange={(e) => {
              const picked = Array.from(e.target.files ?? []);
              e.target.value = ""; // the same file can be picked again after it was removed
              void addFiles(picked);
              inputRef.current?.focus();
            }}
          />
          <label className="visually-hidden" htmlFor={inputId}>{t("chat.input")}</label>
          <textarea
            id={inputId}
            ref={inputRef}
            rows={1}
            value={draft}
            placeholder={t("chat.inputPlaceholder")}
            aria-describedby={hintId}
            aria-autocomplete="list"
            aria-controls={listOpen ? listId : undefined}
            aria-activedescendant={listOpen ? slashOptionId(listId, activeIdx) : undefined}
            onChange={(e) => {
              if (draft === "" && e.target.value.startsWith("/")) void refreshSkills();
              setDismissed(null);
              setSkillsError(false);
              if (failedText.current !== null && failedText.current !== e.target.value.trim()) failedText.current = null;
              setDraft(e.target.value);
              setCursor(e.target.selectionStart ?? e.target.value.length);
              setActive(0);
            }}
            onSelect={(e) => setCursor(e.currentTarget.selectionStart ?? 0)}
            onKeyDown={onKeyDown}
            onPaste={(e) => {
              const pasted = Array.from(e.clipboardData?.files ?? []);
              if (pasted.length === 0) return; // plain text pastes as usual
              e.preventDefault();
              void addFiles(pasted);
            }}
          />
          {menuOpen && <SkillSlashMenu listId={listId} items={matches} activeIndex={activeIdx} onPick={pick} />}
          <div className="composer-bar">
            <StatusIndicator runState={state.runState} />
            {running ? (
              <button
                key="stop"
                type="button"
                className="stop-btn"
                aria-label={t("chat.stop")}
                title={t("chat.stop")}
                onClick={(ev) => {
                  if (ev.detail > 1) return; // second half of a double click on Send
                  inputRef.current?.focus();
                  void agent.stop();
                }}
              >
                <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><rect x="3" y="3" width="10" height="10" rx="1.5" fill="currentColor" /></svg>
                <span>{t("chat.stop")}</span>
              </button>
            ) : (
              <button
                key="send"
                type="submit"
                className="icon-btn icon-send"
                aria-label={t("chat.send")}
                title={t("chat.send")}
                disabled={draft.trim() === "" && files.length === 0}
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
            provider={modelProvider(settings)}
            models={modelPresets(settings)}
            defaultModel={defaultModelOf(settings)}
            cli={backend === "claudeCode"}
            disabled={running}
            onOpen={() => setDismissed(draft)} // the skill list would lie under the menu
            onDone={() => inputRef.current?.focus()}
          />
        )}
        </div>
        <p id={hintId} className="chat-hint">{t("chat.hint")}</p>
      </div>
    </section>
  );
}

/** A drag that carries files (not selected text or a link). */
const hasFiles = (e: DragEvent<HTMLElement>) => Array.from(e.dataTransfer?.types ?? []).includes("Files");

function attachErrorText(p: AttachProblem): string {
  switch (p.code) {
    case "tooMany": return t("attach.tooMany");
    case "tooBig": return t("attach.tooBig", { name: p.name, limit: sizeText(p.limit) });
    case "total": return t("attach.total");
    case "noMedia": return t("attach.noMedia", { name: p.name });
    case "unreadable": return t("attach.unreadable", { name: p.name });
  }
}
