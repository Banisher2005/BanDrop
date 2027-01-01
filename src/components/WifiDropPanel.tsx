import { useState } from "react";
import { api } from "../api/tauri";
import type { UnifiedDevice, WifiServerStatus } from "../types/ipc";
import { CheckIcon, ChevronDownIcon, CopyIcon, ShieldCheckIcon, WifiIcon } from "./Icons";

interface WifiDropPanelProps {
  wifiStatus: WifiServerStatus;
  wifiDevices: UnifiedDevice[];
  toggling: boolean;
  onToggleWifi: () => void;
  onCopied?: (label: string) => void;
}

export function WifiDropPanel({
  wifiStatus,
  wifiDevices,
  toggling,
  onToggleWifi,
  onCopied,
}: WifiDropPanelProps) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [fixingFirewall, setFixingFirewall] = useState(false);

  const handleAllowFirewall = async () => {
    setFixingFirewall(true);
    try {
      await api.configureWifiFirewall();
      onCopied?.("Windows Firewall updated for BanDrop — try scanning again");
    } catch {
      onCopied?.("Firewall update cancelled or denied");
    } finally {
      setFixingFirewall(false);
    }
  };

  const handleCopy = async (key: string, value?: string | null) => {
    if (!value) return;
    try {
      await navigator.clipboard.writeText(value);
      setCopiedKey(key);
      onCopied?.(key === "url" ? "Link copied to clipboard" : "Session token copied");
      window.setTimeout(() => setCopiedKey(null), 1800);
    } catch {
      // Clipboard write may fail if unfocused
    }
  };

  const qrDataUri = wifiStatus.qrSvg
    ? `data:image/svg+xml;charset=utf-8,${encodeURIComponent(wifiStatus.qrSvg)}`
    : null;

  return (
    <section className="panel wifi-panel">
      <div className="panel-header">
        <div className="panel-title-group">
          <span className="panel-icon">
            <WifiIcon size={18} />
          </span>
          <div>
            <div className="panel-title-row">
              <h2>Wi-Fi Drop</h2>
              <span className={`status-pill ${wifiStatus.running ? "success" : "neutral"}`}>
                {wifiStatus.running ? "Listening" : "Stopped"}
              </span>
            </div>
            <p className="panel-subtitle">
              Send files from iPhone Safari with no cable or app install.
            </p>
          </div>
        </div>

        <button
          type="button"
          className={`btn small ${wifiStatus.running ? "" : "primary"}`}
          onClick={onToggleWifi}
          disabled={toggling}
        >
          {toggling
            ? wifiStatus.running
              ? "Stopping…"
              : "Starting…"
            : wifiStatus.running
              ? "Stop"
              : "Start"}
        </button>
      </div>

      {wifiStatus.running && wifiStatus.url ? (
        <div className="wifi-active-body">
          <div className="wifi-main-row">
            {qrDataUri && (
              <div className="qr-frame">
                <img
                  src={qrDataUri}
                  alt="QR code to open BanDrop Wi-Fi upload page on iPhone"
                />
              </div>
            )}

            <div className="wifi-link-col">
              <p className="wifi-instruction">
                {wifiStatus.wifiSsid ? (
                  <>
                    Connect your iPhone to <strong>{wifiStatus.wifiSsid}</strong>, then scan this
                    QR code with iPhone Camera.
                  </>
                ) : (
                  <>
                    Point your iPhone Camera at this code, or open the link below in Safari on the
                    same Wi-Fi network.
                  </>
                )}
              </p>

              <div className="copy-field">
                <code className="copy-field-value mono" title={wifiStatus.url}>
                  {wifiStatus.lanIp && wifiStatus.port
                    ? `${wifiStatus.lanIp}:${wifiStatus.port}`
                    : wifiStatus.url}
                </code>
                <button
                  type="button"
                  className="btn small"
                  onClick={() => void handleCopy("url", wifiStatus.url)}
                >
                  {copiedKey === "url" ? (
                    <>
                      <CheckIcon size={14} />
                      <span>Copied</span>
                    </>
                  ) : (
                    <>
                      <CopyIcon size={14} />
                      <span>Copy link</span>
                    </>
                  )}
                </button>
              </div>

              {wifiDevices.length > 0 && (
                <div className="wifi-senders-strip">
                  <span className="status-dot online" />
                  <span>
                    Connected over Wi-Fi:{" "}
                    <strong>{wifiDevices.map((d) => d.name).join(", ")}</strong>
                  </span>
                </div>
              )}

              <div className="inline-actions">
                <button
                  type="button"
                  className="btn tiny"
                  onClick={() => void handleAllowFirewall()}
                  disabled={fixingFirewall}
                  title="Adds Windows Firewall allow rules for BanDrop on Private, Public, and Domain Wi-Fi"
                >
                  <ShieldCheckIcon size={14} />
                  <span>
                    {fixingFirewall ? "Updating firewall…" : "Can't connect? Allow in Firewall"}
                  </span>
                </button>
              </div>
            </div>
          </div>

          <details className="disclosure">
            <summary className="disclosure-summary">
              <span>Connection details</span>
              <ChevronDownIcon size={15} className="disclosure-chevron" />
            </summary>
            <div className="disclosure-body">
              {wifiStatus.sessionToken && (
                <div className="detail-row">
                  <span className="detail-label">Session token</span>
                  <code className="mono detail-value">{wifiStatus.sessionToken}</code>
                  <button
                    type="button"
                    className="btn tiny"
                    onClick={() => void handleCopy("token", wifiStatus.sessionToken)}
                  >
                    {copiedKey === "token" ? "Copied" : "Copy"}
                  </button>
                </div>
              )}
              <div className="detail-row">
                <span className="detail-label">Local discovery</span>
                <span className="detail-value mono">
                  {wifiStatus.mdnsService ?? "Direct LAN link active"}
                </span>
              </div>
              {wifiStatus.port > 0 && (
                <div className="detail-row">
                  <span className="detail-label">Port</span>
                  <span className="detail-value mono tabular-num">{wifiStatus.port}</span>
                </div>
              )}
              {wifiStatus.firewallHint && (
                <p className="detail-hint">{wifiStatus.firewallHint}</p>
              )}
            </div>
          </details>
        </div>
      ) : (
        <div className="panel-empty">
          <p>
            Start the local Wi-Fi receiver to get a scannable QR code and send photos or
            documents from your iPhone wirelessly.
          </p>
          <button
            type="button"
            className="btn primary"
            onClick={onToggleWifi}
            disabled={toggling}
          >
            {toggling ? "Starting…" : "Start Wi-Fi Drop"}
          </button>
        </div>
      )}
    </section>
  );
}
