// Pure logic of the background tasks screen: list updates, columns, filters and the form's checks.
import type { BranchMode, AgentApprovalEvent, AgentQuestionEvent, CommandError, Provider, TaskInput, TaskPermission, TaskRecord, TaskStatus, TaskUpdateEvent, TaskWaiting } from "../api/types";
import { errorText, t, type ViKey } from "../i18n/vi";
import type { AgentEventAction, ChatItem } from "./agent";
import { baseName, isModelIdFor, MODEL_PRESETS } from "./composerOptions";

// ---- List ----

/** The record after a `task:update`; fields the event does not carry stay as they are. */
export function patchTask(task: TaskRecord, ev: TaskUpdateEvent): TaskRecord {
  return {
    ...task,
    status: ev.status,
    waiting: ev.status === "waiting" ? (ev.waiting ?? task.waiting) : null,
    rounds: ev.rounds, tokensIn: ev.tokensIn, tokensOut: ev.tokensOut,
    cacheRead: ev.cacheRead ?? 0, cacheCreated: ev.cacheCreated ?? 0,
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
  // One reply hit the model's output limit; unlike "max_tokens" this is not the budget of the task.
  "error:max_tokens": "tasks.reason.replyCut",
  "error:context_limit": "tasks.reason.contextLimit", "error:internal": "tasks.reason.internal",
  "error:task_cli_no_shell": "tasks.error.cliNoShell",
  "error:cli_usage_limit": "tasks.reason.cliLimit",
};
/** Codes whose usual text is about the API key. The record does not say which backend ran, so these leave it open. */
const CLI_REASONS: Record<string, ViKey> = { "error:E_AUTH": "tasks.reason.cliAuth", "error:E_CONFIG": "tasks.reason.cliConfig" };

/** Why a task ended, for people; null when it simply finished. `cli`: the backend is the Claude Code CLI now. */
export function reasonText(reason: string | null, cli = false): string | null {
  if (!reason || reason === "end_turn" || reason === "stop_sequence") return null;
  if (cli && Object.hasOwn(CLI_REASONS, reason)) return t(CLI_REASONS[reason]);
  if (Object.hasOwn(REASONS, reason)) return t(REASONS[reason]);
  // "error:" also carries stop reasons of the API, such as "refusal", which have no text of their own.
  if (reason.startsWith("error:E_")) return errorText(reason.slice("error:".length) as CommandError["code"]);
  return t("chat.stopReason", { reason });
}

/** Text for the `detail` markers of the backend; null for any other error. */
export function knownTaskError(e: CommandError): string | null {
  if (e.detail === "workspace_not_allowed") return t("tasks.error.workspace");
  if (e.detail === "task_cli_no_shell") return t("tasks.error.cliNoShell");
  return null;
}

// ---- Detail ----

/** Levels that include shell commands. */
export const runsCommands = (p: TaskPermission): boolean => p === "edit_and_run" || p === "run_ask_once" || p === "run_auto";

export const PERMISSION_LABEL: Record<TaskPermission, ViKey> = {
  read_only: "tasks.permission.readOnly", edit: "tasks.permission.edit", edit_and_run: "tasks.permission.editAndRun",
  run_ask_once: "tasks.permission.askOnce", run_auto: "tasks.permission.auto",
};

/** The card a waiting task shows, as the event that opened it; null when the backend could not keep it (too large). */
export function waitingAction(waiting: TaskWaiting | null): AgentEventAction | null {
  if (!waiting?.event) return null;
  return waiting.kind === "question"
    ? { type: "question", event: waiting.event as AgentQuestionEvent }
    : { type: "approval", event: waiting.event as AgentApprovalEvent };
}

export function elapsedText(from: string | null, to: string | null, now: number): string | null {
  const start = Date.parse(from ?? "");
  const end = to === null ? now : Date.parse(to);
  if (Number.isNaN(start) || Number.isNaN(end)) return null;
  const m = Math.floor(Math.max(0, end - start) / 60_000);
  if (m < 1) return t("tasks.detail.underMinute");
  return m < 60 ? t("tasks.detail.minutes", { m }) : t("tasks.detail.hours", { h: Math.floor(m / 60), m: m % 60 });
}

/** The write tools and their path field: the app's own, and those of the Claude Code CLI. */
const WRITE_TOOLS = new Map([
  ["write_file", "path"], ["edit_file", "path"], ["multi_edit", "path"], ["doc_edit", "path"], ["sheet_edit", "path"], ["pptx_edit", "path"], ["Edit", "file_path"], ["Write", "file_path"],
]);

/** Files the successful write calls of a session name, relative to the task's folder where they are inside it. */
export function changedFiles(items: ChatItem[], workspace: string): string[] {
  const root = `${workspace.replace(/\\/g, "/").replace(/\/+$/, "")}/`;
  const files = new Set<string>();
  for (const it of items) {
    if (it.kind !== "tool" || it.phase !== "done" || it.isError) continue;
    const key = WRITE_TOOLS.get(it.name);
    const path = key && (it.input as Record<string, unknown> | null)?.[key];
    if (typeof path !== "string" || path === "") continue;
    const p = path.replace(/\\/g, "/");
    files.add((p.startsWith(root) ? p.slice(root.length) : p).replace(/^(\.\/)+/, ""));
  }
  return [...files];
}

// ---- assign_task card ----

export interface AssignedTaskView {
  title: string; workspace: string; permission: TaskPermission;
  maxRounds: number; maxMinutes: number; maxTokens: number;
  model: string | null; skill: string | null; request: string; doneWhen: string | null;
}

/**
 * Reads the approval text of `assign_task` (`card_detail` in tasks/assign.rs). Strict: null unless every line is
 * understood, so that the caller shows the text itself rather than a list with something missing.
 */
export function parseAssignDetail(detail: string): AssignedTaskView[] | null {
  const lines = detail.split("\n");
  const out: AssignedTaskView[] = [];
  let at = 0;
  const take = (re: RegExp): RegExpExecArray | null => {
    const m = at < lines.length ? re.exec(lines[at]) : null;
    if (m) at++;
    return m;
  };
  // Free text: every line is marked with "   | " by the backend, so it cannot pose as a field.
  const quoted = (): string => {
    const text: string[] = [];
    for (let m = take(/^ {3}\|(?: ([^]*))?$/); m; m = take(/^ {3}\|(?: ([^]*))?$/)) text.push(m[1] ?? "");
    return text.join("\n");
  };
  while (at < lines.length) {
    const title = take(/^(\d+)\. ([^]+)$/);
    const workspace = take(/^ {3}workspace: ([^]+)$/);
    const permission = take(/^ {3}permission: (read_only|edit_and_run|edit) \([^]*\)$/);
    const limits = take(/^ {3}limits: (\d+) rounds, (\d+) minutes, (\d+) tokens$/);
    const model = take(/^ {3}model: ([^]+)$/);
    const skill = take(/^ {3}skill: ([^]+)$/);
    if (!title || Number(title[1]) !== out.length + 1 || !workspace || !permission || !limits || !take(/^ {3}request:$/)) return null;
    const request = quoted();
    const doneWhen = take(/^ {3}done when:$/) ? quoted() : null;
    out.push({
      title: title[2], workspace: workspace[1], permission: permission[1] as TaskPermission,
      maxRounds: Number(limits[1]), maxMinutes: Number(limits[2]), maxTokens: Number(limits[3]),
      model: model?.[1] ?? null, skill: skill?.[1] ?? null, request, doneWhen,
    });
    if (at < lines.length && !take(/^$/)) return null;
  }
  return out.length > 0 ? out : null;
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
  branchMode: BranchMode;
  rounds: string; minutes: string; tokens: string;
}
export type TaskField = "title" | "request" | "doneWhen" | "workspace" | "customModel" | "permission" | "rounds" | "minutes" | "tokens";
export type TaskFormErrors = Partial<Record<TaskField, string>>;

export function toDraft(task: TaskRecord | null, roots: string[], presets: readonly string[] = MODEL_PRESETS): TaskDraft {
  const model = task?.model ?? "";
  const listed = model === "" || presets.includes(model);
  return {
    title: task?.title ?? "", request: task?.request ?? "", doneWhen: task?.doneWhen ?? "",
    workspace: task?.workspace ?? (roots.length === 1 ? roots[0] : ""),
    model: listed ? model : OTHER_MODEL, customModel: listed ? "" : model,
    skill: task?.skill ?? "", permission: task?.permission ?? "edit", branchMode: task?.branchMode ?? "current",
    rounds: String(task?.limits.maxRounds ?? RANGES.rounds.def),
    minutes: String(task?.limits.maxMinutes ?? RANGES.minutes.def),
    tokens: String(task?.limits.maxTokens ?? RANGES.tokens.def),
  };
}

/** Characters as Rust counts them. */
const length = (s: string) => [...s.trim()].length;

/** With the CLI only the time limit counts (it has no round limit and reports usage at the end); `noShell`: it
 * cannot run commands either (shell off or sandbox on). */
export function validateTask(d: TaskDraft, roots: string[], cli = false, provider: Provider = "anthropic", noShell = false): TaskFormErrors {
  const errors: TaskFormErrors = {};
  if (length(d.title) === 0) errors.title = t("tasks.invalid.title");
  if (length(d.request) === 0) errors.request = t("tasks.invalid.request");
  for (const k of ["title", "request", "doneWhen"] as const) {
    const n = length(d[k]);
    if (n > TEXT_MAX[k]) errors[k] = t("tasks.invalid.tooLong", { n, max: TEXT_MAX[k] });
  }
  if (d.workspace === "") errors.workspace = t("tasks.invalid.workspace");
  else if (!roots.includes(d.workspace)) errors.workspace = t("tasks.error.workspace");
  if (d.model === OTHER_MODEL && !isModelIdFor(provider, d.customModel.trim())) {
    errors.customModel = t(provider === "fpt" ? "composer.badModelFpt" : "composer.badModel");
  }
  if (cli && noShell && runsCommands(d.permission)) errors.permission = t("tasks.invalid.cliNoShell");
  for (const k of cli ? (["minutes"] as const) : (["rounds", "minutes", "tokens"] as const)) {
    const { min, max } = RANGES[k];
    const n = Number(d[k]);
    if (!/^\d+$/.test(d[k].trim()) || n < min || n > max) errors[k] = t("tasks.invalid.range", { min, max });
  }
  return errors;
}

export function toInput(d: TaskDraft, id: string | null, cli = false): TaskInput {
  return {
    id, title: d.title.trim(), request: d.request.trim(), doneWhen: d.doneWhen.trim() || null,
    workspace: d.workspace, model: (d.model === OTHER_MODEL ? d.customModel.trim() : d.model) || null,
    skill: d.skill || null, permission: d.permission,
    branchMode: d.permission === "read_only" ? "current" : d.branchMode,
    limits: {
      maxRounds: cli ? RANGES.rounds.def : Number(d.rounds),
      maxMinutes: Number(d.minutes),
      maxTokens: cli ? RANGES.tokens.def : Number(d.tokens),
    },
  };
}
