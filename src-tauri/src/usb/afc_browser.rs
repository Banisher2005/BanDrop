use crate::error::AppError;
use crate::security::path_guard::{
    resolve_unique_destination, validate_afc_relative_path, AfcScope,
};
use crate::storage::stream_writer::PartFileWriter;
use crate::transfer::manager::TransferManager;
use crate::transfer::state::TransferRecord;
use crate::usb::discovery::UsbDeviceManager;
use crate::usb::error_map::map_idevice_error;
use idevice::afc::opcode::AfcFopenMode;
use idevice::afc::AfcClient;
use idevice::house_arrest::HouseArrestClient;
use idevice::installation_proxy::InstallationProxyClient;
use idevice::provider::IdeviceProvider;
use idevice::IdeviceService;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

/// Installed iOS application that exposes shared `Documents` via HouseArrest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SharedApp {
    pub bundle_id: String,
    pub name: String,
}

/// Entry inside a permitted AFC directory (`/var/mobile/Media` or app `Documents`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AfcEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: Option<u64>,
}

/// Lists user applications with `UIFileSharingEnabled` or `LSSupportsOpeningDocumentsInPlace`.
pub async fn list_shared_apps(provider: &dyn IdeviceProvider) -> Result<Vec<SharedApp>, AppError> {
    let mut client = InstallationProxyClient::connect(provider)
        .await
        .map_err(|e| map_idevice_error(&e))?;

    let apps = client
        .get_apps(Some("User"), None)
        .await
        .map_err(|e| map_idevice_error(&e))?;

    let mut shared = Vec::new();
    for (bundle_id, value) in apps {
        let Some(dict) = value.as_dictionary() else {
            continue;
        };

        let file_sharing = dict
            .get("UIFileSharingEnabled")
            .and_then(plist::Value::as_boolean)
            .unwrap_or(false);
        let docs_in_place = dict
            .get("LSSupportsOpeningDocumentsInPlace")
            .and_then(plist::Value::as_boolean)
            .unwrap_or(false);

        if !file_sharing && !docs_in_place {
            continue;
        }

        let display_name = dict
            .get("CFBundleDisplayName")
            .or_else(|| dict.get("CFBundleName"))
            .and_then(plist::Value::as_string)
            .unwrap_or(&bundle_id)
            .to_string();

        shared.push(SharedApp {
            bundle_id,
            name: display_name,
        });
    }

    shared.sort_by_key(|a| a.name.to_lowercase());
    Ok(shared)
}

/// Connects an `AfcClient` strictly scoped to either `/var/mobile/Media` or an app's `Documents`.
pub async fn open_scoped_afc(
    provider: &dyn IdeviceProvider,
    scope: &AfcScope,
) -> Result<AfcClient, AppError> {
    match scope {
        AfcScope::Media => AfcClient::connect(provider)
            .await
            .map_err(|e| map_idevice_error(&e)),
        AfcScope::AppDocuments { bundle_id } => {
            let house_arrest = HouseArrestClient::connect(provider)
                .await
                .map_err(|e| map_idevice_error(&e))?;
            house_arrest
                .vend_documents(bundle_id)
                .await
                .map_err(|e| map_idevice_error(&e))
        }
    }
}

/// Lists files and subdirectories inside a validated AFC path.
pub async fn browse_afc_directory(
    provider: &dyn IdeviceProvider,
    scope: &AfcScope,
    raw_path: &str,
) -> Result<Vec<AfcEntry>, AppError> {
    let safe_dir = validate_afc_relative_path(scope, raw_path)?;
    let mut afc = open_scoped_afc(provider, scope).await?;
    let names = afc
        .list_dir(&safe_dir)
        .await
        .map_err(|e| map_idevice_error(&e))?;

    let mut entries = Vec::new();
    for name in names {
        if name == "." || name == ".." {
            continue;
        }

        let child_path = if safe_dir == "/" {
            format!("/{name}")
        } else {
            format!("{safe_dir}/{name}")
        };

        if let Ok(info) = afc.get_file_info(&child_path).await {
            let is_dir = info.st_ifmt == "S_IFDIR";
            let modified_ms = u64::try_from(info.modified.and_utc().timestamp_millis()).ok();
            entries.push(AfcEntry {
                name,
                path: child_path,
                is_dir,
                size: info.size as u64,
                modified_ms,
            });
        }
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// Enqueues a background 64 KiB chunked download from AFC to `dest_dir`.
pub async fn enqueue_afc_download(
    usb_manager: Arc<UsbDeviceManager>,
    transfer_manager: TransferManager,
    device_id: String,
    device_name: String,
    scope: AfcScope,
    raw_remote_path: &str,
    dest_dir: PathBuf,
) -> Result<TransferRecord, AppError> {
    let safe_path = validate_afc_relative_path(&scope, raw_remote_path)?;
    let raw_file_name = safe_path
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(AppError::UnsupportedPath)?
        .to_string();

    let provider = usb_manager.open_provider(&device_id).await?;
    let mut afc = open_scoped_afc(provider.as_ref(), &scope).await?;
    let info = afc
        .get_file_info(&safe_path)
        .await
        .map_err(|e| map_idevice_error(&e))?;

    if info.st_ifmt == "S_IFDIR" {
        return Err(AppError::UnsupportedPath);
    }

    let expected_size = info.size as u64;
    let (record, mut handle) = transfer_manager
        .enqueue_usb_transfer(
            device_id.clone(),
            device_name,
            &raw_file_name,
            Some(expected_size),
        )
        .await?;

    let transfer_id = record.id.clone();
    let file_name = record.file_name.clone();
    drop(afc);
    drop(provider);

    tokio::spawn(async move {
        let _permit = match transfer_manager.acquire_slot(&handle.cancel).await {
            Ok(permit) => permit,
            Err(err) => {
                transfer_manager.mark_failed(&transfer_id, err).await;
                return;
            }
        };

        if let Err(err) = transfer_manager
            .mark_active(&transfer_id, Some(expected_size))
            .await
        {
            transfer_manager.mark_failed(&transfer_id, err).await;
            return;
        }

        let provider = match usb_manager.open_provider(&device_id).await {
            Ok(p) => p,
            Err(err) => {
                transfer_manager.mark_failed(&transfer_id, err).await;
                return;
            }
        };

        let afc = match open_scoped_afc(provider.as_ref(), &scope).await {
            Ok(client) => client,
            Err(err) => {
                transfer_manager.mark_failed(&transfer_id, err).await;
                return;
            }
        };

        let owned_fd = match afc.open_owned(&safe_path, AfcFopenMode::RdOnly).await {
            Ok(fd) => fd,
            Err(err) => {
                transfer_manager
                    .mark_failed(&transfer_id, map_idevice_error(&err))
                    .await;
                return;
            }
        };

        let dest_path = match resolve_unique_destination(&dest_dir, &file_name) {
            Ok(path) => path,
            Err(err) => {
                let _ = owned_fd.close().await;
                transfer_manager.mark_failed(&transfer_id, err).await;
                return;
            }
        };

        let writer = match PartFileWriter::create(dest_path, Some(expected_size)).await {
            Ok(writer) => writer,
            Err(err) => {
                let _ = owned_fd.close().await;
                transfer_manager.mark_failed(&transfer_id, err).await;
                return;
            }
        };

        let stream_res = transfer_manager
            .stream_with_controls(&mut handle, owned_fd, writer)
            .await;

        match stream_res {
            Ok((final_path, written)) => {
                transfer_manager
                    .mark_completed(&transfer_id, final_path, written)
                    .await;
            }
            Err(err) => {
                transfer_manager.mark_failed(&transfer_id, err).await;
            }
        }
    });

    Ok(record)
}
