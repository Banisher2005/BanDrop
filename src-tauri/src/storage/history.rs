use crate::error::AppError;
use crate::transfer::state::TransferRecord;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::fs;

const MAX_HISTORY_RECORDS: usize = 500;

/// User interface theme preference persisted locally.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ThemePreference {
    #[default]
    Light,
    Dark,
    System,
}

const fn default_auto_convert_heic() -> bool {
    true
}

/// User-configurable application settings persisted locally in JSON.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub download_dir: PathBuf,
    pub wifi_port: u16,
    pub wifi_auto_start: bool,
    pub mdns_enabled: bool,
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default = "default_auto_convert_heic")]
    pub auto_convert_heic: bool,
}

impl AppSettings {
    #[must_use]
    pub fn with_default_download_dir(download_dir: PathBuf) -> Self {
        Self {
            download_dir,
            wifi_port: 8765,
            wifi_auto_start: true,
            mdns_enabled: true,
            theme: ThemePreference::default(),
            auto_convert_heic: true,
        }
    }
}

/// Resolves a sensible default Windows download directory (`%USERPROFILE%\Downloads\BanDrop`).
#[must_use]
pub fn default_download_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home).join("Downloads").join("BanDrop");
    }
    std::env::temp_dir().join("BanDrop")
}

/// Resolves the local app configuration directory (`%LOCALAPPDATA%\BanDrop`).
#[must_use]
pub fn default_data_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("BanDrop");
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home).join(".bandrop");
    }
    std::env::temp_dir().join("BanDropData")
}

/// Persists `AppSettings` and terminal `TransferRecord` history locally using atomic renames.
#[derive(Debug, Clone)]
pub struct LocalStore {
    settings_path: PathBuf,
    history_path: PathBuf,
}

impl LocalStore {
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            settings_path: data_dir.join("settings.json"),
            history_path: data_dir.join("history.json"),
        }
    }

    pub async fn load_settings(&self, fallback_download_dir: PathBuf) -> AppSettings {
        match fs::read(&self.settings_path).await {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| AppSettings::with_default_download_dir(fallback_download_dir)),
            Err(_) => AppSettings::with_default_download_dir(fallback_download_dir),
        }
    }

    pub async fn save_settings(&self, settings: &AppSettings) -> Result<(), AppError> {
        write_json_atomic(&self.settings_path, settings).await
    }

    pub async fn load_history(&self) -> Vec<TransferRecord> {
        match fs::read(&self.history_path).await {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }

    pub async fn save_history(&self, records: &[TransferRecord]) -> Result<(), AppError> {
        let mut terminal: Vec<&TransferRecord> = records
            .iter()
            .filter(|record| record.status.is_terminal())
            .collect();
        terminal.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
        terminal.truncate(MAX_HISTORY_RECORDS);
        write_json_atomic(&self.history_path, &terminal).await
    }
}

async fn write_json_atomic<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::from_io_error(&e))?;
    }

    let payload =
        serde_json::to_vec_pretty(value).map_err(|e| AppError::Internal(e.to_string()))?;

    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp_path = PathBuf::from(tmp_os);

    fs::write(&tmp_path, &payload)
        .await
        .map_err(|e| AppError::from_io_error(&e))?;
    fs::rename(&tmp_path, path)
        .await
        .map_err(|e| AppError::from_io_error(&e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::state::{TransferStatus, TransferTransport};

    #[tokio::test]
    async fn persists_and_reloads_settings_and_history_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::new(dir.path());

        let fallback = dir.path().join("Downloads");
        let loaded_default = store.load_settings(fallback.clone()).await;
        assert_eq!(loaded_default.download_dir, fallback);
        assert_eq!(loaded_default.wifi_port, 8765);
        assert!(loaded_default.auto_convert_heic);

        let updated = AppSettings {
            download_dir: dir.path().join("Custom"),
            wifi_port: 9090,
            wifi_auto_start: false,
            mdns_enabled: false,
            theme: ThemePreference::Dark,
            auto_convert_heic: false,
        };
        store.save_settings(&updated).await.unwrap();
        assert_eq!(store.load_settings(fallback).await, updated);

        let mut active = TransferRecord::new(
            "t-active".to_string(),
            TransferTransport::Usb,
            "usb-1".to_string(),
            "My iPhone".to_string(),
            "photo.jpg".to_string(),
            Some(1024),
            TransferStatus::Active,
        );
        active.updated_at_ms = 100;

        let mut done = TransferRecord::new(
            "t-done".to_string(),
            TransferTransport::Wifi,
            "wifi-1".to_string(),
            "Safari iPhone".to_string(),
            "clip.mov".to_string(),
            Some(2048),
            TransferStatus::Queued,
        );
        done.transition_to(TransferStatus::Active, None).unwrap();
        done.transition_to(TransferStatus::Completed, None).unwrap();
        done.updated_at_ms = 200;

        store.save_history(&[active, done.clone()]).await.unwrap();
        let history = store.load_history().await;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, done.id);
    }

    #[tokio::test]
    async fn deserializes_legacy_settings_without_theme_field() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::new(dir.path());
        let legacy_json = r#"{
            "downloadDir": "C:\\Users\\Test\\Downloads\\BanDrop",
            "wifiPort": 8765,
            "wifiAutoStart": true,
            "mdnsEnabled": true
        }"#;
        std::fs::write(dir.path().join("settings.json"), legacy_json).unwrap();

        let loaded = store.load_settings(dir.path().join("Fallback")).await;
        assert_eq!(loaded.theme, ThemePreference::Light);
        assert!(loaded.auto_convert_heic);
        assert_eq!(
            loaded.download_dir,
            PathBuf::from(r"C:\Users\Test\Downloads\BanDrop")
        );
    }
}
