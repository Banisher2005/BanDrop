import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, asUiError } from "../api/tauri";
import {
  AlertTriangleIcon,
  AppsIcon,
  ArrowUpIcon,
  ArchiveIcon,
  BatteryChargingIcon,
  BatteryIcon,
  ChevronRightIcon,
  DownloadIcon,
  ExternalLinkIcon,
  EyeIcon,
  FileIcon,
  FileTextIcon,
  FolderIcon,
  FolderOpenIcon,
  GridIcon,
  ImageIcon,
  ListIcon,
  LockIcon,
  MusicIcon,
  PhoneIcon,
  RefreshIcon,
  SearchIcon,
  ShieldCheckIcon,
  SparkleIcon,
  TrashIcon,
  UploadIcon,
  UsbIcon,
  VideoIcon,
  WifiIcon,
  XIcon,
} from "../components/Icons";
import { MediaPreviewModal } from "../components/MediaPreviewModal";
import { PhotoGridCard } from "../components/PhotoGridCard";
import { WifiDropPanel } from "../components/WifiDropPanel";
import type {
  AfcEntry,
  AfcScope,
  SharedApp,
  UiError,
  UnifiedDevice,
  WifiServerStatus,
} from "../types/ipc";
import {
  formatBytes,
  formatFullTimestamp,
  formatShortPath,
  formatStorageBytes,
  formatTimestamp,
  getFileCategory,
  isHeicLikeName,
  isPreviewableImageName,
} from "../utils/format";
import { PreviewQueue } from "../utils/previewQueue";

type SourceTab = "photos" | "apps" | "media";
type ViewMode = "grid" | "list";

function scopeToKey(scope: AfcScope): string {
  return scope.kind === "media" ? "media" : `app:${scope.bundleId}`;
}

interface TransferPageProps {
  devices: UnifiedDevice[];
  selectedUsbId: string | null;
  onSelectUsbId: (id: string) => void;
  sharedApps: SharedApp[];
  loadingApps: boolean;
  onRefreshApps: () => void;
  wifiStatus: WifiServerStatus;
  togglingWifi: boolean;
  loadingDevices: boolean;
  downloadDir: string;
  autoConvertHeic: boolean;
  completedSendCount: number;
  onRefreshDevices: () => void;
  onPairUsb: (deviceId: string) => Promise<void>;
  onToggleWifi: () => void;
  onWifiStatusChange: (next: WifiServerStatus) => void;
  onToggleAutoConvertHeic: () => void;
  onChangeDownloadDir: () => void;
  onOpenDownloadDir: () => void;
  onOpenHowItWorks: () => void;
  onNotify: (message: string) => void;
}

function EntryIcon({ entry }: { entry: AfcEntry }) {
  if (entry.isDir) {
    return <FolderIcon size={17} className="entry-icon folder" />;
  }
  switch (getFileCategory(entry.name)) {
    case "image":
      return <ImageIcon size={17} className="entry-icon image" />;
    case "video":
      return <VideoIcon size={17} className="entry-icon video" />;
    case "audio":
      return <MusicIcon size={17} className="entry-icon audio" />;
    case "document":
      return <FileTextIcon size={17} className="entry-icon document" />;
    case "archive":
      return <ArchiveIcon size={17} className="entry-icon archive" />;
    default:
      return <FileIcon size={17} className="entry-icon file" />;
  }
}

export function TransferPage({
  devices,
  selectedUsbId,
  onSelectUsbId,
  sharedApps,
  loadingApps,
  onRefreshApps,
  wifiStatus,
  togglingWifi,
  loadingDevices,
  downloadDir,
  autoConvertHeic,
  completedSendCount,
  onRefreshDevices,
  onPairUsb,
  onToggleWifi,
  onWifiStatusChange,
  onToggleAutoConvertHeic,
  onChangeDownloadDir,
  onOpenDownloadDir,
  onOpenHowItWorks,
  onNotify,
}: TransferPageProps) {
  const usbDevices = useMemo(
    () => devices.filter((d) => d.connectionType === "usb"),
    [devices]
  );
  const trustedUsbDevices = useMemo(
    () => usbDevices.filter((d) => d.trustState === "trusted"),
    [usbDevices]
  );
  const wifiDevices = useMemo(
    () => devices.filter((d) => d.connectionType === "wifi"),
    [devices]
  );

  const activeUsb =
    trustedUsbDevices.find((d) => d.id === selectedUsbId) ??
    trustedUsbDevices[0] ??
    null;
  const activeUsbId = activeUsb?.id ?? null;
  const activeUsbName = activeUsb?.name ?? "iPhone";
  const untrustedUsb = activeUsb ? null : (usbDevices[0] ?? null);

  const [showWifiWhenConnected, setShowWifiWhenConnected] = useState(false);
  const [pairing, setPairing] = useState(false);

  const [sourceTab, setSourceTab] = useState<SourceTab>("photos");
  const [photosViewMode, setPhotosViewMode] = useState<ViewMode>("grid");
  const [selectedBundleId, setSelectedBundleId] = useState<string>("");
  const [currentPath, setCurrentPath] = useState<string>("/");
  const [entries, setEntries] = useState<AfcEntry[]>([]);
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(new Set());
  const [searchQuery, setSearchQuery] = useState("");
  const [loadingEntries, setLoadingEntries] = useState(false);
  const [busyTransferAction, setBusyTransferAction] = useState(false);
  const [deletingItems, setDeletingItems] = useState(false);
  const [pendingDeleteEntries, setPendingDeleteEntries] = useState<AfcEntry[] | null>(null);
  const [browseError, setBrowseError] = useState<UiError | null>(null);
  const [previewEntryPath, setPreviewEntryPath] = useState<string | null>(null);
  const [thumbCache, setThumbCache] = useState<
    Record<string, string | "loading" | "error">
  >({});

  const selectAllRef = useRef<HTMLInputElement | null>(null);
  const thumbCacheRef = useRef<Record<string, string | "loading" | "error">>({});
  const previewQueueRef = useRef<PreviewQueue>(new PreviewQueue(3));
  const mountedRef = useRef(true);

  const effectiveViewMode: ViewMode =
    sourceTab === "photos" ? photosViewMode : "list";

  useEffect(() => {
    mountedRef.current = true;
    const queue = previewQueueRef.current;
    return () => {
      mountedRef.current = false;
      queue.clearPending();
    };
  }, []);

  // Keep selected app valid when sharedApps updates
  useEffect(() => {
    if (sharedApps.length === 0) {
      setSelectedBundleId("");
      return;
    }
    const stillExists = sharedApps.some((a) => a.bundleId === selectedBundleId);
    if (!stillExists) {
      setSelectedBundleId(sharedApps[0].bundleId);
    }
  }, [sharedApps, selectedBundleId]);

  // Reset Wi-Fi toggle overlay if USB disconnects
  useEffect(() => {
    if (!activeUsb) {
      setShowWifiWhenConnected(false);
    }
  }, [activeUsb]);

  const selectedApp = useMemo(
    () => sharedApps.find((a) => a.bundleId === selectedBundleId) ?? null,
    [sharedApps, selectedBundleId]
  );

  const activeScope: AfcScope | null = useMemo(() => {
    if (sourceTab === "photos" || sourceTab === "media") {
      return { kind: "media" };
    }
    if (selectedBundleId) {
      return { kind: "appDocuments", bundleId: selectedBundleId };
    }
    return null;
  }, [sourceTab, selectedBundleId]);

  const thumbKeyFor = useCallback(
    (entry: AfcEntry) => {
      if (!activeUsbId || !activeScope) return entry.path;
      return `${activeUsbId}:${scopeToKey(activeScope)}:${entry.path}`;
    },
    [activeUsbId, activeScope]
  );

  const requestThumbnail = useCallback(
    (entry: AfcEntry) => {
      if (
        !activeUsbId ||
        !activeScope ||
        entry.isDir ||
        !isPreviewableImageName(entry.name)
      ) {
        return;
      }
      const key = `${activeUsbId}:${scopeToKey(activeScope)}:${entry.path}`;
      if (thumbCacheRef.current[key] !== undefined) {
        return;
      }

      const deviceId = activeUsbId;
      const scope = activeScope;
      const remotePath = entry.path;

      thumbCacheRef.current = { ...thumbCacheRef.current, [key]: "loading" };
      setThumbCache((prev) =>
        prev[key] !== undefined ? prev : { ...prev, [key]: "loading" }
      );

      previewQueueRef.current.enqueue(key, async () => {
        try {
          const result = await api.getUsbPreview(deviceId, scope, remotePath, 280);
          if (!mountedRef.current) return;
          thumbCacheRef.current = {
            ...thumbCacheRef.current,
            [key]: result.dataUrl,
          };
          setThumbCache((prev) => ({ ...prev, [key]: result.dataUrl }));
        } catch {
          if (!mountedRef.current) return;
          thumbCacheRef.current = { ...thumbCacheRef.current, [key]: "error" };
          setThumbCache((prev) => ({ ...prev, [key]: "error" }));
        }
      });
    },
    [activeUsbId, activeScope]
  );

  const cancelPendingThumbnail = useCallback(
    (entry: AfcEntry) => {
      if (!activeUsbId || !activeScope) return;
      const key = `${activeUsbId}:${scopeToKey(activeScope)}:${entry.path}`;
      const cancelled = previewQueueRef.current.cancelPending(key);
      if (cancelled && thumbCacheRef.current[key] === "loading") {
        const nextRef = { ...thumbCacheRef.current };
        delete nextRef[key];
        thumbCacheRef.current = nextRef;
        setThumbCache((prev) => {
          if (prev[key] !== "loading") return prev;
          const next = { ...prev };
          delete next[key];
          return next;
        });
      }
    },
    [activeUsbId, activeScope]
  );

  // Close lightbox when navigating into another folder
  useEffect(() => {
    setPreviewEntryPath(null);
  }, [currentPath]);

  // Clear unstarted queued fetches and close lightbox when switching views/devices
  useEffect(() => {
    setPreviewEntryPath(null);
    const clearedKeys = previewQueueRef.current.clearPending();
    if (clearedKeys.length > 0) {
      const nextRef = { ...thumbCacheRef.current };
      let changed = false;
      for (const key of clearedKeys) {
        if (nextRef[key] === "loading") {
          delete nextRef[key];
          changed = true;
        }
      }
      if (changed) {
        thumbCacheRef.current = nextRef;
        setThumbCache(nextRef);
      }
    }
  }, [activeUsbId, sourceTab, selectedBundleId, showWifiWhenConnected]);

  const rootPathForSource = sourceTab === "apps" ? "/Documents" : "/";

  const loadEntries = useCallback(
    async (pathToLoad: string, options?: { preserveSelection?: boolean }) => {
      if (!activeUsbId) {
        setEntries([]);
        return;
      }

      if (sourceTab === "apps" && !selectedBundleId) {
        setEntries([]);
        setBrowseError(null);
        return;
      }

      setLoadingEntries(true);
      setBrowseError(null);
      try {
        let list: AfcEntry[];
        if (sourceTab === "photos") {
          const raw = await api.browseUsbPhotos(activeUsbId);
          list = raw
            .filter(
              (item) =>
                !item.isDir &&
                !item.name.startsWith(".") &&
                !item.path.includes("/.MISC") &&
                !item.path.includes("/PhotoData")
            )
            .sort((a, b) => {
              const timeDiff = (b.modifiedMs ?? 0) - (a.modifiedMs ?? 0);
              if (timeDiff !== 0) return timeDiff;
              return b.name.localeCompare(a.name);
            });
          setCurrentPath("/DCIM");
        } else if (sourceTab === "apps") {
          list = await api.browseAfc(
            activeUsbId,
            { kind: "appDocuments", bundleId: selectedBundleId },
            pathToLoad
          );
          setCurrentPath(pathToLoad);
        } else {
          list = await api.browseAfc(activeUsbId, { kind: "media" }, pathToLoad);
          setCurrentPath(pathToLoad);
        }
        setEntries(list);
        if (options?.preserveSelection) {
          const validPaths = new Set(list.map((item) => item.path));
          setSelectedPaths((prev) => {
            const kept = new Set<string>();
            for (const p of prev) {
              if (validPaths.has(p)) kept.add(p);
            }
            return kept;
          });
        } else {
          setSelectedPaths(new Set());
        }
      } catch (err) {
        setBrowseError(asUiError(err));
      } finally {
        setLoadingEntries(false);
      }
    },
    [activeUsbId, sourceTab, selectedBundleId]
  );

  // Load folder only when device ID, source tab, selected app, or USB view visibility actually changes
  useEffect(() => {
    if (!activeUsbId || showWifiWhenConnected) return;
    setSearchQuery("");
    const startPath = sourceTab === "apps" ? "/Documents" : "/";
    void loadEntries(startPath);
  }, [activeUsbId, sourceTab, selectedBundleId, showWifiWhenConnected, loadEntries]);

  // Auto-refresh Shared App Files view when an upload completes
  const prevCompletedSendRef = useRef(completedSendCount);
  useEffect(() => {
    if (completedSendCount > prevCompletedSendRef.current) {
      prevCompletedSendRef.current = completedSendCount;
      if (activeUsbId && sourceTab === "apps" && selectedBundleId && !showWifiWhenConnected) {
        void loadEntries(currentPath, { preserveSelection: true });
      }
    }
  }, [
    completedSendCount,
    activeUsbId,
    sourceTab,
    selectedBundleId,
    showWifiWhenConnected,
    currentPath,
    loadEntries,
  ]);

  const filteredEntries = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter((entry) => entry.name.toLowerCase().includes(q));
  }, [entries, searchQuery]);

  const previewableEntries = useMemo(
    () =>
      filteredEntries.filter(
        (entry) => !entry.isDir && isPreviewableImageName(entry.name)
      ),
    [filteredEntries]
  );

  const previewIndex = useMemo(() => {
    if (!previewEntryPath) return -1;
    return previewableEntries.findIndex((e) => e.path === previewEntryPath);
  }, [previewEntryPath, previewableEntries]);

  const allFilteredSelected =
    filteredEntries.length > 0 &&
    filteredEntries.every((entry) => selectedPaths.has(entry.path));
  const someFilteredSelected =
    !allFilteredSelected &&
    filteredEntries.some((entry) => selectedPaths.has(entry.path));

  useEffect(() => {
    if (selectAllRef.current) {
      selectAllRef.current.indeterminate = someFilteredSelected;
    }
  }, [someFilteredSelected, effectiveViewMode, filteredEntries.length]);

  const selectedByteTotal = useMemo(() => {
    let total = 0;
    for (const entry of entries) {
      if (selectedPaths.has(entry.path) && !entry.isDir) {
        total += entry.size;
      }
    }
    return total;
  }, [entries, selectedPaths]);

  const selectedHasFolders = useMemo(
    () => entries.some((entry) => selectedPaths.has(entry.path) && entry.isDir),
    [entries, selectedPaths]
  );

  const toggleSelectAll = () => {
    setSelectedPaths((prev) => {
      const next = new Set(prev);
      if (allFilteredSelected) {
        for (const entry of filteredEntries) {
          next.delete(entry.path);
        }
      } else {
        for (const entry of filteredEntries) {
          next.add(entry.path);
        }
      }
      return next;
    });
  };

  const toggleEntrySelection = useCallback((path: string) => {
    setSelectedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(path)) {
        next.delete(path);
      } else {
        next.add(path);
      }
      return next;
    });
  }, []);

  const handleOpenPreview = useCallback((path: string) => {
    setPreviewEntryPath(path);
  }, []);

  const canDeleteInCurrentTab = sourceTab === "photos" || sourceTab === "apps";

  // Close delete confirmation on Escape key
  useEffect(() => {
    if (!pendingDeleteEntries || deletingItems) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setPendingDeleteEntries(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [pendingDeleteEntries, deletingItems]);

  const handleRequestDeleteSelected = () => {
    if (!canDeleteInCurrentTab || selectedPaths.size === 0) return;
    const targets = entries.filter((entry) => selectedPaths.has(entry.path));
    if (targets.length === 0) return;
    setPendingDeleteEntries(targets);
  };

  const handleRequestDeleteSingle = (entry: AfcEntry) => {
    if (!canDeleteInCurrentTab) return;
    setPendingDeleteEntries([entry]);
  };

  const handleConfirmDelete = async () => {
    if (!activeUsbId || !activeScope || !pendingDeleteEntries || pendingDeleteEntries.length === 0) {
      return;
    }
    const targets = pendingDeleteEntries;
    setDeletingItems(true);
    setBrowseError(null);
    try {
      const result = await api.deleteUsbItems(
        activeUsbId,
        activeScope,
        targets.map((t) => t.path)
      );
      const deletedSet = new Set(result.deletedPaths);

      if (deletedSet.size > 0) {
        // If lightbox was open on a deleted photo, advance cleanly to the next remaining photo.
        if (previewEntryPath && deletedSet.has(previewEntryPath)) {
          const remainingPreview = previewableEntries.filter((e) => !deletedSet.has(e.path));
          if (remainingPreview.length === 0) {
            setPreviewEntryPath(null);
          } else {
            const nextIdx = Math.min(previewIndex, remainingPreview.length - 1);
            setPreviewEntryPath(remainingPreview[Math.max(0, nextIdx)]?.path ?? null);
          }
        }

        setEntries((prev) => prev.filter((e) => !deletedSet.has(e.path)));
        setSelectedPaths((prev) => {
          const next = new Set(prev);
          for (const p of deletedSet) next.delete(p);
          return next;
        });

        const itemWord =
          sourceTab === "photos"
            ? deletedSet.size === 1
              ? "photo"
              : "photos"
            : deletedSet.size === 1
              ? "item"
              : "items";
        onNotify(`Deleted ${deletedSet.size} ${itemWord} from ${activeUsbName}`);
      }

      if (result.failed.length > 0) {
        const first = result.failed[0];
        const summary =
          result.failed.length === 1
            ? `${first.name}: ${first.reason}`
            : `${result.failed.length} items could not be deleted (e.g. ${first.name}: ${first.reason})`;
        setBrowseError({
          code: "USB_DELETE_FAILED",
          message: summary,
          recoverable: true,
        });
      }

      setPendingDeleteEntries(null);
    } catch (err) {
      setBrowseError(asUiError(err));
      setPendingDeleteEntries(null);
    } finally {
      setDeletingItems(false);
    }
  };

  const navigateUp = () => {
    if (currentPath === rootPathForSource) return;
    const parts = currentPath.split("/").filter(Boolean);
    parts.pop();
    const candidate = parts.length === 0 ? "/" : `/${parts.join("/")}`;
    const target = candidate.startsWith(rootPathForSource)
      ? candidate
      : rootPathForSource;
    void loadEntries(target);
  };

  const breadcrumbs = useMemo(() => {
    if (sourceTab === "photos") return [];
    const rootLabel =
      sourceTab === "apps" ? (selectedApp?.name ?? "App") : "Media";
    const root = rootPathForSource;
    const crumbs: { label: string; path: string }[] = [
      { label: rootLabel, path: root },
    ];

    const relative =
      root === "/"
        ? currentPath.replace(/^\/+/, "")
        : currentPath.startsWith(`${root}/`)
          ? currentPath.slice(root.length + 1)
          : "";

    if (!relative) return crumbs;

    const segments = relative.split("/").filter(Boolean);
    let acc = root === "/" ? "" : root;
    for (const seg of segments) {
      acc = `${acc}/${seg}`;
      crumbs.push({ label: seg, path: acc });
    }
    return crumbs;
  }, [sourceTab, selectedApp?.name, rootPathForSource, currentPath]);

  const handleCopyToPc = async () => {
    if (!activeUsbId || !activeScope || selectedPaths.size === 0) return;
    setBusyTransferAction(true);
    setBrowseError(null);
    try {
      const paths = Array.from(selectedPaths);
      await api.enqueueUsbDownloads(
        activeUsbId,
        activeUsbName,
        activeScope,
        paths,
        downloadDir || undefined
      );
      setSelectedPaths(new Set());
      if (paths.length === 1) {
        const single = entries.find((e) => e.path === paths[0]);
        onNotify(`Copying "${single?.name ?? "file"}" to PC`);
      } else {
        onNotify(`Copying ${paths.length} items to PC`);
      }
    } catch (err) {
      setBrowseError(asUiError(err));
    } finally {
      setBusyTransferAction(false);
    }
  };

  const handleCopySingle = async (entry: AfcEntry) => {
    if (!activeUsbId || !activeScope) return;
    setBusyTransferAction(true);
    setBrowseError(null);
    try {
      await api.enqueueUsbDownloads(
        activeUsbId,
        activeUsbName,
        activeScope,
        [entry.path],
        downloadDir || undefined
      );
      if (autoConvertHeic && isHeicLikeName(entry.name)) {
        onNotify(`Copying "${entry.name}" as JPG to PC`);
      } else {
        onNotify(`Copying "${entry.name}" to PC`);
      }
    } catch (err) {
      setBrowseError(asUiError(err));
    } finally {
      setBusyTransferAction(false);
    }
  };

  const handleSendFilesToApp = async () => {
    if (!activeUsbId || !selectedBundleId) return;
    setBrowseError(null);
    try {
      const localPaths = await api.pickFiles();
      if (localPaths.length === 0) return;
      setBusyTransferAction(true);
      await api.enqueueUsbUploads(
        activeUsbId,
        activeUsbName,
        selectedBundleId,
        localPaths,
        currentPath
      );
      const appName = selectedApp?.name ?? "iPhone";
      onNotify(
        localPaths.length === 1
          ? `Sending 1 file to ${appName}`
          : `Sending ${localPaths.length} files to ${appName}`
      );
    } catch (err) {
      setBrowseError(asUiError(err));
    } finally {
      setBusyTransferAction(false);
    }
  };

  const handlePair = async (deviceId: string) => {
    setPairing(true);
    try {
      await onPairUsb(deviceId);
    } finally {
      setPairing(false);
    }
  };

  const storagePercent =
    activeUsb?.totalBytes && activeUsb?.freeBytes != null && activeUsb.totalBytes > 0
      ? Math.min(
          100,
          Math.max(
            0,
            Math.round(
              ((activeUsb.totalBytes - activeUsb.freeBytes) / activeUsb.totalBytes) * 100
            )
          )
        )
      : null;

  return (
    <div className="page transfer-page">
      <header className="page-top-bar">
        <h1>Transfer</h1>

        <div className="top-bar-controls">
          <div className="dest-pill" title={downloadDir || "Destination folder not configured"}>
            <FolderIcon size={15} className="dest-pill-icon" />
            <span className="dest-pill-label">Saving to:</span>
            <span className="dest-pill-path">{formatShortPath(downloadDir)}</span>
            <span className="dest-pill-divider" aria-hidden="true" />
            <button
              type="button"
              className="dest-pill-action"
              onClick={onChangeDownloadDir}
            >
              Change
            </button>
            <button
              type="button"
              className="dest-pill-action"
              onClick={onOpenDownloadDir}
              disabled={!downloadDir}
            >
              Open
            </button>
          </div>

          <button
            type="button"
            className="btn small"
            onClick={onRefreshDevices}
            disabled={loadingDevices}
            title="Check for connected iPhones"
          >
            <RefreshIcon size={15} className={loadingDevices ? "spin" : ""} />
            <span>{loadingDevices ? "Checking…" : "Refresh"}</span>
          </button>
        </div>
      </header>

      {!activeUsb ? (
        <div
          className={`dual-workspace ${
            wifiStatus.running && wifiStatus.hotspot?.active && !untrustedUsb
              ? "dual-workspace--hotspot"
              : ""
          }`}
        >
          <WifiDropPanel
            wifiStatus={wifiStatus}
            wifiDevices={wifiDevices}
            toggling={togglingWifi}
            onToggleWifi={onToggleWifi}
            onWifiStatusChange={onWifiStatusChange}
            onCopied={onNotify}
          />

          <section
            className={`panel usb-status-panel ${
              wifiStatus.running && wifiStatus.hotspot?.active && !untrustedUsb
                ? "usb-status-panel--compact"
                : ""
            }`}
          >
            {wifiStatus.running && wifiStatus.hotspot?.active && !untrustedUsb ? (
              <div className="usb-compact-row">
                <div className="panel-title-group">
                  <span className="panel-icon">
                    <UsbIcon size={18} />
                  </span>
                  <div>
                    <div className="panel-title-row">
                      <h2>USB cable</h2>
                      <span className="status-pill neutral">Not connected</span>
                    </div>
                    <p className="panel-subtitle">
                      Plug in a Lightning or USB-C cable anytime to browse Camera Roll &amp; Shared
                      App files directly at full USB speed.
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  className="btn small"
                  onClick={onRefreshDevices}
                  disabled={loadingDevices}
                >
                  <RefreshIcon size={14} className={loadingDevices ? "spin" : ""} />
                  <span>Check cable</span>
                </button>
              </div>
            ) : (
              <>
                <div className="panel-header">
                  <div className="panel-title-group">
                    <span className="panel-icon">
                      <UsbIcon size={18} />
                    </span>
                    <div className="panel-title-block">
                      <div className="panel-title-row">
                        <h2>USB cable</h2>
                        <span
                          className={`status-pill ${
                            !untrustedUsb
                              ? "neutral"
                              : untrustedUsb.trustState === "usbDriverRequired"
                                ? "danger"
                                : "warn"
                          }`}
                        >
                          {!untrustedUsb
                            ? "Not connected"
                            : untrustedUsb.trustState === "locked"
                              ? "Locked"
                              : untrustedUsb.trustState === "trustRequired"
                                ? "Trust needed"
                                : "Driver needed"}
                        </span>
                      </div>
                      <p className="panel-subtitle">
                        Fastest direct cable transfer — zero Wi-Fi needed.
                      </p>
                    </div>
                  </div>
                </div>

                {!untrustedUsb && (
                  <div className="usb-state-body">
                    <p className="usb-state-lead">
                      Plug your iPhone into this PC with a Lightning or USB-C cable to browse and
                      copy files directly.
                    </p>
                    <ul className="usb-capability-list">
                      <li>
                        <ImageIcon size={16} className="usb-cap-icon" />
                        <div>
                          <strong>Photos &amp; Videos</strong>
                          <span>Camera Roll previews &amp; free HEIC → JPG export.</span>
                        </div>
                      </li>
                      <li>
                        <AppsIcon size={16} className="usb-cap-icon" />
                        <div>
                          <strong>Documents &amp; App Files</strong>
                          <span>Two-way transfer with apps like Chrome or VLC.</span>
                        </div>
                      </li>
                    </ul>
                    <div className="state-actions">
                      <button
                        type="button"
                        className="btn small"
                        onClick={onRefreshDevices}
                        disabled={loadingDevices}
                      >
                        <RefreshIcon size={14} className={loadingDevices ? "spin" : ""} />
                        <span>Check again</span>
                      </button>
                    </div>
                  </div>
                )}

                {untrustedUsb?.trustState === "locked" && (
                  <div className="usb-state-body">
                    <div className="callout warn">
                      <LockIcon size={18} className="callout-icon" />
                      <div>
                        <strong>Unlock {untrustedUsb.name}</strong>
                        <p>
                          Enter your passcode or unlock with Face ID on your iPhone so Windows can
                          connect over USB.
                        </p>
                      </div>
                    </div>
                    <div className="state-actions">
                      <button
                        type="button"
                        className="btn primary small"
                        onClick={onRefreshDevices}
                        disabled={loadingDevices}
                      >
                        <RefreshIcon size={14} className={loadingDevices ? "spin" : ""} />
                        <span>Retry</span>
                      </button>
                    </div>
                  </div>
                )}

                {untrustedUsb?.trustState === "trustRequired" && (
                  <div className="usb-state-body">
                    <div className="callout accent">
                      <ShieldCheckIcon size={18} className="callout-icon" />
                      <div>
                        <strong>Trust this computer on {untrustedUsb.name}</strong>
                        <ol className="step-list">
                          <li>
                            Unlock your iPhone and tap <strong>Trust</strong> if prompted.
                          </li>
                          <li>
                            Click <strong>Pair iPhone</strong> below to complete the connection.
                          </li>
                        </ol>
                      </div>
                    </div>
                    <div className="state-actions">
                      <button
                        type="button"
                        className="btn primary small"
                        onClick={() => void handlePair(untrustedUsb.id)}
                        disabled={pairing}
                      >
                        <ShieldCheckIcon size={14} />
                        <span>{pairing ? "Pairing…" : "Pair iPhone"}</span>
                      </button>
                      <button
                        type="button"
                        className="btn small"
                        onClick={onRefreshDevices}
                        disabled={loadingDevices}
                      >
                        Check again
                      </button>
                    </div>
                  </div>
                )}

                {untrustedUsb?.trustState === "usbDriverRequired" && (
                  <div className="usb-state-body">
                    <div className="callout danger">
                      <AlertTriangleIcon size={18} className="callout-icon" />
                      <div>
                        <strong>Windows USB driver needed</strong>
                        <p>
                          {untrustedUsb.detail ||
                            "Install a WinUSB or Apple Mobile Device USB driver so BanDrop can read your iPhone over cable."}
                        </p>
                        <p className="callout-note">
                          Tip: Wi-Fi Drop works right now with zero drivers.
                        </p>
                      </div>
                    </div>
                    <div className="state-actions">
                      <a
                        className="btn primary small"
                        href="ms-windows-store://pdp/?ProductId=9NP83LWLPZ9K"
                        target="_blank"
                        rel="noreferrer"
                      >
                        <span>Get Apple Devices</span>
                        <ExternalLinkIcon size={13} />
                      </a>
                      <a
                        className="btn small"
                        href={untrustedUsb.helpUrl || "https://zadig.akeo.ie/"}
                        target="_blank"
                        rel="noreferrer"
                      >
                        <span>Zadig guide</span>
                        <ExternalLinkIcon size={13} />
                      </a>
                      <button
                        type="button"
                        className="btn small"
                        onClick={onRefreshDevices}
                        disabled={loadingDevices}
                      >
                        Check again
                      </button>
                    </div>
                  </div>
                )}
              </>
            )}
          </section>
        </div>
      ) : (
        <div className="connected-workspace">
          <section className="device-strip" aria-label="Connected iPhone">
            <div className="device-strip-left">
              <div className="device-avatar">
                <PhoneIcon size={20} />
              </div>

              <div className="device-strip-info">
                <div className="device-strip-title-row">
                  {trustedUsbDevices.length > 1 ? (
                    <select
                      className="device-inline-select"
                      value={activeUsb.id}
                      onChange={(e) => onSelectUsbId(e.target.value)}
                      aria-label="Select connected iPhone"
                    >
                      {trustedUsbDevices.map((dev) => (
                        <option key={dev.id} value={dev.id}>
                          {dev.name}
                        </option>
                      ))}
                    </select>
                  ) : (
                    <h2 className="device-name">{activeUsb.name}</h2>
                  )}

                  <span className="status-pill success">USB connected</span>
                </div>

                <div className="device-meta-row">
                  {activeUsb.modelName && <span>{activeUsb.modelName}</span>}
                  {activeUsb.iosVersion && <span>iOS {activeUsb.iosVersion}</span>}
                  {activeUsb.batteryPercent != null && (
                    <span className="meta-inline tabular-num">
                      {activeUsb.batteryCharging ? (
                        <BatteryChargingIcon size={15} />
                      ) : (
                        <BatteryIcon size={15} />
                      )}
                      <span>
                        {activeUsb.batteryPercent}%
                        {activeUsb.batteryCharging ? " · Charging" : ""}
                      </span>
                    </span>
                  )}
                  {activeUsb.freeBytes != null && activeUsb.totalBytes != null && (
                    <span className="meta-inline storage-meta tabular-num">
                      <span>
                        {formatStorageBytes(activeUsb.freeBytes)} free of{" "}
                        {formatStorageBytes(activeUsb.totalBytes)}
                      </span>
                      {storagePercent !== null && (
                        <span
                          className="storage-meter"
                          aria-hidden="true"
                          title={`${storagePercent}% used`}
                        >
                          <span
                            className="storage-meter-fill"
                            style={{ width: `${storagePercent}%` }}
                          />
                        </span>
                      )}
                    </span>
                  )}
                </div>
              </div>
            </div>

            <div className="device-strip-right">
              <button
                type="button"
                className={`btn small ${showWifiWhenConnected ? "primary" : ""}`}
                onClick={() => setShowWifiWhenConnected((prev) => !prev)}
              >
                {showWifiWhenConnected ? (
                  <>
                    <UsbIcon size={15} />
                    <span>Back to USB files</span>
                  </>
                ) : (
                  <>
                    <WifiIcon size={15} />
                    <span>Wi-Fi Drop</span>
                    {wifiStatus.running && <span className="status-dot online" />}
                  </>
                )}
              </button>
            </div>
          </section>

          {showWifiWhenConnected ? (
            <WifiDropPanel
              wifiStatus={wifiStatus}
              wifiDevices={wifiDevices}
              toggling={togglingWifi}
              onToggleWifi={onToggleWifi}
              onWifiStatusChange={onWifiStatusChange}
              onCopied={onNotify}
            />
          ) : (
            <section className="browser-shell" aria-label="iPhone file browser">
              <div className="browser-header">
                <div className="browser-header-row">
                  <div className="source-pills" role="tablist" aria-label="iPhone file sources">
                    <button
                      type="button"
                      role="tab"
                      aria-selected={sourceTab === "photos"}
                      className={`source-pill ${sourceTab === "photos" ? "active" : ""}`}
                      onClick={() => setSourceTab("photos")}
                    >
                      <ImageIcon size={16} />
                      <span>Photos &amp; Videos</span>
                    </button>

                    <button
                      type="button"
                      role="tab"
                      aria-selected={sourceTab === "apps"}
                      className={`source-pill ${sourceTab === "apps" ? "active" : ""}`}
                      onClick={() => setSourceTab("apps")}
                    >
                      <FileTextIcon size={16} />
                      <span>Documents &amp; App Files</span>
                      {sharedApps.length > 0 && (
                        <span className="pill-count tabular-num">{sharedApps.length}</span>
                      )}
                    </button>

                    <button
                      type="button"
                      role="tab"
                      aria-selected={sourceTab === "media"}
                      className={`source-pill ${sourceTab === "media" ? "active" : ""}`}
                      onClick={() => setSourceTab("media")}
                    >
                      <FolderIcon size={16} />
                      <span>All Media Folders</span>
                    </button>
                  </div>

                  {sourceTab === "photos" && (
                    <button
                      type="button"
                      className={`heic-toggle-pill ${autoConvertHeic ? "is-on" : "is-off"}`}
                      onClick={onToggleAutoConvertHeic}
                      aria-pressed={autoConvertHeic}
                      title={
                        autoConvertHeic
                          ? "Free automatic HEIC/AVIF → JPG conversion is On (click to save original HEIC)"
                          : "Saving original HEIC/AVIF files untouched (click to auto-convert to JPG for free)"
                      }
                    >
                      <SparkleIcon size={14} />
                      <span>HEIC → JPG: {autoConvertHeic ? "On" : "Off"}</span>
                    </button>
                  )}
                </div>

                {sourceTab === "apps" && (
                  <div className="source-subbar">
                    {loadingApps ? (
                      <div className="skeleton-inline" aria-label="Loading shared apps" />
                    ) : sharedApps.length === 0 ? (
                      <div className="source-empty-inline">
                        <span>
                          No file-sharing apps found on this iPhone. Apps like Chrome or VLC let
                          you move files both ways over USB.
                        </span>
                        <div className="inline-actions">
                          <button type="button" className="btn tiny" onClick={onRefreshApps}>
                            Refresh apps
                          </button>
                          <button type="button" className="link-inline" onClick={onOpenHowItWorks}>
                            How it works
                          </button>
                        </div>
                      </div>
                    ) : (
                      <div className="apps-bar">
                        <div className="apps-selector-row">
                          {sharedApps.length <= 6 ? (
                            <div className="app-chip-list" role="radiogroup" aria-label="Choose iPhone app">
                              {sharedApps.map((app) => (
                                <button
                                  key={app.bundleId}
                                  type="button"
                                  role="radio"
                                  aria-checked={selectedBundleId === app.bundleId}
                                  className={`app-chip ${
                                    selectedBundleId === app.bundleId ? "active" : ""
                                  }`}
                                  title={app.bundleId}
                                  onClick={() => setSelectedBundleId(app.bundleId)}
                                >
                                  {app.name}
                                </button>
                              ))}
                            </div>
                          ) : (
                            <label className="inline-field">
                              <span>App</span>
                              <select
                                value={selectedBundleId}
                                onChange={(e) => setSelectedBundleId(e.target.value)}
                              >
                                {sharedApps.map((app) => (
                                  <option key={app.bundleId} value={app.bundleId}>
                                    {app.name}
                                  </option>
                                ))}
                              </select>
                            </label>
                          )}
                        </div>

                        {selectedApp && (
                          <p className="source-tip">
                            <strong>USB documents:</strong> Send PDFs, docs, or ZIPs to{" "}
                            <strong>{selectedApp.name}</strong> (appears in iPhone Files &rarr; On My
                            iPhone &rarr; {selectedApp.name}), or move iPhone files there to copy to
                            PC. Need files from iCloud Drive or other folders?{" "}
                            <button
                              type="button"
                              className="link-inline"
                              onClick={() => setShowWifiWhenConnected(true)}
                            >
                              Use Wi-Fi Drop
                            </button>
                            .
                          </p>
                        )}
                      </div>
                    )}
                  </div>
                )}

                {sourceTab === "media" && (
                  <div className="source-subbar">
                    <p className="source-tip">
                      Raw iOS media folders under <code className="mono">/var/mobile/Media</code>.
                    </p>
                  </div>
                )}
              </div>

              {(sourceTab !== "apps" || sharedApps.length > 0) && (
                <>
                  <div className="browser-toolbar">
                    <div className="browser-toolbar-left">
                      {sourceTab === "photos" ? (
                        <div className="photos-toolbar-summary">
                          {effectiveViewMode === "grid" && (
                            <label className="grid-select-all">
                              <input
                                ref={selectAllRef}
                                type="checkbox"
                                checked={allFilteredSelected}
                                onChange={toggleSelectAll}
                                disabled={loadingEntries || filteredEntries.length === 0}
                                aria-label="Select all photos"
                              />
                              <span>Select all</span>
                            </label>
                          )}
                          <span className="toolbar-summary tabular-num">
                            {loadingEntries
                              ? "Loading Camera Roll…"
                              : searchQuery.trim()
                                ? `${filteredEntries.length} of ${entries.length} items`
                                : `${entries.length} ${entries.length === 1 ? "item" : "items"} · newest first`}
                          </span>
                        </div>
                      ) : (
                        <nav className="breadcrumbs" aria-label="Current folder">
                          <button
                            type="button"
                            className="icon-btn small"
                            onClick={navigateUp}
                            disabled={currentPath === rootPathForSource || loadingEntries}
                            title="Go up one folder"
                            aria-label="Go up one folder"
                          >
                            <ArrowUpIcon size={15} />
                          </button>

                          {breadcrumbs.map((crumb, index) => {
                            const isLast = index === breadcrumbs.length - 1;
                            return (
                              <span key={crumb.path} className="crumb-segment">
                                {index > 0 && (
                                  <ChevronRightIcon size={14} className="crumb-sep" />
                                )}
                                <button
                                  type="button"
                                  className={`crumb-btn ${isLast ? "current" : ""}`}
                                  disabled={isLast}
                                  onClick={() => void loadEntries(crumb.path)}
                                >
                                  {crumb.label}
                                </button>
                              </span>
                            );
                          })}
                        </nav>
                      )}
                    </div>

                    <div className="browser-toolbar-right">
                      <div className="search-input-wrap">
                        <SearchIcon size={15} className="search-input-icon" />
                        <input
                          type="text"
                          className="search-input"
                          value={searchQuery}
                          onChange={(e) => setSearchQuery(e.target.value)}
                          placeholder="Filter by name…"
                          aria-label="Filter files by name"
                        />
                        {searchQuery && (
                          <button
                            type="button"
                            className="search-clear-btn"
                            onClick={() => setSearchQuery("")}
                            aria-label="Clear filter"
                          >
                            <XIcon size={13} />
                          </button>
                        )}
                      </div>

                      {sourceTab === "photos" && (
                        <div className="view-toggle" role="group" aria-label="View mode">
                          <button
                            type="button"
                            className={`view-toggle-btn ${photosViewMode === "grid" ? "active" : ""}`}
                            aria-pressed={photosViewMode === "grid"}
                            onClick={() => setPhotosViewMode("grid")}
                            title="Photo grid view"
                            aria-label="Grid view"
                          >
                            <GridIcon size={15} />
                          </button>
                          <button
                            type="button"
                            className={`view-toggle-btn ${photosViewMode === "list" ? "active" : ""}`}
                            aria-pressed={photosViewMode === "list"}
                            onClick={() => setPhotosViewMode("list")}
                            title="File list view"
                            aria-label="List view"
                          >
                            <ListIcon size={15} />
                          </button>
                        </div>
                      )}

                      <button
                        type="button"
                        className="icon-btn"
                        onClick={() => void loadEntries(currentPath, { preserveSelection: true })}
                        disabled={loadingEntries}
                        title="Reload folder"
                        aria-label="Reload folder"
                      >
                        <RefreshIcon size={15} className={loadingEntries ? "spin" : ""} />
                      </button>

                      {sourceTab === "apps" && selectedApp && (
                        <button
                          type="button"
                          className="btn"
                          onClick={() => void handleSendFilesToApp()}
                          disabled={busyTransferAction}
                          title={`Send files from PC to ${selectedApp.name} on iPhone`}
                        >
                          <UploadIcon size={15} />
                          <span>Send to {selectedApp.name}</span>
                        </button>
                      )}

                      <button
                        type="button"
                        className="btn primary"
                        disabled={selectedPaths.size === 0 || busyTransferAction}
                        onClick={() => void handleCopyToPc()}
                      >
                        <DownloadIcon size={15} />
                        <span>
                          {selectedPaths.size > 0
                            ? `Copy to PC (${selectedPaths.size})`
                            : "Copy to PC"}
                        </span>
                      </button>
                    </div>
                  </div>

                  {selectedPaths.size > 0 && (
                    <div className="selection-bar">
                      <span className="tabular-num">
                        <strong>{selectedPaths.size}</strong>{" "}
                        {selectedPaths.size === 1 ? "item" : "items"} selected
                        {!selectedHasFolders && selectedByteTotal > 0
                          ? ` · ${formatBytes(selectedByteTotal)}`
                          : selectedHasFolders && selectedByteTotal > 0
                            ? ` · ${formatBytes(selectedByteTotal)} + folder contents`
                            : ""}
                      </span>
                      <div className="selection-bar-actions">
                        <button
                          type="button"
                          className="link-inline"
                          onClick={() => setSelectedPaths(new Set())}
                        >
                          Clear selection
                        </button>
                        {canDeleteInCurrentTab && (
                          <button
                            type="button"
                            className="btn subtle-danger tiny"
                            disabled={busyTransferAction || deletingItems}
                            onClick={handleRequestDeleteSelected}
                            title={
                              sourceTab === "photos"
                                ? "Delete selected photos/videos directly from your iPhone via Apple PTP"
                                : "Delete selected items from this iPhone app's Documents folder"
                            }
                          >
                            <TrashIcon size={13} />
                            <span>
                              {deletingItems ? "Deleting…" : "Delete from iPhone"}
                            </span>
                          </button>
                        )}
                      </div>
                    </div>
                  )}

                  {browseError && (
                    <div className="inline-error">
                      <div>
                        <strong>
                          {browseError.code === "USB_DELETE_FAILED"
                            ? "Could not delete from iPhone:"
                            : "Couldn't complete action:"}
                        </strong>{" "}
                        {browseError.message}
                      </div>
                      <button
                        type="button"
                        className="btn tiny"
                        onClick={() => void loadEntries(currentPath)}
                      >
                        Try again
                      </button>
                    </div>
                  )}

                  {effectiveViewMode === "grid" ? (
                    <div className="photo-grid-wrap">
                      {loadingEntries ? (
                        <div className="photo-grid" aria-label="Loading photos">
                          {Array.from({ length: 12 }).map((_, idx) => (
                            <div key={`grid-skel-${idx}`} className="photo-card is-skeleton">
                              <div className="photo-card-frame">
                                <div className="photo-card-skeleton" />
                              </div>
                              <div className="photo-card-meta">
                                <span
                                  className="skeleton-box name"
                                  style={{ width: `${55 + ((idx * 13) % 30)}%` }}
                                />
                                <span className="skeleton-box size" />
                              </div>
                            </div>
                          ))}
                        </div>
                      ) : filteredEntries.length === 0 ? (
                        <div className="grid-empty-wrap">
                          {searchQuery.trim() ? (
                            <div className="table-empty">
                              <p>No files match &ldquo;{searchQuery.trim()}&rdquo;.</p>
                              <button
                                type="button"
                                className="btn small"
                                onClick={() => setSearchQuery("")}
                              >
                                Clear filter
                              </button>
                            </div>
                          ) : (
                            <div className="table-empty">
                              <ImageIcon size={24} className="empty-icon" />
                              <p>No photos or videos found in your Camera Roll yet.</p>
                            </div>
                          )}
                        </div>
                      ) : (
                        <div className="photo-grid">
                          {filteredEntries.map((entry) => {
                            const key = thumbKeyFor(entry);
                            return (
                              <PhotoGridCard
                                key={entry.path}
                                entry={entry}
                                thumbState={thumbCache[key]}
                                checked={selectedPaths.has(entry.path)}
                                selectionMode={selectedPaths.size > 0}
                                autoConvertHeic={autoConvertHeic}
                                onRequestThumb={requestThumbnail}
                                onCancelPendingThumb={cancelPendingThumbnail}
                                onToggleSelect={toggleEntrySelection}
                                onOpenPreview={handleOpenPreview}
                              />
                            );
                          })}
                        </div>
                      )}
                    </div>
                  ) : (
                  <div className="file-table-wrap">
                    <table className="file-table">
                      <thead>
                        <tr>
                          <th className="col-check">
                            <input
                              ref={selectAllRef}
                              type="checkbox"
                              checked={allFilteredSelected}
                              onChange={toggleSelectAll}
                              disabled={loadingEntries || filteredEntries.length === 0}
                              aria-label="Select all items"
                            />
                          </th>
                          <th className="col-name">Name</th>
                          <th className="col-size">Size</th>
                          <th className="col-date">Modified</th>
                        </tr>
                      </thead>
                      <tbody>
                        {loadingEntries ? (
                          Array.from({ length: 6 }).map((_, idx) => (
                            <tr key={`skeleton-${idx}`} className="skeleton-row">
                              <td className="col-check">
                                <span className="skeleton-box check" />
                              </td>
                              <td className="col-name">
                                <span
                                  className="skeleton-box name"
                                  style={{ width: `${52 + ((idx * 17) % 32)}%` }}
                                />
                              </td>
                              <td className="col-size">
                                <span className="skeleton-box size" />
                              </td>
                              <td className="col-date">
                                <span className="skeleton-box date" />
                              </td>
                            </tr>
                          ))
                        ) : filteredEntries.length === 0 ? (
                          <tr>
                            <td colSpan={4} className="table-empty-cell">
                              {searchQuery.trim() ? (
                                <div className="table-empty">
                                  <p>No files match &ldquo;{searchQuery.trim()}&rdquo;.</p>
                                  <button
                                    type="button"
                                    className="btn small"
                                    onClick={() => setSearchQuery("")}
                                  >
                                    Clear filter
                                  </button>
                                </div>
                              ) : sourceTab === "photos" ? (
                                <div className="table-empty">
                                  <ImageIcon size={24} className="empty-icon" />
                                  <p>No photos or videos found in your Camera Roll yet.</p>
                                </div>
                              ) : sourceTab === "apps" && selectedApp ? (
                                <div className="table-empty">
                                  <FolderOpenIcon size={24} className="empty-icon" />
                                  <p>
                                    No documents in <strong>{selectedApp.name}</strong> yet. Send
                                    documents from your PC to open them in iPhone Files &rarr; On My
                                    iPhone &rarr; {selectedApp.name}, or use Wi-Fi Drop to pull any
                                    document directly from iPhone Files / iCloud Drive.
                                  </p>
                                  <div className="inline-actions">
                                    <button
                                      type="button"
                                      className="btn primary small"
                                      onClick={() => void handleSendFilesToApp()}
                                    >
                                      <UploadIcon size={15} />
                                      <span>Send documents to {selectedApp.name}</span>
                                    </button>
                                    <button
                                      type="button"
                                      className="btn small"
                                      onClick={() => setShowWifiWhenConnected(true)}
                                    >
                                      <WifiIcon size={15} />
                                      <span>Open Wi-Fi Drop</span>
                                    </button>
                                  </div>
                                </div>
                              ) : (
                                <div className="table-empty">
                                  <FolderOpenIcon size={24} className="empty-icon" />
                                  <p>This folder is empty.</p>
                                  {currentPath !== rootPathForSource && (
                                    <button
                                      type="button"
                                      className="btn small"
                                      onClick={navigateUp}
                                    >
                                      Go up
                                    </button>
                                  )}
                                </div>
                              )}
                            </td>
                          </tr>
                        ) : (
                          filteredEntries.map((entry) => {
                            const checked = selectedPaths.has(entry.path);
                            const previewable =
                              !entry.isDir && isPreviewableImageName(entry.name);
                            return (
                              <tr
                                key={entry.path}
                                className={`file-row ${checked ? "selected" : ""}`}
                                onClick={() => {
                                  if (entry.isDir) {
                                    void loadEntries(entry.path);
                                  } else {
                                    toggleEntrySelection(entry.path);
                                  }
                                }}
                              >
                                <td
                                  className="col-check"
                                  onClick={(e) => e.stopPropagation()}
                                >
                                  <input
                                    type="checkbox"
                                    checked={checked}
                                    onChange={() => toggleEntrySelection(entry.path)}
                                    aria-label={`Select ${entry.name}`}
                                  />
                                </td>
                                <td className="col-name">
                                  <div className="entry-cell">
                                    <EntryIcon entry={entry} />
                                    {entry.isDir ? (
                                      <button
                                        type="button"
                                        className="folder-link"
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          void loadEntries(entry.path);
                                        }}
                                      >
                                        {entry.name}
                                      </button>
                                    ) : (
                                      <span className="entry-name" title={entry.name}>
                                        {entry.name}
                                      </span>
                                    )}
                                    {!entry.isDir &&
                                      autoConvertHeic &&
                                      isHeicLikeName(entry.name) && (
                                        <span className="entry-convert-tag">→ JPG</span>
                                      )}
                                    {previewable && (
                                      <button
                                        type="button"
                                        className="row-preview-btn"
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          handleOpenPreview(entry.path);
                                        }}
                                        aria-label={`Preview ${entry.name}`}
                                        title="Quick preview"
                                      >
                                        <EyeIcon size={14} />
                                        <span>Preview</span>
                                      </button>
                                    )}
                                  </div>
                                </td>
                                <td className="col-size tabular-num">
                                  {entry.isDir ? "—" : formatBytes(entry.size)}
                                </td>
                                <td
                                  className="col-date tabular-num"
                                  title={formatFullTimestamp(entry.modifiedMs)}
                                >
                                  {formatTimestamp(entry.modifiedMs)}
                                </td>
                              </tr>
                            );
                          })
                        )}
                      </tbody>
                    </table>
                  </div>
                  )}
                </>
              )}
            </section>
          )}
        </div>
      )}

      {previewIndex >= 0 && activeUsbId && activeScope && (
        <MediaPreviewModal
          deviceId={activeUsbId}
          scope={activeScope}
          entries={previewableEntries}
          currentIndex={previewIndex}
          cachedThumbs={thumbCache}
          thumbKeyFor={thumbKeyFor}
          isSelected={selectedPaths.has(previewableEntries[previewIndex].path)}
          autoConvertHeic={autoConvertHeic}
          copying={busyTransferAction}
          deleting={deletingItems}
          onClose={() => setPreviewEntryPath(null)}
          onNavigate={(nextIndex) => {
            const target = previewableEntries[nextIndex];
            if (target) setPreviewEntryPath(target.path);
          }}
          onToggleSelect={toggleEntrySelection}
          onCopySingle={(entry) => void handleCopySingle(entry)}
          onRequestDelete={canDeleteInCurrentTab ? handleRequestDeleteSingle : undefined}
        />
      )}

      {pendingDeleteEntries && pendingDeleteEntries.length > 0 && (
        <div
          className="confirm-backdrop"
          role="alertdialog"
          aria-modal="true"
          aria-labelledby="confirm-delete-title"
          onClick={() => {
            if (!deletingItems) setPendingDeleteEntries(null);
          }}
        >
          <div className="confirm-dialog" onClick={(e) => e.stopPropagation()}>
            <div className="confirm-dialog-head">
              <span className="confirm-dialog-icon">
                <TrashIcon size={18} />
              </span>
              <div>
                <h2 id="confirm-delete-title">
                  Delete {pendingDeleteEntries.length}{" "}
                  {sourceTab === "photos"
                    ? pendingDeleteEntries.length === 1
                      ? "photo"
                      : "photos"
                    : pendingDeleteEntries.length === 1
                      ? "item"
                      : "items"}{" "}
                  from {activeUsbName}?
                </h2>
                <p className="confirm-dialog-copy">
                  {sourceTab === "photos" ? (
                    <>
                      This deletes the selected files directly on your iPhone using Apple&rsquo;s
                      USB PTP interface (usually permanently, bypassing Recently Deleted). Keep
                      your iPhone screen unlocked while deleting.
                    </>
                  ) : (
                    <>
                      This permanently deletes the selected items from{" "}
                      <strong>{selectedApp?.name ?? "this app"}</strong> on your iPhone.
                    </>
                  )}
                </p>
              </div>
            </div>

            <ul className="confirm-file-list">
              {pendingDeleteEntries.slice(0, 4).map((item) => (
                <li key={item.path}>
                  <span className="truncate-name">{item.name}</span>
                  {!item.isDir && (
                    <span className="confirm-file-size tabular-num">
                      {formatBytes(item.size)}
                    </span>
                  )}
                </li>
              ))}
              {pendingDeleteEntries.length > 4 && (
                <li className="confirm-file-more">
                  and {pendingDeleteEntries.length - 4} more…
                </li>
              )}
            </ul>

            <div className="confirm-dialog-actions">
              <button
                type="button"
                className="btn"
                disabled={deletingItems}
                onClick={() => setPendingDeleteEntries(null)}
                autoFocus
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn danger"
                disabled={deletingItems}
                onClick={() => void handleConfirmDelete()}
              >
                <TrashIcon size={14} />
                <span>{deletingItems ? "Deleting…" : "Delete permanently"}</span>
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
