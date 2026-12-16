import { t } from "../i18n/vi";

export function OfflineNotice() {
  return (
    <p className="notice notice-warn" role="status">
      <span aria-hidden="true">⛔ </span>
      {t("common.offlineNotice")}
    </p>
  );
}
