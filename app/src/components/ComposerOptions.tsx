import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import type { CommandError, Provider } from "../api/types";
import type { ComposerChoice } from "../hooks/useComposerOptions";
import { t } from "../i18n/vi";
import { baseName, EFFORTS, isModelIdFor } from "../state/composerOptions";
import { ChipMenu, type ChipOption } from "./ChipMenu";

// Prefixes keep folder paths and model ids apart from the action rows.
const ALL = "all";
const ADD = "add";
const DEFAULT = "default";
const OTHER = "other";
const VALUE = "v:";

/** Row under the input card: working folder on the left, model on the right. */
export function ComposerOptions(
  { choice, roots, provider, models, defaultModel, cli = false, disabled, onOpen, onDone }: {
    choice: ComposerChoice;
    roots: string[];
    provider: Provider;
    /** Models of that provider offered in the menu. */
    models: readonly string[];
    defaultModel: string;
    /** Claude Code CLI backend: with no choice it picks its own model, which the app does not know. */
    cli?: boolean;
    disabled: boolean;
    /** A menu is about to open. */
    onOpen: () => void;
    /** Something was chosen: focus goes back to the input. */
    onDone: () => void;
  },
) {
  const { workspace, model } = choice;
  const [menu, setMenu] = useState<"folder" | "model" | "effort" | null>(null);
  const [picking, setPicking] = useState(false);
  const pickingRef = useRef(false);
  const disabledRef = useRef(disabled);
  disabledRef.current = disabled;
  const [pickError, setPickError] = useState<CommandError | null>(null);
  const [customOpen, setCustomOpen] = useState(false);
  const [custom, setCustom] = useState("");
  const [customBad, setCustomBad] = useState(false);
  const customRef = useRef<HTMLInputElement | null>(null);
  const customId = useId();

  useEffect(() => {
    if (disabled) setMenu(null);
  }, [disabled]);

  const isPreset = model !== null && models.includes(model);
  const isCustom = model !== null && !isPreset;

  const close = () => {
    setMenu(null);
    setPickError(null);
  };
  const done = () => {
    close();
    onDone();
  };

  const addFolder = async () => {
    if (pickingRef.current) return; // one native dialog at a time
    pickingRef.current = true;
    setPicking(true);
    setPickError(null);
    const result = await choice.addFolder();
    pickingRef.current = false;
    setPicking(false);
    const running = disabledRef.current; // a run started meanwhile: neither open a menu nor move the focus
    if (result === "added") {
      if (!running) done();
    } else if (result !== "cancelled") {
      setPickError(result); // during a run it waits for the next time the menu opens
      if (!running) setMenu("folder"); // the picker may have been opened straight from the chip
    }
  };

  const toggleFolder = () => {
    if (roots.length === 0) {
      void addFolder();
      return;
    }
    onOpen();
    setMenu("folder");
  };

  const toggleModel = () => {
    onOpen();
    setCustomOpen(isCustom);
    setCustom(isCustom ? model : "");
    setCustomBad(false);
    setMenu("model");
  };

  const pickFolder = (key: string) => {
    if (key === ADD) {
      void addFolder();
      return;
    }
    choice.setWorkspace(key === ALL ? null : key.slice(VALUE.length));
    done();
  };

  const pickModel = (key: string) => {
    if (key === OTHER) {
      setCustomOpen(true);
      customRef.current?.focus(); // already shown; otherwise it takes focus when it appears
      return;
    }
    choice.setModel(key === DEFAULT ? null : key.slice(VALUE.length));
    done();
  };

  const applyCustom = (ev: FormEvent) => {
    ev.preventDefault();
    const id = custom.trim();
    if (!isModelIdFor(provider, id)) {
      setCustomBad(true);
      customRef.current?.focus();
      return;
    }
    choice.setModel(id);
    done();
  };

  const several = roots.length > 1;
  const allFolders = t("composer.allFolders", { n: roots.length });
  const folderText = workspace ? baseName(workspace) : several ? allFolders : t("composer.chooseFolder");
  const folderOptions: ChipOption[] = [
    ...(several
      ? [{ key: ALL, label: allFolders, note: t("composer.allFoldersNote", { path: roots[0] }), selected: workspace === null }]
      : []),
    ...roots.map((r) => ({ key: VALUE + r, label: baseName(r), note: r, selected: r === workspace })),
    { key: ADD, label: t("composer.addFolder"), action: true },
  ];
  const modelOptions: ChipOption[] = [
    { key: DEFAULT, label: cli ? t("composer.cliDefaultModel") : t("composer.defaultModel", { model: defaultModel }), selected: model === null },
    ...models.map((m) => ({ key: VALUE + m, label: m, selected: m === model })),
    { key: OTHER, label: t("composer.otherModel"), selected: isCustom, action: true },
  ];
  const effortName = (e: (typeof EFFORTS)[number] | null) => t(`composer.effort.${e ?? "default"}`);
  const effortOptions: ChipOption[] = [null, ...EFFORTS].map((e) => ({ key: e ?? DEFAULT, label: effortName(e), selected: choice.effort === e }));
  const shownModel = model ?? (cli ? t("composer.cliDefaultShort") : defaultModel);

  return (
    <div className="composer-options" role="group" aria-label={t("composer.options")}>
      <ChipMenu
        name={t("composer.folder")}
        icon={<svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round"><path d="M1.8 12.2V3.8c0-.5.4-.9.9-.9h3.2l1.6 1.8h5.8c.5 0 .9.4.9.9v6.6c0 .5-.4.9-.9.9H2.7a.9.9 0 0 1-.9-.9Z" /></svg>}
        text={folderText}
        label={workspace || several ? t("composer.folderChip", { path: workspace ?? allFolders }) : folderText}
        title={workspace ?? folderText}
        align="left"
        disabled={disabled}
        busy={picking}
        open={menu === "folder" && !disabled}
        options={folderOptions}
        header={workspace && (
          <p className="option-header"><span>{t("composer.folder")}</span><span className="path">{workspace}</span></p>
        )}
        footer={pickError && (
          <div className="option-footer" role="alert">
            <p className="field-error">{t("composer.pickFailed")}</p>
            {pickError.message && <p className="option-error-detail">{pickError.message}</p>}
          </div>
        )}
        onToggle={toggleFolder}
        onClose={close}
        onPick={pickFolder}
      />
      <ChipMenu
        name={t("composer.model")}
        text={shownModel}
        label={t("composer.modelChip", { model: shownModel })}
        title={model === null ? (cli ? t("composer.cliDefaultModel") : t("composer.defaultModel", { model: defaultModel })) : model}
        align="right"
        disabled={disabled}
        open={menu === "model" && !disabled}
        options={modelOptions}
        footer={customOpen && (
          <form className="option-footer" noValidate onSubmit={applyCustom}>
            <label htmlFor={customId}>{t("composer.customModel")}</label>
            <div className="option-custom">
              <input
                id={customId}
                ref={customRef}
                type="text"
                // Revealed by "Khác…": typing is what comes next. When shown for a custom model, the list keeps focus.
                autoFocus={!isCustom}
                autoComplete="off"
                spellCheck={false}
                value={custom}
                aria-invalid={customBad}
                aria-describedby={customBad ? `${customId}-err` : undefined}
                onChange={(ev) => {
                  setCustom(ev.target.value);
                  setCustomBad(false);
                }}
              />
              <button type="submit" className="btn">{t("composer.apply")}</button>
            </div>
            {customBad && <p id={`${customId}-err`} className="field-error" role="alert">{t(provider === "fpt" ? "composer.badModelFpt" : "composer.badModel")}</p>}
          </form>
        )}
        onToggle={toggleModel}
        onClose={close}
        onPick={pickModel}
      />
      {cli && (
        <ChipMenu
          name={t("composer.effort")}
          text={choice.effort === null ? t("composer.effort") : effortName(choice.effort)}
          label={t("composer.effortChip", { effort: effortName(choice.effort) })}
          title={t("composer.effortChip", { effort: effortName(choice.effort) })}
          align="right"
          disabled={disabled}
          open={menu === "effort" && !disabled}
          options={effortOptions}
          onToggle={() => { onOpen(); setMenu("effort"); }}
          onClose={close}
          onPick={(key) => { choice.setEffort(EFFORTS.find((e) => e === key) ?? null); done(); }}
        />
      )}
    </div>
  );
}
