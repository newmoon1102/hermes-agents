import { useRef, useState } from "react";
import { settingsGet, workspacePick } from "../api/commands";
import type { AppSettings, CommandError } from "../api/types";
import { toCommandError } from "../i18n/vi";
import { EFFORT_KEY, EFFORTS, type Effort, effectiveWorkspace, isModelIdFor, MODEL_KEYS, modelProvider, readChoice, WORKSPACE_KEY, writeChoice } from "../state/composerOptions";
import { addRoot } from "../state/settings";

export interface ComposerChoice {
  /** The only folder of the next run; null = every configured folder (or none is configured). */
  workspace: string | null;
  /** null = the default model of Settings. */
  model: string | null;
  setWorkspace: (path: string | null) => void;
  setModel: (model: string | null) => void;
  /** CLI backend only; null = the CLI's own choice. */
  effort: Effort | null;
  setEffort: (effort: Effort | null) => void;
  /** Opens the native dialog; a new folder is added to the settings and selected. */
  addFolder: () => Promise<"added" | "cancelled" | CommandError>;
}

export function useComposerOptions(settings: AppSettings | null, onSettings?: (s: AppSettings) => void): ComposerChoice {
  const [storedFolder, setStoredFolder] = useState(() => readChoice(WORKSPACE_KEY));
  const [storedModels, setStoredModels] = useState(() => ({
    anthropic: readChoice(MODEL_KEYS.anthropic), fpt: readChoice(MODEL_KEYS.fpt),
  }));
  const [storedEffort, setStoredEffort] = useState(() => readChoice(EFFORT_KEY));
  const setEffort = (effort: Effort | null) => {
    setStoredEffort(effort ?? "");
    writeChoice(EFFORT_KEY, effort ?? "");
  };
  const provider = modelProvider(settings);
  const storedModel = storedModels[provider];
  const latest = useRef(settings);
  latest.current = settings;

  const setWorkspace = (path: string | null) => {
    setStoredFolder(path ?? "");
    writeChoice(WORKSPACE_KEY, path ?? "");
  };
  const setModel = (model: string | null) => {
    setStoredModels((m) => ({ ...m, [provider]: model ?? "" }));
    writeChoice(MODEL_KEYS[provider], model ?? "");
  };
  const addFolder = async () => {
    try {
      const picked = await workspacePick();
      if (picked === null) return "cancelled";
      // The owner of the settings must learn about the new folder: it saves whole settings objects (theme toggle),
      // and an outdated one would drop the folder again. So a failed reload falls back to adding it locally.
      const fresh = await settingsGet().catch(() => (latest.current ? addRoot(latest.current, picked) : null));
      if (fresh) onSettings?.(fresh);
      setWorkspace(picked);
      return "added";
    } catch (e) {
      return toCommandError(e);
    }
  };

  return {
    workspace: effectiveWorkspace(storedFolder, settings?.allowedRoots ?? []),
    model: isModelIdFor(provider, storedModel) ? storedModel : null,
    effort: EFFORTS.find((e) => e === storedEffort) ?? null,
    setWorkspace, setModel, setEffort, addFolder,
  };
}
