import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getTinyAsrSupport, listenTinyAsrPack } from "../../../../../lib/ipc";
import { I18N } from "../../../../../lib/i18n";
import { activeServiceProfile } from "../../../../../lib/providers/providerCapabilities";
import { useStore } from "../../../../../lib/store";
import type { SettingsSnapshot, TinyAsrPackEvent, TinyAsrSupport } from "../../../../../lib/types";
import { useSettingsToast } from "../../../feedback/useSettingsToast";

export function applyTinyAsrPackEvent(support: TinyAsrSupport, event: TinyAsrPackEvent): TinyAsrSupport {
  if (event.revision < support.revision) return support;
  const installed = event.status === "installed";
  const downloading = event.status === "downloading";
  return {
    ...support,
    revision: Math.max(support.revision, event.revision),
    languages: support.languages.map(language => language.packId === event.packId ? {
      ...language,
      status: event.status,
      installed,
      downloading,
      downloadedBytes: event.downloadedBytes,
      totalBytes: event.totalBytes,
      host: event.host,
      error: event.error,
    } : language),
  };
}

function supportSignature(settings: SettingsSnapshot): string | null {
  const native = settings.languageCapabilities;
  if (!native || native.provider !== "tinyAsr") return null;
  const profile = activeServiceProfile(settings);
  if (!profile || profile.provider !== native.provider || profile.id !== native.profileId) return null;
  const revision = native.tinyAsrSupportRevision;
  return JSON.stringify([
    native.profileId,
    native.provider,
    typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0 ? revision : 0,
  ]);
}

export interface TinyAsrSupportState {
  support: TinyAsrSupport | null;
  loading: boolean;
  failed: boolean;
  refresh: () => Promise<void>;
  update: (result: TinyAsrSupport) => void;
}

export function useTinyAsrSupport(visible: boolean): TinyAsrSupportState {
  const signature = useStore(state => supportSignature(state.settings));
  const visit = useMemo(() => Symbol(visible ? "visible" : "hidden"), [visible]);
  const context = useMemo(() => ({ signature, visible, visit }), [signature, visible, visit]);
  const currentContext = useRef(context);
  useEffect(() => { currentContext.current = context; }, [context]);
  const [support, setSupport] = useState<TinyAsrSupport | null>(null);
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);
  const [settledContext, setSettledContext] = useState<typeof context>();
  const generation = useRef(0);
  const { beginToast } = useSettingsToast();
  const load = useCallback((notify?: (message: string, failure: boolean) => void) => {
    if (!context.visible || currentContext.current !== context) return Promise.resolve();
    const request = ++generation.current;
    return getTinyAsrSupport().then(result => {
      if (request === generation.current) {
        setSupport(previous => previous && previous.revision > result.revision ? previous : result);
        setFailed(false);
        setSettledContext(context);
      }
    }).catch(() => {
      if (request === generation.current) {
        setSupport(null);
        setFailed(true);
        setSettledContext(context);
        notify?.(I18N.settings.tinyAsrLoadFailed, true);
      }
    }).finally(() => {
      if (request === generation.current) setLoading(false);
    });
  }, [context]);
  const refresh = useCallback(() => {
    if (!context.visible || currentContext.current !== context) return Promise.resolve();
    setLoading(true);
    setFailed(false);
    return load(beginToast());
  }, [beginToast, context, load]);
  useEffect(() => {
    if (visible) void load();
    return () => { generation.current += 1; };
  }, [visible, load]);
  useEffect(() => {
    if (!visible || typeof listenTinyAsrPack !== "function") return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void listenTinyAsrPack(event => {
      if (!active) return;
      setSupport(current => current ? applyTinyAsrPackEvent(current, event) : current);
    }).then(stop => {
      if (active) unlisten = stop;
      else stop();
    }).catch(() => undefined);
    return () => {
      active = false;
      unlisten?.();
    };
  }, [visible]);
  const update = useCallback((result: TinyAsrSupport) => {
    generation.current += 1;
    setSupport(previous => previous && previous.revision > result.revision ? previous : result);
    setLoading(false);
    setFailed(false);
    setSettledContext(currentContext.current);
  }, []);
  const current = settledContext === context;
  return { support: visible && settledContext?.visit !== visit ? null : support, loading: loading || !current, failed: failed && current, refresh, update };
}
