// @vitest-environment happy-dom
import { act, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { getTinyAsrSupport, listenTinyAsrPack } from "../../../../../lib/ipc";
import { useStore } from "../../../../../lib/store";
import type { SettingsSnapshot, TinyAsrPackEvent, TinyAsrSupport } from "../../../../../lib/types";
import { useTinyAsrSupport, type TinyAsrSupportState } from "./useTinyAsrSupport";

vi.mock("../../../../../lib/ipc", async importOriginal => ({
  ...await importOriginal<typeof import("../../../../../lib/ipc")>(),
  getTinyAsrSupport: vi.fn(),
  listenTinyAsrPack: vi.fn(),
}));

const initial = useStore.getState();
const support: TinyAsrSupport = { available: true, revision: 1, languages: [
  { sourceLanguage: "en", packId: "en-es-it-pt", modelLanguage: "en", packSizeBytes: 34_138_702, status: "not_installed", installed: false, downloading: false },
] };
const installed: TinyAsrSupport = { ...support, revision: 2, languages: support.languages.map(language => ({ ...language, status: "installed" as const, installed: true })) };
let host: HTMLDivElement, root: Root;
let current: TinyAsrSupportState;
let packListener: ((event: TinyAsrPackEvent) => void) | null = null;

function settings(revision = 1): SettingsSnapshot {
  return { ...initial.settings, activeProfileId: "tiny", sourceLanguage: "en", targetLanguage: "original",
    profiles: [{ id: "tiny", name: "TinyAsr", provider: "tinyAsr", credentialState: "present" }],
    languageCapabilities: { profileId: "tiny", provider: "tinyAsr", textTranslation: "followService", targetLanguage: "original",
      sourceLanguages: ["en"], targetLanguages: ["original"], tinyAsrSupportRevision: revision } };
}
function Harness({ visible }: { visible: boolean }) {
  const value = useTinyAsrSupport(visible);
  useEffect(() => { current = value; }, [value]);
  return null;
}
const render = async (visible = true) => { await act(async () => root.render(<Harness visible={visible} />)); };
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.mocked(getTinyAsrSupport).mockReset().mockResolvedValue(support);
  packListener = null;
  vi.mocked(listenTinyAsrPack).mockReset().mockImplementation(async handler => {
    packListener = handler;
    return () => {};
  });
  useStore.setState({ ...initial, settings: settings() }, true);
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount()); host.remove();
  useStore.setState(initial, true); vi.unstubAllGlobals();
});

it("loads the support snapshot and refreshes when the pack revision changes", async () => {
  await render();
  expect(current.support).toEqual(support);
  expect(current.loading).toBe(false);
  expect(getTinyAsrSupport).toHaveBeenCalledOnce();
  vi.mocked(getTinyAsrSupport).mockResolvedValueOnce(installed);
  await act(async () => useStore.setState({ settings: settings(2) }));
  expect(getTinyAsrSupport).toHaveBeenCalledTimes(2);
  expect(current.support).toEqual(installed);
});

it("updates pack status and progress from live pack events", async () => {
  await render();
  expect(packListener).not.toBeNull();
  await act(async () => packListener!({
    packId: "en-es-it-pt",
    status: "downloading",
    downloadedBytes: 25,
    totalBytes: 100,
    host: "hf-mirror.com",
    revision: 5,
  }));
  expect(current.support?.revision).toBe(5);
  expect(current.support?.languages[0]).toMatchObject({
    status: "downloading",
    downloading: true,
    installed: false,
    downloadedBytes: 25,
    totalBytes: 100,
    host: "hf-mirror.com",
  });
  await act(async () => packListener!({
    packId: "en-es-it-pt",
    status: "installed",
    downloadedBytes: 100,
    totalBytes: 100,
    host: "huggingface.co",
    revision: 6,
  }));
  expect(current.support?.languages[0]).toMatchObject({
    status: "installed",
    installed: true,
    downloading: false,
    host: "huggingface.co",
  });
});

it("keeps newer live pack state when a stale load response resolves", async () => {
  await render();
  await act(async () => packListener!({
    packId: "en-es-it-pt",
    status: "downloading",
    downloadedBytes: 25,
    totalBytes: 100,
    host: "hf-mirror.com",
    revision: 5,
  }));
  expect(current.support?.revision).toBe(5);
  vi.mocked(getTinyAsrSupport).mockResolvedValueOnce(support);
  await act(async () => current.refresh());
  expect(current.support?.revision).toBe(5);
  expect(current.support?.languages[0]).toMatchObject({ status: "downloading", downloading: true, downloadedBytes: 25 });
  expect(current.loading).toBe(false);
  expect(current.failed).toBe(false);
});

it("ignores stale pack events with lower revisions", async () => {
  await render();
  await act(async () => packListener!({
    packId: "en-es-it-pt",
    status: "downloading",
    downloadedBytes: 25,
    totalBytes: 100,
    host: "hf-mirror.com",
    revision: 5,
  }));
  await act(async () => packListener!({
    packId: "en-es-it-pt",
    status: "installed",
    downloadedBytes: 100,
    totalBytes: 100,
    host: "huggingface.co",
    revision: 4,
  }));
  expect(current.support?.revision).toBe(5);
  expect(current.support?.languages[0]).toMatchObject({ status: "downloading", downloading: true, host: "hf-mirror.com" });
});

it("does not query while hidden and reports load failure", async () => {
  await render(false);
  expect(getTinyAsrSupport).not.toHaveBeenCalled();
  vi.mocked(getTinyAsrSupport).mockRejectedValueOnce(new Error("private"));
  await render(true);
  expect(current.failed).toBe(true);
  expect(current.support).toBeNull();
});
