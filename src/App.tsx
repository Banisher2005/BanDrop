import { useCallback, useEffect, useMemo, useState } from "react";
import { api, asUiError } from "./api/tauri";
import { Sidebar, type NavTab } from "./components/Sidebar";
import { TransferRequestModal } from "./components/TransferRequestModal";
import { BrowsePage } from "./pages/BrowsePage";
import { DevicesPage } from "./pages/DevicesPage";
import { SettingsPage } from "./pages/SettingsPage";
import { TransfersPage } from "./pages/TransfersPage";
import type {
  AppSettings,
  TransferRecord,
  UiError,
  UnifiedDevice,
  WifiServerStatus,
} from "./types/ipc";

const DEFAULT_WIFI_STATUS: WifiServerStatus = {
  running: false,
  port: 0,
  firewallHint: "Start the Wi-Fi receiver to generate a local URL and QR code.",
};

const DEFAULT_SETTINGS: AppSettings = {
  downloadDir: "",
  wifiPort: 8765,
  wifiAutoStart: true,
  mdnsEnabled: true,
};

function upsertTransfer(list: TransferRecord[], item: TransferRecord): TransferRecord[] {
  const idx = list.findIndex((t) => t.id === item.id);
  const next = idx >= 0 ? list.map((t, i) => (i === idx ? item : t)) : [item, ...list];
  return [...next].sort((a, b) => b.createdAtMs - a.createdAtMs);
}

export default function App() {
  const [activeTab, setActiveTab] = useState<NavTab>("devices");
  const [devices, setDevices] = useState<UnifiedDevice[]>([]);
  const [selectedDeviceId, setSelectedDeviceId] = useState<string | null>(null);
  const [wifiStatus, setWifiStatus] = useState<WifiServerStatus>(DEFAULT_WIFI_STATUS);
  const [transfers, setTransfers] = useState<TransferRecord[]>([]);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [loadingDevices, setLoadingDevices] = useState(false);
  const [bannerError, setBannerError] = useState<UiError | null>(null);

  const refreshAll = useCallback(async () => {
    setLoadingDevices(true);
    try {
      const [devs, wifi, xfers, cfg] = await Promise.all([
        api.listDevices(),
        api.getWifiStatus(),
        api.listTransfers(),
        api.getSettings(),
      ]);
      setDevices(devs);
      setWifiStatus(wifi);
      setTransfers(xfers);
      setSettings(cfg);
    } catch (err) {
      setBannerError(asUiError(err));
    } finally {
      setLoadingDevices(false);
    }
  }, []);

  useEffect(() => {
    void refreshAll();
    let unlisten: (() => void) | undefined;

    void api.onTransferUpdated((record) => {
      setTransfers((prev) => upsertTransfer(prev, record));
    }).then((fn) => {
      unlisten = fn;
    });

    const interval = setInterval(() => {
      void api.listDevices().then(setDevices).catch(() => {});
      void api.getWifiStatus().then(setWifiStatus).catch(() => {});
    }, 3000);

    return () => {
      clearInterval(interval);
      if (unlisten) unlisten();
    };
  }, [refreshAll]);

  const pendingTransfers = useMemo(
    () => transfers.filter((t) => t.status === "pendingApproval"),
    [transfers]
  );

  const activeTransferCount = useMemo(
    () =>
      transfers.filter(
        (t) => t.status === "queued" || t.status === "active" || t.status === "paused"
      ).length,
    [transfers]
  );

  const handleToggleWifi = async () => {
    setBannerError(null);
    try {
      const next = wifiStatus.running
        ? await api.stopWifiServer()
        : await api.startWifiServer(settings.wifiPort);
      setWifiStatus(next);
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handlePairUsb = async (deviceId: string) => {
    setBannerError(null);
    try {
      await api.pairUsbDevice(deviceId);
      const devs = await api.listDevices();
      setDevices(devs);
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handleBrowseDevice = (deviceId: string) => {
    setSelectedDeviceId(deviceId);
    setActiveTab("browse");
  };

  const handleRespondWifi = async (transferId: string, accept: boolean) => {
    setBannerError(null);
    try {
      const updated = await api.respondWifiTransfer(transferId, accept);
      setTransfers((prev) => upsertTransfer(prev, updated));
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
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  const handleSaveSettings = async (next: AppSettings) => {
    setBannerError(null);
    try {
      const saved = await api.updateSettings(next);
      setSettings(saved);
    } catch (err) {
      setBannerError(asUiError(err));
    }
  };

  return (
    <div className="layout">
      <Sidebar
        activeTab={activeTab}
        onSelect={setActiveTab}
        activeTransferCount={activeTransferCount}
        pendingCount={pendingTransfers.length}
        wifiRunning={wifiStatus.running}
      />

      <main className="content">
        <TransferRequestModal
          pending={pendingTransfers}
          onRespond={(id, accept) => void handleRespondWifi(id, accept)}
        />

        {bannerError && (
          <div className="error-box banner">
            <div>
              <strong>{bannerError.code}:</strong> {bannerError.message}
              {bannerError.helpUrl && (
                <div>
                  <a href={bannerError.helpUrl} target="_blank" rel="noreferrer">
                    {bannerError.helpUrl}
                  </a>
                </div>
              )}
            </div>
            <button
              type="button"
              className="btn small"
              onClick={() => setBannerError(null)}
            >
              Dismiss
            </button>
          </div>
        )}

        {activeTab === "devices" && (
          <DevicesPage
            devices={devices}
            wifiStatus={wifiStatus}
            loading={loadingDevices}
            onRefresh={() => void refreshAll()}
            onPairUsb={(id) => void handlePairUsb(id)}
            onBrowseDevice={handleBrowseDevice}
            onToggleWifi={() => void handleToggleWifi()}
          />
        )}

        {activeTab === "browse" && (
          <BrowsePage
            devices={devices}
            selectedDeviceId={selectedDeviceId}
            defaultDownloadDir={settings.downloadDir}
            onSelectDevice={setSelectedDeviceId}
            onQueuedDownloads={() => setActiveTab("transfers")}
          />
        )}

        {activeTab === "transfers" && (
          <TransfersPage
            transfers={transfers}
            onRespondWifi={(id, accept) => void handleRespondWifi(id, accept)}
            onPause={(id) => void handlePause(id)}
            onResume={(id) => void handleResume(id)}
            onCancel={(id) => void handleCancel(id)}
            onClearHistory={() => void handleClearHistory()}
          />
        )}

        {activeTab === "settings" && (
          <SettingsPage settings={settings} onSave={handleSaveSettings} />
        )}
      </main>
    </div>
  );
}
