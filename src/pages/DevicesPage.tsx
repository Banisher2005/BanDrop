import { useState } from "react";
import type { UnifiedDevice, WifiServerStatus } from "../types/ipc";

interface DevicesPageProps {
  devices: UnifiedDevice[];
  wifiStatus: WifiServerStatus;
  loading: boolean;
  onRefresh: () => void;
  onPairUsb: (deviceId: string) => void;
  onBrowseDevice: (deviceId: string) => void;
  onToggleWifi: () => void;
}

const TRUST_LABELS: Record<UnifiedDevice["trustState"], string> = {
  trusted: "Trusted",
  trustRequired: "Trust Required",
  locked: "Device Locked",
  usbDriverRequired: "USB Driver Required",
  wifiReady: "Wi-Fi Ready",
};

export function DevicesPage({
  devices,
  wifiStatus,
  loading,
  onRefresh,
  onPairUsb,
  onBrowseDevice,
  onToggleWifi,
}: DevicesPageProps) {
  const [copiedField, setCopiedField] = useState<string | null>(null);

  const copyValue = async (label: string, value?: string | null) => {
    if (!value) return;
    await navigator.clipboard.writeText(value);
    setCopiedField(label);
    setTimeout(() => setCopiedField(null), 1600);
  };

  const qrDataUri = wifiStatus.qrSvg
    ? `data:image/svg+xml;charset=utf-8,${encodeURIComponent(wifiStatus.qrSvg)}`
    : null;

  return (
    <div className="page">
      <div className="page-header">
        <div>
          <h1>Devices</h1>
          <p className="muted">
            Wi-Fi transfers work in Safari with zero drivers. USB uses AFC without iTunes.
          </p>
        </div>
        <button type="button" className="btn" onClick={onRefresh} disabled={loading}>
          {loading ? "Refreshing..." : "Refresh"}
        </button>
      </div>

      <section className="card wifi-card">
        <div className="card-header">
          <div>
            <h2>Wi-Fi Receiver (Default Path)</h2>
            <p className="muted small">{wifiStatus.firewallHint}</p>
          </div>
          <button
            type="button"
            className={`btn ${wifiStatus.running ? "danger" : "primary"}`}
            onClick={onToggleWifi}
          >
            {wifiStatus.running ? "Stop Wi-Fi Server" : "Start Wi-Fi Server"}
          </button>
        </div>

        {wifiStatus.running && wifiStatus.url ? (
          <div className="wifi-grid">
            {qrDataUri && (
              <div className="qr-box">
                <img src={qrDataUri} alt="Scan QR code on iPhone to open PhoneBridge upload page" />
                <span className="muted small">Scan with iPhone Camera</span>
              </div>
            )}
            <div className="wifi-details">
              <div className="kv-row">
                <span className="kv-label">Upload URL</span>
                <code className="mono">{wifiStatus.url}</code>
                <button
                  type="button"
                  className="btn small"
                  onClick={() => copyValue("url", wifiStatus.url)}
                >
                  {copiedField === "url" ? "Copied" : "Copy URL"}
                </button>
              </div>
              <div className="kv-row">
                <span className="kv-label">Session Token</span>
                <code className="mono">{wifiStatus.sessionToken}</code>
                <button
                  type="button"
                  className="btn small"
                  onClick={() => copyValue("token", wifiStatus.sessionToken)}
                >
                  {copiedField === "token" ? "Copied" : "Copy Token"}
                </button>
              </div>
              <div className="kv-row">
                <span className="kv-label">mDNS Service</span>
                <span className="mono">
                  {wifiStatus.mdnsService ?? "Disabled (direct LAN URL active)"}
                </span>
              </div>
            </div>
          </div>
        ) : (
          <p className="muted">Wi-Fi receiver is currently stopped.</p>
        )}
      </section>

      <section className="card">
        <div className="card-header">
          <h2>Connected Devices (USB & Wi-Fi)</h2>
          <span className="muted small">{devices.length} detected</span>
        </div>

        {devices.length === 0 ? (
          <p className="muted">
            No iPhones detected yet. Connect over USB or open the Wi-Fi URL in iPhone Safari.
          </p>
        ) : (
          <div className="device-list">
            {devices.map((dev) => (
              <div key={dev.id} className="device-row">
                <div className="device-info">
                  <div className="device-title">
                    <span className={`conn-tag ${dev.connectionType}`}>
                      {dev.connectionType.toUpperCase()}
                    </span>
                    <strong>{dev.name}</strong>
                    <span className={`trust-tag ${dev.trustState}`}>
                      {TRUST_LABELS[dev.trustState]}
                    </span>
                  </div>
                  {dev.detail && <div className="muted small">{dev.detail}</div>}
                  {dev.helpUrl && (
                    <div className="driver-help">
                      <span>USB driver missing on Windows. </span>
                      <a href={dev.helpUrl} target="_blank" rel="noreferrer">
                        Open WinUSB / Zadig setup guide ({dev.helpUrl})
                      </a>
                    </div>
                  )}
                </div>

                <div className="row-actions">
                  {dev.connectionType === "usb" && dev.trustState === "trustRequired" && (
                    <button
                      type="button"
                      className="btn primary"
                      onClick={() => onPairUsb(dev.id)}
                    >
                      Trust / Pair
                    </button>
                  )}
                  {dev.connectionType === "usb" && dev.trustState === "trusted" && (
                    <button
                      type="button"
                      className="btn primary"
                      onClick={() => onBrowseDevice(dev.id)}
                    >
                      Browse iPhone
                    </button>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
