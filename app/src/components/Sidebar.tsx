import athenaMark from "../assets/athena-mark.png";
import type { Theme } from "../api/types";
import { t, type ViKey } from "../i18n/vi";
import { ThemeToggle } from "./ThemeToggle";

export type ScreenId = "chat" | "tasks" | "sessions" | "memory" | "skills" | "schedules" | "inbox" | "audit" | "settings";

export const SCREENS: { id: ScreenId; key: ViKey; icon: string }[] = [
  { id: "chat", key: "nav.chat", icon: "💬" },
  { id: "tasks", key: "nav.tasks", icon: "📋" },
  { id: "sessions", key: "nav.sessions", icon: "📚" },
  { id: "memory", key: "nav.memory", icon: "🧠" },
  { id: "skills", key: "nav.skills", icon: "🧩" },
  { id: "schedules", key: "nav.schedules", icon: "⏰" },
  { id: "inbox", key: "nav.inbox", icon: "📥" },
  { id: "audit", key: "nav.audit", icon: "📜" },
  { id: "settings", key: "nav.settings", icon: "⚙" },
];

interface Props {
  current: ScreenId;
  onNavigate: (id: ScreenId) => void;
  theme: Theme;
  onTheme: (t: Theme) => void;
  /** Tasks that wait for the user. */
  waitingTasks?: number;
  /** Proposals in the inbox that wait for a decision. */
  openProposals?: number;
  /** Suggested memories that wait for a decision. */
  pendingMemories?: number;
}

export function Sidebar({ current, onNavigate, theme, onTheme, waitingTasks = 0, openProposals = 0, pendingMemories = 0 }: Props) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <img className="brand-mark" src={athenaMark} alt="" width={44} height={44} />
        <strong className="brand-name">{t("app.title")}</strong>
        <small className="brand-slogan">{t("app.slogan")}</small>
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
                {s.id === "tasks" && waitingTasks > 0 && (
                  <>
                    <span className="nav-badge" aria-hidden="true">{waitingTasks}</span>
                    <span className="visually-hidden">, {t("nav.tasksWaiting", { n: waitingTasks })}</span>
                  </>
                )}
                {s.id === "memory" && pendingMemories > 0 && (
                  <>
                    <span className="nav-badge" aria-hidden="true">{pendingMemories}</span>
                    <span className="visually-hidden">, {t("nav.memoryPending", { n: pendingMemories })}</span>
                  </>
                )}
                {s.id === "inbox" && openProposals > 0 && (
                  <>
                    <span className="nav-badge" aria-hidden="true">{openProposals}</span>
                    <span className="visually-hidden">, {t("nav.inboxOpen", { n: openProposals })}</span>
                  </>
                )}
              </button>
            </li>
          ))}
        </ul>
      </nav>
      <div className="sidebar-foot">
        <ThemeToggle theme={theme} onChange={onTheme} />
      </div>
    </aside>
  );
}
