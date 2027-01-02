// @vitest-environment happy-dom
import { act, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi, type Mock } from "vitest";
import { I18N, setStoredUiLanguage } from "../../../../../lib/i18n";
import {
  cancelTinyAsrPackDownload,
  deleteTinyAsrPack,
  pickTinyAsrModelDirectory,
  prepareTinyAsrPack,
  setTinyAsrModelDirectory,
} from "../../../../../lib/ipc";
import { useStore } from "../../../../../lib/store";
import { SOURCE_LANGUAGE_DISPLAY_NAMES, type ServiceProfile, type SettingsSnapshot, type SourceLanguage, type TinyAsrSupport } from "../../../../../lib/types";
import { TinyAsrSettings } from "./TinyAsrSettings";
import { SettingsToastRegion } from "../../../feedback/SettingsToast";

vi.mock("../../../../../lib/ipc", async importOriginal => ({
  ...await importOriginal<typeof import("../../../../../lib/ipc")>(),
  getTinyAsrSupport: vi.fn(),
  pickTinyAsrModelDirectory: vi.fn(),
  prepareTinyAsrPack: vi.fn(),
  cancelTinyAsrPackDownload: vi.fn(),
  deleteTinyAsrPack: vi.fn(),
  setTinyAsrModelDirectory: vi.fn(),
  listenTinyAsrPack: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("../../credentials/SpeechAndTextCredentialEditor", () => ({
  TextTranslationEditor: ({ disabled, sourceLanguage }: { disabled: boolean; sourceLanguage: SourceLanguage }) =>
    <div data-testid="translation-editor" aria-disabled={disabled} data-source-language={sourceLanguage} />,
}));

const initial = useStore.getState();
const profile: ServiceProfile = { id: "tiny", name: "TinyAsr", provider: "tinyAsr", credentialState: "present", textTranslation: "followService" };
const support: TinyAsrSupport = { available: true, revision: 1, languages: [
  { sourceLanguage: "zh", packId: "zh", modelLanguage: "zh-Hans", packSizeBytes: 37_248_428 + 1_936_861, status: "not_installed", installed: false, downloading: false },
  { sourceLanguage: "en", packId: "en-es-it-pt", modelLanguage: "en", packSizeBytes: 32_201_841 + 1_936_861, status: "not_installed", installed: false, downloading: false },
  { sourceLanguage: "en-GB", packId: "en-es-it-pt", modelLanguage: "en", packSizeBytes: 32_201_841 + 1_936_861, status: "not_installed", installed: false, downloading: false },
] };
let host: HTMLDivElement, root: Root;
let props: ComponentProps<typeof TinyAsrSettings>;
let save: Mock<typeof initial.saveSettings>;
let switchSource: Mock<typeof initial.switchSourceLanguage>;

function settings(): SettingsSnapshot {
  return { ...initial.settings, profiles: [profile], activeProfileId: profile.id, sourceLanguage: "en", targetLanguage: "original",
    languageCapabilities: { profileId: profile.id, provider: "tinyAsr", textTranslation: "followService", targetLanguage: "original", sourceLanguages: ["auto", "zh", "en", "en-GB"], targetLanguages: ["original"], tinyAsrSupportRevision: 1 } };
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  Element.prototype.scrollIntoView = vi.fn();
  setStoredUiLanguage("en");
  save = vi.fn<typeof initial.saveSettings>().mockResolvedValue(undefined);
  switchSource = vi.fn<typeof initial.switchSourceLanguage>().mockResolvedValue(undefined);
  useStore.setState({ ...initial, settings: settings(), saveSettings: save, switchSourceLanguage: switchSource }, true);
  props = { profile, settings: settings(), sourceLanguage: "en", support, loading: false, failed: false,
    inputId: "synthetic-tinyasr", disabled: false, busy: false, feedback: null, confirmingDelete: false,
    onRetry: vi.fn().mockResolvedValue(undefined), onPrepared: vi.fn(), onBusyChange: vi.fn(), onSelectProfile: vi.fn().mockResolvedValue(undefined),
    onSave: vi.fn().mockResolvedValue(undefined), onRequestDelete: vi.fn(), onConfirmDelete: vi.fn().mockResolvedValue(undefined), onCancelDelete: vi.fn() };
  vi.mocked(prepareTinyAsrPack).mockReset();
  vi.mocked(cancelTinyAsrPackDownload).mockReset();
  vi.mocked(deleteTinyAsrPack).mockReset();
  vi.mocked(pickTinyAsrModelDirectory).mockReset();
  vi.mocked(setTinyAsrModelDirectory).mockReset();
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount()); host.remove();
  useStore.setState(initial, true); setStoredUiLanguage("system"); vi.unstubAllGlobals();
});
async function render(overrides: Partial<typeof props> = {}) {
  props = { ...props, ...overrides };
  await act(async () => root.render(<><TinyAsrSettings {...props} /><SettingsToastRegion /></>));
}
function buttonByText(text: string, scope: ParentNode = document): HTMLButtonElement | undefined {
  return [...scope.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === text);
}
async function choose(source: SourceLanguage) {
  await act(async () => host.querySelector<HTMLButtonElement>('[role="combobox"]')!.click());
  const choice = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find(option => option.textContent?.startsWith(SOURCE_LANGUAGE_DISPLAY_NAMES[source]))!;
  await act(async () => choice.click());
}
function dialog(): HTMLElement | null {
  return document.querySelector<HTMLElement>('[role="dialog"]');
}
async function openManager() {
  await act(async () => buttonByText(I18N.settings.tinyAsrManageModels, host)!.click());
}

it("changes the TinyAsr model directory and restores the default", async () => {
  const defaultDir = "C:/app-data/models/tinyasr";
  const customDir = "D:/mimi-models";
  const initialSupport: TinyAsrSupport = { ...support, modelDirectory: defaultDir, defaultModelDirectory: defaultDir };
  const customSupport: TinyAsrSupport = { ...initialSupport, revision: 2, modelDirectory: customDir };
  vi.mocked(pickTinyAsrModelDirectory).mockResolvedValue(customDir);
  vi.mocked(setTinyAsrModelDirectory).mockResolvedValue(customSupport);
  await render({ support: initialSupport });
  expect(host.textContent).toContain(defaultDir);
  expect(buttonByText(I18N.settings.tinyAsrUseDefaultModelDirectory, host)).toBeUndefined();
  await act(async () => buttonByText(I18N.settings.tinyAsrChangeModelDirectory, host)!.click());
  expect(pickTinyAsrModelDirectory).toHaveBeenCalledOnce();
  expect(setTinyAsrModelDirectory).toHaveBeenCalledExactlyOnceWith(customDir, false);
  expect(props.onPrepared).toHaveBeenCalledExactlyOnceWith(customSupport);

  vi.mocked(setTinyAsrModelDirectory).mockResolvedValue(initialSupport);
  await render({ support: customSupport });
  expect(host.textContent).toContain(customDir);
  await act(async () => buttonByText(I18N.settings.tinyAsrUseDefaultModelDirectory, host)!.click());
  expect(setTinyAsrModelDirectory).toHaveBeenLastCalledWith(null, false);
});

it("asks before migrating installed packs and honors cancel, skip, and migrate choices", async () => {
  const defaultDir = "C:/app-data/models/tinyasr";
  const customDir = "D:/mimi-models";
  const installedSupport: TinyAsrSupport = {
    ...support,
    modelDirectory: defaultDir,
    defaultModelDirectory: defaultDir,
    languages: support.languages.map(language => language.sourceLanguage === "en"
      ? { ...language, status: "installed", installed: true } : language),
  };
  const customSupport: TinyAsrSupport = { ...installedSupport, revision: 2, modelDirectory: customDir };
  vi.mocked(pickTinyAsrModelDirectory).mockResolvedValue(customDir);
  vi.mocked(setTinyAsrModelDirectory).mockResolvedValueOnce(customSupport).mockResolvedValueOnce(installedSupport);
  await render({ support: installedSupport });
  await act(async () => buttonByText(I18N.settings.tinyAsrChangeModelDirectory, host)!.click());
  expect(setTinyAsrModelDirectory).not.toHaveBeenCalled();
  let prompt = dialog()!;
  expect(prompt.textContent).toContain(I18N.settings.tinyAsrMigrateModelsQuestion);
  expect(prompt.textContent).toContain(customDir);
  await act(async () => buttonByText(I18N.settings.cancel, prompt)!.click());
  expect(dialog()).toBeNull();
  expect(setTinyAsrModelDirectory).not.toHaveBeenCalled();

  await act(async () => buttonByText(I18N.settings.tinyAsrChangeModelDirectory, host)!.click());
  prompt = dialog()!;
  await act(async () => buttonByText(I18N.settings.tinyAsrDoNotMigrate, prompt)!.click());
  expect(setTinyAsrModelDirectory).toHaveBeenNthCalledWith(1, customDir, false);
  expect(props.onPrepared).toHaveBeenCalledWith(customSupport);

  await render({ support: customSupport });
  await act(async () => buttonByText(I18N.settings.tinyAsrUseDefaultModelDirectory, host)!.click());
  prompt = dialog()!;
  expect(prompt.textContent).toContain(defaultDir);
  await act(async () => buttonByText(I18N.settings.tinyAsrMigrateModels, prompt)!.click());
  expect(setTinyAsrModelDirectory).toHaveBeenNthCalledWith(2, null, true);
});

it("keeps the model directory when a pack action returns a snapshot without directory fields", async () => {
  const defaultDir = "C:/app-data/models/tinyasr";
  const withDirectory: TinyAsrSupport = { ...support, modelDirectory: defaultDir, defaultModelDirectory: defaultDir };
  const directoryless: TinyAsrSupport = {
    ...support,
    revision: 2,
    languages: support.languages.map(language => language.packId === "en-es-it-pt"
      ? { ...language, status: "installed", installed: true } : language),
  };
  vi.mocked(prepareTinyAsrPack).mockResolvedValue(directoryless);
  await render({ support: withDirectory });
  await openManager();
  const englishRow = dialog()!.querySelector<HTMLElement>('[data-pack-id="en-es-it-pt"]')!;
  await act(async () => buttonByText(I18N.settings.tinyAsrDownload, englishRow)!.click());
  expect(props.onPrepared).toHaveBeenCalledExactlyOnceWith({
    ...directoryless,
    modelDirectory: defaultDir,
    defaultModelDirectory: defaultDir,
  });
});

it("cancels a directory change and reports directory failures", async () => {
  const initialSupport: TinyAsrSupport = { ...support, modelDirectory: "C:/app-data/models/tinyasr", defaultModelDirectory: "C:/app-data/models/tinyasr" };
  vi.mocked(pickTinyAsrModelDirectory).mockResolvedValueOnce(null);
  await render({ support: initialSupport });
  await act(async () => buttonByText(I18N.settings.tinyAsrChangeModelDirectory, host)!.click());
  expect(setTinyAsrModelDirectory).not.toHaveBeenCalled();

  vi.mocked(pickTinyAsrModelDirectory).mockResolvedValueOnce("D:/mimi-models");
  vi.mocked(setTinyAsrModelDirectory).mockRejectedValueOnce(new Error("tinyasr_model_directory_unwritable"));
  await act(async () => buttonByText(I18N.settings.tinyAsrChangeModelDirectory, host)!.click());
  expect(host.textContent).toContain(I18N.settings.tinyAsrModelDirectoryFailed);
});

it("shows the selected language's pack summary with a model management entry instead of inline actions", async () => {
  await render();
  const section = host.querySelector<HTMLElement>("#tinyasr-resources")!;
  expect(section.querySelectorAll('[role="combobox"]')).toHaveLength(1);
  const status = section.querySelector(".tinyasr-resource-status")!;
  expect(status.getAttribute("data-pack-id")).toBe("en-es-it-pt");
  expect(status.getAttribute("data-pack-status")).toBe("not_installed");
  expect(status.textContent).toContain("en-es-it-pt");
  expect(status.textContent).toContain("32.6 MB");
  expect(status.textContent).toContain(I18N.settings.tinyAsrPackNotInstalled);
  const live = section.querySelector(".tinyasr-pack-summary__copy")!;
  expect(live.getAttribute("role")).toBe("status");
  expect(live.querySelector("button")).toBeNull();
  expect(buttonByText(I18N.settings.tinyAsrManageModels, section)).not.toBeUndefined();
  expect(buttonByText(I18N.settings.tinyAsrDownload, section)).toBeUndefined();
  expect(host.querySelector('[data-testid="translation-editor"]')).not.toBeNull();
  expect(dialog()).toBeNull();
  expect(prepareTinyAsrPack).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
});

it("opens the model manager dialog, lists packs grouped by language, and searches by language", async () => {
  await render();
  await openManager();
  const modal = dialog()!;
  expect(modal).not.toBeNull();
  expect(modal.textContent).toContain(I18N.settings.tinyAsrModelsTitle);
  const rows = [...modal.querySelectorAll<HTMLElement>("[data-pack-id]")];
  expect(rows.map(row => row.getAttribute("data-pack-id"))).toEqual(["zh", "en-es-it-pt"]);
  const english = rows[1];
  expect(english.textContent).toContain(SOURCE_LANGUAGE_DISPLAY_NAMES.en);
  expect(english.textContent).not.toContain(`${SOURCE_LANGUAGE_DISPLAY_NAMES.en} · ${SOURCE_LANGUAGE_DISPLAY_NAMES["en-GB"]}`);
  expect(english.textContent).toContain("32.6 MB");
  expect(english.textContent).toContain(I18N.settings.tinyAsrPackNotInstalled);
  const search = modal.querySelector<HTMLInputElement>('input[type="search"]')!;
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(search, SOURCE_LANGUAGE_DISPLAY_NAMES.zh);
    search.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect([...modal.querySelectorAll<HTMLElement>("[data-pack-id]")].map(row => row.getAttribute("data-pack-id"))).toEqual(["zh"]);
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(search, "no-such-language");
    search.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(modal.querySelectorAll("[data-pack-id]")).toHaveLength(0);
  expect(modal.textContent).toContain(I18N.settings.tinyAsrNoMatchingLanguages);
});

it("opens the model manager when a language without an installed pack is selected", async () => {
  await render();
  await choose("zh");
  expect(switchSource).toHaveBeenCalledExactlyOnceWith("zh");
  const modal = dialog()!;
  expect(modal).not.toBeNull();
  expect(modal.querySelector(".is-current")?.getAttribute("data-pack-id")).toBe("zh");
});

it("does not open the model manager when selecting a language whose pack is installed", async () => {
  const installed: TinyAsrSupport = {
    ...support,
    languages: support.languages.map(language => language.sourceLanguage === "zh"
      ? { ...language, status: "installed", installed: true } : language),
  };
  await render({ support: installed });
  await choose("zh");
  expect(switchSource).toHaveBeenCalledExactlyOnceWith("zh");
  expect(dialog()).toBeNull();
});

it("limits the source picker to mapped TinyAsr languages", async () => {
  await render();
  await act(async () => host.querySelector<HTMLButtonElement>('[role="combobox"]')!.click());
  const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map(option => option.textContent);
  expect(options).toEqual([
    `${SOURCE_LANGUAGE_DISPLAY_NAMES.zh} · ${I18N.settings.tinyAsrPackNotInstalled}`,
    `${SOURCE_LANGUAGE_DISPLAY_NAMES.en} · ${I18N.settings.tinyAsrPackNotInstalled}`,
    `${SOURCE_LANGUAGE_DISPLAY_NAMES["en-GB"]} · ${I18N.settings.tinyAsrPackNotInstalled}`,
  ]);
  expect(options.join(" ")).not.toContain("Auto");
});

it("offers automatic detection and opens the shared detection model in the manager", async () => {
  const autoSupport: TinyAsrSupport = {
    ...support,
    languages: [
      { sourceLanguage: "auto", packId: "tinylid", modelLanguage: "auto", packSizeBytes: 5_814_857, status: "not_installed", installed: false, downloading: false },
      ...support.languages,
    ],
  };
  await render({ support: autoSupport });
  await choose("auto");
  expect(switchSource).toHaveBeenCalledExactlyOnceWith("auto");
  const row = dialog()!.querySelector<HTMLElement>('[data-pack-id="tinylid"]')!;
  expect(row.textContent).toContain(SOURCE_LANGUAGE_DISPLAY_NAMES.auto);
  expect(row.textContent).toContain(I18N.settings.tinyAsrPackNotInstalled);
  expect(buttonByText(I18N.settings.tinyAsrDownload, row)).not.toBeUndefined();
});

it("filters TinyAsr source options through the profile translation route", async () => {
  const deepLProfile: ServiceProfile = { ...profile, textTranslation: "deepL" };
  const deepL: SettingsSnapshot = {
    ...settings(),
    profiles: [deepLProfile],
    targetLanguage: "zh",
    languageCapabilities: {
      profileId: deepLProfile.id,
      provider: "tinyAsr",
      textTranslation: "deepL",
      targetLanguage: "zh",
      sourceLanguages: ["en"],
      targetLanguages: ["zh"],
      tinyAsrSupportRevision: 1,
    },
  };
  const autoSupport: TinyAsrSupport = {
    ...support,
    languages: [
      { sourceLanguage: "auto", packId: "tinylid", modelLanguage: "auto", packSizeBytes: 5_814_857, status: "not_installed", installed: false, downloading: false },
      ...support.languages,
    ],
  };
  await render({ profile: deepLProfile, settings: deepL, support: autoSupport });
  await act(async () => host.querySelector<HTMLButtonElement>('[role="combobox"]')!.click());
  const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map(option => option.textContent);
  expect(options).toEqual([`${SOURCE_LANGUAGE_DISPLAY_NAMES.en} · ${I18N.settings.tinyAsrPackNotInstalled}`]);
});

it("filters source options by route capabilities for an inactive profile", async () => {
  const deepLProfile: ServiceProfile = { ...profile, textTranslation: "deepL" };
  const other: ServiceProfile = { id: "other", name: "Other", provider: "openAIRealtime", credentialState: "present" };
  const autoSupport: TinyAsrSupport = {
    ...support,
    languages: [
      { sourceLanguage: "auto", packId: "tinylid", modelLanguage: "auto", packSizeBytes: 100, status: "not_installed", installed: false, downloading: false },
      ...support.languages,
    ],
  };
  const inactiveSettings: SettingsSnapshot = {
    ...settings(),
    profiles: [deepLProfile, other],
    activeProfileId: other.id,
    targetLanguage: "ja",
    languageCapabilities: undefined,
  };
  await render({ profile: deepLProfile, settings: inactiveSettings, support: autoSupport, sourceLanguage: "en" });
  await act(async () => host.querySelector<HTMLButtonElement>('[role="combobox"]')!.click());
  const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map(option => option.textContent ?? "");
  expect(options.some(option => option.startsWith(SOURCE_LANGUAGE_DISPLAY_NAMES.auto))).toBe(false);
  expect(options.some(option => option.startsWith(SOURCE_LANGUAGE_DISPLAY_NAMES.en))).toBe(true);
});

it("selects an inactive TinyAsr profile's source language through profile selection", async () => {
  const other: ServiceProfile = { id: "other", name: "Other", provider: "openAIRealtime", credentialState: "present" };
  await render({ settings: { ...props.settings, profiles: [profile, other], activeProfileId: other.id, languageCapabilities: undefined } });
  await choose("zh");
  expect(props.onSelectProfile).toHaveBeenCalledExactlyOnceWith(profile.id, "zh");
  expect(switchSource).not.toHaveBeenCalled();
});

it("keeps an inactive TinyAsr profile's pack manager available when the active source is unmapped", async () => {
  const other: ServiceProfile = { id: "other", name: "Other", provider: "openAIRealtime", credentialState: "present" };
  const preset: ServiceProfile = { ...profile, languagePreset: { sourceLanguage: "zh", targetLanguage: "original" } };
  await render({ profile: preset, settings: { ...props.settings, profiles: [preset, other], activeProfileId: other.id, sourceLanguage: "auto", languageCapabilities: undefined } });
  expect(host.textContent).not.toContain(I18N.settings.tinyAsrLanguageUnsupported);
  expect(host.querySelector(".tinyasr-resource-status")!.getAttribute("data-pack-id")).toBe("zh");
  expect(buttonByText(I18N.settings.tinyAsrManageModels, host)).not.toBeUndefined();
  await openManager();
  expect(dialog()).not.toBeNull();
});

it("downloads, cancels and deletes a pack from the model manager", async () => {
  const downloading: TinyAsrSupport = {
    ...support,
    revision: 2,
    languages: support.languages.map(language => language.packId === "en-es-it-pt"
      ? { ...language, status: "downloading", downloading: true, downloadedBytes: 500, totalBytes: 1000, host: "hf-mirror.com" }
      : language),
  };
  const installed: TinyAsrSupport = {
    ...support,
    revision: 3,
    languages: support.languages.map(language => language.packId === "en-es-it-pt"
      ? { ...language, status: "installed", installed: true, downloadedBytes: 1000, totalBytes: 1000, host: "huggingface.co" }
      : language),
  };
  const notInstalled: TinyAsrSupport = { ...support, revision: 4 };
  vi.mocked(prepareTinyAsrPack).mockResolvedValue(downloading);
  await render();
  await openManager();
  const englishRow = dialog()!.querySelector<HTMLElement>('[data-pack-id="en-es-it-pt"]')!;
  await act(async () => buttonByText(I18N.settings.tinyAsrDownload, englishRow)!.click());
  expect(prepareTinyAsrPack).toHaveBeenCalledExactlyOnceWith("en");
  expect(props.onPrepared).toHaveBeenCalledExactlyOnceWith(downloading);

  await render({ support: downloading });
  const progress = dialog()!.querySelector<HTMLProgressElement>(".tinyasr-progress progress")!;
  expect(progress.value).toBe(500);
  expect(progress.max).toBe(1000);
  expect(dialog()!.querySelector(".tinyasr-progress")!.textContent).toContain("50%");
  const downloadingRow = dialog()!.querySelector<HTMLElement>('[data-pack-id="en-es-it-pt"]')!;
  expect(buttonByText(I18N.settings.tinyAsrDownload, downloadingRow)).toBeUndefined();
  vi.mocked(cancelTinyAsrPackDownload).mockResolvedValue(notInstalled);
  await act(async () => buttonByText(I18N.settings.historyCancel, dialog()!)!.click());
  expect(cancelTinyAsrPackDownload).toHaveBeenCalledExactlyOnceWith("en-es-it-pt");
  expect(props.onPrepared).toHaveBeenLastCalledWith(notInstalled);

  await render({ support: installed });
  expect(dialog()!.textContent).toContain(I18N.settings.tinyAsrDownloadedFrom);
  expect(dialog()!.textContent).toContain("huggingface.co");
  expect(dialog()!.querySelector("progress")).toBeNull();
  vi.mocked(deleteTinyAsrPack).mockResolvedValue(notInstalled);
  await act(async () => buttonByText(I18N.settings.profileActionDelete, dialog()!)!.click());
  expect(deleteTinyAsrPack).toHaveBeenCalledExactlyOnceWith("en-es-it-pt");
  expect(props.onPrepared).toHaveBeenLastCalledWith(notInstalled);
});

it("shows download and delete errors from model manager actions", async () => {
  vi.mocked(prepareTinyAsrPack).mockRejectedValueOnce(new Error("tinyasr_pack_checksum_mismatch"));
  await render();
  await openManager();
  const englishRow = dialog()!.querySelector<HTMLElement>('[data-pack-id="en-es-it-pt"]')!;
  await act(async () => buttonByText(I18N.settings.tinyAsrDownload, englishRow)!.click());
  expect(dialog()!.textContent).toContain(I18N.settings.tinyAsrChecksumFailed);

  vi.mocked(prepareTinyAsrPack).mockRejectedValueOnce(new Error("tinyasr_pack_download_busy"));
  await act(async () => buttonByText(I18N.settings.tinyAsrDownload, englishRow)!.click());
  expect(dialog()!.textContent).toContain(I18N.settings.tinyAsrDownloadBusy);

  const installed: TinyAsrSupport = {
    ...support,
    languages: support.languages.map(language => language.packId === "en-es-it-pt"
      ? { ...language, status: "installed", installed: true, host: "hf-mirror.com" }
      : language),
  };
  vi.mocked(deleteTinyAsrPack).mockRejectedValueOnce(new Error("tinyasr_pack_delete_failed"));
  await render({ support: installed });
  await act(async () => buttonByText(I18N.settings.profileActionDelete, dialog()!)!.click());
  expect(dialog()!.textContent).toContain(I18N.settings.tinyAsrDeleteFailed);
});

it("refuses a second download while one is active and clears the busy notice when it finishes", async () => {
  const downloading: TinyAsrSupport = {
    ...support,
    revision: 2,
    languages: support.languages.map(language => language.packId === "en-es-it-pt"
      ? { ...language, status: "downloading", downloading: true, downloadedBytes: 500, totalBytes: 1000 }
      : language),
  };
  const done: TinyAsrSupport = { ...support, revision: 3 };
  const onRetry = vi.fn().mockResolvedValue(undefined);
  const onBusyChange = vi.fn();
  await render({ support: downloading, onRetry, onBusyChange });
  await openManager();
  const chineseRow = dialog()!.querySelector<HTMLElement>('[data-pack-id="zh"]')!;
  await act(async () => buttonByText(I18N.settings.tinyAsrDownload, chineseRow)!.click());
  expect(prepareTinyAsrPack).not.toHaveBeenCalled();
  expect(onBusyChange).not.toHaveBeenCalled();
  expect(onRetry).not.toHaveBeenCalled();
  expect(dialog()!.textContent).toContain(I18N.settings.tinyAsrDownloadBusy);
  await render({ support: done, onRetry, onBusyChange });
  expect(dialog()!.textContent).not.toContain(I18N.settings.tinyAsrDownloadBusy);
});

it("reverts a failed language switch to the active language", async () => {
  switchSource.mockRejectedValueOnce(new Error("language_switch_failed"));
  await render();
  await choose("zh");
  expect(switchSource).toHaveBeenCalledExactlyOnceWith("zh");
  expect(host.textContent).toContain(I18N.settings.languageSaveFailed);
  expect(host.querySelector(".tinyasr-resource-status")!.getAttribute("data-pack-id")).toBe("en-es-it-pt");
});

it("shows a failed language switch error even when the active language has no mapping", async () => {
  switchSource.mockRejectedValueOnce(new Error("language_switch_failed"));
  await render({ settings: { ...settings(), sourceLanguage: "auto" } });
  expect(host.textContent).toContain(I18N.settings.tinyAsrLanguageUnsupported);
  await choose("en");
  expect(host.textContent).toContain(I18N.settings.languageSaveFailed);
  expect(host.querySelector('[role="combobox"]')!.textContent).toContain(SOURCE_LANGUAGE_DISPLAY_NAMES.auto);
  expect(host.textContent).toContain(I18N.settings.tinyAsrLanguageUnsupported);
});

it("keeps a pack action error inside the manager instead of the main panel", async () => {
  let rejectAction: (cause: unknown) => void = () => {};
  vi.mocked(prepareTinyAsrPack).mockReturnValueOnce(new Promise<TinyAsrSupport>((_resolve, reject) => { rejectAction = reject; }));
  await render();
  await openManager();
  const englishRow = dialog()!.querySelector<HTMLElement>('[data-pack-id="en-es-it-pt"]')!;
  await act(async () => buttonByText(I18N.settings.tinyAsrDownload, englishRow)!.click());
  await act(async () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  expect(dialog()).toBeNull();
  await act(async () => { rejectAction(new Error("tinyasr_pack_checksum_mismatch")); await Promise.resolve(); });
  expect(host.textContent).not.toContain(I18N.settings.tinyAsrChecksumFailed);
  await openManager();
  expect(dialog()!.textContent).toContain(I18N.settings.tinyAsrChecksumFailed);
});

it("localizes pack backend error codes in the manager", async () => {
  const failedSupport: TinyAsrSupport = {
    ...support,
    languages: support.languages.map(language => language.packId === "en-es-it-pt"
      ? { ...language, error: "tinyasr_pack_checksum_mismatch" } : language),
  };
  await render({ support: failedSupport });
  await openManager();
  const row = dialog()!.querySelector<HTMLElement>('[data-pack-id="en-es-it-pt"]')!;
  expect(row.textContent).toContain(I18N.settings.tinyAsrChecksumFailed);
  expect(row.textContent).not.toContain("tinyasr_pack_checksum_mismatch");
});

it("closes the model manager with Escape and restores focus", async () => {
  await render();
  const manage = buttonByText(I18N.settings.tinyAsrManageModels, host)!;
  manage.focus();
  await act(async () => manage.click());
  expect(dialog()).not.toBeNull();
  await act(async () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  expect(dialog()).toBeNull();
  expect(document.activeElement).toBe(manage);
});

it("shows the no-mapping state without targeting another language's pack", async () => {
  await render({ settings: { ...settings(), sourceLanguage: "auto" } });
  expect(host.textContent).toContain(I18N.settings.tinyAsrLanguageUnsupported);
  expect(host.querySelector(".tinyasr-resource-status")).toBeNull();
  expect(buttonByText(I18N.settings.tinyAsrManageModels, host)).toBeUndefined();
  expect(prepareTinyAsrPack).not.toHaveBeenCalled();
  await choose("en");
  expect(switchSource).toHaveBeenCalledExactlyOnceWith("en");
});

it("renders the speech connection check for the mapped language", async () => {
  const connectionCheck = vi.fn((draft: unknown, source?: string) =>
    <div data-testid="connection-check" data-draft={draft === null ? "null" : draft === undefined ? "saved" : "draft"} data-source={source} />);
  await render({ connectionCheck });
  const check = host.querySelector('[data-testid="connection-check"]')!;
  expect(check.closest(".tinyasr-pack-summary__actions")).not.toBeNull();
  expect(check.getAttribute("data-source")).toBe("en");
  expect(check.getAttribute("data-draft")).toBe("null");
  const installed: TinyAsrSupport = {
    ...support,
    languages: support.languages.map(language => language.sourceLanguage === "en"
      ? { ...language, status: "installed", installed: true } : language),
  };
  await render({ support: installed, connectionCheck });
  expect(host.querySelector('[data-testid="connection-check"]')!.getAttribute("data-draft")).toBe("saved");
});

it("shows loading, retry and unavailable states", async () => {
  await render({ loading: true, support: null });
  expect(host.textContent).toContain(I18N.settings.tinyAsrLoading);
  await render({ loading: false, failed: true });
  expect(host.textContent).toContain(I18N.settings.tinyAsrLoadFailed);
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === I18N.settings.retryLoadingSettings)!.click());
  expect(props.onRetry).toHaveBeenCalledOnce();
  await render({ loading: false, failed: false, support: { available: false, revision: 0, languages: [] } });
  expect(host.textContent).toContain(I18N.settings.tinyAsrUnavailable);
});
