import type { CommandError } from "../api/types";
import { errorText, t } from "../i18n/vi";

export function ErrorPanel({ error, onRetry }: { error: CommandError; onRetry?: () => void }) {
  return (
    <div className="panel panel-error" role="alert">
      <p className="panel-title">
        <span aria-hidden="true">⚠ </span>
        {errorText(error.code)}
      </p>
      <p className="muted">{t("common.errorCode", { code: error.code })}</p>
      {error.message && <p className="muted">{error.message}</p>}
      {error.detail && <p className="muted">{t("common.detail", { detail: error.detail })}</p>}
      {onRetry && (
        <button type="button" className="btn" onClick={onRetry}>
          {t("common.retry")}
        </button>
      )}
    </div>
  );
}
