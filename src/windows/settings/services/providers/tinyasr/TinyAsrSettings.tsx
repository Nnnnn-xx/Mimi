import { useEffect, useMemo, useRef, useState, type ComponentProps } from "react";
import { LanguageSelect } from "../../../../../components/inputs/LanguageSelect";
import { I18N } from "../../../../../lib/i18n";
import { languageActionErrorMessage } from "../../../../../lib/providers/connectionDiagnostics";
import { useStore } from "../../../../../lib/store";
import { SOURCE_LANGUAGE_DISPLAY_NAMES, type SettingsSnapshot, type SourceLanguage, type TinyAsrLanguage, type TinyAsrSupport } from "../../../../../lib/types";
import { SpeechAndTextCredentialEditor, TextTranslationEditor } from "../../credentials/SpeechAndTextCredentialEditor";
import { InlineFeedback, SettingsRow } from "../../../controls/SettingsPrimitives";
import { SettingsHelp } from "../../../feedback/SettingsHelp";
import { useSettingsToast } from "../../../feedback/useSettingsToast";

type Props = ComponentProps<typeof SpeechAndTextCredentialEditor> & {
  support: TinyAsrSupport | null;
  settings: SettingsSnapshot;
  requiresStop?: boolean;
  languageChangesDisabled?: boolean;
  resourceRefreshDisabled?: boolean;
  loading: boolean;
  failed: boolean;
  sourceLanguage: SourceLanguage;
  onRetry: () => Promise<void>;
  onBusyChange: (busy: boolean) => void;
  onSelectProfile?: (profileId: string, sourceLanguage: SourceLanguage) => Promise<void>;
  onSaveRecognitionName?: (name: string) => Promise<unknown>;
};

function packStatusLabel(language: TinyAsrLanguage): string {
  if (language.status === "installed") return I18N.settings.tinyAsrPackInstalled;
  if (language.status === "downloading") return I18N.settings.tinyAsrPackDownloading;
  return I18N.settings.tinyAsrPackNotInstalled;
}

function formatPackSize(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function TinyAsrSettings({
  support,
  settings,
  requiresStop = false,
  languageChangesDisabled,
  resourceRefreshDisabled,
  loading,
  failed,
  sourceLanguage,
  onRetry,
  onBusyChange,
  onSelectProfile,
  ...editor
}: Props) {
  const [selected, setSelected] = useState<{ language: string; context: symbol } | null>(null);
  const selectionKey = `${settings.activeProfileId}:${settings.sourceLanguage}`;
  const selectionContext = useMemo(() => Symbol(selectionKey), [selectionKey]);
  const [error, setError] = useState<{ context: symbol; message: string } | null>(null);
  const inFlight = useRef(false);
  const mounted = useRef(false);
  const [busy, setBusy] = useState(false);
  const saveSettings = useStore(state => state.saveSettings);
  const switchSourceLanguage = useStore(state => state.switchSourceLanguage);
  const { beginToast } = useSettingsToast();
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const languages = support?.languages ?? [];
  const active = settings.activeProfileId === editor.profile.id && editor.profile.provider === "tinyAsr";
  const currentSource = active ? settings.sourceLanguage : sourceLanguage;
  const language = languages.find(item => item.sourceLanguage === (selected?.context === selectionContext ? selected.language : currentSource)) ?? languages[0];
  const pickerDisabled = (active ? languageChangesDisabled ?? (editor.disabled || requiresStop) : editor.disabled || requiresStop) || editor.busy || busy || loading;
  const refreshDisabled = (resourceRefreshDisabled ?? editor.disabled) || editor.busy || busy || loading;
  const currentError = error?.context === selectionContext ? error.message : null;

  const refreshStatus = async () => {
    if (refreshDisabled || inFlight.current) return;
    inFlight.current = true;
    setError(null);
    setBusy(true);
    onBusyChange(true);
    const notify = beginToast();
    try {
      await onRetry();
    } catch (cause) {
      const message = languageActionErrorMessage(cause, I18N.settings.tinyAsrLoadFailed);
      if (mounted.current) { setError({ context: selectionContext, message }); notify(message, true); }
    } finally {
      inFlight.current = false;
      if (mounted.current) { setBusy(false); onBusyChange(false); }
    }
  };

  const chooseLanguage = async (value: string) => {
    if (inFlight.current || pickerDisabled || !language) return;
    const chosen = languages.find(item => item.sourceLanguage === value);
    if (!chosen) return;
    const source = chosen.sourceLanguage;
    inFlight.current = true;
    setError(null);
    setSelected({ language: source, context: selectionContext });
    setBusy(true);
    onBusyChange(true);
    const notify = beginToast();
    try {
      if (active) {
        await switchSourceLanguage(source);
      } else if (onSelectProfile) {
        await onSelectProfile(editor.profile.id, source);
      } else {
        await saveSettings({ sourceLanguage: source });
      }
      if (mounted.current) notify(I18N.settings.tinyAsrLanguageSelected);
    } catch (cause) {
      const message = languageActionErrorMessage(cause, I18N.settings.languageSaveFailed);
      if (mounted.current) { setError({ context: selectionContext, message }); notify(message, true); }
    } finally {
      inFlight.current = false;
      if (mounted.current) { setBusy(false); onBusyChange(false); }
    }
  };

  const disabled = editor.disabled || editor.busy || busy || requiresStop || loading;
  return <div className="credential-panel tinyasr-settings">
    <section id="tinyasr-resources" tabIndex={-1} className="service-stage" aria-labelledby={`${editor.inputId}-tinyasr-title`} aria-busy={loading || busy}>
      <header className="service-stage__heading">
        <div className="service-stage__name-help">
          <h3 id={`${editor.inputId}-tinyasr-title`}>{I18N.settings.speechRecognition}</h3>
          <SettingsHelp text={I18N.settings.tinyAsrHelp} label={I18N.settings.helpLabel} />
        </div>
      </header>
      {loading && !support ? <InlineFeedback tone="info">{I18N.settings.tinyAsrLoading}</InlineFeedback>
        : failed ? <InlineFeedback tone="error">{I18N.settings.tinyAsrLoadFailed} <button type="button" className="settings-link" disabled={refreshDisabled} onClick={() => void refreshStatus()}>{I18N.settings.retryLoadingSettings}</button></InlineFeedback>
        : !support?.available || !language ? <InlineFeedback tone="info">{I18N.settings.tinyAsrUnavailable}</InlineFeedback>
        : <>
          <SettingsRow label={I18N.settings.sourceLanguage} description={I18N.settings.tinyAsrResourcesHelp}>
            <LanguageSelect label={I18N.settings.sourceLanguage} value={language.sourceLanguage}
              disabled={pickerDisabled}
              options={languages.map(item => ({
                value: item.sourceLanguage,
                label: `${SOURCE_LANGUAGE_DISPLAY_NAMES[item.sourceLanguage]}${item.status === "installed" ? "" : ` · ${packStatusLabel(item)}`}`,
              }))}
              onChange={value => { void chooseLanguage(value); }} />
          </SettingsRow>
          <div className="tinyasr-resource-status" role="status" data-pack-id={language.packId} data-pack-status={language.status}>
            <span>{I18N.settings.tinyAsrPackLabel}: {language.packId}</span>
            <span>{I18N.settings.tinyAsrPackSize}: {formatPackSize(language.packSizeBytes)}</span>
            <span>{packStatusLabel(language)}</span>
          </div>
          {currentError && <InlineFeedback tone="error">{currentError}</InlineFeedback>}
        </>}
    </section>
    <TextTranslationEditor {...editor} connectionCheck={undefined}
      textConnectionCheck={language?.sourceLanguage === settings.sourceLanguage ? editor.textConnectionCheck : undefined}
      disabled={disabled} sourceLanguage={language?.sourceLanguage ?? sourceLanguage} targetLanguage={settings.targetLanguage} requiresStop={requiresStop} />
  </div>;
}
