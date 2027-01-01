import { useState } from "react";
import { api, asUiError } from "../api/tauri";
import type { UnifiedDevice, WifiNetworkKind, WifiServerStatus } from "../types/ipc";
import {
  CheckIcon,
  ChevronDownIcon,
  CopyIcon,
  ExternalLinkIcon,
  HotspotIcon,
  ShieldCheckIcon,
  WifiIcon,
} from "./Icons";

interface WifiDropPanelProps {
  wifiStatus: WifiServerStatus;
  wifiDevices: UnifiedDevice[];
  toggling: boolean;
  onToggleWifi: () => void;
  onWifiStatusChange?: (next: WifiServerStatus) => void;
  onCopied?: (label: string) => void;
}

function networkModeBadge(kind?: WifiNetworkKind | null): string | null {
  switch (kind) {
    case "pcHotspot":
      return "Direct PC Hotspot";
    case "phoneHotspot":
      return "iPhone Hotspot";
    case "ethernet":
      return "Ethernet";
    default:
      return null;
  }
}

export function WifiDropPanel({
  wifiStatus,
  wifiDevices,
  toggling,
  onToggleWifi,
  onWifiStatusChange,
  onCopied,
}: WifiDropPanelProps) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [fixingFirewall, setFixingFirewall] = useState(false);
  const [togglingHotspot, setTogglingHotspot] = useState(false);
  const [switchingIp, setSwitchingIp] = useState<string | null>(null);
  const [hotspotError, setHotspotError] = useState<string | null>(null);

  const hotspot = wifiStatus.hotspot ?? {
    supported: false,
    active: false,
    clientCount: 0,
    startedByApp: false,
  };
  const availableAddresses = wifiStatus.availableAddresses ?? [];
  const modeBadge = networkModeBadge(wifiStatus.networkKind);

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

  const handleStartHotspot = async () => {
    setHotspotError(null);
    setTogglingHotspot(true);
    try {
      const next = await api.startPcHotspot();
      onWifiStatusChange?.(next);
      onCopied?.("Direct PC Hotspot started — join it on your iPhone, then scan the BanDrop QR");
    } catch (err) {
      setHotspotError(asUiError(err).message);
    } finally {
      setTogglingHotspot(false);
    }
  };

  const handleStopHotspot = async () => {
    setHotspotError(null);
    setTogglingHotspot(true);
    try {
      const next = await api.stopPcHotspot();
      onWifiStatusChange?.(next);
      onCopied?.("Direct PC Hotspot turned off");
    } catch (err) {
      setHotspotError(asUiError(err).message);
    } finally {
      setTogglingHotspot(false);
    }
  };

  const handleOpenHotspotSettings = async () => {
    try {
      await api.openHotspotSettings();
    } catch (err) {
      setHotspotError(asUiError(err).message);
    }
  };

  const handleSelectAddress = async (ip: string) => {
    if (ip === wifiStatus.lanIp) return;
    setSwitchingIp(ip);
    try {
      const next = await api.selectWifiAddress(ip);
      onWifiStatusChange?.(next);
      onCopied?.(`Switched QR code to ${ip}`);
    } catch (err) {
      onCopied?.(asUiError(err).message);
    } finally {
      setSwitchingIp(null);
    }
  };

  const handleCopy = async (key: string, value?: string | null) => {
    if (!value) return;
    try {
      await navigator.clipboard.writeText(value);
      setCopiedKey(key);
      const msg =
        key === "url"
          ? "Link copied to clipboard"
          : key === "hotspotPass"
            ? "Hotspot password copied"
            : "Session token copied";
      onCopied?.(msg);
      window.setTimeout(() => setCopiedKey(null), 1800);
    } catch {
      // Clipboard write may fail if unfocused
    }
  };

  const qrDataUri = wifiStatus.qrSvg
    ? `data:image/svg+xml;charset=utf-8,${encodeURIComponent(wifiStatus.qrSvg)}`
    : null;

  const hotspotQrDataUri = hotspot.wifiQrSvg
    ? `data:image/svg+xml;charset=utf-8,${encodeURIComponent(hotspot.wifiQrSvg)}`
    : null;

  const isPcHotspotMode = hotspot.active && wifiStatus.networkKind === "pcHotspot";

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
              {wifiStatus.running && modeBadge && (
                <span className="status-pill accent">{modeBadge}</span>
              )}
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

      {hotspotError && (
        <div className="inline-error compact" role="alert">
          <span>{hotspotError}</span>
          <div className="inline-actions">
            <button
              type="button"
              className="btn tiny"
              onClick={() => void handleOpenHotspotSettings()}
            >
              <span>Windows Settings</span>
              <ExternalLinkIcon size={12} />
            </button>
            <button
              type="button"
              className="btn tiny"
              onClick={() => setHotspotError(null)}
            >
              Dismiss
            </button>
          </div>
        </div>
      )}

      {wifiStatus.running && wifiStatus.url ? (
        <div className="wifi-active-body">
          {hotspot.active && (
            <div className="hotspot-card" aria-label="Direct PC Hotspot connection">
              <div className="hotspot-card-head">
                <div className="hotspot-card-title">
                  <span className="hotspot-step-badge">Step 1</span>
                  <strong>Join this PC&rsquo;s direct Wi-Fi on iPhone</strong>
                  <span
                    className={`status-pill ${hotspot.clientCount > 0 ? "success" : "neutral"}`}
                  >
                    {hotspot.clientCount > 0
                      ? `${hotspot.clientCount} ${hotspot.clientCount === 1 ? "device" : "devices"} joined`
                      : "Waiting for iPhone"}
                  </span>
                </div>
                <button
                  type="button"
                  className="btn tiny"
                  onClick={() => void handleStopHotspot()}
                  disabled={togglingHotspot}
                >
                  {togglingHotspot ? "Turning off…" : "Turn off Hotspot"}
                </button>
              </div>

              <div className="hotspot-card-body">
                {hotspotQrDataUri && (
                  <div className="qr-frame qr-frame-compact">
                    <img
                      src={hotspotQrDataUri}
                      alt="QR code to join PC Direct Hotspot Wi-Fi on iPhone"
                    />
                  </div>
                )}

                <div className="hotspot-creds">
                  <p className="hotspot-hint">
                    Point your iPhone Camera at this Wi-Fi code and tap{" "}
                    <strong>Join Network</strong> (bypasses your router completely).
                  </p>
                  {hotspot.ssid && (
                    <div className="hotspot-cred-row">
                      <span className="hotspot-cred-label">Wi-Fi name</span>
                      <code className="mono hotspot-cred-val">{hotspot.ssid}</code>
                    </div>
                  )}
                  {hotspot.passphrase && (
                    <div className="hotspot-cred-row">
                      <span className="hotspot-cred-label">Password</span>
                      <code className="mono hotspot-cred-val">{hotspot.passphrase}</code>
                      <button
                        type="button"
                        className="btn tiny"
                        onClick={() => void handleCopy("hotspotPass", hotspot.passphrase)}
                      >
                        {copiedKey === "hotspotPass" ? "Copied" : "Copy"}
                      </button>
                    </div>
                  )}
                </div>
              </div>
            </div>
          )}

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
              {isPcHotspotMode && (
                <div className="hotspot-step-heading">
                  <span className="hotspot-step-badge">Step 2</span>
                  <strong>Open BanDrop in iPhone Safari</strong>
                </div>
              )}

              <p className="wifi-instruction">
                {isPcHotspotMode ? (
                  <>
                    Once your iPhone joins <strong>{hotspot.ssid ?? "this PC's hotspot"}</strong>,
                    scan this QR code with iPhone Camera to send files directly.
                  </>
                ) : wifiStatus.networkKind === "phoneHotspot" ? (
                  <>
                    Connected to your <strong>iPhone Personal Hotspot</strong> — scan this QR code
                    with iPhone Camera to open BanDrop directly.
                  </>
                ) : wifiStatus.wifiSsid ? (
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

              {availableAddresses.length > 1 && (
                <div className="wifi-addr-switcher" role="group" aria-label="Select local network">
                  <span className="wifi-addr-label">Network:</span>
                  {availableAddresses.map((opt) => {
                    const active = opt.ip === wifiStatus.lanIp;
                    return (
                      <button
                        key={opt.ip}
                        type="button"
                        className={`wifi-addr-pill ${active ? "active" : ""}`}
                        onClick={() => void handleSelectAddress(opt.ip)}
                        disabled={switchingIp === opt.ip}
                        title={`${opt.interfaceName} (${opt.ip})`}
                      >
                        <span>{opt.label}</span>
                        <span className="mono wifi-addr-ip">{opt.ip}</span>
                      </button>
                    );
                  })}
                </div>
              )}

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
                {!hotspot.active && (
                  <button
                    type="button"
                    className="btn tiny"
                    onClick={() =>
                      void (hotspot.supported ? handleStartHotspot() : handleOpenHotspotSettings())
                    }
                    disabled={togglingHotspot}
                    title="Turns your PC into a direct local Wi-Fi link so your router can't block your iPhone"
                  >
                    <HotspotIcon size={14} />
                    <span>
                      {togglingHotspot
                        ? "Starting Direct Hotspot…"
                        : hotspot.supported
                          ? "Can't connect? Use Direct PC Hotspot"
                          : "Open PC Hotspot Settings"}
                    </span>
                  </button>
                )}

                <button
                  type="button"
                  className="btn tiny"
                  onClick={() => void handleAllowFirewall()}
                  disabled={fixingFirewall}
                  title="Adds Windows Firewall allow rules for BanDrop on Private, Public, and Domain Wi-Fi"
                >
                  <ShieldCheckIcon size={14} />
                  <span>{fixingFirewall ? "Updating firewall…" : "Allow in Firewall"}</span>
                </button>
              </div>

              {!hotspot.active && wifiStatus.networkKind !== "phoneHotspot" && (
                <p className="wifi-alt-tip">
                  Router blocking devices? Use <strong>Direct PC Hotspot</strong> above or connect
                  this PC to your iPhone&rsquo;s <strong>Personal Hotspot</strong> — the QR code
                  updates automatically.
                </p>
              )}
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
          <div className="inline-actions">
            <button
              type="button"
              className="btn primary"
              onClick={onToggleWifi}
              disabled={toggling || togglingHotspot}
            >
              {toggling ? "Starting…" : "Start Wi-Fi Drop"}
            </button>
            {hotspot.supported && (
              <button
                type="button"
                className="btn"
                onClick={() => void handleStartHotspot()}
                disabled={toggling || togglingHotspot}
              >
                <HotspotIcon size={15} />
                <span>{togglingHotspot ? "Starting Hotspot…" : "Start Direct PC Hotspot"}</span>
              </button>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
