use crate::error::{AppError, UiError};
use crate::media::convert_file_to_jpg_if_needed;
use crate::security::path_guard::{resolve_unique_destination, sanitize_filename};
use crate::security::token::SessionToken;
use crate::storage::stream_writer::PartFileWriter;
use crate::transfer::manager::{TransferExecutionHandle, TransferManager};
use crate::transfer::state::{now_unix_ms, TransferStatus};
use crate::wifi::hotspot::{is_pc_hotspot_interface, PcHotspotController, PcHotspotStatus};
use crate::wifi::mdns::{MdnsAdvertiser, MDNS_SERVICE_TYPE};
use axum::body::Body;
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::serve::{IncomingStream, Listener};
use axum::{Json, Router};
use flate2::write::GzEncoder;
use flate2::Compression;
use futures_util::TryStreamExt;
use qrcode::render::svg;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, oneshot, Mutex, RwLock};
use tokio_util::io::StreamReader;
use tokio_util::sync::CancellationToken;
use tower_http::limit::RequestBodyLimitLayer;
use tracing::{info, warn};

const UPLOAD_PAGE_HTML: &str = include_str!("upload_page.html");
const MAX_JSON_BODY_BYTES: usize = 64 * 1024;
const MAX_DIAG_LOG_BYTES: u64 = 32 * 1024;
const NETWORK_WATCH_INTERVAL: Duration = Duration::from_secs(2);

static UPLOAD_PAGE_HTML_GZIP: OnceLock<Vec<u8>> = OnceLock::new();

fn upload_page_gzipped() -> &'static [u8] {
    UPLOAD_PAGE_HTML_GZIP.get_or_init(|| {
        let mut encoder = GzEncoder::new(Vec::with_capacity(8192), Compression::default());
        let _ = encoder.write_all(UPLOAD_PAGE_HTML.as_bytes());
        encoder.finish().unwrap_or_default()
    })
}

fn wifi_diag_log_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".bandrop")))?;
    Some(base.join("BanDrop").join("wifi_diag.log"))
}

fn reset_wifi_diag(line: &str) {
    let Some(path) = wifi_diag_log_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, format!("[{}] {line}\n", now_unix_ms()));
}

fn append_wifi_diag(line: &str) {
    let Some(path) = wifi_diag_log_path() else {
        return;
    };
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() >= MAX_DIAG_LOG_BYTES {
            return;
        }
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "[{}] {line}", now_unix_ms());
    }
}

/// Classification of a detected local IPv4 interface used for Wi-Fi Drop.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WifiNetworkKind {
    PcHotspot,
    PhoneHotspot,
    Wifi,
    Ethernet,
    Other,
}

/// A reachable local IPv4 endpoint the user can point their iPhone QR code at.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WifiAddressOption {
    pub ip: String,
    pub interface_name: String,
    pub label: String,
    pub kind: WifiNetworkKind,
    pub recommended: bool,
}

/// Snapshot of the local Wi-Fi HTTP + mDNS server state exposed to the desktop UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WifiServerStatus {
    pub running: bool,
    pub url: Option<String>,
    pub qr_svg: Option<String>,
    pub session_token: Option<String>,
    pub lan_ip: Option<String>,
    pub wifi_ssid: Option<String>,
    pub network_kind: Option<WifiNetworkKind>,
    pub available_addresses: Vec<WifiAddressOption>,
    pub hotspot: PcHotspotStatus,
    pub port: u16,
    pub mdns_service: Option<String>,
    pub firewall_hint: String,
}

/// Active/recent Wi-Fi peer device observed by the server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WifiPeer {
    pub id: String,
    pub device_name: String,
    pub remote_ip: String,
    pub last_seen_ms: u64,
}

struct PendingUploadTicket {
    file_name: String,
    expected_size: Option<u64>,
    approval_rx: oneshot::Receiver<bool>,
    approved: bool,
    handle: TransferExecutionHandle,
}

struct ServerState {
    token: SessionToken,
    transfer_manager: TransferManager,
    download_dir: Arc<RwLock<PathBuf>>,
    auto_convert_heic: Arc<RwLock<bool>>,
    tickets: Mutex<HashMap<String, PendingUploadTicket>>,
    peers: Mutex<HashMap<String, WifiPeer>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferRequestBody {
    file_name: String,
    size_bytes: Option<u64>,
    device_name: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferRequestResponse {
    transfer_id: String,
    status: TransferStatus,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferStatusResponse {
    transfer_id: String,
    status: TransferStatus,
    error: Option<UiError>,
}

/// Peer socket address extracted from [`LocalOnlyListener`] connections.
#[derive(Debug, Clone, Copy)]
struct PeerAddr(SocketAddr);

impl Connected<IncomingStream<'_, LocalOnlyListener>> for PeerAddr {
    fn connect_info(stream: IncomingStream<'_, LocalOnlyListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

/// TCP listener wrapper that listens on all local adapters (`0.0.0.0:<port>`) so switches between
/// Wi-Fi, iPhone Personal Hotspot, and Direct PC Hotspot work instantly without restarting sockets,
/// while dropping any non-local peer at the TCP accept boundary before HTTP parsing begins.
struct LocalOnlyListener {
    inner: TcpListener,
}

impl Listener for LocalOnlyListener {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.inner.accept().await {
                Ok((stream, addr)) => {
                    if !is_local_peer(addr.ip()) {
                        append_wifi_diag("TCP REJECT non-local peer");
                        drop(stream);
                        continue;
                    }
                    let _ = stream.set_nodelay(true);
                    append_wifi_diag(&format!("TCP ACCEPT peer={}", addr.ip()));
                    return (stream, addr);
                }
                Err(err) => {
                    if is_transient_accept_error(&err) {
                        continue;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

fn is_transient_accept_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
    )
}

/// Manages the lifecycle of the local Axum HTTP upload server, live network watcher,
/// mDNS advertiser, and optional Direct PC Hotspot.
pub struct WifiServerController {
    transfer_manager: TransferManager,
    download_dir: Arc<RwLock<PathBuf>>,
    auto_convert_heic: Arc<RwLock<bool>>,
    cached_ssid: Arc<RwLock<Option<String>>>,
    cached_hotspot: Arc<RwLock<PcHotspotStatus>>,
    ssid_refreshing: Arc<AtomicBool>,
    hotspot: Arc<PcHotspotController>,
    status_tx: broadcast::Sender<WifiServerStatus>,
    active: Arc<Mutex<Option<ActiveWifiServer>>>,
}

struct ActiveWifiServer {
    status: Arc<RwLock<WifiServerStatus>>,
    preferred_ip: Arc<RwLock<Option<String>>>,
    mdns_enabled: bool,
    port: u16,
    shutdown: CancellationToken,
    mdns: Arc<Mutex<Option<MdnsAdvertiser>>>,
    peers_state: Arc<ServerState>,
    join_handle: tokio::task::JoinHandle<()>,
    watcher_handle: tokio::task::JoinHandle<()>,
}

impl WifiServerController {
    #[must_use]
    pub fn new(
        transfer_manager: TransferManager,
        download_dir: Arc<RwLock<PathBuf>>,
        auto_convert_heic: Arc<RwLock<bool>>,
    ) -> Self {
        let (status_tx, _) = broadcast::channel(32);
        Self {
            transfer_manager,
            download_dir,
            auto_convert_heic,
            cached_ssid: Arc::new(RwLock::new(None)),
            cached_hotspot: Arc::new(RwLock::new(PcHotspotStatus::default())),
            ssid_refreshing: Arc::new(AtomicBool::new(false)),
            hotspot: Arc::new(PcHotspotController::new()),
            status_tx,
            active: Arc::new(Mutex::new(None)),
        }
    }

    /// Subscribes to live [`WifiServerStatus`] updates (startup, network switches, hotspot, mDNS, stop).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<WifiServerStatus> {
        self.status_tx.subscribe()
    }

    /// Asynchronously pre-warms the gzipped mobile upload page, cached Wi-Fi SSID, and hotspot capability.
    pub fn prewarm(&self) {
        let cached_ssid = self.cached_ssid.clone();
        let cached_hotspot = self.cached_hotspot.clone();
        let ssid_refreshing = self.ssid_refreshing.clone();
        let hotspot = self.hotspot.clone();
        let active = self.active.clone();
        let status_tx = self.status_tx.clone();

        let task = async move {
            let should_detect_ssid = !ssid_refreshing.swap(true, Ordering::AcqRel);
            let (detected_ssid, hotspot_status) = tokio::join!(
                async {
                    if !should_detect_ssid {
                        return None;
                    }
                    let res = tokio::task::spawn_blocking(|| {
                        let _ = upload_page_gzipped();
                        detect_active_wifi_ssid()
                    })
                    .await
                    .ok()
                    .flatten();
                    ssid_refreshing.store(false, Ordering::Release);
                    res
                },
                hotspot.status(),
            );

            let ssid_changed = if should_detect_ssid {
                let mut guard = cached_ssid.write().await;
                if *guard != detected_ssid {
                    *guard = detected_ssid.clone();
                    true
                } else {
                    false
                }
            } else {
                false
            };

            let hotspot_changed = {
                let mut guard = cached_hotspot.write().await;
                if *guard != hotspot_status {
                    *guard = hotspot_status.clone();
                    true
                } else {
                    false
                }
            };

            if ssid_changed || hotspot_changed {
                let ssid_now = cached_ssid.read().await.clone();
                let hotspot_now = cached_hotspot.read().await.clone();
                let guard = active.lock().await;
                if let Some(running) = guard.as_ref() {
                    let updated = {
                        let mut st = running.status.write().await;
                        let mut dirty = false;
                        if should_detect_ssid && st.wifi_ssid != ssid_now {
                            st.wifi_ssid = ssid_now;
                            dirty = true;
                        }
                        if st.hotspot != hotspot_now {
                            st.hotspot = hotspot_now;
                            dirty = true;
                        }
                        dirty.then(|| st.clone())
                    };
                    if let Some(status) = updated {
                        let _ = status_tx.send(status);
                    }
                } else {
                    let _ = status_tx.send(Self::build_stopped_status(ssid_now, hotspot_now));
                }
            }
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(task);
        } else {
            tauri::async_runtime::spawn(task);
        }
    }

    /// Starts the local LAN HTTP server bound across all local adapters (`0.0.0.0:<port>` with
    /// local-peer enforcement) and launches live network-change monitoring + optional mDNS.
    pub async fn start(
        &self,
        requested_port: u16,
        mdns_enabled: bool,
    ) -> Result<WifiServerStatus, AppError> {
        let mut guard = self.active.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.status.read().await.clone());
        }

        let available_addresses = list_local_lan_addresses();
        let primary = available_addresses.first().cloned().ok_or_else(|| {
            AppError::Io("No private local Wi-Fi or LAN IPv4 address detected".to_string())
        })?;
        let lan_ip: IpAddr = primary
            .ip
            .parse()
            .map_err(|_| AppError::Io("Invalid local LAN IPv4 address".to_string()))?;

        // Bind across all local interfaces so switching to iPhone Personal Hotspot (172.20.10.x)
        // or Direct PC Hotspot (192.168.137.1) works instantly with zero socket restart.
        // Non-local peers are rejected immediately at the TCP accept boundary and in every route.
        let bind_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, requested_port));
        let listener = bind_local_listener(bind_addr).await?;
        let actual_port = listener
            .local_addr()
            .map_err(|e| AppError::from_io_error(&e))?
            .port();

        let token = SessionToken::generate();
        let url = format!("http://{lan_ip}:{actual_port}/?token={}", token.expose());
        let qr_svg = generate_qr_svg(&url);
        let wifi_ssid = self.cached_ssid.read().await.clone();
        let hotspot_status = self.cached_hotspot.read().await.clone();

        let status = WifiServerStatus {
            running: true,
            url: Some(url),
            qr_svg,
            session_token: Some(token.expose().to_string()),
            lan_ip: Some(lan_ip.to_string()),
            wifi_ssid,
            network_kind: Some(primary.kind),
            available_addresses: available_addresses.clone(),
            hotspot: hotspot_status,
            port: actual_port,
            mdns_service: None,
            firewall_hint: firewall_hint_for_kind(primary.kind),
        };

        let status_arc = Arc::new(RwLock::new(status.clone()));
        let preferred_ip = Arc::new(RwLock::new(None));
        let mdns_arc: Arc<Mutex<Option<MdnsAdvertiser>>> = Arc::new(Mutex::new(None));

        let state = Arc::new(ServerState {
            token,
            transfer_manager: self.transfer_manager.clone(),
            download_dir: self.download_dir.clone(),
            auto_convert_heic: self.auto_convert_heic.clone(),
            tickets: Mutex::new(HashMap::new()),
            peers: Mutex::new(HashMap::new()),
        });

        let router = build_router(state.clone());
        let shutdown = CancellationToken::new();
        let shutdown_signal = shutdown.clone();
        reset_wifi_diag(&format!(
            "SERVER START bind=0.0.0.0:{actual_port} primary={lan_ip} kind={:?} addrs={}",
            primary.kind,
            available_addresses.len()
        ));

        let local_listener = LocalOnlyListener { inner: listener };

        let join_handle = tokio::spawn(async move {
            let service = router.into_make_service_with_connect_info::<PeerAddr>();
            if let Err(err) = axum::serve(local_listener, service)
                .with_graceful_shutdown(async move {
                    shutdown_signal.cancelled().await;
                })
                .await
            {
                append_wifi_diag(&format!("SERVER EXIT err={err}"));
                warn!("Wi-Fi HTTP server exited with error: {err}");
            }
        });

        // Background watcher: keeps QR code, IP, SSID, mDNS, and Direct PC Hotspot status in sync
        // whenever the user switches Wi-Fi, connects to iPhone Personal Hotspot, or toggles PC Hotspot.
        let watcher_handle = spawn_network_watcher(NetworkWatcherCtx {
            status: status_arc.clone(),
            preferred_ip: preferred_ip.clone(),
            cached_ssid: self.cached_ssid.clone(),
            cached_hotspot: self.cached_hotspot.clone(),
            hotspot: self.hotspot.clone(),
            mdns: mdns_arc.clone(),
            status_tx: self.status_tx.clone(),
            shutdown: shutdown.clone(),
            token_value: state.token.expose().to_string(),
            port: actual_port,
            mdns_enabled,
            initial_addrs: available_addresses,
        });

        info!(
            port = actual_port,
            kind = ?primary.kind,
            "Wi-Fi upload server started on local interfaces"
        );
        *guard = Some(ActiveWifiServer {
            status: status_arc.clone(),
            preferred_ip,
            mdns_enabled,
            port: actual_port,
            shutdown: shutdown.clone(),
            mdns: mdns_arc.clone(),
            peers_state: state,
            join_handle,
            watcher_handle,
        });
        drop(guard);

        let _ = self.status_tx.send(status.clone());

        // Background task 1: refresh active Wi-Fi SSID & hotspot status without blocking startup.
        let cached_ssid_ref = self.cached_ssid.clone();
        let cached_hotspot_ref = self.cached_hotspot.clone();
        let ssid_refreshing_ref = self.ssid_refreshing.clone();
        let hotspot_ref = self.hotspot.clone();
        let status_ref_ssid = status_arc.clone();
        let status_tx_ssid = self.status_tx.clone();
        let shutdown_ssid = shutdown.clone();
        tokio::spawn(async move {
            if shutdown_ssid.is_cancelled() {
                return;
            }
            let should_detect_ssid = !ssid_refreshing_ref.swap(true, Ordering::AcqRel);
            let (detected, hs) = tokio::join!(
                async {
                    if !should_detect_ssid {
                        return None;
                    }
                    let res = tokio::task::spawn_blocking(|| {
                        let _ = upload_page_gzipped();
                        detect_active_wifi_ssid()
                    })
                    .await
                    .ok()
                    .flatten();
                    ssid_refreshing_ref.store(false, Ordering::Release);
                    res
                },
                hotspot_ref.status(),
            );

            if should_detect_ssid {
                *cached_ssid_ref.write().await = detected.clone();
            }
            *cached_hotspot_ref.write().await = hs.clone();

            if shutdown_ssid.is_cancelled() {
                return;
            }
            let updated = {
                let mut st = status_ref_ssid.write().await;
                let mut dirty = false;
                if should_detect_ssid && st.wifi_ssid != detected {
                    st.wifi_ssid = detected;
                    dirty = true;
                }
                if st.hotspot != hs {
                    st.hotspot = hs;
                    dirty = true;
                }
                dirty.then(|| st.clone())
            };
            if let Some(updated_status) = updated {
                if !shutdown_ssid.is_cancelled() {
                    let _ = status_tx_ssid.send(updated_status);
                }
            }
        });

        // Background task 2: start mDNS advertisement asynchronously if enabled.
        if mdns_enabled {
            spawn_mdns_refresh(
                mdns_arc,
                status_arc,
                self.status_tx.clone(),
                shutdown,
                lan_ip,
                actual_port,
            );
        }

        Ok(status)
    }

    pub async fn stop(&self) -> WifiServerStatus {
        let active_opt = {
            let mut guard = self.active.lock().await;
            guard.take()
        };
        if let Some(active) = active_opt {
            active.shutdown.cancel();
            let mdns_opt = active.mdns.lock().await.take();
            if let Some(mdns) = mdns_opt {
                tokio::task::spawn_blocking(move || mdns.stop());
            }
            let _ = active.watcher_handle.await;
            let _ = active.join_handle.await;
            info!("Wi-Fi upload server stopped");
        }
        let stopped = self.stopped_status().await;
        let _ = self.status_tx.send(stopped.clone());
        stopped
    }

    pub async fn status(&self) -> WifiServerStatus {
        let guard = self.active.lock().await;
        match guard.as_ref() {
            Some(active) => active.status.read().await.clone(),
            None => {
                drop(guard);
                self.stopped_status().await
            }
        }
    }

    /// Manually selects one of the active local IPv4 addresses for the QR code & link.
    pub async fn select_address(&self, requested_ip: &str) -> Result<WifiServerStatus, AppError> {
        let clean = requested_ip.trim();
        let parsed: IpAddr = clean
            .parse()
            .map_err(|_| AppError::Io("Invalid IPv4 address selected".to_string()))?;

        let addrs = list_local_lan_addresses();
        let Some(chosen) = addrs.iter().find(|opt| opt.ip == clean).cloned() else {
            return Err(AppError::Io(
                "Selected network interface is no longer active".to_string(),
            ));
        };

        let guard = self.active.lock().await;
        let Some(active) = guard.as_ref() else {
            return Err(AppError::Io("Wi-Fi Drop server is not running".to_string()));
        };

        *active.preferred_ip.write().await = Some(chosen.ip.clone());
        let token_str = active.peers_state.token.expose().to_string();
        let url = format!("http://{}:{}/?token={token_str}", chosen.ip, active.port);
        let qr_svg = generate_qr_svg(&url);

        let updated = {
            let mut st = active.status.write().await;
            st.lan_ip = Some(chosen.ip.clone());
            st.url = Some(url);
            st.qr_svg = qr_svg;
            st.network_kind = Some(chosen.kind);
            st.available_addresses = addrs;
            st.firewall_hint = firewall_hint_for_kind(chosen.kind);
            st.clone()
        };

        append_wifi_diag(&format!(
            "MANUAL SELECT ip={} kind={:?}",
            chosen.ip, chosen.kind
        ));

        if active.mdns_enabled {
            spawn_mdns_refresh(
                active.mdns.clone(),
                active.status.clone(),
                self.status_tx.clone(),
                active.shutdown.clone(),
                parsed,
                active.port,
            );
        }

        drop(guard);
        let _ = self.status_tx.send(updated.clone());
        Ok(updated)
    }

    /// Starts Windows' built-in Direct PC Hotspot (`192.168.137.1`), ensures the Wi-Fi server
    /// is listening, and immediately switches the QR code to the direct hotspot IP.
    pub async fn start_pc_hotspot(
        &self,
        default_port: u16,
        mdns_enabled: bool,
    ) -> Result<WifiServerStatus, AppError> {
        let hs = self.hotspot.start().await?;
        *self.cached_hotspot.write().await = hs.clone();

        let is_running = self.active.lock().await.is_some();
        if !is_running {
            self.start(default_port, mdns_enabled).await?;
        }

        // Clear any previous manual IP override so Direct PC Hotspot (192.168.137.1) takes priority.
        if let Some(active) = self.active.lock().await.as_ref() {
            *active.preferred_ip.write().await = None;
        }

        Ok(self.refresh_network_now(Some(hs)).await)
    }

    /// Stops Direct PC Hotspot and immediately refreshes the active Wi-Fi Drop address back to Wi-Fi/LAN.
    pub async fn stop_pc_hotspot(&self) -> Result<WifiServerStatus, AppError> {
        let hs = self.hotspot.stop().await?;
        *self.cached_hotspot.write().await = hs.clone();

        if let Some(active) = self.active.lock().await.as_ref() {
            *active.preferred_ip.write().await = None;
        }

        Ok(self.refresh_network_now(Some(hs)).await)
    }

    /// Immediately re-evaluates local interfaces, hotspot state, QR SVG, and broadcasts if changed.
    pub async fn refresh_network_now(
        &self,
        known_hotspot: Option<PcHotspotStatus>,
    ) -> WifiServerStatus {
        let hs = match known_hotspot {
            Some(status) => status,
            None => self.hotspot.status().await,
        };
        *self.cached_hotspot.write().await = hs.clone();

        let guard = self.active.lock().await;
        let Some(active) = guard.as_ref() else {
            drop(guard);
            let stopped = self.stopped_status().await;
            let _ = self.status_tx.send(stopped.clone());
            return stopped;
        };

        let addrs = list_local_lan_addresses();
        let preferred = active.preferred_ip.read().await.clone();
        let chosen = pick_active_address(&addrs, preferred.as_deref());

        let token_str = active.peers_state.token.expose().to_string();
        let port = active.port;
        let mut ip_changed_to: Option<IpAddr> = None;

        let updated = {
            let mut st = active.status.write().await;
            let old_ip = st.lan_ip.clone();
            st.available_addresses = addrs;
            st.hotspot = hs;

            if let Some(opt) = chosen {
                if old_ip.as_deref() != Some(opt.ip.as_str()) {
                    let url = format!("http://{}:{port}/?token={token_str}", opt.ip);
                    st.qr_svg = generate_qr_svg(&url);
                    st.url = Some(url);
                    st.lan_ip = Some(opt.ip.clone());
                    st.network_kind = Some(opt.kind);
                    st.firewall_hint = firewall_hint_for_kind(opt.kind);
                    append_wifi_diag(&format!("NET REFRESH ip={} kind={:?}", opt.ip, opt.kind));
                    ip_changed_to = opt.ip.parse().ok();
                } else {
                    st.network_kind = Some(opt.kind);
                    st.firewall_hint = firewall_hint_for_kind(opt.kind);
                }
            }
            st.clone()
        };

        if let Some(new_ip) = ip_changed_to {
            if active.mdns_enabled {
                spawn_mdns_refresh(
                    active.mdns.clone(),
                    active.status.clone(),
                    self.status_tx.clone(),
                    active.shutdown.clone(),
                    new_ip,
                    port,
                );
            }
        }

        drop(guard);
        let _ = self.status_tx.send(updated.clone());
        updated
    }

    pub async fn list_peers(&self) -> Vec<WifiPeer> {
        let guard = self.active.lock().await;
        let Some(active) = guard.as_ref() else {
            return Vec::new();
        };
        let peers_guard = active.peers_state.peers.lock().await;
        let mut list: Vec<WifiPeer> = peers_guard.values().cloned().collect();
        list.sort_by_key(|p| std::cmp::Reverse(p.last_seen_ms));
        list
    }

    async fn stopped_status(&self) -> WifiServerStatus {
        let ssid = self.cached_ssid.read().await.clone();
        let hotspot = self.cached_hotspot.read().await.clone();
        Self::build_stopped_status(ssid, hotspot)
    }

    fn build_stopped_status(
        wifi_ssid: Option<String>,
        hotspot: PcHotspotStatus,
    ) -> WifiServerStatus {
        WifiServerStatus {
            running: false,
            url: None,
            qr_svg: None,
            session_token: None,
            lan_ip: None,
            wifi_ssid,
            network_kind: None,
            available_addresses: list_local_lan_addresses(),
            hotspot,
            port: 0,
            mdns_service: None,
            firewall_hint: "Start the Wi-Fi receiver to generate a local URL and QR code."
                .to_string(),
        }
    }
}

struct NetworkWatcherCtx {
    status: Arc<RwLock<WifiServerStatus>>,
    preferred_ip: Arc<RwLock<Option<String>>>,
    cached_ssid: Arc<RwLock<Option<String>>>,
    cached_hotspot: Arc<RwLock<PcHotspotStatus>>,
    hotspot: Arc<PcHotspotController>,
    mdns: Arc<Mutex<Option<MdnsAdvertiser>>>,
    status_tx: broadcast::Sender<WifiServerStatus>,
    shutdown: CancellationToken,
    token_value: String,
    port: u16,
    mdns_enabled: bool,
    initial_addrs: Vec<WifiAddressOption>,
}

fn spawn_network_watcher(ctx: NetworkWatcherCtx) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_ip_sig: Vec<String> = ctx.initial_addrs.iter().map(|a| a.ip.clone()).collect();
        let mut had_pc_hotspot = ctx
            .initial_addrs
            .iter()
            .any(|a| a.kind == WifiNetworkKind::PcHotspot);
        let mut had_phone_hotspot = ctx
            .initial_addrs
            .iter()
            .any(|a| a.kind == WifiNetworkKind::PhoneHotspot);

        loop {
            tokio::select! {
                _ = ctx.shutdown.cancelled() => break,
                _ = tokio::time::sleep(NETWORK_WATCH_INTERVAL) => {}
            }

            if ctx.shutdown.is_cancelled() {
                break;
            }

            let addrs = list_local_lan_addresses();
            let ip_sig: Vec<String> = addrs.iter().map(|a| a.ip.clone()).collect();
            let has_pc_hotspot = addrs.iter().any(|a| a.kind == WifiNetworkKind::PcHotspot);
            let has_phone_hotspot = addrs
                .iter()
                .any(|a| a.kind == WifiNetworkKind::PhoneHotspot);

            // Auto-promote newly activated Direct PC Hotspot or iPhone Personal Hotspot so
            // switching networks immediately refreshes the QR without user clicks.
            if (has_pc_hotspot && !had_pc_hotspot) || (has_phone_hotspot && !had_phone_hotspot) {
                *ctx.preferred_ip.write().await = None;
            }

            let interfaces_changed = ip_sig != last_ip_sig;
            let detected_ssid = if interfaces_changed {
                let ssid = tokio::task::spawn_blocking(detect_active_wifi_ssid)
                    .await
                    .ok()
                    .flatten();
                *ctx.cached_ssid.write().await = ssid.clone();
                Some(ssid)
            } else {
                None
            };

            let hotspot_now = ctx.hotspot.status().await;
            *ctx.cached_hotspot.write().await = hotspot_now.clone();

            let preferred = ctx.preferred_ip.read().await.clone();
            let chosen = pick_active_address(&addrs, preferred.as_deref());
            if preferred.is_some()
                && chosen
                    .as_ref()
                    .is_none_or(|opt| Some(opt.ip.as_str()) != preferred.as_deref())
            {
                *ctx.preferred_ip.write().await = None;
            }

            let mut ip_changed_to: Option<IpAddr> = None;
            let updated_status = {
                let mut st = ctx.status.write().await;
                let mut dirty = false;

                if st.available_addresses != addrs {
                    st.available_addresses = addrs.clone();
                    dirty = true;
                }
                if st.hotspot != hotspot_now {
                    st.hotspot = hotspot_now;
                    dirty = true;
                }
                if let Some(new_ssid) = detected_ssid {
                    if st.wifi_ssid != new_ssid {
                        st.wifi_ssid = new_ssid;
                        dirty = true;
                    }
                }

                if let Some(opt) = chosen {
                    if st.lan_ip.as_deref() != Some(opt.ip.as_str()) {
                        let url =
                            format!("http://{}:{}/?token={}", opt.ip, ctx.port, ctx.token_value);
                        st.qr_svg = generate_qr_svg(&url);
                        st.url = Some(url);
                        st.lan_ip = Some(opt.ip.clone());
                        st.network_kind = Some(opt.kind);
                        st.firewall_hint = firewall_hint_for_kind(opt.kind);
                        append_wifi_diag(&format!("NET SWITCH ip={} kind={:?}", opt.ip, opt.kind));
                        ip_changed_to = opt.ip.parse().ok();
                        dirty = true;
                    } else if st.network_kind != Some(opt.kind) {
                        st.network_kind = Some(opt.kind);
                        st.firewall_hint = firewall_hint_for_kind(opt.kind);
                        dirty = true;
                    }
                }

                dirty.then(|| st.clone())
            };

            last_ip_sig = ip_sig;
            had_pc_hotspot = has_pc_hotspot;
            had_phone_hotspot = has_phone_hotspot;

            if let Some(new_ip) = ip_changed_to {
                if ctx.mdns_enabled && !ctx.shutdown.is_cancelled() {
                    spawn_mdns_refresh(
                        ctx.mdns.clone(),
                        ctx.status.clone(),
                        ctx.status_tx.clone(),
                        ctx.shutdown.clone(),
                        new_ip,
                        ctx.port,
                    );
                }
            }

            if let Some(st) = updated_status {
                if !ctx.shutdown.is_cancelled() {
                    let _ = ctx.status_tx.send(st);
                }
            }
        }
    })
}

fn spawn_mdns_refresh(
    mdns_ref: Arc<Mutex<Option<MdnsAdvertiser>>>,
    status_ref: Arc<RwLock<WifiServerStatus>>,
    status_tx: broadcast::Sender<WifiServerStatus>,
    shutdown: CancellationToken,
    lan_ip: IpAddr,
    actual_port: u16,
) {
    tokio::spawn(async move {
        if shutdown.is_cancelled() {
            return;
        }
        let prev = mdns_ref.lock().await.take();
        if let Some(old_adv) = prev {
            let _ = tokio::task::spawn_blocking(move || old_adv.stop()).await;
        }
        if shutdown.is_cancelled() {
            return;
        }

        let instance = format!("BanDrop-{actual_port}");
        let started = tokio::task::spawn_blocking(move || {
            MdnsAdvertiser::start(lan_ip, actual_port, &instance)
        })
        .await;

        match started {
            Ok(Ok(adv)) => {
                let mut mdns_guard = mdns_ref.lock().await;
                if shutdown.is_cancelled() {
                    drop(mdns_guard);
                    tokio::task::spawn_blocking(move || adv.stop());
                    return;
                }
                *mdns_guard = Some(adv);
                drop(mdns_guard);

                let updated = {
                    let mut st = status_ref.write().await;
                    if st.mdns_service.as_deref() != Some(MDNS_SERVICE_TYPE) {
                        st.mdns_service = Some(MDNS_SERVICE_TYPE.to_string());
                        Some(st.clone())
                    } else {
                        None
                    }
                };
                if let Some(st) = updated {
                    if !shutdown.is_cancelled() {
                        let _ = status_tx.send(st);
                    }
                }
            }
            Ok(Err(err)) => {
                warn!(
                    error_code = %err.code(),
                    "mDNS advertisement unavailable; continuing HTTP server"
                );
            }
            Err(err) => {
                warn!("mDNS startup task failed: {err}");
            }
        }
    });
}

fn pick_active_address(
    addrs: &[WifiAddressOption],
    preferred_ip: Option<&str>,
) -> Option<WifiAddressOption> {
    if let Some(pref) = preferred_ip {
        if let Some(found) = addrs.iter().find(|opt| opt.ip == pref) {
            return Some(found.clone());
        }
    }
    addrs.first().cloned()
}

fn firewall_hint_for_kind(kind: WifiNetworkKind) -> String {
    match kind {
        WifiNetworkKind::PcHotspot => {
            "Direct PC Hotspot bypasses your router completely. Join the PC Wi-Fi on your iPhone first, then scan the BanDrop QR code."
                .to_string()
        }
        WifiNetworkKind::PhoneHotspot => {
            "Connected over iPhone Personal Hotspot — router client isolation is bypassed. Scan the QR code directly from your iPhone."
                .to_string()
        }
        _ => {
            "Ensure both devices are on the same Wi-Fi and Windows Firewall allows BanDrop. If your router isolates devices, use Direct PC Hotspot or iPhone Personal Hotspot."
                .to_string()
        }
    }
}

async fn bind_local_listener(addr: SocketAddr) -> Result<TcpListener, AppError> {
    TcpListener::bind(addr).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            AppError::WifiFirewallBlocked
        } else {
            AppError::from_io_error(&err)
        }
    })
}

/// Lists all usable local private IPv4 interfaces ranked by direct phone-to-PC reachability.
#[must_use]
pub fn list_local_lan_addresses() -> Vec<WifiAddressOption> {
    let default_ip = local_ip_address::local_ip().ok();
    let ifaces = local_ip_address::list_afinet_netifas().unwrap_or_default();
    rank_lan_addresses(default_ip, &ifaces)
}

/// Detects the primary private IPv4 LAN address for local-only transfer URLs,
/// preferring Direct PC Hotspot, iPhone Personal Hotspot, and real physical Wi-Fi / Ethernet.
pub fn detect_local_lan_ip() -> Result<IpAddr, AppError> {
    list_local_lan_addresses()
        .first()
        .and_then(|opt| opt.ip.parse().ok())
        .ok_or_else(|| {
            AppError::Io("No private local Wi-Fi or LAN IPv4 address detected".to_string())
        })
}

fn is_virtual_interface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "vethernet",
        "wsl",
        "hyper-v",
        "docker",
        "vmware",
        "vmnet",
        "virtualbox",
        "vbox",
        "tailscale",
        "zerotier",
        "loopback",
        "bluetooth",
        "nordlynx",
        "wireguard",
        "wintun",
        "tap-",
        "tun",
        "local area connection*",
        "teredo",
        "isatap",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_wifi_interface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("wi-fi")
        || lower.contains("wifi")
        || lower.contains("wlan")
        || lower.contains("wireless")
}

fn is_ethernet_interface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("ethernet") && !lower.contains("vethernet")
}

fn is_iphone_hotspot_ip(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    // Apple iOS Personal Hotspot (Wi-Fi & USB Tethering) always uses 172.20.10.0/28.
    octets[0] == 172 && octets[1] == 20 && octets[2] == 10
}

fn is_apple_usb_ethernet(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("apple") && (lower.contains("ethernet") || lower.contains("mobile"))
}

/// Pure interface-ranking helper classifying and ordering all reachable local IPv4 addresses.
fn rank_lan_addresses(
    default_ip: Option<IpAddr>,
    ifaces: &[(String, IpAddr)],
) -> Vec<WifiAddressOption> {
    struct Candidate {
        score: i32,
        is_virtual_fallback: bool,
        option: WifiAddressOption,
    }

    let mut by_ip: HashMap<Ipv4Addr, Candidate> = HashMap::new();

    for (name, ip) in ifaces {
        let IpAddr::V4(v4) = *ip else {
            continue;
        };
        if v4.is_loopback() || v4.is_unspecified() {
            continue;
        }

        let is_default = default_ip == Some(IpAddr::V4(v4));

        // 1. Windows Direct PC Hotspot (Microsoft Wi-Fi Direct Virtual Adapter -> 192.168.137.1)
        let candidate = if is_pc_hotspot_interface(name, v4) {
            Candidate {
                score: 150,
                is_virtual_fallback: false,
                option: WifiAddressOption {
                    ip: v4.to_string(),
                    interface_name: name.clone(),
                    label: "Direct PC Hotspot".to_string(),
                    kind: WifiNetworkKind::PcHotspot,
                    recommended: false,
                },
            }
        } else if is_iphone_hotspot_ip(v4) {
            // 2. iPhone Personal Hotspot (Wi-Fi or USB Tethering)
            let is_usb = is_apple_usb_ethernet(name) || name.to_ascii_lowercase().contains("usb");
            Candidate {
                score: if is_usb { 145 } else { 140 },
                is_virtual_fallback: false,
                option: WifiAddressOption {
                    ip: v4.to_string(),
                    interface_name: name.clone(),
                    label: if is_usb {
                        "iPhone USB Hotspot".to_string()
                    } else {
                        "iPhone Hotspot".to_string()
                    },
                    kind: WifiNetworkKind::PhoneHotspot,
                    recommended: false,
                },
            }
        } else if v4.is_private() {
            let is_virt = is_virtual_interface_name(name);
            let is_wifi = !is_virt && is_wifi_interface_name(name);
            let is_eth = !is_virt && is_ethernet_interface_name(name);

            let (kind, label, base_score) = if is_wifi {
                (WifiNetworkKind::Wifi, "Wi-Fi".to_string(), 90)
            } else if is_eth {
                (WifiNetworkKind::Ethernet, "Ethernet".to_string(), 85)
            } else if !is_virt {
                let clean = name.trim();
                let lbl = if clean.is_empty() {
                    "Local Network".to_string()
                } else {
                    clean.chars().take(28).collect()
                };
                (WifiNetworkKind::Other, lbl, 60)
            } else {
                (WifiNetworkKind::Other, "Virtual Network".to_string(), 15)
            };

            let mut score = base_score;
            if is_default && !is_virt {
                score += 25;
            } else if is_default {
                score += 5;
            }
            if v4.octets()[0] == 192 && v4.octets()[1] == 168 {
                score += 6;
            } else if v4.octets()[0] == 10 {
                score += 4;
            }

            Candidate {
                score,
                is_virtual_fallback: is_virt,
                option: WifiAddressOption {
                    ip: v4.to_string(),
                    interface_name: name.clone(),
                    label,
                    kind,
                    recommended: false,
                },
            }
        } else if v4.is_link_local() && !is_virtual_interface_name(name) {
            Candidate {
                score: 5,
                is_virtual_fallback: true,
                option: WifiAddressOption {
                    ip: v4.to_string(),
                    interface_name: name.clone(),
                    label: "Link-Local".to_string(),
                    kind: WifiNetworkKind::Other,
                    recommended: false,
                },
            }
        } else {
            continue;
        };

        let replace = by_ip
            .get(&v4)
            .is_none_or(|existing| candidate.score > existing.score);
        if replace {
            by_ip.insert(v4, candidate);
        }
    }

    let has_non_virtual = by_ip.values().any(|c| !c.is_virtual_fallback);
    let mut ranked: Vec<Candidate> = by_ip
        .into_values()
        .filter(|c| !has_non_virtual || !c.is_virtual_fallback)
        .collect();

    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.option.ip.cmp(&b.option.ip))
    });

    if ranked.is_empty() {
        if let Some(IpAddr::V4(v4)) = default_ip {
            if v4.is_private() || v4.is_link_local() {
                let kind = if is_iphone_hotspot_ip(v4) {
                    WifiNetworkKind::PhoneHotspot
                } else {
                    WifiNetworkKind::Other
                };
                return vec![WifiAddressOption {
                    ip: v4.to_string(),
                    interface_name: "Default".to_string(),
                    label: if kind == WifiNetworkKind::PhoneHotspot {
                        "iPhone Hotspot".to_string()
                    } else {
                        "Local Network".to_string()
                    },
                    kind,
                    recommended: true,
                }];
            }
        }
        return Vec::new();
    }

    // Deduplicate display labels if needed while preserving order.
    let mut seen_ips = HashSet::new();
    let mut out = Vec::with_capacity(ranked.len());
    for (idx, mut c) in ranked.into_iter().enumerate() {
        if seen_ips.insert(c.option.ip.clone()) {
            c.option.recommended = idx == 0;
            out.push(c.option);
        }
    }
    out
}

#[cfg(test)]
fn select_best_lan_ip(default_ip: Option<IpAddr>, ifaces: &[(String, IpAddr)]) -> Option<IpAddr> {
    rank_lan_addresses(default_ip, ifaces)
        .first()
        .and_then(|opt| opt.ip.parse().ok())
}

#[cfg(target_os = "windows")]
fn detect_active_wifi_ssid() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let output = std::process::Command::new("netsh")
        .args(["wlan", "show", "interfaces"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_windows_wlan_ssid(&text)
}

#[cfg(not(target_os = "windows"))]
fn detect_active_wifi_ssid() -> Option<String> {
    None
}

fn parse_windows_wlan_ssid(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("SSID") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix(':') {
                let ssid = val.trim();
                if !ssid.is_empty() {
                    return Some(ssid.to_string());
                }
            }
        }
    }
    None
}

#[must_use]
fn generate_qr_svg(url: &str) -> Option<String> {
    QrCode::new(url.as_bytes()).ok().map(|code| {
        code.render::<svg::Color<'_>>()
            .min_dimensions(180, 180)
            .dark_color(svg::Color("#111827"))
            .light_color(svg::Color("#ffffff"))
            .build()
    })
}

#[must_use]
fn is_local_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

fn build_router(state: Arc<ServerState>) -> Router {
    let json_routes = Router::new()
        .route("/api/v1/health", get(handle_health))
        .route("/api/v1/ping", get(handle_ping))
        .route("/api/v1/transfers/request", post(handle_transfer_request))
        .route("/api/v1/transfers/{id}/status", get(handle_transfer_status))
        .layer(RequestBodyLimitLayer::new(MAX_JSON_BODY_BYTES));

    let upload_route = Router::new()
        .route("/api/v1/transfers/{id}/data", put(handle_transfer_upload))
        .layer(DefaultBodyLimit::disable());

    Router::new()
        .route("/", get(handle_index))
        .route("/favicon.ico", get(handle_no_content))
        .route("/apple-touch-icon.png", get(handle_no_content))
        .route("/apple-touch-icon-precomposed.png", get(handle_no_content))
        .merge(json_routes)
        .merge(upload_route)
        .with_state(state)
}

async fn handle_no_content() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn handle_health(peer: Option<Extension<ConnectInfo<PeerAddr>>>) -> Response {
    if let Some(Extension(ConnectInfo(PeerAddr(addr)))) = peer {
        if !is_local_peer(addr.ip()) {
            return (StatusCode::FORBIDDEN, "Local network access only").into_response();
        }
        append_wifi_diag(&format!("GET /api/v1/health peer={} -> 200", addr.ip()));
    }
    Json(serde_json::json!({ "ok": true, "server": "BanDrop" })).into_response()
}

#[derive(Debug, Deserialize)]
struct IndexQuery {
    token: Option<String>,
}

async fn handle_index(
    State(state): State<Arc<ServerState>>,
    peer: Option<Extension<ConnectInfo<PeerAddr>>>,
    Query(query): Query<IndexQuery>,
    headers: HeaderMap,
) -> Response {
    let peer_ip = peer.map(|Extension(ConnectInfo(PeerAddr(addr)))| addr.ip());
    if let Some(ip) = peer_ip {
        if !is_local_peer(ip) {
            append_wifi_diag(&format!("GET / peer={ip} -> 403"));
            return (StatusCode::FORBIDDEN, "Local network access only").into_response();
        }
        record_peer(&state, ip, "iPhone (Safari)").await;
    }

    let token_verified = query
        .token
        .as_deref()
        .map(str::trim)
        .is_some_and(|candidate| state.token.verify(candidate));

    let accepts_gzip = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|enc| enc.to_ascii_lowercase().contains("gzip"));

    let mut response = if accepts_gzip && !upload_page_gzipped().is_empty() {
        let gz = upload_page_gzipped();
        if let Some(ip) = peer_ip {
            append_wifi_diag(&format!(
                "GET / peer={ip} -> 200 gzip bytes={} qr_ok={token_verified}",
                gz.len()
            ));
        }
        let mut resp = Response::new(Body::from(gz));
        resp.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        resp
    } else {
        if let Some(ip) = peer_ip {
            append_wifi_diag(&format!(
                "GET / peer={ip} -> 200 plain bytes={} qr_ok={token_verified}",
                UPLOAD_PAGE_HTML.len()
            ));
        }
        Response::new(Body::from(UPLOAD_PAGE_HTML))
    };

    let h = response.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, max-age=0"),
    );
    h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if token_verified {
        h.insert(
            header::SET_COOKIE,
            HeaderValue::from_static("bandrop_qr_ok=1; Path=/; Max-Age=30; SameSite=Strict"),
        );
    }
    response
}

async fn handle_ping(
    State(state): State<Arc<ServerState>>,
    peer: Option<Extension<ConnectInfo<PeerAddr>>>,
    headers: HeaderMap,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(PeerAddr(addr)))| addr);
    if let Err(resp) = authorize_request(&state, peer_addr, &headers) {
        if let Some(addr) = peer_addr {
            append_wifi_diag(&format!("GET /api/v1/ping peer={} -> 401", addr.ip()));
        }
        return resp;
    }
    if let Some(addr) = peer_addr {
        append_wifi_diag(&format!("GET /api/v1/ping peer={} -> 200", addr.ip()));
        record_peer(&state, addr.ip(), "iPhone (Safari)").await;
    }
    Json(serde_json::json!({ "ok": true, "server": "BanDrop" })).into_response()
}

async fn handle_transfer_request(
    State(state): State<Arc<ServerState>>,
    peer: Option<Extension<ConnectInfo<PeerAddr>>>,
    headers: HeaderMap,
    Json(body): Json<TransferRequestBody>,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(PeerAddr(addr)))| addr);
    if let Err(resp) = authorize_request(&state, peer_addr, &headers) {
        return resp;
    }

    let device_name = body
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("iPhone (Safari)")
        .chars()
        .take(64)
        .collect::<String>();

    let remote_ip = peer_addr.map_or_else(|| "lan".to_string(), |addr| addr.ip().to_string());
    let device_id = format!("wifi-{remote_ip}");
    if let Some(addr) = peer_addr {
        record_peer(&state, addr.ip(), &device_name).await;
    }

    let (record, approval_rx, handle) = match state
        .transfer_manager
        .create_wifi_pending(device_id, device_name, &body.file_name, body.size_bytes)
        .await
    {
        Ok(res) => res,
        Err(err) => return app_error_response(StatusCode::BAD_REQUEST, &err),
    };

    let clean_name = record.file_name.clone();
    let transfer_id = record.id.clone();

    let mut tickets = state.tickets.lock().await;
    tickets.insert(
        transfer_id.clone(),
        PendingUploadTicket {
            file_name: clean_name,
            expected_size: body.size_bytes,
            approval_rx,
            approved: false,
            handle,
        },
    );

    (
        StatusCode::CREATED,
        Json(TransferRequestResponse {
            transfer_id,
            status: record.status,
        }),
    )
        .into_response()
}

async fn handle_transfer_status(
    State(state): State<Arc<ServerState>>,
    peer: Option<Extension<ConnectInfo<PeerAddr>>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(PeerAddr(addr)))| addr);
    if let Err(resp) = authorize_request(&state, peer_addr, &headers) {
        return resp;
    }

    let Some(record) = state.transfer_manager.get_transfer(&id).await else {
        return (
            StatusCode::NOT_FOUND,
            Json(UiError::from(AppError::Internal(
                "transfer not found".to_string(),
            ))),
        )
            .into_response();
    };

    Json(TransferStatusResponse {
        transfer_id: record.id,
        status: record.status,
        error: record.error,
    })
    .into_response()
}

async fn handle_transfer_upload(
    State(state): State<Arc<ServerState>>,
    peer: Option<Extension<ConnectInfo<PeerAddr>>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Body,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(PeerAddr(addr)))| addr);
    if let Err(resp) = authorize_request(&state, peer_addr, &headers) {
        return resp;
    }

    let mut ticket = {
        let mut tickets = state.tickets.lock().await;
        let Some(mut ticket) = tickets.remove(&id) else {
            return app_error_response(
                StatusCode::NOT_FOUND,
                &AppError::Internal("upload ticket missing or already consumed".to_string()),
            );
        };

        if !ticket.approved {
            match ticket.approval_rx.try_recv() {
                Ok(true) => ticket.approved = true,
                Ok(false) => {
                    return app_error_response(StatusCode::FORBIDDEN, &AppError::TransferRejected);
                }
                Err(oneshot::error::TryRecvError::Empty) => {
                    // Still waiting for user Accept/Reject; keep ticket so client can retry after approval.
                    tickets.insert(id, ticket);
                    return (
                        StatusCode::FORBIDDEN,
                        Json(UiError {
                            code: "APPROVAL_REQUIRED".to_string(),
                            message: "Transfer has not been accepted on PC yet.".to_string(),
                            help_url: None,
                            recoverable: true,
                        }),
                    )
                        .into_response();
                }
                Err(oneshot::error::TryRecvError::Closed) => {
                    return app_error_response(StatusCode::FORBIDDEN, &AppError::TransferRejected);
                }
            }
        }

        ticket
    };

    if let Err(err) = sanitize_filename(&ticket.file_name) {
        state.transfer_manager.mark_failed(&id, err.clone()).await;
        return app_error_response(StatusCode::BAD_REQUEST, &err);
    }

    let _permit = match state
        .transfer_manager
        .acquire_slot(&ticket.handle.cancel)
        .await
    {
        Ok(permit) => permit,
        Err(err) => {
            state.transfer_manager.mark_failed(&id, err.clone()).await;
            return app_error_response(StatusCode::CONFLICT, &err);
        }
    };

    if let Err(err) = state
        .transfer_manager
        .mark_active(&id, ticket.expected_size)
        .await
    {
        return app_error_response(StatusCode::CONFLICT, &err);
    }

    let download_dir = state.download_dir.read().await.clone();
    let dest_path = match resolve_unique_destination(&download_dir, &ticket.file_name) {
        Ok(path) => path,
        Err(err) => {
            state.transfer_manager.mark_failed(&id, err.clone()).await;
            return app_error_response(StatusCode::BAD_REQUEST, &err);
        }
    };

    let writer = match PartFileWriter::create(dest_path, ticket.expected_size).await {
        Ok(writer) => writer,
        Err(err) => {
            state.transfer_manager.mark_failed(&id, err.clone()).await;
            let status = if matches!(err, AppError::DiskFull) {
                StatusCode::INSUFFICIENT_STORAGE
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return app_error_response(status, &err);
        }
    };

    let stream = body.into_data_stream().map_err(std::io::Error::other);
    let reader = StreamReader::new(stream);

    match state
        .transfer_manager
        .stream_with_controls(&mut ticket.handle, reader, writer)
        .await
    {
        Ok((final_path, written)) => {
            if *state.auto_convert_heic.read().await {
                match convert_file_to_jpg_if_needed(&final_path).await {
                    Ok(Some(converted)) => {
                        state
                            .transfer_manager
                            .mark_completed_with_conversion(
                                &id,
                                converted.final_path,
                                Some(converted.file_name),
                                converted.size_bytes,
                                Some(converted.source_format),
                            )
                            .await;
                    }
                    Ok(None) => {
                        state
                            .transfer_manager
                            .mark_completed(&id, final_path, written)
                            .await;
                    }
                    Err(err) => {
                        warn!(
                            transfer_id = %id,
                            error_code = %err.code(),
                            "automatic JPG conversion failed; keeping original file"
                        );
                        state
                            .transfer_manager
                            .mark_completed(&id, final_path, written)
                            .await;
                    }
                }
            } else {
                state
                    .transfer_manager
                    .mark_completed(&id, final_path, written)
                    .await;
            }
            Json(serde_json::json!({ "ok": true, "bytesWritten": written })).into_response()
        }
        Err(err) => {
            state.transfer_manager.mark_failed(&id, err.clone()).await;
            let status = match err {
                AppError::DiskFull => StatusCode::INSUFFICIENT_STORAGE,
                AppError::TransferCancelled => StatusCode::CONFLICT,
                _ => StatusCode::BAD_REQUEST,
            };
            app_error_response(status, &err)
        }
    }
}

fn authorize_request(
    state: &ServerState,
    peer: Option<SocketAddr>,
    headers: &HeaderMap,
) -> Result<(), Response> {
    if let Some(addr) = peer {
        if !is_local_peer(addr.ip()) {
            return Err((StatusCode::FORBIDDEN, "Local network access only").into_response());
        }
    }

    let provided = extract_token(headers);
    if provided.is_some_and(|candidate| state.token.verify(candidate)) {
        Ok(())
    } else {
        Err(app_error_response(
            StatusCode::UNAUTHORIZED,
            &AppError::Unauthorized,
        ))
    }
}

fn extract_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(val) = headers
        .get("x-bandrop-token")
        .or_else(|| headers.get("x-phonebridge-token"))
        .and_then(|v| v.to_str().ok())
    {
        return Some(val.trim());
    }

    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
}

async fn record_peer(state: &ServerState, ip: IpAddr, device_name: &str) {
    let key = ip.to_string();
    let mut peers = state.peers.lock().await;
    peers.insert(
        key.clone(),
        WifiPeer {
            id: format!("wifi-{key}"),
            device_name: device_name.to_string(),
            remote_ip: key,
            last_seen_ms: now_unix_ms(),
        },
    );
}

fn app_error_response(status: StatusCode, err: &AppError) -> Response {
    (status, Json(UiError::from(err))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::history::LocalStore;
    use crate::storage::stream_writer::STREAM_CHUNK_SIZE;
    use axum::body::Bytes;
    use axum::http::Request;
    use futures_util::stream;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_state(temp: &std::path::Path) -> (Arc<ServerState>, String) {
        let store = LocalStore::new(temp);
        let rt = tokio::runtime::Handle::current();
        let manager = tokio::task::block_in_place(|| rt.block_on(TransferManager::new(store)));
        let token = SessionToken::generate();
        let token_str = token.expose().to_string();
        let download_dir = Arc::new(RwLock::new(temp.join("downloads")));
        let state = Arc::new(ServerState {
            token,
            transfer_manager: manager,
            download_dir,
            auto_convert_heic: Arc::new(RwLock::new(true)),
            tickets: Mutex::new(HashMap::new()),
            peers: Mutex::new(HashMap::new()),
        });
        (state, token_str)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rejects_unauthenticated_and_traversal_requests() {
        let dir = tempfile::tempdir().unwrap();
        let (state, token) = test_state(dir.path());
        let app = build_router(state);

        // Missing token -> 401
        let unauth = Request::builder()
            .method("POST")
            .uri("/api/v1/transfers/request")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"fileName":"photo.jpg","sizeBytes":10}"#))
            .unwrap();
        let res = app.clone().oneshot(unauth).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // Path traversal filename -> 400
        let traversal = Request::builder()
            .method("POST")
            .uri("/api/v1/transfers/request")
            .header("content-type", "application/json")
            .header("x-phonebridge-token", &token)
            .body(Body::from(
                r#"{"fileName":"../../evil.exe","sizeBytes":10}"#,
            ))
            .unwrap();
        let res = app.oneshot(traversal).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enforces_approval_gate_and_streams_multi_chunk_upload() {
        let dir = tempfile::tempdir().unwrap();
        let (state, token) = test_state(dir.path());
        let app = build_router(state.clone());

        let payload_len = STREAM_CHUNK_SIZE * 3 + 777;
        let payload: Vec<u8> = (0..payload_len).map(|i| (i % 241) as u8).collect();

        // 1. Metadata preflight
        let req_meta = Request::builder()
            .method("POST")
            .uri("/api/v1/transfers/request")
            .header("content-type", "application/json")
            .header("x-phonebridge-token", &token)
            .body(Body::from(format!(
                r#"{{"fileName":"clip.mov","sizeBytes":{payload_len},"deviceName":"Test iPhone"}}"#
            )))
            .unwrap();
        let meta_res = app.clone().oneshot(req_meta).await.unwrap();
        assert_eq!(meta_res.status(), StatusCode::CREATED);
        let meta_bytes = meta_res.into_body().collect().await.unwrap().to_bytes();
        let meta_json: serde_json::Value = serde_json::from_slice(&meta_bytes).unwrap();
        let transfer_id = meta_json["transferId"].as_str().unwrap().to_string();

        // 2. Attempting upload before PC Accept is blocked (403)
        let premature = Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/transfers/{transfer_id}/data"))
            .header("x-phonebridge-token", &token)
            .body(Body::from(payload.clone()))
            .unwrap();
        let pre_res = app.clone().oneshot(premature).await.unwrap();
        assert_eq!(pre_res.status(), StatusCode::FORBIDDEN);

        // 3. Accept on PC
        state
            .transfer_manager
            .respond_wifi_request(&transfer_id, true)
            .await
            .unwrap();

        // 4. Stream multi-chunk upload
        let owned_chunks: Vec<Bytes> = payload
            .chunks(32 * 1024)
            .map(Bytes::copy_from_slice)
            .collect();
        let chunked = stream::iter(owned_chunks.into_iter().map(Ok::<Bytes, std::io::Error>));
        let upload_req = Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/transfers/{transfer_id}/data"))
            .header("x-phonebridge-token", &token)
            .body(Body::from_stream(chunked))
            .unwrap();
        let upload_res = app.oneshot(upload_req).await.unwrap();
        assert_eq!(upload_res.status(), StatusCode::OK);

        let final_file = dir.path().join("downloads").join("clip.mov");
        assert!(final_file.exists());
        assert!(!dir.path().join("downloads").join("clip.mov.part").exists());
        assert_eq!(std::fs::read(&final_file).unwrap(), payload);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ping_accepts_bandrop_legacy_and_bearer_tokens_and_reports_bandrop() {
        let dir = tempfile::tempdir().unwrap();
        let (state, token) = test_state(dir.path());
        let app = build_router(state);

        let headers_to_test = [
            ("x-bandrop-token", token.clone()),
            ("x-phonebridge-token", token.clone()),
            ("authorization", format!("Bearer {token}")),
        ];

        for (header_name, header_val) in headers_to_test {
            let req = Request::builder()
                .method("GET")
                .uri("/api/v1/ping")
                .header(header_name, header_val)
                .body(Body::empty())
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let body_bytes = res.into_body().collect().await.unwrap().to_bytes();
            let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
            assert_eq!(json["ok"], true);
            assert_eq!(json["server"], "BanDrop");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn serves_gzip_or_plain_index_and_favicon_no_content() {
        let dir = tempfile::tempdir().unwrap();
        let (state, token) = test_state(dir.path());
        let app = build_router(state);

        // Gzip response with valid QR token sets bandrop_qr_ok=1 and keeps connection alive
        let gz_req = Request::builder()
            .method("GET")
            .uri(format!("/?token={token}"))
            .header(header::ACCEPT_ENCODING, "gzip, deflate")
            .body(Body::empty())
            .unwrap();
        let gz_res = app.clone().oneshot(gz_req).await.unwrap();
        assert_eq!(gz_res.status(), StatusCode::OK);
        assert_eq!(
            gz_res
                .headers()
                .get(header::CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
            Some("gzip")
        );
        assert!(gz_res.headers().get(header::CONNECTION).is_none());
        assert!(gz_res
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|c| c.starts_with("bandrop_qr_ok=1")));
        let gz_bytes = gz_res.into_body().collect().await.unwrap().to_bytes();
        assert!(!gz_bytes.is_empty());
        assert!(gz_bytes.len() < UPLOAD_PAGE_HTML.len() / 2);

        // Invalid token must not set bandrop_qr_ok cookie
        let bad_req = Request::builder()
            .method("GET")
            .uri("/?token=invalid")
            .body(Body::empty())
            .unwrap();
        let bad_res = app.clone().oneshot(bad_req).await.unwrap();
        assert_eq!(bad_res.status(), StatusCode::OK);
        assert!(bad_res.headers().get(header::SET_COOKIE).is_none());

        // Plain HTML fallback when Accept-Encoding is omitted
        let plain_req = Request::builder()
            .method("GET")
            .uri("/")
            .body(Body::empty())
            .unwrap();
        let plain_res = app.clone().oneshot(plain_req).await.unwrap();
        assert_eq!(plain_res.status(), StatusCode::OK);
        assert!(plain_res.headers().get(header::CONTENT_ENCODING).is_none());

        // Favicon returns 204 immediately
        let fav_req = Request::builder()
            .method("GET")
            .uri("/favicon.ico")
            .body(Body::empty())
            .unwrap();
        let fav_res = app.clone().oneshot(fav_req).await.unwrap();
        assert_eq!(fav_res.status(), StatusCode::NO_CONTENT);

        // Health returns 200
        let health_req = Request::builder()
            .method("GET")
            .uri("/api/v1/health")
            .body(Body::empty())
            .unwrap();
        let health_res = app.oneshot(health_req).await.unwrap();
        assert_eq!(health_res.status(), StatusCode::OK);
    }

    #[test]
    fn prefers_physical_wifi_over_virtual_and_link_local_adapters() {
        let wsl_ip: IpAddr = "172.24.16.1".parse().unwrap();
        let link_local: IpAddr = "169.254.24.94".parse().unwrap();
        let wifi_ip: IpAddr = "192.168.29.57".parse().unwrap();

        let ifaces = vec![
            ("vEthernet (WSL)".to_string(), wsl_ip),
            ("Local Area Connection* 9".to_string(), link_local),
            ("Wi-Fi".to_string(), wifi_ip),
        ];

        assert_eq!(select_best_lan_ip(Some(wsl_ip), &ifaces), Some(wifi_ip));
        assert_eq!(select_best_lan_ip(Some(link_local), &ifaces), Some(wifi_ip));
        let ranked = rank_lan_addresses(Some(wifi_ip), &ifaces);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].kind, WifiNetworkKind::Wifi);
    }

    #[test]
    fn prioritizes_direct_pc_hotspot_and_iphone_hotspot_over_router_wifi() {
        let wifi_ip: IpAddr = "192.168.29.57".parse().unwrap();
        let pc_hotspot_ip: IpAddr = "192.168.137.1".parse().unwrap();
        let iphone_hotspot_ip: IpAddr = "172.20.10.3".parse().unwrap();

        // Direct PC Hotspot takes top priority while Wi-Fi remains selectable
        let with_pc_hotspot = vec![
            ("Wi-Fi".to_string(), wifi_ip),
            ("Local Area Connection* 10".to_string(), pc_hotspot_ip),
        ];
        let ranked = rank_lan_addresses(Some(wifi_ip), &with_pc_hotspot);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].ip, "192.168.137.1");
        assert_eq!(ranked[0].kind, WifiNetworkKind::PcHotspot);
        assert!(ranked[0].recommended);
        assert_eq!(ranked[1].ip, "192.168.29.57");
        assert_eq!(ranked[1].kind, WifiNetworkKind::Wifi);

        // iPhone Personal Hotspot (Wi-Fi or USB) is recognized and prioritized
        let with_iphone_hotspot = vec![
            ("Wi-Fi".to_string(), iphone_hotspot_ip),
            (
                "vEthernet (WSL)".to_string(),
                "172.24.16.1".parse().unwrap(),
            ),
        ];
        let ranked_phone = rank_lan_addresses(Some(iphone_hotspot_ip), &with_iphone_hotspot);
        assert_eq!(ranked_phone.len(), 1);
        assert_eq!(ranked_phone[0].ip, "172.20.10.3");
        assert_eq!(ranked_phone[0].kind, WifiNetworkKind::PhoneHotspot);
        assert_eq!(ranked_phone[0].label, "iPhone Hotspot");
    }

    #[test]
    fn local_peer_guard_allows_private_subnets_and_rejects_public_ips() {
        assert!(is_local_peer("192.168.29.55".parse().unwrap()));
        assert!(is_local_peer("192.168.137.42".parse().unwrap()));
        assert!(is_local_peer("172.20.10.1".parse().unwrap()));
        assert!(is_local_peer("10.0.0.2".parse().unwrap()));
        assert!(is_local_peer("127.0.0.1".parse().unwrap()));
        assert!(!is_local_peer("8.8.8.8".parse().unwrap()));
        assert!(!is_local_peer("1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn parses_windows_wlan_ssid_ignoring_bssid() {
        let sample = "\
    Name                   : Wi-Fi\n\
    State                  : connected\n\
    SSID                   : Sanjeev_WiFi_5ghz\n\
    BSSID                  : f0:ed:b8:5e:34:d0\n";
        assert_eq!(
            parse_windows_wlan_ssid(sample).as_deref(),
            Some("Sanjeev_WiFi_5ghz")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wifi_controller_uses_cached_ssid_and_broadcasts_status_transitions() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::new(dir.path());
        let manager = TransferManager::new(store).await;
        let controller = WifiServerController::new(
            manager,
            Arc::new(RwLock::new(dir.path().to_path_buf())),
            Arc::new(RwLock::new(true)),
        );

        *controller.cached_ssid.write().await = Some("Office_5G".to_string());
        let mut rx = controller.subscribe();

        let stopped = controller.status().await;
        assert!(!stopped.running);
        assert_eq!(stopped.wifi_ssid.as_deref(), Some("Office_5G"));

        if detect_local_lan_ip().is_ok() {
            let started = controller.start(0, false).await.unwrap();
            assert!(started.running);
            assert!(started.port > 0);
            assert_eq!(started.wifi_ssid.as_deref(), Some("Office_5G"));
            assert!(!started.available_addresses.is_empty());

            let event_started = rx.recv().await.unwrap();
            assert!(event_started.running);
            assert_eq!(event_started.port, started.port);

            let after_stop = controller.stop().await;
            assert!(!after_stop.running);
        } else {
            let after_stop = controller.stop().await;
            assert!(!after_stop.running);
            let event_stopped = rx.recv().await.unwrap();
            assert!(!event_stopped.running);
        }
    }
}
