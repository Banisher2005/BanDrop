import { useState } from "react";
import { api, asUiError } from "../api/tauri";
import type { UnifiedDevice, WifiNetworkKind, WifiServerStatus } from "../types/ipc";
import {
  ArrowRightIcon,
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
      onCopied?.("Direct PC Hotspot started — join it on your iPhone, then scan Step 2");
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

  const isPcHotspotFlow = Boolean(wifiStatus.running && wifiStatus.url && hotspot.active);
  const displayAddress =
    wifiStatus.lanIp && wifiStatus.port
      ? `${wifiStatus.lanIp}:${wifiStatus.port}`
      : (wifiStatus.url ?? "");

  return (
    <section className={`panel wifi-panel ${isPcHotspotFlow ? "wifi-panel--hotspot" : ""}`}>
      <div className="panel-header">
        <div className="panel-title-group">
          <span className={`panel-icon ${wifiStatus.running ? "panel-icon--active" : ""}`}>
            <WifiIcon size={18} />
          </span>
          <div className="panel-title-block">
            <div className="panel-title-row">
              <h2>Wi-Fi Drop</h2>
              <span className={`status-pill ${wifiStatus.running ? "success" : "neutral"}`}>
                <span
                  className={`pill-dot ${wifiStatus.running ? "online" : "offline"}`}
                  aria-hidden="true"
                />
                <span>{wifiStatus.running ? "Listening" : "Stopped"}</span>
              </span>
              {wifiStatus.running && modeBadge && (
                <span className="status-pill accent">{modeBadge}</span>
              )}
            </div>
            <p className="panel-subtitle">
              {isPcHotspotFlow
                ? "Direct local link active — your router is bypassed completely."
                : "Send photos, videos, or documents from iPhone Safari — no app install."}
            </p>
          </div>
        </div>

        <div className="panel-header-actions">
          {hotspot.active && (
            <button
              type="button"
              className="btn small"
              onClick={() => void handleStopHotspot()}
              disabled={togglingHotspot}
            >
              {togglingHotspot ? "Turning off…" : "Turn off Hotspot"}
            </button>
          )}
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
          {isPcHotspotFlow ? (
            /* Clean side-by-side 2-step Direct PC Hotspot flow (zero nested borders) */
            <div className="hotspot-flow" aria-label="Direct PC Hotspot setup steps">
              <div className="hotspot-step-col">
                <div className="hotspot-step-head">
                  <span className="step-circle" aria-hidden="true">
                    1
                  </span>
                  <div className="hotspot-step-copy">
                    <div className="hotspot-step-title-row">
                      <h3>Join PC Wi-Fi</h3>
                      <span
                        className={`status-pill ${hotspot.clientCount > 0 ? "success" : "neutral"}`}
                      >
                        {hotspot.clientCount > 0
                          ? `${hotspot.clientCount} ${hotspot.clientCount === 1 ? "device" : "devices"} joined`
                          : "Waiting for iPhone"}
                      </span>
                    </div>
                    <p>Scan with iPhone Camera and tap Join Network.</p>
                  </div>
                </div>

                <div className="hotspot-step-main">
                  {hotspotQrDataUri && (
                    <div className="qr-frame qr-frame--step">
                      <img
                        src={hotspotQrDataUri}
                        alt="QR code to join PC Direct Hotspot Wi-Fi on iPhone"
                      />
                    </div>
                  )}

                  <div className="hotspot-creds">
                    {hotspot.ssid && (
                      <div className="hotspot-cred-block">
                        <span className="hotspot-cred-label">Network name</span>
                        <code className="mono hotspot-cred-val" title={hotspot.ssid}>
                          {hotspot.ssid}
                        </code>
                      </div>
                    )}
                    {hotspot.passphrase && (
                      <div className="hotspot-cred-block">
                        <span className="hotspot-cred-label">Password</span>
                        <div className="hotspot-pass-row">
                          <code className="mono hotspot-cred-val">{hotspot.passphrase}</code>
                          <button
                            type="button"
                            className="btn tiny"
                            onClick={() => void handleCopy("hotspotPass", hotspot.passphrase)}
                          >
                            {copiedKey === "hotspotPass" ? (
                              <>
                                <CheckIcon size={13} />
                                <span>Copied</span>
                              </>
                            ) : (
                              <>
                                <CopyIcon size={13} />
                                <span>Copy</span>
                              </>
                            )}
                          </button>
                        </div>
                      </div>
                    )}
                  </div>
                </div>
              </div>

              <div className="hotspot-flow-arrow" aria-hidden="true">
                <ArrowRightIcon size={18} />
              </div>

              <div className="hotspot-step-col">
                <div className="hotspot-step-head">
                  <span className="step-circle" aria-hidden="true">
                    2
                  </span>
                  <div className="hotspot-step-copy">
                    <div className="hotspot-step-title-row">
                      <h3>Open BanDrop</h3>
                    </div>
                    <p>Scan again to open the upload page in Safari.</p>
                  </div>
                </div>

                <div className="hotspot-step-main">
                  {qrDataUri && (
                    <div className="qr-frame qr-frame--step">
                      <img
                        src={qrDataUri}
                        alt="QR code to open BanDrop Wi-Fi upload page on iPhone"
                      />
                    </div>
                  )}

                  <div className="hotspot-creds">
                    <div className="hotspot-cred-block">
                      <span className="hotspot-cred-label">Direct address</span>
                      <div className="copy-field">
                        <code className="copy-field-value mono" title={wifiStatus.url}>
                          {displayAddress}
                        </code>
                        <button
                          type="button"
                          className="btn tiny"
                          onClick={() => void handleCopy("url", wifiStatus.url)}
                        >
                          {copiedKey === "url" ? (
                            <>
                              <CheckIcon size={13} />
                              <span>Copied</span>
                            </>
                          ) : (
                            <>
                              <CopyIcon size={13} />
                              <span>Copy</span>
                            </>
                          )}
                        </button>
                      </div>
                    </div>

                    {availableAddresses.length > 1 && (
                      <div
                        className="wifi-addr-switcher"
                        role="group"
                        aria-label="Select local network"
                      >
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
                  </div>
                </div>
              </div>
            </div>
          ) : (
            /* Standard spacious Wi-Fi / iPhone Hotspot layout */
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
                  {wifiStatus.networkKind === "phoneHotspot" ? (
                    <>
                      Connected to your <strong>iPhone Personal Hotspot</strong> — scan this QR
                      code with iPhone Camera to open BanDrop directly.
                    </>
                  ) : wifiStatus.wifiSsid ? (
                    <>
                      Connect your iPhone to <strong>{wifiStatus.wifiSsid}</strong>, then scan this
                      QR code with iPhone Camera.
                    </>
                  ) : (
                    <>
                      Point your iPhone Camera at this code, or open the link below in Safari on
                      the same Wi-Fi network.
                    </>
                  )}
                </p>

                <div className="copy-field">
                  <code className="copy-field-value mono" title={wifiStatus.url}>
                    {displayAddress}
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
                  <div
                    className="wifi-addr-switcher"
                    role="group"
                    aria-label="Select local network"
                  >
                    <span className="wifi-addr-label">Network</span>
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

                <div className="wifi-actions-bar">
                  <button
                    type="button"
                    className="btn small wifi-hotspot-btn"
                    onClick={() =>
                      void (hotspot.supported ? handleStartHotspot() : handleOpenHotspotSettings())
                    }
                    disabled={togglingHotspot}
                    title="Turns your PC into a direct local Wi-Fi link so your router can't block your iPhone"
                  >
                    <HotspotIcon size={14} />
                    <span>
                      {togglingHotspot
                        ? "Starting Hotspot…"
                        : hotspot.supported
                          ? "Direct PC Hotspot"
                          : "PC Hotspot Settings"}
                    </span>
                  </button>

                  <button
                    type="button"
                    className="btn small"
                    onClick={() => void handleAllowFirewall()}
                    disabled={fixingFirewall}
                    title="Adds Windows Firewall allow rules for BanDrop on Private, Public, and Domain Wi-Fi"
                  >
                    <ShieldCheckIcon size={14} />
                    <span>{fixingFirewall ? "Updating…" : "Allow in Firewall"}</span>
                  </button>
                </div>

                {wifiStatus.networkKind !== "phoneHotspot" && (
                  <p className="wifi-alt-tip">
                    Router blocking Safari? Start <strong>Direct PC Hotspot</strong> or join your
                    iPhone&rsquo;s <strong>Personal Hotspot</strong> — this QR updates live.
                  </p>
                )}
              </div>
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

          <div className="wifi-footer-bar">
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

            {isPcHotspotFlow && (
              <button
                type="button"
                className="btn tiny"
                onClick={() => void handleAllowFirewall()}
                disabled={fixingFirewall}
                title="Adds Windows Firewall allow rules for BanDrop"
              >
                <ShieldCheckIcon size={13} />
                <span>{fixingFirewall ? "Updating…" : "Allow in Firewall"}</span>
              </button>
            )}
          </div>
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
                <span>{togglingHotspot ? "Starting Hotspot…" : "Direct PC Hotspot"}</span>
              </button>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
