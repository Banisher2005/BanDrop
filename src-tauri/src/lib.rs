pub mod commands;
pub mod error;
pub mod security;
pub mod storage;
pub mod transfer;
pub mod usb;
pub mod wifi;

use crate::commands::AppState;
use crate::storage::history::{default_data_dir, default_download_dir, LocalStore};
use crate::transfer::manager::TransferManager;
use crate::usb::discovery::UsbDeviceManager;
use crate::usb::pairing::PairingStore;
use crate::wifi::server::WifiServerController;
use std::sync::Arc;
use tauri::{Emitter, Manager};
use tokio::sync::RwLock;
use tracing::warn;

/// Initializes and runs the BanDrop Tauri desktop application.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| default_data_dir());
            let fallback_downloads = app
                .path()
                .download_dir()
                .map(|p| p.join("BanDrop"))
                .unwrap_or_else(|_| default_download_dir());

            let store = LocalStore::new(&data_dir);
            let pairing_store = PairingStore::new(&data_dir);

            let (settings, transfer_manager) = tauri::async_runtime::block_on(async {
                let settings = store.load_settings(fallback_downloads).await;
                let manager = TransferManager::new(store.clone()).await;
                (settings, manager)
            });

            let download_dir = Arc::new(RwLock::new(settings.download_dir.clone()));
            let settings_lock = Arc::new(RwLock::new(settings.clone()));
            let wifi_controller = Arc::new(WifiServerController::new(
                transfer_manager.clone(),
                download_dir.clone(),
            ));
            let usb_manager = Arc::new(UsbDeviceManager::new(pairing_store));

            let mut rx = transfer_manager.subscribe();
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(record) = rx.recv().await {
                    let _ = app_handle.emit("transfer-updated", record);
                }
            });

            let usb_boot = usb_manager.clone();
            let wifi_boot = wifi_controller.clone();
            let auto_wifi = settings.wifi_auto_start;
            let wifi_port = settings.wifi_port;
            let mdns_enabled = settings.mdns_enabled;
            tauri::async_runtime::spawn(async move {
                usb_boot.ensure_watcher_started().await;
                if auto_wifi {
                    if let Err(err) = wifi_boot.start(wifi_port, mdns_enabled).await {
                        warn!(error_code = %err.code(), "Wi-Fi server auto-start skipped");
                    }
                }
            });

            app.manage(AppState {
                store,
                settings: settings_lock,
                download_dir,
                transfer_manager,
                wifi_controller,
                usb_manager,
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_devices,
            commands::pair_usb_device,
            commands::list_usb_apps,
            commands::browse_afc,
            commands::browse_usb_photos,
            commands::enqueue_usb_downloads,
            commands::enqueue_usb_uploads,
            commands::start_wifi_server,
            commands::stop_wifi_server,
            commands::get_wifi_status,
            commands::respond_wifi_transfer,
            commands::list_transfers,
            commands::pause_transfer,
            commands::resume_transfer,
            commands::cancel_transfer,
            commands::clear_transfer_history,
            commands::get_settings,
            commands::update_settings,
            commands::reveal_in_explorer,
            commands::configure_wifi_firewall,
        ])
        .run(tauri::generate_context!())
        .expect("error while running BanDrop Tauri application");
}
