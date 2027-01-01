import { useEffect, useState } from "react";
import { api } from "../api/tauri";
import {
  CheckIcon,
  FolderIcon,
  FolderOpenIcon,
  MonitorIcon,
  MoonIcon,
  SunIcon,
} from "../components/Icons";
import type { AppSettings, ThemePreference } from "../types/ipc";

interface SettingsPageProps {
  settings: AppSettings;
  previewTheme: ThemePreference;
  onSave: (next: AppSettings) => Promise<void>;
  onChangeThemeImmediate: (theme: ThemePreference) => void;
  onOpenFolder: (path: string) => void;
}

const THEME_OPTIONS: {
  id: ThemePreference;
  label: string;
}[] = [
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
  { id: "system", label: "System" },
];

export function SettingsPage({
  settings,
  previewTheme,
  onSave,
  onChangeThemeImmediate,
  onOpenFolder,
}: SettingsPageProps) {
  const [draft, setDraft] = useState<AppSettings>(() => ({
    ...settings,
    theme: previewTheme,
  }));
  const [saving, setSaving] = useState(false);
  const [savedNotice, setSavedNotice] = useState(false);

  useEffect(() => {
    setDraft((prev) => ({ ...settings, theme: prev.theme }));
  }, [settings]);

  useEffect(() => {
    setDraft((prev) =>
      prev.theme === previewTheme ? prev : { ...prev, theme: previewTheme }
    );
  }, [previewTheme]);

  const isDirty =
    draft.downloadDir !== settings.downloadDir ||
    draft.wifiPort !== settings.wifiPort ||
    draft.wifiAutoStart !== settings.wifiAutoStart ||
    draft.mdnsEnabled !== settings.mdnsEnabled ||
    draft.autoConvertHeic !== settings.autoConvertHeic ||
    draft.theme !== settings.theme;

  const handleBrowseFolder = async () => {
    const selected = await api.pickFolder(draft.downloadDir);
    if (selected) {
      setDraft((prev) => ({ ...prev, downloadDir: selected }));
    }
  };

  const handleThemeSelect = (theme: ThemePreference) => {
    setDraft((prev) => ({ ...prev, theme }));
    onChangeThemeImmediate(theme);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    try {
      await onSave(draft);
      setSavedNotice(true);
      window.setTimeout(() => setSavedNotice(false), 2200);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="page settings-page">
      <header className="page-top-bar">
        <div>
          <h1>Settings</h1>
          <p className="page-subtitle">
            Manage where files are saved, appearance, and your local Wi-Fi receiver.
          </p>
        </div>
      </header>

      <form className="settings-stack" onSubmit={(e) => void handleSubmit(e)}>
        <section className="panel settings-group">
          <div className="settings-group-header">
            <h2>Storage</h2>
            <p>All files copied from your iPhone over USB or Wi-Fi are saved here.</p>
          </div>

          <div className="form-field">
            <label htmlFor="downloadDir">Default download folder</label>
            <div className="input-action-row">
              <input
                id="downloadDir"
                type="text"
                className="text-input"
                value={draft.downloadDir}
                onChange={(e) =>
                  setDraft((prev) => ({ ...prev, downloadDir: e.target.value }))
                }
                required
              />
              <button
                type="button"
                className="btn"
                onClick={() => void handleBrowseFolder()}
              >
                <FolderIcon size={15} />
                <span>Choose folder</span>
              </button>
              <button
                type="button"
                className="btn"
                disabled={!draft.downloadDir}
                onClick={() => onOpenFolder(draft.downloadDir)}
              >
                <FolderOpenIcon size={15} />
                <span>Open folder</span>
              </button>
            </div>
          </div>
        </section>

        <section className="panel settings-group">
          <div className="settings-group-header">
            <h2>Photo compatibility</h2>
            <p>
              Automatically convert Apple camera photo formats so they open natively on Windows.
            </p>
          </div>

          <label className="toggle-row">
            <div className="toggle-copy">
              <strong>Convert iPhone HEIC / HEIF / AVIF photos to JPG automatically</strong>
              <span>
                BanDrop uses a built-in free open-source decoder so Windows opens your photos
                without paid Microsoft Store extensions. Videos (.MOV / .MP4) always copy
                losslessly.
              </span>
            </div>
            <input
              type="checkbox"
              className="switch-input"
              checked={draft.autoConvertHeic}
              onChange={(e) =>
                setDraft((prev) => ({
                  ...prev,
                  autoConvertHeic: e.target.checked,
                }))
              }
            />
          </label>
        </section>

        <section className="panel settings-group">
          <div className="settings-group-header">
            <h2>Appearance</h2>
            <p>Choose how BanDrop looks on Windows. Changes apply right away.</p>
          </div>

          <div className="segmented-control" role="radiogroup" aria-label="Color theme">
            {THEME_OPTIONS.map((opt) => {
              const active = draft.theme === opt.id;
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  className={`segmented-option ${active ? "active" : ""}`}
                  onClick={() => handleThemeSelect(opt.id)}
                >
                  {opt.id === "light" && <SunIcon size={15} />}
                  {opt.id === "dark" && <MoonIcon size={15} />}
                  {opt.id === "system" && <MonitorIcon size={15} />}
                  <span>{opt.label}</span>
                </button>
              );
            })}
          </div>
        </section>

        <section className="panel settings-group">
          <div className="settings-group-header">
            <h2>Wi-Fi receiver</h2>
            <p>
              Saving changes automatically restarts the Wi-Fi receiver if it is currently
              running.
            </p>
          </div>

          <label className="toggle-row">
            <div className="toggle-copy">
              <strong>Start automatically</strong>
              <span>Turn on Wi-Fi Drop whenever BanDrop opens.</span>
            </div>
            <input
              type="checkbox"
              className="switch-input"
              checked={draft.wifiAutoStart}
              onChange={(e) =>
                setDraft((prev) => ({ ...prev, wifiAutoStart: e.target.checked }))
              }
            />
          </label>

          <div className="settings-divider" />

          <div className="form-field inline-number-field">
            <div className="toggle-copy">
              <label htmlFor="wifiPort">Local port</label>
              <span>Use 0 to let Windows choose an available port automatically.</span>
            </div>
            <input
              id="wifiPort"
              type="number"
              className="text-input number-input tabular-num"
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

          <div className="settings-divider" />

          <label className="toggle-row">
            <div className="toggle-copy">
              <strong>Local network discovery (mDNS)</strong>
              <span>Make this PC discoverable on your local Wi-Fi network.</span>
            </div>
            <input
              type="checkbox"
              className="switch-input"
              checked={draft.mdnsEnabled}
              onChange={(e) =>
                setDraft((prev) => ({ ...prev, mdnsEnabled: e.target.checked }))
              }
            />
          </label>
        </section>

        <div className="settings-save-bar">
          <div className="settings-save-actions">
            <button type="submit" className="btn primary" disabled={saving}>
              {saving ? "Saving…" : "Save settings"}
            </button>
            {isDirty && (
              <button
                type="button"
                className="btn"
                onClick={() => {
                  setDraft(settings);
                  onChangeThemeImmediate(settings.theme);
                }}
              >
                Reset
              </button>
            )}
          </div>

          {savedNotice && (
            <span className="saved-indicator">
              <CheckIcon size={15} />
              <span>Settings saved</span>
            </span>
          )}
        </div>
      </form>

      <section className="panel privacy-note">
        <h2>Private by design</h2>
        <p>
          BanDrop transfers files directly over your USB cable or local Wi-Fi network. Nothing is
          uploaded to external servers, and there are no accounts or telemetry.
        </p>
      </section>
    </div>
  );
}
