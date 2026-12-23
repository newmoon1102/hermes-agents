// Working folder and model chosen under the chat input. Both are plain preferences (no secret), kept in localStorage.

/** Models offered in the menu; any other id goes through "Khác…". */
export const MODEL_PRESETS = ["claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5", "claude-fable-5-2"] as const;

export const WORKSPACE_KEY = "hermes.chat.workspace";
export const MODEL_KEY = "hermes.chat.model";

/** Same rule as `model_ok` in commands/agent.rs. */
export const isModelId = (m: string): boolean => /^[A-Za-z0-9._:@-]{1,100}$/.test(m);

export function readChoice(key: string): string {
  try {
    return localStorage.getItem(key) ?? "";
  } catch {
    return ""; // storage unavailable: the choice just does not survive a restart
  }
}

export function writeChoice(key: string, value: string): void {
  try {
    if (value === "") localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    /* see readChoice */
  }
}

/**
 * The folder a run is limited to. null = no limit: runs see every allowed folder. With several folders only an
 * explicit choice that is still allowed narrows; a single folder is always that folder.
 */
export function effectiveWorkspace(stored: string, roots: string[]): string | null {
  if (roots.includes(stored)) return stored;
  return roots.length === 1 ? roots[0] : null;
}

/** Last part of a Windows or POSIX path. */
export function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}
