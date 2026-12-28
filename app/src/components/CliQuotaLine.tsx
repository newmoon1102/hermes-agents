import { useEffect, useState } from "react";
import { cliQuota } from "../api/commands";
import type { CliQuota, QuotaWindow } from "../api/types";
import { t } from "../i18n/vi";
import { resetTime } from "../state/quota";

/** How much of the Claude plan is used. Read again whenever `refreshKey` changes (a run started or ended). */
export function CliQuotaLine({ refreshKey }: { refreshKey: unknown }) {
  const [quota, setQuota] = useState<CliQuota | null>(null);
  useEffect(() => {
    let live = true;
    cliQuota().then((q) => { if (live) setQuota(q); }, () => undefined); // only information: a failure shows nothing
    return () => { live = false; };
  }, [refreshKey]);
  if (!quota) return null;
  const now = Date.now() / 1000;
  // A window whose reset time has passed starts again from zero; the old figure would mislead.
  const part = (w: QuotaWindow | null, key: "quota.fiveHour" | "quota.sevenDay") =>
    w && w.resetsAt > now ? t(key, { used: Math.round(w.used * 100), at: resetTime(w.resetsAt) }) : null;
  const parts = [part(quota.fiveHour, "quota.fiveHour"), part(quota.sevenDay, "quota.sevenDay")].filter(Boolean);
  const blocked = quota.blockedUntil !== null && quota.blockedUntil > now ? quota.blockedUntil : null;
  if (parts.length === 0 && blocked === null) return null;
  return (
    <p className={blocked === null ? "muted quota-line" : "notice notice-warn quota-line"} role="status" data-testid="cli-quota">
      {blocked !== null && <>{t("quota.blocked", { at: resetTime(blocked) })} </>}
      {parts.join(" · ")}
    </p>
  );
}
