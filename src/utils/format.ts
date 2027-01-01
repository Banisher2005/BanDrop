export function formatBytes(bytes: number | null | undefined): string {
  if (bytes == null || Number.isNaN(bytes) || bytes < 0) {
    return "—";
  }
  if (bytes < 1024) {
    return `${Math.round(bytes)} B`;
  }
  if (bytes < 1024 * 1024) {
    return `${(bytes / 1024).toFixed(1)} KB`;
  }
  if (bytes < 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }
  const gb = bytes / (1024 * 1024 * 1024);
  if (gb >= 100) {
    return `${Math.round(gb)} GB`;
  }
  if (gb >= 10) {
    return `${gb.toFixed(1)} GB`;
  }
  return `${gb.toFixed(2)} GB`;
}

export function formatStorageBytes(bytes: number | null | undefined): string {
  if (bytes == null || Number.isNaN(bytes) || bytes < 0) {
    return "—";
  }
  const gb = bytes / 1_000_000_000;
  if (gb >= 1) {
    if (gb >= 100 && Math.abs(gb - Math.round(gb)) < 0.05) {
      return `${Math.round(gb)} GB`;
    }
    return `${gb.toFixed(1)} GB`;
  }
  return formatBytes(bytes);
}

export function formatSpeed(bytesPerSec: number): string {
  if (!bytesPerSec || bytesPerSec <= 0) {
    return "0 B/s";
  }
  return `${formatBytes(bytesPerSec)}/s`;
}

export function formatTimestamp(ms?: number | null): string {
  if (!ms) {
    return "—";
  }
  const date = new Date(ms);
  const now = new Date();
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();

  if (sameDay) {
    return `Today, ${date.toLocaleTimeString([], {
      hour: "numeric",
      minute: "2-digit",
    })}`;
  }

  const sameYear = date.getFullYear() === now.getFullYear();
  return date.toLocaleDateString([], {
    month: "short",
    day: "numeric",
    ...(sameYear ? {} : { year: "numeric" }),
  });
}

export function formatFullTimestamp(ms?: number | null): string {
  if (!ms) return "";
  return new Date(ms).toLocaleString();
}

export function formatShortPath(fullPath?: string | null): string {
  if (!fullPath) return "Not set";
  const normalized = fullPath.replace(/[\\/]+$/, "");
  const parts = normalized.split(/[\\/]/).filter(Boolean);
  if (parts.length <= 2) return normalized;
  return `${parts[parts.length - 2]}\\${parts[parts.length - 1]}`;
}

export type FileCategory = "image" | "video" | "audio" | "document" | "archive" | "file";

const IMAGE_EXTS = new Set(["jpg", "jpeg", "png", "heic", "heif", "avif", "webp", "gif", "dng", "raw", "tif", "tiff", "bmp"]);
const PREVIEWABLE_IMAGE_EXTS = new Set(["jpg", "jpeg", "png", "webp", "gif", "bmp", "heic", "heif", "avif"]);
const HEIC_LIKE_EXTS = new Set(["heic", "heif", "avif"]);
const VIDEO_EXTS = new Set(["mov", "mp4", "m4v", "mkv", "avi", "webm", "3gp"]);
const AUDIO_EXTS = new Set(["mp3", "m4a", "wav", "aac", "flac", "ogg", "aiff"]);
const DOC_EXTS = new Set(["pdf", "doc", "docx", "txt", "md", "rtf", "xls", "xlsx", "csv", "ppt", "pptx", "pages", "numbers", "key", "epub"]);
const ARCHIVE_EXTS = new Set(["zip", "rar", "7z", "tar", "gz", "bz2"]);

export function getFileExtension(fileName: string): string {
  const dot = fileName.lastIndexOf(".");
  if (dot < 0 || dot === fileName.length - 1) return "";
  return fileName.slice(dot + 1).toLowerCase();
}

export function isPreviewableImageName(name: string): boolean {
  return PREVIEWABLE_IMAGE_EXTS.has(getFileExtension(name));
}

export function isHeicLikeName(name: string): boolean {
  return HEIC_LIKE_EXTS.has(getFileExtension(name));
}

export function isVideoName(name: string): boolean {
  return VIDEO_EXTS.has(getFileExtension(name));
}

export function getFileCategory(fileName: string): FileCategory {
  const ext = getFileExtension(fileName);
  if (!ext) return "file";
  if (IMAGE_EXTS.has(ext)) return "image";
  if (VIDEO_EXTS.has(ext)) return "video";
  if (AUDIO_EXTS.has(ext)) return "audio";
  if (DOC_EXTS.has(ext)) return "document";
  if (ARCHIVE_EXTS.has(ext)) return "archive";
  return "file";
}
