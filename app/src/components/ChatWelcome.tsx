import type { ReactNode } from "react";
import { t, type ViKey } from "../i18n/vi";

export const EXAMPLE_KEYS: ViKey[] = ["chat.example.summary", "chat.example.todo", "chat.example.readme"];

/** Empty chat: a short welcome and example prompts. Picking one only fills the input. */
export function ChatWelcome({ onPick, setup }: { onPick: (text: string) => void; setup?: ReactNode }) {
  return (
    <div className="chat-welcome">
      {setup}
      <h2>{t("chat.welcome")}</h2>
      <p className="muted">{t("chat.empty")}</p>
      <ul className="chat-examples" aria-label={t("chat.examples")}>
        {EXAMPLE_KEYS.map((k) => (
          <li key={k}>
            <button type="button" className="btn chat-example" onClick={() => onPick(t(k))}>{t(k)}</button>
          </li>
        ))}
      </ul>
    </div>
  );
}
