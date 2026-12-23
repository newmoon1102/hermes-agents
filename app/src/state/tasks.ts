// Pure logic of the background tasks screen: list updates, columns, filters and the form's checks.
import type { CommandError, TaskInput, TaskPermission, TaskRecord, TaskStatus, TaskUpdateEvent } from "../api/types";
import { errorText, t, type ViKey } from "../i18n/vi";
import { baseName, isModelId, MODEL_PRESETS } from "./composerOptions";

// ---- List ----

/** The record after a `task:update`; fields the event does not carry stay as they are. */
export function patchTask(task: TaskRecord, ev: TaskUpdateEvent): TaskRecord {
  return {
    ...task,
    status: ev.status,
    waiting: ev.status === "waiting" ? (ev.waiting ?? task.waiting) : null,
    rounds: ev.rounds, tokensIn: ev.tokensIn, tokensOut: ev.tokensOut,
    stopReason: ev.stopReason === undefined ? task.stopReason : ev.stopReason,
    runId: ev.runId === undefined ? task.runId : ev.runId,
  };
}

/** Replaces or adds a record (newest first, like `task_list`); an archived one leaves the list. */
export function putTask(list: TaskRecord[], task: TaskRecord): TaskRecord[] {
  if (task.archived) return list.filter((x) => x.id !== task.id);
  if (list.some((x) => x.id === task.id)) return list.map((x) => (x.id === task.id ? task : x));
  return [task, ...list];
}

export const waitingCount = (list: TaskRecord[] | null): number =>
  list?.filter((x) => x.status === "waiting").length ?? 0;

export const isActive = (s: TaskStatus): boolean => s === "queued" || s === "running" || s === "waiting";

export type TaskColumn = "waiting" | "running" | "recent" | "drafts";
export type TaskFilter = "all" | "waiting" | "running" | "done" | "failed" | "stopped" | "draft";

export const FILTERS: Record<TaskFilter, { label: ViKey; column: TaskColumn | null; statuses: TaskStatus[] | null }> = {
  all: { label: "tasks.filter.all", column: null, statuses: null },
  waiting: { label: "tasks.status.waiting", column: "waiting", statuses: ["waiting"] },
  running: { label: "tasks.status.running", column: "running", statuses: ["running", "queued"] },
  done: { label: "tasks.status.done", column: "recent", statuses: ["done"] },
  failed: { label: "tasks.status.failed", column: "recent", statuses: ["failed"] },
  stopped: { label: "tasks.status.stopped", column: "recent", statuses: ["stopped", "interrupted"] },
  draft: { label: "tasks.status.draft", column: "drafts", statuses: ["draft"] },
};

export const matches = (task: TaskRecord, filter: TaskFilter): boolean =>
  FILTERS[filter].statuses?.includes(task.status) ?? true;

const endedAt = (x: TaskRecord) => Date.parse(x.finishedAt ?? x.createdAt) || 0;

export function columns(list: TaskRecord[]): Record<TaskColumn, TaskRecord[]> {
  const of = (...s: TaskStatus[]) => list.filter((x) => s.includes(x.status));
  return {
    waiting: of("waiting"),
    running: [...of("running"), ...of("queued")],
    recent: of("done", "failed", "stopped", "interrupted").sort((a, b) => endedAt(b) - endedAt(a)),
    drafts: of("draft"),
  };
}

/** Folders in use, with the full path as label where two have the same name. */
export function folderOptions(list: TaskRecord[]): { path: string; label: string }[] {
  const paths = [...new Set(list.map((x) => x.workspace))].sort();
  return paths.map((path) => ({
    path, label: paths.filter((p) => baseName(p) === baseName(path)).length > 1 ? path : baseName(path),
  }));
}

export const formatTokens = (n: number): string => (n < 1000 ? String(n) : `${Math.round(n / 1000)}k`);

const REASONS: Record<string, ViKey> = {
  max_rounds: "tasks.reason.maxRounds", max_minutes: "tasks.reason.maxMinutes", max_tokens: "tasks.reason.maxTokens",
  user: "tasks.reason.user", app_closed: "tasks.reason.appClosed",
};

/** Why a task ended, for people; null when it simply finished. */
export function reasonText(reason: string | null): string | null {
  if (!reason || reason === "end_turn" || reason === "stop_sequence") return null;
  if (Object.hasOwn(REASONS, reason)) return t(REASONS[reason]);
  // "error:" also carries stop reasons of the API, such as "refusal", which have no text of their own.
  if (reason.startsWith("error:E_")) return errorText(reason.slice("error:".length) as CommandError["code"]);
  return t("chat.stopReason", { reason });
}

/** Text for the `detail` markers of the backend; null for any other error. */
export function knownTaskError(e: CommandError): string | null {
  if (e.detail === "workspace_not_allowed") return t("tasks.error.workspace");
  if (e.detail === "task_backend_cli") return t("tasks.cliBackend");
  return null;
}

// ---- Form. The limits mirror tasks/model.rs, which is authoritative. ----

export const TEXT_MAX = { title: 120, request: 8000, doneWhen: 1000 } as const;
export const RANGES = {
  rounds: { min: 1, max: 100, def: 25 },
  minutes: { min: 1, max: 480, def: 120 },
  tokens: { min: 10_000, max: 2_000_000, def: 500_000 },
} as const;
/** Value of the model select that asks for a typed name. Not a valid model id, so it never collides with one. */
export const OTHER_MODEL = "?other";

export interface TaskDraft {
  title: string; request: string; doneWhen: string;
  workspace: string;             // "" = not chosen yet
  model: string;                 // "" = default of Settings, a preset, or OTHER_MODEL
  customModel: string;
  skill: string;                 // "" = none
  permission: TaskPermission;
  rounds: string; minutes: string; tokens: string;
}
export type TaskField = "title" | "request" | "doneWhen" | "workspace" | "customModel" | "rounds" | "minutes" | "tokens";
export type TaskFormErrors = Partial<Record<TaskField, string>>;

export function toDraft(task: TaskRecord | null, roots: string[]): TaskDraft {
  const model = task?.model ?? "";
  const listed = model === "" || (MODEL_PRESETS as readonly string[]).includes(model);
  return {
    title: task?.title ?? "", request: task?.request ?? "", doneWhen: task?.doneWhen ?? "",
    workspace: task?.workspace ?? (roots.length === 1 ? roots[0] : ""),
    model: listed ? model : OTHER_MODEL, customModel: listed ? "" : model,
    skill: task?.skill ?? "", permission: task?.permission ?? "edit",
    rounds: String(task?.limits.maxRounds ?? RANGES.rounds.def),
    minutes: String(task?.limits.maxMinutes ?? RANGES.minutes.def),
    tokens: String(task?.limits.maxTokens ?? RANGES.tokens.def),
  };
}

/** Characters as Rust counts them. */
const length = (s: string) => [...s.trim()].length;

export function validateTask(d: TaskDraft, roots: string[]): TaskFormErrors {
  const errors: TaskFormErrors = {};
  if (length(d.title) === 0) errors.title = t("tasks.invalid.title");
  if (length(d.request) === 0) errors.request = t("tasks.invalid.request");
  for (const k of ["title", "request", "doneWhen"] as const) {
    const n = length(d[k]);
    if (n > TEXT_MAX[k]) errors[k] = t("tasks.invalid.tooLong", { n, max: TEXT_MAX[k] });
  }
  if (d.workspace === "") errors.workspace = t("tasks.invalid.workspace");
  else if (!roots.includes(d.workspace)) errors.workspace = t("tasks.error.workspace");
  if (d.model === OTHER_MODEL && !isModelId(d.customModel.trim())) errors.customModel = t("composer.badModel");
  for (const k of ["rounds", "minutes", "tokens"] as const) {
    const { min, max } = RANGES[k];
    const n = Number(d[k]);
    if (!/^\d+$/.test(d[k].trim()) || n < min || n > max) errors[k] = t("tasks.invalid.range", { min, max });
  }
  return errors;
}

export function toInput(d: TaskDraft, id: string | null): TaskInput {
  return {
    id, title: d.title.trim(), request: d.request.trim(), doneWhen: d.doneWhen.trim() || null,
    workspace: d.workspace, model: (d.model === OTHER_MODEL ? d.customModel.trim() : d.model) || null,
    skill: d.skill || null, permission: d.permission,
    limits: { maxRounds: Number(d.rounds), maxMinutes: Number(d.minutes), maxTokens: Number(d.tokens) },
  };
}
