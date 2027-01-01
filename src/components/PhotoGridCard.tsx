import { memo, useEffect, useRef } from "react";
import type { AfcEntry } from "../types/ipc";
import {
  formatBytes,
  getFileExtension,
  isHeicLikeName,
  isPreviewableImageName,
  isVideoName,
} from "../utils/format";
import { FileIcon, ImageIcon, VideoIcon } from "./Icons";

export type ThumbState = string | "loading" | "error" | undefined;

interface PhotoGridCardProps {
  entry: AfcEntry;
  thumbState: ThumbState;
  checked: boolean;
  selectionMode?: boolean;
  autoConvertHeic: boolean;
  onRequestThumb: (entry: AfcEntry) => void;
  onCancelPendingThumb: (entry: AfcEntry) => void;
  onToggleSelect: (path: string) => void;
  onOpenPreview: (path: string) => void;
}

export const PhotoGridCard = memo(function PhotoGridCard({
  entry,
  thumbState,
  checked,
  selectionMode = false,
  autoConvertHeic,
  onRequestThumb,
  onCancelPendingThumb,
  onToggleSelect,
  onOpenPreview,
}: PhotoGridCardProps) {
  const cardRef = useRef<HTMLDivElement | null>(null);
  const previewable = !entry.isDir && isPreviewableImageName(entry.name);
  const video = !entry.isDir && isVideoName(entry.name);
  const heicLike = !entry.isDir && isHeicLikeName(entry.name);
  const ext = getFileExtension(entry.name).toUpperCase();

  const isLoaded = typeof thumbState === "string" && thumbState.startsWith("data:");
  const isError = thumbState === "error";
  const needsObservation = previewable && !isLoaded && !isError;

  useEffect(() => {
    if (!needsObservation) return;
    const node = cardRef.current;
    if (!node) return;

    if (typeof IntersectionObserver === "undefined") {
      onRequestThumb(entry);
      return;
    }

    const observer = new IntersectionObserver(
      (observerEntries) => {
        for (const item of observerEntries) {
          if (item.isIntersecting) {
            onRequestThumb(entry);
          } else {
            onCancelPendingThumb(entry);
          }
        }
      },
      { rootMargin: "160px" }
    );

    observer.observe(node);

    return () => {
      observer.disconnect();
      onCancelPendingThumb(entry);
    };
  }, [needsObservation, entry, onRequestThumb, onCancelPendingThumb]);

  let badgeText: string | null = null;
  let badgeTone: "accent" | "neutral" = "neutral";
  if (heicLike) {
    if (autoConvertHeic) {
      badgeText = "JPG";
      badgeTone = "accent";
    } else {
      badgeText = ext || "HEIC";
      badgeTone = "neutral";
    }
  } else if (video) {
    badgeText = ext || "VIDEO";
    badgeTone = "neutral";
  }

  return (
    <div
      ref={cardRef}
      className={`photo-card ${checked ? "selected" : ""} ${selectionMode ? "selection-mode" : ""}`}
    >
      <div className="photo-card-frame">
        <button
          type="button"
          className="photo-card-trigger"
          onClick={() => {
            if (previewable) {
              onOpenPreview(entry.path);
            } else {
              onToggleSelect(entry.path);
            }
          }}
          aria-label={
            previewable
              ? `Preview ${entry.name}`
              : `${checked ? "Deselect" : "Select"} ${entry.name}`
          }
        >
          {previewable ? (
            isLoaded ? (
              <img
                src={thumbState}
                alt={entry.name}
                className="photo-card-img"
                decoding="async"
              />
            ) : isError ? (
              <div className="photo-card-fallback">
                <ImageIcon size={22} />
                <span>Preview unavailable</span>
              </div>
            ) : (
              <div className="photo-card-skeleton" aria-hidden="true" />
            )
          ) : video ? (
            <div className="photo-card-placeholder video">
              <VideoIcon size={26} />
              <span>{ext || "VIDEO"}</span>
            </div>
          ) : (
            <div className="photo-card-placeholder">
              <FileIcon size={24} />
              <span>{ext || "FILE"}</span>
            </div>
          )}
        </button>

        <label
          className={`photo-card-check ${checked ? "checked" : ""}`}
          onClick={(e) => e.stopPropagation()}
        >
          <input
            type="checkbox"
            checked={checked}
            onChange={() => onToggleSelect(entry.path)}
            aria-label={`Select ${entry.name}`}
          />
        </label>

        {badgeText && (
          <span
            className={`photo-card-badge ${badgeTone}`}
            title={
              heicLike && autoConvertHeic
                ? `${ext || "HEIC"} auto-converts to JPG on copy`
                : undefined
            }
          >
            {badgeText}
          </span>
        )}
      </div>

      <div className="photo-card-meta">
        <span className="photo-card-name truncate-name" title={entry.name}>
          {entry.name}
        </span>
        <span className="photo-card-size tabular-num">
          {formatBytes(entry.size)}
        </span>
      </div>
    </div>
  );
});
