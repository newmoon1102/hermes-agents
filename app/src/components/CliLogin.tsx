/** Under a "not signed in" error of the Claude Code CLI: sign in through the CLI, then send the request again. */
import { useEffect, useRef, useState } from "react";
import { cliLogin, cliLoginCancel } from "../api/commands";
import { t, toCommandError } from "../i18n/vi";

type Phase = "idle" | "waiting" | "done" | "failed";

export function CliLogin({ onResend }: { onResend?: () => void }) {
  const [phase, setPhase] = useState<Phase>("idle");
  const [why, setWhy] = useState("");
  const waiting = useRef(false);
  waiting.current = phase === "waiting";
  // Leaving (a new message, another chat) stops the wait: nobody would see its end.
  useEffect(() => () => { if (waiting.current) void cliLoginCancel().catch(() => undefined); }, []);

  const login = async () => {
    setPhase("waiting");
    try {
      await cliLogin();
      setPhase("done");
    } catch (e) {
      const error = toCommandError(e);
      if (error.message === "cancelled") return setPhase("idle");
      setWhy(error.message);
      setPhase("failed");
    }
  };

  if (phase === "done") {
    return (
      <>
        <p className="notice notice-ok" role="status">✓ {t("login.done")}</p>
        {onResend && <div className="login-row"><button type="button" className="btn btn-primary" onClick={onResend}>{t("login.resend")}</button></div>}
      </>
    );
  }
  if (phase === "waiting") {
    return (
      <>
        <p role="status">{t("login.opened")}</p>
        <div className="login-row">
          <span className="status-mark status-spinner" aria-hidden="true" />
          <span>{t("login.waiting")}</span>
          <button type="button" className="btn" onClick={() => void cliLoginCancel().catch(() => undefined)}>{t("login.cancel")}</button>
        </div>
        <p className="muted">{t("login.fallback")}</p>
      </>
    );
  }
  return (
    <>
      {phase === "failed" && <p className="field-error">{t("login.failed", { message: why })} {t("login.fallback")}</p>}
      <div className="login-row">
        <button type="button" className="btn btn-primary" onClick={() => void login()}>{t("login.button")}</button>
        {onResend && <button type="button" className="btn" onClick={onResend}>{t("login.retry")}</button>}
      </div>
    </>
  );
}
