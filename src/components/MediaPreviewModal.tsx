import { useEffect, useRef, useState } from "react";
import { api, asUiError } from "../api/tauri";
import type { AfcEntry, AfcScope, PreviewResult } from "../types/ipc";
import {
  formatBytes,
  formatFullTimestamp,
  formatTimestamp,
  getFileExtension,
  isHeicLikeName,
} from "../utils/format";
import {
  AlertTriangleIcon,
  CheckIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  DownloadIcon,
  RefreshIcon,
  SparkleIcon,
  TrashIcon,
  XIcon,
} from "./Icons";

interface MediaPreviewModalProps {
  deviceId: string;
  scope: AfcScope;
  entries: AfcEntry[];
  currentIndex: number;
  cachedThumbs: Record<string, string | "loading" | "error">;
  thumbKeyFor: (entry: AfcEntry) => string;
  isSelected: boolean;
  autoConvertHeic: boolean;
  copying: boolean;
  deleting?: boolean;
  onClose: () => void;
  onNavigate: (nextIndex: number) => void;
  onToggleSelect: (path: string) => void;
  onCopySingle: (entry: AfcEntry) => void;
  onRequestDelete?: (entry: AfcEntry) => void;
}

const MAX_HD_CACHE = 24;

export function MediaPreviewModal({
  deviceId,
  scope,
  entries,
  currentIndex,
  cachedThumbs,
  thumbKeyFor,
  isSelected,
  autoConvertHeic,
  copying,
  deleting = false,
  onClose,
  onNavigate,
  onToggleSelect,
  onCopySingle,
  onRequestDelete,
}: MediaPreviewModalProps) {
  const entry = entries[currentIndex];
  const hdCacheRef = useRef<Map<string, PreviewResult>>(new Map());
  const closeBtnRef = useRef<HTMLButtonElement | null>(null);

  const [hdResult, setHdResult] = useState<PreviewResult | null>(null);
  const [loadingHd, setLoadingHd] = useState(false);
  const [hdError, setHdError] = useState<string | null>(null);
  const [retryNonce, setRetryNonce] = useState(0);

  const canPrev = currentIndex > 0;
  const canNext = currentIndex < entries.length - 1;

  // Focus dialog close button on mount and restore prior focus on close
  useEffect(() => {
    const previouslyFocused = document.activeElement as HTMLElement | null;
    closeBtnRef.current?.focus();
    return () => {
      previouslyFocused?.focus?.();
    };
  }, []);

  // Keyboard navigation: Escape, ArrowLeft, ArrowRight
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
      } else if (event.key === "ArrowLeft" && canPrev) {
        event.preventDefault();
        onNavigate(currentIndex - 1);
      } else if (event.key === "ArrowRight" && canNext) {
        event.preventDefault();
        onNavigate(currentIndex + 1);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [canPrev, canNext, currentIndex, onClose, onNavigate]);

  const entryKey = entry ? thumbKeyFor(entry) : "";
  const entryPath = entry?.path ?? "";

  // Load 1400px HD preview for current entry
  useEffect(() => {
    if (!entryPath) return;

    const cached = hdCacheRef.current.get(entryKey);
    if (cached) {
      setHdResult(cached);
      setLoadingHd(false);
      setHdError(null);
      return;
    }

    let cancelled = false;
    setHdResult(null);
    setLoadingHd(true);
    setHdError(null);

    void api
      .getUsbPreview(deviceId, scope, entryPath, 1400)
      .then((result) => {
        if (cancelled) return;
        const cache = hdCacheRef.current;
        if (cache.size >= MAX_HD_CACHE) {
          const oldestKey = cache.keys().next().value;
          if (oldestKey !== undefined) {
            cache.delete(oldestKey);
          }
        }
        cache.set(entryKey, result);
        setHdResult(result);
        setLoadingHd(false);
      })
      .catch((err) => {
        if (cancelled) return;
        const uiErr = asUiError(err);
        setHdError(uiErr.message || "Could not decode image preview.");
        setLoadingHd(false);
      });

    return () => {
      cancelled = true;
    };
  }, [deviceId, scope, entryKey, entryPath, retryNonce]);

  if (!entry) return null;

  const cachedThumbValue = cachedThumbs[entryKey];
  const cachedThumbUrl =
    typeof cachedThumbValue === "string" && cachedThumbValue.startsWith("data:")
      ? cachedThumbValue
      : null;

  const activeSrc = hdResult?.dataUrl ?? cachedThumbUrl;
  const showingThumbPlaceholder = Boolean(!hdResult && cachedThumbUrl);

  const ext = getFileExtension(entry.name).toUpperCase();
  const heicLike = isHeicLikeName(entry.name);
  const formatLabel = heicLike
    ? autoConvertHeic
      ? `${ext || "HEIC"} → JPG`
      : ext || "HEIC"
    : ext || hdResult?.format?.toUpperCase() || "IMAGE";

  return (
    <div
      className="lightbox-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="media-preview-title"
      onClick={onClose}
    >
      <div
        className="lightbox-dialog"
        onClick={(e) => e.stopPropagation()}
      >
        <header className="lightbox-header">
          <div className="lightbox-title-group">
            <h2
              id="media-preview-title"
              className="lightbox-title truncate-name"
              title={entry.name}
            >
              {entry.name}
            </h2>
            <span className="pill-neutral tabular-num">
              {currentIndex + 1} of {entries.length}
            </span>
            <span
              className={`status-pill ${heicLike && autoConvertHeic ? "accent" : "neutral"}`}
            >
              {formatLabel}
            </span>
          </div>

          <button
            ref={closeBtnRef}
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close preview"
            title="Close (Esc)"
          >
            <XIcon size={18} />
          </button>
        </header>

        <div className="lightbox-stage">
          {entries.length > 1 && (
            <button
              type="button"
              className="lightbox-nav-btn prev"
              onClick={() => onNavigate(currentIndex - 1)}
              disabled={!canPrev}
              aria-label="Previous photo"
              title="Previous (Left Arrow)"
            >
              <ChevronLeftIcon size={22} />
            </button>
          )}

          <div className="lightbox-media-frame">
            {activeSrc ? (
              <img
                src={activeSrc}
                alt={entry.name}
                className={`lightbox-img ${showingThumbPlaceholder ? "is-thumb" : ""}`}
              />
            ) : loadingHd ? (
              <div className="lightbox-empty-state" role="status" aria-live="polite">
                <RefreshIcon size={22} className="spin" />
                <span>Loading preview from iPhone…</span>
              </div>
            ) : (
              <div className="lightbox-empty-state error">
                <AlertTriangleIcon size={22} />
                <span>{hdError || "Preview unavailable for this image."}</span>
                <button
                  type="button"
                  className="btn small"
                  onClick={() => {
                    hdCacheRef.current.delete(entryKey);
                    setRetryNonce((n) => n + 1);
                  }}
                >
                  <RefreshIcon size={14} />
                  <span>Try again</span>
                </button>
              </div>
            )}

            {showingThumbPlaceholder && loadingHd && (
              <div className="lightbox-loading-pill" role="status" aria-live="polite">
                <RefreshIcon size={13} className="spin" />
                <span>Loading full preview…</span>
              </div>
            )}
          </div>

          {entries.length > 1 && (
            <button
              type="button"
              className="lightbox-nav-btn next"
              onClick={() => onNavigate(currentIndex + 1)}
              disabled={!canNext}
              aria-label="Next photo"
              title="Next (Right Arrow)"
            >
              <ChevronRightIcon size={22} />
            </button>
          )}
        </div>

        <footer className="lightbox-footer">
          <div className="lightbox-meta-group">
            <div className="lightbox-meta-row tabular-num">
              {hdResult && hdResult.width > 0 && hdResult.height > 0 && (
                <>
                  <span>
                    {hdResult.width} × {hdResult.height}
                  </span>
                  <span aria-hidden="true">·</span>
                </>
              )}
              <span>{formatBytes(entry.size)}</span>
              {entry.modifiedMs != null && (
                <>
                  <span aria-hidden="true">·</span>
                  <span title={formatFullTimestamp(entry.modifiedMs)}>
                    {formatTimestamp(entry.modifiedMs)}
                  </span>
                </>
              )}
            </div>

            {heicLike && autoConvertHeic && (
              <span className="lightbox-compat-pill">
                <SparkleIcon size={13} />
                <span>Saves as .jpg automatically — opens free on Windows</span>
              </span>
            )}
          </div>

          <div className="lightbox-actions">
            {onRequestDelete && (
              <button
                type="button"
                className="btn subtle-danger small"
                disabled={copying || deleting}
                onClick={() => onRequestDelete(entry)}
                title="Delete this photo from your iPhone"
              >
                <TrashIcon size={14} />
                <span>{deleting ? "Deleting…" : "Delete"}</span>
              </button>
            )}

            <button
              type="button"
              className={`btn small ${isSelected ? "lightbox-selected-btn" : ""}`}
              onClick={() => onToggleSelect(entry.path)}
              aria-pressed={isSelected}
            >
              {isSelected && <CheckIcon size={14} />}
              <span>{isSelected ? "Selected" : "Select"}</span>
            </button>

            <button
              type="button"
              className="btn primary small"
              disabled={copying || deleting}
              onClick={() => onCopySingle(entry)}
            >
              <DownloadIcon size={15} />
              <span>Copy to PC</span>
            </button>
          </div>
        </footer>
      </div>
    </div>
  );
}
