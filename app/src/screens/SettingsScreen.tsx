import { useEffect, useId, useState, type ReactNode } from "react";
import {
  connectionTest, secretClear, secretSet, secretStatus, settingsGet, settingsSave,
} from "../api/commands";
import type {
  AppSettings, CommandError, ConnectionReport, DashboardAuthKind, EndpointPaths,
  ProbeResult, SecretSlotName, SecretStatus, Theme,
} from "../api/types";
import { ErrorPanel } from "../components/ErrorPanel";
import { Loading } from "../components/Loading";
import { errorText, t, toCommandError, type ViKey } from "../i18n/vi";
import type { ConnStatus } from "../state/connection";
import { addRoot, removeRoot, validateSettings, type FieldErrors } from "../state/settings";

interface Props {
  status: ConnStatus;
  onSaved: (s: AppSettings) => void;
  onRecheck: () => void;
}

function Field({ label, error, children, id }: { label: string; error?: ViKey; children: ReactNode; id: string }) {
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      {children}
      {error && <p className="field-error" id={`${id}-err`}>{t(error)}</p>}
    </div>
  );
}

function ProbeRow({ label, probe }: { label: string; probe: ProbeResult }) {
  return (
    <li className={probe.ok ? "probe probe-ok" : "probe probe-fail"}>
      <span aria-hidden="true">{probe.ok ? "✓ " : "✕ "}</span>
      <strong>{label}</strong>: {probe.ok ? t("settings.probe.ok") : t("settings.probe.fail")}
      {probe.status !== null && ` (HTTP ${probe.status})`}
      {probe.latencyMs !== null && ` · ${t("settings.probe.latency", { ms: probe.latencyMs })}`}
      {probe.errorCode && ` · ${errorText(probe.errorCode)}`}
      {probe.message && ` · ${probe.message}`}
    </li>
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
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <div className="field-row">
        <input id={id} type="password" autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} aria-describedby={`${id}-state`} />
        <button
          type="button"
          className="btn"
          disabled={value === ""}
          onClick={() =>
            void secretSet(slot, value).then(
              (s) => { setValue(""); onChanged(s); },
              (e: unknown) => onError(toCommandError(e)),
            )
          }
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

export function SettingsScreen({ status, onSaved, onRecheck }: Props) {
  const [draft, setDraft] = useState<AppSettings | null>(null);
  const [secrets, setSecrets] = useState<SecretStatus | null>(null);
  const [loadError, setLoadError] = useState<CommandError | null>(null);
  const [saveError, setSaveError] = useState<CommandError | null>(null);
  const [fieldErrors, setFieldErrors] = useState<FieldErrors>({});
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [report, setReport] = useState<ConnectionReport | null>(null);
  const [testError, setTestError] = useState<CommandError | null>(null);
  const [newRoot, setNewRoot] = useState("");
  const [rootError, setRootError] = useState(false);
  const ids = { api: useId(), remote: useId(), dash: useId(), dauth: useId(), dname: useId(), home: useId(), profile: useId(),
    provider: useId(), amodel: useId(), root: useId(), model: useId(), ct: useId(), idle: useId(), theme: useId() };

  const load = () => {
    setLoadError(null);
    settingsGet().then(setDraft, (e: unknown) => setLoadError(toCommandError(e)));
    secretStatus().then(setSecrets, () => undefined);
  };
  useEffect(load, []);

  if (loadError) return <section className="screen"><h1>{t("settings.title")}</h1><ErrorPanel error={loadError} onRetry={load} /></section>;
  if (!draft) return <section className="screen"><h1>{t("settings.title")}</h1><Loading /></section>;

  const set = <K extends keyof AppSettings>(k: K, v: AppSettings[K]) => {
    setSaved(false);
    setDraft({ ...draft, [k]: v });
  };
  const num = (v: string) => (v.trim() === "" ? NaN : Number(v));

  const save = async () => {
    const errs = validateSettings(draft);
    setFieldErrors(errs);
    setSaveError(null);
    setSaved(false);
    if (Object.keys(errs).length > 0) return;
    setSaving(true);
    try {
      const s = await settingsSave({ ...draft, dashboardBaseUrl: draft.dashboardBaseUrl?.trim() ? draft.dashboardBaseUrl.trim() : null });
      setDraft(s);
      setSaved(true);
      onSaved(s);
    } catch (e) {
      setSaveError(toCommandError(e));
    } finally {
      setSaving(false);
    }
  };

  const test = async () => {
    setTesting(true);
    setTestError(null);
    try {
      setReport(await connectionTest());
      onRecheck();
    } catch (e) {
      setReport(null);
      setTestError(toCommandError(e));
    } finally {
      setTesting(false);
    }
  };

  const endpointKeys = Object.keys(draft.endpoints) as (keyof EndpointPaths)[];

  return (
    <section className="screen" aria-labelledby="settings-title">
      <header className="screen-head"><h1 id="settings-title">{t("settings.title")}</h1></header>
      {status === "unconfigured" && <p className="notice" role="status">{t("settings.firstRun")}</p>}

      <form className="form" onSubmit={(e) => { e.preventDefault(); void save(); }} noValidate>
        <fieldset>
          <legend>{t("settings.section.connection")}</legend>
          <Field id={ids.api} label={t("settings.apiBaseUrl")} error={fieldErrors.apiBaseUrl}>
            <input id={ids.api} type="url" value={draft.apiBaseUrl} onChange={(e) => set("apiBaseUrl", e.target.value)}
              aria-invalid={fieldErrors.apiBaseUrl ? true : undefined} aria-describedby={fieldErrors.apiBaseUrl ? `${ids.api}-err` : undefined} />
          </Field>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.allowRemote} onChange={(e) => set("allowRemote", e.target.checked)} />
              {t("settings.allowRemote")}
            </label>
            {draft.allowRemote && <p className="notice notice-warn">{t("settings.allowRemoteWarn")}</p>}
          </div>
          <Field id={ids.dash} label={t("settings.dashboardBaseUrl")} error={fieldErrors.dashboardBaseUrl}>
            <input id={ids.dash} type="url" value={draft.dashboardBaseUrl ?? ""} onChange={(e) => set("dashboardBaseUrl", e.target.value)} />
          </Field>
          <Field id={ids.dauth} label={t("settings.dashboardAuthKind")}>
            <select id={ids.dauth} value={draft.dashboardAuth.kind}
              onChange={(e) => set("dashboardAuth", { ...draft.dashboardAuth, kind: e.target.value as DashboardAuthKind })}>
              {(["none", "bearer", "header", "cookie"] as DashboardAuthKind[]).map((k) => (
                <option key={k} value={k}>{t(`settings.dashboardAuth.${k}`)}</option>
              ))}
            </select>
          </Field>
          {(draft.dashboardAuth.kind === "header" || draft.dashboardAuth.kind === "cookie") && (
            <Field id={ids.dname} label={t("settings.dashboardAuthName")}>
              <input id={ids.dname} type="text" value={draft.dashboardAuth.name ?? ""}
                onChange={(e) => set("dashboardAuth", { ...draft.dashboardAuth, name: e.target.value || null })} />
            </Field>
          )}
        </fieldset>

        <fieldset>
          <legend>{t("settings.section.storage")}</legend>
          <Field id={ids.home} label={t("settings.hermesHome")}>
            <input id={ids.home} type="text" value={draft.hermesHome} onChange={(e) => set("hermesHome", e.target.value)} />
          </Field>
          <Field id={ids.profile} label={t("settings.profile")}>
            <input id={ids.profile} type="text" value={draft.profile ?? ""} onChange={(e) => set("profile", e.target.value || null)} />
          </Field>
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

        <fieldset>
          <legend>{t("settings.section.claude")}</legend>
          <p className="muted">{t("settings.claudeHint")}</p>
          <p className="muted">{t("settings.hermesLoginHint")}</p>
          <Field id={ids.provider} label={t("settings.chatProvider")}>
            <select id={ids.provider} value={draft.chatProvider} onChange={(e) => set("chatProvider", e.target.value as AppSettings["chatProvider"])}>
              <option value="hermes">{t("settings.provider.hermes")}</option>
              <option value="anthropic">{t("settings.provider.anthropic")}</option>
            </select>
          </Field>
          <Field id={ids.amodel} label={t("settings.anthropicModel")}>
            <input id={ids.amodel} type="text" value={draft.anthropicModel} onChange={(e) => set("anthropicModel", e.target.value)} />
          </Field>
        </fieldset>

        <fieldset>
          <legend>{t("settings.section.chat")}</legend>
          <Field id={ids.model} label={t("settings.model")}>
            <input id={ids.model} type="text" value={draft.model ?? ""} onChange={(e) => set("model", e.target.value || null)} />
          </Field>
          <div className="field">
            <label className="check">
              <input type="checkbox" checked={draft.sendFullHistory} onChange={(e) => set("sendFullHistory", e.target.checked)} />
              {t("settings.sendFullHistory")}
            </label>
          </div>
          <Field id={ids.ct} label={t("settings.connectTimeout")} error={fieldErrors.connectTimeoutSecs}>
            <input id={ids.ct} type="number" min={1} value={Number.isNaN(draft.connectTimeoutSecs) ? "" : draft.connectTimeoutSecs}
              onChange={(e) => set("connectTimeoutSecs", num(e.target.value))} />
          </Field>
          <Field id={ids.idle} label={t("settings.streamIdle")} error={fieldErrors.streamIdleTimeoutSecs}>
            <input id={ids.idle} type="number" min={1} value={Number.isNaN(draft.streamIdleTimeoutSecs) ? "" : draft.streamIdleTimeoutSecs}
              onChange={(e) => set("streamIdleTimeoutSecs", num(e.target.value))} />
          </Field>
        </fieldset>

        <fieldset>
          <legend>{t("settings.section.appearance")}</legend>
          <Field id={ids.theme} label={t("settings.theme")}>
            <select id={ids.theme} value={draft.theme} onChange={(e) => set("theme", e.target.value as Theme)}>
              {(["system", "light", "dark"] as Theme[]).map((k) => <option key={k} value={k}>{t(`theme.${k}`)}</option>)}
            </select>
          </Field>
        </fieldset>

        <details className="advanced">
          <summary>{t("settings.section.advanced")}</summary>
          <p className="muted">{t("settings.endpoints")}</p>
          {endpointKeys.map((k) => (
            <EndpointField key={k} k={k} value={draft.endpoints[k]}
              onChange={(v) => set("endpoints", { ...draft.endpoints, [k]: v })} />
          ))}
        </details>

        {Object.keys(fieldErrors).length > 0 && <p className="field-error" role="alert">{t("settings.fixErrors")}</p>}
        {saveError && <ErrorPanel error={saveError} />}
        {saved && <p className="notice" role="status">{t("settings.saved")}</p>}
        <div className="actions">
          <button type="submit" className="btn btn-primary" disabled={saving}>{t("settings.save")}</button>
        </div>
      </form>

      <fieldset>
        <legend>{t("settings.section.secrets")}</legend>
        <p className="muted">{t("settings.apiKeyHint")}</p>
        <SecretField slot="apiKey" label={t("settings.apiKey")} status={secrets} onChanged={setSecrets} onError={setSaveError} />
        <SecretField slot="anthropicKey" label={t("settings.anthropicKey")} status={secrets} onChanged={setSecrets} onError={setSaveError} />
        <SecretField slot="dashboardToken" label={t("settings.dashboardToken")} status={secrets} onChanged={setSecrets} onError={setSaveError} />
      </fieldset>

      <div className="actions">
        <button type="button" className="btn" disabled={testing} onClick={() => void test()}>
          {testing ? t("settings.testing") : t("settings.test")}
        </button>
      </div>
      {testError && <ErrorPanel error={testError} />}
      {report && (
        <div className="panel" aria-label={t("settings.testResult")}>
          <h2>{t("settings.testResult")}</h2>
          <ul className="probes">
            <ProbeRow label={t("settings.probe.health")} probe={report.health} />
            <ProbeRow label={t("settings.probe.auth")} probe={report.auth} />
            {report.dashboard && <ProbeRow label={t("settings.probe.dashboard")} probe={report.dashboard} />}
          </ul>
          {report.models.length > 0 && <p>{t("settings.models", { list: report.models.join(", ") })}</p>}
          <p className="muted">
            {t("settings.homeProbe", {
              path: report.hermesHome.path,
              state: report.hermesHome.exists ? t("settings.homeExists") : t("settings.homeMissing"),
              found: report.hermesHome.found.join(", ") || t("common.none"),
            })}
          </p>
        </div>
      )}
    </section>
  );
}

function EndpointField({ k, value, onChange }: { k: keyof EndpointPaths; value: string; onChange: (v: string) => void }) {
  const id = useId();
  return (
    <Field id={id} label={t(`endpoint.${k}` as ViKey)}>
      <input id={id} type="text" value={value} onChange={(e) => onChange(e.target.value)} />
    </Field>
  );
}
