use crate::error::AppError;
use qrcode::render::svg;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering};

/// Snapshot of Windows' built-in Direct PC Hotspot (Mobile Hotspot / Wi-Fi Direct SoftAP).
///
/// When a home, college, or office router isolates Wi-Fi clients from talking to each other,
/// turning on Direct PC Hotspot lets the iPhone connect straight to the Windows PC over a local
/// Wi-Fi link (`192.168.137.1`) with zero router changes and zero cloud servers.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PcHotspotStatus {
    pub supported: bool,
    pub active: bool,
    pub ssid: Option<String>,
    pub passphrase: Option<String>,
    pub wifi_qr_svg: Option<String>,
    pub client_count: u32,
    pub ip: Option<String>,
    pub started_by_app: bool,
}

/// Manages the lifecycle of Windows' built-in Direct PC Hotspot without requiring admin rights.
pub struct PcHotspotController {
    started_by_app: AtomicBool,
}

impl Default for PcHotspotController {
    fn default() -> Self {
        Self::new()
    }
}

impl PcHotspotController {
    #[must_use]
    pub fn new() -> Self {
        Self {
            started_by_app: AtomicBool::new(false),
        }
    }

    #[must_use]
    pub fn started_by_app(&self) -> bool {
        self.started_by_app.load(Ordering::Acquire)
    }

    /// Queries the current Windows Mobile Hotspot state without blocking the Tokio runtime.
    pub async fn status(&self) -> PcHotspotStatus {
        let owned = self.started_by_app();
        tokio::task::spawn_blocking(move || query_hotspot_status_blocking(owned))
            .await
            .unwrap_or_default()
    }

    /// Starts Windows Mobile Hotspot directly via WinRT and waits briefly for the
    /// `192.168.137.1` virtual adapter IP to become ready.
    pub async fn start(&self) -> Result<PcHotspotStatus, AppError> {
        let already_active = self.status().await.active;
        let res = tokio::task::spawn_blocking(start_hotspot_blocking)
            .await
            .map_err(|e| AppError::Internal(format!("hotspot task join failed: {e}")))??;

        if !already_active && res.active {
            self.started_by_app.store(true, Ordering::Release);
        }

        // Wait up to 6 seconds for the Windows ICS virtual adapter IP (typically 192.168.137.1)
        // to settle on the interface list.
        for _ in 0..15 {
            if detect_pc_hotspot_ip().is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        }

        let owned = self.started_by_app();
        Ok(
            tokio::task::spawn_blocking(move || query_hotspot_status_blocking(owned))
                .await
                .unwrap_or(res),
        )
    }

    /// Stops Windows Mobile Hotspot directly via WinRT.
    pub async fn stop(&self) -> Result<PcHotspotStatus, AppError> {
        let res = tokio::task::spawn_blocking(stop_hotspot_blocking)
            .await
            .map_err(|e| AppError::Internal(format!("hotspot task join failed: {e}")))??;
        self.started_by_app.store(false, Ordering::Release);
        Ok(res)
    }
}

/// Identifies whether an interface + IPv4 address belongs to Windows Mobile Hotspot
/// (`Microsoft Wi-Fi Direct Virtual Adapter`, typically `Local Area Connection*` with `192.168.137.x`).
#[must_use]
pub fn is_pc_hotspot_interface(name: &str, v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    let is_ics_subnet = octets[0] == 192 && octets[1] == 168 && octets[2] == 137;
    if !is_ics_subnet {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    octets[3] == 1
        || lower.contains("local area connection*")
        || lower.contains("wi-fi direct")
        || lower.contains("wifi direct")
        || lower.contains("hotspot")
}

/// Returns the active IPv4 address of Windows Mobile Hotspot if currently up.
#[must_use]
pub fn detect_pc_hotspot_ip() -> Option<IpAddr> {
    let ifaces = local_ip_address::list_afinet_netifas().ok()?;
    for (name, ip) in ifaces {
        if let IpAddr::V4(v4) = ip {
            if is_pc_hotspot_interface(&name, v4) {
                return Some(IpAddr::V4(v4));
            }
        }
    }
    None
}

/// Escapes special characters in `WIFI:` QR fields per the ZXing / Apple Camera specification.
#[must_use]
pub fn escape_wifi_qr_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | ';' | ',' | ':' | '"') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Builds a standard `WIFI:` QR payload recognized natively by the iPhone Camera app.
#[must_use]
pub fn build_wifi_join_payload(ssid: &str, passphrase: &str) -> String {
    let escaped_ssid = escape_wifi_qr_field(ssid);
    if passphrase.is_empty() {
        format!("WIFI:T:nopass;S:{escaped_ssid};;")
    } else {
        let escaped_pass = escape_wifi_qr_field(passphrase);
        format!("WIFI:T:WPA;S:{escaped_ssid};P:{escaped_pass};;")
    }
}

#[must_use]
fn generate_wifi_join_qr_svg(ssid: &str, passphrase: &str) -> Option<String> {
    let payload = build_wifi_join_payload(ssid, passphrase);
    QrCode::new(payload.as_bytes()).ok().map(|code| {
        code.render::<svg::Color<'_>>()
            .min_dimensions(160, 160)
            .dark_color(svg::Color("#111827"))
            .light_color(svg::Color("#ffffff"))
            .build()
    })
}

/// Opens the built-in Windows Mobile Hotspot settings page as a fallback.
#[cfg(target_os = "windows")]
pub fn open_hotspot_settings() -> Result<(), AppError> {
    std::process::Command::new("explorer")
        .arg("ms-settings:network-mobilehotspot")
        .spawn()
        .map_err(|e| AppError::from_io_error(&e))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn open_hotspot_settings() -> Result<(), AppError> {
    Ok(())
}

#[cfg(target_os = "windows")]
mod winrt_impl {
    use super::*;
    use windows::Networking::Connectivity::{ConnectionProfile, NetworkInformation};
    use windows::Networking::NetworkOperators::{
        NetworkOperatorTetheringManager, TetheringCapability, TetheringOperationStatus,
        TetheringOperationalState,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    fn ensure_com_init() {
        unsafe {
            // S_OK, S_FALSE, or RPC_E_CHANGED_MODE are all safe to proceed with WinRT calls.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn find_tethering_manager(
    ) -> Result<(ConnectionProfile, NetworkOperatorTetheringManager), AppError> {
        ensure_com_init();

        if let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() {
            if let Ok(manager) =
                NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile)
            {
                return Ok((profile, manager));
            }
        }

        if let Ok(profiles) = NetworkInformation::GetConnectionProfiles() {
            let count = profiles.Size().unwrap_or(0);
            for idx in 0..count {
                if let Ok(profile) = profiles.GetAt(idx) {
                    if let Ok(manager) =
                        NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile)
                    {
                        return Ok((profile, manager));
                    }
                }
            }
        }

        Err(AppError::Io(
            "No active network adapter found to share a Direct PC Hotspot. Connect your PC to any Wi-Fi or Ethernet network first, or connect your PC to your iPhone's Personal Hotspot."
                .to_string(),
        ))
    }

    pub fn query_status(started_by_app: bool) -> PcHotspotStatus {
        let Ok((profile, manager)) = find_tethering_manager() else {
            // Even without a WinRT profile, reflect if a hotspot adapter IP is somehow active.
            let ip = detect_pc_hotspot_ip().map(|addr| addr.to_string());
            return PcHotspotStatus {
                supported: false,
                active: ip.is_some(),
                ip,
                started_by_app,
                ..PcHotspotStatus::default()
            };
        };

        let cap =
            NetworkOperatorTetheringManager::GetTetheringCapabilityFromConnectionProfile(&profile)
                .ok();
        let state = manager
            .TetheringOperationalState()
            .unwrap_or(TetheringOperationalState::Off);
        let active = state == TetheringOperationalState::On;
        let supported = active || cap == Some(TetheringCapability::Enabled);
        let ip = detect_pc_hotspot_ip().map(|addr| addr.to_string());

        if !active {
            return PcHotspotStatus {
                supported,
                active: false,
                ssid: None,
                passphrase: None,
                wifi_qr_svg: None,
                client_count: 0,
                ip,
                started_by_app: false,
            };
        }

        let (ssid, passphrase, wifi_qr_svg) = match manager.GetCurrentAccessPointConfiguration() {
            Ok(cfg) => {
                let s = cfg
                    .Ssid()
                    .ok()
                    .map(|v| v.to_string_lossy())
                    .unwrap_or_default();
                let p = cfg
                    .Passphrase()
                    .ok()
                    .map(|v| v.to_string_lossy())
                    .unwrap_or_default();
                let qr = if !s.is_empty() {
                    generate_wifi_join_qr_svg(&s, &p)
                } else {
                    None
                };
                (
                    (!s.is_empty()).then_some(s),
                    (!p.is_empty()).then_some(p),
                    qr,
                )
            }
            Err(_) => (None, None, None),
        };

        let client_count = manager.ClientCount().unwrap_or(0);

        PcHotspotStatus {
            supported: true,
            active: true,
            ssid,
            passphrase,
            wifi_qr_svg,
            client_count,
            ip,
            started_by_app,
        }
    }

    pub fn start_hotspot() -> Result<PcHotspotStatus, AppError> {
        let (_, manager) = find_tethering_manager()?;
        if manager.TetheringOperationalState().ok() == Some(TetheringOperationalState::On) {
            return Ok(query_status(false));
        }

        let op = manager
            .StartTetheringAsync()
            .map_err(|e| AppError::Io(format!("Unable to start PC Hotspot: {e}")))?;
        let res = op
            .join()
            .map_err(|e| AppError::Io(format!("PC Hotspot startup failed: {e}")))?;
        let status = res
            .Status()
            .map_err(|e| AppError::Io(format!("PC Hotspot status unavailable: {e}")))?;

        if status != TetheringOperationStatus::Success {
            return Err(AppError::Io(format!(
                "Windows could not start Direct PC Hotspot ({status:?}). You can also open Windows Mobile Hotspot settings or connect your PC to your iPhone's Personal Hotspot."
            )));
        }

        Ok(query_status(true))
    }

    pub fn stop_hotspot() -> Result<PcHotspotStatus, AppError> {
        let (_, manager) = find_tethering_manager()?;
        if manager.TetheringOperationalState().ok() == Some(TetheringOperationalState::Off) {
            return Ok(query_status(false));
        }

        let op = manager
            .StopTetheringAsync()
            .map_err(|e| AppError::Io(format!("Unable to stop PC Hotspot: {e}")))?;
        let res = op
            .join()
            .map_err(|e| AppError::Io(format!("PC Hotspot stop failed: {e}")))?;
        let status = res
            .Status()
            .map_err(|e| AppError::Io(format!("PC Hotspot stop status unavailable: {e}")))?;

        if status != TetheringOperationStatus::Success {
            return Err(AppError::Io(format!(
                "Windows could not stop Direct PC Hotspot ({status:?})."
            )));
        }

        Ok(query_status(false))
    }
}

#[cfg(target_os = "windows")]
fn query_hotspot_status_blocking(started_by_app: bool) -> PcHotspotStatus {
    winrt_impl::query_status(started_by_app)
}

#[cfg(not(target_os = "windows"))]
fn query_hotspot_status_blocking(_started_by_app: bool) -> PcHotspotStatus {
    PcHotspotStatus::default()
}

#[cfg(target_os = "windows")]
fn start_hotspot_blocking() -> Result<PcHotspotStatus, AppError> {
    winrt_impl::start_hotspot()
}

#[cfg(not(target_os = "windows"))]
fn start_hotspot_blocking() -> Result<PcHotspotStatus, AppError> {
    Err(AppError::Io(
        "Direct PC Hotspot is only available on Windows.".to_string(),
    ))
}

#[cfg(target_os = "windows")]
fn stop_hotspot_blocking() -> Result<PcHotspotStatus, AppError> {
    winrt_impl::stop_hotspot()
}

#[cfg(not(target_os = "windows"))]
fn stop_hotspot_blocking() -> Result<PcHotspotStatus, AppError> {
    Ok(PcHotspotStatus::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_special_characters_in_wifi_qr_payload() {
        assert_eq!(
            build_wifi_join_payload("PC;Hotspot:1", r#"a,b"c\d"#),
            r#"WIFI:T:WPA;S:PC\;Hotspot\:1;P:a\,b\"c\\d;;"#
        );
        assert_eq!(
            build_wifi_join_payload("OpenNet", ""),
            "WIFI:T:nopass;S:OpenNet;;"
        );
    }

    #[test]
    fn detects_windows_mobile_hotspot_subnet_and_ignores_link_local() {
        assert!(is_pc_hotspot_interface(
            "Local Area Connection* 10",
            Ipv4Addr::new(192, 168, 137, 1)
        ));
        assert!(!is_pc_hotspot_interface(
            "Local Area Connection* 9",
            Ipv4Addr::new(169, 254, 24, 94)
        ));
        assert!(!is_pc_hotspot_interface(
            "Wi-Fi",
            Ipv4Addr::new(192, 168, 29, 57)
        ));
    }

    #[test]
    fn generates_svg_for_wifi_join_qr() {
        let svg = generate_wifi_join_qr_svg("DESKTOP-TEST", "12345678").unwrap();
        assert!(svg.contains("<svg"));
    }
}
