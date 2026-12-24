import { useState } from "react";
import type { CommandError } from "../api/types";
import { t } from "../i18n/vi";

/** What an empty chat still needs: only the missing items are listed, each with its own action. Hidden when nothing is missing. */
export function ChatSetup(
  { needKey, needFolder, onOpenSettings, onPickFolder }: {
    needKey: boolean;
    needFolder: boolean;
    onOpenSettings: () => void;
    /** Opens the folder dialog; resolves with the failure to show, if any. */
    onPickFolder: () => Promise<CommandError | null>;
  },
) {
  const [error, setError] = useState<string | null>(null);
  if (!needKey && !needFolder) return null;
  const pick = () => void onPickFolder().then((e) => setError(e ? e.message : null));
  return (
    <section className="chat-setup" aria-label={t("chat.setup.label")}>
      <strong className="chat-setup-title">{t(needKey && needFolder ? "chat.setup.two" : "chat.setup.one")}</strong>
      {needKey && (
        <div className="chat-setup-row">
          <span className="chat-setup-icon" aria-hidden="true">
            <svg viewBox="0 0 16 16" width="15" height="15" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round"><circle cx="5.5" cy="10.5" r="2.8" /><path d="m7.6 8.4 5.6-5.6M11 4.8l1.8 1.8" /></svg>
          </span>
          <span className="chat-setup-text"><strong>{t("chat.setup.key")}</strong><span className="muted">{t("chat.setup.keyNote")}</span></span>
          <button type="button" className="btn btn-primary" onClick={onOpenSettings}>{t("chat.setup.keyButton")}</button>
        </div>
      )}
      {needFolder && (
        <div className="chat-setup-row">
          <span className="chat-setup-icon" aria-hidden="true">
            <svg viewBox="0 0 16 16" width="15" height="15" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round"><path d="M1.8 12.2V3.8c0-.5.4-.9.9-.9h3.2l1.6 1.8h5.8c.5 0 .9.4.9.9v6.6c0 .5-.4.9-.9.9H2.7a.9.9 0 0 1-.9-.9Z" /></svg>
          </span>
          <span className="chat-setup-text"><strong>{t("chat.setup.folder")}</strong><span className="muted">{t("chat.setup.folderNote")}</span></span>
          <button type="button" className="btn btn-primary" onClick={pick}>{t("chat.setup.folderButton")}</button>
        </div>
      )}
      {error && <p className="notice notice-error" role="alert">{error}</p>}
    </section>
  );
}
