use crate::error::AppError;
use crate::media::{
    convert_file_to_jpg_if_needed, is_previewable_image, render_image_preview_from_bytes,
    PreviewCache, PreviewCacheKey, PreviewResult, MAX_PREVIEW_FILE_BYTES,
};
use crate::security::path_guard::{
    format_numbered_filename, resolve_safe_subdir, resolve_unique_destination, sanitize_filename,
    validate_afc_relative_path, validate_bundle_id, AfcScope,
};
use crate::storage::stream_writer::{PartFileWriter, STREAM_CHUNK_SIZE};
use crate::transfer::manager::{TransferManager, UploadChunkSink};
use crate::transfer::state::TransferRecord;
use crate::usb::discovery::UsbDeviceManager;
use crate::usb::error_map::map_idevice_error;
use crate::usb::wpd_delete::{
    delete_dcim_via_wpd, UsbDeleteFailure, UsbDeleteResult, WpdDeleteTarget,
};
use idevice::afc::errors::AfcError;
use idevice::afc::file::OwnedFileDescriptor;
use idevice::afc::opcode::AfcFopenMode;
use idevice::afc::AfcClient;
use idevice::house_arrest::HouseArrestClient;
use idevice::installation_proxy::InstallationProxyClient;
use idevice::provider::IdeviceProvider;
use idevice::{IdeviceError, IdeviceService};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tokio::sync::{Mutex, RwLock};
use tracing::warn;

const MAX_AFC_RECURSION_DEPTH: usize = 16;

/// Serializes remote unique-name lookup + `open_owned(WrOnly)` across concurrent USB uploads
/// so two simultaneous uploads with identical filenames never overwrite each other.
fn upload_create_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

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
            validate_bundle_id(bundle_id)?;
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

/// Lists non-hidden files and subdirectories inside a validated AFC path.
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
        if name.starts_with('.') {
            continue;
        }

        let child_path = join_afc_path(&safe_dir, &name);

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

/// Lists camera roll photos and videos under `/DCIM` across all subfolders (e.g., `/DCIM/100APPLE`),
/// skipping dotfiles and sorting newest-first. Returns an empty list if `/DCIM` does not exist.
pub async fn browse_usb_photos(provider: &dyn IdeviceProvider) -> Result<Vec<AfcEntry>, AppError> {
    let mut afc = open_scoped_afc(provider, &AfcScope::Media).await?;
    let dcim_entries = match afc.list_dir("/DCIM").await {
        Ok(names) => names,
        Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => return Ok(Vec::new()),
        Err(err) => return Err(map_idevice_error(&err)),
    };

    let mut photos = Vec::new();
    for entry_name in dcim_entries {
        if entry_name.starts_with('.') {
            continue;
        }

        let entry_path = join_afc_path("/DCIM", &entry_name);
        let Ok(info) = afc.get_file_info(&entry_path).await else {
            continue;
        };

        if info.st_ifmt == "S_IFDIR" {
            let Ok(sub_names) = afc.list_dir(&entry_path).await else {
                continue;
            };
            for file_name in sub_names {
                if file_name.starts_with('.') {
                    continue;
                }
                let file_path = join_afc_path(&entry_path, &file_name);
                if let Ok(file_info) = afc.get_file_info(&file_path).await {
                    if file_info.st_ifmt == "S_IFDIR" {
                        continue;
                    }
                    let modified_ms =
                        u64::try_from(file_info.modified.and_utc().timestamp_millis()).ok();
                    photos.push(AfcEntry {
                        name: file_name,
                        path: file_path,
                        is_dir: false,
                        size: file_info.size as u64,
                        modified_ms,
                    });
                }
            }
        } else {
            let modified_ms = u64::try_from(info.modified.and_utc().timestamp_millis()).ok();
            photos.push(AfcEntry {
                name: entry_name,
                path: entry_path,
                is_dir: false,
                size: info.size as u64,
                modified_ms,
            });
        }
    }

    sort_photo_entries(&mut photos);
    Ok(photos)
}

struct PendingAfcDownload {
    remote_path: String,
    file_name: String,
    expected_size: u64,
    dest_dir: PathBuf,
}

/// Enqueues 64 KiB chunked downloads from AFC to `dest_dir`, recursively enumerating any
/// selected directories up to `MAX_AFC_RECURSION_DEPTH` while preserving sanitized subfolder names.
#[allow(clippy::too_many_arguments)]
pub async fn enqueue_afc_downloads(
    usb_manager: Arc<UsbDeviceManager>,
    transfer_manager: TransferManager,
    auto_convert_heic: Arc<RwLock<bool>>,
    device_id: String,
    device_name: String,
    scope: AfcScope,
    raw_remote_paths: &[String],
    dest_dir: PathBuf,
) -> Result<Vec<TransferRecord>, AppError> {
    if dest_dir.as_os_str().is_empty() {
        return Err(AppError::UnsupportedPath);
    }

    let mut validated_paths = Vec::with_capacity(raw_remote_paths.len());
    for raw in raw_remote_paths {
        validated_paths.push(validate_afc_relative_path(&scope, raw)?);
    }

    if validated_paths.is_empty() {
        return Ok(Vec::new());
    }

    let provider = usb_manager.open_provider(&device_id).await?;
    let mut afc = open_scoped_afc(provider.as_ref(), &scope).await?;

    let mut pending = Vec::new();
    let mut visited_dirs = HashSet::new();

    for safe_path in validated_paths {
        let info = afc
            .get_file_info(&safe_path)
            .await
            .map_err(|e| map_idevice_error(&e))?;

        if info.st_ifmt == "S_IFDIR" {
            let mut initial_rel_dirs = Vec::new();
            if let Some(folder_name) = safe_path.rsplit('/').next().filter(|s| !s.is_empty()) {
                if !folder_name.starts_with('.') {
                    initial_rel_dirs.push(sanitize_filename(folder_name)?);
                }
            }
            collect_afc_directory_files(
                &mut afc,
                &scope,
                &safe_path,
                &dest_dir,
                initial_rel_dirs,
                &mut visited_dirs,
                &mut pending,
            )
            .await?;
        } else {
            let raw_file_name = safe_path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .ok_or(AppError::UnsupportedPath)?
                .to_string();
            let clean_name = sanitize_filename(&raw_file_name)?;
            pending.push(PendingAfcDownload {
                remote_path: safe_path,
                file_name: clean_name,
                expected_size: info.size as u64,
                dest_dir: dest_dir.clone(),
            });
        }
    }

    drop(afc);
    drop(provider);

    let mut queued = Vec::with_capacity(pending.len());
    for item in pending {
        let record = spawn_afc_download_task(
            usb_manager.clone(),
            transfer_manager.clone(),
            auto_convert_heic.clone(),
            device_id.clone(),
            device_name.clone(),
            scope.clone(),
            item,
        )
        .await?;
        queued.push(record);
    }

    Ok(queued)
}

async fn collect_afc_directory_files(
    afc: &mut AfcClient,
    scope: &AfcScope,
    root_remote_dir: &str,
    base_dest_dir: &Path,
    initial_rel_dirs: Vec<String>,
    visited_dirs: &mut HashSet<String>,
    out: &mut Vec<PendingAfcDownload>,
) -> Result<(), AppError> {
    let mut stack: Vec<(String, Vec<String>, usize)> =
        vec![(root_remote_dir.to_string(), initial_rel_dirs, 0)];

    while let Some((dir_path, rel_dirs, depth)) = stack.pop() {
        if depth > MAX_AFC_RECURSION_DEPTH || !visited_dirs.insert(dir_path.clone()) {
            continue;
        }

        let mut names = afc
            .list_dir(&dir_path)
            .await
            .map_err(|e| map_idevice_error(&e))?;
        names.sort_by_key(|name| name.to_lowercase());

        let mut child_dirs = Vec::new();
        for name in names {
            if name.starts_with('.') {
                continue;
            }

            let raw_child = join_afc_path(&dir_path, &name);
            let Ok(child_path) = validate_afc_relative_path(scope, &raw_child) else {
                continue;
            };

            let Ok(info) = afc.get_file_info(&child_path).await else {
                continue;
            };

            if info.st_ifmt == "S_IFDIR" {
                if depth < MAX_AFC_RECURSION_DEPTH {
                    if let Ok(clean_dir) = sanitize_filename(&name) {
                        let mut next_rel = rel_dirs.clone();
                        next_rel.push(clean_dir);
                        child_dirs.push((child_path, next_rel, depth + 1));
                    }
                }
            } else if info.st_ifmt != "S_IFLNK" {
                let clean_name = sanitize_filename(&name)?;
                let target_dir = resolve_safe_subdir(base_dest_dir, &rel_dirs)?;
                out.push(PendingAfcDownload {
                    remote_path: child_path,
                    file_name: clean_name,
                    expected_size: info.size as u64,
                    dest_dir: target_dir,
                });
            }
        }

        // Push subdirectories in reverse alphabetical order so stack pop visits them in order.
        for next in child_dirs.into_iter().rev() {
            stack.push(next);
        }
    }

    Ok(())
}

async fn spawn_afc_download_task(
    usb_manager: Arc<UsbDeviceManager>,
    transfer_manager: TransferManager,
    auto_convert_heic: Arc<RwLock<bool>>,
    device_id: String,
    device_name: String,
    scope: AfcScope,
    item: PendingAfcDownload,
) -> Result<TransferRecord, AppError> {
    let (record, mut handle) = transfer_manager
        .enqueue_usb_transfer(
            device_id.clone(),
            device_name,
            &item.file_name,
            Some(item.expected_size),
        )
        .await?;

    let transfer_id = record.id.clone();
    let file_name = record.file_name.clone();
    let safe_path = item.remote_path;
    let expected_size = item.expected_size;
    let dest_dir = item.dest_dir;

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

        let mut owned_fd = match afc.open_owned(&safe_path, AfcFopenMode::RdOnly).await {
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
            .stream_with_controls(&mut handle, &mut owned_fd, writer)
            .await;

        let _ = owned_fd.close().await;

        match stream_res {
            Ok((final_path, written)) => {
                if *auto_convert_heic.read().await {
                    match convert_file_to_jpg_if_needed(&final_path).await {
                        Ok(Some(converted)) => {
                            transfer_manager
                                .mark_completed_with_conversion(
                                    &transfer_id,
                                    converted.final_path,
                                    Some(converted.file_name),
                                    converted.size_bytes,
                                    Some(converted.source_format),
                                )
                                .await;
                        }
                        Ok(None) => {
                            transfer_manager
                                .mark_completed(&transfer_id, final_path, written)
                                .await;
                        }
                        Err(err) => {
                            warn!(
                                transfer_id = %transfer_id,
                                error_code = %err.code(),
                                "automatic JPG conversion failed; keeping original file"
                            );
                            transfer_manager
                                .mark_completed(&transfer_id, final_path, written)
                                .await;
                        }
                    }
                } else {
                    transfer_manager
                        .mark_completed(&transfer_id, final_path, written)
                        .await;
                }
            }
            Err(err) => {
                transfer_manager.mark_failed(&transfer_id, err).await;
            }
        }
    });

    Ok(record)
}

/// Fetches a bounded-memory, cached JPEG preview for an image stored on a USB iOS device.
pub async fn fetch_usb_preview(
    usb_manager: Arc<UsbDeviceManager>,
    preview_cache: Arc<PreviewCache>,
    device_id: &str,
    scope: &AfcScope,
    raw_path: &str,
    max_dim: u32,
) -> Result<PreviewResult, AppError> {
    let safe_path = validate_afc_relative_path(scope, raw_path)?;
    let file_name = safe_path
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(AppError::UnsupportedPath)?
        .to_string();

    if !is_previewable_image(&file_name) {
        return Err(AppError::UnsupportedPath);
    }

    let bucket = PreviewCache::bucket_for(max_dim);
    let cache_key = PreviewCacheKey {
        device_id: device_id.to_string(),
        scope_key: PreviewCache::scope_key(scope),
        remote_path: safe_path.clone(),
        bucket,
    };

    if let Some(hit) = preview_cache.get(&cache_key).await {
        return Ok(hit);
    }

    let _permit = preview_cache.acquire_permit().await?;

    // Re-check cache after acquiring the concurrency permit in case a sibling call populated it.
    if let Some(hit) = preview_cache.get(&cache_key).await {
        return Ok(hit);
    }

    let provider = usb_manager.open_provider(device_id).await?;
    let mut afc = open_scoped_afc(provider.as_ref(), scope).await?;
    let info = afc
        .get_file_info(&safe_path)
        .await
        .map_err(|e| map_idevice_error(&e))?;
    if info.st_ifmt == "S_IFDIR" {
        return Err(AppError::UnsupportedPath);
    }

    let declared_size = info.size as u64;
    if declared_size == 0 || declared_size > MAX_PREVIEW_FILE_BYTES {
        return Err(AppError::Io("image exceeds preview size limit".to_string()));
    }

    let mut owned_fd = afc
        .open_owned(&safe_path, AfcFopenMode::RdOnly)
        .await
        .map_err(|e| map_idevice_error(&e))?;

    let initial_cap = usize::try_from(declared_size)
        .unwrap_or(0)
        .min(MAX_PREVIEW_FILE_BYTES as usize);
    let mut bytes = Vec::with_capacity(initial_cap);
    let mut chunk = vec![0u8; STREAM_CHUNK_SIZE];

    loop {
        let n = match owned_fd.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => {
                let _ = owned_fd.close().await;
                return Err(AppError::from_io_error(&err));
            }
        };

        let next_len = bytes
            .len()
            .checked_add(n)
            .ok_or_else(|| AppError::Io("preview buffer size overflow".to_string()))?;
        if next_len as u64 > MAX_PREVIEW_FILE_BYTES {
            let _ = owned_fd.close().await;
            return Err(AppError::Io("image exceeds preview size limit".to_string()));
        }
        bytes.extend_from_slice(&chunk[..n]);
    }

    let _ = owned_fd.close().await;

    let preview = tokio::task::spawn_blocking(move || {
        render_image_preview_from_bytes(&file_name, &bytes, bucket)
    })
    .await
    .map_err(|e| AppError::Internal(format!("preview rendering task failed: {e}")))??;

    preview_cache.insert(cache_key, preview.clone()).await;
    Ok(preview)
}

/// Validates that a requested delete path is permitted:
/// - `AfcScope::Media`: strictly a file inside `/DCIM/...` (deleted safely via Windows WPD/PTP).
/// - `AfcScope::AppDocuments`: strictly an entry inside `/Documents/...` (never `/Documents` itself).
pub fn validate_delete_path(scope: &AfcScope, raw_path: &str) -> Result<String, AppError> {
    let safe = validate_afc_relative_path(scope, raw_path)?;
    match scope {
        AfcScope::Media => {
            if !safe.starts_with("/DCIM/") || safe == "/DCIM" {
                return Err(AppError::UnsupportedPath);
            }
            Ok(safe)
        }
        AfcScope::AppDocuments { .. } => {
            if safe == "/Documents" || !safe.starts_with("/Documents/") {
                return Err(AppError::UnsupportedPath);
            }
            Ok(safe)
        }
    }
}

/// Deletes selected files from a connected USB iPhone:
/// - Camera Roll (`/DCIM/...`): safely uses Windows Portable Devices (PTP `DeleteObject`) so
///   iOS updates `Photos.sqlite` cleanly instead of leaving orphaned database records.
/// - Shared App Folders (`/Documents/...`): removes files/subfolders directly via HouseArrest AFC.
pub async fn delete_usb_items(
    usb_manager: Arc<UsbDeviceManager>,
    device_id: &str,
    scope: &AfcScope,
    raw_remote_paths: &[String],
) -> Result<UsbDeleteResult, AppError> {
    if raw_remote_paths.is_empty() {
        return Ok(UsbDeleteResult {
            deleted_paths: Vec::new(),
            failed: Vec::new(),
        });
    }

    let mut validated = Vec::with_capacity(raw_remote_paths.len());
    for raw in raw_remote_paths {
        validated.push(validate_delete_path(scope, raw)?);
    }

    let provider = usb_manager.open_provider(device_id).await?;
    let mut afc = open_scoped_afc(provider.as_ref(), scope).await?;

    match scope {
        AfcScope::AppDocuments { .. } => {
            let mut deleted_paths = Vec::new();
            let mut failed = Vec::new();

            for safe_path in validated {
                let name = safe_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&safe_path)
                    .to_string();
                let is_dir = match afc.get_file_info(&safe_path).await {
                    Ok(info) => info.st_ifmt == "S_IFDIR",
                    Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => {
                        deleted_paths.push(safe_path);
                        continue;
                    }
                    Err(err) => {
                        failed.push(UsbDeleteFailure {
                            path: safe_path,
                            name,
                            reason: map_idevice_error(&err).to_string(),
                        });
                        continue;
                    }
                };

                let remove_res = if is_dir {
                    afc.remove_all(&safe_path).await
                } else {
                    afc.remove(&safe_path).await
                };

                match remove_res {
                    Ok(()) => deleted_paths.push(safe_path),
                    Err(err) => failed.push(UsbDeleteFailure {
                        path: safe_path,
                        name,
                        reason: map_idevice_error(&err).to_string(),
                    }),
                }
            }

            Ok(UsbDeleteResult {
                deleted_paths,
                failed,
            })
        }
        AfcScope::Media => {
            let mut targets = Vec::new();
            let mut pre_failed = Vec::new();

            for safe_path in validated {
                let name = safe_path
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&safe_path)
                    .to_string();
                match afc.get_file_info(&safe_path).await {
                    Ok(info) if info.st_ifmt == "S_IFDIR" => {
                        pre_failed.push(UsbDeleteFailure {
                            path: safe_path,
                            name,
                            reason: "Deleting entire DCIM folders is not allowed.".to_string(),
                        });
                    }
                    Ok(info) => {
                        targets.push(WpdDeleteTarget {
                            remote_path: safe_path,
                            file_name: name,
                            size: info.size as u64,
                        });
                    }
                    Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => {
                        pre_failed.push(UsbDeleteFailure {
                            path: safe_path,
                            name,
                            reason: "File no longer exists on the iPhone.".to_string(),
                        });
                    }
                    Err(err) => {
                        pre_failed.push(UsbDeleteFailure {
                            path: safe_path,
                            name,
                            reason: map_idevice_error(&err).to_string(),
                        });
                    }
                }
            }

            // Release AFC connection before invoking WPD/PTP deletion.
            drop(afc);
            drop(provider);

            let udid = device_id.strip_prefix("usb:").map(str::to_string);
            let mut result = if targets.is_empty() {
                UsbDeleteResult {
                    deleted_paths: Vec::new(),
                    failed: Vec::new(),
                }
            } else {
                delete_dcim_via_wpd(udid, targets).await?
            };
            result.failed.extend(pre_failed);
            Ok(result)
        }
    }
}

/// Validates that a PC -> iPhone USB upload targets ONLY a validated `AppDocuments` bundle
/// and normalized `/Documents` target directory (never `/DCIM` or `/var/mobile/Media`).
pub fn validate_upload_target(
    bundle_id: &str,
    target_dir: Option<&str>,
) -> Result<(AfcScope, String), AppError> {
    validate_bundle_id(bundle_id)?;
    let scope = AfcScope::AppDocuments {
        bundle_id: bundle_id.to_string(),
    };
    let raw_dir = target_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("/Documents");
    let safe_dir = validate_afc_relative_path(&scope, raw_dir)?;
    Ok((scope, safe_dir))
}

struct AfcUploadSink<'a>(&'a mut OwnedFileDescriptor);

impl UploadChunkSink for AfcUploadSink<'_> {
    async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), AppError> {
        self.0
            .write_entire(chunk)
            .await
            .map_err(|e| map_idevice_error(&e))
    }
}

/// Enqueues a bounded 64 KiB chunked upload from a local PC file to an iOS app's shared
/// `Documents` folder via HouseArrest (`VendDocuments`).
pub async fn enqueue_afc_upload(
    usb_manager: Arc<UsbDeviceManager>,
    transfer_manager: TransferManager,
    device_id: String,
    device_name: String,
    bundle_id: String,
    target_dir: Option<&str>,
    local_path: PathBuf,
) -> Result<TransferRecord, AppError> {
    let (scope, safe_target_dir) = validate_upload_target(&bundle_id, target_dir)?;

    if local_path.as_os_str().is_empty() {
        return Err(AppError::UnsupportedPath);
    }

    let meta = tokio::fs::metadata(&local_path)
        .await
        .map_err(|e| AppError::from_io_error(&e))?;
    if !meta.is_file() {
        return Err(AppError::UnsupportedPath);
    }

    let raw_file_name = local_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(AppError::UnsupportedPath)?;
    let clean_name = sanitize_filename(raw_file_name)?;
    let file_size = meta.len();

    let (record, mut handle) = transfer_manager
        .enqueue_usb_upload_transfer(device_id.clone(), device_name, &clean_name, Some(file_size))
        .await?;

    let transfer_id = record.id.clone();

    tokio::spawn(async move {
        let _permit = match transfer_manager.acquire_slot(&handle.cancel).await {
            Ok(permit) => permit,
            Err(err) => {
                transfer_manager.mark_failed(&transfer_id, err).await;
                return;
            }
        };

        if let Err(err) = transfer_manager
            .mark_active(&transfer_id, Some(file_size))
            .await
        {
            transfer_manager.mark_failed(&transfer_id, err).await;
            return;
        }

        let local_file = match File::open(&local_path).await {
            Ok(file) => file,
            Err(err) => {
                transfer_manager
                    .mark_failed(&transfer_id, AppError::from_io_error(&err))
                    .await;
                return;
            }
        };

        let provider = match usb_manager.open_provider(&device_id).await {
            Ok(p) => p,
            Err(err) => {
                transfer_manager.mark_failed(&transfer_id, err).await;
                return;
            }
        };

        let mut afc = match open_scoped_afc(provider.as_ref(), &scope).await {
            Ok(client) => client,
            Err(err) => {
                transfer_manager.mark_failed(&transfer_id, err).await;
                return;
            }
        };

        let (remote_dest, mut owned_fd) = {
            let _create_guard = upload_create_lock().lock().await;
            let remote_dest =
                match resolve_unique_remote_path(&mut afc, &scope, &safe_target_dir, &clean_name)
                    .await
                {
                    Ok(dest) => dest,
                    Err(err) => {
                        transfer_manager.mark_failed(&transfer_id, err).await;
                        return;
                    }
                };

            let owned_fd = match afc.open_owned(&remote_dest, AfcFopenMode::WrOnly).await {
                Ok(fd) => fd,
                Err(err) => {
                    transfer_manager
                        .mark_failed(&transfer_id, map_idevice_error(&err))
                        .await;
                    return;
                }
            };
            (remote_dest, owned_fd)
        };

        let mut sink = AfcUploadSink(&mut owned_fd);
        let stream_res = transfer_manager
            .stream_upload_with_controls(&mut handle, local_file, &mut sink)
            .await;

        match stream_res {
            Ok(written) => match owned_fd.close().await {
                Ok(_) => {
                    transfer_manager
                        .mark_completed(&transfer_id, PathBuf::from(&remote_dest), written)
                        .await;
                }
                Err(err) => {
                    let mapped = map_idevice_error(&err);
                    if !matches!(mapped, AppError::CableDisconnected) {
                        if let Ok(mut cleanup_afc) =
                            open_scoped_afc(provider.as_ref(), &scope).await
                        {
                            let _ = cleanup_afc.remove(&remote_dest).await;
                        }
                    }
                    transfer_manager.mark_failed(&transfer_id, mapped).await;
                }
            },
            Err(err) => {
                match owned_fd.close().await {
                    Ok(mut afc_after_close) => {
                        let _ = afc_after_close.remove(&remote_dest).await;
                    }
                    Err(_) if !matches!(err, AppError::CableDisconnected) => {
                        if let Ok(mut cleanup_afc) =
                            open_scoped_afc(provider.as_ref(), &scope).await
                        {
                            let _ = cleanup_afc.remove(&remote_dest).await;
                        }
                    }
                    Err(_) => {}
                }
                transfer_manager.mark_failed(&transfer_id, err).await;
            }
        }
    });

    Ok(record)
}

/// Enqueues multiple PC -> iPhone USB uploads into a single app's shared `Documents` folder.
pub async fn enqueue_afc_uploads(
    usb_manager: Arc<UsbDeviceManager>,
    transfer_manager: TransferManager,
    device_id: String,
    device_name: String,
    bundle_id: String,
    target_dir: Option<&str>,
    local_paths: Vec<PathBuf>,
) -> Result<Vec<TransferRecord>, AppError> {
    validate_upload_target(&bundle_id, target_dir)?;

    let mut queued = Vec::with_capacity(local_paths.len());
    for local_path in local_paths {
        let rec = enqueue_afc_upload(
            usb_manager.clone(),
            transfer_manager.clone(),
            device_id.clone(),
            device_name.clone(),
            bundle_id.clone(),
            target_dir,
            local_path,
        )
        .await?;
        queued.push(rec);
    }

    Ok(queued)
}

async fn resolve_unique_remote_path(
    afc: &mut AfcClient,
    scope: &AfcScope,
    safe_target_dir: &str,
    clean_name: &str,
) -> Result<String, AppError> {
    let initial = validate_afc_relative_path(scope, &join_afc_path(safe_target_dir, clean_name))?;
    match afc.get_file_info(&initial).await {
        Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => return Ok(initial),
        Ok(_) => {}
        Err(err) => return Err(map_idevice_error(&err)),
    }

    for index in 1..=9999u32 {
        let numbered = format_numbered_filename(clean_name, index);
        let candidate =
            validate_afc_relative_path(scope, &join_afc_path(safe_target_dir, &numbered))?;
        match afc.get_file_info(&candidate).await {
            Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => return Ok(candidate),
            Ok(_) => continue,
            Err(err) => return Err(map_idevice_error(&err)),
        }
    }

    Err(AppError::Io(
        "Too many remote filename collisions".to_string(),
    ))
}

fn join_afc_path(dir: &str, child: &str) -> String {
    if dir == "/" {
        format!("/{child}")
    } else {
        format!("{dir}/{child}")
    }
}

fn sort_photo_entries(entries: &mut [AfcEntry]) {
    entries.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| b.name.to_lowercase().cmp(&a.name.to_lowercase()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::history::LocalStore;
    use crate::usb::pairing::PairingStore;

    #[test]
    fn sorts_photos_newest_first_then_name_descending() {
        let mut entries = vec![
            AfcEntry {
                name: "IMG_0001.JPG".to_string(),
                path: "/DCIM/100APPLE/IMG_0001.JPG".to_string(),
                is_dir: false,
                size: 100,
                modified_ms: Some(1_000),
            },
            AfcEntry {
                name: "IMG_0003.HEIC".to_string(),
                path: "/DCIM/100APPLE/IMG_0003.HEIC".to_string(),
                is_dir: false,
                size: 300,
                modified_ms: Some(2_000),
            },
            AfcEntry {
                name: "IMG_0002.HEIC".to_string(),
                path: "/DCIM/100APPLE/IMG_0002.HEIC".to_string(),
                is_dir: false,
                size: 200,
                modified_ms: Some(2_000),
            },
            AfcEntry {
                name: "IMG_0000.JPG".to_string(),
                path: "/DCIM/100APPLE/IMG_0000.JPG".to_string(),
                is_dir: false,
                size: 50,
                modified_ms: None,
            },
        ];

        sort_photo_entries(&mut entries);
        let ordered: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            ordered,
            vec![
                "IMG_0003.HEIC",
                "IMG_0002.HEIC",
                "IMG_0001.JPG",
                "IMG_0000.JPG"
            ]
        );
    }

    #[test]
    fn validates_delete_paths_strictly_inside_dcim_and_app_documents() {
        assert_eq!(
            validate_delete_path(&AfcScope::Media, "/DCIM/104APPLE/IMG_4821.HEIC").unwrap(),
            "/DCIM/104APPLE/IMG_4821.HEIC"
        );
        assert_eq!(
            validate_delete_path(&AfcScope::Media, "/DCIM"),
            Err(AppError::UnsupportedPath)
        );
        assert_eq!(
            validate_delete_path(&AfcScope::Media, "/PhotoData/Photos.sqlite"),
            Err(AppError::UnsupportedPath)
        );

        let app_scope = AfcScope::AppDocuments {
            bundle_id: "com.google.chrome.ios".to_string(),
        };
        assert_eq!(
            validate_delete_path(&app_scope, "/Documents/report.pdf").unwrap(),
            "/Documents/report.pdf"
        );
        assert_eq!(
            validate_delete_path(&app_scope, "/Documents"),
            Err(AppError::UnsupportedPath)
        );
        assert_eq!(
            validate_delete_path(&app_scope, "/Documents/../Library/secret"),
            Err(AppError::UnsupportedPath)
        );
    }

    #[test]
    fn validates_upload_target_strictly_inside_app_documents() {
        let (scope, dir) = validate_upload_target("org.videolan.vlc-ios", None).unwrap();
        assert_eq!(
            scope,
            AfcScope::AppDocuments {
                bundle_id: "org.videolan.vlc-ios".to_string()
            }
        );
        assert_eq!(dir, "/Documents");

        let (_, sub) =
            validate_upload_target("org.videolan.vlc-ios", Some("/Documents/Movies")).unwrap();
        assert_eq!(sub, "/Documents/Movies");

        // Rejects system/media targets and invalid bundle IDs
        assert_eq!(
            validate_upload_target("org.videolan.vlc-ios", Some("/DCIM")),
            Err(AppError::UnsupportedPath)
        );
        assert_eq!(
            validate_upload_target("org.videolan.vlc-ios", Some("/var/mobile/Media")),
            Err(AppError::UnsupportedPath)
        );
        assert_eq!(
            validate_upload_target("org.videolan.vlc-ios", Some("/Documents/../Library")),
            Err(AppError::UnsupportedPath)
        );
        assert_eq!(
            validate_upload_target("../evil", Some("/Documents")),
            Err(AppError::UnsupportedPath)
        );
    }

    #[tokio::test]
    async fn enqueue_afc_upload_rejects_directories_and_invalid_targets_before_usb_io() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::new(dir.path());
        let pairing = PairingStore::new(dir.path());
        let usb = Arc::new(UsbDeviceManager::new(pairing));
        let tm = TransferManager::new(store).await;

        // Directory instead of file -> UnsupportedPath
        let res = enqueue_afc_upload(
            usb.clone(),
            tm.clone(),
            "usb:test".to_string(),
            "iPhone".to_string(),
            "org.videolan.vlc-ios".to_string(),
            None,
            dir.path().to_path_buf(),
        )
        .await;
        assert_eq!(res, Err(AppError::UnsupportedPath));

        // Disallowed remote target (/DCIM) -> UnsupportedPath
        let sample_file = dir.path().join("notes.txt");
        std::fs::write(&sample_file, b"hello").unwrap();
        let res2 = enqueue_afc_upload(
            usb,
            tm,
            "usb:test".to_string(),
            "iPhone".to_string(),
            "org.videolan.vlc-ios".to_string(),
            Some("/DCIM"),
            sample_file,
        )
        .await;
        assert_eq!(res2, Err(AppError::UnsupportedPath));
    }

    #[tokio::test]
    async fn fetch_usb_preview_rejects_non_images_and_traversal_before_usb_io() {
        let dir = tempfile::tempdir().unwrap();
        let pairing = PairingStore::new(dir.path());
        let usb = Arc::new(UsbDeviceManager::new(pairing));
        let cache = Arc::new(PreviewCache::new());

        assert_eq!(
            fetch_usb_preview(
                usb.clone(),
                cache.clone(),
                "usb:test",
                &AfcScope::Media,
                "/DCIM/100APPLE/IMG_0001.MOV",
                280,
            )
            .await,
            Err(AppError::UnsupportedPath)
        );

        assert_eq!(
            fetch_usb_preview(
                usb,
                cache,
                "usb:test",
                &AfcScope::Media,
                "/DCIM/../../etc/passwd.jpg",
                280,
            )
            .await,
            Err(AppError::UnsupportedPath)
        );
    }
}
