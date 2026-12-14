import { useEffect, useMemo, useState } from "react";
import { api, asUiError } from "../api/tauri";
import type {
  AfcEntry,
  AfcScope,
  SharedApp,
  UiError,
  UnifiedDevice,
} from "../types/ipc";
import { formatBytes, formatTimestamp } from "../utils/format";

interface BrowsePageProps {
  devices: UnifiedDevice[];
  selectedDeviceId: string | null;
  defaultDownloadDir: string;
  onSelectDevice: (deviceId: string) => void;
  onQueuedDownloads: () => void;
}

export function BrowsePage({
  devices,
  selectedDeviceId,
  defaultDownloadDir,
  onSelectDevice,
  onQueuedDownloads,
}: BrowsePageProps) {
  const usbDevices = useMemo(
    () =>
      devices.filter(
        (d) => d.connectionType === "usb" && d.trustState === "trusted"
      ),
    [devices]
  );

  const activeDevice =
    usbDevices.find((d) => d.id === selectedDeviceId) ?? usbDevices[0] ?? null;

  const [scopeKind, setScopeKind] = useState<"media" | "appDocuments">("media");
  const [apps, setApps] = useState<SharedApp[]>([]);
  const [selectedBundleId, setSelectedBundleId] = useState<string>("");
  const [currentPath, setCurrentPath] = useState<string>("/");
  const [entries, setEntries] = useState<AfcEntry[]>([]);
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(new Set());
  const [destDir, setDestDir] = useState<string>(defaultDownloadDir);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<UiError | null>(null);

  useEffect(() => {
    if (!destDir && defaultDownloadDir) {
      setDestDir(defaultDownloadDir);
    }
  }, [defaultDownloadDir, destDir]);

  useEffect(() => {
    if (activeDevice && activeDevice.id !== selectedDeviceId) {
      onSelectDevice(activeDevice.id);
    }
  }, [activeDevice, selectedDeviceId, onSelectDevice]);

  useEffect(() => {
    if (!activeDevice) {
      setApps([]);
      return;
    }
    api
      .listUsbApps(activeDevice.id)
      .then((list) => {
        setApps(list);
        if (list.length > 0 && !selectedBundleId) {
          setSelectedBundleId(list[0].bundleId);
        }
      })
      .catch(() => {
        setApps([]);
      });
  }, [activeDevice, selectedBundleId]);

  const activeScope: AfcScope | null =
    scopeKind === "media"
      ? { kind: "media" }
      : selectedBundleId
        ? { kind: "appDocuments", bundleId: selectedBundleId }
        : null;

  const loadDirectory = async (pathToLoad: string) => {
    if (!activeDevice || !activeScope) {
      setEntries([]);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const list = await api.browseAfc(activeDevice.id, activeScope, pathToLoad);
      setEntries(list);
      setCurrentPath(pathToLoad);
      setSelectedPaths(new Set());
    } catch (err) {
      setError(asUiError(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (!activeDevice || !activeScope) {
      setEntries([]);
      return;
    }
    const rootPath = activeScope.kind === "media" ? "/" : "/Documents";
    void loadDirectory(rootPath);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeDevice?.id, scopeKind, selectedBundleId]);

  const toggleSelection = (path: string) => {
    setSelectedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(path)) {
        next.delete(path);
      } else {
        next.add(path);
      }
      return next;
    });
  };

  const navigateUp = () => {
    const root = scopeKind === "media" ? "/" : "/Documents";
    if (currentPath === root) return;
    const parts = currentPath.split("/").filter(Boolean);
    parts.pop();
    const next = parts.length === 0 ? "/" : `/${parts.join("/")}`;
    void loadDirectory(next.startsWith(root) ? next : root);
  };

  const handleChooseDest = async () => {
    const chosen = await api.pickFolder(destDir || defaultDownloadDir);
    if (chosen) {
      setDestDir(chosen);
    }
  };

  const handleDownload = async () => {
    if (!activeDevice || !activeScope || selectedPaths.size === 0) return;
    setError(null);
    try {
      await api.enqueueUsbDownloads(
        activeDevice.id,
        activeDevice.name,
        activeScope,
        Array.from(selectedPaths),
        destDir || defaultDownloadDir
      );
      setSelectedPaths(new Set());
      onQueuedDownloads();
    } catch (err) {
      setError(asUiError(err));
    }
  };

  return (
    <div className="page">
      <div className="page-header">
        <div>
          <h1>Browse iPhone (USB / AFC)</h1>
          <p className="muted">
            Accesses only permitted AFC paths: /var/mobile/Media and app-shared Documents.
          </p>
        </div>
      </div>

      {usbDevices.length === 0 ? (
        <section className="card">
          <p className="muted">
            No trusted USB iPhone connected. Connect your iPhone via USB and complete Trust/Pair
            on the Devices tab, or use the Wi-Fi receiver.
          </p>
        </section>
      ) : (
        <>
          <section className="card toolbar">
            <div className="toolbar-row">
              <label className="field">
                <span>Device</span>
                <select
                  value={activeDevice?.id ?? ""}
                  onChange={(e) => onSelectDevice(e.target.value)}
                >
                  {usbDevices.map((d) => (
                    <option key={d.id} value={d.id}>
                      {d.name}
                    </option>
                  ))}
                </select>
              </label>

              <label className="field">
                <span>AFC Scope</span>
                <select
                  value={scopeKind}
                  onChange={(e) =>
                    setScopeKind(e.target.value as "media" | "appDocuments")
                  }
                >
                  <option value="media">/var/mobile/Media</option>
                  <option value="appDocuments">App-Shared Documents</option>
                </select>
              </label>

              {scopeKind === "appDocuments" && (
                <label className="field">
                  <span>App</span>
                  <select
                    value={selectedBundleId}
                    onChange={(e) => setSelectedBundleId(e.target.value)}
                  >
                    {apps.length === 0 ? (
                      <option value="">No file-sharing apps found</option>
                    ) : (
                      apps.map((app) => (
                        <option key={app.bundleId} value={app.bundleId}>
                          {app.name} ({app.bundleId})
                        </option>
                      ))
                    )}
                  </select>
                </label>
              )}
            </div>

            <div className="toolbar-row">
              <div className="path-bar">
                <button type="button" className="btn small" onClick={navigateUp}>
                  Up
                </button>
                <code className="mono">{currentPath}</code>
              </div>

              <div className="dest-picker">
                <span className="muted small">Save to:</span>
                <code className="mono">{destDir || defaultDownloadDir}</code>
                <button type="button" className="btn small" onClick={handleChooseDest}>
                  Folder...
                </button>
                <button
                  type="button"
                  className="btn primary"
                  disabled={selectedPaths.size === 0}
                  onClick={handleDownload}
                >
                  Download ({selectedPaths.size})
                </button>
              </div>
            </div>
          </section>

          {error && (
            <div className="error-box">
              <strong>{error.code}:</strong> {error.message}
              {error.helpUrl && (
                <div>
                  <a href={error.helpUrl} target="_blank" rel="noreferrer">
                    {error.helpUrl}
                  </a>
                </div>
              )}
            </div>
          )}

          <section className="card">
            {loading ? (
              <p className="muted">Loading folder...</p>
            ) : entries.length === 0 ? (
              <p className="muted">This directory is empty.</p>
            ) : (
              <table className="file-table">
                <thead>
                  <tr>
                    <th style={{ width: "36px" }}></th>
                    <th>Name</th>
                    <th>Size</th>
                    <th>Modified</th>
                  </tr>
                </thead>
                <tbody>
                  {entries.map((entry) => (
                    <tr key={entry.path}>
                      <td>
                        {!entry.isDir && (
                          <input
                            type="checkbox"
                            checked={selectedPaths.has(entry.path)}
                            onChange={() => toggleSelection(entry.path)}
                            aria-label={`Select ${entry.name}`}
                          />
                        )}
                      </td>
                      <td>
                        {entry.isDir ? (
                          <button
                            type="button"
                            className="link-btn"
                            onClick={() => void loadDirectory(entry.path)}
                          >
                            [Folder] {entry.name}
                          </button>
                        ) : (
                          <span>{entry.name}</span>
                        )}
                      </td>
                      <td className="mono">{entry.isDir ? "—" : formatBytes(entry.size)}</td>
                      <td className="muted small">{formatTimestamp(entry.modifiedMs)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
        </>
      )}
    </div>
  );
}
