import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { settingsGet, settingsSave, skillsList, taskSave, taskSubmit, workspacePick, workspaceRepos } from "../api/commands";
import type { AppSettings, CommandError, TaskPermission, TaskRecord } from "../api/types";
import { useLoad } from "../hooks/useLoad";
import type { TasksStore } from "../hooks/useTasks";
import { t, toCommandError, type ViKey } from "../i18n/vi";
import { baseName, defaultModelOf, modelPresets, modelProvider } from "../state/composerOptions";
import { addRoot } from "../state/settings";
import { knownTaskError, OTHER_MODEL, RANGES, runsCommands, toDraft, toInput, validateTask, type TaskDraft, type TaskField } from "../state/tasks";
import { ErrorPanel } from "./ErrorPanel";
import { GrowingTextarea } from "./GrowingTextarea";

const PERMISSIONS: { value: TaskPermission; label: ViKey; note: ViKey }[] = [
  { value: "read_only", label: "tasks.permission.readOnly", note: "tasks.permission.readOnlyNote" },
  { value: "edit", label: "tasks.permission.edit", note: "tasks.permission.editNote" },
  { value: "edit_and_run", label: "tasks.permission.editAndRun", note: "tasks.permission.editAndRunNote" },
  { value: "run_ask_once", label: "tasks.permission.askOnce", note: "tasks.permission.askOnceNote" },
  { value: "run_auto", label: "tasks.permission.auto", note: "tasks.permission.autoNote" },
];
/** The CLI cannot run commands with the shell off or the sandbox on. */
const NO_SHELL: { note: ViKey; disabled: boolean } = { note: "tasks.permission.runCliNote", disabled: true };
const LIMIT_FIELDS: { field: "rounds" | "minutes" | "tokens"; label: ViKey }[] = [
  { field: "rounds", label: "tasks.form.rounds" },
  { field: "minutes", label: "tasks.form.minutes" },
  { field: "tokens", label: "tasks.form.tokens" },
];

/** An error of a task command; the ones the user can fix say how. */
export function TaskError({ error, note }: { error: CommandError; note?: string }) {
  const known = knownTaskError(error);
  return (
    <>
      {known ? <div className="panel panel-error" role="alert"><p className="panel-title">{known}</p></div> : <ErrorPanel error={error} />}
      {note && <p className="muted">{note}</p>}
    </>
  );
}

/** New task, or an existing draft. Assigning saves the draft first, then queues it. */
/** An enabled preToolUse hook sees the shell commands. */
const guardsCommands = (s: AppSettings) =>
  (s.hooks ?? []).some((h) => h.enabled && h.event === "preToolUse" && h.matcher.split("|").some((m) => ["*", "run_command"].includes(m.trim())));

export function TaskForm({ initial, settings, onSettings, run, onDone, onCancel }: {
  initial: TaskRecord | null;
  settings: AppSettings;
  onSettings: (s: AppSettings) => void;
  run: TasksStore["run"];
  onDone: (result: "saved" | "assigned") => void;
  onCancel: () => void;
}) {
  const uid = useId();
  const roots = settings.allowedRoots;
  const cli = settings.backend === "claudeCode";
  const noShell = cli && (!settings.shellEnabled || settings.shellSandbox);
  const provider = modelProvider(settings);
  const [d, setD] = useState<TaskDraft>(() => toDraft(initial, roots, modelPresets(settings)));
  const [id, setId] = useState<string | null>(initial?.id ?? null);
  const [tried, setTried] = useState(0);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [error, setError] = useState<CommandError | null>(null);
  const [pickError, setPickError] = useState<CommandError | null>(null);
  const skills = useLoad(skillsList, []);
  const repoList = useLoad(workspaceRepos, [roots.join("\n")]);
  const repos = repoList.data ?? [];
  const chosenRepo = repos.find((r) => r.path === d.workspace) ?? null;
  const formRef = useRef<HTMLFormElement>(null);
  const errors = tried > 0 ? validateTask(d, roots, cli, provider, noShell) : {};
  const latest = useRef(settings);
  latest.current = settings;

  const set = (p: Partial<TaskDraft>) => { setD((x) => ({ ...x, ...p })); setError(null); };

  // The buttons are always in reach, the field they refuse may not be: go to the first one.
  useEffect(() => {
    if (tried > 0) formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
  }, [tried]);

  const save = async (assign: boolean) => {
    if (busyRef.current) return;
    setError(null);
    if (Object.keys(validateTask(d, roots, cli, provider, noShell)).length > 0) {
      setTried((n) => n + 1);
      return;
    }
    busyRef.current = true;
    setBusy(true);
    try {
      const saved = await run(() => taskSave(toInput(d, id, cli)));
      setId(saved.id); // a second try updates this draft instead of adding another
      if (assign) await run(() => taskSubmit(saved.id));
      onDone(assign ? "assigned" : "saved");
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  const addFolder = async () => {
    if (busyRef.current) return; // one native dialog at a time
    busyRef.current = true;
    setBusy(true);
    setPickError(null);
    try {
      const picked = await workspacePick();
      if (picked !== null) {
        // The owner of the settings saves whole objects, so it must learn about the new folder.
        onSettings(await settingsGet().catch(() => addRoot(latest.current, picked)));
        set({ workspace: picked });
      }
    } catch (e) {
      setPickError(toCommandError(e));
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  /** A repository is a working folder: when it lies below an allowed folder it is added to the list (no new access). */
  const pickRepo = async (path: string) => {
    if (path === "" || busyRef.current) return;
    setPickError(null);
    if (roots.includes(path)) {
      set({ workspace: path });
      return;
    }
    busyRef.current = true;
    setBusy(true);
    try {
      const saved = await settingsSave(addRoot(latest.current, path));
      onSettings(saved);
      set({ workspace: path });
    } catch (e) {
      setPickError(toCommandError(e));
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  /** Label, control and error of one field; the control gets the ids that tie them together. */
  const field = (
    name: TaskField, label: ViKey, control: (props: { id: string; "aria-invalid": boolean; "aria-describedby"?: string }) => ReactNode, hint?: ViKey,
  ) => {
    const cid = `${uid}-${name}`;
    const message = errors[name];
    const described = [hint && `${cid}-hint`, message && `${cid}-err`].filter(Boolean).join(" ");
    return (
      <div className="field">
        <label htmlFor={cid}>{t(label)}</label>
        {control({ id: cid, "aria-invalid": message !== undefined, "aria-describedby": described || undefined })}
        {hint && <p id={`${cid}-hint`} className="muted tform-hint">{t(hint, name in RANGES ? RANGES[name as keyof typeof RANGES] : undefined)}</p>}
        {message && <p id={`${cid}-err`} className="field-error">{message}</p>}
      </div>
    );
  };

  const skillNames = (skills.data ?? []).map((s) => s.name);
  const workspaceGone = d.workspace !== "" && !roots.includes(d.workspace);

  return (
    <form ref={formRef} className="tform" aria-label={t("tasks.form.label")} noValidate onSubmit={(e) => e.preventDefault()}>
      <div className="md-pane panel tform-pane" role="group" aria-label={t("tasks.form.pane")} tabIndex={0} data-page-scroll>
        <div className="tform-main">
          {field("title", "tasks.form.title", (p) => (
            <input {...p} type="text" autoFocus autoComplete="off" value={d.title} onChange={(e) => set({ title: e.target.value })} />
          ))}
          {field("request", "tasks.form.request", (p) => (
            <GrowingTextarea {...p} className="tform-request" value={d.request} onChange={(e) => set({ request: e.target.value })} />
          ), "tasks.form.requestHint")}
          {field("doneWhen", "tasks.form.doneWhen", (p) => (
            <GrowingTextarea {...p} rows={2} value={d.doneWhen} onChange={(e) => set({ doneWhen: e.target.value })} />
          ))}
          {field("workspace", "composer.folder", (p) => (
            <div className="tform-folder">
              <select {...p} value={d.workspace} onChange={(e) => set({ workspace: e.target.value })}>
                {/* One folder must be chosen: there is no "all folders" here. */}
                <option value="" disabled>{t("composer.chooseFolder")}</option>
                {workspaceGone && <option value={d.workspace} disabled>{d.workspace}</option>}
                {roots.map((r) => <option key={r} value={r}>{`${baseName(r)} (${r})`}</option>)}
              </select>
              <button type="button" className="btn" disabled={busy} onClick={() => void addFolder()}>{t("composer.addFolder")}</button>
            </div>
          ))}
          {repos.length > 0 && (
            <div className="field">
              <label htmlFor={`${uid}-repo`}>{t("tasks.repo.label")}</label>
              <select id={`${uid}-repo`} value={chosenRepo?.path ?? ""} disabled={busy} aria-describedby={`${uid}-repo-hint`}
                onChange={(e) => void pickRepo(e.target.value)}>
                <option value="">{t("tasks.repo.none")}</option>
                {repos.map((r) => (
                  <option key={r.path} value={r.path} title={r.path}>
                    {t("tasks.repo.option", { name: r.name, branch: r.branch ?? t("tasks.repo.detached") })}
                    {r.changes > 0 ? ` · ${t("tasks.repo.changes", { n: r.changes })}` : ""}
                  </option>
                ))}
              </select>
              <p id={`${uid}-repo-hint`} className="muted tform-hint">{t("tasks.repo.hint")}</p>
              {chosenRepo && (
                <fieldset className="tform-branch">
                  <legend>{t("tasks.branch.legend")}</legend>
                  <label className="tform-choice">
                    <input type="radio" name={`${uid}-branch`} checked={d.branchMode === "current" || d.permission === "read_only"}
                      onChange={() => set({ branchMode: "current" })} />
                    <span><strong>{t("tasks.branch.current", { branch: chosenRepo.branch ?? t("tasks.repo.detached") })}</strong></span>
                  </label>
                  {(["new", "worktree"] as const).map((mode) => (
                    <label key={mode} className={`tform-choice${d.permission === "read_only" ? " tform-choice-off" : ""}`}>
                      <input type="radio" name={`${uid}-branch`} checked={d.branchMode === mode && d.permission !== "read_only"}
                        disabled={d.permission === "read_only"} onChange={() => set({ branchMode: mode })} />
                      <span>
                        <strong>{t(mode === "new" ? "tasks.branch.new" : "tasks.branch.worktree")}</strong>
                        <span className="muted">{t(mode === "new" ? "tasks.branch.newNote" : "tasks.branch.worktreeNote")}</span>
                      </span>
                    </label>
                  ))}
                  {chosenRepo.changes > 0 && <p className="notice notice-warn">{t("tasks.repo.dirty", { n: chosenRepo.changes })}</p>}
                </fieldset>
              )}
            </div>
          )}
          {pickError && (
            <div className="field" role="alert">
              <p className="field-error">{t("composer.pickFailed")}</p>
              {pickError.message && <p className="muted">{pickError.message}</p>}
            </div>
          )}
          <div className="tform-row">
            <div className="field">
              <label htmlFor={`${uid}-model`}>{t("composer.model")}</label>
              <select id={`${uid}-model`} value={d.model} onChange={(e) => set({ model: e.target.value })}>
                <option value="">{cli ? t("tasks.form.cliModel") : t("composer.defaultModel", { model: defaultModelOf(settings) })}</option>
                {modelPresets(settings).map((m) => <option key={m} value={m}>{m}</option>)}
                <option value={OTHER_MODEL}>{t("composer.otherModel")}</option>
              </select>
            </div>
            <div className="field">
              <label htmlFor={`${uid}-skill`}>{t("tasks.form.skill")}</label>
              <select
                id={`${uid}-skill`} value={d.skill}
                onChange={(e) => set({ skill: e.target.value })}
              >
                <option value="">{t("tasks.form.noSkill")}</option>
                {d.skill !== "" && !skillNames.includes(d.skill) && <option value={d.skill}>{d.skill}</option>}
                {skillNames.map((n) => <option key={n} value={n}>{n}</option>)}
              </select>
              {skills.status === "error" && <p className="field-error" role="alert">{t("tasks.form.skillsFailed")}</p>}
            </div>
          </div>
          {d.model === OTHER_MODEL && field("customModel", "composer.customModel", (p) => (
            <input {...p} type="text" autoComplete="off" spellCheck={false} value={d.customModel} onChange={(e) => set({ customModel: e.target.value })} />
          ))}
        </div>
        <div className="tform-side">
          {/* A draft may hold a level the CLI refuses. It is not changed silently. */}
          <fieldset
            role="radiogroup" tabIndex={-1} aria-invalid={errors.permission !== undefined}
            aria-describedby={errors.permission && `${uid}-permission-err`}
          >
            <legend>{t("tasks.form.permission")}</legend>
            {PERMISSIONS.map((p) => ({ ...p, disabled: false, ...(noShell && runsCommands(p.value) && NO_SHELL) })).map(({ value, label, note, disabled }) => (
              <label key={value} className={`tform-choice${disabled ? " tform-choice-off" : ""}`}>
                <input
                  type="radio" name={`${uid}-permission`} checked={d.permission === value} disabled={disabled}
                  aria-labelledby={`${uid}-${value}`} aria-describedby={`${uid}-${value}-note`}
                  onChange={() => set({ permission: value })}
                />
                <span>
                  <strong id={`${uid}-${value}`}>{t(label)}</strong>
                  <span id={`${uid}-${value}-note`} className="muted">{t(note)}</span>
                </span>
              </label>
            ))}
            {errors.permission && <p id={`${uid}-permission-err`} className="field-error">{errors.permission}</p>}
            <div role="status">
              {!noShell && runsCommands(d.permission) && <p className="notice notice-warn">{t("tasks.permission.runWarning")}</p>}
              {!noShell && (d.permission === "run_ask_once" || d.permission === "run_auto") && <p className="notice notice-warn">{t("tasks.permission.autoWarning")}</p>}
              {!noShell && (d.permission === "run_ask_once" || d.permission === "run_auto") && !guardsCommands(settings) && <p className="notice notice-warn">{t("tasks.permission.noHook")}</p>}
            </div>
          </fieldset>
          <fieldset>
            <legend>{t("tasks.form.limits")}</legend>
            {LIMIT_FIELDS.map(({ field: name, label }) => {
              const off = cli && name !== "minutes"; // shows the default, which is what is saved
              return (
                <div key={name}>
                  {field(name, label, (p) => (
                    <input
                      {...p} type="text" inputMode="numeric" autoComplete="off" disabled={off}
                      value={off ? RANGES[name].def : d[name]} onChange={(e) => set({ [name]: e.target.value })}
                    />
                  ), off ? "tasks.form.limitCli" : "tasks.form.range")}
                </div>
              );
            })}
          </fieldset>
        </div>
      </div>
      <div className="tform-foot">
        {cli && <p id={`${uid}-cli`} className="notice notice-warn">{t("tasks.cliNotice")}</p>}
        {error && <TaskError error={error} note={id !== null && id !== initial?.id ? t("tasks.form.keptDraft") : undefined} />}
        {Object.keys(errors).length > 0 && <p className="field-error" role="alert">{t("tasks.form.fixErrors")}</p>}
        <div className="tform-bar">
          <p className="muted">{d.workspace !== "" && !workspaceGone && t("tasks.form.scope", { folder: baseName(d.workspace) })}</p>
          <button type="button" className="btn" disabled={busy} onClick={onCancel}>{t("common.cancel")}</button>
          <button type="button" className="btn" disabled={busy} onClick={() => void save(false)}>{t("tasks.form.saveDraft")}</button>
          <button
            type="button" className="btn btn-primary" disabled={busy}
            aria-describedby={cli ? `${uid}-cli` : undefined} onClick={() => void save(true)}
          >
            {t("tasks.form.assign")}
          </button>
        </div>
      </div>
    </form>
  );
}
