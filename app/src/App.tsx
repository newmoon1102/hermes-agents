import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { memoryNotes, proposalsList, settingsGet, settingsSave } from "./api/commands";
import type { Prefill } from "./components/MemoryHints";
import { MEMORY_CHANGED } from "./components/MemorySuggestionCard";
import type { AppSettings, Theme } from "./api/types";
import { Sidebar, type ScreenId } from "./components/Sidebar";
import { usePageKeys } from "./hooks/usePageKeys";
import { useTasks } from "./hooks/useTasks";
import { AuditScreen } from "./screens/AuditScreen";
import { ChatScreen } from "./screens/ChatScreen";
import { InboxScreen } from "./screens/InboxScreen";
import { MemoryScreen } from "./screens/MemoryScreen";
import { SchedulesScreen } from "./screens/SchedulesScreen";
import { SessionsScreen } from "./screens/SessionsScreen";
import { SettingsScreen } from "./screens/SettingsScreen";
import { SkillsScreen } from "./screens/SkillsScreen";
import { TasksScreen } from "./screens/TasksScreen";
import { t } from "./i18n/vi";
import { openCount } from "./state/inbox";
import { waitingCount } from "./state/tasks";

function applyTheme(theme: Theme) {
  const root = document.documentElement;
  if (theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", theme);
}

export default function App() {
  const [screen, setScreen] = useState<ScreenId>("chat");
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [theme, setTheme] = useState<Theme>("system");
  const [chatSession, setChatSession] = useState<string | null>(null);
  const [chatKey, setChatKey] = useState(0);
  const settingsRef = useRef<AppSettings | null>(null);
  settingsRef.current = settings;
  const tasks = useTasks();
  const [openTask, setOpenTask] = useState<string | null>(null);
  // Proposals waiting for a decision: read at start, then kept current by the inbox screen while it is open.
  const [openProposals, setOpenProposals] = useState(0);
  useEffect(() => {
    proposalsList().then((docs) => setOpenProposals(Array.isArray(docs) ? openCount(docs) : 0), () => undefined);
  }, []);

  // A repeated request on its way to a new schedule or skill.
  const [prefill, setPrefill] = useState<Prefill | null>(null);
  const [pendingMemories, setPendingMemories] = useState(0);
  useEffect(() => {
    const count = () => {
      memoryNotes().then((n) => setPendingMemories(n?.pending?.length ?? 0), () => undefined);
    };
    count();
    window.addEventListener(MEMORY_CHANGED, count);
    return () => window.removeEventListener(MEMORY_CHANGED, count);
  }, []);

  useEffect(() => {
    settingsGet().then(
      (s) => {
        setSettings(s);
        setTheme(s.theme);
      },
      () => undefined,
    );
  }, []);

  useEffect(() => applyTheme(theme), [theme]);

  // <main> is shared by all screens: a new screen starts at its top.
  const mainRef = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    if (mainRef.current) mainRef.current.scrollTop = 0;
  }, [screen]);
  usePageKeys(screen !== "chat");

  const changeTheme = (next: Theme) => {
    setTheme(next);
    const s = settingsRef.current;
    if (s) {
      settingsSave({ ...s, theme: next }).then(setSettings, () => undefined);
    }
  };

  const onSaved = (s: AppSettings) => {
    setSettings(s);
    setTheme(s.theme);
  };

  /** Choosing a screen shows its start: "Giao việc" leads back from a task to the list. */
  const navigate = (next: ScreenId) => {
    setPrefill(null);
    setOpenTask(null);
    setScreen(next);
  };

  const openInChat = (id: string) => {
    setOpenTask(null);
    setChatSession(id);
    setChatKey((k) => k + 1);
    setScreen("chat");
  };

  return (
    <div className="app">
      <a className="skip-link" href="#main">{t("app.skipToContent")}</a>
      <Sidebar current={screen} onNavigate={navigate} theme={theme} onTheme={changeTheme} waitingTasks={waitingCount(tasks.load.data)} openProposals={openProposals} pendingMemories={pendingMemories} />
      <div className="content">
        <main id="main" ref={mainRef} tabIndex={-1} className={screen === "chat" ? "main-chat" : undefined}>
          {/* Chat stays mounted so an active run survives navigation. */}
          <div className="chat-host" hidden={screen !== "chat"}>
            <ChatScreen
              key={chatKey}
              initialSessionId={chatSession}
              backend={settings?.backend ?? "api"}
              settings={settings}
              onSettings={setSettings}
              onOpenSettings={() => navigate("settings")}
              onOpenTasks={() => navigate("tasks")}
              visible={screen === "chat"}
            />
          </div>
          {screen === "tasks" && (
            <TasksScreen
              store={tasks} settings={settings} onSettings={setSettings}
              openTaskId={openTask} onOpenTask={(task) => setOpenTask(task.id)} onCloseTask={() => setOpenTask(null)}
              onContinueInChat={(task) => openInChat(task.sessionId)}
            />
          )}
          {screen === "sessions" && <SessionsScreen onOpenInChat={openInChat} />}
          {screen === "memory" && <MemoryScreen onPrefill={(p) => { setPrefill(p); setScreen(p.screen); }} />}
          {screen === "skills" && <SkillsScreen prefill={prefill?.screen === "skills" ? prefill.prompt : undefined} />}
          {screen === "schedules" && <SchedulesScreen prefill={prefill?.screen === "schedules" ? prefill.prompt : undefined} />}
          {screen === "inbox" && <InboxScreen onOpenCount={setOpenProposals} />}
          {screen === "audit" && <AuditScreen />}
          {screen === "settings" && <SettingsScreen onSaved={onSaved} />}
        </main>
      </div>
    </div>
  );
}
