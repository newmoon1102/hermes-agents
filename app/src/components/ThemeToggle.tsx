import type { Theme } from "../api/types";
import { t } from "../i18n/vi";

const ORDER: Theme[] = ["system", "light", "dark"];
const ICON: Record<Theme, string> = { system: "◐", light: "☀", dark: "☾" };

export function nextTheme(theme: Theme): Theme {
  return ORDER[(ORDER.indexOf(theme) + 1) % ORDER.length];
}

export function ThemeToggle({ theme, onChange }: { theme: Theme; onChange: (t: Theme) => void }) {
  const mode = t(`theme.${theme}`);
  return (
    <button type="button" className="btn btn-block" onClick={() => onChange(nextTheme(theme))} aria-label={t("theme.toggle", { mode })}>
      <span aria-hidden="true">{ICON[theme]} </span>
      {mode}
    </button>
  );
}
