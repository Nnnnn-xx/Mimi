import { useEffect, useMemo, useRef, useState, type ComponentProps } from "react";
import { Icon } from "../../../../../components/Icon";
import { LanguageSelect } from "../../../../../components/inputs/LanguageSelect";
import { I18N } from "../../../../../lib/i18n";
import { cancelTinyAsrPackDownload, deleteTinyAsrPack, prepareTinyAsrPack } from "../../../../../lib/ipc";
import { languageActionErrorMessage } from "../../../../../lib/providers/connectionDiagnostics";
import { useStore } from "../../../../../lib/store";
import { SOURCE_LANGUAGE_DISPLAY_NAMES, type SettingsSnapshot, type SourceLanguage, type TinyAsrLanguage, type TinyAsrSupport } from "../../../../../lib/types";
import { SpeechAndTextCredentialEditor, TextTranslationEditor } from "../../credentials/SpeechAndTextCredentialEditor";
import { InlineFeedback, SettingsRow } from "../../../controls/SettingsPrimitives";
import { SettingsHelp } from "../../../feedback/SettingsHelp";
import { useSettingsToast } from "../../../feedback/useSettingsToast";
import { TinyAsrPackManager } from "./TinyAsrPackManager";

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
  onPrepared: (support: TinyAsrSupport) => void;
  onBusyChange: (busy: boolean) => void;
  onSelectProfile?: (profileId: string, sourceLanguage: SourceLanguage) => Promise<void>;
  onSaveRecognitionName?: (name: string) => Promise<unknown>;
};

function packErrorMessage(error: unknown, fallback: string): string {
  const label = error instanceof Error ? error.message : error;
  if (label === "tinyasr_pack_download_busy" || label === "tinyasr_pack_downloading") return I18N.settings.tinyAsrDownloadBusy;
  if (label === "tinyasr_pack_checksum_mismatch") return I18N.settings.tinyAsrChecksumFailed;
  return languageActionErrorMessage(error, fallback);
}

function packPercent(language: TinyAsrLanguage): number {
  const total = language.totalBytes || language.packSizeBytes;
  if (!total) return 0;
  return Math.min(100, Math.max(0, Math.round(((language.downloadedBytes ?? 0) / total) * 100)));
}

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
  onPrepared,
  onBusyChange,
  onSelectProfile,
  ...editor
}: Props) {
  const [selected, setSelected] = useState<{ language: SourceLanguage; context: symbol } | null>(null);
  const selectionKey = `${settings.activeProfileId}:${settings.sourceLanguage}`;
  const selectionContext = useMemo(() => Symbol(selectionKey), [selectionKey]);
  const [error, setError] = useState<{ context: symbol; message: string } | null>(null);
  const [packError, setPackError] = useState<string | null>(null);
  const [managerPackId, setManagerPackId] = useState<string | null | undefined>(undefined);
  const inFlight = useRef(false);
  const packInFlight = useRef(false);
  const mounted = useRef(false);
  const [busy, setBusy] = useState(false);
  const [packBusy, setPackBusy] = useState(false);
  const saveSettings = useStore(state => state.saveSettings);
  const switchSourceLanguage = useStore(state => state.switchSourceLanguage);
  const { beginToast } = useSettingsToast();
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const languages = support?.languages ?? [];
  const active = settings.activeProfileId === editor.profile.id && editor.profile.provider === "tinyAsr";
  const currentSource = active ? settings.sourceLanguage : sourceLanguage;
  const displayedSource = selected?.context === selectionContext ? selected.language : currentSource;
  const language = languages.find(item => item.sourceLanguage === displayedSource);
  const pickerDisabled = (active ? languageChangesDisabled ?? (editor.disabled || requiresStop) : editor.disabled || requiresStop) || editor.busy || busy || loading;
  const refreshDisabled = (resourceRefreshDisabled ?? editor.disabled) || editor.busy || busy || loading;
  const currentError = error?.context === selectionContext ? error.message : null;

  const runPackAction = async (action: () => Promise<TinyAsrSupport>, fallback: string) => {
    if (packInFlight.current) return;
    packInFlight.current = true;
    setPackError(null);
    setPackBusy(true);
    onBusyChange(true);
    try {
      const result = await action();
      if (mounted.current) onPrepared(result);
    } catch (cause) {
      const message = packErrorMessage(cause, fallback);
      if (mounted.current) setPackError(message);
    } finally {
      packInFlight.current = false;
      if (mounted.current) { setPackBusy(false); onBusyChange(false); }
    }
  };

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
    if (inFlight.current || pickerDisabled) return;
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
      if (mounted.current) {
        notify(I18N.settings.tinyAsrLanguageSelected);
        if (chosen.status !== "installed") {
          setPackError(null);
          setManagerPackId(chosen.packId);
        }
      }
    } catch (cause) {
      const message = languageActionErrorMessage(cause, I18N.settings.languageSaveFailed);
      if (mounted.current) { setError({ context: selectionContext, message }); notify(message, true); }
    } finally {
      inFlight.current = false;
      if (mounted.current) { setBusy(false); onBusyChange(false); }
    }
  };

  const disabled = editor.disabled || editor.busy || busy || requiresStop || loading;
  const packDisabled = disabled || packBusy;
  const displayedPackError = !language ? null : language.error ? packErrorMessage(language.error, I18N.settings.tinyAsrDownloadFailed) : null;
  const percent = language ? packPercent(language) : 0;
  const managerOpen = managerPackId !== undefined && Boolean(support?.available);
  const closeManager = () => { setManagerPackId(undefined); setPackError(null); };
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
        : !support?.available ? <InlineFeedback tone="info">{I18N.settings.tinyAsrUnavailable}</InlineFeedback>
        : <>
          <SettingsRow label={I18N.settings.sourceLanguage} description={I18N.settings.tinyAsrResourcesHelp}>
            <LanguageSelect label={I18N.settings.sourceLanguage} value={language?.sourceLanguage ?? displayedSource}
              valueLabel={language ? undefined : SOURCE_LANGUAGE_DISPLAY_NAMES[displayedSource]}
              disabled={pickerDisabled}
              options={languages.map(item => ({
                value: item.sourceLanguage,
                label: `${SOURCE_LANGUAGE_DISPLAY_NAMES[item.sourceLanguage]}${item.status === "installed" ? "" : ` · ${packStatusLabel(item)}`}`,
              }))}
              onChange={value => { void chooseLanguage(value); }} />
          </SettingsRow>
          {!language ? <InlineFeedback tone="info">{I18N.settings.tinyAsrLanguageUnsupported}</InlineFeedback>
            : <>
              <div className="tinyasr-resource-status tinyasr-pack-summary" role="status" data-pack-id={language.packId} data-pack-status={language.status}>
                <div className="tinyasr-pack-summary__copy">
                  <div className="tinyasr-pack-summary__title">
                    <span>{SOURCE_LANGUAGE_DISPLAY_NAMES[language.sourceLanguage]}</span>
                    <span className="tinyasr-pack-summary__status" data-status={language.status}>{packStatusLabel(language)}</span>
                  </div>
                  <div className="tinyasr-pack-summary__meta">
                    <span>{language.packId}</span>
                    <span>{formatPackSize(language.packSizeBytes)}</span>
                  </div>
                  {language.status === "downloading" && (
                    <span className="tinyasr-progress">
                      <progress value={language.downloadedBytes ?? 0} max={language.totalBytes || language.packSizeBytes} aria-label={I18N.settings.tinyAsrPackDownloading} />
                      <span>{percent}%</span>
                    </span>
                  )}
                  {language.status === "installed" && language.host && (
                    <span className="tinyasr-pack-summary__host">{I18N.settings.tinyAsrDownloadedFrom}: {language.host}</span>
                  )}
                </div>
                <button type="button" className="settings-button settings-button--quiet settings-button--compact"
                  disabled={disabled} onClick={() => { setPackError(null); setManagerPackId(language.packId); }}>
                  <Icon name="layers" />{I18N.settings.tinyAsrManageModels}
                </button>
              </div>
              <div className="apple-speech-connection-check">{typeof editor.connectionCheck === "function" ? editor.connectionCheck(language.status === "installed" ? undefined : null, language.sourceLanguage) : language.status === "installed" ? editor.connectionCheck : undefined}</div>
              {currentError && <InlineFeedback tone="error">{currentError}</InlineFeedback>}
              {displayedPackError && <InlineFeedback tone="error">{displayedPackError}</InlineFeedback>}
            </>}
        </>}
    </section>
    <TextTranslationEditor {...editor} connectionCheck={undefined}
      textConnectionCheck={language?.sourceLanguage === settings.sourceLanguage ? editor.textConnectionCheck : undefined}
      disabled={disabled} sourceLanguage={language?.sourceLanguage ?? displayedSource} targetLanguage={settings.targetLanguage} requiresStop={requiresStop} />
    {managerOpen && support && (
      <TinyAsrPackManager support={support} currentPackId={managerPackId ?? language?.packId ?? null}
        disabled={packDisabled} error={packError} onClose={closeManager}
        onDownload={pack => { void runPackAction(() => prepareTinyAsrPack(pack.languages[0].sourceLanguage), I18N.settings.tinyAsrDownloadFailed); }}
        onCancel={pack => { void runPackAction(() => cancelTinyAsrPackDownload(pack.id), I18N.settings.tinyAsrDownloadFailed); }}
        onDelete={pack => { void runPackAction(() => deleteTinyAsrPack(pack.id), I18N.settings.tinyAsrDeleteFailed); }} />
    )}
  </div>;
}
