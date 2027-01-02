import { useEffect, useMemo, useRef, useState, type ComponentProps } from "react";
import { Icon } from "../../../../../components/Icon";
import { LanguageSelect } from "../../../../../components/inputs/LanguageSelect";
import { I18N } from "../../../../../lib/i18n";
import {
  cancelTinyAsrPackDownload,
  deleteTinyAsrPack,
  pickTinyAsrModelDirectory,
  prepareTinyAsrPack,
  setTinyAsrModelDirectory,
} from "../../../../../lib/ipc";
import { languageActionErrorMessage } from "../../../../../lib/providers/connectionDiagnostics";
import { capabilitiesForProfile, sourceLanguagesForSettings } from "../../../../../lib/providers/providerCapabilities";
import { useStore } from "../../../../../lib/store";
import { SOURCE_LANGUAGE_DISPLAY_NAMES, type SettingsSnapshot, type SourceLanguage, type TinyAsrLanguage, type TinyAsrSupport } from "../../../../../lib/types";
import { SpeechAndTextCredentialEditor, TextTranslationEditor } from "../../credentials/SpeechAndTextCredentialEditor";
import { InlineFeedback, SettingsRow } from "../../../controls/SettingsPrimitives";
import { SettingsConfirmation } from "../../../controls/SettingsConfirmation";
import { SettingsHelp } from "../../../feedback/SettingsHelp";
import { useSettingsToast } from "../../../feedback/useSettingsToast";
import { TinyAsrPackManager } from "./TinyAsrPackManager";
import { isTinyAsrDownloadBusyError, packErrorMessage } from "./tinyAsrPacks";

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
  const [packErrorRevision, setPackErrorRevision] = useState<number | null>(null);
  const [directoryError, setDirectoryError] = useState<string | null>(null);
  const [pendingDirectory, setPendingDirectory] = useState<string | null | undefined>(undefined);
  const [managerPackId, setManagerPackId] = useState<string | null | undefined>(undefined);
  const inFlight = useRef(false);
  const packInFlight = useRef(false);
  const mounted = useRef(false);
  const parentBusy = useRef(false);
  const onBusyChangeRef = useRef(onBusyChange);
  const [busy, setBusy] = useState(false);
  const [packBusy, setPackBusy] = useState(false);
  const [directoryBusy, setDirectoryBusy] = useState(false);
  const supportRef = useRef(support);
  useEffect(() => { supportRef.current = support; }, [support]);
  const saveSettings = useStore(state => state.saveSettings);
  const switchSourceLanguage = useStore(state => state.switchSourceLanguage);
  const { beginToast } = useSettingsToast();
  useEffect(() => { onBusyChangeRef.current = onBusyChange; }, [onBusyChange]);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; if (parentBusy.current) onBusyChangeRef.current(false); }; }, []);
  const reportBusy = (value: boolean) => { parentBusy.current = value; onBusyChange(value); };
  const active = settings.activeProfileId === editor.profile.id && editor.profile.provider === "tinyAsr";
  const routeSources = active
    ? sourceLanguagesForSettings(settings)
    : capabilitiesForProfile(editor.profile, settings.targetLanguage).sourceLanguages;
  const languages = (support?.languages ?? []).filter(item => routeSources.includes(item.sourceLanguage));
  const requestedSource = active
    ? settings.sourceLanguage
    : editor.profile.languagePreset?.sourceLanguage ?? sourceLanguage;
  const currentSource = languages.some(item => item.sourceLanguage === requestedSource)
    ? requestedSource
    : !active && languages[0] ? languages[0].sourceLanguage : requestedSource;
  const displayedSource = selected?.context === selectionContext ? selected.language : currentSource;
  const language = languages.find(item => item.sourceLanguage === displayedSource) ?? (active ? undefined : languages[0]);
  const pickerDisabled = (active ? languageChangesDisabled ?? (editor.disabled || requiresStop) : editor.disabled || requiresStop) || editor.busy || busy || loading;
  const refreshDisabled = (resourceRefreshDisabled ?? editor.disabled) || editor.busy || busy || loading;
  const currentError = error?.context === selectionContext ? error.message : null;
  const anyDownloading = support?.languages.some(item => item.status === "downloading") ?? false;
  const hasInstalledPacks = support?.languages.some(item => item.installed) ?? false;
  const packErrorVisible = packError && (
    packErrorRevision === null
    || support?.revision === packErrorRevision
    || anyDownloading
  ) ? packError : null;

  const applyModelDirectory = async (action: () => Promise<TinyAsrSupport | null>) => {
    if (packInFlight.current || inFlight.current) return;
    packInFlight.current = true;
    setDirectoryError(null);
    setPackBusy(true);
    setDirectoryBusy(true);
    reportBusy(true);
    try {
      const result = await action();
      if (result === null) return;
      if (mounted.current) onPrepared(result);
    } catch (cause) {
      const message = isTinyAsrDownloadBusyError(cause)
        ? I18N.settings.tinyAsrDownloadBusy
        : languageActionErrorMessage(cause, I18N.settings.tinyAsrModelDirectoryFailed);
      if (mounted.current) setDirectoryError(message);
    } finally {
      packInFlight.current = false;
      reportBusy(false);
      if (mounted.current) {
        setPackBusy(false);
        setDirectoryBusy(false);
      }
    }
  };

  const runPackAction = async (action: () => Promise<TinyAsrSupport>, fallback: string) => {
    if (packInFlight.current) return;
    packInFlight.current = true;
    setPackError(null);
    setPackErrorRevision(null);
    setPackBusy(true);
    try {
      const result = await action();
      if (mounted.current) {
        const withDirectory = result.modelDirectory === undefined && support?.modelDirectory !== undefined
          ? { ...result, modelDirectory: support.modelDirectory } : result;
        const prepared = withDirectory.defaultModelDirectory === undefined && support?.defaultModelDirectory !== undefined
          ? { ...withDirectory, defaultModelDirectory: support.defaultModelDirectory } : withDirectory;
        onPrepared(prepared);
      }
    } catch (cause) {
      const message = packErrorMessage(cause, fallback);
      if (mounted.current) {
        setPackError(message);
        setPackErrorRevision(isTinyAsrDownloadBusyError(cause) ? support?.revision ?? null : null);
      }
      if (isTinyAsrDownloadBusyError(cause)) void onRetry().catch(() => undefined);
    } finally {
      packInFlight.current = false;
      if (mounted.current) setPackBusy(false);
    }
  };

  const refreshStatus = async () => {
    if (refreshDisabled || inFlight.current) return;
    inFlight.current = true;
    setError(null);
    setBusy(true);
    reportBusy(true);
    const notify = beginToast();
    try {
      await onRetry();
    } catch (cause) {
      const message = languageActionErrorMessage(cause, I18N.settings.tinyAsrLoadFailed);
      if (mounted.current) { setError({ context: selectionContext, message }); notify(message, true); }
    } finally {
      inFlight.current = false;
      if (mounted.current) { setBusy(false); reportBusy(false); }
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
    reportBusy(true);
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
        setSelected(null);
        notify(I18N.settings.tinyAsrLanguageSelected);
        if (chosen.status !== "installed") {
          setPackError(null);
          setPackErrorRevision(null);
          setManagerPackId(chosen.packId);
        }
      }
    } catch (cause) {
      const message = languageActionErrorMessage(cause, I18N.settings.languageSaveFailed);
      if (mounted.current) { setSelected(null); setError({ context: selectionContext, message }); notify(message, true); }
    } finally {
      inFlight.current = false;
      if (mounted.current) { setBusy(false); reportBusy(false); }
    }
  };

  const disabled = editor.disabled || editor.busy || busy || directoryBusy || requiresStop || loading;
  const packDisabled = disabled || packBusy;
  const displayedPackError = !language ? null : language.error ? packErrorMessage(language.error, I18N.settings.tinyAsrDownloadFailed) : null;
  const percent = language ? packPercent(language) : 0;
  const managerOpen = managerPackId !== undefined && Boolean(support?.available);
  const closeManager = () => { setManagerPackId(undefined); };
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
              <div className="tinyasr-resource-status tinyasr-pack-summary" data-pack-id={language.packId} data-pack-status={language.status}>
                <div className="tinyasr-pack-summary__copy" role="status">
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
                <div className="tinyasr-pack-summary__actions">
                  <button type="button" className="settings-button settings-button--quiet settings-button--compact"
                    disabled={disabled} onClick={() => setManagerPackId(language.packId)}>
                    <Icon name="layers" />{I18N.settings.tinyAsrManageModels}
                  </button>
                  <div className="tinyasr-connection-check">{typeof editor.connectionCheck === "function" ? editor.connectionCheck(language.status === "installed" ? undefined : null, language.sourceLanguage) : language.status === "installed" ? editor.connectionCheck : undefined}</div>
                </div>
              </div>
              {displayedPackError && <InlineFeedback tone="error">{displayedPackError}</InlineFeedback>}
            </>}
          {currentError && <InlineFeedback tone="error">{currentError}</InlineFeedback>}
          {support.modelDirectory && (
            <div className="tinyasr-model-directory">
              <div className="tinyasr-model-directory__label">{I18N.settings.tinyAsrModelDirectory}</div>
              <div className="tinyasr-model-directory__path" dir="ltr" title={support.modelDirectory}>{support.modelDirectory}</div>
              <div className="tinyasr-model-directory__actions">
                <button type="button" className="settings-button settings-button--quiet settings-button--compact"
                  disabled={disabled || packBusy || anyDownloading} onClick={() => void applyModelDirectory(async () => {
                    const picked = await pickTinyAsrModelDirectory();
                    if (picked === null) return null;
                    const latest = supportRef.current;
                    const installed = latest?.languages.some(item => item.installed) ?? false;
                    if (picked !== latest?.modelDirectory && installed) {
                      setPendingDirectory(picked);
                      return null;
                    }
                    return setTinyAsrModelDirectory(picked, false);
                  })}>
                  {I18N.settings.tinyAsrChangeModelDirectory}
                </button>
                {support.defaultModelDirectory && support.modelDirectory !== support.defaultModelDirectory && (
                  <button type="button" className="settings-button settings-button--quiet settings-button--compact"
                    disabled={disabled || packBusy || anyDownloading} onClick={() => {
                      if (supportRef.current?.languages.some(item => item.installed) ?? hasInstalledPacks) {
                        setPendingDirectory(null);
                        return;
                      }
                      void applyModelDirectory(() => setTinyAsrModelDirectory(null, false));
                    }}>
                    {I18N.settings.tinyAsrUseDefaultModelDirectory}
                  </button>
                )}
              </div>
              {directoryError && <InlineFeedback tone="error">{directoryError}</InlineFeedback>}
            </div>
          )}
        </>}
    </section>
    <TextTranslationEditor {...editor} connectionCheck={undefined}
      textConnectionCheck={language?.sourceLanguage === settings.sourceLanguage ? editor.textConnectionCheck : undefined}
      disabled={disabled} sourceLanguage={language?.sourceLanguage ?? displayedSource} targetLanguage={settings.targetLanguage} requiresStop={requiresStop} />
    {pendingDirectory !== undefined && support && (
      <SettingsConfirmation
        variant="default"
        message={I18N.settings.tinyAsrMigrateModelsQuestion}
        confirmLabel={I18N.settings.tinyAsrMigrateModels}
        confirmIcon="download"
        cancelLabel={I18N.settings.cancel}
        disabled={disabled || packBusy}
        extraAction={{
          label: I18N.settings.tinyAsrDoNotMigrate,
          onClick: () => {
            const target = pendingDirectory ?? null;
            setPendingDirectory(undefined);
            void applyModelDirectory(() => setTinyAsrModelDirectory(target, false));
          },
        }}
        onCancel={() => setPendingDirectory(undefined)}
        onConfirm={() => {
          const target = pendingDirectory ?? null;
          setPendingDirectory(undefined);
          void applyModelDirectory(() => setTinyAsrModelDirectory(target, true));
        }}
      >
        <p className="tinyasr-migrate-destination">
          <span>{I18N.settings.tinyAsrModelDirectory}</span>
          <code dir="ltr">{pendingDirectory ?? support.defaultModelDirectory ?? support.modelDirectory}</code>
        </p>
      </SettingsConfirmation>
    )}
    {managerOpen && support && (
      <TinyAsrPackManager support={support} currentPackId={managerPackId ?? language?.packId ?? null}
        disabled={packDisabled} error={packErrorVisible} onClose={closeManager}
        onDownload={pack => {
          if (support.languages.some(item => item.status === "downloading")) {
            setPackError(I18N.settings.tinyAsrDownloadBusy);
            setPackErrorRevision(support.revision);
            return;
          }
          void runPackAction(() => prepareTinyAsrPack(pack.languages[0].sourceLanguage), I18N.settings.tinyAsrDownloadFailed);
        }}
        onCancel={pack => { void runPackAction(() => cancelTinyAsrPackDownload(pack.id), I18N.settings.tinyAsrDownloadFailed); }}
        onDelete={pack => { void runPackAction(() => deleteTinyAsrPack(pack.id), I18N.settings.tinyAsrDeleteFailed); }} />
    )}
  </div>;
}
