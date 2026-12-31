import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Icon } from "../../../../../components/Icon";
import { I18N } from "../../../../../lib/i18n";
import type { TinyAsrSupport } from "../../../../../lib/types";
import { InlineFeedback } from "../../../controls/SettingsPrimitives";
import { groupTinyAsrPacks, packErrorMessage, tinyAsrPackLanguageNames, tinyAsrPackMatchesQuery, type TinyAsrPackGroup } from "./tinyAsrPacks";
import "./tinyasr-pack-manager.css";

const THEME_PROPERTIES = [
  "--mimi-ui-font", "--settings-canvas", "--settings-panel-raised",
  "--settings-control", "--settings-border-strong", "--settings-text",
  "--settings-text-muted", "--settings-text-faint", "--settings-border", "--settings-danger",
  "--settings-selection-soft", "--settings-ink",
  "--provider-light-display", "--provider-dark-display", "--provider-backing-background",
];

function focusableElements(dialog: HTMLElement): HTMLElement[] {
  return [...dialog.querySelectorAll<HTMLElement>(
    'button, a[href], input, select, textarea, [tabindex]',
  )].filter(element => element.tabIndex >= 0 && !element.matches(":disabled")
    && !element.closest("[hidden], [inert]")
    && getComputedStyle(element).display !== "none"
    && getComputedStyle(element).visibility !== "hidden");
}

export function TinyAsrPackManager({
  support,
  currentPackId,
  disabled,
  error,
  onClose,
  onDownload,
  onCancel,
  onDelete,
}: {
  support: TinyAsrSupport;
  currentPackId: string | null;
  disabled: boolean;
  error: string | null;
  onClose: () => void;
  onDownload: (pack: TinyAsrPackGroup) => void;
  onCancel: (pack: TinyAsrPackGroup) => void;
  onDelete: (pack: TinyAsrPackGroup) => void;
}) {
  const titleId = useId();
  const [query, setQuery] = useState("");
  const anchorRef = useRef<HTMLSpanElement>(null);
  const backdropRef = useRef<HTMLDivElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const currentRowRef = useRef<HTMLDivElement>(null);
  const closeAction = useRef(onClose);
  const packs = useMemo(() => groupTinyAsrPacks(support.languages), [support.languages]);
  const visiblePacks = useMemo(() => packs.filter(pack => tinyAsrPackMatchesQuery(pack, query)), [packs, query]);

  useLayoutEffect(() => { closeAction.current = onClose; }, [onClose]);

  useLayoutEffect(() => {
    const backdrop = backdropRef.current;
    const dialog = dialogRef.current;
    if (!backdrop || !dialog) return;
    const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const source = anchorRef.current?.closest(".settings-console") ?? anchorRef.current?.parentElement;
    const syncTheme = () => {
      if (!source) return;
      const theme = getComputedStyle(source);
      for (const property of THEME_PROPERTIES) {
        const value = theme.getPropertyValue(property);
        if (value) backdrop.style.setProperty(property, value);
      }
      backdrop.style.colorScheme = theme.colorScheme;
      backdrop.style.fontFamily = theme.fontFamily;
    };
    syncTheme();
    const themeObserver = new MutationObserver(syncTheme);
    if (source) themeObserver.observe(source, { attributes: true, attributeFilter: ["class", "style"] });
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ["lang", "class", "style"] });

    const background = new Map<HTMLElement, { inert: string | null; ariaHidden: string | null }>();
    const restoreBackground = (element: HTMLElement) => {
      const original = background.get(element);
      if (!original) return;
      for (const [attribute, value] of [["inert", original.inert], ["aria-hidden", original.ariaHidden]] as const) {
        if (value === null) element.removeAttribute(attribute);
        else element.setAttribute(attribute, value);
      }
      background.delete(element);
    };
    const isDialogTooltip = (element: HTMLElement) => element.getAttribute("role") === "tooltip"
      && Boolean(element.id)
      && ([...dialog.querySelectorAll("[aria-describedby]")].some(trigger => trigger.getAttribute("aria-describedby")?.split(/\s+/).includes(element.id))
        || [...dialog.querySelectorAll(".settings-help-control__description")].some(description => description.textContent === element.textContent));
    const blockBackground = () => {
      for (const element of [...document.body.children]) {
        if (!(element instanceof HTMLElement) || element === backdrop || isDialogTooltip(element)) continue;
        if (!background.has(element)) background.set(element, { inert: element.getAttribute("inert"), ariaHidden: element.getAttribute("aria-hidden") });
        element.setAttribute("inert", "");
        element.setAttribute("aria-hidden", "true");
      }
      for (const element of [...background.keys()]) {
        if (element.parentElement !== document.body) restoreBackground(element);
      }
    };
    blockBackground();
    const observer = new MutationObserver(blockBackground);
    observer.observe(document.body, { childList: true });
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";

    const trapFocus = (event: FocusEvent) => {
      if (event.target instanceof Node && !dialog.contains(event.target)) searchRef.current?.focus({ preventScroll: true });
    };
    const stopBackgroundInteraction = (event: Event) => {
      if (event.target instanceof Node && !dialog.contains(event.target)) {
        event.preventDefault();
        event.stopImmediatePropagation();
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (event.isComposing || event.keyCode === 229) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        closeAction.current();
      } else if (event.key === "Tab") {
        event.preventDefault();
        const elements = focusableElements(dialog);
        const current = elements.indexOf(document.activeElement as HTMLElement);
        const next = current < 0 ? 0 : (current + (event.shiftKey ? -1 : 1) + elements.length) % elements.length;
        (elements[next] ?? searchRef.current)?.focus({ preventScroll: true });
      }
    };
    document.addEventListener("focusin", trapFocus, true);
    document.addEventListener("keydown", handleKeyDown);
    for (const event of ["pointerdown", "mousedown", "click"]) document.addEventListener(event, stopBackgroundInteraction, true);
    searchRef.current?.focus({ preventScroll: true });
    currentRowRef.current?.scrollIntoView({ block: "nearest" });

    return () => {
      observer.disconnect();
      themeObserver.disconnect();
      document.removeEventListener("focusin", trapFocus, true);
      document.removeEventListener("keydown", handleKeyDown);
      for (const event of ["pointerdown", "mousedown", "click"]) document.removeEventListener(event, stopBackgroundInteraction, true);
      for (const element of [...background.keys()]) restoreBackground(element);
      document.body.style.overflow = previousOverflow;
      if (previousFocus?.isConnected) previousFocus.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    if (!currentPackId) return;
    currentRowRef.current?.scrollIntoView({ block: "nearest" });
  }, [currentPackId]);

  return <>
    <span ref={anchorRef} hidden />
    {createPortal(
      <div ref={backdropRef} className="tinyasr-models-backdrop">
        <div ref={dialogRef} className="tinyasr-models" role="dialog" aria-modal="true" aria-labelledby={titleId}>
          <header className="tinyasr-models__heading">
            <h2 id={titleId}>{I18N.settings.tinyAsrModelsTitle}</h2>
            <button type="button" className="tinyasr-models__close" aria-label={I18N.settings.closeDialog} onClick={onClose}>
              <Icon name="close" />
            </button>
          </header>
          <p className="tinyasr-models__intro">{I18N.settings.tinyAsrResourcesHelp}</p>
          <label className="tinyasr-models__search">
            <Icon name="search" />
            <input ref={searchRef} type="search" value={query} onChange={event => setQuery(event.target.value)}
              placeholder={I18N.settings.tinyAsrSearchLanguages} aria-label={I18N.settings.tinyAsrSearchLanguages} />
          </label>
          {error && <InlineFeedback tone="error">{error}</InlineFeedback>}
          <div className="tinyasr-models__list" role="list">
            {visiblePacks.length === 0
              ? <div className="tinyasr-models__empty" role="status">{I18N.settings.tinyAsrNoMatchingLanguages}</div>
              : visiblePacks.map(pack => {
                const current = pack.id === currentPackId;
                const total = pack.totalBytes || pack.sizeBytes;
                const percent = total ? Math.min(100, Math.max(0, Math.round(((pack.downloadedBytes ?? 0) / total) * 100))) : 0;
                const statusLabel = pack.status === "installed"
                  ? I18N.settings.tinyAsrPackInstalled
                  : pack.status === "downloading" ? I18N.settings.tinyAsrPackDownloading : I18N.settings.tinyAsrPackNotInstalled;
                const names = tinyAsrPackLanguageNames(pack);
                return <div key={pack.id} ref={current ? currentRowRef : undefined} role="listitem"
                  className={`tinyasr-models__row${current ? " is-current" : ""}`}
                  data-pack-id={pack.id} data-pack-status={pack.status}>
                  <div className="tinyasr-models__copy">
                    <div className="tinyasr-models__title">{names.join(" · ")}</div>
                    <div className="tinyasr-models__meta">
                      <span>{pack.id}</span>
                      <span>{`${(pack.sizeBytes / (1024 * 1024)).toFixed(1)} MB`}</span>
                      <span className="tinyasr-models__status" data-status={pack.status}>{statusLabel}</span>
                    </div>
                    {pack.status === "downloading" && <div className="tinyasr-progress">
                      <progress value={pack.downloadedBytes ?? 0} max={pack.totalBytes || pack.sizeBytes} aria-label={I18N.settings.tinyAsrPackDownloading} />
                      <span>{percent}%</span>
                    </div>}
                    {pack.status === "installed" && pack.host && <div className="tinyasr-models__host">
                      {I18N.settings.tinyAsrDownloadedFrom}: {pack.host}
                    </div>}
                    {pack.error && <div className="tinyasr-models__error">{packErrorMessage(pack.error, I18N.settings.tinyAsrDownloadFailed)}</div>}
                  </div>
                  <div className="tinyasr-models__actions">
                    {pack.status === "not_installed" && <button type="button" className="settings-button settings-button--primary settings-button--compact"
                      disabled={disabled} onClick={() => onDownload(pack)}>
                      <Icon name="download" />{I18N.settings.tinyAsrDownload}
                    </button>}
                    {pack.status === "downloading" && <button type="button" className="settings-button settings-button--quiet settings-button--compact"
                      disabled={disabled} onClick={() => onCancel(pack)}>
                      {I18N.settings.historyCancel}
                    </button>}
                    {pack.status === "installed" && <button type="button" className="settings-button settings-button--danger settings-button--compact"
                      disabled={disabled} onClick={() => onDelete(pack)}>
                      <Icon name="trash" />{I18N.settings.profileActionDelete}
                    </button>}
                  </div>
                </div>;
              })}
          </div>
        </div>
      </div>, document.body,
    )}
  </>;
}
