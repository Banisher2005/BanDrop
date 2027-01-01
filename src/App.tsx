import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, asUiError } from "./api/tauri";
import { DockedTransferBar } from "./components/DockedTransferBar";
import { IncomingTransferBanner } from "./components/IncomingTransferBanner";
import { Sidebar, type NavTab } from "./components/Sidebar";
import { Toast, type ToastMessage } from "./components/Toast";
import { ActivityPage } from "./pages/ActivityPage";
import { HowItWorksPage } from "./pages/HowItWorksPage";
import { SettingsPage } from "./pages/SettingsPage";
import { TransferPage } from "./pages/TransferPage";
import type {
  AppSettings,
  SharedApp,
  ThemePreference,
  TransferRecord,
  UiError,
  UnifiedDevice,
  WifiServerStatus,
} from "./types/ipc";

const DEFAULT_WIFI_STATUS: WifiServerStatus = {
  running: false,
  port: 0,
  availableAddresses: [],
  hotspot: {
    supported: false,
    active: false,
    clientCount: 0,
    startedByApp: false,
  },
  firewallHint: "Start Wi-Fi Drop to generate a local link and QR code.",
};

function readCachedTheme(): ThemePreference {
  try {
    const raw = localStorage.getItem("bandrop-theme");
    if (raw === "light" || raw === "dark" || raw === "system") return raw;
  } catch {
    // Ignore storage errors
  }
  return "light";
}

function resolveTheme(pref: ThemePreference): "light" | "dark" {
  if (pref === "system") {
    return window.matchMedia("(prefers-color-scheme: dark)").matches
      ? "dark"
      : "light";
  }
  return pref;
}

const DEFAULT_SETTINGS: AppSettings = {
  downloadDir: "",
  wifiPort: 8765,
  wifiAutoStart: true,
  mdnsEnabled: true,
  theme: readCachedTheme(),
  autoConvertHeic: true,
};

function upsertTransfer(list: TransferRecord[], item: TransferRecord): TransferRecord[] {
  const idx = list.findIndex((t) => t.id === item.id);
  const next = idx >= 0 ? list.map((t, i) => (i === idx ? item : t)) : [item, ...list];
  return [...next].sort((a, b) => b.createdAtMs - a.createdAtMs);
}

export default function App() {
  const [activeTab, setActiveTab] = useState<NavTab>("transfer");
  const [devices, setDevices] = useState<UnifiedDevice[]>([]);
  const [selectedUsbId, setSelectedUsbId] = useState<string | null>(null);
  const [sharedApps, setSharedApps] = useState<SharedApp[]>([]);
  const [loadingApps, setLoadingApps] = useState(false);
  const [wifiStatus, setWifiStatus] = useState<WifiServerStatus>(DEFAULT_WIFI_STATUS);
  const [togglingWifi, setTogglingWifi] = useState(false);
  const [transfers, setTransfers] = useState<TransferRecord[]>([]);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [previewTheme, setPreviewTheme] = useState<ThemePreference>(DEFAULT_SETTINGS.theme);
  const [resolvedTheme, setResolvedTheme] = useState<"light" | "dark">(() =>
    resolveTheme(DEFAULT_SETTINGS.theme)
  );
  const [loadingDevices, setLoadingDevices] = useState(false);
  const [bannerError, setBannerError] = useState<UiError | null>(null);
  const [toast, setToast] = useState<ToastMessage | null>(null);

  const toastTimerRef = useRef<number | null>(null);

  const notify = useCallback((text: string) => {
    setToast({ id: Date.now(), text });
    if (toastTimerRef.current) {
      window.clearTimeout(toastTimerRef.current);
    }
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 3200);
  }, []);

  // Apply theme to document root & follow OS preference if "system"
  useEffect(() => {
    const apply = () => {
      const nextResolved = resolveTheme(previewTheme);
      setResolvedTheme(nextResolved);
      document.documentElement.setAttribute("data-theme", nextResolved);
      try {
        localStorage.setItem("bandrop-theme", previewTheme);
      } catch {
        // Ignore storage errors
      }
    };

    apply();

    if (previewTheme !== "system") return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const listener = () => apply();
    mq.addEventListener("change", listener);
    return () => mq.removeEventListener("change", listener);
  }, [previewTheme]);

  const refreshInitial = useCallback(async () => {
    setLoadingDevices(true);
    try {
      const [devs, wifi, xfers, cfg] = await Promise.all([
        api.listDevices(false),
        api.getWifiStatus(),
        api.listTransfers(),
        api.getSettings(),
      ]);
      const normalizedSettings: AppSettings = {
        ...cfg,
        theme: cfg.theme ?? "light",
        autoConvertHeic: cfg.autoConvertHeic ?? true,
      };
      setDevices(devs);
      setWifiStatus(wifi);
      setTransfers(xfers);
      setSettings(normalizedSettings);
      setPreviewTheme(normalizedSettings.theme);
    } catch (err) {
      setBannerError(asUiError(err));
    } finally {
      setLoadingDevices(false);
    }
  }, []);

  const handleRefreshDevices = useCallback(async () => {
    setLoadingDevices(true);
    setBannerError(null);
    try {
      const [devs, wifi] = await Promise.all([
        api.listDevices(true),
        api.getWifiStatus(),
      ]);
      setDevices(devs);
      setWifiStatus(wifi);
    } catch (err) {
      setBannerError(asUiError(err));
    } finally {
      setLoadingDevices(false);
    }
  }, []);

  useEffect(() => {
    void refreshInitial();
    let unlistenTransfer: (() => void) | undefined;
    let unlistenWifi: (() => void) | undefined;
    let cancelled = false;

    void api
      .onTransferUpdated((record) => {
        setTransfers((prev) => upsertTransfer(prev, record));
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlistenTransfer = fn;
      });

    void api
      .onWifiStatusUpdated((status) => {
        setWifiStatus((prev) =>
          JSON.stringify(prev) === JSON.stringify(status) ? prev : status
        );
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlistenWifi = fn;
      });

    const interval = window.setInterval(() => {
      void api
        .listDevices(false)
        .then((next) => {
          setDevices((prev) =>
            JSON.stringify(prev) === JSON.stringify(next) ? prev : next
          );
        })
        .catch(() => {});
      void api
        .getWifiStatus()
        .then((next) => {
          setWifiStatus((prev) =>
            JSON.stringify(prev) === JSON.stringify(next) ? prev : next
          );
        })
        .catch(() => {});
    }, 3000);

    return () => {
      cancelled = true;
      window.clearInterval(interval);
      if (unlistenTransfer) unlistenTransfer();
      if (unlistenWifi) unlistenWifi();
    };
  }, [refreshInitial]);

  const trustedUsbDevices = useMemo(
    () =>
      devices.filter(
        (d) => d.connectionType === "usb" && d.trustState === "trusted"
      ),
    [devices]
  );

  const activeTrustedUsb = useMemo(
    () =>
      trustedUsbDevices.find((d) => d.id === selectedUsbId) ??
      trustedUsbDevices[0] ??
      null,
    [trustedUsbDevices, selectedUsbId]
  );

  useEffect(() => {
    if (activeTrustedUsb && activeTrustedUsb.id !== selectedUsbId) {
      setSelectedUsbId(activeTrustedUsb.id);
    } else if (!activeTrustedUsb && selectedUsbId !== null) {
      setSelectedUsbId(null);
    }
  }, [activeTrustedUsb, selectedUsbId]);

  const loadSharedApps = useCallback(async (deviceId: string) => {
    setLoadingApps(true);
    try {
      const list = await api.listUsbApps(deviceId);
      setSharedApps(list);
    } catch {
      setSharedApps([]);
    } finally {
      setLoadingApps(false);
    }
  }, []);

  useEffect(() => {
    if (!activeTrustedUsb) {
      setSharedApps([]);
      return;
    }
    void loadSharedApps(activeTrustedUsb.id);
  }, [activeTrustedUsb?.id, loadSharedApps]);

  const pendingTransfers = useMemo(
    () => transfers.filter((t) => t.status === "pendingApproval"),
    [transfers]
  );

  const liveQueueCount = useMemo(
    () =>
      transfers.filter(
        (t) => t.status === "queued" || t.status === "active" || t.status === "paused"
      ).length,
    [transfers]
  );

  const completedSendCount = useMemo(
    () =>
      transfers.filter(
        (t) => t.direction === "send" && t.status === "completed"
      ).length,
    [transfers]
  );

  const showDockedBar =
    activeTab !== "activity" &&
    transfers.some((t) => t.status === "active" || t.status === "queued");

  const handleToggleWifi = async () => {
    setBannerError(null);
    setTogglingWifi(true);
    try {
      const next = wifiStatus.running
        ? await api.stopWifiServer()
        : await api.startWifiServer(settings.wifiPort);
      setWifiStatus(next);
    } catch (err) {
      setBannerError(asUiError(err));
    } finally {
      setTogglingWifi(false);
    }
  };

  const handlePairUsb = async (deviceId: string) => {
    setBannerError(null);
    try {
      await api.pairUsbDevice(deviceId);
      const devs = await api.listDevices(true);
      setDevices(devs);
      notify("iPhone paired over USB");
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handleRespondWifi = async (transferId: string, accept: boolean) => {
    setBannerError(null);
    try {
      const updated = await api.respondWifiTransfer(transferId, accept);
      setTransfers((prev) => upsertTransfer(prev, updated));
      notify(accept ? `Saving "${updated.fileName}" to PC` : "Transfer declined");
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handlePause = async (id: string) => {
    try {
      const updated = await api.pauseTransfer(id);
      setTransfers((prev) => upsertTransfer(prev, updated));
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handleResume = async (id: string) => {
    try {
      const updated = await api.resumeTransfer(id);
      setTransfers((prev) => upsertTransfer(prev, updated));
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handleCancel = async (id: string) => {
    try {
      const updated = await api.cancelTransfer(id);
      setTransfers((prev) => upsertTransfer(prev, updated));
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handleClearHistory = async () => {
    try {
      await api.clearTransferHistory();
      const xfers = await api.listTransfers();
      setTransfers(xfers);
      notify("Cleared completed transfers");
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handleSaveSettings = async (next: AppSettings) => {
    setBannerError(null);
    try {
      const saved = await api.updateSettings(next);
      const normalized: AppSettings = {
        ...saved,
        theme: saved.theme ?? next.theme,
        autoConvertHeic: saved.autoConvertHeic ?? next.autoConvertHeic,
      };
      setSettings(normalized);
      setPreviewTheme(normalized.theme);
      const wifi = await api.getWifiStatus().catch(() => null);
      if (wifi) setWifiStatus(wifi);
    } catch (err) {
      setBannerError(asUiError(err));
      throw err;
    }
  };

  const handleToggleAutoConvertHeic = async () => {
    const nextValue = !settings.autoConvertHeic;
    const optimistic: AppSettings = { ...settings, autoConvertHeic: nextValue };
    setSettings(optimistic);
    setBannerError(null);
    try {
      const saved = await api.updateSettings(optimistic);
      setSettings({
        ...saved,
        theme: saved.theme ?? optimistic.theme,
        autoConvertHeic: saved.autoConvertHeic ?? nextValue,
      });
      notify(
        nextValue
          ? "HEIC photos will save as JPG"
          : "Saving original HEIC photos"
      );
    } catch (err) {
      setSettings(settings);
      setBannerError(asUiError(err));
    }
  };

  const handleToggleSidebarTheme = () => {
    const nextTheme: ThemePreference = resolvedTheme === "light" ? "dark" : "light";
    setPreviewTheme(nextTheme);
    const updated: AppSettings = { ...settings, theme: nextTheme };
    setSettings(updated);
    void api.updateSettings(updated).catch(() => {});
  };

  const handleChangeDownloadDir = async () => {
    try {
      const chosen = await api.pickFolder(settings.downloadDir || undefined);
      if (!chosen || chosen === settings.downloadDir) return;
      const saved = await api.updateSettings({ ...settings, downloadDir: chosen });
      setSettings({
        ...saved,
        theme: saved.theme ?? settings.theme,
        autoConvertHeic: saved.autoConvertHeic ?? settings.autoConvertHeic,
      });
      notify("Download folder updated");
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handleRevealPath = async (path: string) => {
    if (!path) return;
    try {
      await api.revealInExplorer(path);
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  return (
    <div className="app-shell">
      <Sidebar
        activeTab={activeTab}
        onSelect={setActiveTab}
        activityBadgeCount={liveQueueCount + pendingTransfers.length}
        usbConnected={Boolean(activeTrustedUsb)}
        wifiRunning={wifiStatus.running}
        wifiNetworkKind={wifiStatus.networkKind}
        resolvedTheme={resolvedTheme}
        onToggleTheme={handleToggleSidebarTheme}
      />

      <div className="main-column">
        <main className={`content ${showDockedBar ? "has-dock" : ""}`}>
          <div className="content-inner">
            <IncomingTransferBanner
              pending={pendingTransfers}
              onRespond={(id, accept) => void handleRespondWifi(id, accept)}
            />

            {bannerError && (
              <div className="global-error" role="alert">
                <div>
                  <strong>{bannerError.code}:</strong> {bannerError.message}
                  {bannerError.helpUrl && (
                    <div className="global-error-link">
                      <a href={bannerError.helpUrl} target="_blank" rel="noreferrer">
                        {bannerError.helpUrl}
                      </a>
                    </div>
                  )}
                </div>
                <button
                  type="button"
                  className="btn tiny"
                  onClick={() => setBannerError(null)}
                >
                  Dismiss
                </button>
              </div>
            )}

            {activeTab === "transfer" && (
              <TransferPage
                devices={devices}
                selectedUsbId={selectedUsbId}
                onSelectUsbId={setSelectedUsbId}
                sharedApps={sharedApps}
                loadingApps={loadingApps}
                onRefreshApps={() => {
                  if (activeTrustedUsb) void loadSharedApps(activeTrustedUsb.id);
                }}
                wifiStatus={wifiStatus}
                togglingWifi={togglingWifi}
                loadingDevices={loadingDevices}
                downloadDir={settings.downloadDir}
                autoConvertHeic={settings.autoConvertHeic}
                completedSendCount={completedSendCount}
                onRefreshDevices={() => void handleRefreshDevices()}
                onPairUsb={handlePairUsb}
                onToggleWifi={() => void handleToggleWifi()}
                onWifiStatusChange={(next) => setWifiStatus(next)}
                onToggleAutoConvertHeic={() => void handleToggleAutoConvertHeic()}
                onChangeDownloadDir={() => void handleChangeDownloadDir()}
                onOpenDownloadDir={() => void handleRevealPath(settings.downloadDir)}
                onOpenHowItWorks={() => setActiveTab("how-it-works")}
                onNotify={notify}
              />
            )}

            {activeTab === "activity" && (
              <ActivityPage
                transfers={transfers}
                onPause={(id) => void handlePause(id)}
                onResume={(id) => void handleResume(id)}
                onCancel={(id) => void handleCancel(id)}
                onClearHistory={() => void handleClearHistory()}
                onRevealFile={(path) => void handleRevealPath(path)}
                onGoToTransfer={() => setActiveTab("transfer")}
              />
            )}

            {activeTab === "how-it-works" && (
              <HowItWorksPage
                usbConnected={Boolean(activeTrustedUsb)}
                usbDeviceName={activeTrustedUsb?.name ?? null}
                sharedAppNames={sharedApps.map((a) => a.name)}
                wifiRunning={wifiStatus.running}
                onGoToTransfer={() => setActiveTab("transfer")}
              />
            )}

            {activeTab === "settings" && (
              <SettingsPage
                settings={settings}
                previewTheme={previewTheme}
                onSave={handleSaveSettings}
                onChangeThemeImmediate={(theme) => setPreviewTheme(theme)}
                onOpenFolder={(path) => void handleRevealPath(path)}
              />
            )}
          </div>
        </main>

        {showDockedBar && (
          <DockedTransferBar
            transfers={transfers}
            onViewActivity={() => setActiveTab("activity")}
          />
        )}

        <Toast
          toast={toast}
          hasDockedBar={showDockedBar}
          onDismiss={() => setToast(null)}
        />
      </div>
    </div>
  );
}
