use crate::error::{AppError, USB_DRIVER_HELP_URL};
use crate::usb::error_map::{map_idevice_error, map_rusbmux_error};
use crate::usb::pairing::{
    pair_device_interactive, probe_unpaired_device_metadata, verify_pairing_session,
    LockdownDeviceMetadata, PairingStore,
};
use futures_util::StreamExt;
use idevice::pairing_file::PairingFile;
use idevice::provider::IdeviceProvider;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection};
use rusbmux::device::{usb::UsbDevice, Device as RusbmuxDevice};
use rusbmux::provider::RusbmuxProvider;
use rusbmux::usb_backend::{UsbBackend, DEFAULT_BACKEND};
use rusbmux::watcher::{watch_usb, UsbEvent};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tracing::{info, warn};

const CLIENT_LABEL: &str = "BanDrop";
const DEVICE_CACHE_TTL: Duration = Duration::from_secs(15);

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
    pub model_name: Option<String>,
    pub ios_version: Option<String>,
    pub battery_percent: Option<u8>,
    pub battery_charging: Option<bool>,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
}

impl UnifiedDevice {
    #[must_use]
    fn from_usb_metadata(
        id: String,
        udid: String,
        fallback_name: &str,
        trust_state: DeviceTrustState,
        detail: &str,
        meta: LockdownDeviceMetadata,
    ) -> Self {
        Self {
            id,
            name: meta.name.unwrap_or_else(|| fallback_name.to_string()),
            connection_type: DeviceConnectionType::Usb,
            trust_state,
            udid: Some(udid),
            help_url: None,
            detail: Some(detail.to_string()),
            model_name: meta.model_name,
            ios_version: meta.ios_version,
            battery_percent: meta.battery_percent,
            battery_charging: meta.battery_charging,
            total_bytes: meta.total_bytes,
            free_bytes: meta.free_bytes,
        }
    }
}

#[derive(Debug, Clone)]
struct CachedDeviceInfo {
    device: UnifiedDevice,
    cached_at: Instant,
}

/// Short-lived TTL cache for verified USB device trust & metadata snapshots.
///
/// Prevents repeated `lockdownd` TLS `StartSession` handshakes on every poll tick while
/// still allowing instant attach/detach updates from `usbmuxd` (`get_devices`) and immediate
/// re-probing when untrusted, locked, expired, or explicitly force-refreshed.
#[derive(Debug, Default)]
struct DeviceMetadataCache {
    entries: HashMap<String, CachedDeviceInfo>,
}

impl DeviceMetadataCache {
    fn get_fresh(&self, udid: &str, force_refresh: bool, ttl: Duration) -> Option<UnifiedDevice> {
        if force_refresh {
            return None;
        }
        let entry = self.entries.get(udid)?;
        if entry.device.trust_state != DeviceTrustState::Trusted {
            return None;
        }
        if entry.cached_at.elapsed() >= ttl {
            return None;
        }
        Some(entry.device.clone())
    }

    fn upsert(&mut self, udid: String, device: UnifiedDevice) {
        if device.trust_state == DeviceTrustState::Trusted {
            self.entries.insert(
                udid,
                CachedDeviceInfo {
                    device,
                    cached_at: Instant::now(),
                },
            );
        } else {
            self.entries.remove(&udid);
        }
    }

    fn invalidate(&mut self, udid: &str) {
        self.entries.remove(udid);
    }

    fn retain_attached(&mut self, attached_udids: &HashSet<String>) {
        self.entries.retain(|udid, _| attached_udids.contains(udid));
    }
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
    metadata_cache: Arc<Mutex<DeviceMetadataCache>>,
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
            metadata_cache: Arc::new(Mutex::new(DeviceMetadataCache::default())),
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
        let cache = self.metadata_cache.clone();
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
                            cache.lock().await.invalidate(&udid);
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
                                cache.lock().await.invalidate(&managed.udid);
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
    ///
    /// Verified `Trusted` metadata is served from a 15-second TTL cache unless
    /// `force_refresh` is `true`, avoiding repeated `lockdownd` TLS handshakes while
    /// keeping attach/detach detection immediate.
    pub async fn list_usb_devices(&self, force_refresh: bool) -> Vec<UnifiedDevice> {
        self.ensure_watcher_started().await;

        if is_usbmuxd_tcp_listening().await {
            return self.list_via_usbmuxd(force_refresh).await;
        }

        // Refresh device metadata/trust state for embedded rusbmux devices.
        let keys: Vec<String> = {
            let guard = self.rusbmux_devices.lock().await;
            guard.keys().cloned().collect()
        };

        let mut results = Vec::new();
        for key in keys {
            if let Some(dev) = self.inspect_rusbmux_device(&key, force_refresh).await {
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
                model_name: None,
                ios_version: None,
                battery_percent: None,
                battery_charging: None,
                total_bytes: None,
                free_bytes: None,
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

        self.metadata_cache.lock().await.invalidate(udid);

        if is_usbmuxd_tcp_listening().await {
            let mut conn = UsbmuxdConnection::default()
                .await
                .map_err(|e| map_idevice_error(&e))?;
            let dev = conn
                .get_device(udid)
                .await
                .map_err(|e| map_idevice_error(&e))?;
            let provider = dev.to_provider(UsbmuxdAddr::default(), CLIENT_LABEL);

            if let Ok(pairing) = conn.get_pair_record(udid).await {
                let (meta, trusted) = verify_pairing_session(&provider, &pairing).await?;
                if trusted {
                    let _ = self.pairing_store.save(udid, pairing).await;
                    let unified = UnifiedDevice::from_usb_metadata(
                        device_id.to_string(),
                        udid.to_string(),
                        "iPhone (USB)",
                        DeviceTrustState::Trusted,
                        "usbmuxd (127.0.0.1:27015)",
                        meta,
                    );
                    self.metadata_cache
                        .lock()
                        .await
                        .upsert(udid.to_string(), unified.clone());
                    return Ok(unified);
                }
            }

            if let Some(cached_pairing) = self.pairing_store.load(udid).await {
                if let Ok((meta, true)) = verify_pairing_session(&provider, &cached_pairing).await {
                    save_pair_record_to_usbmuxd(&mut conn, udid, &cached_pairing).await;
                    let unified = UnifiedDevice::from_usb_metadata(
                        device_id.to_string(),
                        udid.to_string(),
                        "iPhone (USB)",
                        DeviceTrustState::Trusted,
                        "usbmuxd (127.0.0.1:27015)",
                        meta,
                    );
                    self.metadata_cache
                        .lock()
                        .await
                        .upsert(udid.to_string(), unified.clone());
                    return Ok(unified);
                }
            }

            let buid = conn.get_buid().await.map_err(|e| map_idevice_error(&e))?;
            let pairing = pair_device_interactive(&provider, &buid).await?;
            // Persist pairing record to BOTH usbmuxd (so UsbmuxdProvider can read it immediately)
            // and BanDrop's local PairingStore.
            save_pair_record_to_usbmuxd(&mut conn, udid, &pairing).await;
            self.pairing_store.save(udid, pairing.clone()).await?;

            let meta = match verify_pairing_session(&provider, &pairing).await {
                Ok((meta, _)) => meta,
                Err(_) => probe_unpaired_device_metadata(&provider)
                    .await
                    .unwrap_or_default(),
            };
            let unified = UnifiedDevice::from_usb_metadata(
                device_id.to_string(),
                udid.to_string(),
                "iPhone (USB)",
                DeviceTrustState::Trusted,
                "usbmuxd (127.0.0.1:27015)",
                meta,
            );
            self.metadata_cache
                .lock()
                .await
                .upsert(udid.to_string(), unified.clone());
            return Ok(unified);
        }

        let shared = {
            let guard = self.rusbmux_devices.lock().await;
            let managed = guard.get(device_id).ok_or(AppError::CableDisconnected)?;
            managed.device.shared()
        };

        let buid = self.get_system_buid().await?;
        let mut provider = RusbmuxProvider::new_from(shared, CLIENT_LABEL, Some(buid.clone()));
        if let Some(cached) = self.pairing_store.load(udid).await {
            if let Ok((meta, true)) = verify_pairing_session(&provider, &cached).await {
                provider.set_pairing_file(cached);
                let unified = UnifiedDevice::from_usb_metadata(
                    device_id.to_string(),
                    udid.to_string(),
                    "iPhone (USB)",
                    DeviceTrustState::Trusted,
                    "Embedded rusbmux (WinUSB)",
                    meta,
                );
                self.update_rusbmux_meta(
                    device_id,
                    unified.name.clone(),
                    DeviceTrustState::Trusted,
                )
                .await;
                self.metadata_cache
                    .lock()
                    .await
                    .upsert(udid.to_string(), unified.clone());
                return Ok(unified);
            }
        }

        let pairing = pair_device_interactive(&provider, &buid).await?;
        self.pairing_store.save(udid, pairing.clone()).await?;
        provider.set_pairing_file(pairing.clone());
        let meta = match verify_pairing_session(&provider, &pairing).await {
            Ok((meta, _)) => meta,
            Err(_) => probe_unpaired_device_metadata(&provider)
                .await
                .unwrap_or_default(),
        };
        let unified = UnifiedDevice::from_usb_metadata(
            device_id.to_string(),
            udid.to_string(),
            "iPhone (USB)",
            DeviceTrustState::Trusted,
            "Embedded rusbmux (WinUSB)",
            meta,
        );
        self.update_rusbmux_meta(device_id, unified.name.clone(), DeviceTrustState::Trusted)
            .await;
        self.metadata_cache
            .lock()
            .await
            .upsert(udid.to_string(), unified.clone());

        Ok(unified)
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
                dev.to_provider(UsbmuxdAddr::default(), CLIENT_LABEL),
            ));
        }

        let shared = {
            let guard = self.rusbmux_devices.lock().await;
            let managed = guard.get(device_id).ok_or(AppError::CableDisconnected)?;
            managed.device.shared()
        };

        let buid = self.get_system_buid().await?;
        let mut provider = RusbmuxProvider::new_from(shared, CLIENT_LABEL, Some(buid));
        let pairing = self
            .pairing_store
            .load(udid)
            .await
            .ok_or(AppError::TrustNotGranted)?;
        provider.set_pairing_file(pairing);
        Ok(Box::new(provider))
    }

    async fn list_via_usbmuxd(&self, force_refresh: bool) -> Vec<UnifiedDevice> {
        let Ok(mut conn) = UsbmuxdConnection::default().await else {
            return Vec::new();
        };
        let Ok(devices) = conn.get_devices().await else {
            return Vec::new();
        };

        let usb_devices: Vec<_> = devices
            .into_iter()
            .filter(|dev| dev.connection_type == Connection::Usb)
            .collect();

        let attached_udids: HashSet<String> =
            usb_devices.iter().map(|dev| dev.udid.clone()).collect();
        self.metadata_cache
            .lock()
            .await
            .retain_attached(&attached_udids);

        let mut list = Vec::with_capacity(usb_devices.len());
        for dev in usb_devices {
            if let Some(cached) = self.metadata_cache.lock().await.get_fresh(
                &dev.udid,
                force_refresh,
                DEVICE_CACHE_TTL,
            ) {
                list.push(cached);
                continue;
            }

            let provider = dev.to_provider(UsbmuxdAddr::default(), CLIENT_LABEL);
            let from_usbmuxd = conn.get_pair_record(&dev.udid).await.ok();
            let came_from_local_store = from_usbmuxd.is_none();
            let cached_opt = match from_usbmuxd {
                Some(pair) => Some(pair),
                None => self.pairing_store.load(&dev.udid).await,
            };

            let (meta, trust_state, fallback_name) = match cached_opt {
                Some(pairing) => match verify_pairing_session(&provider, &pairing).await {
                    Ok((meta, true)) => {
                        if came_from_local_store {
                            save_pair_record_to_usbmuxd(&mut conn, &dev.udid, &pairing).await;
                        }
                        let _ = self.pairing_store.save(&dev.udid, pairing).await;
                        (meta, DeviceTrustState::Trusted, "iPhone (USB)")
                    }
                    Ok((meta, false)) => (meta, DeviceTrustState::TrustRequired, "iPhone (USB)"),
                    Err(AppError::DeviceLocked) => (
                        LockdownDeviceMetadata::default(),
                        DeviceTrustState::Locked,
                        "iPhone (Locked)",
                    ),
                    Err(_) => (
                        LockdownDeviceMetadata::default(),
                        DeviceTrustState::TrustRequired,
                        "iPhone (USB)",
                    ),
                },
                None => {
                    let meta = probe_unpaired_device_metadata(&provider)
                        .await
                        .unwrap_or_default();
                    (meta, DeviceTrustState::TrustRequired, "iPhone (USB)")
                }
            };

            let unified = UnifiedDevice::from_usb_metadata(
                format!("usb:{}", dev.udid),
                dev.udid.clone(),
                fallback_name,
                trust_state,
                "usbmuxd (127.0.0.1:27015)",
                meta,
            );
            self.metadata_cache
                .lock()
                .await
                .upsert(dev.udid, unified.clone());
            list.push(unified);
        }
        list
    }

    async fn inspect_rusbmux_device(
        &self,
        key: &str,
        force_refresh: bool,
    ) -> Option<UnifiedDevice> {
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

        if let Some(cached) =
            self.metadata_cache
                .lock()
                .await
                .get_fresh(&udid, force_refresh, DEVICE_CACHE_TTL)
        {
            return Some(cached);
        }

        let buid = self.get_system_buid().await.ok()?;
        let provider = RusbmuxProvider::new_from(shared, CLIENT_LABEL, Some(buid));

        let (meta, trust_state) = if let Some(pairing) = self.pairing_store.load(&udid).await {
            match verify_pairing_session(&provider, &pairing).await {
                Ok((meta, true)) => (meta, DeviceTrustState::Trusted),
                Ok((meta, false)) => (meta, DeviceTrustState::TrustRequired),
                Err(AppError::DeviceLocked) => {
                    (LockdownDeviceMetadata::default(), DeviceTrustState::Locked)
                }
                Err(_) => (LockdownDeviceMetadata::default(), cached_trust),
            }
        } else {
            let meta = probe_unpaired_device_metadata(&provider)
                .await
                .unwrap_or_default();
            (meta, DeviceTrustState::TrustRequired)
        };

        let unified = UnifiedDevice::from_usb_metadata(
            key.to_string(),
            udid.clone(),
            &cached_name,
            trust_state,
            "Embedded rusbmux (WinUSB)",
            meta,
        );
        self.update_rusbmux_meta(key, unified.name.clone(), trust_state)
            .await;
        self.metadata_cache
            .lock()
            .await
            .upsert(udid, unified.clone());
        Some(unified)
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

async fn save_pair_record_to_usbmuxd(
    conn: &mut UsbmuxdConnection,
    udid: &str,
    pairing: &PairingFile,
) {
    let Ok(xml) = pairing.clone().serialize() else {
        warn!("failed to serialize pairing record for usbmuxd");
        return;
    };

    if conn.save_pair_record(udid, xml.clone()).await.is_ok() {
        return;
    }

    // Retry once on a fresh connection in case the prior usbmuxd socket closed while
    // waiting for the user to tap "Trust This Computer" on the iPhone.
    if let Ok(mut fresh_conn) = UsbmuxdConnection::default().await {
        if let Err(err) = fresh_conn.save_pair_record(udid, xml).await {
            warn!("usbmuxd SavePairRecord failed: {err}");
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_device(udid: &str, trust_state: DeviceTrustState) -> UnifiedDevice {
        UnifiedDevice {
            id: format!("usb:{udid}"),
            name: "Alex's iPhone".to_string(),
            connection_type: DeviceConnectionType::Usb,
            trust_state,
            udid: Some(udid.to_string()),
            help_url: None,
            detail: Some("usbmuxd (127.0.0.1:27015)".to_string()),
            model_name: Some("iPhone 15 Pro".to_string()),
            ios_version: Some("18.2".to_string()),
            battery_percent: Some(92),
            battery_charging: Some(true),
            total_bytes: Some(256_000_000_000),
            free_bytes: Some(120_000_000_000),
        }
    }

    #[test]
    fn metadata_cache_hits_trusted_bypasses_force_refresh_and_skips_untrusted() {
        let mut cache = DeviceMetadataCache::default();
        let trusted = sample_device("udid-1", DeviceTrustState::Trusted);
        cache.upsert("udid-1".to_string(), trusted.clone());

        // Within TTL and force_refresh=false -> cache hit
        assert_eq!(
            cache.get_fresh("udid-1", false, Duration::from_secs(15)),
            Some(trusted.clone())
        );

        // force_refresh=true -> bypasses cache
        assert_eq!(
            cache.get_fresh("udid-1", true, Duration::from_secs(15)),
            None
        );

        // Expired TTL -> cache miss
        assert_eq!(cache.get_fresh("udid-1", false, Duration::ZERO), None);

        // Untrusted / locked devices are never served from cache
        let locked = sample_device("udid-2", DeviceTrustState::Locked);
        cache.upsert("udid-2".to_string(), locked);
        assert_eq!(
            cache.get_fresh("udid-2", false, Duration::from_secs(15)),
            None
        );

        // Explicit invalidation (e.g. pair_device) clears the entry
        cache.invalidate("udid-1");
        assert_eq!(
            cache.get_fresh("udid-1", false, Duration::from_secs(15)),
            None
        );
    }

    #[test]
    fn metadata_cache_prunes_detached_devices_immediately() {
        let mut cache = DeviceMetadataCache::default();
        cache.upsert(
            "udid-keep".to_string(),
            sample_device("udid-keep", DeviceTrustState::Trusted),
        );
        cache.upsert(
            "udid-drop".to_string(),
            sample_device("udid-drop", DeviceTrustState::Trusted),
        );

        let mut attached = HashSet::new();
        attached.insert("udid-keep".to_string());
        cache.retain_attached(&attached);

        assert!(cache
            .get_fresh("udid-keep", false, Duration::from_secs(15))
            .is_some());
        assert!(cache
            .get_fresh("udid-drop", false, Duration::from_secs(15))
            .is_none());
    }

    #[test]
    fn unified_device_serializes_metadata_fields_in_camel_case() {
        let dev = sample_device("udid-1", DeviceTrustState::Trusted);
        let json = serde_json::to_value(&dev).unwrap();
        assert_eq!(json["modelName"], "iPhone 15 Pro");
        assert_eq!(json["iosVersion"], "18.2");
        assert_eq!(json["batteryPercent"], 92);
        assert_eq!(json["batteryCharging"], true);
        assert_eq!(json["totalBytes"], 256_000_000_000u64);
        assert_eq!(json["freeBytes"], 120_000_000_000u64);
    }
}
