import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { connectionTest, secretStatus, settingsGet, settingsSave } from "./api/commands";
import type { AppSettings, Theme } from "./api/types";
import { Sidebar, type ScreenId } from "./components/Sidebar";
import { StatusBanner } from "./components/StatusBanner";
import { t, toCommandError } from "./i18n/vi";
import { AuditScreen } from "./screens/AuditScreen";
import { ChatScreen } from "./screens/ChatScreen";
import { CronScreen } from "./screens/CronScreen";
import { InboxScreen } from "./screens/InboxScreen";
import { MemoryScreen } from "./screens/MemoryScreen";
import { SessionsScreen } from "./screens/SessionsScreen";
import { SettingsScreen } from "./screens/SettingsScreen";
import { SkillsScreen } from "./screens/SkillsScreen";
import { useTasks } from "./hooks/useTasks";
import { TasksScreen } from "./screens/TasksScreen";
import { connectionReducer, initialConnection } from "./state/connection";

const POLL_MS = 30_000;

function applyTheme(theme: Theme) {
  const root = document.documentElement;
  if (theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", theme);
}

export default function App() {
  const [screen, setScreen] = useState<ScreenId>("chat");
  const [conn, dispatch] = useReducer(connectionReducer, initialConnection);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [theme, setTheme] = useState<Theme>("system");
  const [chatSession, setChatSession] = useState<string | null>(null);
  const [chatKey, setChatKey] = useState(0);
  const tasks = useTasks();
  const settingsRef = useRef<AppSettings | null>(null);
  settingsRef.current = settings;

  const check = useCallback(async () => {
    dispatch({ type: "checkStart" });
    try {
      const [report, secrets] = await Promise.all([connectionTest(), secretStatus().catch(() => null)]);
      dispatch({ type: "report", report, secrets });
    } catch (e) {
      dispatch({ type: "failed", error: toCommandError(e) });
    }
  }, []);

  useEffect(() => {
    settingsGet().then(
      (s) => {
        setSettings(s);
        setTheme(s.theme);
      },
      () => undefined,
    );
    void check();
    const id = window.setInterval(() => {
      if (document.hasFocus()) void check();
    }, POLL_MS);
    return () => window.clearInterval(id);
  }, [check]);

  useEffect(() => applyTheme(theme), [theme]);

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
    void check();
  };

  const openInChat = (id: string) => {
    setChatSession(id);
    setChatKey((k) => k + 1);
    setScreen("chat");
  };

  const claude = settings?.chatProvider === "anthropic";

  return (
    <div className="app">
      <a className="skip-link" href="#main">{t("app.skipToContent")}</a>
      <Sidebar current={screen} onNavigate={setScreen} status={conn.status} theme={theme} onTheme={changeTheme} />
      <div className="content">
        {!(claude && screen === "chat") && (
          <StatusBanner status={conn.status} apiBaseUrl={settings?.apiBaseUrl ?? ""} onRecheck={() => void check()} />
        )}
        <main id="main" tabIndex={-1}>
          {/* Chat stays mounted so an active stream survives navigation. */}
          <div hidden={screen !== "chat"}>
            <ChatScreen
              key={chatKey}
              status={claude ? "online" : conn.status}
              provider={claude ? "anthropic" : "hermes"}
              sendFullHistory={claude ? true : (settings?.sendFullHistory ?? true)}
              initialSessionId={chatSession}
            />
          </div>
          {screen === "tasks" && <TasksScreen tasks={tasks} hermesEnabled={!claude} offline={conn.status === "offline"} />}
          {screen === "sessions" && <SessionsScreen status={conn.status} onOpenInChat={openInChat} />}
          {screen === "skills" && <SkillsScreen hermesHome={settings?.hermesHome ?? ""} onOpenSettings={() => setScreen("settings")} />}
          {screen === "memory" && <MemoryScreen />}
          {screen === "cron" && <CronScreen />}
          {screen === "inbox" && <InboxScreen status={conn.status} />}
          {screen === "audit" && <AuditScreen />}
          {screen === "settings" && <SettingsScreen status={conn.status} onSaved={onSaved} onRecheck={() => void check()} />}
        </main>
      </div>
    </div>
  );
}
