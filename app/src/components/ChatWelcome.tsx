import athenaMark from "../assets/athena-mark.png";
import type { ReactNode } from "react";
import { t, type ViKey } from "../i18n/vi";

export const EXAMPLE_KEYS: ViKey[] = ["chat.example.summary", "chat.example.todo", "chat.example.readme"];

const ICONS: Record<string, ReactNode> = {
  summary: <><path d="M4 1.8h5.2l3 3v9.4H4z" /><path d="M9 1.8v3.2h3.2" /></>,
  todo: <><circle cx="7" cy="7" r="4.6" /><path d="m10.6 10.6 3.4 3.4" /></>,
  readme: <path d="M2.5 13.5 3 10l7.6-7.6a1.4 1.4 0 0 1 2 2L5 12z" />,
  tasks: <><circle cx="8" cy="8" r="6" /><path d="M8 4.6V8l2.2 1.4" /></>,
};

function Icon({ name }: { name: string }) {
  return (
    <span className={`chat-example-icon chat-example-icon-${name}`} aria-hidden="true">
      <svg viewBox="0 0 16 16" width="18" height="18" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">{ICONS[name]}</svg>
    </span>
  );
}

/** Empty chat: a welcome and example cards. Picking a prompt only fills the input; the last card opens the task screen. */
export function ChatWelcome({ onPick, onOpenTasks, setup }: { onPick: (text: string) => void; onOpenTasks?: () => void; setup?: ReactNode }) {
  const prompts: { key: ViKey; name: string; title: ViKey }[] = [
    { key: "chat.example.summary", name: "summary", title: "chat.example.summaryTitle" },
    { key: "chat.example.todo", name: "todo", title: "chat.example.todoTitle" },
    { key: "chat.example.readme", name: "readme", title: "chat.example.readmeTitle" },
  ];
  return (
    <div className="chat-welcome">
      <div className="welcome-brand">
        <img className="welcome-mark" src={athenaMark} alt={t("app.logoAlt")} width={96} height={96} />
        <p className="welcome-name">{t("app.title")}</p>
        <p className="welcome-slogan">{t("app.slogan")}</p>
      </div>
      {setup}
      <h2>{t("chat.welcome")}</h2>
      <p className="muted">{t("chat.empty")}</p>
      <ul className="chat-examples" aria-label={t("chat.examples")}>
        {prompts.map((p) => (
          <li key={p.key}>
            <button type="button" className="chat-example" onClick={() => onPick(t(p.key))}>
              <Icon name={p.name} />
              <span className="chat-example-text"><strong>{t(p.title)}</strong><span className="muted">{t(p.key)}</span></span>
            </button>
          </li>
        ))}
        {onOpenTasks && (
          <li>
            <button type="button" className="chat-example" onClick={onOpenTasks}>
              <Icon name="tasks" />
              <span className="chat-example-text"><strong>{t("chat.example.tasksTitle")}</strong><span className="muted">{t("chat.example.tasksNote")}</span></span>
            </button>
          </li>
        )}
      </ul>
    </div>
  );
}
