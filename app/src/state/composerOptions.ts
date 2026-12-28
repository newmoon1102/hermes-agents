import type { AppSettings, Provider } from "../api/types";

// Working folder and model chosen under the chat input. Both are plain preferences (no secret), kept in localStorage.

/** Models offered in the menu; any other id goes through "Khác…". */
export const MODEL_PRESETS = ["claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5", "claude-fable-5-2"] as const;

/** Text generation models of the FPT AI Marketplace README (its embedding and guard models are left out). */
export const FPT_MODELS = [
  "Llama-3.3-70B-Instruct", "Llama-3.1-8B-Instruct", "Llama-3.3-Swallow-70B-Instruct-v0.4", "Llama-4-Scout-17B-16E",
  "Qwen2.5-Coder-32B-Instruct", "Qwen2.5-7B-instruct", "Qwen2.5-VL-7B-Instruct", "QwQ-32B",
  "DeepSeek-R1", "DeepSeek-R1-Distill-Llama-70B", "DeepSeek-R1-Distill-Llama-8B",
  "DeepSeek-R1-Distill-Qwen-32B", "DeepSeek-R1-Distill-Qwen-1.5B", "SaoLa3.1-medium", "SaoLa-Llama3.1-planner",
] as const;

/** The provider whose models a run can use. The CLI only knows Claude models, whatever the provider setting says. */
export const modelProvider = (s: AppSettings | null): Provider =>
  s?.backend !== "claudeCode" && s?.provider === "fpt" ? "fpt" : "anthropic";

/** Default model of a run on the API backend. */
export const defaultModelOf = (s: AppSettings): string => (s.provider === "fpt" ? s.fptModel : s.anthropicModel);

/** Models to offer; for FPT the configured one is added when it is not in the list. */
export function modelPresets(s: AppSettings | null): readonly string[] {
  if (s === null || modelProvider(s) === "anthropic") return MODEL_PRESETS;
  const listed: readonly string[] = FPT_MODELS;
  return listed.includes(s.fptModel) ? listed : [s.fptModel, ...listed];
}

/** `--effort` of the Claude Code CLI; same list as `EFFORTS` in model.rs. */
export const EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;
export type Effort = (typeof EFFORTS)[number];
export const EFFORT_KEY = "hermes.chat.effort";

export const WORKSPACE_KEY = "hermes.chat.workspace";
export const MODEL_KEY = "hermes.chat.model";
/** One choice per provider: a Claude model must not be sent to FPT after a switch, nor the other way round. */
export const MODEL_KEYS: Record<Provider, string> = { anthropic: MODEL_KEY, fpt: "hermes.chat.model.fpt" };

/** Same rule as `model_ok` in commands/agent.rs. */
export const isModelId = (m: string): boolean => /^[A-Za-z0-9._:@-]{1,100}$/.test(m);
/** A model typed for one run: the names of the FPT gateway may also hold "/". */
export const isModelIdFor = (provider: Provider, m: string): boolean =>
  provider === "fpt" ? /^[A-Za-z0-9._:@/-]{1,100}$/.test(m) : isModelId(m);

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
