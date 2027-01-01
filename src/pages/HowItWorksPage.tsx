import { useState } from "react";
import "./HowItWorksPage.css";

export interface HowItWorksPageProps {
  usbConnected: boolean;
  usbDeviceName?: string | null;
  sharedAppNames: string[];
  wifiRunning: boolean;
  onGoToTransfer: () => void;
}

type GuideTab = "usb" | "wifi";

function UsbIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <circle cx="10" cy="7" r="1.5" />
      <circle cx="4" cy="20" r="1.5" />
      <path d="M4.7 18.8 19 4.5" />
      <path d="m21 2.5-3 1 2 2 1-3Z" />
      <path d="M9.2 8.2 7 10.5l-1 4.5" />
      <path d="m10 14 5 1 2.5-2.5" />
      <rect x="17" y="10.5" width="3" height="3" rx="0.5" />
    </svg>
  );
}

function WifiIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M12 19.5h.01" />
      <path d="M8.5 16a5 5 0 0 1 7 0" />
      <path d="M5 12.5a10 10 0 0 1 14 0" />
      <path d="M2 9a14.5 14.5 0 0 1 20 0" />
    </svg>
  );
}

function ArrowRightIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M5 12h14" />
      <path d="m13 6 6 6-6 6" />
    </svg>
  );
}

function CheckCircleIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <circle cx="12" cy="12" r="9" />
      <path d="m8.5 12.5 2.25 2.25L15.75 9.5" />
    </svg>
  );
}

function LockIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="4.5" y="11" width="15" height="9.5" rx="2" />
      <path d="M8 11V7.5a4 4 0 0 1 8 0V11" />
    </svg>
  );
}

function ShieldIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M12 3 5 6v5.5c0 4.6 3 8.4 7 9.5 4-1.1 7-4.9 7-9.5V6l-7-3Z" />
      <path d="m9 12 2 2 4-4" />
    </svg>
  );
}

function LayersIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m12 3 9 4.5-9 4.5-9-4.5L12 3Z" />
      <path d="m3 12 9 4.5 9-4.5" />
      <path d="m3 16.5 9 4.5 9-4.5" />
    </svg>
  );
}

function FileCheckIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M14.5 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V7.5L14.5 3Z" />
      <path d="M14 3v5h5" />
      <path d="m9.25 14.25 1.75 1.75 3.75-3.75" />
    </svg>
  );
}

function HandCheckIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" />
      <path d="M8 12.25 10.5 14.75 16 9.25" />
    </svg>
  );
}

function ChevronDownIcon() {
  return (
    <svg
      className="guide-chevron"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m6 9 6 6 6-6" />
    </svg>
  );
}

function ImagePreviewIcon() {
  return (
    <svg
      className="guide-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <circle cx="8.5" cy="9" r="1.5" />
      <path d="M21 15.5l-4.75-4.75a1.25 1.25 0 0 0-1.77 0L6.5 18.75" />
    </svg>
  );
}

export function HowItWorksPage({
  usbConnected,
  usbDeviceName,
  sharedAppNames,
  wifiRunning,
  onGoToTransfer,
}: HowItWorksPageProps) {
  const [activeTab, setActiveTab] = useState<GuideTab>(
    usbConnected ? "usb" : wifiRunning ? "wifi" : "usb"
  );

  const trimmedDeviceName = usbDeviceName?.trim() || "iPhone";
  const visibleApps = sharedAppNames.slice(0, 4);
  const remainingAppCount = Math.max(0, sharedAppNames.length - visibleApps.length);
  const exampleSharedApp = sharedAppNames[0] || "Chrome";

  return (
    <div className="guide-page">
      <header className="guide-header">
        <h1 className="guide-title">How BanDrop Works</h1>
        <p className="guide-lead">
          Transfer photos, videos, and files directly between your iPhone and Windows PC over USB
          or local Wi-Fi — with no cloud storage, no accounts, and clear expectations about what
          iOS permits.
        </p>
      </header>

      <section className="guide-status-bar" aria-label="Live connection status">
        <div className="guide-status-grid">
          <div className="guide-status-item">
            <div className="guide-status-head">
              <span
                className={`guide-dot ${usbConnected ? "guide-dot--on" : "guide-dot--off"}`}
                aria-hidden="true"
              />
              <span className="guide-status-icon">
                <UsbIcon />
              </span>
              <span className="guide-status-label">
                {usbConnected ? `USB Connected · ${trimmedDeviceName}` : "USB Cable · Not connected"}
              </span>
            </div>
            <div className="guide-status-detail">
              {usbConnected ? (
                sharedAppNames.length > 0 ? (
                  <div className="guide-app-row">
                    <span>Shared apps detected:</span>
                    <span className="guide-app-pills">
                      {visibleApps.map((app) => (
                        <span key={app} className="guide-app-pill">
                          {app}
                        </span>
                      ))}
                      {remainingAppCount > 0 && (
                        <span className="guide-app-pill guide-app-pill--muted">
                          +{remainingAppCount} more
                        </span>
                      )}
                    </span>
                  </div>
                ) : (
                  <span>Camera Roll ready · No file-sharing apps detected yet</span>
                )
              ) : (
                <span>Plug in a Lightning or USB-C cable and unlock your iPhone</span>
              )}
            </div>
          </div>

          <div className="guide-status-divider" aria-hidden="true" />

          <div className="guide-status-item">
            <div className="guide-status-head">
              <span
                className={`guide-dot ${wifiRunning ? "guide-dot--on" : "guide-dot--off"}`}
                aria-hidden="true"
              />
              <span className="guide-status-icon">
                <WifiIcon />
              </span>
              <span className="guide-status-label">
                {wifiRunning ? "Wi-Fi Drop · Listening" : "Wi-Fi Drop · Off"}
              </span>
            </div>
            <div className="guide-status-detail">
              {wifiRunning
                ? "Ready for iPhone Safari QR uploads on your local Wi-Fi"
                : "Start Wi-Fi Drop in Transfer to generate a local QR code"}
            </div>
          </div>
        </div>

        <button type="button" className="guide-cta" onClick={onGoToTransfer}>
          <span>Open Transfer</span>
          <ArrowRightIcon />
        </button>
      </section>

      <section className="guide-section" aria-labelledby="guide-methods-heading">
        <div className="guide-section-head">
          <h2 id="guide-methods-heading" className="guide-heading">
            Choose Your Transfer Method
          </h2>
          <p className="guide-section-intro">
            Pick USB for maximum throughput and two-way Shared App folders, or Wi-Fi Drop when you
            need to send any file from anywhere on your iPhone without plugging in a cable.
          </p>
        </div>

        <div className="guide-table-wrap">
          <table className="guide-table">
            <thead>
              <tr>
                <th scope="col" className="guide-table-feature-col">
                  Capability
                </th>
                <th scope="col">
                  <span className="guide-th-label">
                    <UsbIcon />
                    <span>USB Cable (Direct)</span>
                  </span>
                </th>
                <th scope="col">
                  <span className="guide-th-label">
                    <WifiIcon />
                    <span>Wi-Fi Drop (No Cable)</span>
                  </span>
                </th>
              </tr>
            </thead>
            <tbody>
              <tr>
                <th scope="row">Speed</th>
                <td className="guide-tabular">Fastest (15–35+ MB/s direct over USB)</td>
                <td>Local Wi-Fi speed (no internet bandwidth used)</td>
              </tr>
              <tr>
                <th scope="row">Works Offline</th>
                <td>Yes — completely offline, no Wi-Fi router needed</td>
                <td>Stays 100% on your local Wi-Fi network (no cloud)</td>
              </tr>
              <tr>
                <th scope="row">Direction</th>
                <td>
                  <strong>iPhone → PC</strong> for Camera Roll photos &amp; videos;{" "}
                  <strong>PC ↔ iPhone</strong> for Shared App folders
                </td>
                <td>
                  <strong>iPhone → PC</strong> through Safari after scanning the QR code
                </td>
              </tr>
              <tr>
                <th scope="row">Best For</th>
                <td>
                  Full Camera Roll exports, huge 4K videos, and sending or receiving files via
                  Shared App folders
                </td>
                <td>
                  <em>Any</em> file on iPhone: Photos, iCloud Drive, Files app, Downloads, and
                  Voice Memos
                </td>
              </tr>
              <tr>
                <th scope="row">Setup</th>
                <td>Lightning or USB-C cable + Trust prompt on iPhone</td>
                <td>Zero drivers or cables — point iPhone Camera at the QR code</td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>

      <section className="guide-section" aria-labelledby="guide-quickstart-heading">
        <div className="guide-section-head guide-section-head--row">
          <div>
            <h2 id="guide-quickstart-heading" className="guide-heading">
              Step-by-Step Quickstart
            </h2>
            <p className="guide-section-intro">
              Follow the workflow for whichever connection you prefer right now.
            </p>
          </div>

          <div className="guide-tabs" role="tablist" aria-label="Quickstart transfer method">
            <button
              type="button"
              role="tab"
              id="guide-tab-usb"
              aria-selected={activeTab === "usb"}
              aria-controls="guide-panel-usb"
              className={`guide-tab ${activeTab === "usb" ? "guide-tab--active" : ""}`}
              onClick={() => setActiveTab("usb")}
            >
              <UsbIcon />
              <span>Using USB Cable</span>
            </button>
            <button
              type="button"
              role="tab"
              id="guide-tab-wifi"
              aria-selected={activeTab === "wifi"}
              aria-controls="guide-panel-wifi"
              className={`guide-tab ${activeTab === "wifi" ? "guide-tab--active" : ""}`}
              onClick={() => setActiveTab("wifi")}
            >
              <WifiIcon />
              <span>Using Wi-Fi Drop</span>
            </button>
          </div>
        </div>

        {activeTab === "usb" ? (
          <div
            id="guide-panel-usb"
            role="tabpanel"
            aria-labelledby="guide-tab-usb"
            className="guide-steps-panel"
          >
            <ol className="guide-step-list">
              <li className="guide-step">
                <span className="guide-step-num" aria-hidden="true">
                  1
                </span>
                <div className="guide-step-body">
                  <h3 className="guide-step-title">Connect Lightning or USB-C cable and unlock iPhone</h3>
                  <p className="guide-step-text">
                    Plug your iPhone directly into your Windows PC with a data-capable cable, then
                    unlock the iPhone screen so iOS can initialize the USB session.
                  </p>
                </div>
              </li>
              <li className="guide-step">
                <span className="guide-step-num" aria-hidden="true">
                  2
                </span>
                <div className="guide-step-body">
                  <h3 className="guide-step-title">Tap &ldquo;Trust This Computer&rdquo; on iPhone</h3>
                  <p className="guide-step-text">
                    Confirm the Trust dialog on your iPhone and enter your device passcode if
                    prompted. Once trusted, BanDrop detects your device automatically.
                  </p>
                </div>
              </li>
              <li className="guide-step">
                <span className="guide-step-num" aria-hidden="true">
                  3
                </span>
                <div className="guide-step-body">
                  <h3 className="guide-step-title">
                    Open Photos &amp; Videos or Shared App Files in BanDrop
                  </h3>
                  <p className="guide-step-text">
                    Copy Camera Roll photos and videos straight to your PC, or open{" "}
                    <strong>Shared App Files</strong> to copy files in either direction — including
                    sending files directly into an app like <strong>{exampleSharedApp}</strong>.
                  </p>
                </div>
              </li>
            </ol>
          </div>
        ) : (
          <div
            id="guide-panel-wifi"
            role="tabpanel"
            aria-labelledby="guide-tab-wifi"
            className="guide-steps-panel"
          >
            <ol className="guide-step-list">
              <li className="guide-step">
                <span className="guide-step-num" aria-hidden="true">
                  1
                </span>
                <div className="guide-step-body">
                  <h3 className="guide-step-title">Ensure PC and iPhone are on the same Wi-Fi</h3>
                  <p className="guide-step-text">
                    Connect both devices to the same local Wi-Fi network. Avoid public or guest
                    networks that isolate devices from talking to each other.
                  </p>
                </div>
              </li>
              <li className="guide-step">
                <span className="guide-step-num" aria-hidden="true">
                  2
                </span>
                <div className="guide-step-body">
                  <h3 className="guide-step-title">Scan the QR code with iPhone Camera</h3>
                  <p className="guide-step-text">
                    Open BanDrop&rsquo;s Transfer view and scan the local QR code with your iPhone
                    Camera. Safari opens BanDrop automatically with your session token already
                    verified.
                  </p>
                </div>
              </li>
              <li className="guide-step">
                <span className="guide-step-num" aria-hidden="true">
                  3
                </span>
                <div className="guide-step-body">
                  <h3 className="guide-step-title">Pick any photos or files in Safari</h3>
                  <p className="guide-step-text">
                    Tap the file picker in Safari to select items from your Photo Library, iCloud
                    Drive, Files app, Downloads, or Voice Memos, then tap{" "}
                    <strong>Send to PC</strong>.
                  </p>
                </div>
              </li>
              <li className="guide-step">
                <span className="guide-step-num" aria-hidden="true">
                  4
                </span>
                <div className="guide-step-body">
                  <h3 className="guide-step-title">Click &ldquo;Save to PC&rdquo; on BanDrop</h3>
                  <p className="guide-step-text">
                    When the approval prompt appears on your PC, click <strong>Save to PC</strong>{" "}
                    to stream the file straight into your chosen downloads folder.
                  </p>
                </div>
              </li>
            </ol>
          </div>
        )}
      </section>

      <section className="guide-section" aria-labelledby="guide-ios-matrix-heading">
        <div className="guide-section-head">
          <h2 id="guide-ios-matrix-heading" className="guide-heading">
            What iPhone Lets You Access Over USB
          </h2>
          <p className="guide-section-intro">
            Apple&rsquo;s iOS security model controls which folders a computer can touch over a
            cable. Here is the exact line between what works directly over USB and what belongs on
            Wi-Fi Drop.
          </p>
        </div>

        <div className="guide-matrix">
          <div className="guide-matrix-col">
            <div className="guide-matrix-head guide-matrix-head--ok">
              <span className="guide-matrix-badge guide-matrix-badge--ok">
                <CheckCircleIcon />
              </span>
              <div>
                <h3 className="guide-matrix-title">Works Directly Over USB</h3>
                <p className="guide-matrix-sub">Full cable speed, completely offline</p>
              </div>
            </div>

            <ul className="guide-matrix-list">
              <li className="guide-matrix-item">
                <strong className="guide-matrix-item-title">
                  Photos &amp; Videos (iPhone → PC + Safe Delete)
                </strong>
                <p className="guide-matrix-item-text">
                  Preview Camera Roll (<code className="guide-code">DCIM</code>) thumbnails and
                  full-size photos live inside BanDrop, copy at full USB speed with free automatic
                  HEIC → JPG conversion, and delete unwanted shots directly on your unlocked iPhone
                  via Apple&rsquo;s official Windows PTP interface (keeps the Photos library clean;
                  iCloud-offloaded items may still require deleting on-device).
                </p>
              </li>
              <li className="guide-matrix-item">
                <strong className="guide-matrix-item-title">
                  Shared App Folders (iPhone ↔ PC — Both Ways)
                </strong>
                <p className="guide-matrix-item-text">
                  Copy files to and from any installed app that enables iOS File Sharing — such as
                  Chrome, VLC, Pages, Keynote, or Documents. Files sent from your PC appear
                  immediately in{" "}
                  <strong>Files app → On My iPhone → [App Name]</strong>, where you can open them,
                  save images to Photos, or move them anywhere.
                </p>
                {sharedAppNames.length > 0 && (
                  <div className="guide-detected-inline">
                    <span className="guide-detected-label">Ready on your iPhone now:</span>
                    <span className="guide-app-pills">
                      {sharedAppNames.slice(0, 6).map((app) => (
                        <span key={app} className="guide-app-pill">
                          {app}
                        </span>
                      ))}
                      {sharedAppNames.length > 6 && (
                        <span className="guide-app-pill guide-app-pill--muted">
                          +{sharedAppNames.length - 6} more
                        </span>
                      )}
                    </span>
                  </div>
                )}
              </li>
            </ul>
          </div>

          <div className="guide-matrix-divider" aria-hidden="true" />

          <div className="guide-matrix-col">
            <div className="guide-matrix-head guide-matrix-head--blocked">
              <span className="guide-matrix-badge guide-matrix-badge--blocked">
                <LockIcon />
              </span>
              <div>
                <h3 className="guide-matrix-title">Blocked by iOS (Use Wi-Fi Instead)</h3>
                <p className="guide-matrix-sub">
                  Enforced by Apple&rsquo;s iOS sandbox — not a BanDrop bug
                </p>
              </div>
            </div>

            <ul className="guide-matrix-list">
              <li className="guide-matrix-item">
                <strong className="guide-matrix-item-title">
                  Built-in Apple apps &amp; On My iPhone root
                </strong>
                <p className="guide-matrix-item-text">
                  iOS hides private storage for <code className="guide-code">Files</code> root,{" "}
                  <code className="guide-code">Safari</code>,{" "}
                  <code className="guide-code">Health</code>,{" "}
                  <code className="guide-code">Shortcuts</code>,{" "}
                  <code className="guide-code">Messages</code>, and{" "}
                  <code className="guide-code">WhatsApp</code> databases from USB. Send documents
                  out of them via Wi-Fi Drop in Safari instead.
                </p>
              </li>
              <li className="guide-matrix-item">
                <strong className="guide-matrix-item-title">
                  Sending photos directly into Apple&rsquo;s Photos library
                </strong>
                <p className="guide-matrix-item-text">
                  <code className="guide-code">DCIM</code> is read-only for Photos import over USB.
                  Instead, send photos to a Shared App folder like{" "}
                  <strong>{exampleSharedApp}</strong>, open them in your iPhone&rsquo;s Files app,
                  and tap <strong>Share → Save Image</strong>.
                </p>
              </li>
              <li className="guide-matrix-item">
                <strong className="guide-matrix-item-title">
                  Photos offloaded by iCloud &ldquo;Optimize iPhone Storage&rdquo;
                </strong>
                <p className="guide-matrix-item-text">
                  Items stored only as cloud thumbnails are not present locally in{" "}
                  <code className="guide-code">DCIM</code>. Download them on your iPhone first, or
                  pick them in Wi-Fi Drop so iOS downloads the full-resolution originals
                  automatically.
                </p>
              </li>
            </ul>
          </div>
        </div>
      </section>

      <section className="guide-section" aria-labelledby="guide-privacy-heading">
        <div className="guide-section-head">
          <h2 id="guide-privacy-heading" className="guide-heading">
            Privacy &amp; Transfer Safety
          </h2>
          <p className="guide-section-intro">
            BanDrop is built to keep large transfers predictable, private, and safe against
            interrupted connections.
          </p>
        </div>

        <dl className="guide-spec-list">
          <div className="guide-spec-row">
            <dt className="guide-spec-term">
              <span className="guide-spec-icon">
                <ImagePreviewIcon />
              </span>
              <span>Free HEIC → JPG Conversion &amp; Built-in Previews</span>
            </dt>
            <dd className="guide-spec-desc">
              <code className="guide-code">HEIC</code>, <code className="guide-code">HEIF</code>,
              and <code className="guide-code">AVIF</code> photos preview directly inside BanDrop
              and auto-convert to standard <code className="guide-code">.jpg</code> for free using
              a built-in open-source decoder—no paid Windows HEVC extensions needed.{" "}
              <code className="guide-code">.MOV</code> and <code className="guide-code">.MP4</code>{" "}
              videos always copy losslessly untouched, and auto-conversion can be toggled anytime
              in Transfer or Settings.
            </dd>
          </div>
          <div className="guide-spec-row">
            <dt className="guide-spec-term">
              <span className="guide-spec-icon">
                <ShieldIcon />
              </span>
              <span>100% local</span>
            </dt>
            <dd className="guide-spec-desc">
              Every byte stays on your USB cable or local Wi-Fi network. There is no cloud relay,
              no sign-in account, and no telemetry.
            </dd>
          </div>
          <div className="guide-spec-row">
            <dt className="guide-spec-term">
              <span className="guide-spec-icon">
                <LayersIcon />
              </span>
              <span>Bounded 64 KiB streaming</span>
            </dt>
            <dd className="guide-spec-desc">
              Files stream in fixed <code className="guide-code">64 KiB</code> chunks directly to
              storage, so transferring multi-gigabyte 4K videos never fills up system RAM.
            </dd>
          </div>
          <div className="guide-spec-row">
            <dt className="guide-spec-term">
              <span className="guide-spec-icon">
                <FileCheckIcon />
              </span>
              <span>Atomic .part files</span>
            </dt>
            <dd className="guide-spec-desc">
              Incoming transfers write to a temporary <code className="guide-code">.part</code>{" "}
              file and rename only when complete, so cancelled transfers never leave corrupted
              files behind.
            </dd>
          </div>
          <div className="guide-spec-row">
            <dt className="guide-spec-term">
              <span className="guide-spec-icon">
                <HandCheckIcon />
              </span>
              <span>Explicit Wi-Fi approval</span>
            </dt>
            <dd className="guide-spec-desc">
              Every Wi-Fi file requires your explicit Accept or Decline click on your PC before
              upload bytes are accepted, protected by a per-session local token.
            </dd>
          </div>
        </dl>
      </section>

      <section className="guide-section" aria-labelledby="guide-faq-heading">
        <div className="guide-section-head">
          <h2 id="guide-faq-heading" className="guide-heading">
            Troubleshooting
          </h2>
          <p className="guide-section-intro">
            Quick fixes for the most common USB and local Wi-Fi snags on Windows and iOS.
          </p>
        </div>

        <div className="guide-faq">
          <details className="guide-faq-item">
            <summary className="guide-faq-summary">
              <span>iPhone isn&rsquo;t showing over USB</span>
              <ChevronDownIcon />
            </summary>
            <div className="guide-faq-body">
              <p>
                Unlock your iPhone screen and tap <strong>Trust This Computer</strong> if the
                prompt appears. Make sure your Lightning or USB-C cable carries data (some low-cost
                charging cables are power-only) and plug directly into a PC USB port rather than an
                unpowered hub.
              </p>
              <p>
                Windows also needs Apple&rsquo;s USB mobile device driver installed — either{" "}
                <strong>Apple Devices</strong> from the Microsoft Store or{" "}
                <strong>iTunes</strong> from Apple. After installing, disconnect and reconnect your
                iPhone.
              </p>
            </div>
          </details>

          <details className="guide-faq-item">
            <summary className="guide-faq-summary">
              <span>Wi-Fi QR page won&rsquo;t open in Safari (Router isolation or Firewall)</span>
              <ChevronDownIcon />
            </summary>
            <div className="guide-faq-body">
              <p>
                Many home, fiber, hotel, hostel, and office routers block devices on Wi-Fi from
                reaching each other directly—without changing any router settings, click{" "}
                <strong>Can&rsquo;t connect? Use Direct PC Hotspot</strong> inside Wi-Fi Drop. Your
                PC creates a direct local Wi-Fi link with a scannable join QR code so your iPhone
                connects straight to Windows.
              </p>
              <p>
                You can also connect your Windows PC to your iPhone&rsquo;s{" "}
                <strong>Personal Hotspot</strong> — BanDrop listens across all local adapters and
                updates the QR code automatically within 2 seconds. If Windows Defender Firewall is
                blocking local traffic on a new laptop, click <strong>Allow in Firewall</strong> in
                the Wi-Fi Drop card.
              </p>
            </div>
          </details>

          <details className="guide-faq-item">
            <summary className="guide-faq-summary">
              <span>Where do files I send from PC appear on my iPhone?</span>
              <ChevronDownIcon />
            </summary>
            <div className="guide-faq-body">
              <p>
                Open the built-in <strong>Files</strong> app on your iPhone, tap{" "}
                <strong>Browse → On My iPhone</strong>, and open the folder matching the Shared App
                you sent the file into (for example, <strong>{exampleSharedApp}</strong> or{" "}
                <strong>VLC</strong>).
              </p>
              <p>
                To add a received photo or video to your Camera Roll, tap the file inside that
                folder and choose <strong>Share → Save Image</strong> (or{" "}
                <strong>Save Video</strong>).
              </p>
            </div>
          </details>

          <details className="guide-faq-item">
            <summary className="guide-faq-summary">
              <span>Large Wi-Fi upload paused when phone screen locked</span>
              <ChevronDownIcon />
            </summary>
            <div className="guide-faq-body">
              <p>
                iOS Safari suspends active web uploads shortly after the iPhone screen locks or
                when you switch to another app. Keep Safari in the foreground and your screen awake
                until the transfer shows <strong>Saved to PC</strong>.
              </p>
              <p>
                For multi-gigabyte video libraries or long Camera Roll backups, connect via{" "}
                <strong>USB Cable</strong> for faster, uninterrupted transfers.
              </p>
            </div>
          </details>
        </div>
      </section>
    </div>
  );
}
