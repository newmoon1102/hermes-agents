import type { Theme } from "../api/types";
import type { ConnStatus } from "../state/connection";
import { t, type ViKey } from "../i18n/vi";
import { StatusPill } from "./StatusBanner";
import { ThemeToggle } from "./ThemeToggle";

export type ScreenId = "settings" | "chat" | "tasks" | "sessions" | "skills" | "memory" | "cron" | "inbox" | "audit";

export const SCREENS: { id: ScreenId; key: ViKey; icon: string }[] = [
  { id: "chat", key: "nav.chat", icon: "💬" },
  { id: "tasks", key: "nav.tasks", icon: "🛠" },
  { id: "sessions", key: "nav.sessions", icon: "🗂" },
  { id: "skills", key: "nav.skills", icon: "🧩" },
  { id: "memory", key: "nav.memory", icon: "🧠" },
  { id: "cron", key: "nav.cron", icon: "⏰" },
  { id: "inbox", key: "nav.inbox", icon: "📥" },
  { id: "audit", key: "nav.audit", icon: "📜" },
  { id: "settings", key: "nav.settings", icon: "⚙" },
];

interface Props {
  current: ScreenId;
  onNavigate: (id: ScreenId) => void;
  status: ConnStatus;
  theme: Theme;
  onTheme: (t: Theme) => void;
}

export function Sidebar({ current, onNavigate, status, theme, onTheme }: Props) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <strong>{t("app.title")}</strong>
        <small className="muted">{t("app.unofficial")}</small>
      </div>
      <nav aria-label={t("nav.label")}>
        <ul>
          {SCREENS.map((s) => (
            <li key={s.id}>
              <button
                type="button"
                className="nav-item"
                aria-current={current === s.id ? "page" : undefined}
                onClick={() => onNavigate(s.id)}
              >
                <span aria-hidden="true">{s.icon}</span> {t(s.key)}
              </button>
            </li>
          ))}
        </ul>
      </nav>
      <div className="sidebar-foot">
        <StatusPill status={status} />
        <ThemeToggle theme={theme} onChange={onTheme} />
      </div>
    </aside>
  );
}
