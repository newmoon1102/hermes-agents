import { useSyncExternalStore } from "react";
import type { CommandError } from "../api/types";

/** A failed skill install, kept above the Skills screen so it survives navigation. */
export interface SkillInstallFailure { name: string; error: CommandError }

let failures: readonly SkillInstallFailure[] = [];
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());

const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l); }; };
const snapshot = () => failures;

/** Record (or replace) the failure for a skill. */
export function recordInstallFailure(name: string, error: CommandError) {
  failures = [...failures.filter((f) => f.name !== name), { name, error }];
  emit();
}

/** Remove the failure for a skill (dismissed, or a later install of it succeeded). */
export function clearInstallFailure(name: string) {
  if (!failures.some((f) => f.name === name)) return;
  failures = failures.filter((f) => f.name !== name);
  emit();
}

export function resetInstallFailures() {
  if (failures.length === 0) return;
  failures = [];
  emit();
}

export function useInstallFailures(): readonly SkillInstallFailure[] {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}
