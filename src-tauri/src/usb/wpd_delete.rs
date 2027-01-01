use crate::error::AppError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Target Camera Roll media item resolved from AFC before matching to Windows WPD/PTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WpdDeleteTarget {
    pub remote_path: String,
    pub file_name: String,
    pub size: u64,
}

/// Per-item deletion failure returned to the UI so partial outcomes are reported honestly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsbDeleteFailure {
    pub path: String,
    pub name: String,
    pub reason: String,
}

/// Summary of a USB delete request on the connected iPhone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsbDeleteResult {
    pub deleted_paths: Vec<String>,
    pub failed: Vec<UsbDeleteFailure>,
}

/// Metadata for a single file object discovered via Windows Portable Devices (PTP).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WpdObjectInfo {
    pub object_id: String,
    pub file_name: String,
    pub size: u64,
    pub can_delete: bool,
    pub media_kind: MediaKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Image,
    Video,
    Other,
}

#[must_use]
pub fn classify_media_kind(file_name: &str) -> MediaKind {
    let ext = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "heic" | "heif" | "avif" | "png" | "gif" | "webp" | "dng" | "raw"
        | "tiff" | "tif" | "bmp" => MediaKind::Image,
        "mov" | "mp4" | "m4v" | "avi" | "mkv" | "3gp" | "hevc" => MediaKind::Video,
        _ => MediaKind::Other,
    }
}

#[must_use]
fn file_stem_lower(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    match lower.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => lower,
    }
}

#[must_use]
fn normalize_serial(raw: &str) -> String {
    raw.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Matches an AFC Camera Roll file target to a unique WPD/PTP object.
///
/// 1. Exact case-insensitive filename + exact size match.
/// 2. Unique case-insensitive filename match (handles slight metadata differences).
/// 3. Unique `(stem, media_kind)` match (handles iOS PTP "Automatic" transcoding such as
///    `IMG_4821.HEIC` exposed as `IMG_4821.JPG`, while never confusing Live Photo stills with
///    their `.MOV` companion clips).
pub fn match_wpd_object<'a>(
    target: &WpdDeleteTarget,
    objects: &'a [WpdObjectInfo],
) -> Result<&'a WpdObjectInfo, &'static str> {
    let target_lower = target.file_name.to_ascii_lowercase();
    let exact_name: Vec<&WpdObjectInfo> = objects
        .iter()
        .filter(|obj| obj.file_name.to_ascii_lowercase() == target_lower)
        .collect();

    if exact_name.len() == 1 {
        return Ok(exact_name[0]);
    }
    if exact_name.len() > 1 {
        let exact_size: Vec<&WpdObjectInfo> = exact_name
            .iter()
            .copied()
            .filter(|obj| obj.size == target.size)
            .collect();
        if exact_size.len() == 1 {
            return Ok(exact_size[0]);
        }
        return Err(
            "Multiple files with the same name were found on the iPhone; skipped for safety.",
        );
    }

    let target_stem = file_stem_lower(&target.file_name);
    let target_kind = classify_media_kind(&target.file_name);
    if target_kind == MediaKind::Other {
        return Err(
            "Photo was not exposed by iPhone PTP (unlock iPhone and tap Allow if prompted).",
        );
    }

    let stem_matches: Vec<&WpdObjectInfo> = objects
        .iter()
        .filter(|obj| {
            obj.media_kind == target_kind && file_stem_lower(&obj.file_name) == target_stem
        })
        .collect();

    match stem_matches.len() {
        1 => Ok(stem_matches[0]),
        0 => Err("Photo was not exposed by iPhone PTP (unlock iPhone and tap Allow if prompted, or check iCloud Optimize Storage)."),
        _ => Err("Multiple matching photos share this filename stem; skipped for safety."),
    }
}

/// Deletes Camera Roll photos/videos safely via Windows Portable Devices (PTP `DeleteObject`),
/// keeping iOS's `Photos.sqlite` database consistent.
pub async fn delete_dcim_via_wpd(
    udid: Option<String>,
    targets: Vec<WpdDeleteTarget>,
) -> Result<UsbDeleteResult, AppError> {
    if targets.is_empty() {
        return Ok(UsbDeleteResult {
            deleted_paths: Vec::new(),
            failed: Vec::new(),
        });
    }

    tokio::task::spawn_blocking(move || delete_dcim_blocking(udid.as_deref(), &targets))
        .await
        .map_err(|e| AppError::Internal(format!("WPD delete task failed: {e}")))?
}

/// Read-only inspection helper used for diagnostics and live verification.
pub async fn inspect_wpd_iphone(
    udid: Option<String>,
) -> Result<(String, Vec<WpdObjectInfo>), AppError> {
    tokio::task::spawn_blocking(move || inspect_wpd_blocking(udid.as_deref()))
        .await
        .map_err(|e| AppError::Internal(format!("WPD inspect task failed: {e}")))?
}

#[cfg(target_os = "windows")]
mod win_wpd {
    use super::*;
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Devices::PortableDevices::{
        IPortableDevice, IPortableDeviceContent, IPortableDeviceKeyCollection,
        IPortableDeviceManager, IPortableDevicePropVariantCollection, IPortableDeviceProperties,
        IPortableDeviceValues, PortableDeviceFTM, PortableDeviceKeyCollection,
        PortableDeviceManager, PortableDevicePropVariantCollection, PortableDeviceValues,
        PORTABLE_DEVICE_DELETE_NO_RECURSION, WPD_CLIENT_EVENT_COOKIE, WPD_CLIENT_MAJOR_VERSION,
        WPD_CLIENT_MINOR_VERSION, WPD_CLIENT_NAME, WPD_CLIENT_REVISION, WPD_CONTENT_TYPE_FOLDER,
        WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT, WPD_CONTENT_TYPE_IMAGE, WPD_CONTENT_TYPE_VIDEO,
        WPD_DEVICE_OBJECT_ID, WPD_DEVICE_SERIAL_NUMBER, WPD_OBJECT_CAN_DELETE,
        WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_NAME, WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_SIZE,
    };
    use windows::Win32::Foundation::{E_ACCESSDENIED, S_OK};
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };

    const MAX_WPD_DEPTH: usize = 6;
    const EXPLORER_EVENT_COOKIE: &str = "{35786D3C-B075-49B9-88DD-029876E11C01}";

    fn ensure_com() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn read_pwstr_and_free(raw: PWSTR) -> String {
        if raw.is_null() {
            return String::new();
        }
        unsafe {
            let text = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as *const _));
            text
        }
    }

    fn build_client_info() -> Result<IPortableDeviceValues, AppError> {
        unsafe {
            let info: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| AppError::Io(format!("WPD client info init failed: {e}")))?;
            let name = HSTRING::from("BanDrop");
            let cookie = HSTRING::from(EXPLORER_EVENT_COOKIE);
            let _ = info.SetStringValue(&WPD_CLIENT_NAME, &name);
            let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 1);
            let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 3);
            let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_REVISION, 0);
            let _ = info.SetStringValue(&WPD_CLIENT_EVENT_COOKIE, &cookie);
            Ok(info)
        }
    }

    fn get_manager_string(
        mgr: &IPortableDeviceManager,
        device_id: &HSTRING,
        getter: unsafe fn(
            &IPortableDeviceManager,
            PCWSTR,
            PWSTR,
            *mut u32,
        ) -> windows::core::Result<()>,
    ) -> String {
        unsafe {
            let mut len: u32 = 0;
            if getter(mgr, PCWSTR(device_id.as_ptr()), PWSTR::null(), &mut len).is_err() || len == 0
            {
                return String::new();
            }
            let mut buf = vec![0u16; len as usize];
            if getter(
                mgr,
                PCWSTR(device_id.as_ptr()),
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_err()
            {
                return String::new();
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        }
    }

    fn list_apple_wpd_device_ids() -> Result<Vec<(String, String)>, AppError> {
        ensure_com();
        unsafe {
            let mgr: IPortableDeviceManager =
                CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER).map_err(
                    |e| AppError::Io(format!("Windows Portable Devices unavailable: {e}")),
                )?;
            let _ = mgr.RefreshDeviceList();

            let mut count: u32 = 0;
            mgr.GetDevices(std::ptr::null_mut(), &mut count)
                .map_err(|e| AppError::Io(format!("Failed to enumerate WPD devices: {e}")))?;
            if count == 0 {
                return Ok(Vec::new());
            }

            let mut raw_ids = vec![PWSTR::null(); count as usize];
            mgr.GetDevices(raw_ids.as_mut_ptr(), &mut count)
                .map_err(|e| AppError::Io(format!("Failed to read WPD device IDs: {e}")))?;

            let mut apple_devices = Vec::new();
            for raw in raw_ids.into_iter().take(count as usize) {
                let id = read_pwstr_and_free(raw);
                if id.is_empty() {
                    continue;
                }
                let id_h = HSTRING::from(&id);
                let friendly =
                    get_manager_string(&mgr, &id_h, |m, p, b, l| m.GetDeviceFriendlyName(p, b, l));
                let mfg =
                    get_manager_string(&mgr, &id_h, |m, p, b, l| m.GetDeviceManufacturer(p, b, l));
                let id_lower = id.to_ascii_lowercase();
                let is_apple = id_lower.contains("vid_05ac")
                    || mfg.to_ascii_lowercase().contains("apple")
                    || friendly.to_ascii_lowercase().contains("iphone")
                    || friendly.to_ascii_lowercase().contains("ipad");
                if is_apple {
                    apple_devices.push((id, friendly));
                }
            }
            Ok(apple_devices)
        }
    }

    fn open_device(pnp_id: &str) -> Result<IPortableDevice, AppError> {
        let client_info = build_client_info()?;
        unsafe {
            let device: IPortableDevice =
                CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER).map_err(|e| {
                    AppError::Io(format!("Failed to create WPD device handle: {e}"))
                })?;
            let id_h = HSTRING::from(pnp_id);
            device
                .Open(&id_h, &client_info)
                .map_err(|e| AppError::Io(format!("Could not open iPhone via Windows PTP: {e}")))?;
            Ok(device)
        }
    }

    fn read_device_serial(props: &IPortableDeviceProperties) -> Option<String> {
        unsafe {
            let keys: IPortableDeviceKeyCollection =
                CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER).ok()?;
            keys.Add(&WPD_DEVICE_SERIAL_NUMBER).ok()?;
            let values = props.GetValues(WPD_DEVICE_OBJECT_ID, &keys).ok()?;
            let raw = values.GetStringValue(&WPD_DEVICE_SERIAL_NUMBER).ok()?;
            let serial = read_pwstr_and_free(raw);
            (!serial.is_empty()).then_some(serial)
        }
    }

    fn open_matching_iphone(udid: Option<&str>) -> Result<(String, IPortableDevice), AppError> {
        let candidates = list_apple_wpd_device_ids()?;
        if candidates.is_empty() {
            return Err(AppError::Io(
                "iPhone was not found in Windows Portable Devices (PTP). Unlock your iPhone and keep it plugged in over USB."
                    .to_string(),
            ));
        }

        let target_norm = udid.map(normalize_serial).filter(|s| !s.is_empty());
        let mut fallback: Option<(String, IPortableDevice)> = None;

        for (pnp_id, friendly) in candidates {
            let Ok(dev) = open_device(&pnp_id) else {
                continue;
            };
            if let Some(ref want) = target_norm {
                if let Ok(content) = unsafe { dev.Content() } {
                    if let Ok(props) = unsafe { content.Properties() } {
                        if let Some(serial) = read_device_serial(&props) {
                            let norm_serial = normalize_serial(&serial);
                            if norm_serial == *want
                                || norm_serial.contains(want)
                                || want.contains(&norm_serial)
                            {
                                return Ok((friendly, dev));
                            }
                        }
                    }
                }
            }
            if fallback.is_none() {
                fallback = Some((friendly, dev));
            }
        }

        fallback.ok_or_else(|| {
            AppError::Io(
                "Could not open iPhone via Windows PTP. Unlock your iPhone and tap Allow if prompted."
                    .to_string(),
            )
        })
    }

    fn enumerate_wpd_files(
        content: &IPortableDeviceContent,
    ) -> Result<Vec<WpdObjectInfo>, AppError> {
        unsafe {
            let props = content
                .Properties()
                .map_err(|e| AppError::Io(format!("Failed to access WPD properties: {e}")))?;
            let keys: IPortableDeviceKeyCollection =
                CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| AppError::Io(format!("WPD key collection failed: {e}")))?;
            let _ = keys.Add(&WPD_OBJECT_NAME);
            let _ = keys.Add(&WPD_OBJECT_ORIGINAL_FILE_NAME);
            let _ = keys.Add(&WPD_OBJECT_SIZE);
            let _ = keys.Add(&WPD_OBJECT_CONTENT_TYPE);
            let _ = keys.Add(&WPD_OBJECT_CAN_DELETE);

            let mut out = Vec::new();
            let mut stack: Vec<(String, usize)> = vec![("DEVICE".to_string(), 0)];

            while let Some((parent_id, depth)) = stack.pop() {
                if depth > MAX_WPD_DEPTH {
                    continue;
                }
                let parent_h = HSTRING::from(&parent_id);
                let Ok(enum_ids) = content.EnumObjects(0, &parent_h, None) else {
                    continue;
                };

                loop {
                    let mut batch = [PWSTR::null(); 32];
                    let mut fetched: u32 = 0;
                    let hr = enum_ids.Next(&mut batch, &mut fetched);
                    if fetched == 0 {
                        break;
                    }

                    for raw_id in batch.into_iter().take(fetched as usize) {
                        let obj_id = read_pwstr_and_free(raw_id);
                        if obj_id.is_empty() {
                            continue;
                        }
                        let obj_h = HSTRING::from(&obj_id);
                        let Ok(vals) = props.GetValues(&obj_h, &keys) else {
                            continue;
                        };

                        let content_type = vals.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).ok();
                        let is_container = matches!(
                            content_type,
                            Some(ct)
                                if ct == WPD_CONTENT_TYPE_FOLDER
                                    || ct == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT
                        );

                        if is_container {
                            stack.push((obj_id, depth + 1));
                            continue;
                        }

                        let orig_name = vals
                            .GetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME)
                            .ok()
                            .map(read_pwstr_and_free)
                            .filter(|s| !s.is_empty());
                        let obj_name = vals
                            .GetStringValue(&WPD_OBJECT_NAME)
                            .ok()
                            .map(read_pwstr_and_free)
                            .filter(|s| !s.is_empty());

                        let Some(file_name) = orig_name.or(obj_name) else {
                            continue;
                        };

                        let size = vals
                            .GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE)
                            .unwrap_or(0);
                        let can_delete = vals
                            .GetBoolValue(&WPD_OBJECT_CAN_DELETE)
                            .map(|b| b.as_bool())
                            .unwrap_or(true);

                        let media_kind = match content_type {
                            Some(ct) if ct == WPD_CONTENT_TYPE_IMAGE => MediaKind::Image,
                            Some(ct) if ct == WPD_CONTENT_TYPE_VIDEO => MediaKind::Video,
                            _ => classify_media_kind(&file_name),
                        };

                        out.push(WpdObjectInfo {
                            object_id: obj_id,
                            file_name,
                            size,
                            can_delete,
                            media_kind,
                        });
                    }

                    if hr != S_OK {
                        break;
                    }
                }
            }

            Ok(out)
        }
    }

    pub fn inspect(udid: Option<&str>) -> Result<(String, Vec<WpdObjectInfo>), AppError> {
        let (friendly, dev) = open_matching_iphone(udid)?;
        let content = unsafe {
            dev.Content()
                .map_err(|e| AppError::Io(format!("Failed to access iPhone PTP storage: {e}")))?
        };
        let files = enumerate_wpd_files(&content)?;
        Ok((friendly, files))
    }

    fn has_locked_sentinel_storage(content: &IPortableDeviceContent) -> bool {
        unsafe {
            let parent_h = HSTRING::from("DEVICE");
            let Ok(enum_ids) = content.EnumObjects(0, &parent_h, None) else {
                return false;
            };
            let mut batch = [PWSTR::null(); 8];
            let mut fetched = 0u32;
            let _ = enum_ids.Next(&mut batch, &mut fetched);
            let mut ids = Vec::new();
            for raw in batch.into_iter().take(fetched as usize) {
                let id = read_pwstr_and_free(raw);
                if !id.is_empty() {
                    ids.push(id);
                }
            }
            !ids.is_empty() && ids.iter().all(|id| id.eq_ignore_ascii_case("sFEEDFACE"))
        }
    }

    pub fn delete_targets(
        udid: Option<&str>,
        targets: &[WpdDeleteTarget],
    ) -> Result<UsbDeleteResult, AppError> {
        let (_friendly, dev) = open_matching_iphone(udid)?;
        let content = unsafe {
            dev.Content()
                .map_err(|e| AppError::Io(format!("Failed to access iPhone PTP storage: {e}")))?
        };
        if has_locked_sentinel_storage(&content) {
            return Err(AppError::Io(
                "Unlock your iPhone screen (and tap Allow if prompted) so Windows can delete Camera Roll photos via Apple PTP."
                    .to_string(),
            ));
        }
        let wpd_files = enumerate_wpd_files(&content)?;

        if wpd_files.is_empty() {
            return Err(AppError::Io(
                "iPhone photo storage is locked in Windows PTP. Unlock your iPhone screen and tap Allow if prompted, then try again."
                    .to_string(),
            ));
        }

        let mut deleted_paths = Vec::new();
        let mut failed = Vec::new();
        let mut to_delete: Vec<(&WpdDeleteTarget, String)> = Vec::new();

        for target in targets {
            match match_wpd_object(target, &wpd_files) {
                Ok(obj) => {
                    if !obj.can_delete {
                        failed.push(UsbDeleteFailure {
                            path: target.remote_path.clone(),
                            name: target.file_name.clone(),
                            reason: "iOS marked this item as read-only (often caused by iCloud Optimize Storage or synced albums).".to_string(),
                        });
                    } else {
                        to_delete.push((target, obj.object_id.clone()));
                    }
                }
                Err(reason) => {
                    failed.push(UsbDeleteFailure {
                        path: target.remote_path.clone(),
                        name: target.file_name.clone(),
                        reason: reason.to_string(),
                    });
                }
            }
        }

        if to_delete.is_empty() {
            return Ok(UsbDeleteResult {
                deleted_paths,
                failed,
            });
        }

        unsafe {
            let collection: IPortableDevicePropVariantCollection = CoCreateInstance(
                &PortableDevicePropVariantCollection,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .map_err(|e| AppError::Io(format!("WPD delete collection init failed: {e}")))?;

            for (_, obj_id) in &to_delete {
                let pv = PROPVARIANT::from(obj_id.as_str());
                collection
                    .Add(&pv)
                    .map_err(|e| AppError::Io(format!("WPD queue item failed: {e}")))?;
            }

            let mut results_opt: Option<IPortableDevicePropVariantCollection> = None;
            let delete_call = content.Delete(
                PORTABLE_DEVICE_DELETE_NO_RECURSION.0 as u32,
                &collection,
                &mut results_opt,
            );

            let mut per_item_errors: HashMap<usize, windows::core::HRESULT> = HashMap::new();
            if let Some(ref res_col) = results_opt {
                let mut res_count: u32 = 0;
                if res_col.GetCount((&raw mut res_count).cast_const()).is_ok() {
                    for idx in 0..(res_count as usize).min(to_delete.len()) {
                        let mut pv = PROPVARIANT::default();
                        if res_col
                            .GetAt(idx as u32, (&raw mut pv).cast_const())
                            .is_ok()
                        {
                            if let Ok(err_code) = i32::try_from(&pv) {
                                let hr = windows::core::HRESULT(err_code);
                                if hr.is_err() {
                                    per_item_errors.insert(idx, hr);
                                }
                            }
                        }
                    }
                }
            }

            match delete_call {
                Ok(()) => {
                    for (idx, (target, _)) in to_delete.iter().enumerate() {
                        if let Some(hr) = per_item_errors.get(&idx) {
                            failed.push(UsbDeleteFailure {
                                path: target.remote_path.clone(),
                                name: target.file_name.clone(),
                                reason: explain_wpd_hresult(*hr),
                            });
                        } else {
                            deleted_paths.push(target.remote_path.clone());
                        }
                    }
                }
                Err(err) => {
                    let fallback_reason = explain_wpd_hresult(err.code());
                    for (idx, (target, _)) in to_delete.iter().enumerate() {
                        let reason = per_item_errors
                            .get(&idx)
                            .map(|hr| explain_wpd_hresult(*hr))
                            .unwrap_or_else(|| fallback_reason.clone());
                        failed.push(UsbDeleteFailure {
                            path: target.remote_path.clone(),
                            name: target.file_name.clone(),
                            reason,
                        });
                    }
                }
            }
        }

        Ok(UsbDeleteResult {
            deleted_paths,
            failed,
        })
    }

    fn explain_wpd_hresult(hr: windows::core::HRESULT) -> String {
        if hr == E_ACCESSDENIED {
            "iPhone denied deletion (often happens when iCloud Optimize Storage is on or the screen is locked).".to_string()
        } else {
            format!(
                "iPhone refused deletion (PTP error 0x{:08X}). Keep your iPhone unlocked and try again.",
                hr.0 as u32
            )
        }
    }
}

#[cfg(target_os = "windows")]
fn delete_dcim_blocking(
    udid: Option<&str>,
    targets: &[WpdDeleteTarget],
) -> Result<UsbDeleteResult, AppError> {
    win_wpd::delete_targets(udid, targets)
}

#[cfg(not(target_os = "windows"))]
fn delete_dcim_blocking(
    _udid: Option<&str>,
    _targets: &[WpdDeleteTarget],
) -> Result<UsbDeleteResult, AppError> {
    Err(AppError::Io(
        "Deleting iPhone Camera Roll photos over PTP is only supported on Windows.".to_string(),
    ))
}

#[cfg(target_os = "windows")]
fn inspect_wpd_blocking(udid: Option<&str>) -> Result<(String, Vec<WpdObjectInfo>), AppError> {
    win_wpd::inspect(udid)
}

#[cfg(not(target_os = "windows"))]
fn inspect_wpd_blocking(_udid: Option<&str>) -> Result<(String, Vec<WpdObjectInfo>), AppError> {
    Err(AppError::Io(
        "WPD is only available on Windows.".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_name_size_and_ptp_transcoded_heic_without_confusing_live_photo_mov() {
        let objects = vec![
            WpdObjectInfo {
                object_id: "o1".to_string(),
                file_name: "IMG_4821.JPG".to_string(), // iOS PTP Automatic transcoded HEIC -> JPG
                size: 2_100_000,
                can_delete: true,
                media_kind: MediaKind::Image,
            },
            WpdObjectInfo {
                object_id: "o2".to_string(),
                file_name: "IMG_4821.MOV".to_string(), // Live Photo companion video
                size: 4_500_000,
                can_delete: true,
                media_kind: MediaKind::Video,
            },
            WpdObjectInfo {
                object_id: "o3".to_string(),
                file_name: "IMG_9000.HEIC".to_string(),
                size: 3_000_000,
                can_delete: true,
                media_kind: MediaKind::Image,
            },
        ];

        // HEIC target matches transcoded JPG still (o1), NEVER the MOV (o2)
        let heic_target = WpdDeleteTarget {
            remote_path: "/DCIM/104APPLE/IMG_4821.HEIC".to_string(),
            file_name: "IMG_4821.HEIC".to_string(),
            size: 3_240_000,
        };
        assert_eq!(
            match_wpd_object(&heic_target, &objects).unwrap().object_id,
            "o1"
        );

        // MOV target matches MOV (o2)
        let mov_target = WpdDeleteTarget {
            remote_path: "/DCIM/104APPLE/IMG_4821.MOV".to_string(),
            file_name: "IMG_4821.MOV".to_string(),
            size: 4_500_000,
        };
        assert_eq!(
            match_wpd_object(&mov_target, &objects).unwrap().object_id,
            "o2"
        );

        // Exact HEIC match
        let exact = WpdDeleteTarget {
            remote_path: "/DCIM/104APPLE/IMG_9000.HEIC".to_string(),
            file_name: "IMG_9000.HEIC".to_string(),
            size: 3_000_000,
        };
        assert_eq!(match_wpd_object(&exact, &objects).unwrap().object_id, "o3");
    }

    #[test]
    fn refuses_ambiguous_stem_matches_for_safety() {
        let objects = vec![
            WpdObjectInfo {
                object_id: "o1".to_string(),
                file_name: "IMG_1000.JPG".to_string(),
                size: 1000,
                can_delete: true,
                media_kind: MediaKind::Image,
            },
            WpdObjectInfo {
                object_id: "o2".to_string(),
                file_name: "IMG_1000.PNG".to_string(),
                size: 2000,
                can_delete: true,
                media_kind: MediaKind::Image,
            },
        ];

        let target = WpdDeleteTarget {
            remote_path: "/DCIM/100APPLE/IMG_1000.HEIC".to_string(),
            file_name: "IMG_1000.HEIC".to_string(),
            size: 1500,
        };
        assert!(match_wpd_object(&target, &objects).is_err());
    }

    #[tokio::test]
    #[ignore = "live hardware read-only diagnostic"]
    async fn live_probe_connected_iphone_wpd() {
        let (name, files) = inspect_wpd_iphone(None).await.unwrap();
        println!("WPD Device: {name} | Total files: {}", files.len());
        let deletable = files.iter().filter(|f| f.can_delete).count();
        println!("Deletable count: {deletable}/{}", files.len());
        for f in files.iter().take(10) {
            println!(
                "  id={} name={} size={} can_delete={} kind={:?}",
                f.object_id, f.file_name, f.size, f.can_delete, f.media_kind
            );
        }
    }
}
