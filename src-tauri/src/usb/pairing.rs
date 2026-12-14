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

/// Validates an existing pairing file against `lockdownd` (`StartSession`).
pub async fn verify_pairing_session(
    provider: &dyn IdeviceProvider,
    pairing: &PairingFile,
) -> Result<(Option<String>, bool), AppError> {
    let mut lockdown = LockdownClient::connect(provider)
        .await
        .map_err(|e| map_idevice_error(&e))?;

    let device_name = lockdown
        .get_value(Some("DeviceName"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_string));

    match lockdown.start_session(pairing).await {
        Ok(_) => Ok((device_name, true)),
        Err(err) => {
            let mapped = map_idevice_error(&err);
            if matches!(mapped, AppError::TrustNotGranted) {
                Ok((device_name, false))
            } else {
                Err(mapped)
            }
        }
    }
}

/// Queries basic `lockdownd` metadata (`DeviceName`) without TLS when unpaired.
pub async fn probe_unpaired_device_name(
    provider: &dyn IdeviceProvider,
) -> Result<Option<String>, AppError> {
    let mut lockdown = LockdownClient::connect(provider)
        .await
        .map_err(|e| map_idevice_error(&e))?;
    Ok(lockdown
        .get_value(Some("DeviceName"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_string)))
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
    let pair_fut = lockdown.pair(host_id, system_buid, Some("PhoneBridge"));
    match tokio::time::timeout(Duration::from_secs(30), pair_fut).await {
        Ok(Ok(pairing)) => Ok(pairing),
        Ok(Err(err)) => Err(map_idevice_error(&err)),
        Err(_) => Err(AppError::TrustNotGranted),
    }
}
