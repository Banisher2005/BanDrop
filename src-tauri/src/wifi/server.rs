use crate::error::{AppError, UiError};
use crate::security::path_guard::{resolve_unique_destination, sanitize_filename};
use crate::security::token::SessionToken;
use crate::storage::stream_writer::PartFileWriter;
use crate::transfer::manager::{TransferExecutionHandle, TransferManager};
use crate::transfer::state::{now_unix_ms, TransferStatus};
use crate::wifi::mdns::{MdnsAdvertiser, MDNS_SERVICE_TYPE};
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::TryStreamExt;
use qrcode::render::svg;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Mutex, RwLock};
use tokio_util::io::StreamReader;
use tokio_util::sync::CancellationToken;
use tower_http::limit::RequestBodyLimitLayer;
use tracing::{info, warn};

const UPLOAD_PAGE_HTML: &str = include_str!("upload_page.html");
const MAX_JSON_BODY_BYTES: usize = 64 * 1024;

/// Snapshot of the local Wi-Fi HTTP + mDNS server state exposed to the desktop UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WifiServerStatus {
    pub running: bool,
    pub url: Option<String>,
    pub qr_svg: Option<String>,
    pub session_token: Option<String>,
    pub lan_ip: Option<String>,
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
    active: Mutex<Option<ActiveWifiServer>>,
}

struct ActiveWifiServer {
    status: WifiServerStatus,
    shutdown: CancellationToken,
    mdns: Option<MdnsAdvertiser>,
    peers_state: Arc<ServerState>,
    join_handle: tokio::task::JoinHandle<()>,
}

impl WifiServerController {
    #[must_use]
    pub fn new(transfer_manager: TransferManager, download_dir: Arc<RwLock<PathBuf>>) -> Self {
        Self {
            transfer_manager,
            download_dir,
            active: Mutex::new(None),
        }
    }

    /// Starts the local LAN HTTP server (and optional mDNS advertisement).
    pub async fn start(
        &self,
        requested_port: u16,
        mdns_enabled: bool,
    ) -> Result<WifiServerStatus, AppError> {
        let mut guard = self.active.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.status.clone());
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

        let mdns = if mdns_enabled {
            let instance = format!("PhoneBridge-{actual_port}");
            match MdnsAdvertiser::start(lan_ip, actual_port, &instance) {
                Ok(adv) => Some(adv),
                Err(err) => {
                    warn!(error_code = %err.code(), "mDNS advertisement unavailable; continuing HTTP server");
                    None
                }
            }
        } else {
            None
        };

        let status = WifiServerStatus {
            running: true,
            url: Some(url),
            qr_svg,
            session_token: Some(token.expose().to_string()),
            lan_ip: Some(lan_ip.to_string()),
            port: actual_port,
            mdns_service: mdns.as_ref().map(|_| MDNS_SERVICE_TYPE.to_string()),
            firewall_hint:
                "Ensure Windows Firewall allows PhoneBridge on your Private Wi-Fi network."
                    .to_string(),
        };

        let state = Arc::new(ServerState {
            token,
            transfer_manager: self.transfer_manager.clone(),
            download_dir: self.download_dir.clone(),
            tickets: Mutex::new(HashMap::new()),
            peers: Mutex::new(HashMap::new()),
        });

        let router = build_router(state.clone());
        let shutdown = CancellationToken::new();
        let shutdown_signal = shutdown.clone();

        let join_handle = tokio::spawn(async move {
            let service = router.into_make_service_with_connect_info::<SocketAddr>();
            if let Err(err) = axum::serve(listener, service)
                .with_graceful_shutdown(async move {
                    shutdown_signal.cancelled().await;
                })
                .await
            {
                warn!("Wi-Fi HTTP server exited with error: {err}");
            }
        });

        info!(port = actual_port, "Wi-Fi upload server started on LAN");
        *guard = Some(ActiveWifiServer {
            status: status.clone(),
            shutdown,
            mdns,
            peers_state: state,
            join_handle,
        });

        Ok(status)
    }

    pub async fn stop(&self) -> WifiServerStatus {
        let mut guard = self.active.lock().await;
        if let Some(active) = guard.take() {
            active.shutdown.cancel();
            if let Some(mdns) = active.mdns {
                mdns.stop();
            }
            let _ = active.join_handle.await;
            info!("Wi-Fi upload server stopped");
        }
        Self::stopped_status()
    }

    pub async fn status(&self) -> WifiServerStatus {
        let guard = self.active.lock().await;
        match guard.as_ref() {
            Some(active) => active.status.clone(),
            None => Self::stopped_status(),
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

    fn stopped_status() -> WifiServerStatus {
        WifiServerStatus {
            running: false,
            url: None,
            qr_svg: None,
            session_token: None,
            lan_ip: None,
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

/// Detects the primary private IPv4 LAN address for local-only binding.
pub fn detect_local_lan_ip() -> Result<IpAddr, AppError> {
    if let Ok(IpAddr::V4(v4)) = local_ip_address::local_ip() {
        if v4.is_private() || v4.is_link_local() {
            return Ok(IpAddr::V4(v4));
        }
    }

    if let Ok(ifaces) = local_ip_address::list_afinet_netifas() {
        for (_name, ip) in ifaces {
            if let IpAddr::V4(v4) = ip {
                if v4.is_private() {
                    return Ok(IpAddr::V4(v4));
                }
            }
        }
    }

    Err(AppError::Io(
        "No private local Wi-Fi or LAN IPv4 address detected".to_string(),
    ))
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
        .route("/api/v1/ping", get(handle_ping))
        .route("/api/v1/transfers/request", post(handle_transfer_request))
        .route("/api/v1/transfers/{id}/status", get(handle_transfer_status))
        .layer(RequestBodyLimitLayer::new(MAX_JSON_BODY_BYTES));

    let upload_route = Router::new()
        .route("/api/v1/transfers/{id}/data", put(handle_transfer_upload))
        .layer(DefaultBodyLimit::disable());

    Router::new()
        .route("/", get(handle_index))
        .merge(json_routes)
        .merge(upload_route)
        .with_state(state)
}

async fn handle_index(peer: Option<Extension<ConnectInfo<SocketAddr>>>) -> Response {
    if let Some(Extension(ConnectInfo(addr))) = peer {
        if !is_local_peer(addr.ip()) {
            return (StatusCode::FORBIDDEN, "Local network access only").into_response();
        }
    }
    Html(UPLOAD_PAGE_HTML).into_response()
}

async fn handle_ping(
    State(state): State<Arc<ServerState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let peer_addr = peer.map(|Extension(ConnectInfo(addr))| addr);
    if let Err(resp) = authorize_request(&state, peer_addr, &headers) {
        return resp;
    }
    if let Some(addr) = peer_addr {
        record_peer(&state, addr.ip(), "iPhone (Safari)").await;
    }
    Json(serde_json::json!({ "ok": true, "server": "PhoneBridge" })).into_response()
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
            state
                .transfer_manager
                .mark_completed(&id, final_path, written)
                .await;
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
        .get("x-phonebridge-token")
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
}
