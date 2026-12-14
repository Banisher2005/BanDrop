use crate::error::{AppError, UiError};
use crate::security::path_guard::AfcScope;
use crate::storage::history::{AppSettings, LocalStore};
use crate::transfer::manager::TransferManager;
use crate::transfer::state::TransferRecord;
use crate::usb::afc_browser::{
    browse_afc_directory, enqueue_afc_download, list_shared_apps, AfcEntry, SharedApp,
};
use crate::usb::discovery::{
    DeviceConnectionType, DeviceTrustState, UnifiedDevice, UsbDeviceManager,
};
use crate::wifi::server::{WifiServerController, WifiServerStatus};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;
use tokio::sync::RwLock;

/// Shared backend state wired into Tauri commands.
pub struct AppState {
    pub store: LocalStore,
    pub settings: Arc<RwLock<AppSettings>>,
    pub download_dir: Arc<RwLock<PathBuf>>,
    pub transfer_manager: TransferManager,
    pub wifi_controller: Arc<WifiServerController>,
    pub usb_manager: Arc<UsbDeviceManager>,
}

#[tauri::command]
pub async fn list_devices(state: State<'_, AppState>) -> Result<Vec<UnifiedDevice>, UiError> {
    let mut devices = state.usb_manager.list_usb_devices().await;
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

    let mut queued = Vec::with_capacity(remote_paths.len());
    for remote in remote_paths {
        let rec = enqueue_afc_download(
            state.usb_manager.clone(),
            state.transfer_manager.clone(),
            device_id.clone(),
            device_name.clone(),
            scope.clone(),
            &remote,
            target_dir.clone(),
        )
        .await
        .map_err(UiError::from)?;
        queued.push(rec);
    }

    Ok(queued)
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

    state
        .store
        .save_settings(&settings)
        .await
        .map_err(UiError::from)?;

    *state.download_dir.write().await = settings.download_dir.clone();
    *state.settings.write().await = settings.clone();
    Ok(settings)
}
