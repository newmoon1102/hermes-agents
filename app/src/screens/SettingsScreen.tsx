import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { cliCheck, secretClear, secretSet, secretStatus, settingsGet, settingsSave, storageInfo } from "../api/commands";
import type { StorageArea, AppSettings, Backend, CliCheck, CliMode, CommandError, HookEvent, HookRule, Provider, SandboxEngine, SecretSlotName, SecretStatus, Theme } from "../api/types";
import { ErrorPanel } from "../components/ErrorPanel";
import { MasterDetail } from "../components/MasterDetail";
import { Loading } from "../components/Loading";
import { useNotifyDenied } from "../hooks/useTasks";
import { t, toCommandError, type ViKey } from "../i18n/vi";
import { FPT_MODELS, MODEL_PRESETS } from "../state/composerOptions";
import { storageSizeText } from "../state/attachments";
import { sectionOfError, sectionsWithErrors, sectionSummary, SETTINGS_GROUPS, type SectionId } from "../state/settingsSections";
import { addHook, addRoot, HOOK_COMMAND_MAX, HOOKS_MAX, LIMITS, validHook, removeRoot, validateSettings, type FieldErrors } from "../state/settings";

interface Props {
  onSaved: (s: AppSettings) => void;
}

function Field({ label, error, params, children, id }: {
  label: string; error?: ViKey; params?: Record<string, number>; children: ReactNode; id: string;
}) {
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      {children}
      {error && <p className="field-error" id={`${id}-err`}>{t(error, params)}</p>}
    </div>
  );
}

function SecretField({
  slot, label, status, onChanged, onError,
}: {
  slot: SecretSlotName; label: string; status: SecretStatus | null;
  onChanged: (s: SecretStatus) => void; onError: (e: CommandError) => void;
}) {
  const id = useId();
  const [value, setValue] = useState("");
  const info = status?.[slot];
  const state = info ? t(`settings.secret.${info.storage}`) : t("common.unknown");
  const store = () =>
    void secretSet(slot, value).then(
      (s) => { setValue(""); onChanged(s); },
      (e: unknown) => onError(toCommandError(e)),
    );
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <div className="field-row">
        <input id={id} type="password" autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} aria-describedby={`${id}-state`}
          onKeyDown={(e) => {
            if (e.key !== "Enter") return;
            e.preventDefault(); // inside the settings form Enter would save the settings and leave the key behind
            if (value !== "") store();
          }} />
        <button
          type="button"
          className="btn"
          disabled={value === ""}
          onClick={store}
        >
          {t("settings.secret.set")}
        </button>
        <button
          type="button"
          className="btn"
          disabled={!info || info.storage !== "keychain"}
          onClick={() => void secretClear(slot).then(onChanged, (e: unknown) => onError(toCommandError(e)))}
        >
          {t("settings.secret.clear")}
        </button>
      </div>
      <p className="muted" id={`${id}-state`}>
        <span aria-hidden="true">{info && info.present ? "✓ " : "○ "}</span>
        {state}
      </p>
    </div>
  );
}

export function SettingsScreen({ onSaved }: Props) {
  const [draft, setDraft] = useState<AppSettings | null>(null);
  const [secrets, setSecrets] = useState<SecretStatus | null>(null);
  const [loadError, setLoadError] = useState<CommandError | null>(null);
  const [saveError, setSaveError] = useState<CommandError | null>(null);
  const [fieldErrors, setFieldErrors] = useState<FieldErrors>({});
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [newRoot, setNewRoot] = useState("");
  const [rootError, setRootError] = useState(false);
  const [check, setCheck] = useState<CliCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [storage, setStorage] = useState<StorageArea[] | null>(null);
  const [picked, setPicked] = useState<SectionId | null>(null);
  const [open, setOpen] = useState(false);
  const [savedCliPath, setSavedCliPath] = useState("");
  const ids = {
    model: useId(), root: useId(), shellTimeout: useId(), rounds: useId(),
    ct: useId(), ctx: useId(), idle: useId(), theme: useId(), notify: useId(), cache: useId(), cliMode: useId(), cliPath: useId(), form: useId(),
    sandbox: useId(), engine: useId(), image: useId(), provider: useId(), fptUrl: useId(), ghUrl: useId(), fptModel: useId(), fptModels: useId(), sandboxNet: useId(), memory: useId(),
  };

  const notifyDenied = useNotifyDenied(draft?.notifyTasks ?? false);
  const formRef = useRef<HTMLFormElement>(null);
  // Save is always in reach, the field it refuses may not be: go to the first one.
  useEffect(() => {
    formRef.current?.querySelector(".field:has(> .field-error[id])")?.querySelector<HTMLElement>("input, select")?.focus();
  }, [fieldErrors]);

  const load = () => {
    setLoadError(null);
    settingsGet().then((s) => { setDraft(s); setSavedCliPath(s.cliPath); }, (e: unknown) => setLoadError(toCommandError(e)));
    secretStatus().then(setSecrets, () => undefined);
    loadStorage();
  };
  const loadStorage = () => {
    storageInfo().then((a) => setStorage(Array.isArray(a) ? a : null), () => undefined);
  };
  useEffect(load, []);

  if (loadError) return <section className="screen"><h1>{t("settings.title")}</h1><ErrorPanel error={loadError} onRetry={load} /></section>;
  if (!draft) return <section className="screen"><h1>{t("settings.title")}</h1><Loading /></section>;

  const set = <K extends keyof AppSettings>(k: K, v: AppSettings[K]) => {
    setSaved(false);
    setDraft({ ...draft, [k]: v });
  };
  const num = (v: string) => (v.trim() === "" ? NaN : Number(v));
  const numValue = (n: number) => (Number.isNaN(n) ? "" : n);

  const save = async () => {
    const errs = validateSettings(draft);
    setFieldErrors(errs);
    setSaveError(null);
    setSaved(false);
    if (Object.keys(errs).length > 0) {
      // The refused field may be in a section that is not on screen: show that one.
      const first = sectionOfError(Object.keys(errs));
      if (first) { setPicked(first); setOpen(true); }
      return;
    }
    setSaving(true);
    try {
      const s = await settingsSave(draft);
      setDraft(s);
      setSavedCliPath(s.cliPath);
      setSaved(true);
      onSaved(s);
    } catch (e) {
      setSaveError(toCommandError(e));
    } finally {
      setSaving(false);
    }
  };

  const runCheck = () => {
    setChecking(true);
    setSaveError(null);
    cliCheck().then(
      (c) => { setCheck(c); setChecking(false); },
      (e: unknown) => { setCheck(null); setChecking(false); setSaveError(toCommandError(e)); },
    );
  };

  const cli = draft.backend === "claudeCode";
  const cliPathDirty = draft.cliPath !== savedCliPath;
  const fpt = draft.provider === "fpt";
  // One model field for every provider. A bad FPT model saved while Anthropic is selected still has to be shown.
  const fptField = fpt || (fieldErrors.fptModel !== undefined && fieldErrors.anthropicModel === undefined);
  const modelField = fptField ? "fptModel" : "anthropicModel";
  // A refused value must be visible, also after switching back to Anthropic.
  const showFpt = fpt || fieldErrors.fptBaseUrl !== undefined || fieldErrors.fptModel !== undefined;
  const noKey = !cli && secrets !== null && !(fpt ? secrets.fptKey : secrets.anthropicKey)?.present;
  const firstRun = noKey || draft.allowedRoots.length === 0;
  // Until one is picked, the section that a new user has to fill in first (or the model).
  const active: SectionId = picked ?? (noKey ? "secrets" : draft.allowedRoots.length === 0 ? "workspace" : "model");
  const withErrors = sectionsWithErrors(Object.keys(fieldErrors));

  return (
    <section className="screen screen-fixed" aria-labelledby="settings-title">
      <header className="screen-head"><h1 id="settings-title">{t("settings.title")}</h1></header>
      {firstRun && <p className="notice" role="status">{t("settings.firstRun", { provider: t(`settings.provider.${fpt ? "fpt" : "anthropic"}`) })}</p>}

      <MasterDetail
        open={open} onBack={() => setOpen(false)} backLabel={t("settings.nav.back")}
        listLabel={t("settings.nav.label")} detailLabel={t("settings.nav.pane")} detailKey={active}
        list={
          <>
            {SETTINGS_GROUPS.map((g) => (
              <section key={g.title} className="settings-group" aria-label={t(g.title)}>
                <h2>{t(g.title)}</h2>
                <ul className="list">
                  {g.sections.filter((id) => id !== "storage" || storage !== null).map((id) => (
                    <li key={id}>
                      <button type="button" className="list-item" aria-current={active === id ? "true" : undefined}
                        onClick={() => { setPicked(id); setOpen(true); }}>
                        <span className="settings-nav-top">
                          <strong>{t(`settings.nav.${id}` as ViKey)}</strong>
                          {withErrors.has(id) && <span className="chip chip-invalid">{t("settings.nav.hasError")}</span>}
                        </span>
                        <span className="muted">{sectionSummary(id, draft, secrets, storage)}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              </section>
            ))}
          </>
        }
        detail={
          <>
      <fieldset hidden={active !== "secrets"}>
        <legend>{t("settings.section.secrets")}</legend>
        <p className="muted">{t("settings.apiKeyHint")}</p>
        <p className="muted">{t("settings.apiKeyOnlyApi")}</p>
        <SecretField slot="anthropicKey" label={t("settings.anthropicKey")} status={secrets} onChanged={setSecrets} onError={setSaveError} />
        <p className="muted">{t("settings.fptKeyHint")}</p>
        <SecretField slot="fptKey" label={t("settings.fptKey")} status={secrets} onChanged={setSecrets} onError={setSaveError} />
        <p className="muted">{t("settings.braveKeyHint")}</p>
        <SecretField slot="braveKey" label={t("settings.braveKey")} status={secrets} onChanged={setSecrets} onError={setSaveError} />
        <p className="muted">{t("settings.githubKeyHint")}</p>
        <SecretField slot="githubKey" label={t("settings.githubKey")} status={secrets} onChanged={setSecrets} onError={setSaveError} />
      </fieldset>

      <form id={ids.form} ref={formRef} className="form" onSubmit={(e) => { e.preventDefault(); void save(); }} noValidate>
        <fieldset hidden={active !== "backend"}>
          <legend>{t("settings.section.backend")}</legend>
          <div role="radiogroup" aria-label={t("settings.backend.legend")} className="field">
            {(["api", "claudeCode"] as Backend[]).map((b) => (
              <label key={b} className="check">
                <input type="radio" name="backend" value={b} checked={draft.backend === b}
                  onChange={() => set("backend", b)} />
                {t(`settings.backend.${b}`)}
              </label>
            ))}
          </div>
          {cli && (
            <>
              <p className="notice" role="note">{t("settings.cliWarning")}</p>
              <Field id={ids.cliMode} label={t("settings.cliMode")}>
                <select id={ids.cliMode} value={draft.cliMode} onChange={(e) => set("cliMode", e.target.value as CliMode)}>
                  {(["readOnly", "acceptEdits"] as CliMode[]).map((m) => (
                    <option key={m} value={m}>{t(`settings.cliMode.${m}`)}</option>
                  ))}
                </select>
              </Field>
              <Field id={ids.cliPath} label={t("settings.cliPath")} error={fieldErrors.cliPath}>
                <input id={ids.cliPath} type="text" value={draft.cliPath} onChange={(e) => { set("cliPath", e.target.value); setCheck(null); }}
                  aria-invalid={fieldErrors.cliPath ? true : undefined} />
              </Field>
              <div className="field">
                <button type="button" className="btn" disabled={checking || cliPathDirty} onClick={runCheck}>
                  {checking ? t("settings.cliChecking") : t("settings.cliCheck")}
                </button>
                {cliPathDirty && <p className="muted">{t("settings.cliSaveFirst")}</p>}
                {check && (
                  <p role="status" className={check.found ? "muted" : "field-error"}>
                    {check.found
                      ? t("settings.cliFound", { path: check.path ?? "claude", version: check.version ?? "?" })
                      : `${t("settings.cliNotFound")}${check.message ? ` ${check.message}` : ""}`}
                  </p>
                )}
              </div>
            </>
          )}
        </fieldset>

        <fieldset hidden={active !== "model"}>
          <legend>{t("settings.section.claude")}</legend>
          <Field id={ids.provider} label={t("settings.provider")}>
            <select id={ids.provider} value={fpt ? "fpt" : "anthropic"} aria-describedby={`${ids.provider}-hint`}
              onChange={(e) => set("provider", e.target.value as Provider)}>
              {(["anthropic", "fpt"] as Provider[]).map((p) => <option key={p} value={p}>{t(`settings.provider.${p}`)}</option>)}
            </select>
            <p className="muted" id={`${ids.provider}-hint`}>{t("settings.providerHint")}</p>
          </Field>
          {showFpt && (
            <>
              <p className="muted" id={`${ids.provider}-notes`}>{t("settings.fptNotes")}:</p>
              <ul className="muted" aria-labelledby={`${ids.provider}-notes`}>
                <li>{t("settings.fptNoteData")}</li>
                <li>{t("settings.fptNoteTools")}</li>
                <li>{t("settings.fptNoteMissing")}</li>
                <li>{t("settings.fptNoteContext")}</li>
              </ul>
              <Field id={ids.fptUrl} label={t("settings.fptBaseUrl")} error={fieldErrors.fptBaseUrl}>
                <input id={ids.fptUrl} type="url" autoComplete="off" spellCheck={false} value={draft.fptBaseUrl}
                  onChange={(e) => set("fptBaseUrl", e.target.value)}
                  aria-describedby={fieldErrors.fptBaseUrl ? `${ids.fptUrl}-hint ${ids.fptUrl}-err` : `${ids.fptUrl}-hint`}
                  aria-invalid={fieldErrors.fptBaseUrl ? true : undefined} />
                <p className="muted" id={`${ids.fptUrl}-hint`}>{t("settings.fptBaseUrlHint")}</p>
              </Field>
            </>
          )}
          <Field id={ids.model} label={t("settings.model")} error={fieldErrors[modelField]}>
            <input id={ids.model} type="text" list={ids.fptModels} autoComplete="off" spellCheck={false} value={draft[modelField]}
              onChange={(e) => set(modelField, e.target.value)}
              aria-describedby={fieldErrors[modelField] ? `${ids.model}-hint ${ids.model}-err` : `${ids.model}-hint`}
              aria-invalid={fieldErrors[modelField] ? true : undefined} />
            <datalist id={ids.fptModels}>{(fptField ? FPT_MODELS : MODEL_PRESETS).map((m) => <option key={m} value={m} />)}</datalist>
            <p className="muted" id={`${ids.model}-hint`}>{t(fptField ? "settings.fptModelHint" : "settings.anthropicModelHint")}</p>
          </Field>
        </fieldset>

        <fieldset hidden={active !== "workspace"}>
          <legend>{t("settings.section.workspace")}</legend>
          <div className="field">
            <span id={`${ids.root}-label`} className="label">{t("settings.allowedRoots")}</span>
            <p className="muted">{t("settings.allowedRootsHint")}</p>
            <ul className="list" aria-labelledby={`${ids.root}-label`}>
              {draft.allowedRoots.map((r) => (
                <li key={r} className="field-row">
                  <code className="path">{r}</code>
                  <button type="button" className="btn" onClick={() => { setSaved(false); setDraft(removeRoot(draft, r)); }}>
                    {t("common.remove")}
                  </button>
                </li>
              ))}
            </ul>
            <div className="field-row">
              <label htmlFor={ids.root} className="visually-hidden">{t("settings.allowedRootsNew")}</label>
              <input id={ids.root} type="text" placeholder={t("settings.allowedRootsNew")} value={newRoot}
                onChange={(e) => { setNewRoot(e.target.value); setRootError(false); }} />
              <button type="button" className="btn"
                onClick={() => {
                  if (newRoot.trim() === "") { setRootError(true); return; }
                  setSaved(false);
                  setDraft(addRoot(draft, newRoot));
                  setNewRoot("");
                }}>
                {t("common.add")}
              </button>
            </div>
            {rootError && <p className="field-error">{t("settings.invalidRoot")}</p>}
          </div>
        </fieldset>

        <fieldset hidden={active !== "tools"}>
          <legend>{t("settings.section.tools")}</legend>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.shellEnabled} onChange={(e) => set("shellEnabled", e.target.checked)} />
              {t("settings.shellEnabled")}
            </label>
          </div>
          <Field id={ids.shellTimeout} label={t("settings.shellTimeout")} error={fieldErrors.shellTimeoutSecs} params={LIMITS.shellTimeoutSecs}>
            <input id={ids.shellTimeout} type="number" min={LIMITS.shellTimeoutSecs.min} max={LIMITS.shellTimeoutSecs.max}
              value={numValue(draft.shellTimeoutSecs)} onChange={(e) => set("shellTimeoutSecs", num(e.target.value))} />
          </Field>
          <Field id={ids.rounds} label={t("settings.maxToolRounds")} error={fieldErrors.maxToolRounds} params={LIMITS.maxToolRounds}>
            <input id={ids.rounds} type="number" min={LIMITS.maxToolRounds.min} max={LIMITS.maxToolRounds.max}
              value={numValue(draft.maxToolRounds)} onChange={(e) => set("maxToolRounds", num(e.target.value))} />
          </Field>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.webFetchEnabled} onChange={(e) => set("webFetchEnabled", e.target.checked)} />
              {t("settings.webFetchEnabled")}
            </label>
          </div>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.webSearchEnabled} onChange={(e) => set("webSearchEnabled", e.target.checked)} />
              {t("settings.webSearchEnabled")}
            </label>
            <p className="muted">{t("settings.webSearchNote")}</p>
          </div>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.githubMcpEnabled} onChange={(e) => set("githubMcpEnabled", e.target.checked)} />
              {t("settings.githubMcpEnabled")}
            </label>
            <p className="muted">{t("settings.githubMcpNote")}</p>
            {draft.githubMcpEnabled && (
              <>
                <label className="check">
                  <input type="checkbox" checked={draft.githubMcpWrites} onChange={(e) => set("githubMcpWrites", e.target.checked)} />
                  {t("settings.githubMcpWrites")}
                </label>
                <label htmlFor={ids.ghUrl}>{t("settings.githubMcpUrl")}</label>
                <input id={ids.ghUrl} type="url" autoComplete="off" spellCheck={false} value={draft.githubMcpUrl}
                  onChange={(e) => set("githubMcpUrl", e.target.value)} />
              </>
            )}
          </div>
          <Field id={ids.ctx} label={t("settings.contextBudget")} error={fieldErrors.contextBudgetTokens} params={LIMITS.contextBudgetTokens}>
            <input id={ids.ctx} type="number" min={LIMITS.contextBudgetTokens.min} max={LIMITS.contextBudgetTokens.max}
              value={numValue(draft.contextBudgetTokens)} onChange={(e) => set("contextBudgetTokens", num(e.target.value))}
              aria-describedby={`${ids.ctx}-hint`} aria-invalid={fieldErrors.contextBudgetTokens ? true : undefined} />
            <p className="muted" id={`${ids.ctx}-hint`}>{t("settings.contextBudgetHint")}</p>
          </Field>
        </fieldset>

        <fieldset data-testid="hooks-section" hidden={active !== "hooks"}>
          <legend>{t("settings.section.hooks")}</legend>
          <p className="muted">{t("settings.hooks.note")}</p>
          <p className="muted">{t("settings.hooks.how")}</p>
          {draft.hooks.length === 0 && <p className="muted">{t("settings.hooks.empty")}</p>}
          {draft.hooks.map((h, i) => {
            const patch = (p: Partial<HookRule>) => set("hooks", draft.hooks.map((x, j) => (j === i ? { ...x, ...p } : x)));
            return (
              <div className="hook-item" key={i} role="group" aria-label={t("settings.hooks.item", { n: i + 1 })}>
                <div className="hook-head">
                  <strong>{t("settings.hooks.item", { n: i + 1 })}</strong>
                  <label className="check">
                    <input type="checkbox" checked={h.enabled} onChange={(e) => patch({ enabled: e.target.checked })} />
                    {t("settings.hooks.enabled")}
                  </label>
                  <button type="button" className="btn" onClick={() => set("hooks", draft.hooks.filter((_, j) => j !== i))}>{t("settings.hooks.remove")}</button>
                </div>
                <label>{t("settings.hooks.name")}
                  <input type="text" maxLength={60} autoComplete="off" value={h.name} onChange={(e) => patch({ name: e.target.value })} />
                </label>
                <label>{t("settings.hooks.event")}
                  <select value={h.event} onChange={(e) => patch({ event: e.target.value as HookEvent })}>
                    {(["preToolUse", "postToolUse"] as HookEvent[]).map((k) => <option key={k} value={k}>{t(`settings.hooks.event.${k}`)}</option>)}
                  </select>
                </label>
                <label>{t("settings.hooks.matcher")}
                  <input type="text" autoComplete="off" spellCheck={false} value={h.matcher} onChange={(e) => patch({ matcher: e.target.value })} />
                </label>
                <label>{t("settings.hooks.command")}
                  <input type="text" autoComplete="off" spellCheck={false} maxLength={HOOK_COMMAND_MAX} value={h.command}
                    onChange={(e) => patch({ command: e.target.value })} aria-invalid={validHook(h) ? undefined : true} />
                </label>
                <label>{t("settings.hooks.timeout")}
                  <input type="number" min={1} max={300} value={numValue(h.timeoutSecs)} onChange={(e) => patch({ timeoutSecs: num(e.target.value) })} />
                </label>
              </div>
            );
          })}
          {fieldErrors.hooks && <p className="field-error">{t(fieldErrors.hooks, { n: draft.hooks.findIndex((h) => !validHook(h)) + 1 })}</p>}
          <button type="button" className="btn" disabled={draft.hooks.length >= HOOKS_MAX} onClick={() => setDraft(addHook(draft))}>{t("settings.hooks.add")}</button>
        </fieldset>

        <fieldset hidden={active !== "sandbox"}>
          <legend>{t("settings.section.sandbox")}</legend>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.shellSandbox} onChange={(e) => set("shellSandbox", e.target.checked)}
                aria-describedby={`${ids.sandbox}-hint`} />
              {t("settings.shellSandbox")}
            </label>
            <p className="muted" id={`${ids.sandbox}-hint`}>{t("settings.shellSandboxHint")}</p>
            <p className="muted" id={`${ids.sandbox}-limits`}>{t("settings.sandboxLimits")}:</p>
            <ul className="muted" aria-labelledby={`${ids.sandbox}-limits`}>
              <li>{t("settings.sandboxLimitTools")}</li>
              <li>{t("settings.sandboxLimitPull")}</li>
              <li>{t("settings.sandboxLimitFiles")}</li>
              <li>{t("settings.sandboxLimitEnv")}</li>
            </ul>
          </div>
          <Field id={ids.engine} label={t("settings.sandboxEngine")}>
            <select id={ids.engine} value={draft.sandboxEngine} onChange={(e) => set("sandboxEngine", e.target.value as SandboxEngine)}>
              {(["docker", "podman"] as SandboxEngine[]).map((k) => <option key={k} value={k}>{t(`settings.sandboxEngine.${k}`)}</option>)}
            </select>
          </Field>
          <Field id={ids.image} label={t("settings.sandboxImage")} error={fieldErrors.sandboxImage}>
            <input id={ids.image} type="text" autoComplete="off" spellCheck={false} required={draft.shellSandbox}
              value={draft.sandboxImage} onChange={(e) => set("sandboxImage", e.target.value)}
              aria-describedby={fieldErrors.sandboxImage ? `${ids.image}-hint ${ids.image}-err` : `${ids.image}-hint`}
              aria-invalid={fieldErrors.sandboxImage ? true : undefined} />
            <p className="muted" id={`${ids.image}-hint`}>{t("settings.sandboxImageHint")}</p>
          </Field>
          <Field id={ids.memory} label={t("settings.sandboxMemory")} error={fieldErrors.sandboxMemoryMb} params={LIMITS.sandboxMemoryMb}>
            <input id={ids.memory} type="number" min={LIMITS.sandboxMemoryMb.min} max={LIMITS.sandboxMemoryMb.max}
              value={numValue(draft.sandboxMemoryMb)} onChange={(e) => set("sandboxMemoryMb", num(e.target.value))}
              aria-describedby={fieldErrors.sandboxMemoryMb ? `${ids.memory}-err` : undefined}
              aria-invalid={fieldErrors.sandboxMemoryMb ? true : undefined} />
          </Field>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.sandboxNetwork} onChange={(e) => set("sandboxNetwork", e.target.checked)}
                aria-describedby={`${ids.sandboxNet}-hint`} />
              {t("settings.sandboxNetwork")}
            </label>
            <p className="muted" id={`${ids.sandboxNet}-hint`}>{t("settings.sandboxNetworkHint")}</p>
          </div>
        </fieldset>

        {storage && (
          <fieldset hidden={active !== "storage"}>
            <legend>{t("settings.section.storage")}</legend>
            <p className="muted">{t("settings.storage.hint")}</p>
            <ul className="storage-list">
              {storage.map((a) => (
                <li key={a.key}>
                  <strong>{t(`settings.storage.${a.key}` as ViKey)}</strong>: {storageSizeText(a.bytes)}, {a.files} {t("settings.storage.files")}
                  {a.truncated && <> {t("settings.storage.truncated")}</>}
                  <br /><code className="muted">{a.path}</code>
                </li>
              ))}
              <li><strong>{t("settings.storage.total")}</strong>: {storageSizeText(storage.reduce((n, a) => n + a.bytes, 0))}</li>
            </ul>
            <button type="button" className="btn" onClick={loadStorage}>{t("settings.storage.refresh")}</button>
          </fieldset>
        )}

        <fieldset hidden={active !== "memory"}>
          <legend>{t("settings.section.memory")}</legend>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.injectMemory} onChange={(e) => set("injectMemory", e.target.checked)} />
              {t("settings.injectMemory")}
            </label>
          </div>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.schedulesEnabled} onChange={(e) => set("schedulesEnabled", e.target.checked)} />
              {t("settings.schedulesEnabled")}
            </label>
          </div>
        </fieldset>

        <fieldset hidden={active !== "tasks"}>
          <legend>{t("settings.section.tasks")}</legend>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.notifyTasks ?? true} onChange={(e) => set("notifyTasks", e.target.checked)}
                aria-describedby={`${ids.notify}-hint`} />
              {t("settings.notifyTasks")}
            </label>
            <p className="muted" id={`${ids.notify}-hint`}>{t("settings.notifyTasksHint")}</p>
            {notifyDenied && <p className="notice notice-warn" role="status">{t("tasks.notifyDenied")}</p>}
          </div>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.taskCache1h ?? true} onChange={(e) => set("taskCache1h", e.target.checked)}
                aria-describedby={`${ids.cache}-hint`} />
              {t("settings.taskCache1h")}
            </label>
            <p className="muted" id={`${ids.cache}-hint`}>{t("settings.taskCache1hHint")}</p>
          </div>
        </fieldset>

        <fieldset hidden={active !== "network"}>
          <legend>{t("settings.section.network")}</legend>
          <Field id={ids.ct} label={t("settings.connectTimeout")} error={fieldErrors.connectTimeoutSecs}>
            <input id={ids.ct} type="number" min={1} value={numValue(draft.connectTimeoutSecs)}
              onChange={(e) => set("connectTimeoutSecs", num(e.target.value))} />
          </Field>
          <Field id={ids.idle} label={t("settings.streamIdle")} error={fieldErrors.streamIdleTimeoutSecs}>
            <input id={ids.idle} type="number" min={1} value={numValue(draft.streamIdleTimeoutSecs)}
              onChange={(e) => set("streamIdleTimeoutSecs", num(e.target.value))} />
          </Field>
        </fieldset>

        <fieldset hidden={active !== "appearance"}>
          <legend>{t("settings.section.appearance")}</legend>
          <Field id={ids.theme} label={t("settings.theme")}>
            <select id={ids.theme} value={draft.theme} onChange={(e) => set("theme", e.target.value as Theme)}>
              {(["system", "light", "dark"] as Theme[]).map((k) => <option key={k} value={k}>{t(`theme.${k}`)}</option>)}
            </select>
          </Field>
        </fieldset>
      </form>
          </>
        }
      />

      {/* Outside the form, so that it stays in view from the first section on. */}
      <div className="sticky-foot">
        {Object.keys(fieldErrors).length > 0 && <p className="field-error" role="alert">{t("settings.fixErrors")}</p>}
        {saveError && <ErrorPanel error={saveError} />}
        {saved && <p className="notice" role="status">{t("settings.saved")}</p>}
        <button type="submit" form={ids.form} className="btn btn-primary" disabled={saving}>{t("settings.save")}</button>
      </div>
    </section>
  );
}
