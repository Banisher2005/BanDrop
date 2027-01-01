use crate::error::{AppError, UiError};
use crate::media::convert_file_to_jpg_if_needed;
use crate::security::path_guard::{resolve_unique_destination, sanitize_filename};
use crate::security::token::SessionToken;
use crate::storage::stream_writer::PartFileWriter;
use crate::transfer::manager::{TransferExecutionHandle, TransferManager};
use crate::transfer::state::{now_unix_ms, TransferStatus};
use crate::wifi::mdns::{MdnsAdvertiser, MDNS_SERVICE_TYPE};
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Path as AxumPath, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::serve::ListenerExt;
use axum::{Json, Router};
use flate2::write::GzEncoder;
use flate2::Compression;
use futures_util::TryStreamExt;
use qrcode::render::svg;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot, Mutex, RwLock};
use tokio_util::io::StreamReader;
use tokio_util::sync::CancellationToken;
use tower_http::limit::RequestBodyLimitLayer;
use tracing::{info, warn};

const UPLOAD_PAGE_HTML: &str = include_str!("upload_page.html");
const MAX_JSON_BODY_BYTES: usize = 64 * 1024;
const MAX_DIAG_LOG_BYTES: u64 = 32 * 1024;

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

/// Manages the lifecycle of the local Axum HTTP upload server and mDNS advertiser.
pub struct WifiServerController {
    transfer_manager: TransferManager,
    download_dir: Arc<RwLock<PathBuf>>,
    auto_convert_heic: Arc<RwLock<bool>>,
    cached_ssid: Arc<RwLock<Option<String>>>,
    ssid_refreshing: Arc<AtomicBool>,
    status_tx: broadcast::Sender<WifiServerStatus>,
    active: Arc<Mutex<Option<ActiveWifiServer>>>,
}

struct ActiveWifiServer {
    status: Arc<RwLock<WifiServerStatus>>,
    shutdown: CancellationToken,
    mdns: Arc<Mutex<Option<MdnsAdvertiser>>>,
    peers_state: Arc<ServerState>,
    join_handle: tokio::task::JoinHandle<()>,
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
            ssid_refreshing: Arc::new(AtomicBool::new(false)),
            status_tx,
            active: Arc::new(Mutex::new(None)),
        }
    }

    /// Subscribes to live [`WifiServerStatus`] updates (startup, SSID refresh, mDNS ready, stop).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<WifiServerStatus> {
        self.status_tx.subscribe()
    }

    /// Asynchronously pre-warms the gzipped mobile upload page and cached Wi-Fi SSID on boot.
    pub fn prewarm(&self) {
        let cached_ssid = self.cached_ssid.clone();
        let ssid_refreshing = self.ssid_refreshing.clone();
        let active = self.active.clone();
        let status_tx = self.status_tx.clone();

        let task = async move {
            let should_detect_ssid = !ssid_refreshing.swap(true, Ordering::AcqRel);
            let detected = tokio::task::spawn_blocking(move || {
                let _ = upload_page_gzipped();
                if should_detect_ssid {
                    detect_active_wifi_ssid()
                } else {
                    None
                }
            })
            .await
            .ok()
            .flatten();

            if !should_detect_ssid {
                return;
            }
            ssid_refreshing.store(false, Ordering::Release);

            let changed = {
                let mut guard = cached_ssid.write().await;
                if *guard != detected {
                    *guard = detected.clone();
                    true
                } else {
                    false
                }
            };

            if changed {
                let guard = active.lock().await;
                if let Some(running) = guard.as_ref() {
                    let updated = {
                        let mut st = running.status.write().await;
                        if st.wifi_ssid != detected {
                            st.wifi_ssid = detected;
                            Some(st.clone())
                        } else {
                            None
                        }
                    };
                    if let Some(status) = updated {
                        let _ = status_tx.send(status);
                    }
                } else {
                    let _ = status_tx.send(Self::build_stopped_status(detected));
                }
            }
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(task);
        } else {
            tauri::async_runtime::spawn(task);
        }
    }

    /// Starts the local LAN HTTP server immediately and brings up Wi-Fi SSID detection
    /// and optional mDNS advertisement asynchronously in the background.
    pub async fn start(
        &self,
        requested_port: u16,
        mdns_enabled: bool,
    ) -> Result<WifiServerStatus, AppError> {
        let mut guard = self.active.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.status.read().await.clone());
        }

        let lan_ip = detect_local_lan_ip()?;
        let bind_addr = SocketAddr::new(lan_ip, requested_port);
        let listener = bind_local_listener(bind_addr).await?;
        let actual_port = listener
            .local_addr()
            .map_err(|e| AppError::from_io_error(&e))?
            .port();

        let token = SessionToken::generate();
        let url = format!("http://{lan_ip}:{actual_port}/?token={}", token.expose());
        let qr_svg = generate_qr_svg(&url);
        let wifi_ssid = self.cached_ssid.read().await.clone();

        let status = WifiServerStatus {
            running: true,
            url: Some(url),
            qr_svg,
            session_token: Some(token.expose().to_string()),
            lan_ip: Some(lan_ip.to_string()),
            wifi_ssid,
            port: actual_port,
            mdns_service: None,
            firewall_hint: "Ensure both devices are on the same Wi-Fi and Windows Firewall allows BanDrop on Private and Public networks."
                .to_string(),
        };

        let status_arc = Arc::new(RwLock::new(status.clone()));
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
        reset_wifi_diag(&format!("SERVER START bind={lan_ip}:{actual_port}"));

        let tapped_listener = listener.tap_io(|stream| {
            let _ = stream.set_nodelay(true);
            if let Ok(peer) = stream.peer_addr() {
                append_wifi_diag(&format!("TCP ACCEPT peer={}", peer.ip()));
            }
        });

        let join_handle = tokio::spawn(async move {
            let service = router.into_make_service_with_connect_info::<SocketAddr>();
            if let Err(err) = axum::serve(tapped_listener, service)
                .with_graceful_shutdown(async move {
                    shutdown_signal.cancelled().await;
                })
                .await
            {
                append_wifi_diag(&format!("SERVER EXIT err={err}"));
                warn!("Wi-Fi HTTP server exited with error: {err}");
            }
        });

        info!(port = actual_port, "Wi-Fi upload server started on LAN");
        *guard = Some(ActiveWifiServer {
            status: status_arc.clone(),
            shutdown: shutdown.clone(),
            mdns: mdns_arc.clone(),
            peers_state: state,
            join_handle,
        });
        drop(guard);

        let _ = self.status_tx.send(status.clone());

        // Background task 1: refresh active Wi-Fi SSID without blocking server startup.
        let cached_ssid_ref = self.cached_ssid.clone();
        let ssid_refreshing_ref = self.ssid_refreshing.clone();
        let status_ref_ssid = status_arc.clone();
        let status_tx_ssid = self.status_tx.clone();
        let shutdown_ssid = shutdown.clone();
        tokio::spawn(async move {
            if shutdown_ssid.is_cancelled() {
                return;
            }
            if ssid_refreshing_ref.swap(true, Ordering::AcqRel) {
                return;
            }
            let detected = tokio::task::spawn_blocking(|| {
                let _ = upload_page_gzipped();
                detect_active_wifi_ssid()
            })
            .await
            .ok()
            .flatten();
            ssid_refreshing_ref.store(false, Ordering::Release);

            *cached_ssid_ref.write().await = detected.clone();
            if shutdown_ssid.is_cancelled() {
                return;
            }
            let updated = {
                let mut st = status_ref_ssid.write().await;
                if st.wifi_ssid != detected {
                    st.wifi_ssid = detected;
                    Some(st.clone())
                } else {
                    None
                }
            };
            if let Some(updated_status) = updated {
                if !shutdown_ssid.is_cancelled() {
                    let _ = status_tx_ssid.send(updated_status);
                }
            }
        });

        // Background task 2: start mDNS advertisement asynchronously if enabled.
        if mdns_enabled {
            let mdns_ref = mdns_arc;
            let status_ref_mdns = status_arc;
            let status_tx_mdns = self.status_tx.clone();
            let shutdown_mdns = shutdown;
            tokio::spawn(async move {
                if shutdown_mdns.is_cancelled() {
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
                        if shutdown_mdns.is_cancelled() {
                            drop(mdns_guard);
                            tokio::task::spawn_blocking(move || adv.stop());
                            return;
                        }
                        *mdns_guard = Some(adv);
                        drop(mdns_guard);

                        let updated = {
                            let mut st = status_ref_mdns.write().await;
                            st.mdns_service = Some(MDNS_SERVICE_TYPE.to_string());
                            st.clone()
                        };
                        if !shutdown_mdns.is_cancelled() {
                            let _ = status_tx_mdns.send(updated);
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
        Self::build_stopped_status(ssid)
    }

    fn build_stopped_status(wifi_ssid: Option<String>) -> WifiServerStatus {
        WifiServerStatus {
            running: false,
            url: None,
            qr_svg: None,
            session_token: None,
            lan_ip: None,
            wifi_ssid,
            port: 0,
            mdns_service: None,
            firewall_hint: "Start the Wi-Fi receiver to generate a local URL and QR code."
                .to_string(),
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

/// Detects the primary private IPv4 LAN address for local-only binding,
/// preferring real physical Wi-Fi / Ethernet adapters over virtual/VPN/link-local interfaces.
pub fn detect_local_lan_ip() -> Result<IpAddr, AppError> {
    let default_ip = local_ip_address::local_ip().ok();
    let ifaces = local_ip_address::list_afinet_netifas().unwrap_or_default();
    select_best_lan_ip(default_ip, &ifaces).ok_or_else(|| {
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

fn is_preferred_physical_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("wi-fi")
        || lower.contains("wifi")
        || lower.contains("wlan")
        || lower.contains("wireless")
        || lower.contains("ethernet")
}

/// Pure interface-ranking helper selecting the most reachable private LAN IPv4 address.
fn select_best_lan_ip(default_ip: Option<IpAddr>, ifaces: &[(String, IpAddr)]) -> Option<IpAddr> {
    let mut best: Option<(i32, IpAddr)> = None;

    for (name, ip) in ifaces {
        let IpAddr::V4(v4) = *ip else {
            continue;
        };
        if v4.is_loopback() || v4.is_unspecified() {
            continue;
        }

        let is_virt = is_virtual_interface_name(name);
        let is_phys = !is_virt && is_preferred_physical_name(name);
        let is_default = default_ip == Some(IpAddr::V4(v4));

        let score = if v4.is_private() {
            let mut s = if is_phys {
                80
            } else if !is_virt {
                60
            } else {
                15
            };
            if is_default && !is_virt {
                s += 30;
            } else if is_default {
                s += 5;
            }
            // Typical home/office Wi-Fi routers use 192.168.x.x or 10.x.x.x;
            // 172.16-31.x.x is frequently used by WSL/Docker bridges.
            if v4.octets()[0] == 192 && v4.octets()[1] == 168 {
                s += 6;
            } else if v4.octets()[0] == 10 {
                s += 4;
            }
            s
        } else if v4.is_link_local() && !is_virt {
            5
        } else {
            continue;
        };

        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, IpAddr::V4(v4)));
        }
    }

    if let Some((_, ip)) = best {
        return Some(ip);
    }

    if let Some(IpAddr::V4(v4)) = default_ip {
        if v4.is_private() || v4.is_link_local() {
            return Some(IpAddr::V4(v4));
        }
    }

    None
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

async fn handle_health(peer: Option<Extension<ConnectInfo<SocketAddr>>>) -> Response {
    if let Some(Extension(ConnectInfo(addr))) = peer {
        if !is_local_peer(addr.ip()) {
            return (StatusCode::FORBIDDEN, "Local network access only").into_response();
        }
        append_wifi_diag(&format!("GET /api/v1/health peer={} -> 200", addr.ip()));
    }
    Json(serde_json::json!({ "ok": true, "server": "BanDrop" })).into_response()
}

async fn handle_index(
    State(state): State<Arc<ServerState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let peer_ip = peer.map(|Extension(ConnectInfo(addr))| addr.ip());
    if let Some(ip) = peer_ip {
        if !is_local_peer(ip) {
            append_wifi_diag(&format!("GET / peer={ip} -> 403"));
            return (StatusCode::FORBIDDEN, "Local network access only").into_response();
        }
        record_peer(&state, ip, "iPhone (Safari)").await;
    }

    let accepts_gzip = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|enc| enc.to_ascii_lowercase().contains("gzip"));

    let mut response = if accepts_gzip && !upload_page_gzipped().is_empty() {
        let gz = upload_page_gzipped();
        if let Some(ip) = peer_ip {
            append_wifi_diag(&format!("GET / peer={ip} -> 200 gzip bytes={}", gz.len()));
        }
        let mut resp = Response::new(Body::from(gz));
        resp.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        resp
    } else {
        if let Some(ip) = peer_ip {
            append_wifi_diag(&format!(
                "GET / peer={ip} -> 200 plain bytes={}",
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
    h.insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

async fn handle_ping(
    State(state): State<Arc<ServerState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(addr))| addr);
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
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(body): Json<TransferRequestBody>,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(addr))| addr);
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
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(addr))| addr);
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
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Body,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(addr))| addr);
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
        let (state, _token) = test_state(dir.path());
        let app = build_router(state);

        // Gzip response when client accepts gzip
        let gz_req = Request::builder()
            .method("GET")
            .uri("/")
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
        let gz_bytes = gz_res.into_body().collect().await.unwrap().to_bytes();
        assert!(!gz_bytes.is_empty());
        assert!(gz_bytes.len() < UPLOAD_PAGE_HTML.len() / 2);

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
