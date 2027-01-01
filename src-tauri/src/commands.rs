use crate::error::{AppError, UiError};
use crate::media::{PreviewCache, PreviewResult};
use crate::security::path_guard::AfcScope;
use crate::storage::history::{AppSettings, LocalStore};
use crate::transfer::manager::TransferManager;
use crate::transfer::state::{TransferDirection, TransferRecord};
use crate::usb::afc_browser::{
    browse_afc_directory, browse_usb_photos as fetch_usb_photos,
    delete_usb_items as run_usb_delete, enqueue_afc_downloads, enqueue_afc_uploads,
    fetch_usb_preview, list_shared_apps, AfcEntry, SharedApp,
};
use crate::usb::discovery::{
    DeviceConnectionType, DeviceTrustState, UnifiedDevice, UsbDeviceManager,
};
use crate::usb::wpd_delete::UsbDeleteResult;
use crate::wifi::hotspot::open_hotspot_settings as launch_hotspot_settings;
use crate::wifi::server::{WifiServerController, WifiServerStatus};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;
use tokio::sync::RwLock;

/// Shared backend state wired into Tauri commands.
pub struct AppState {
    pub store: LocalStore,
    pub settings: Arc<RwLock<AppSettings>>,
    pub download_dir: Arc<RwLock<PathBuf>>,
    pub auto_convert_heic: Arc<RwLock<bool>>,
    pub preview_cache: Arc<PreviewCache>,
    pub transfer_manager: TransferManager,
    pub wifi_controller: Arc<WifiServerController>,
    pub usb_manager: Arc<UsbDeviceManager>,
}

#[tauri::command]
pub async fn list_devices(
    state: State<'_, AppState>,
    force_refresh: Option<bool>,
) -> Result<Vec<UnifiedDevice>, UiError> {
    let mut devices = state
        .usb_manager
        .list_usb_devices(force_refresh.unwrap_or(false))
        .await;
    let peers = state.wifi_controller.list_peers().await;

    for peer in peers {
        devices.push(UnifiedDevice {
            id: peer.id,
            name: peer.device_name,
            connection_type: DeviceConnectionType::Wifi,
            trust_state: DeviceTrustState::WifiReady,
            udid: None,
            help_url: None,
            detail: Some(format!("LAN {}", peer.remote_ip)),
            model_name: None,
            ios_version: None,
            battery_percent: None,
            battery_charging: None,
            total_bytes: None,
            free_bytes: None,
        });
    }

    Ok(devices)
}

#[tauri::command]
pub async fn pair_usb_device(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<UnifiedDevice, UiError> {
    state
        .usb_manager
        .pair_device(&device_id)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn list_usb_apps(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<Vec<SharedApp>, UiError> {
    let provider = state
        .usb_manager
        .open_provider(&device_id)
        .await
        .map_err(UiError::from)?;
    list_shared_apps(provider.as_ref())
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn browse_afc(
    state: State<'_, AppState>,
    device_id: String,
    scope: AfcScope,
    path: String,
) -> Result<Vec<AfcEntry>, UiError> {
    let provider = state
        .usb_manager
        .open_provider(&device_id)
        .await
        .map_err(UiError::from)?;
    browse_afc_directory(provider.as_ref(), &scope, &path)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn browse_usb_photos(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<Vec<AfcEntry>, UiError> {
    let provider = state
        .usb_manager
        .open_provider(&device_id)
        .await
        .map_err(UiError::from)?;
    fetch_usb_photos(provider.as_ref())
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn get_usb_preview(
    state: State<'_, AppState>,
    device_id: String,
    scope: AfcScope,
    remote_path: String,
    max_dimension: Option<u32>,
) -> Result<PreviewResult, UiError> {
    let max_dim = max_dimension.unwrap_or(280);
    fetch_usb_preview(
        state.usb_manager.clone(),
        state.preview_cache.clone(),
        &device_id,
        &scope,
        &remote_path,
        max_dim,
    )
    .await
    .map_err(UiError::from)
}

#[tauri::command]
pub async fn enqueue_usb_downloads(
    state: State<'_, AppState>,
    device_id: String,
    device_name: String,
    scope: AfcScope,
    remote_paths: Vec<String>,
    dest_dir: Option<String>,
) -> Result<Vec<TransferRecord>, UiError> {
    let target_dir = match dest_dir {
        Some(raw) if !raw.trim().is_empty() => PathBuf::from(raw.trim()),
        _ => state.download_dir.read().await.clone(),
    };

    if target_dir.as_os_str().is_empty() {
        return Err(UiError::from(AppError::UnsupportedPath));
    }

    enqueue_afc_downloads(
        state.usb_manager.clone(),
        state.transfer_manager.clone(),
        state.auto_convert_heic.clone(),
        device_id,
        device_name,
        scope,
        &remote_paths,
        target_dir,
    )
    .await
    .map_err(UiError::from)
}

#[tauri::command]
pub async fn enqueue_usb_uploads(
    state: State<'_, AppState>,
    device_id: String,
    device_name: String,
    bundle_id: String,
    target_dir: Option<String>,
    local_paths: Vec<String>,
) -> Result<Vec<TransferRecord>, UiError> {
    let paths: Vec<PathBuf> = local_paths
        .into_iter()
        .map(|raw| PathBuf::from(raw.trim()))
        .collect();

    enqueue_afc_uploads(
        state.usb_manager.clone(),
        state.transfer_manager.clone(),
        device_id,
        device_name,
        bundle_id,
        target_dir.as_deref(),
        paths,
    )
    .await
    .map_err(UiError::from)
}

#[tauri::command]
pub async fn delete_usb_items(
    state: State<'_, AppState>,
    device_id: String,
    scope: AfcScope,
    remote_paths: Vec<String>,
) -> Result<UsbDeleteResult, UiError> {
    run_usb_delete(state.usb_manager.clone(), &device_id, &scope, &remote_paths)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn start_wifi_server(
    state: State<'_, AppState>,
    port: Option<u16>,
) -> Result<WifiServerStatus, UiError> {
    let settings = state.settings.read().await.clone();
    let effective_port = port.unwrap_or(settings.wifi_port);
    state
        .wifi_controller
        .start(effective_port, settings.mdns_enabled)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn stop_wifi_server(state: State<'_, AppState>) -> Result<WifiServerStatus, UiError> {
    Ok(state.wifi_controller.stop().await)
}

#[tauri::command]
pub async fn get_wifi_status(state: State<'_, AppState>) -> Result<WifiServerStatus, UiError> {
    Ok(state.wifi_controller.status().await)
}

#[tauri::command]
pub async fn select_wifi_address(
    state: State<'_, AppState>,
    ip: String,
) -> Result<WifiServerStatus, UiError> {
    state
        .wifi_controller
        .select_address(&ip)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn start_pc_hotspot(state: State<'_, AppState>) -> Result<WifiServerStatus, UiError> {
    let settings = state.settings.read().await.clone();
    state
        .wifi_controller
        .start_pc_hotspot(settings.wifi_port, settings.mdns_enabled)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn stop_pc_hotspot(state: State<'_, AppState>) -> Result<WifiServerStatus, UiError> {
    state
        .wifi_controller
        .stop_pc_hotspot()
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn open_hotspot_settings() -> Result<(), UiError> {
    launch_hotspot_settings().map_err(UiError::from)
}

#[tauri::command]
pub async fn respond_wifi_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
    accept: bool,
) -> Result<TransferRecord, UiError> {
    state
        .transfer_manager
        .respond_wifi_request(&transfer_id, accept)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn list_transfers(state: State<'_, AppState>) -> Result<Vec<TransferRecord>, UiError> {
    Ok(state.transfer_manager.list_transfers().await)
}

#[tauri::command]
pub async fn pause_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<TransferRecord, UiError> {
    state
        .transfer_manager
        .pause_transfer(&transfer_id)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn resume_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<TransferRecord, UiError> {
    state
        .transfer_manager
        .resume_transfer(&transfer_id)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn cancel_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<TransferRecord, UiError> {
    state
        .transfer_manager
        .cancel_transfer(&transfer_id)
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn clear_transfer_history(state: State<'_, AppState>) -> Result<(), UiError> {
    state
        .transfer_manager
        .clear_history()
        .await
        .map_err(UiError::from)
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, UiError> {
    Ok(state.settings.read().await.clone())
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, UiError> {
    if settings.download_dir.as_os_str().is_empty() {
        return Err(UiError::from(AppError::UnsupportedPath));
    }

    let previous = state.settings.read().await.clone();
    let wifi_config_changed =
        previous.wifi_port != settings.wifi_port || previous.mdns_enabled != settings.mdns_enabled;

    state
        .store
        .save_settings(&settings)
        .await
        .map_err(UiError::from)?;

    *state.download_dir.write().await = settings.download_dir.clone();
    *state.auto_convert_heic.write().await = settings.auto_convert_heic;
    *state.settings.write().await = settings.clone();

    if wifi_config_changed && state.wifi_controller.status().await.running {
        state.wifi_controller.stop().await;
        state
            .wifi_controller
            .start(settings.wifi_port, settings.mdns_enabled)
            .await
            .map_err(UiError::from)?;
    }

    Ok(settings)
}

#[tauri::command]
pub async fn reveal_in_explorer(state: State<'_, AppState>, path: String) -> Result<(), UiError> {
    let download_dir = state.download_dir.read().await.clone();
    let trimmed = path.trim();
    if !trimmed.is_empty() && Path::new(trimmed) == download_dir.as_path() && !download_dir.exists()
    {
        tokio::fs::create_dir_all(&download_dir)
            .await
            .map_err(|e| UiError::from(AppError::from_io_error(&e)))?;
    }

    let transfers = state.transfer_manager.list_transfers().await;
    let (clean_path, is_file) =
        validate_reveal_path(&path, &download_dir, &transfers).map_err(UiError::from)?;

    launch_explorer(&clean_path, is_file).map_err(UiError::from)
}

#[tauri::command]
pub async fn configure_wifi_firewall() -> Result<(), UiError> {
    apply_windows_firewall_rules().map_err(UiError::from)
}

#[cfg(target_os = "windows")]
fn apply_windows_firewall_rules() -> Result<(), AppError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let exe = std::env::current_exe().map_err(|e| AppError::from_io_error(&e))?;
    let exe_str = strip_windows_verbatim_prefix(&exe);
    if exe_str.contains('"') || exe_str.contains('&') || exe_str.contains('|') {
        return Err(AppError::UnsupportedPath);
    }

    let ps_exe = exe_str.replace('\'', "''");
    let script = format!(
        "$p = '{ps_exe}'; \
         $cmd = 'netsh advfirewall firewall delete rule name=\"BanDrop Local Wi-Fi\" & ' + \
                'netsh advfirewall firewall delete rule name=\"BanDrop Local Wi-Fi (mDNS)\" & ' + \
                'netsh advfirewall firewall add rule name=\"BanDrop Local Wi-Fi\" dir=in action=allow program=\"' + $p + '\" enable=yes profile=private,public,domain protocol=TCP & ' + \
                'netsh advfirewall firewall add rule name=\"BanDrop Local Wi-Fi (mDNS)\" dir=in action=allow program=\"' + $p + '\" enable=yes profile=private,public,domain protocol=UDP'; \
         $proc = Start-Process -FilePath \"$env:SystemRoot\\System32\\cmd.exe\" -ArgumentList \"/C $cmd\" -Verb RunAs -WindowStyle Hidden -Wait -PassThru; \
         exit $proc.ExitCode"
    );

    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| AppError::from_io_error(&e))?;

    if status.success() {
        Ok(())
    } else {
        Err(AppError::WifiFirewallBlocked)
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_windows_firewall_rules() -> Result<(), AppError> {
    Ok(())
}

/// Validates that `raw_path` exists on disk AND strictly matches either the configured
/// `download_dir` or a known incoming (`Receive`) transfer `dest_path`.
fn validate_reveal_path(
    raw_path: &str,
    download_dir: &Path,
    transfers: &[TransferRecord],
) -> Result<(String, bool), AppError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::UnsupportedPath);
    }

    let candidate = PathBuf::from(trimmed);
    if !candidate.exists() {
        return Err(AppError::UnsupportedPath);
    }

    let canonical = std::fs::canonicalize(&candidate).map_err(|e| AppError::from_io_error(&e))?;

    let matches_download_dir =
        std::fs::canonicalize(download_dir).is_ok_and(|dir_canon| dir_canon == canonical);

    let matches_transfer = matches_download_dir
        || transfers.iter().any(|rec| {
            rec.direction == TransferDirection::Receive
                && rec.dest_path.as_deref().is_some_and(|dest| {
                    std::fs::canonicalize(dest).is_ok_and(|dest_canon| dest_canon == canonical)
                })
        });

    if !matches_transfer {
        return Err(AppError::UnsupportedPath);
    }

    let is_file = canonical.is_file();
    let display_path = strip_windows_verbatim_prefix(&canonical);
    Ok((display_path, is_file))
}

fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        raw.into_owned()
    }
}

#[cfg(target_os = "windows")]
fn launch_explorer(path: &str, is_file: bool) -> Result<(), AppError> {
    let mut cmd = std::process::Command::new("explorer");
    if is_file {
        cmd.arg(format!("/select,{path}"));
    } else {
        cmd.arg(path);
    }
    cmd.spawn().map_err(|e| AppError::from_io_error(&e))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn launch_explorer(_path: &str, _is_file: bool) -> Result<(), AppError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::state::{TransferStatus, TransferTransport};

    #[test]
    fn reveal_path_allows_configured_download_dir_and_known_receive_transfer_only() {
        let dir = tempfile::tempdir().unwrap();
        let download_dir = dir.path().join("BanDrop");
        std::fs::create_dir_all(&download_dir).unwrap();

        let known_file = download_dir.join("photo.jpg");
        std::fs::write(&known_file, b"img").unwrap();

        let unknown_file = dir.path().join("other.txt");
        std::fs::write(&unknown_file, b"secret").unwrap();

        let mut recv_rec = TransferRecord::new(
            "t1".to_string(),
            TransferTransport::Usb,
            "usb:1".to_string(),
            "iPhone".to_string(),
            "photo.jpg".to_string(),
            Some(3),
            TransferStatus::Completed,
        );
        recv_rec.dest_path = Some(known_file.to_string_lossy().into_owned());

        let mut send_rec = TransferRecord::new_with_direction(
            "t2".to_string(),
            TransferTransport::Usb,
            TransferDirection::Send,
            "usb:1".to_string(),
            "iPhone".to_string(),
            "other.txt".to_string(),
            Some(6),
            TransferStatus::Completed,
        );
        send_rec.dest_path = Some(unknown_file.to_string_lossy().into_owned());

        let transfers = vec![recv_rec, send_rec];

        // Configured download_dir allowed (is_file = false)
        let (dl_path, is_file) =
            validate_reveal_path(&download_dir.to_string_lossy(), &download_dir, &transfers)
                .unwrap();
        assert!(!is_file);
        assert!(!dl_path.starts_with(r"\\?\"));

        // Known received transfer dest_path allowed (is_file = true)
        let (file_path, is_file) =
            validate_reveal_path(&known_file.to_string_lossy(), &download_dir, &transfers).unwrap();
        assert!(is_file);
        assert!(!file_path.starts_with(r"\\?\"));

        // Arbitrary existing file (even if referenced by a Send transfer) is rejected
        assert_eq!(
            validate_reveal_path(&unknown_file.to_string_lossy(), &download_dir, &transfers),
            Err(AppError::UnsupportedPath)
        );

        // Empty or nonexistent paths rejected
        assert_eq!(
            validate_reveal_path("   ", &download_dir, &transfers),
            Err(AppError::UnsupportedPath)
        );
        assert_eq!(
            validate_reveal_path(
                &download_dir.join("missing.jpg").to_string_lossy(),
                &download_dir,
                &transfers
            ),
            Err(AppError::UnsupportedPath)
        );
    }
}
