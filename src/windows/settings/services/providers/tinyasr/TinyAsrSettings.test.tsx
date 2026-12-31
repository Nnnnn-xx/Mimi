// @vitest-environment happy-dom
import { act, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi, type Mock } from "vitest";
import { I18N, setStoredUiLanguage } from "../../../../../lib/i18n";
import { cancelTinyAsrPackDownload, deleteTinyAsrPack, prepareTinyAsrPack } from "../../../../../lib/ipc";
import { useStore } from "../../../../../lib/store";
import { SOURCE_LANGUAGE_DISPLAY_NAMES, type ServiceProfile, type SettingsSnapshot, type SourceLanguage, type TinyAsrSupport } from "../../../../../lib/types";
import { TinyAsrSettings } from "./TinyAsrSettings";
import { SettingsToastRegion } from "../../../feedback/SettingsToast";

vi.mock("../../../../../lib/ipc", async importOriginal => ({
  ...await importOriginal<typeof import("../../../../../lib/ipc")>(),
  getTinyAsrSupport: vi.fn(),
  prepareTinyAsrPack: vi.fn(),
  cancelTinyAsrPackDownload: vi.fn(),
  deleteTinyAsrPack: vi.fn(),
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
    languageCapabilities: { profileId: profile.id, provider: "tinyAsr", textTranslation: "followService", targetLanguage: "original", sourceLanguages: ["zh", "en", "en-GB"], targetLanguages: ["original"], tinyAsrSupportRevision: 1 } };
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
async function choose(source: SourceLanguage) {
  await act(async () => host.querySelector<HTMLButtonElement>('[role="combobox"]')!.click());
  const choice = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find(option => option.textContent?.startsWith(SOURCE_LANGUAGE_DISPLAY_NAMES[source]))!;
  await act(async () => choice.click());
}

it("shows the selected language's pack name, size and not-installed status with an explicit download action", async () => {
  await render();
  const section = host.querySelector<HTMLElement>("#tinyasr-resources")!;
  expect(section.querySelectorAll('[role="combobox"]')).toHaveLength(1);
  const status = section.querySelector(".tinyasr-resource-status")!;
  expect(status.getAttribute("data-pack-id")).toBe("en-es-it-pt");
  expect(status.getAttribute("data-pack-status")).toBe("not_installed");
  expect(status.textContent).toContain("en-es-it-pt");
  expect(status.textContent).toContain("32.6 MB");
  expect(status.textContent).toContain(I18N.settings.tinyAsrPackNotInstalled);
  expect(host.querySelector('[data-testid="translation-editor"]')).not.toBeNull();
  expect([...host.querySelectorAll("button")].some(button => button.textContent === I18N.settings.tinyAsrDownload)).toBe(true);
  expect(prepareTinyAsrPack).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
});

it("limits the source picker to mapped TinyAsr languages and saves an explicit idle choice", async () => {
  await render();
  await act(async () => host.querySelector<HTMLButtonElement>('[role="combobox"]')!.click());
  const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map(option => option.textContent);
  expect(options).toEqual([
    `${SOURCE_LANGUAGE_DISPLAY_NAMES.zh} · ${I18N.settings.tinyAsrPackNotInstalled}`,
    `${SOURCE_LANGUAGE_DISPLAY_NAMES.en} · ${I18N.settings.tinyAsrPackNotInstalled}`,
    `${SOURCE_LANGUAGE_DISPLAY_NAMES["en-GB"]} · ${I18N.settings.tinyAsrPackNotInstalled}`,
  ]);
  expect(options.join(" ")).not.toContain("Auto");
  const zh = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find(option => option.textContent?.startsWith(SOURCE_LANGUAGE_DISPLAY_NAMES.zh))!;
  await act(async () => zh.click());
  expect(switchSource).toHaveBeenCalledExactlyOnceWith("zh");
  expect(host.textContent).toContain(I18N.settings.tinyAsrLanguageSelected);
});

it("selects an inactive TinyAsr profile's source language through profile selection", async () => {
  const other: ServiceProfile = { id: "other", name: "Other", provider: "openAIRealtime", credentialState: "present" };
  await render({ settings: { ...props.settings, profiles: [profile, other], activeProfileId: other.id, languageCapabilities: undefined } });
  await choose("zh");
  expect(props.onSelectProfile).toHaveBeenCalledExactlyOnceWith(profile.id, "zh");
  expect(switchSource).not.toHaveBeenCalled();
});

it("downloads, cancels and deletes a pack through explicit actions", async () => {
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
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === I18N.settings.tinyAsrDownload)!.click());
  expect(prepareTinyAsrPack).toHaveBeenCalledExactlyOnceWith("en");
  expect(props.onPrepared).toHaveBeenCalledExactlyOnceWith(downloading);

  await render({ support: downloading });
  const progress = host.querySelector<HTMLProgressElement>(".tinyasr-progress progress")!;
  expect(progress.value).toBe(500);
  expect(progress.max).toBe(1000);
  expect(host.querySelector(".tinyasr-progress")!.textContent).toContain("50%");
  expect([...host.querySelectorAll("button")].some(button => button.textContent === I18N.settings.tinyAsrDownload)).toBe(false);
  vi.mocked(cancelTinyAsrPackDownload).mockResolvedValue(notInstalled);
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === I18N.settings.historyCancel)!.click());
  expect(cancelTinyAsrPackDownload).toHaveBeenCalledExactlyOnceWith("en-es-it-pt");
  expect(props.onPrepared).toHaveBeenLastCalledWith(notInstalled);

  await render({ support: installed });
  expect(host.textContent).toContain(I18N.settings.tinyAsrDownloadedFrom);
  expect(host.textContent).toContain("huggingface.co");
  expect(host.querySelector("progress")).toBeNull();
  vi.mocked(deleteTinyAsrPack).mockResolvedValue(notInstalled);
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === I18N.settings.profileActionDelete)!.click());
  expect(deleteTinyAsrPack).toHaveBeenCalledExactlyOnceWith("en-es-it-pt");
  expect(props.onPrepared).toHaveBeenLastCalledWith(notInstalled);
});

it("shows download and delete errors from explicit pack actions", async () => {
  vi.mocked(prepareTinyAsrPack).mockRejectedValueOnce(new Error("tinyasr_pack_checksum_mismatch"));
  await render();
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === I18N.settings.tinyAsrDownload)!.click());
  expect(host.textContent).toContain(I18N.settings.tinyAsrChecksumFailed);

  vi.mocked(prepareTinyAsrPack).mockRejectedValueOnce(new Error("tinyasr_pack_download_busy"));
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === I18N.settings.tinyAsrDownload)!.click());
  expect(host.textContent).toContain(I18N.settings.tinyAsrDownloadBusy);

  const installed: TinyAsrSupport = {
    ...support,
    languages: support.languages.map(language => language.packId === "en-es-it-pt"
      ? { ...language, status: "installed", installed: true, host: "hf-mirror.com" }
      : language),
  };
  vi.mocked(deleteTinyAsrPack).mockRejectedValueOnce(new Error("tinyasr_pack_delete_failed"));
  await render({ support: installed });
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent === I18N.settings.profileActionDelete)!.click());
  expect(host.textContent).toContain(I18N.settings.tinyAsrDeleteFailed);
});

it("shows the no-mapping state without targeting another language's pack", async () => {
  await render({ settings: { ...settings(), sourceLanguage: "auto" } });
  expect(host.textContent).toContain(I18N.settings.tinyAsrLanguageUnsupported);
  expect(host.querySelector(".tinyasr-resource-status")).toBeNull();
  expect(host.querySelector(".tinyasr-pack-actions")).toBeNull();
  expect([...host.querySelectorAll("button")].some(button => button.textContent === I18N.settings.tinyAsrDownload)).toBe(false);
  expect(prepareTinyAsrPack).not.toHaveBeenCalled();
  await choose("en");
  expect(switchSource).toHaveBeenCalledExactlyOnceWith("en");
});

it("renders the speech connection check for the mapped language", async () => {
  const connectionCheck = vi.fn((draft: unknown, source?: string) =>
    <div data-testid="connection-check" data-draft={draft === null ? "null" : draft === undefined ? "saved" : "draft"} data-source={source} />);
  await render({ connectionCheck });
  const check = host.querySelector('[data-testid="connection-check"]')!;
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
