/** Several chats side by side, one tab each. Every tab stays mounted, so its run goes on while another is shown. */
import { useCallback, useEffect, useRef, useState } from "react";
import { t } from "../i18n/vi";
import { ChatScreen, type ChatInfo, type ChatScreenProps } from "./ChatScreen";

export const MAX_CHAT_TABS = 8;

/** A chat asked for from another screen; `seq` tells two requests for the same session apart. */
export interface OpenChat { id: string; seq: number }

interface Tab { key: number; sessionId: string | null }

type Props = Omit<ChatScreenProps, "initialSessionId" | "onInfo" | "onNewChat" | "onShowElsewhere" | "inactive"> & { open?: OpenChat | null };

export function ChatTabs({ open = null, visible = true, ...shared }: Props) {
  const [tabs, setTabs] = useState<Tab[]>([{ key: 0, sessionId: null }]);
  const [active, setActive] = useState(0);
  const [infos, setInfos] = useState<Record<number, ChatInfo>>({});
  /** Tabs whose run ended while another tab was shown. */
  const [unread, setUnread] = useState<ReadonlySet<number>>(new Set());
  const nextKey = useRef(1);
  const latest = useRef({ tabs, active, infos });
  latest.current = { tabs, active, infos };

  const sessionOf = (tab: Tab) => latest.current.infos[tab.key]?.sessionId ?? tab.sessionId;
  const blank = (key: number) => { const i = latest.current.infos[key]; return !!i && i.blank; };

  const show = (key: number) => {
    setActive(key);
    setUnread((u) => (u.has(key) ? new Set([...u].filter((k) => k !== key)) : u));
  };

  /** A new tab; an empty current one is used instead. */
  const add = (sessionId: string | null) => {
    const { tabs: now, active: cur } = latest.current;
    const key = nextKey.current++;
    if (blank(cur)) {
      if (sessionId === null) return;
      setTabs(now.map((x) => (x.key === cur ? { key, sessionId } : x)));
    } else {
      if (now.length >= MAX_CHAT_TABS) return;
      setTabs([...now, { key, sessionId }]);
    }
    show(key);
  };

  const opened = useRef(0);
  useEffect(() => {
    if (!open || opened.current === open.seq) return;
    opened.current = open.seq;
    const { tabs: now, active: cur, infos: known } = latest.current;
    const there = now.find((x) => sessionOf(x) === open.id);
    if (there) {
      if (known[there.key]?.running) return show(there.key);
      // Read it again: a background run may have added to it since.
      const key = nextKey.current++;
      setTabs(now.map((x) => (x.key === there.key ? { key, sessionId: open.id } : x)));
      return show(key);
    }
    if (now.length < MAX_CHAT_TABS || blank(cur)) return add(open.id);
    // Full: take the place of an idle tab.
    const spare = now.find((x) => !known[x.key]?.running);
    if (!spare) return;
    const key = nextKey.current++;
    setTabs(now.map((x) => (x.key === spare.key ? { key, sessionId: open.id } : x)));
    show(key);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const report = useCallback((key: number, info: ChatInfo) => {
    const before = latest.current.infos[key];
    if (before?.running && !info.running && latest.current.active !== key) setUnread((u) => new Set(u).add(key));
    setInfos((all) => ({ ...all, [key]: info }));
  }, []);

  const close = (key: number) => {
    const at = tabs.findIndex((x) => x.key === key);
    const rest = tabs.filter((x) => x.key !== key);
    if (at < 0 || rest.length === 0) return;
    setTabs(rest);
    if (key === active) show(rest[Math.min(at, rest.length - 1)].key);
  };

  return (
    <div className="chat-tabs-host">
      {tabs.length > 1 && (
        <div className="chat-tabs" role="group" aria-label={t("chat.tabs")}>
          {tabs.map((tab) => {
            const info = infos[tab.key];
            const title = info?.title || t("chat.newChat");
            const state = info?.waiting ? "waiting" : info?.running ? "running" : unread.has(tab.key) ? "unread" : null;
            const label = state ? `${title} (${t(`chat.tab.${state}`)})` : title;
            return (
              <span key={tab.key} className="chat-tab" data-active={tab.key === active}>
                <button type="button" className="chat-tab-pick" aria-current={tab.key === active ? "page" : undefined} title={label} aria-label={label} onClick={() => show(tab.key)}>
                  {state === "running" && <span className="status-mark status-spinner" aria-hidden="true" />}
                  {(state === "waiting" || state === "unread") && <span className={`chat-tab-dot chat-tab-${state}`} aria-hidden="true" />}
                  <span className="chat-tab-title">{title}</span>
                </button>
                <button
                  type="button" className="chat-tab-close" disabled={info?.running}
                  aria-label={t("chat.tab.close", { n: title })} title={info?.running ? t("chat.tab.stopFirst") : t("chat.tab.close", { n: title })}
                  onClick={() => close(tab.key)}
                >×</button>
              </span>
            );
          })}
        </div>
      )}
      {tabs.map((tab) => (
        <div key={tab.key} className="chat-pane" hidden={tab.key !== active}>
          <ChatScreen
            {...shared}
            initialSessionId={tab.sessionId}
            visible={visible && tab.key === active}
            inactive={tab.key !== active}
            full={tabs.length >= MAX_CHAT_TABS && !infos[tab.key]?.blank}
            onInfo={(info) => report(tab.key, info)}
            onNewChat={() => add(null)}
            onShowElsewhere={(id) => {
              const other = latest.current.tabs.find((x) => x.key !== tab.key && sessionOf(x) === id);
              if (other) show(other.key);
              return !!other;
            }}
          />
        </div>
      ))}
    </div>
  );
}
