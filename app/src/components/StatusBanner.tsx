import type { ConnStatus } from "../state/connection";
import { t } from "../i18n/vi";

const ICON: Record<ConnStatus, string> = {
  online: "●", authError: "▲", offline: "✕", unconfigured: "○", checking: "…", unknown: "?",
};

export function StatusPill({ status }: { status: ConnStatus }) {
  return (
    <span className={`pill pill-${status}`} role="status" aria-label={t("status.label")}>
      <span aria-hidden="true">{ICON[status]} </span>
      {t(`status.${status}`)}
    </span>
  );
}

export function StatusBanner({ status, apiBaseUrl, onRecheck }: { status: ConnStatus; apiBaseUrl: string; onRecheck: () => void }) {
  let text: string | null = null;
  if (status === "offline") text = t("banner.offline", { url: apiBaseUrl });
  else if (status === "authError") text = t("banner.authError");
  else if (status === "unconfigured") text = t("banner.unconfigured");
  if (!text) return null;
  return (
    <div className="banner" role="alert" data-testid="status-banner">
      <span>{text}</span>
      <button type="button" className="btn" onClick={onRecheck}>
        {t("banner.recheck")}
      </button>
    </div>
  );
}
