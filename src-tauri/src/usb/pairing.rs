use crate::error::AppError;
use crate::usb::error_map::map_idevice_error;
use idevice::pairing_file::PairingFile;
use idevice::provider::IdeviceProvider;
use idevice::services::lockdown::LockdownClient;
use idevice::IdeviceService;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::fs;
use uuid::Uuid;

/// Stores and loads lockdownd pairing records locally under `<data_dir>/pairings/`.
#[derive(Debug, Clone)]
pub struct PairingStore {
    pairings_dir: PathBuf,
    system_buid_path: PathBuf,
}

impl PairingStore {
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            pairings_dir: data_dir.join("pairings"),
            system_buid_path: data_dir.join("system_buid.txt"),
        }
    }

    /// Returns a persistent host `SystemBUID` UUID for `lockdownd` pairing.
    pub async fn get_or_create_system_buid(&self) -> Result<String, AppError> {
        if let Ok(existing) = fs::read_to_string(&self.system_buid_path).await {
            let trimmed = existing.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }

        if let Some(parent) = self.system_buid_path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| AppError::from_io_error(&e))?;
        }
        let buid = Uuid::new_v4().to_string().to_uppercase();
        fs::write(&self.system_buid_path, buid.as_bytes())
            .await
            .map_err(|e| AppError::from_io_error(&e))?;
        Ok(buid)
    }

    pub async fn load(&self, udid: &str) -> Option<PairingFile> {
        let path = self.pairing_path(udid)?;
        let bytes = fs::read(path).await.ok()?;
        PairingFile::from_bytes(&bytes).ok()
    }

    pub async fn save(&self, udid: &str, pairing: PairingFile) -> Result<(), AppError> {
        let path = self.pairing_path(udid).ok_or(AppError::UnsupportedPath)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| AppError::from_io_error(&e))?;
        }
        let xml = pairing
            .serialize()
            .map_err(|e| AppError::Internal(format!("failed to serialize pairing record: {e}")))?;

        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);
        fs::write(&tmp_path, xml)
            .await
            .map_err(|e| AppError::from_io_error(&e))?;
        fs::rename(&tmp_path, &path)
            .await
            .map_err(|e| AppError::from_io_error(&e))?;
        Ok(())
    }

    fn pairing_path(&self, udid: &str) -> Option<PathBuf> {
        let valid = !udid.is_empty()
            && udid.len() <= 80
            && udid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        valid.then(|| self.pairings_dir.join(format!("{udid}.plist")))
    }
}

/// Device metadata queried from `lockdownd` during discovery or pairing verification.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LockdownDeviceMetadata {
    pub name: Option<String>,
    pub model_name: Option<String>,
    pub ios_version: Option<String>,
    pub battery_percent: Option<u8>,
    pub battery_charging: Option<bool>,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
}

/// Maps Apple `ProductType` hardware identifiers (e.g. `"iPhone13,2"`) to friendly marketing names.
#[must_use]
pub fn map_apple_product_type(product_type: &str) -> String {
    match product_type {
        // iPhone 8 / X / XR / XS
        "iPhone10,1" | "iPhone10,4" => "iPhone 8",
        "iPhone10,2" | "iPhone10,5" => "iPhone 8 Plus",
        "iPhone10,3" | "iPhone10,6" => "iPhone X",
        "iPhone11,2" => "iPhone XS",
        "iPhone11,4" | "iPhone11,6" => "iPhone XS Max",
        "iPhone11,8" => "iPhone XR",
        // iPhone 11 + SE 2
        "iPhone12,1" => "iPhone 11",
        "iPhone12,3" => "iPhone 11 Pro",
        "iPhone12,5" => "iPhone 11 Pro Max",
        "iPhone12,8" => "iPhone SE (2nd gen)",
        // iPhone 12
        "iPhone13,1" => "iPhone 12 mini",
        "iPhone13,2" => "iPhone 12",
        "iPhone13,3" => "iPhone 12 Pro",
        "iPhone13,4" => "iPhone 12 Pro Max",
        // iPhone 13 + SE 3
        "iPhone14,2" => "iPhone 13 Pro",
        "iPhone14,3" => "iPhone 13 Pro Max",
        "iPhone14,4" => "iPhone 13 mini",
        "iPhone14,5" => "iPhone 13",
        "iPhone14,6" => "iPhone SE (3rd gen)",
        // iPhone 14
        "iPhone14,7" => "iPhone 14",
        "iPhone14,8" => "iPhone 14 Plus",
        "iPhone15,2" => "iPhone 14 Pro",
        "iPhone15,3" => "iPhone 14 Pro Max",
        // iPhone 15
        "iPhone15,4" => "iPhone 15",
        "iPhone15,5" => "iPhone 15 Plus",
        "iPhone16,1" => "iPhone 15 Pro",
        "iPhone16,2" => "iPhone 15 Pro Max",
        // iPhone 16
        "iPhone17,1" => "iPhone 16 Pro",
        "iPhone17,2" => "iPhone 16 Pro Max",
        "iPhone17,3" => "iPhone 16",
        "iPhone17,4" => "iPhone 16 Plus",
        "iPhone17,5" => "iPhone 16e",
        // iPhone 17 / Air
        "iPhone18,1" => "iPhone 17 Pro",
        "iPhone18,2" => "iPhone 17 Pro Max",
        "iPhone18,3" => "iPhone 17",
        "iPhone18,4" => "iPhone Air",
        // Common iPads
        "iPad11,1" | "iPad11,2" => "iPad mini (5th gen)",
        "iPad11,3" | "iPad11,4" => "iPad Air (3rd gen)",
        "iPad11,6" | "iPad11,7" => "iPad (8th gen)",
        "iPad12,1" | "iPad12,2" => "iPad (9th gen)",
        "iPad13,1" | "iPad13,2" => "iPad Air (4th gen)",
        "iPad13,4" | "iPad13,5" | "iPad13,6" | "iPad13,7" => "iPad Pro 11-inch (3rd gen)",
        "iPad13,8" | "iPad13,9" | "iPad13,10" | "iPad13,11" => "iPad Pro 12.9-inch (5th gen)",
        "iPad13,16" | "iPad13,17" => "iPad Air (5th gen)",
        "iPad13,18" | "iPad13,19" => "iPad (10th gen)",
        "iPad14,1" | "iPad14,2" => "iPad mini (6th gen)",
        "iPad14,3" | "iPad14,4" => "iPad Pro 11-inch (4th gen)",
        "iPad14,5" | "iPad14,6" => "iPad Pro 12.9-inch (6th gen)",
        "iPad14,8" | "iPad14,9" => "iPad Air 11-inch (M2)",
        "iPad14,10" | "iPad14,11" => "iPad Air 13-inch (M2)",
        "iPad15,3" | "iPad15,4" => "iPad Air 11-inch (M3)",
        "iPad15,5" | "iPad15,6" => "iPad Air 13-inch (M3)",
        "iPad15,7" | "iPad15,8" => "iPad (A16)",
        "iPad16,1" | "iPad16,2" => "iPad mini (A17 Pro)",
        "iPad16,3" | "iPad16,4" => "iPad Pro 11-inch (M4)",
        "iPad16,5" | "iPad16,6" => "iPad Pro 13-inch (M4)",
        other => return other.to_string(),
    }
    .to_string()
}

fn extract_battery_metadata(value: &plist::Value) -> (Option<u8>, Option<bool>) {
    let Some(dict) = value.as_dictionary() else {
        return (None, None);
    };
    let percent = dict
        .get("BatteryCurrentCapacity")
        .and_then(plist::Value::as_unsigned_integer)
        .and_then(|v| u8::try_from(v).ok())
        .map(|v| v.min(100));
    let charging = dict
        .get("BatteryIsCharging")
        .and_then(plist::Value::as_boolean);
    (percent, charging)
}

fn extract_disk_usage_metadata(value: &plist::Value) -> (Option<u64>, Option<u64>) {
    let Some(dict) = value.as_dictionary() else {
        return (None, None);
    };
    let total = dict
        .get("TotalDiskCapacity")
        .and_then(plist::Value::as_unsigned_integer);
    let free = dict
        .get("TotalDataAvailable")
        .or_else(|| dict.get("AmountDataAvailable"))
        .and_then(plist::Value::as_unsigned_integer);
    (total, free)
}

async fn query_basic_lockdown_metadata(lockdown: &mut LockdownClient) -> LockdownDeviceMetadata {
    let name = lockdown
        .get_value(Some("DeviceName"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_string));
    let model_name = lockdown
        .get_value(Some("ProductType"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(map_apple_product_type));
    let ios_version = lockdown
        .get_value(Some("ProductVersion"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_string));

    LockdownDeviceMetadata {
        name,
        model_name,
        ios_version,
        ..LockdownDeviceMetadata::default()
    }
}

/// Validates an existing pairing file against `lockdownd` (`StartSession`) and gathers
/// device model, iOS version, battery, and storage metadata when trusted.
pub async fn verify_pairing_session(
    provider: &dyn IdeviceProvider,
    pairing: &PairingFile,
) -> Result<(LockdownDeviceMetadata, bool), AppError> {
    let mut lockdown = LockdownClient::connect(provider)
        .await
        .map_err(|e| map_idevice_error(&e))?;

    let mut metadata = query_basic_lockdown_metadata(&mut lockdown).await;

    match lockdown.start_session(pairing).await {
        Ok(_) => {
            if metadata.name.is_none() {
                metadata.name = lockdown
                    .get_value(Some("DeviceName"), None)
                    .await
                    .ok()
                    .and_then(|v| v.as_string().map(str::to_string));
            }
            if metadata.model_name.is_none() {
                metadata.model_name = lockdown
                    .get_value(Some("ProductType"), None)
                    .await
                    .ok()
                    .and_then(|v| v.as_string().map(map_apple_product_type));
            }
            if metadata.ios_version.is_none() {
                metadata.ios_version = lockdown
                    .get_value(Some("ProductVersion"), None)
                    .await
                    .ok()
                    .and_then(|v| v.as_string().map(str::to_string));
            }

            if let Ok(battery_val) = lockdown
                .get_value(None, Some("com.apple.mobile.battery"))
                .await
            {
                let (pct, charging) = extract_battery_metadata(&battery_val);
                metadata.battery_percent = pct;
                metadata.battery_charging = charging;
            }

            if let Ok(disk_val) = lockdown.get_value(None, Some("com.apple.disk_usage")).await {
                let (total, free) = extract_disk_usage_metadata(&disk_val);
                metadata.total_bytes = total;
                metadata.free_bytes = free;
            }

            let _ = lockdown.stop_session().await;
            Ok((metadata, true))
        }
        Err(err) => {
            let mapped = map_idevice_error(&err);
            if matches!(mapped, AppError::TrustNotGranted) {
                Ok((metadata, false))
            } else {
                Err(mapped)
            }
        }
    }
}

/// Queries basic `lockdownd` metadata (`DeviceName`, `ProductType`, `ProductVersion`) without TLS when unpaired.
pub async fn probe_unpaired_device_metadata(
    provider: &dyn IdeviceProvider,
) -> Result<LockdownDeviceMetadata, AppError> {
    let mut lockdown = LockdownClient::connect(provider)
        .await
        .map_err(|e| map_idevice_error(&e))?;
    Ok(query_basic_lockdown_metadata(&mut lockdown).await)
}

/// Performs interactive `lockdownd` pairing, waiting up to 30 seconds for the user
/// to tap "Trust This Computer" on the iPhone.
pub async fn pair_device_interactive(
    provider: &dyn IdeviceProvider,
    system_buid: &str,
) -> Result<PairingFile, AppError> {
    let mut lockdown = LockdownClient::connect(provider)
        .await
        .map_err(|e| map_idevice_error(&e))?;

    let host_id = Uuid::new_v4().to_string().to_uppercase();
    let pair_fut = lockdown.pair(host_id, system_buid, Some("BanDrop"));
    match tokio::time::timeout(Duration::from_secs(30), pair_fut).await {
        Ok(Ok(pairing)) => Ok(pairing),
        Ok(Err(err)) => Err(map_idevice_error(&err)),
        Err(_) => Err(AppError::TrustNotGranted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_apple_product_types_and_falls_back_to_raw() {
        assert_eq!(map_apple_product_type("iPhone12,1"), "iPhone 11");
        assert_eq!(map_apple_product_type("iPhone13,2"), "iPhone 12");
        assert_eq!(map_apple_product_type("iPhone14,5"), "iPhone 13");
        assert_eq!(map_apple_product_type("iPhone15,2"), "iPhone 14 Pro");
        assert_eq!(map_apple_product_type("iPhone16,2"), "iPhone 15 Pro Max");
        assert_eq!(map_apple_product_type("iPhone17,1"), "iPhone 16 Pro");
        assert_eq!(map_apple_product_type("iPhone17,5"), "iPhone 16e");
        assert_eq!(map_apple_product_type("iPhone18,3"), "iPhone 17");
        assert_eq!(map_apple_product_type("iPhone18,4"), "iPhone Air");
        assert_eq!(map_apple_product_type("iPad16,3"), "iPad Pro 11-inch (M4)");
        assert_eq!(map_apple_product_type("iPhone99,9"), "iPhone99,9");
    }

    #[test]
    fn extracts_battery_and_disk_usage_plists() {
        let mut battery = plist::Dictionary::new();
        battery.insert("BatteryCurrentCapacity".into(), plist::Value::from(87u64));
        battery.insert("BatteryIsCharging".into(), plist::Value::from(true));
        let (pct, charging) = extract_battery_metadata(&plist::Value::Dictionary(battery));
        assert_eq!(pct, Some(87));
        assert_eq!(charging, Some(true));

        let mut disk = plist::Dictionary::new();
        disk.insert(
            "TotalDiskCapacity".into(),
            plist::Value::from(256_000_000_000u64),
        );
        disk.insert(
            "TotalDataAvailable".into(),
            plist::Value::from(64_000_000_000u64),
        );
        let (total, free) = extract_disk_usage_metadata(&plist::Value::Dictionary(disk));
        assert_eq!(total, Some(256_000_000_000));
        assert_eq!(free, Some(64_000_000_000));

        // Falls back to AmountDataAvailable when TotalDataAvailable is absent.
        let mut disk_alt = plist::Dictionary::new();
        disk_alt.insert(
            "TotalDiskCapacity".into(),
            plist::Value::from(128_000_000_000u64),
        );
        disk_alt.insert(
            "AmountDataAvailable".into(),
            plist::Value::from(32_000_000_000u64),
        );
        let (total2, free2) = extract_disk_usage_metadata(&plist::Value::Dictionary(disk_alt));
        assert_eq!(total2, Some(128_000_000_000));
        assert_eq!(free2, Some(32_000_000_000));
    }
}
