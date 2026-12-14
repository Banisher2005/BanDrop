import { useEffect, useState } from "react";
import { api } from "../api/tauri";
import type { AppSettings } from "../types/ipc";

interface SettingsPageProps {
  settings: AppSettings;
  onSave: (next: AppSettings) => Promise<void>;
}

export function SettingsPage({ settings, onSave }: SettingsPageProps) {
  const [draft, setDraft] = useState<AppSettings>(settings);
  const [savedNotice, setSavedNotice] = useState(false);

  useEffect(() => {
    setDraft(settings);
  }, [settings]);

  const handleBrowseFolder = async () => {
    const selected = await api.pickFolder(draft.downloadDir);
    if (selected) {
      setDraft((prev) => ({ ...prev, downloadDir: selected }));
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    await onSave(draft);
    setSavedNotice(true);
    setTimeout(() => setSavedNotice(false), 1800);
  };

  return (
    <div className="page">
      <div className="page-header">
        <div>
          <h1>Settings</h1>
          <p className="muted">Configure local storage, Wi-Fi server port, and discovery.</p>
        </div>
      </div>

      <form className="card settings-form" onSubmit={(e) => void handleSubmit(e)}>
        <div className="form-group">
          <label htmlFor="downloadDir">Default destination folder</label>
          <div className="input-row">
            <input
              id="downloadDir"
              type="text"
              value={draft.downloadDir}
              onChange={(e) =>
                setDraft((prev) => ({ ...prev, downloadDir: e.target.value }))
              }
              required
            />
            <button type="button" className="btn" onClick={() => void handleBrowseFolder()}>
              Choose Folder...
            </button>
          </div>
        </div>

        <div className="form-group">
          <label htmlFor="wifiPort">Wi-Fi HTTP server port (0 = auto)</label>
          <input
            id="wifiPort"
            type="number"
            min={0}
            max={65535}
            value={draft.wifiPort}
            onChange={(e) =>
              setDraft((prev) => ({
                ...prev,
                wifiPort: Math.max(0, Math.min(65535, Number(e.target.value) || 0)),
              }))
            }
          />
        </div>

        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={draft.wifiAutoStart}
            onChange={(e) =>
              setDraft((prev) => ({ ...prev, wifiAutoStart: e.target.checked }))
            }
          />
          <span>Start Wi-Fi receiver automatically when PhoneBridge opens</span>
        </label>

        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={draft.mdnsEnabled}
            onChange={(e) =>
              setDraft((prev) => ({ ...prev, mdnsEnabled: e.target.checked }))
            }
          />
          <span>Advertise PC over mDNS (_phonebridge._tcp.local.)</span>
        </label>

        <div className="row-actions">
          <button type="submit" className="btn primary">
            Save Settings
          </button>
          {savedNotice && <span className="ok-text">Settings saved</span>}
        </div>
      </form>

      <section className="card">
        <h2>Privacy & Security Defaults</h2>
        <ul className="muted small">
          <li>No telemetry, analytics, or external cloud relays.</li>
          <li>Streaming-only 64 KiB bounded chunks; partial transfers stay as .part files.</li>
          <li>Wi-Fi server binds strictly to your local network with a per-session token.</li>
          <li>USB uses open-source rusbmux + idevice without iTunes or Apple SDKs.</li>
        </ul>
      </section>
    </div>
  );
}
