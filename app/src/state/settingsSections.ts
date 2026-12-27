import type { AppSettings, SecretStatus, StorageArea } from "../api/types";
import { t, type ViKey } from "../i18n/vi";

export type SectionId =
  | "secrets" | "backend" | "model" | "workspace" | "tools" | "hooks" | "sandbox" | "storage" | "memory" | "tasks" | "network" | "appearance";

/** The settings sections, in groups. The same order is used for the list and for "go to the first section with an error". */
export const SETTINGS_GROUPS: { title: ViKey; sections: SectionId[] }[] = [
  { title: "settings.group.account", sections: ["secrets", "backend", "model"] },
  { title: "settings.group.agent", sections: ["workspace", "tools", "memory", "tasks"] },
  { title: "settings.group.safety", sections: ["hooks", "sandbox"] },
  { title: "settings.group.system", sections: ["network", "storage", "appearance"] },
];

const FIELD_SECTION: Record<string, SectionId> = {
  anthropicModel: "model", fptModel: "model", fptBaseUrl: "model",
  cliPath: "backend",
  shellTimeoutSecs: "tools", maxToolRounds: "tools", contextBudgetTokens: "tools",
  hooks: "hooks",
  sandboxImage: "sandbox", sandboxMemoryMb: "sandbox",
  connectTimeoutSecs: "network", streamIdleTimeoutSecs: "network",
};

const ORDER: SectionId[] = SETTINGS_GROUPS.flatMap((g) => g.sections);

/** The section that holds the first (in list order) of these refused fields; null when none is known. */
export function sectionOfError(fields: string[]): SectionId | null {
  const found = new Set(fields.map((f) => FIELD_SECTION[f]).filter((s): s is SectionId => s !== undefined));
  return ORDER.find((s) => found.has(s)) ?? null;
}

export function sectionsWithErrors(fields: string[]): Set<SectionId> {
  return new Set(fields.map((f) => FIELD_SECTION[f]).filter((s): s is SectionId => s !== undefined));
}

const onOff = (v: boolean) => t(v ? "common.on" : "common.off").toLowerCase();

/** One line with the current value of each section, shown under its name in the list. */
export function sectionSummary(id: SectionId, s: AppSettings, secrets: SecretStatus | null, storage: StorageArea[] | null): string {
  switch (id) {
    case "secrets": {
      if (!secrets) return t("common.unknown");
      const names: [keyof SecretStatus, string][] = [["anthropicKey", "Anthropic"], ["fptKey", "FPT"], ["braveKey", "Brave"], ["githubKey", "GitHub"]];
      const saved = names.filter(([k]) => secrets[k]?.present).map(([, n]) => n);
      return saved.length > 0 ? t("settings.sum.keys", { names: saved.join(", ") }) : t("settings.sum.noKeys");
    }
    case "backend": return s.backend === "claudeCode" ? t("settings.backend.claudeCode") : t("settings.sum.api");
    case "model": return s.provider === "fpt" ? `FPT · ${s.fptModel}` : s.anthropicModel;
    case "workspace": return s.allowedRoots.length === 0 ? t("settings.sum.noRoots") : t("settings.sum.roots", { n: s.allowedRoots.length });
    case "tools": return t("settings.sum.tools", { shell: onOff(s.shellEnabled), rounds: s.maxToolRounds });
    case "hooks": return s.hooks.length === 0 ? t("settings.sum.noHooks") : t("settings.sum.hooks", { n: s.hooks.length });
    case "sandbox": return s.shellSandbox ? t("settings.sum.sandboxOn", { engine: s.sandboxEngine }) : t("common.off");
    case "storage": return storage ? t("settings.sum.storage", { n: storage.length }) : "";
    case "memory": return t("settings.sum.memory", { memory: onOff(s.injectMemory), schedules: onOff(s.schedulesEnabled) });
    case "tasks": return t("settings.sum.tasks", { notify: onOff(s.notifyTasks ?? true) });
    case "network": return t("settings.sum.network", { n: s.connectTimeoutSecs });
    case "appearance": return t(`theme.${s.theme}`);
  }
}
