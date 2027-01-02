import { I18N } from "../../../../../lib/i18n";
import { languageActionErrorMessage } from "../../../../../lib/providers/connectionDiagnostics";
import { SOURCE_LANGUAGE_DISPLAY_NAMES, type TinyAsrLanguage, type TinyAsrPackStatus } from "../../../../../lib/types";

export function isTinyAsrDownloadBusyError(error: unknown): boolean {
  const label = error instanceof Error ? error.message : error;
  return label === "tinyasr_pack_download_busy" || label === "tinyasr_pack_downloading";
}

export function packErrorMessage(error: unknown, fallback: string): string {
  const label = error instanceof Error ? error.message : error;
  if (isTinyAsrDownloadBusyError(error)) return I18N.settings.tinyAsrDownloadBusy;
  if (label === "tinyasr_pack_checksum_mismatch") return I18N.settings.tinyAsrChecksumFailed;
  return languageActionErrorMessage(error, fallback);
}

export interface TinyAsrPackGroup {
  id: string;
  sizeBytes: number;
  status: TinyAsrPackStatus;
  downloadedBytes?: number;
  totalBytes?: number;
  host?: string;
  error?: string;
  languages: TinyAsrLanguage[];
}

export function groupTinyAsrPacks(languages: TinyAsrLanguage[]): TinyAsrPackGroup[] {
  const groups = new Map<string, TinyAsrPackGroup>();
  for (const language of languages) {
    const existing = groups.get(language.packId);
    if (existing) {
      existing.languages.push(language);
      continue;
    }
    groups.set(language.packId, {
      id: language.packId,
      sizeBytes: language.packSizeBytes,
      status: language.status,
      downloadedBytes: language.downloadedBytes,
      totalBytes: language.totalBytes,
      host: language.host,
      error: language.error,
      languages: [language],
    });
  }
  return [...groups.values()];
}

/** Human-readable names for each distinct model language in a pack. */
export function tinyAsrPackLanguageNames(pack: TinyAsrPackGroup): string[] {
  const seen = new Set<string>();
  const names: string[] = [];
  for (const language of pack.languages) {
    if (seen.has(language.modelLanguage)) continue;
    seen.add(language.modelLanguage);
    names.push(SOURCE_LANGUAGE_DISPLAY_NAMES[language.sourceLanguage]);
  }
  return names;
}

export function tinyAsrPackMatchesQuery(pack: TinyAsrPackGroup, query: string): boolean {
  const normalized = query.trim().toLocaleLowerCase();
  if (!normalized) return true;
  const haystack = [
    pack.id,
    ...pack.languages.flatMap(language => [
      language.sourceLanguage,
      language.modelLanguage,
      SOURCE_LANGUAGE_DISPLAY_NAMES[language.sourceLanguage],
    ]),
  ].join(" ").toLocaleLowerCase();
  return normalized.split(/\s+/).every(term => haystack.includes(term));
}
