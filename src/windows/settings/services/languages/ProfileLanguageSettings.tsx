import { OsuLanguagePreset } from "./OsuLanguagePreset";
import { useLanguageNormalizationToast } from "./useLanguageNormalizationToast";
import { useEffect, useMemo, useRef, useState } from "react";
import { LanguageSelect } from "../../../../components/inputs/LanguageSelect";
import { speechLanguageGuidance, targetLanguageOptionLabel } from "../../../../lib/providers/speechLanguageGuidance";
import { I18N } from "../../../../lib/i18n";
import { languageActionErrorMessage } from "../../../../lib/providers/connectionDiagnostics";
import { activeServiceProfile, sourceLanguagesForSettings, targetLanguagesForSettings, textTranslationForProfile } from "../../../../lib/providers/providerCapabilities";
import { useStore } from "../../../../lib/store";
import { type SettingsDraft, type SettingsSnapshot, type SourceLanguage } from "../../../../lib/types";
import { SettingsHelp } from "../../feedback/SettingsHelp";
import { SettingsRow } from "../../controls/SettingsPrimitives";
import { useSettingsToast } from "../../feedback/useSettingsToast";
import { useTinyAsrSupport } from "../providers/tinyasr/useTinyAsrSupport";

interface ProfileLanguageSettingsProps {
  settings: SettingsSnapshot;
  busy?: boolean;
  onOpenAppleResources?: () => void;
  onOpenTinyAsrResources?: () => void;
  hideSourceLanguage?: boolean;
  embedded?: boolean;
  onBusyChange?: (busy: boolean) => void;
}

/** Explicit language preferences belong to the active service. */
export function ProfileLanguageSettings({
  settings, busy: parentBusy = false, onOpenAppleResources, onOpenTinyAsrResources,
  hideSourceLanguage = false, embedded = false, onBusyChange,
}: ProfileLanguageSettingsProps) {
  const saveSettings = useStore(state => state.saveSettings);
  const switchSourceLanguage = useStore(state => state.switchSourceLanguage);
  const switchTargetLanguage = useStore(state => state.switchTargetLanguage);
  const sessionOwnsLanguages = useStore(state => state.session.isActive || state.session.isPaused);
  const [saving, setSaving] = useState(false);
  const busy = parentBusy || saving;
  const { beginToast } = useSettingsToast();
  const trackLanguageChange = useLanguageNormalizationToast(settings);
  const inFlight = useRef(false);
  const mounted = useRef(false);
  const busyCallback = useRef(onBusyChange);
  useEffect(() => { busyCallback.current = onBusyChange; }, [onBusyChange]);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; if (inFlight.current) busyCallback.current?.(false); }; }, []);
  const guidance = speechLanguageGuidance(settings);
  const sources = sourceLanguagesForSettings(settings);
  const activeProfile = activeServiceProfile(settings);
  const appleSpeech = activeProfile?.provider === "appleSpeech";
  const tinyAsrActive = activeProfile?.provider === "tinyAsr";
  const tinyAsr = useTinyAsrSupport(tinyAsrActive);
  const tinyAsrAvailable = tinyAsrActive && tinyAsr.support?.available === true;
  const tinyAsrLanguage = tinyAsrAvailable
    ? tinyAsr.support?.languages.find(language => language.sourceLanguage === settings.sourceLanguage)
    : undefined;
  const autoNeedsLanguagePack = tinyAsrAvailable && settings.sourceLanguage === "auto"
    && !tinyAsr.support!.languages.some(language => language.sourceLanguage !== "auto" && language.installed);
  const tinyAsrNeedsPack = Boolean((tinyAsrLanguage && tinyAsrLanguage.status !== "installed") || autoNeedsLanguagePack);
  const tinyAsrNotice = tinyAsrLanguage?.status === "not_installed" || autoNeedsLanguagePack
    ? I18N.settings.tinyAsrAssetsMissing : null;
  const sourceOptionLabel = (value: SourceLanguage) => {
    const label = guidance.optionLabel(value);
    if (!tinyAsrActive) return label;
    const language = tinyAsr.support?.languages.find(item => item.sourceLanguage === value);
    if (!language || language.status === "installed") return label;
    return `${label} · ${language.status === "downloading" ? I18N.settings.tinyAsrPackDownloading : I18N.settings.tinyAsrPackNotInstalled}`;
  };
  // Invalidate an open preset even for a same-service switch, without passing profile data.
  const osuPreset = useMemo(() => {
    if (!activeProfile) return null;
    const { provider } = activeProfile;
    if (provider !== "googleGeminiLive" && provider !== "openAIRealtime") return null;
    if (activeProfile.credentialState !== "present" || (activeProfile.speechTranslationMode ?? "simultaneous") !== "simultaneous") return null;
    return { provider, target: settings.targetLanguage } as const;
  }, [activeProfile, settings.targetLanguage]);
  const appleTranslation = activeProfile && textTranslationForProfile(activeProfile) === "apple";
  const sourceNotice = sources.length === 0 && appleSpeech
    ? I18N.settings.appleSpeechNoReadyLanguages : guidance.notice;
  const tinyAsrResourcesAction = tinyAsrNeedsPack ? onOpenTinyAsrResources : undefined;
  const hasSourceFeedback = Boolean(sourceNotice || tinyAsrNotice || (appleSpeech && onOpenAppleResources) || tinyAsrResourcesAction);
  const targets = targetLanguagesForSettings(settings);
  const skipped = settings.targetLanguage === "original";
  const save = async (draft: SettingsDraft) => {
    if (busy || inFlight.current) return;
    inFlight.current = true;
    setSaving(true);
    busyCallback.current?.(true);
    const notify = beginToast();
    const finishLanguageChange = trackLanguageChange(draft.targetLanguage, notify);
    try {
      if (sessionOwnsLanguages) {
        if (draft.sourceLanguage !== undefined) await switchSourceLanguage(draft.sourceLanguage);
        else if (draft.targetLanguage !== undefined) await switchTargetLanguage(draft.targetLanguage);
      } else {
        await saveSettings(draft);
      }
      if (mounted.current) notify(I18N.settings.languageSaved);
      finishLanguageChange(true);
    } catch (error) {
      finishLanguageChange(false);
      if (mounted.current) notify(languageActionErrorMessage(error, I18N.settings.languageSaveFailed), true);
    } finally {
      inFlight.current = false;
      if (mounted.current) { setSaving(false); busyCallback.current?.(false); }
    }
  };
  if (!embedded && hideSourceLanguage && skipped && targets.every(target => target === "original")) return null;
  const controls = <>
    {!hideSourceLanguage && <SettingsRow label={I18N.settings.sourceLanguage} description={guidance.help} feedback={hasSourceFeedback && <>
      {sourceNotice && <span className="recognition-language-notice">{sourceNotice}</span>}
      {tinyAsrNotice && <span className="recognition-language-notice">{tinyAsrNotice}</span>}
      {appleSpeech && onOpenAppleResources && <button type="button" className="settings-link" onClick={onOpenAppleResources}>{I18N.settings.appleSpeechOpenResources}</button>}
      {tinyAsrResourcesAction && <button type="button" className="settings-link" onClick={tinyAsrResourcesAction}>{I18N.settings.tinyAsrOpenResources}</button>}
    </>}>
      <LanguageSelect label={I18N.settings.sourceLanguage} value={settings.sourceLanguage} valueLabel={appleSpeech || appleTranslation ? guidance.optionLabel(settings.sourceLanguage) : undefined}
        disabled={sources.length === 1 && sources[0] === settings.sourceLanguage} busy={busy}
        options={sources.map(value => ({ value, label: sourceOptionLabel(value) }))}
        onChange={value => { const sourceLanguage = sources.find(language => language === value); if (sourceLanguage) void save({ sourceLanguage }); }} />
    </SettingsRow>}
    <SettingsRow label={I18N.settings.translateTo} description={I18N.settings.translationConfiguredHelp}>
      <LanguageSelect label={I18N.settings.translateTo} value={settings.targetLanguage} valueLabel={appleTranslation ? targetLanguageOptionLabel(settings, settings.targetLanguage) : undefined}
        disabled={targets.length === 1 && targets[0] === settings.targetLanguage} busy={busy}
        options={targets.map(value => ({ value, label: targetLanguageOptionLabel(settings, value) }))}
        onChange={value => { const targetLanguage = targets.find(language => language === value); if (targetLanguage) void save({ targetLanguage }); }} />
    </SettingsRow>
  </>;
  if (embedded) return <div className="apple-translation-language-controls" aria-busy={busy}>{controls}</div>;
  return <section id="translation-languages" className="profile-language-settings" aria-labelledby="translation-languages-title" aria-busy={busy}>
    <header className="profile-language-settings__heading"><h3 id="translation-languages-title">{I18N.settings.currentLanguagesTitle}</h3><SettingsHelp text={guidance.catalogHelp} label={I18N.settings.helpLabel} /></header>
    {controls}
    {!busy && osuPreset && settings.sourceLanguage === "auto" && targets.includes(settings.targetLanguage) &&
      <OsuLanguagePreset preset={osuPreset} />}
  </section>;
}
