/** `detail` prefix of a run refused for lack of quota (`LIMIT_MARK` in cli/quota.rs), followed by the reset time. */
export const LIMIT_PREFIX = "cli_usage_limit:";

/** Local clock time of a reset, with the date when it is not today. */
export function resetTime(unixSeconds: number): string {
  const d = new Date(unixSeconds * 1000);
  const time = d.toLocaleTimeString("vi-VN", { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString() ? time : `${time} ${d.toLocaleDateString("vi-VN", { day: "2-digit", month: "2-digit" })}`;
}
