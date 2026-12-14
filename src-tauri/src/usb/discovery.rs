use crate::error::{AppError, USB_DRIVER_HELP_URL};
use crate::usb::error_map::{map_idevice_error, map_rusbmux_error};
use crate::usb::pairing::{
    pair_device_interactive, probe_unpaired_device_name, verify_pairing_session, PairingStore,
};
use futures_util::StreamExt;
use idevice::provider::IdeviceProvider;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection};
use rusbmux::device::{usb::UsbDevice, Device as RusbmuxDevice};
use rusbmux::provider::RusbmuxProvider;
use rusbmux::usb_backend::{UsbBackend, DEFAULT_BACKEND};
use rusbmux::watcher::{watch_usb, UsbEvent};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tracing::{info, warn};

/// Connection transport displayed in the unified device list.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DeviceConnectionType {
    Usb,
    Wifi,
}

/// Trust / driver / session readiness state for a discovered device.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DeviceTrustState {
    Trusted,
    TrustRequired,
    Locked,
    UsbDriverRequired,
    WifiReady,
}

/// Unified USB + Wi-Fi device DTO rendered in the desktop UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedDevice {
    pub id: String,
    pub name: String,
    pub connection_type: DeviceConnectionType,
    pub trust_state: DeviceTrustState,
    pub udid: Option<String>,
    pub help_url: Option<String>,
    pub detail: Option<String>,
}

struct ManagedRusbmuxDevice {
    device: UsbDevice,
    mux_id: u64,
    udid: String,
    name: String,
    trust_state: DeviceTrustState,
}

/// Coordinates USB iPhone discovery via embedded `rusbmux` (`nusb`/WinUSB) with
/// automatic fallback to an already-running `usbmuxd` TCP daemon (`127.0.0.1:27015`).
pub struct UsbDeviceManager {
    pairing_store: PairingStore,
    system_buid: Mutex<Option<String>>,
    rusbmux_devices: Arc<Mutex<HashMap<String, ManagedRusbmuxDevice>>>,
    driver_required: Arc<Mutex<bool>>,
    watcher_started: Mutex<bool>,
}

impl UsbDeviceManager {
    #[must_use]
    pub fn new(pairing_store: PairingStore) -> Self {
        Self {
            pairing_store,
            system_buid: Mutex::new(None),
            rusbmux_devices: Arc::new(Mutex::new(HashMap::new())),
            driver_required: Arc::new(Mutex::new(false)),
            watcher_started: Mutex::new(false),
        }
    }

    /// Starts the background `rusbmux` USB hotplug watcher if no external `usbmuxd` is listening.
    pub async fn ensure_watcher_started(&self) {
        let mut started = self.watcher_started.lock().await;
        if *started {
            return;
        }
        if is_usbmuxd_tcp_listening().await {
            info!("external usbmuxd detected on 127.0.0.1:27015; skipping embedded rusbmux USB watcher");
            *started = true;
            return;
        }

        *started = true;
        let devices = self.rusbmux_devices.clone();
        let driver_flag = self.driver_required.clone();

        tokio::spawn(async move {
            loop {
                if is_usbmuxd_tcp_listening().await {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    continue;
                }

                let mut stream = watch_usb(&DEFAULT_BACKEND);
                while let Some(event) = stream.next().await {
                    match event {
                        Ok(UsbEvent::Connected {
                            device: RusbmuxDevice::Usb(usb_dev),
                            id,
                        }) => {
                            *driver_flag.lock().await = false;
                            let udid = usb_dev
                                .udid()
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("mux-{id}"));
                            let device_key = format!("usb:{udid}");
                            let entry = ManagedRusbmuxDevice {
                                device: usb_dev,
                                mux_id: id,
                                udid,
                                name: "iPhone (USB)".to_string(),
                                trust_state: DeviceTrustState::TrustRequired,
                            };
                            devices.lock().await.insert(device_key, entry);
                            info!(mux_id = id, "USB iOS device attached via rusbmux");
                        }
                        Ok(UsbEvent::Connected { .. }) => {}
                        Ok(UsbEvent::Disconnected { id, .. }) => {
                            let removed = {
                                let mut guard = devices.lock().await;
                                let key_opt = guard
                                    .iter()
                                    .find(|(_, d)| d.mux_id == id)
                                    .map(|(k, _)| k.clone());
                                key_opt.and_then(|k| guard.remove(&k))
                            };
                            if let Some(mut managed) = removed {
                                let _ = managed.device.shutdown().await;
                                info!(mux_id = id, "USB iOS device detached");
                            }
                        }
                        Err(err) => {
                            let mapped = map_rusbmux_error(&err);
                            if matches!(mapped, AppError::UsbDriverRequired { .. }) {
                                *driver_flag.lock().await = true;
                                warn!("USB driver binding required for Apple USB device");
                            } else {
                                warn!(error_code = %mapped.code(), "USB hotplug warning");
                            }
                        }
                    }
                }

                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }

    /// Lists USB iPhones from `usbmuxd` (if running) or embedded `rusbmux`, surfacing
    /// a distinct `UsbDriverRequired` entry if Windows lacks a compatible driver.
    pub async fn list_usb_devices(&self) -> Vec<UnifiedDevice> {
        self.ensure_watcher_started().await;

        if is_usbmuxd_tcp_listening().await {
            return self.list_via_usbmuxd().await;
        }

        // Refresh device metadata/trust state for embedded rusbmux devices.
        let keys: Vec<String> = {
            let guard = self.rusbmux_devices.lock().await;
            guard.keys().cloned().collect()
        };

        let mut results = Vec::new();
        for key in keys {
            if let Some(dev) = self.inspect_rusbmux_device(&key).await {
                results.push(dev);
            }
        }

        // If an Apple USB device is present on the bus but rusbmux couldn't open it,
        // surface the distinct driver-required state instead of hiding it or throwing a generic error.
        let apple_usb_present = !DEFAULT_BACKEND.list_devices().await.is_empty();
        let driver_flag = *self.driver_required.lock().await;
        if results.is_empty() && (driver_flag || apple_usb_present) {
            results.push(UnifiedDevice {
                id: "usb:driver-required".to_string(),
                name: "iPhone (USB driver required)".to_string(),
                connection_type: DeviceConnectionType::Usb,
                trust_state: DeviceTrustState::UsbDriverRequired,
                udid: None,
                help_url: Some(USB_DRIVER_HELP_URL.to_string()),
                detail: Some(
                    "Install WinUSB on the Apple Mobile Device USB interface (Zadig) or use Wi-Fi transfer."
                        .to_string(),
                ),
            });
        } else if !apple_usb_present {
            *self.driver_required.lock().await = false;
        }

        results
    }

    /// Initiates or verifies `lockdownd` pairing/trust for a connected USB device.
    pub async fn pair_device(&self, device_id: &str) -> Result<UnifiedDevice, AppError> {
        if device_id == "usb:driver-required" {
            return Err(AppError::usb_driver_required());
        }

        let udid = device_id
            .strip_prefix("usb:")
            .ok_or(AppError::CableDisconnected)?;

        if is_usbmuxd_tcp_listening().await {
            let mut conn = UsbmuxdConnection::default()
                .await
                .map_err(|e| map_idevice_error(&e))?;
            let dev = conn
                .get_device(udid)
                .await
                .map_err(|e| map_idevice_error(&e))?;
            let provider = dev.to_provider(UsbmuxdAddr::default(), "PhoneBridge");
            if let Ok(pairing) = conn.get_pair_record(udid).await {
                let (name, trusted) = verify_pairing_session(&provider, &pairing).await?;
                if trusted {
                    let _ = self.pairing_store.save(udid, pairing).await;
                    return Ok(UnifiedDevice {
                        id: device_id.to_string(),
                        name: name.unwrap_or_else(|| "iPhone (USB)".to_string()),
                        connection_type: DeviceConnectionType::Usb,
                        trust_state: DeviceTrustState::Trusted,
                        udid: Some(udid.to_string()),
                        help_url: None,
                        detail: Some("usbmuxd (127.0.0.1:27015)".to_string()),
                    });
                }
            }
            let buid = conn.get_buid().await.map_err(|e| map_idevice_error(&e))?;
            let pairing = pair_device_interactive(&provider, &buid).await?;
            self.pairing_store.save(udid, pairing).await?;
            let refreshed = self.open_provider(device_id).await?;
            let name = probe_unpaired_device_name(refreshed.as_ref())
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| "iPhone (USB)".to_string());
            return Ok(UnifiedDevice {
                id: device_id.to_string(),
                name,
                connection_type: DeviceConnectionType::Usb,
                trust_state: DeviceTrustState::Trusted,
                udid: Some(udid.to_string()),
                help_url: None,
                detail: Some("usbmuxd (127.0.0.1:27015)".to_string()),
            });
        }

        let shared = {
            let guard = self.rusbmux_devices.lock().await;
            let managed = guard.get(device_id).ok_or(AppError::CableDisconnected)?;
            managed.device.shared()
        };

        let buid = self.get_system_buid().await?;
        let mut provider = RusbmuxProvider::new_from(shared, "PhoneBridge", Some(buid.clone()));
        if let Some(cached) = self.pairing_store.load(udid).await {
            if let Ok((name, true)) = verify_pairing_session(&provider, &cached).await {
                provider.set_pairing_file(cached);
                let final_name = name.unwrap_or_else(|| "iPhone (USB)".to_string());
                self.update_rusbmux_meta(device_id, final_name.clone(), DeviceTrustState::Trusted)
                    .await;
                return Ok(UnifiedDevice {
                    id: device_id.to_string(),
                    name: final_name,
                    connection_type: DeviceConnectionType::Usb,
                    trust_state: DeviceTrustState::Trusted,
                    udid: Some(udid.to_string()),
                    help_url: None,
                    detail: Some("Embedded rusbmux (WinUSB)".to_string()),
                });
            }
        }

        let pairing = pair_device_interactive(&provider, &buid).await?;
        self.pairing_store.save(udid, pairing.clone()).await?;
        provider.set_pairing_file(pairing);
        let name = probe_unpaired_device_name(&provider)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "iPhone (USB)".to_string());
        self.update_rusbmux_meta(device_id, name.clone(), DeviceTrustState::Trusted)
            .await;

        Ok(UnifiedDevice {
            id: device_id.to_string(),
            name,
            connection_type: DeviceConnectionType::Usb,
            trust_state: DeviceTrustState::Trusted,
            udid: Some(udid.to_string()),
            help_url: None,
            detail: Some("Embedded rusbmux (WinUSB)".to_string()),
        })
    }

    /// Creates an `IdeviceProvider` for `device_id` ready for AFC / HouseArrest / InstallationProxy.
    pub async fn open_provider(
        &self,
        device_id: &str,
    ) -> Result<Box<dyn IdeviceProvider>, AppError> {
        if device_id == "usb:driver-required" {
            return Err(AppError::usb_driver_required());
        }

        let udid = device_id
            .strip_prefix("usb:")
            .ok_or(AppError::CableDisconnected)?;

        if is_usbmuxd_tcp_listening().await {
            let mut conn = UsbmuxdConnection::default()
                .await
                .map_err(|e| map_idevice_error(&e))?;
            let dev = conn
                .get_device(udid)
                .await
                .map_err(|e| map_idevice_error(&e))?;
            return Ok(Box::new(
                dev.to_provider(UsbmuxdAddr::default(), "PhoneBridge"),
            ));
        }

        let shared = {
            let guard = self.rusbmux_devices.lock().await;
            let managed = guard.get(device_id).ok_or(AppError::CableDisconnected)?;
            managed.device.shared()
        };

        let buid = self.get_system_buid().await?;
        let mut provider = RusbmuxProvider::new_from(shared, "PhoneBridge", Some(buid));
        let pairing = self
            .pairing_store
            .load(udid)
            .await
            .ok_or(AppError::TrustNotGranted)?;
        provider.set_pairing_file(pairing);
        Ok(Box::new(provider))
    }

    async fn list_via_usbmuxd(&self) -> Vec<UnifiedDevice> {
        let Ok(mut conn) = UsbmuxdConnection::default().await else {
            return Vec::new();
        };
        let Ok(devices) = conn.get_devices().await else {
            return Vec::new();
        };

        let mut list = Vec::new();
        for dev in devices {
            if dev.connection_type != Connection::Usb {
                continue;
            }
            let provider = dev.to_provider(UsbmuxdAddr::default(), "PhoneBridge");
            let pair_opt = conn.get_pair_record(&dev.udid).await.ok();
            let cached_opt = if pair_opt.is_some() {
                pair_opt
            } else {
                self.pairing_store.load(&dev.udid).await
            };

            let (name, trust_state) = match cached_opt {
                Some(pairing) => match verify_pairing_session(&provider, &pairing).await {
                    Ok((name, true)) => {
                        let _ = self.pairing_store.save(&dev.udid, pairing).await;
                        (
                            name.unwrap_or_else(|| "iPhone (USB)".to_string()),
                            DeviceTrustState::Trusted,
                        )
                    }
                    Ok((name, false)) => (
                        name.unwrap_or_else(|| "iPhone (USB)".to_string()),
                        DeviceTrustState::TrustRequired,
                    ),
                    Err(AppError::DeviceLocked) => {
                        ("iPhone (Locked)".to_string(), DeviceTrustState::Locked)
                    }
                    Err(_) => ("iPhone (USB)".to_string(), DeviceTrustState::TrustRequired),
                },
                None => {
                    let name = probe_unpaired_device_name(&provider)
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "iPhone (USB)".to_string());
                    (name, DeviceTrustState::TrustRequired)
                }
            };

            list.push(UnifiedDevice {
                id: format!("usb:{}", dev.udid),
                name,
                connection_type: DeviceConnectionType::Usb,
                trust_state,
                udid: Some(dev.udid),
                help_url: None,
                detail: Some("usbmuxd (127.0.0.1:27015)".to_string()),
            });
        }
        list
    }

    async fn inspect_rusbmux_device(&self, key: &str) -> Option<UnifiedDevice> {
        let (shared, udid, cached_name, cached_trust) = {
            let guard = self.rusbmux_devices.lock().await;
            let managed = guard.get(key)?;
            (
                managed.device.shared(),
                managed.udid.clone(),
                managed.name.clone(),
                managed.trust_state,
            )
        };

        let buid = self.get_system_buid().await.ok()?;
        let provider = RusbmuxProvider::new_from(shared, "PhoneBridge", Some(buid));

        let (name, trust_state) = if let Some(pairing) = self.pairing_store.load(&udid).await {
            match verify_pairing_session(&provider, &pairing).await {
                Ok((name, true)) => (name.unwrap_or(cached_name), DeviceTrustState::Trusted),
                Ok((name, false)) => (name.unwrap_or(cached_name), DeviceTrustState::TrustRequired),
                Err(AppError::DeviceLocked) => (cached_name, DeviceTrustState::Locked),
                Err(_) => (cached_name, cached_trust),
            }
        } else {
            let name = probe_unpaired_device_name(&provider)
                .await
                .ok()
                .flatten()
                .unwrap_or(cached_name);
            (name, DeviceTrustState::TrustRequired)
        };

        self.update_rusbmux_meta(key, name.clone(), trust_state)
            .await;
        Some(UnifiedDevice {
            id: key.to_string(),
            name,
            connection_type: DeviceConnectionType::Usb,
            trust_state,
            udid: Some(udid),
            help_url: None,
            detail: Some("Embedded rusbmux (WinUSB)".to_string()),
        })
    }

    async fn update_rusbmux_meta(&self, key: &str, name: String, trust_state: DeviceTrustState) {
        let mut guard = self.rusbmux_devices.lock().await;
        if let Some(managed) = guard.get_mut(key) {
            managed.name = name;
            managed.trust_state = trust_state;
        }
    }

    async fn get_system_buid(&self) -> Result<String, AppError> {
        let mut guard = self.system_buid.lock().await;
        if let Some(buid) = guard.as_ref() {
            return Ok(buid.clone());
        }
        let buid = self.pairing_store.get_or_create_system_buid().await?;
        *guard = Some(buid.clone());
        Ok(buid)
    }
}

async fn is_usbmuxd_tcp_listening() -> bool {
    let addr = SocketAddr::V4(SocketAddrV4::new(
        Ipv4Addr::LOCALHOST,
        UsbmuxdAddr::DEFAULT_PORT,
    ));
    matches!(
        tokio::time::timeout(Duration::from_millis(120), TcpStream::connect(addr)).await,
        Ok(Ok(_))
    )
}
