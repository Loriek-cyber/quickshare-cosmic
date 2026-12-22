use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rqs_lib::channel::{ChannelAction, ChannelDirection, ChannelMessage, TransferType};
use rqs_lib::{
    DeviceType, EndpointInfo, OutboundPayload, RemoteDeviceInfo, SendInfo, State, TextPayloadType,
    TransferMetadata, Visibility,
};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use tauri::{AppHandle, Manager};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot, watch, Mutex, Semaphore};

use crate::store::{get_download_path, get_visibility};
use crate::AppState;

const LOCALSEND_PORT: u16 = 53317;
const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
const PROTOCOL_VERSION: &str = "2.1";
/// Exponential multicast burst schedule (0ms, 100ms, 500ms) for P_fail = p^3.
const BURST_DELAYS_MS: &[u64] = &[0, 100, 500];
const PERIODIC_ANNOUNCE_INTERVAL: Duration = Duration::from_secs(5);
const PEER_TTL: Duration = Duration::from_secs(25);
const SUBNET_SCAN_CONCURRENCY: usize = 128;
const SUBNET_PROBE_TIMEOUT: Duration = Duration::from_millis(400);

/// 256 KiB = 16 x 16 KiB TLS max plaintext records: aligns with OS page size,
/// filesystem readahead, and TLS framing (0.128% record header overhead).
const UPLOAD_CHUNK_SIZE: usize = 256 * 1024;
/// Bounded producer-consumer pipeline depth: (4 + 1) * 256 KiB = 1.25 MiB per worker.
const UPLOAD_PIPELINE_DEPTH: usize = 4;
/// Bounded parallel keep-alive workers for multi-file batches (matches LocalSend v2).
const MAX_CONCURRENT_UPLOADS: usize = 3;
/// Maximum UI progress update frequency (10 Hz) to bound IPC overhead.
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);
/// Connect + TLS handshake timeout for outbound LocalSend requests.
const OUTBOUND_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Waiting-for-recipient-consent timeout on prepare-upload.
const OUTBOUND_CONSENT_TIMEOUT: Duration = Duration::from_secs(120);

static COUNTER: AtomicU64 = AtomicU64::new(1);
static HUB: OnceLock<Arc<LocalSendHub>> = OnceLock::new();

fn next_id(prefix: &str) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}{ts:x}{seq:x}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceAnnouncement {
    alias: String,
    version: String,
    device_model: Option<String>,
    device_type: Option<String>,
    fingerprint: String,
    port: u16,
    #[allow(dead_code)]
    protocol: String,
    #[serde(default)]
    download: bool,
    #[serde(default)]
    announce: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceInfoResponse {
    alias: String,
    version: String,
    #[serde(default)]
    device_model: Option<String>,
    #[serde(default)]
    device_type: Option<String>,
    fingerprint: String,
    #[serde(default)]
    download: bool,
}

#[derive(Debug, Clone)]
struct DiscoveredPeer {
    fingerprint: String,
    alias: String,
    ip: IpAddr,
    port: u16,
    #[allow(dead_code)]
    protocol: String,
    device_type: DeviceType,
    last_seen: Instant,
}

impl DiscoveredPeer {
    fn to_endpoint_info(&self, present: bool) -> EndpointInfo {
        EndpointInfo {
            fullname: format!("localsend://{}:{}", self.ip, self.port),
            id: format!("localsend://{}", self.fingerprint),
            name: Some(self.alias.clone()),
            ip: Some(self.ip.to_string()),
            port: Some(self.port.to_string()),
            rtype: Some(self.device_type.clone()),
            present: Some(present),
            ble_addr: None,
            ble_psm: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrepareUploadRequest {
    info: PeerInfo,
    files: HashMap<String, IncomingFileMeta>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeerInfo {
    alias: String,
    #[serde(default)]
    device_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncomingFileMeta {
    id: String,
    file_name: String,
    size: u64,
    file_type: String,
    #[serde(default)]
    preview: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PrepareUploadResponse {
    session_id: String,
    files: HashMap<String, String>,
}

struct ActiveSession {
    channel_id: String,
    sender_info: RemoteDeviceInfo,
    files: HashMap<String, SessionFile>,
    completed_files: HashSet<String>,
    saved_paths: Vec<String>,
    destination_dir: PathBuf,
    total_bytes: u64,
    ack_bytes: u64,
    cancelled: bool,
}

struct SessionFile {
    file_name: String,
    token: String,
}

struct LocalSendHub {
    app: AppHandle,
    fingerprint: String,
    pending_consent: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    sessions: Mutex<HashMap<String, ActiveSession>>,
    outbound_cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    peers: Mutex<HashMap<String, DiscoveredPeer>>,
    scan_in_progress: AtomicBool,
}

impl LocalSendHub {
    fn current_alias(&self) -> String {
        rqs_lib::get_device_name()
    }

    fn device_info_response(&self) -> DeviceInfoResponse {
        DeviceInfoResponse {
            alias: self.current_alias(),
            version: PROTOCOL_VERSION.to_string(),
            device_model: Some("Linux".to_string()),
            device_type: Some("desktop".to_string()),
            fingerprint: self.fingerprint.clone(),
            download: false,
        }
    }

    fn announcement(&self, announce: bool) -> DeviceAnnouncement {
        DeviceAnnouncement {
            alias: self.current_alias(),
            version: PROTOCOL_VERSION.to_string(),
            device_model: Some("Linux".to_string()),
            device_type: Some("desktop".to_string()),
            fingerprint: self.fingerprint.clone(),
            port: LOCALSEND_PORT,
            protocol: "http".to_string(),
            download: false,
            announce,
        }
    }

    fn emit_channel(&self, msg: ChannelMessage) {
        let state: tauri::State<'_, AppState> = self.app.state();
        let _ = state.message_sender.send(msg);
    }

    fn emit_endpoint(&self, endpoint: EndpointInfo) {
        let state: tauri::State<'_, AppState> = self.app.state();
        let _ = state.dch_sender.send(endpoint);
    }

    async fn upsert_peer(
        &self,
        fingerprint: String,
        alias: String,
        ip: IpAddr,
        port: u16,
        protocol: String,
        device_type: Option<&str>,
    ) {
        if fingerprint.is_empty() || fingerprint == self.fingerprint {
            return;
        }
        let mapped_type = map_device_type(device_type);
        let peer = DiscoveredPeer {
            fingerprint: fingerprint.clone(),
            alias,
            ip,
            port,
            protocol,
            device_type: mapped_type,
            last_seen: Instant::now(),
        };
        let endpoint = peer.to_endpoint_info(true);
        let should_emit = {
            let mut peers = self.peers.lock().await;
            let changed = match peers.get(&fingerprint) {
                Some(prev) => {
                    prev.alias != peer.alias
                        || prev.ip != peer.ip
                        || prev.port != peer.port
                        || prev.device_type != peer.device_type
                }
                None => true,
            };
            peers.insert(fingerprint, peer);
            changed
        };
        if should_emit {
            self.emit_endpoint(endpoint);
        }
    }

    async fn replay_cached_peers(&self) {
        let now = Instant::now();
        let endpoints: Vec<EndpointInfo> = {
            let mut peers = self.peers.lock().await;
            peers.retain(|_, p| now.duration_since(p.last_seen) <= PEER_TTL);
            peers.values().map(|p| p.to_endpoint_info(true)).collect()
        };
        for ep in endpoints {
            self.emit_endpoint(ep);
        }
    }
}

fn map_device_type(dt: Option<&str>) -> DeviceType {
    match dt.unwrap_or("").to_lowercase().as_str() {
        "mobile" => DeviceType::Phone,
        "tablet" => DeviceType::Tablet,
        "desktop" | "headless" | "server" => DeviceType::Laptop,
        _ => DeviceType::Unknown,
    }
}

fn sanitize_filename(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let cleaned: String = base
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == '\0' { '_' } else { c })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "file".to_string()
    } else {
        cleaned
    }
}

fn unique_dest_path(dir: &Path, filename: &str) -> PathBuf {
    let safe = sanitize_filename(filename);
    let candidate = dir.join(&safe);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(&safe)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = Path::new(&safe)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    for i in 1..10000 {
        let alt = if ext.is_empty() {
            format!("{stem} ({i})")
        } else {
            format!("{stem} ({i}).{ext}")
        };
        let p = dir.join(alt);
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{stem}_{}", next_id("")))
}

fn default_download_dir(app: &AppHandle) -> PathBuf {
    if let Some(p) = get_download_path(app) {
        if !p.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(&p);
            return p;
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    let scaricati = PathBuf::from(&home).join("Scaricati");
    if scaricati.is_dir() {
        return scaricati;
    }
    let downloads = PathBuf::from(&home).join("Downloads");
    let _ = std::fs::create_dir_all(&downloads);
    downloads
}

pub fn spawn_localsend_server(app: AppHandle) {
    let fingerprint = next_id("rqs-ls-");

    let hub = Arc::new(LocalSendHub {
        app: app.clone(),
        fingerprint,
        pending_consent: Mutex::new(HashMap::new()),
        sessions: Mutex::new(HashMap::new()),
        outbound_cancels: Mutex::new(HashMap::new()),
        peers: Mutex::new(HashMap::new()),
        scan_in_progress: AtomicBool::new(false),
    });

    let _ = HUB.set(hub.clone());

    // 1. Action listener: bridges Accept/Reject/Cancel from RQuickShare UI into LocalSend sessions
    let hub_actions = hub.clone();
    tauri::async_runtime::spawn(async move {
        let state: tauri::State<'_, AppState> = hub_actions.app.state();
        let mut rx = state.message_sender.subscribe();
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    if msg.direction != ChannelDirection::FrontToLib {
                        continue;
                    }
                    // Outbound LocalSend cancellation (id = "localsend://<fingerprint>")
                    if msg.id.starts_with("localsend://") {
                        if msg.action == Some(ChannelAction::CancelTransfer) {
                            if let Some(cancel_tx) =
                                hub_actions.outbound_cancels.lock().await.remove(&msg.id)
                            {
                                let _ = cancel_tx.send(true);
                            }
                        }
                        continue;
                    }
                    if !msg.id.starts_with("ls_") {
                        continue;
                    }
                    match msg.action {
                        Some(ChannelAction::AcceptTransfer) => {
                            if let Some(tx) = hub_actions.pending_consent.lock().await.remove(&msg.id)
                            {
                                let _ = tx.send(true);
                            }
                        }
                        Some(ChannelAction::RejectTransfer) => {
                            if let Some(tx) = hub_actions.pending_consent.lock().await.remove(&msg.id)
                            {
                                let _ = tx.send(false);
                            }
                        }
                        Some(ChannelAction::CancelTransfer) => {
                            if let Some(tx) = hub_actions.pending_consent.lock().await.remove(&msg.id)
                            {
                                let _ = tx.send(false);
                            }
                            let mut sessions = hub_actions.sessions.lock().await;
                            for sess in sessions.values_mut() {
                                if sess.channel_id == msg.id {
                                    sess.cancelled = true;
                                }
                            }
                            hub_actions.emit_channel(ChannelMessage {
                                id: msg.id,
                                direction: ChannelDirection::LibToFront,
                                action: None,
                                rtype: Some(TransferType::Inbound),
                                state: Some(State::Cancelled),
                                meta: None,
                            });
                        }
                        None => {}
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });

    // 2. UDP Multicast Discovery (224.0.0.167:53317) across all active IPv4 interfaces
    let hub_udp = hub.clone();
    tauri::async_runtime::spawn(async move {
        run_udp_discovery(hub_udp).await;
    });

    // 3. Peer TTL reaper (removes stale peers after PEER_TTL)
    let hub_reaper = hub.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let now = Instant::now();
            let expired: Vec<EndpointInfo> = {
                let mut peers = hub_reaper.peers.lock().await;
                let mut stale = Vec::new();
                peers.retain(|_, p| {
                    if now.duration_since(p.last_seen) > PEER_TTL {
                        stale.push(p.to_endpoint_info(false));
                        false
                    } else {
                        true
                    }
                });
                stale
            };
            for ep in expired {
                hub_reaper.emit_endpoint(ep);
            }
        }
    });

    // 4. HTTP Receive Server (0.0.0.0:53317)
    let hub_http = hub.clone();
    tauri::async_runtime::spawn(async move {
        run_http_server(hub_http).await;
    });
}

/// Triggered when the user starts discovery:
/// 1. Immediately replays cached live LocalSend peers (0ms latency).
/// 2. Fires an exponential 3-packet UDP multicast burst across all active NICs (0, 100, 500ms).
/// 3. Launches a parallel /24 unicast fallback scan (C=128, timeout=400ms) for networks where
///    multicast is filtered or blocked.
pub fn trigger_discovery_scan() {
    let Some(hub) = HUB.get().cloned() else {
        return;
    };

    // 1. Instant replay of cached peers + 3-packet multicast burst
    let hub_burst = hub.clone();
    tauri::async_runtime::spawn(async move {
        hub_burst.replay_cached_peers().await;
        send_multicast_burst(hub_burst, true).await;
    });

    // 2. Parallel /24 unicast fallback scan (deduplicated)
    if hub
        .scan_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        let hub_scan = hub.clone();
        tauri::async_runtime::spawn(async move {
            run_parallel_subnet_scan(hub_scan.clone()).await;
            hub_scan.scan_in_progress.store(false, Ordering::SeqCst);
        });
    }
}

/// Enumerates all active non-loopback, non-unspecified IPv4 interfaces as `(ip, netmask)`.
fn active_ipv4_interfaces() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return out;
    };
    for iface in ifaces {
        if iface.is_loopback() {
            continue;
        }
        if let if_addrs::IfAddr::V4(v4) = iface.addr {
            let ip = v4.ip;
            if ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() {
                continue;
            }
            if seen.insert(ip) {
                out.push((ip, v4.netmask));
            }
        }
    }
    out
}

/// Builds a UDP multicast listener with SO_REUSEADDR (+ SO_REUSEPORT on Unix)
/// and joins 224.0.0.167 on every active IPv4 interface.
fn build_multicast_recv_socket() -> std::io::Result<UdpSocket> {
    build_multicast_recv_socket_on_port(LOCALSEND_PORT)
}

fn build_multicast_recv_socket_on_port(port: u16) -> std::io::Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    #[cfg(unix)]
    {
        let _ = sock.set_reuse_port(true);
    }
    sock.set_nonblocking(true)?;
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
    sock.bind(&bind_addr.into())?;

    let ifaces = active_ipv4_interfaces();
    let mut joined_any = false;
    for (ip, _) in &ifaces {
        if sock.join_multicast_v4(&MULTICAST_ADDR, ip).is_ok() {
            joined_any = true;
        }
    }
    if !joined_any {
        if let Err(e) = sock.join_multicast_v4(&MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED) {
            warn!("LocalSend join_multicast_v4 fallback failed: {e}");
        }
    }
    let _ = sock.set_multicast_loop_v4(true);

    let std_sock: std::net::UdpSocket = sock.into();
    UdpSocket::from_std(std_sock)
}

/// Sends a UDP multicast payload out of every active IPv4 interface so VPNs / virtual bridges
/// cannot hijack the default multicast route.
async fn send_multicast_all_interfaces(payload: &[u8]) {
    let multicast_target = SocketAddr::from((MULTICAST_ADDR, LOCALSEND_PORT));
    let ifaces = active_ipv4_interfaces();

    let Ok(send_sock) = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0))).await else {
        return;
    };
    let _ = send_sock.set_multicast_loop_v4(true);
    let _ = send_sock.set_multicast_ttl_v4(2);

    if ifaces.is_empty() {
        let _ = send_sock.send_to(payload, multicast_target).await;
        return;
    }

    let sock_ref = socket2::SockRef::from(&send_sock);
    for (iface_ip, _) in ifaces {
        if sock_ref.set_multicast_if_v4(&iface_ip).is_ok() {
            let _ = send_sock.send_to(payload, multicast_target).await;
        }
    }
}

/// Sends an exponential burst of announcements (0ms, 100ms, 500ms) across all active NICs.
async fn send_multicast_burst(hub: Arc<LocalSendHub>, announce: bool) {
    let mut prev_ms = 0u64;
    for &delay_ms in BURST_DELAYS_MS {
        let delta = delay_ms.saturating_sub(prev_ms);
        if delta > 0 {
            tokio::time::sleep(Duration::from_millis(delta)).await;
        }
        prev_ms = delay_ms;
        if let Ok(payload) = serde_json::to_vec(&hub.announcement(announce)) {
            send_multicast_all_interfaces(&payload).await;
        }
    }
}

fn build_tls_connector() -> Option<tokio_native_tls::TlsConnector> {
    native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .build()
        .ok()
        .map(tokio_native_tls::TlsConnector::from)
}

fn parse_http_json_body<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Option<T> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let body = &raw[split + 4..];
    serde_json::from_slice::<T>(body).ok()
}

/// Sends `POST /api/localsend/v2/register` over HTTP or HTTPS (accepting self-signed TLS certs),
/// and if the peer returns a valid `DeviceInfoResponse`, registers the peer in `hub.peers`.
async fn register_with_peer(
    hub: Arc<LocalSendHub>,
    target_ip: IpAddr,
    target_port: u16,
    protocol: &str,
    timeout: Duration,
) -> bool {
    let addr = SocketAddr::new(target_ip, target_port);
    let Ok(Ok(stream)) = tokio::time::timeout(timeout, TcpStream::connect(addr)).await else {
        return false;
    };

    register_over_stream(hub, stream, target_ip, target_port, protocol, timeout).await
}

async fn register_over_stream(
    hub: Arc<LocalSendHub>,
    mut stream: TcpStream,
    target_ip: IpAddr,
    target_port: u16,
    protocol: &str,
    timeout: Duration,
) -> bool {
    let reg_body = match serde_json::to_string(&hub.announcement(false)) {
        Ok(b) => b,
        Err(_) => return false,
    };
    let req = format!(
        "POST /api/localsend/v2/register HTTP/1.1\r\nHost: {target_ip}:{target_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        reg_body.len(),
        reg_body
    );

    let mut resp_buf = Vec::with_capacity(2048);

    if protocol.eq_ignore_ascii_case("https") {
        let Some(connector) = build_tls_connector() else {
            return false;
        };
        let Ok(Ok(mut tls_stream)) =
            tokio::time::timeout(timeout, connector.connect(&target_ip.to_string(), stream)).await
        else {
            return false;
        };
        if tokio::time::timeout(timeout, tls_stream.write_all(req.as_bytes()))
            .await
            .is_err()
        {
            return false;
        }
        let _ = tokio::time::timeout(timeout, tls_stream.read_to_end(&mut resp_buf)).await;
    } else {
        if tokio::time::timeout(timeout, stream.write_all(req.as_bytes()))
            .await
            .is_err()
        {
            return false;
        }
        let _ = tokio::time::timeout(timeout, stream.read_to_end(&mut resp_buf)).await;
    }

    if let Some(info) = parse_http_json_body::<DeviceInfoResponse>(&resp_buf) {
        hub.upsert_peer(
            info.fingerprint,
            info.alias,
            target_ip,
            target_port,
            protocol.to_string(),
            info.device_type.as_deref(),
        )
        .await;
        return true;
    }
    !resp_buf.is_empty()
}

/// Computes all candidate `/24` host IPs for the given local IPv4 interfaces, excluding self IPs.
fn candidate_subnet_ips(ifaces: &[(Ipv4Addr, Ipv4Addr)]) -> Vec<Ipv4Addr> {
    let self_ips: HashSet<Ipv4Addr> = ifaces.iter().map(|(ip, _)| *ip).collect();
    let mut seen_prefixes: HashSet<[u8; 3]> = HashSet::new();
    let mut candidates = Vec::new();

    for &(ip, _) in ifaces {
        let octets = ip.octets();
        let prefix = [octets[0], octets[1], octets[2]];
        if !seen_prefixes.insert(prefix) {
            continue;
        }
        for host in 1u8..=254u8 {
            let cand = Ipv4Addr::new(prefix[0], prefix[1], prefix[2], host);
            if !self_ips.contains(&cand) {
                candidates.push(cand);
            }
        }
    }
    candidates
}

/// Parallel /24 unicast fallback scan (C=128, connect timeout=400ms -> <=800ms per /24).
/// Only attempts HTTPS/HTTP register if TCP port 53317 is actually open.
async fn run_parallel_subnet_scan(hub: Arc<LocalSendHub>) {
    let ifaces = active_ipv4_interfaces();
    let candidates = candidate_subnet_ips(&ifaces);
    if candidates.is_empty() {
        return;
    }

    let sem = Arc::new(Semaphore::new(SUBNET_SCAN_CONCURRENCY));
    let mut handles = Vec::with_capacity(candidates.len());

    for cand_ip in candidates {
        let sem_clone = sem.clone();
        let hub_clone = hub.clone();
        handles.push(tokio::spawn(async move {
            let Ok(_permit) = sem_clone.acquire_owned().await else {
                return;
            };
            let addr = SocketAddr::new(IpAddr::V4(cand_ip), LOCALSEND_PORT);
            // Fast TCP connect probe first: dead/closed hosts fail immediately or in <=400ms
            let Ok(Ok(stream)) =
                tokio::time::timeout(SUBNET_PROBE_TIMEOUT, TcpStream::connect(addr)).await
            else {
                return;
            };

            // Port 53317 is open! Try HTTPS first (LocalSend v2 default), then HTTP fallback.
            let io_timeout = Duration::from_millis(1200);
            if !register_over_stream(
                hub_clone.clone(),
                stream,
                IpAddr::V4(cand_ip),
                LOCALSEND_PORT,
                "https",
                io_timeout,
            )
            .await
            {
                let _ = register_with_peer(
                    hub_clone,
                    IpAddr::V4(cand_ip),
                    LOCALSEND_PORT,
                    "http",
                    io_timeout,
                )
                .await;
            }
        }));
    }

    for h in handles {
        let _ = h.await;
    }
}

async fn run_udp_discovery(hub: Arc<LocalSendHub>) {
    let socket = match build_multicast_recv_socket() {
        Ok(s) => Arc::new(s),
        Err(e) => {
            warn!("LocalSend UDP bind on port {LOCALSEND_PORT} failed: {e}");
            return;
        }
    };

    info!("LocalSend UDP multicast discovery active on {MULTICAST_ADDR}:{LOCALSEND_PORT}");

    // Startup burst + periodic multicast announcement every 5s when visible
    let hub_announce = hub.clone();
    tokio::spawn(async move {
        if get_visibility(&hub_announce.app) != Visibility::Invisible {
            send_multicast_burst(hub_announce.clone(), true).await;
        }
        loop {
            tokio::time::sleep(PERIODIC_ANNOUNCE_INTERVAL).await;
            if get_visibility(&hub_announce.app) != Visibility::Invisible {
                if let Ok(payload) = serde_json::to_vec(&hub_announce.announcement(true)) {
                    send_multicast_all_interfaces(&payload).await;
                }
            }
        }
    });

    // Listen for peer announcements, record them in peer registry, and reply over multicast + TCP
    let mut buf = vec![0u8; 4096];
    loop {
        let Ok((n, peer_addr)) = socket.recv_from(&mut buf).await else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let Ok(peer) = serde_json::from_slice::<DeviceAnnouncement>(&buf[..n]) else {
            continue;
        };
        if peer.fingerprint == hub.fingerprint {
            continue;
        }

        // Record & emit the discovered peer immediately (works for both announce: true & false)
        hub.upsert_peer(
            peer.fingerprint.clone(),
            peer.alias.clone(),
            peer_addr.ip(),
            peer.port,
            peer.protocol.clone(),
            peer.device_type.as_deref(),
        )
        .await;

        if get_visibility(&hub.app) == Visibility::Invisible {
            continue;
        }

        if peer.announce {
            // 1. Reply via multicast across all active interfaces (announce: false)
            if let Ok(reply) = serde_json::to_vec(&hub.announcement(false)) {
                send_multicast_all_interfaces(&reply).await;
            }
            // 2. Also reply reliably via TCP POST /api/localsend/v2/register (both HTTP & HTTPS!)
            let hub_reply = hub.clone();
            let target_ip = peer_addr.ip();
            let target_port = peer.port;
            let protocol = peer.protocol.clone();
            tokio::spawn(async move {
                let _ = register_with_peer(
                    hub_reply,
                    target_ip,
                    target_port,
                    &protocol,
                    Duration::from_secs(2),
                )
                .await;
            });
        }
    }
}

async fn run_http_server(hub: Arc<LocalSendHub>) {
    let listener = match TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], LOCALSEND_PORT))).await {
        Ok(l) => l,
        Err(e) => {
            error!("LocalSend HTTP bind on port {LOCALSEND_PORT} failed: {e}");
            return;
        }
    };
    info!("LocalSend HTTP receive server listening on 0.0.0.0:{LOCALSEND_PORT}");

    loop {
        match listener.accept().await {
            Ok((stream, peer_addr)) => {
                let hub_clone = hub.clone();
                tokio::spawn(async move {
                    let _ = handle_http_connection(stream, peer_addr, hub_clone).await;
                });
            }
            Err(e) => {
                warn!("LocalSend accept error: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.to_string(), percent_decode(v));
        }
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn send_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: Option<&str>,
    body: &[u8],
) -> std::io::Result<()> {
    let mut resp = format!("HTTP/1.1 {status}\r\n");
    if let Some(ct) = content_type {
        resp.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    resp.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    stream.write_all(resp.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

async fn read_body_bytes(
    reader: &mut BufReader<TcpStream>,
    content_length: Option<usize>,
    is_chunked: bool,
    max_len: usize,
) -> std::io::Result<Vec<u8>> {
    if is_chunked {
        let mut out = Vec::new();
        loop {
            let mut size_line = String::new();
            reader.read_line(&mut size_line).await?;
            let size_str = size_line.trim().split(';').next().unwrap_or("0");
            let chunk_size = usize::from_str_radix(size_str, 16).unwrap_or(0);
            if chunk_size == 0 {
                let mut crlf = [0u8; 2];
                let _ = reader.read_exact(&mut crlf).await;
                break;
            }
            if out.len() + chunk_size > max_len {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "body too large",
                ));
            }
            let mut chunk = vec![0u8; chunk_size];
            reader.read_exact(&mut chunk).await?;
            out.extend_from_slice(&chunk);
            let mut crlf = [0u8; 2];
            let _ = reader.read_exact(&mut crlf).await;
        }
        Ok(out)
    } else {
        let len = content_length.unwrap_or(0).min(max_len);
        let mut buf = vec![0u8; len];
        if len > 0 {
            reader.read_exact(&mut buf).await?;
        }
        Ok(buf)
    }
}

async fn handle_http_connection(
    stream: TcpStream,
    peer_addr: SocketAddr,
    hub: Arc<LocalSendHub>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }

    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0].to_string();
    let full_target = parts[1].to_string();
    let (path, query_str) = full_target
        .split_once('?')
        .map(|(p, q)| (p.to_string(), q.to_string()))
        .unwrap_or((full_target, String::new()));

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vl = v.trim();
            if kl == "content-length" {
                content_length = vl.parse::<usize>().ok();
            } else if kl == "transfer-encoding" && vl.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            }
        }
    }

    match (method.as_str(), path.as_str()) {
        ("GET", "/api/localsend/v2/info") | ("POST", "/api/localsend/v2/register") => {
            if let Ok(req_body) =
                read_body_bytes(&mut reader, content_length, is_chunked, 64 * 1024).await
            {
                if let Ok(peer) = serde_json::from_slice::<DeviceAnnouncement>(&req_body) {
                    hub.upsert_peer(
                        peer.fingerprint,
                        peer.alias,
                        peer_addr.ip(),
                        peer.port,
                        peer.protocol,
                        peer.device_type.as_deref(),
                    )
                    .await;
                }
            }
            let body = serde_json::to_vec(&hub.device_info_response()).unwrap_or_default();
            let mut stream = reader.into_inner();
            send_response(&mut stream, "200 OK", Some("application/json"), &body).await?;
        }

        ("POST", "/api/localsend/v2/prepare-upload") => {
            let body = read_body_bytes(&mut reader, content_length, is_chunked, 4 * 1024 * 1024)
                .await
                .unwrap_or_default();
            let mut stream = reader.into_inner();

            if get_visibility(&hub.app) == Visibility::Invisible {
                send_response(&mut stream, "403 Forbidden", None, b"Invisible").await?;
                return Ok(());
            }

            let Ok(req) = serde_json::from_slice::<PrepareUploadRequest>(&body) else {
                send_response(&mut stream, "400 Bad Request", None, b"Invalid JSON").await?;
                return Ok(());
            };

            if req.files.is_empty() {
                send_response(&mut stream, "400 Bad Request", None, b"No files").await?;
                return Ok(());
            }

            let session_id = next_id("s");
            let channel_id = format!("ls_{session_id}");
            let sender_info = RemoteDeviceInfo {
                name: req.info.alias.clone(),
                device_type: map_device_type(req.info.device_type.as_deref()),
            };

            // Detect text-only transfer (LocalSend sends text as text/plain with preview)
            let single_text = if req.files.len() == 1 {
                req.files.values().next().and_then(|f| {
                    if f.file_type == "text/plain" {
                        f.preview.clone()
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            let file_names: Vec<String> = req.files.values().map(|f| f.file_name.clone()).collect();
            let total_bytes: u64 = req.files.values().map(|f| f.size).sum();

            // Register consent waiter before emitting UI event
            let (tx, rx) = oneshot::channel::<bool>();
            hub.pending_consent
                .lock()
                .await
                .insert(channel_id.clone(), tx);

            let (text_type, text_desc, text_payload, files_opt) = if let Some(ref txt) = single_text
            {
                let tt = if txt.starts_with("http://") || txt.starts_with("https://") {
                    TextPayloadType::Url
                } else {
                    TextPayloadType::Text
                };
                (Some(tt), Some(txt.clone()), Some(txt.clone()), None)
            } else {
                (None, None, None, Some(file_names.clone()))
            };

            hub.emit_channel(ChannelMessage {
                id: channel_id.clone(),
                direction: ChannelDirection::LibToFront,
                action: None,
                rtype: Some(TransferType::Inbound),
                state: Some(State::WaitingForUserConsent),
                meta: Some(TransferMetadata {
                    id: channel_id.clone(),
                    source: Some(sender_info.clone()),
                    pin_code: None,
                    destination: None,
                    files: files_opt.clone(),
                    text_type: text_type.clone(),
                    text_description: text_desc.clone(),
                    text_payload: text_payload.clone(),
                    total_bytes,
                    ack_bytes: 0,
                }),
            });

            // Wait up to 120 seconds for user (or Trusted Device auto-accept)
            let accepted = tokio::time::timeout(Duration::from_secs(120), rx)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or(false);
            hub.pending_consent.lock().await.remove(&channel_id);

            if !accepted {
                hub.emit_channel(ChannelMessage {
                    id: channel_id,
                    direction: ChannelDirection::LibToFront,
                    action: None,
                    rtype: Some(TransferType::Inbound),
                    state: Some(State::Rejected),
                    meta: None,
                });
                send_response(&mut stream, "403 Forbidden", None, b"Rejected").await?;
                return Ok(());
            }

            // Text-only transfer: complete immediately with HTTP 204 No Content!
            if single_text.is_some() {
                hub.emit_channel(ChannelMessage {
                    id: channel_id.clone(),
                    direction: ChannelDirection::LibToFront,
                    action: None,
                    rtype: Some(TransferType::Inbound),
                    state: Some(State::Finished),
                    meta: Some(TransferMetadata {
                        id: channel_id,
                        source: Some(sender_info),
                        pin_code: None,
                        destination: None,
                        files: None,
                        text_type,
                        text_description: text_desc,
                        text_payload,
                        total_bytes,
                        ack_bytes: total_bytes,
                    }),
                });
                send_response(&mut stream, "204 No Content", None, &[]).await?;
                return Ok(());
            }

            // File transfer: generate tokens and store active session
            let mut file_tokens = HashMap::new();
            let mut session_files = HashMap::new();
            for (fid, fmeta) in req.files {
                let tok = next_id("t");
                file_tokens.insert(fid.clone(), tok.clone());
                session_files.insert(
                    fid,
                    SessionFile {
                        file_name: fmeta.file_name,
                        token: tok,
                    },
                );
            }

            let dest_dir = default_download_dir(&hub.app);
            hub.sessions.lock().await.insert(
                session_id.clone(),
                ActiveSession {
                    channel_id: channel_id.clone(),
                    sender_info: sender_info.clone(),
                    files: session_files,
                    completed_files: HashSet::new(),
                    saved_paths: Vec::new(),
                    destination_dir: dest_dir.clone(),
                    total_bytes,
                    ack_bytes: 0,
                    cancelled: false,
                },
            );

            hub.emit_channel(ChannelMessage {
                id: channel_id.clone(),
                direction: ChannelDirection::LibToFront,
                action: None,
                rtype: Some(TransferType::Inbound),
                state: Some(State::ReceivingFiles),
                meta: Some(TransferMetadata {
                    id: channel_id,
                    source: Some(sender_info),
                    pin_code: None,
                    destination: Some(dest_dir.to_string_lossy().to_string()),
                    files: Some(file_names),
                    text_type: None,
                    text_description: None,
                    text_payload: None,
                    total_bytes,
                    ack_bytes: 0,
                }),
            });

            let resp_json = serde_json::to_vec(&PrepareUploadResponse {
                session_id,
                files: file_tokens,
            })
            .unwrap_or_default();
            send_response(&mut stream, "200 OK", Some("application/json"), &resp_json).await?;
        }

        ("POST", "/api/localsend/v2/upload") => {
            let params = parse_query(&query_str);
            let session_id = params.get("sessionId").cloned().unwrap_or_default();
            let file_id = params.get("fileId").cloned().unwrap_or_default();
            let token = params.get("token").cloned().unwrap_or_default();

            let dest_path_opt = {
                let sessions = hub.sessions.lock().await;
                sessions.get(&session_id).and_then(|s| {
                    if s.cancelled {
                        return None;
                    }
                    s.files.get(&file_id).and_then(|f| {
                        if f.token == token {
                            Some(unique_dest_path(&s.destination_dir, &f.file_name))
                        } else {
                            None
                        }
                    })
                })
            };

            let Some(dest_path) = dest_path_opt else {
                let mut stream = reader.into_inner();
                send_response(&mut stream, "403 Forbidden", None, b"Invalid token").await?;
                return Ok(());
            };

            let mut file = File::create(&dest_path).await?;
            let mut written: u64 = 0;

            if is_chunked {
                loop {
                    let mut size_line = String::new();
                    reader.read_line(&mut size_line).await?;
                    let size_str = size_line.trim().split(';').next().unwrap_or("0");
                    let mut remaining = usize::from_str_radix(size_str, 16).unwrap_or(0);
                    if remaining == 0 {
                        let mut crlf = [0u8; 2];
                        let _ = reader.read_exact(&mut crlf).await;
                        break;
                    }
                    let mut buf = [0u8; 32768];
                    while remaining > 0 {
                        let to_read = remaining.min(buf.len());
                        let n = reader.read(&mut buf[..to_read]).await?;
                        if n == 0 {
                            break;
                        }
                        file.write_all(&buf[..n]).await?;
                        written += n as u64;
                        remaining -= n;
                    }
                    let mut crlf = [0u8; 2];
                    let _ = reader.read_exact(&mut crlf).await;
                }
            } else if let Some(mut remaining) = content_length {
                let mut buf = [0u8; 32768];
                while remaining > 0 {
                    let to_read = remaining.min(buf.len());
                    let n = reader.read(&mut buf[..to_read]).await?;
                    if n == 0 {
                        break;
                    }
                    file.write_all(&buf[..n]).await?;
                    written += n as u64;
                    remaining -= n;
                }
            }
            file.flush().await?;

            // Update session progress & check completion
            let completion_msg = {
                let mut sessions = hub.sessions.lock().await;
                if let Some(sess) = sessions.get_mut(&session_id) {
                    sess.ack_bytes = sess.ack_bytes.saturating_add(written);
                    sess.completed_files.insert(file_id.clone());
                    sess.saved_paths
                        .push(dest_path.to_string_lossy().to_string());

                    let all_done = sess.completed_files.len() >= sess.files.len();
                    let destination = if sess.saved_paths.len() == 1 && all_done {
                        sess.saved_paths[0].clone()
                    } else {
                        sess.destination_dir.to_string_lossy().to_string()
                    };
                    let file_list: Vec<String> = sess
                        .saved_paths
                        .iter()
                        .map(|p| {
                            Path::new(p)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or(p)
                                .to_string()
                        })
                        .collect();

                    let msg = ChannelMessage {
                        id: sess.channel_id.clone(),
                        direction: ChannelDirection::LibToFront,
                        action: None,
                        rtype: Some(TransferType::Inbound),
                        state: Some(if all_done {
                            State::Finished
                        } else {
                            State::ReceivingFiles
                        }),
                        meta: Some(TransferMetadata {
                            id: sess.channel_id.clone(),
                            source: Some(sess.sender_info.clone()),
                            pin_code: None,
                            destination: Some(destination),
                            files: Some(file_list),
                            text_type: None,
                            text_description: None,
                            text_payload: None,
                            total_bytes: sess.total_bytes,
                            ack_bytes: sess.ack_bytes,
                        }),
                    };
                    if all_done {
                        sessions.remove(&session_id);
                    }
                    Some(msg)
                } else {
                    None
                }
            };

            if let Some(msg) = completion_msg {
                hub.emit_channel(msg);
            }

            let mut stream = reader.into_inner();
            send_response(&mut stream, "200 OK", None, &[]).await?;
        }

        ("POST", "/api/localsend/v2/cancel") => {
            let params = parse_query(&query_str);
            let session_id = params.get("sessionId").cloned().unwrap_or_default();
            let cancelled_id = {
                let mut sessions = hub.sessions.lock().await;
                sessions.remove(&session_id).map(|s| s.channel_id)
            };
            if let Some(cid) = cancelled_id {
                hub.emit_channel(ChannelMessage {
                    id: cid,
                    direction: ChannelDirection::LibToFront,
                    action: None,
                    rtype: Some(TransferType::Inbound),
                    state: Some(State::Cancelled),
                    meta: None,
                });
            }
            let mut stream = reader.into_inner();
            send_response(&mut stream, "200 OK", None, &[]).await?;
        }

        _ => {
            let mut stream = reader.into_inner();
            send_response(&mut stream, "404 Not Found", None, b"Not Found").await?;
        }
    }

    Ok(())
}

// ============================================================================
// LocalSend v2 Outbound Client (HTTP/1.1 + Self-Signed TLS, Keep-Alive Pool,
// 2-Stage Asynchronous Disk-to-Socket Pipeline)
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboundPrepareRequest {
    info: DeviceAnnouncement,
    files: HashMap<String, OutboundFileMeta>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboundFileMeta {
    id: String,
    file_name: String,
    size: u64,
    file_type: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutboundPrepareResponse {
    session_id: String,
    #[serde(default)]
    files: HashMap<String, String>,
}

#[derive(Debug, Clone)]
struct PreparedLocalFile {
    id: String,
    path: PathBuf,
    file_name: String,
    size: u64,
    mime_type: String,
}

enum TransportStream {
    Plain(TcpStream),
    Tls(tokio_native_tls::TlsStream<TcpStream>),
}

impl AsyncRead for TransportStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            TransportStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            TransportStream::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for TransportStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            TransportStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            TransportStream::Tls(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            TransportStream::Plain(s) => Pin::new(s).poll_flush(cx),
            TransportStream::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            TransportStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            TransportStream::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

struct KeepAliveConn {
    reader: BufReader<TransportStream>,
}

impl KeepAliveConn {
    async fn connect(
        ip: IpAddr,
        port: u16,
        use_tls: bool,
        timeout: Duration,
    ) -> Result<Self, String> {
        let addr = SocketAddr::new(ip, port);
        let tcp = tokio::time::timeout(timeout, TcpStream::connect(addr))
            .await
            .map_err(|_| format!("connect timeout to {addr}"))?
            .map_err(|e| format!("tcp connect to {addr} failed: {e}"))?;
        let _ = tcp.set_nodelay(true);

        let transport = if use_tls {
            let connector =
                build_tls_connector().ok_or_else(|| "failed to build TLS connector".to_string())?;
            let tls = tokio::time::timeout(timeout, connector.connect(&ip.to_string(), tcp))
                .await
                .map_err(|_| format!("TLS handshake timeout to {addr}"))?
                .map_err(|e| format!("TLS handshake to {addr} failed: {e}"))?;
            TransportStream::Tls(tls)
        } else {
            TransportStream::Plain(tcp)
        };

        Ok(Self {
            reader: BufReader::with_capacity(16 * 1024, transport),
        })
    }

    fn stream_mut(&mut self) -> &mut TransportStream {
        self.reader.get_mut()
    }
}

struct HttpResponse {
    status: u16,
    body: Vec<u8>,
    keep_alive: bool,
}

async fn read_http_response(
    reader: &mut BufReader<TransportStream>,
    max_body: usize,
) -> std::io::Result<HttpResponse> {
    let mut status_line = String::new();
    let n = reader.read_line(&mut status_line).await?;
    if n == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "connection closed before HTTP status line",
        ));
    }
    let mut parts = status_line.trim().split_whitespace();
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid HTTP status line: {}", status_line.trim()),
        ));
    }
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid HTTP status code: {}", status_line.trim()),
            )
        })?;

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    let mut keep_alive = version.eq_ignore_ascii_case("HTTP/1.1");

    loop {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line).await?;
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vl = v.trim();
            if kl == "content-length" {
                content_length = vl.parse::<usize>().ok();
            } else if kl == "transfer-encoding" && vl.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            } else if kl == "connection" {
                let vlow = vl.to_ascii_lowercase();
                if vlow.contains("close") {
                    keep_alive = false;
                } else if vlow.contains("keep-alive") {
                    keep_alive = true;
                }
            }
        }
    }

    let body = if status == 204 || status == 304 || (100..200).contains(&status) {
        Vec::new()
    } else if is_chunked {
        let mut out = Vec::new();
        loop {
            let mut size_line = String::new();
            reader.read_line(&mut size_line).await?;
            let size_str = size_line.trim().split(';').next().unwrap_or("0");
            let chunk_size = usize::from_str_radix(size_str, 16).unwrap_or(0);
            if chunk_size == 0 {
                let mut crlf = [0u8; 2];
                let _ = reader.read_exact(&mut crlf).await;
                break;
            }
            if out.len() + chunk_size > max_body {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "response body too large",
                ));
            }
            let mut chunk = vec![0u8; chunk_size];
            reader.read_exact(&mut chunk).await?;
            out.extend_from_slice(&chunk);
            let mut crlf = [0u8; 2];
            let _ = reader.read_exact(&mut crlf).await;
        }
        out
    } else if let Some(cl) = content_length {
        let to_read = cl.min(max_body);
        let mut buf = vec![0u8; to_read];
        if to_read > 0 {
            reader.read_exact(&mut buf).await?;
        }
        buf
    } else {
        // No Content-Length and not chunked: body ends at EOF, so connection cannot be reused.
        keep_alive = false;
        let mut buf = Vec::new();
        let mut limited = reader.take(max_body as u64);
        limited.read_to_end(&mut buf).await?;
        buf
    };

    Ok(HttpResponse {
        status,
        body,
        keep_alive,
    })
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

fn guess_mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("heic" | "heif") => "image/heic",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("mkv") => "video/x-matroska",
        Some("webm") => "video/webm",
        Some("avi") => "video/x-msvideo",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("ogg") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("txt" | "log") => "text/plain",
        Some("md") => "text/markdown",
        Some("json") => "application/json",
        Some("csv") => "text/csv",
        Some("html" | "htm") => "text/html",
        Some("zip") => "application/zip",
        Some("gz" | "tgz") => "application/gzip",
        Some("tar") => "application/x-tar",
        Some("7z") => "application/x-7z-compressed",
        Some("rar") => "application/vnd.rar",
        Some("apk") => "application/vnd.android.package-archive",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

#[derive(Debug)]
enum OutboundOutcome {
    Finished,
    Rejected,
    Cancelled,
    Failed(String),
}

async fn send_prepare_upload(
    ip: IpAddr,
    port: u16,
    use_tls: bool,
    req_body: &[u8],
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<HttpResponse, String> {
    if *cancel_rx.borrow() {
        return Err("cancelled".to_string());
    }
    let mut conn = KeepAliveConn::connect(ip, port, use_tls, OUTBOUND_CONNECT_TIMEOUT).await?;
    let header = format!(
        "POST /api/localsend/v2/prepare-upload HTTP/1.1\r\nHost: {ip}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        req_body.len()
    );
    tokio::time::timeout(OUTBOUND_CONNECT_TIMEOUT, async {
        conn.stream_mut().write_all(header.as_bytes()).await?;
        conn.stream_mut().write_all(req_body).await?;
        conn.stream_mut().flush().await
    })
    .await
    .map_err(|_| "prepare-upload write timeout".to_string())?
    .map_err(|e| format!("prepare-upload write failed: {e}"))?;

    tokio::select! {
        biased;
        _ = cancel_rx.changed() => Err("cancelled".to_string()),
        res = tokio::time::timeout(OUTBOUND_CONSENT_TIMEOUT, read_http_response(&mut conn.reader, 4 * 1024 * 1024)) => {
            res.map_err(|_| "prepare-upload consent timeout".to_string())?
                .map_err(|e| format!("prepare-upload response error: {e}"))
        }
    }
}

async fn send_cancel_request(ip: IpAddr, port: u16, use_tls: bool, session_id: &str) {
    let Ok(mut conn) = KeepAliveConn::connect(ip, port, use_tls, Duration::from_secs(2)).await
    else {
        return;
    };
    let path = format!(
        "/api/localsend/v2/cancel?sessionId={}",
        percent_encode(session_id)
    );
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {ip}:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        let _ = conn.stream_mut().write_all(req.as_bytes()).await;
        let _ = conn.stream_mut().flush().await;
        let _ = read_http_response(&mut conn.reader, 4096).await;
    })
    .await;
}

/// Streams a single file over `conn` using a decoupled 2-stage asynchronous disk-to-socket
/// pipeline (`UPLOAD_CHUNK_SIZE` = 256 KiB, `UPLOAD_PIPELINE_DEPTH` = 4), achieving
/// throughput `min(R_disk, R_net_tls)` with `O(1)` memory (`1.25 MiB` per worker).
async fn upload_file_over_conn(
    conn: &mut KeepAliveConn,
    ip: IpAddr,
    port: u16,
    session_id: &str,
    file: &PreparedLocalFile,
    token: &str,
    ack_bytes: &Arc<AtomicU64>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(u16, bool), (String, u64)> {
    let query = format!(
        "sessionId={}&fileId={}&token={}",
        percent_encode(session_id),
        percent_encode(&file.id),
        percent_encode(token),
    );
    let header = format!(
        "POST /api/localsend/v2/upload?{query} HTTP/1.1\r\nHost: {ip}:{port}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
        file.size
    );

    if let Err(e) = conn.stream_mut().write_all(header.as_bytes()).await {
        return Err((format!("upload header write failed: {e}"), 0));
    }

    let mut sent_this_file: u64 = 0;

    if file.size > 0 {
        let path = file.path.clone();
        let expected_size = file.size;
        let (tx, mut rx) = mpsc::channel::<std::io::Result<Vec<u8>>>(UPLOAD_PIPELINE_DEPTH);

        // Stage 1 (Producer): asynchronous disk reader capped at exact Content-Length
        let producer = tokio::spawn(async move {
            let mut f = match File::open(&path).await {
                Ok(f) => f,
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    return;
                }
            };
            let mut remaining = expected_size;
            while remaining > 0 {
                let to_read = (remaining as usize).min(UPLOAD_CHUNK_SIZE);
                let mut buf = vec![0u8; to_read];
                let mut filled = 0usize;
                while filled < to_read {
                    match f.read(&mut buf[filled..]).await {
                        Ok(0) => break,
                        Ok(n) => filled += n,
                        Err(e) => {
                            let _ = tx.send(Err(e)).await;
                            return;
                        }
                    }
                }
                if filled == 0 {
                    let _ = tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "file shrank during upload",
                        )))
                        .await;
                    return;
                }
                buf.truncate(filled);
                remaining -= filled as u64;
                if tx.send(Ok(buf)).await.is_err() {
                    return;
                }
            }
        });

        // Stage 2 (Consumer): TLS encryption + TCP write overlapping with Stage 1 disk I/O
        while sent_this_file < file.size {
            let next_chunk = tokio::select! {
                biased;
                _ = cancel_rx.changed() => {
                    drop(rx);
                    producer.abort();
                    return Err(("cancelled".to_string(), sent_this_file));
                }
                chunk = rx.recv() => chunk,
            };
            let Some(chunk_res) = next_chunk else {
                producer.abort();
                return Err(("disk producer ended early".to_string(), sent_this_file));
            };
            let chunk = match chunk_res {
                Ok(c) => c,
                Err(e) => {
                    producer.abort();
                    return Err((format!("disk read error: {e}"), sent_this_file));
                }
            };
            let write_res = tokio::select! {
                biased;
                _ = cancel_rx.changed() => {
                    drop(rx);
                    producer.abort();
                    return Err(("cancelled".to_string(), sent_this_file));
                }
                res = conn.stream_mut().write_all(&chunk) => res,
            };
            if let Err(e) = write_res {
                drop(rx);
                producer.abort();
                return Err((format!("socket write error: {e}"), sent_this_file));
            }
            let len = chunk.len() as u64;
            sent_this_file += len;
            ack_bytes.fetch_add(len, Ordering::Relaxed);
        }

        let _ = producer.await;
    }

    if let Err(e) = conn.stream_mut().flush().await {
        return Err((format!("socket flush error: {e}"), sent_this_file));
    }

    let resp = tokio::select! {
        biased;
        _ = cancel_rx.changed() => return Err(("cancelled".to_string(), sent_this_file)),
        res = tokio::time::timeout(Duration::from_secs(60), read_http_response(&mut conn.reader, 64 * 1024)) => {
            match res {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => return Err((format!("upload response error: {e}"), sent_this_file)),
                Err(_) => return Err(("upload response timeout".to_string(), sent_this_file)),
            }
        }
    };

    Ok((resp.status, resp.keep_alive))
}

/// Core LocalSend v2 outbound transfer engine (decoupled from Tauri AppHandle for full
/// unit & end-to-end testability).
async fn execute_outbound_transfer<F>(
    ip: IpAddr,
    port: u16,
    preferred_use_tls: bool,
    sender_info: DeviceAnnouncement,
    files: Vec<PreparedLocalFile>,
    mut cancel_rx: watch::Receiver<bool>,
    on_progress: F,
) -> OutboundOutcome
where
    F: Fn(u64, u64) + Send + Sync + 'static,
{
    if files.is_empty() {
        return OutboundOutcome::Failed("no files to send".to_string());
    }

    let mut files_map = HashMap::with_capacity(files.len());
    for f in &files {
        files_map.insert(
            f.id.clone(),
            OutboundFileMeta {
                id: f.id.clone(),
                file_name: f.file_name.clone(),
                size: f.size,
                file_type: f.mime_type.clone(),
            },
        );
    }

    let prepare_req = OutboundPrepareRequest {
        info: sender_info,
        files: files_map,
    };
    let req_bytes = match serde_json::to_vec(&prepare_req) {
        Ok(b) => b,
        Err(e) => return OutboundOutcome::Failed(format!("serialize prepare-upload: {e}")),
    };

    // Protocol negotiation: try preferred protocol first; fall back to alternate ONLY on
    // transport/TLS/HTTP-framing failure (never on semantic HTTP 4xx/5xx responses).
    let mut active_use_tls = preferred_use_tls;
    let resp = match send_prepare_upload(ip, port, active_use_tls, &req_bytes, &mut cancel_rx).await
    {
        Ok(r) => r,
        Err(ref e) if e == "cancelled" => return OutboundOutcome::Cancelled,
        Err(first_err) => {
            warn!(
                "LocalSend prepare-upload via {} to {ip}:{port} failed ({first_err}); trying fallback",
                if active_use_tls { "https" } else { "http" }
            );
            active_use_tls = !active_use_tls;
            match send_prepare_upload(ip, port, active_use_tls, &req_bytes, &mut cancel_rx).await {
                Ok(r) => r,
                Err(ref e) if e == "cancelled" => return OutboundOutcome::Cancelled,
                Err(second_err) => {
                    return OutboundOutcome::Failed(format!(
                        "prepare-upload failed on both protocols: {first_err}; {second_err}"
                    ));
                }
            }
        }
    };

    match resp.status {
        204 => return OutboundOutcome::Finished,
        401 | 403 => return OutboundOutcome::Rejected,
        200 => {}
        other => {
            return OutboundOutcome::Failed(format!("prepare-upload returned HTTP {other}"));
        }
    }

    let prep: OutboundPrepareResponse = match serde_json::from_slice(&resp.body) {
        Ok(p) => p,
        Err(e) => {
            return OutboundOutcome::Failed(format!("invalid prepare-upload JSON response: {e}"));
        }
    };

    // Only upload files accepted by the receiver (LocalSend allows partial selection)
    let mut work_items: VecDeque<(PreparedLocalFile, String)> = VecDeque::new();
    let mut accepted_total_bytes: u64 = 0;
    for f in files {
        if let Some(tok) = prep.files.get(&f.id) {
            accepted_total_bytes = accepted_total_bytes.saturating_add(f.size);
            work_items.push_back((f, tok.clone()));
        }
    }

    if work_items.is_empty() {
        return OutboundOutcome::Finished;
    }

    let session_id = Arc::new(prep.session_id);
    let queue = Arc::new(Mutex::new(work_items));
    let ack_bytes = Arc::new(AtomicU64::new(0));
    let on_progress = Arc::new(on_progress);
    let worker_count = {
        let len = queue.lock().await.len();
        len.min(MAX_CONCURRENT_UPLOADS).max(1)
    };

    // Emit initial 0% progress for accepted files
    on_progress(0, accepted_total_bytes);

    // Bounded 10 Hz progress ticker task
    let progress_done = Arc::new(AtomicBool::new(false));
    let progress_task = {
        let ack = ack_bytes.clone();
        let cb = on_progress.clone();
        let done = progress_done.clone();
        tokio::spawn(async move {
            let mut last_reported = 0u64;
            while !done.load(Ordering::Relaxed) {
                tokio::time::sleep(PROGRESS_EMIT_INTERVAL).await;
                let cur = ack.load(Ordering::Relaxed);
                if cur != last_reported {
                    last_reported = cur;
                    cb(cur, accepted_total_bytes);
                }
            }
        })
    };

    let (fail_tx, mut fail_rx) = watch::channel::<Option<OutboundOutcome>>(None);

    let mut handles = Vec::with_capacity(worker_count);
    for _ in 0..worker_count {
        let q = queue.clone();
        let sid = session_id.clone();
        let ack = ack_bytes.clone();
        let mut c_rx = cancel_rx.clone();
        let f_tx = fail_tx.clone();
        let f_rx = fail_rx.clone();

        handles.push(tokio::spawn(async move {
            let mut conn_opt: Option<KeepAliveConn> = None;

            loop {
                if *c_rx.borrow() || f_rx.borrow().is_some() {
                    break;
                }
                let next = { q.lock().await.pop_front() };
                let Some((file, token)) = next else {
                    break;
                };

                let mut attempt = 0u8;
                loop {
                    let reused = conn_opt.is_some();
                    if conn_opt.is_none() {
                        match KeepAliveConn::connect(
                            ip,
                            port,
                            active_use_tls,
                            OUTBOUND_CONNECT_TIMEOUT,
                        )
                        .await
                        {
                            Ok(c) => conn_opt = Some(c),
                            Err(e) => {
                                let _ = f_tx.send(Some(OutboundOutcome::Failed(e)));
                                return;
                            }
                        }
                    }

                    let conn = conn_opt.as_mut().unwrap();
                    match upload_file_over_conn(
                        conn,
                        ip,
                        port,
                        &sid,
                        &file,
                        &token,
                        &ack,
                        &mut c_rx,
                    )
                    .await
                    {
                        Ok((status, keep_alive)) => {
                            if !keep_alive {
                                conn_opt = None;
                            }
                            if status == 200 || status == 204 {
                                break;
                            } else {
                                let _ = f_tx.send(Some(OutboundOutcome::Failed(format!(
                                    "upload of '{}' returned HTTP {status}",
                                    file.file_name
                                ))));
                                return;
                            }
                        }
                        Err((err, sent_delta)) => {
                            conn_opt = None;
                            if err == "cancelled" || *c_rx.borrow() {
                                let _ = f_tx.send(Some(OutboundOutcome::Cancelled));
                                return;
                            }
                            // Transparently retry once if a reused keep-alive connection was closed by peer
                            if reused && attempt == 0 {
                                attempt += 1;
                                ack.fetch_sub(sent_delta, Ordering::Relaxed);
                                continue;
                            }
                            let _ = f_tx.send(Some(OutboundOutcome::Failed(err)));
                            return;
                        }
                    }
                }
            }
        }));
    }

    for h in handles {
        let _ = h.await;
    }

    progress_done.store(true, Ordering::Relaxed);
    let _ = progress_task.await;

    let outcome = if *cancel_rx.borrow() {
        OutboundOutcome::Cancelled
    } else if let Some(err_outcome) = fail_rx.borrow_and_update().clone() {
        err_outcome
    } else {
        on_progress(accepted_total_bytes, accepted_total_bytes);
        OutboundOutcome::Finished
    };

    if matches!(
        outcome,
        OutboundOutcome::Cancelled | OutboundOutcome::Failed(_)
    ) {
        send_cancel_request(ip, port, active_use_tls, &session_id).await;
    }

    outcome
}

impl Clone for OutboundOutcome {
    fn clone(&self) -> Self {
        match self {
            OutboundOutcome::Finished => OutboundOutcome::Finished,
            OutboundOutcome::Rejected => OutboundOutcome::Rejected,
            OutboundOutcome::Cancelled => OutboundOutcome::Cancelled,
            OutboundOutcome::Failed(s) => OutboundOutcome::Failed(s.clone()),
        }
    }
}

/// Entry point called by `cmds::send_payload` when `SendInfo.id` starts with `localsend://`.
pub async fn send_payload(si: SendInfo) -> Result<(), String> {
    let hub = HUB
        .get()
        .cloned()
        .ok_or_else(|| "LocalSend hub not initialized".to_string())?;

    let fingerprint = si.id.strip_prefix("localsend://").unwrap_or(&si.id);
    let cached_peer = { hub.peers.lock().await.get(fingerprint).cloned() };

    let (ip, port, preferred_use_tls, device_type, peer_name) = if let Some(peer) = cached_peer {
        (
            peer.ip,
            peer.port,
            !peer.protocol.eq_ignore_ascii_case("http"),
            peer.device_type,
            peer.alias,
        )
    } else {
        let sock: SocketAddr = si
            .addr
            .parse()
            .map_err(|e| format!("invalid LocalSend target address '{}': {e}", si.addr))?;
        (sock.ip(), sock.port(), true, DeviceType::Unknown, si.name.clone())
    };

    let OutboundPayload::Files(raw_paths) = si.ob;
    if raw_paths.is_empty() {
        return Err("no files selected".to_string());
    }

    let mut prepared = Vec::with_capacity(raw_paths.len());
    let mut total_bytes = 0u64;
    let mut file_names = Vec::with_capacity(raw_paths.len());

    for (idx, p_str) in raw_paths.iter().enumerate() {
        let path = PathBuf::from(p_str);
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| format!("cannot read '{}': {e}", p_str))?;
        if !meta.is_file() {
            return Err(format!("'{}' is not a regular file", p_str));
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_string();
        let size = meta.len();
        total_bytes = total_bytes.saturating_add(size);
        file_names.push(file_name.clone());
        let mime_type = guess_mime_type(&path).to_string();
        prepared.push(PreparedLocalFile {
            id: format!("f{idx}"),
            path,
            file_name,
            size,
            mime_type,
        });
    }

    let channel_id = si.id.clone();
    let (cancel_tx, cancel_rx) = watch::channel(false);
    hub.outbound_cancels
        .lock()
        .await
        .insert(channel_id.clone(), cancel_tx);

    let remote_info = RemoteDeviceInfo {
        name: peer_name,
        device_type,
    };

    // Emit SentIntroduction so the UI displays "Waiting for recipient to accept..."
    hub.emit_channel(ChannelMessage {
        id: channel_id.clone(),
        direction: ChannelDirection::LibToFront,
        action: None,
        rtype: Some(TransferType::Outbound),
        state: Some(State::SentIntroduction),
        meta: Some(TransferMetadata {
            id: channel_id.clone(),
            source: Some(remote_info.clone()),
            pin_code: None,
            destination: None,
            files: Some(file_names.clone()),
            text_type: None,
            text_description: None,
            text_payload: None,
            total_bytes,
            ack_bytes: 0,
        }),
    });

    info!(
        "LocalSend outbound transfer starting: id={} target={}:{} tls={} files={} total_bytes={}",
        channel_id,
        ip,
        port,
        preferred_use_tls,
        prepared.len(),
        total_bytes
    );

    tauri::async_runtime::spawn(async move {
        let sender_ann = hub.announcement(false);
        let hub_prog = hub.clone();
        let cid_prog = channel_id.clone();
        let remote_prog = remote_info.clone();
        let files_prog = file_names.clone();

        let outcome = execute_outbound_transfer(
            ip,
            port,
            preferred_use_tls,
            sender_ann,
            prepared,
            cancel_rx,
            move |ack, total| {
                hub_prog.emit_channel(ChannelMessage {
                    id: cid_prog.clone(),
                    direction: ChannelDirection::LibToFront,
                    action: None,
                    rtype: Some(TransferType::Outbound),
                    state: Some(State::SendingFiles),
                    meta: Some(TransferMetadata {
                        id: cid_prog.clone(),
                        source: Some(remote_prog.clone()),
                        pin_code: None,
                        destination: None,
                        files: Some(files_prog.clone()),
                        text_type: None,
                        text_description: None,
                        text_payload: None,
                        total_bytes: total,
                        ack_bytes: ack,
                    }),
                });
            },
        )
        .await;

        hub.outbound_cancels.lock().await.remove(&channel_id);

        let final_state = match outcome {
            OutboundOutcome::Finished => {
                info!("LocalSend outbound transfer finished: id={}", channel_id);
                State::Finished
            }
            OutboundOutcome::Rejected => {
                info!("LocalSend outbound transfer rejected: id={}", channel_id);
                State::Rejected
            }
            OutboundOutcome::Cancelled => {
                info!("LocalSend outbound transfer cancelled: id={}", channel_id);
                State::Cancelled
            }
            OutboundOutcome::Failed(err) => {
                error!("LocalSend outbound transfer failed (id={}): {}", channel_id, err);
                State::Disconnected
            }
        };

        hub.emit_channel(ChannelMessage {
            id: channel_id.clone(),
            direction: ChannelDirection::LibToFront,
            action: None,
            rtype: Some(TransferType::Outbound),
            state: Some(final_state),
            meta: Some(TransferMetadata {
                id: channel_id,
                source: Some(remote_info),
                pin_code: None,
                destination: None,
                files: Some(file_names),
                text_type: None,
                text_description: None,
                text_payload: None,
                total_bytes,
                ack_bytes: total_bytes,
            }),
        });
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_announcement() -> DeviceAnnouncement {
        DeviceAnnouncement {
            alias: "TestSender".to_string(),
            version: PROTOCOL_VERSION.to_string(),
            device_model: Some("Linux".to_string()),
            device_type: Some("desktop".to_string()),
            fingerprint: "test-fp".to_string(),
            port: LOCALSEND_PORT,
            protocol: "http".to_string(),
            download: false,
            announce: false,
        }
    }

    #[test]
    fn test_candidate_subnet_ips_excludes_self_and_deduplicates_prefix() {
        let ifaces = vec![
            (Ipv4Addr::new(192, 168, 1, 10), Ipv4Addr::new(255, 255, 255, 0)),
            (Ipv4Addr::new(192, 168, 1, 20), Ipv4Addr::new(255, 255, 255, 0)),
            (Ipv4Addr::new(10, 0, 5, 42), Ipv4Addr::new(255, 255, 255, 0)),
        ];
        let cands = candidate_subnet_ips(&ifaces);
        // 192.168.1.0/24 has 254 - 2 = 252 candidates; 10.0.5.0/24 has 254 - 1 = 253 candidates
        assert_eq!(cands.len(), 252 + 253);
        assert!(!cands.contains(&Ipv4Addr::new(192, 168, 1, 10)));
        assert!(!cands.contains(&Ipv4Addr::new(192, 168, 1, 20)));
        assert!(!cands.contains(&Ipv4Addr::new(10, 0, 5, 42)));
        assert!(cands.contains(&Ipv4Addr::new(192, 168, 1, 1)));
        assert!(cands.contains(&Ipv4Addr::new(10, 0, 5, 254)));
    }

    #[test]
    fn test_parse_http_json_body() {
        let raw = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Content-Length: 112\r\n\r\n",
            r#"{"alias":"Pixel 9","version":"2.1","deviceModel":"Pixel","deviceType":"mobile","fingerprint":"abc123","download":false}"#
        );
        let parsed: DeviceInfoResponse =
            parse_http_json_body(raw.as_bytes()).expect("should parse JSON body");
        assert_eq!(parsed.alias, "Pixel 9");
        assert_eq!(parsed.fingerprint, "abc123");
        assert_eq!(parsed.device_type.as_deref(), Some("mobile"));
    }

    #[test]
    fn test_discovered_peer_to_endpoint_info() {
        let peer = DiscoveredPeer {
            fingerprint: "fp-42".to_string(),
            alias: "MacBook Pro".to_string(),
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 55)),
            port: 53317,
            protocol: "https".to_string(),
            device_type: DeviceType::Laptop,
            last_seen: Instant::now(),
        };
        let ep = peer.to_endpoint_info(true);
        assert_eq!(ep.id, "localsend://fp-42");
        assert_eq!(ep.fullname, "localsend://192.168.1.55:53317");
        assert_eq!(ep.name.as_deref(), Some("MacBook Pro"));
        assert_eq!(ep.ip.as_deref(), Some("192.168.1.55"));
        assert_eq!(ep.port.as_deref(), Some("53317"));
        assert_eq!(ep.present, Some(true));
    }

    #[test]
    fn test_percent_encode_and_mime_guess() {
        assert_eq!(percent_encode("a b+c&d=e/f"), "a%20b%2Bc%26d%3De%2Ff");
        assert_eq!(guess_mime_type(Path::new("doc.PDF")), "application/pdf");
        assert_eq!(guess_mime_type(Path::new("photo.png")), "image/png");
        assert_eq!(guess_mime_type(Path::new("clip.mp4")), "video/mp4");
        assert_eq!(
            guess_mime_type(Path::new("unknown.xyz")),
            "application/octet-stream"
        );
    }

    #[tokio::test]
    async fn test_multicast_socket_supports_reuseaddr_reuseport() {
        let s1 = build_multicast_recv_socket_on_port(0).expect("first multicast bind should succeed");
        let port = s1.local_addr().unwrap().port();
        let s2 = build_multicast_recv_socket_on_port(port)
            .expect("second concurrent multicast bind should also succeed with SO_REUSEPORT");
        assert_eq!(s2.local_addr().unwrap().port(), port);
    }

    /// Spawns a mock LocalSend v2 HTTP receiver supporting keep-alive across multiple uploads,
    /// returning `(port, received_files_map, tcp_connection_counter)`.
    async fn spawn_mock_localsend_receiver(
        prepare_status: &'static str,
    ) -> (u16, Arc<Mutex<HashMap<String, Vec<u8>>>>, Arc<AtomicU64>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let received: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
        let conn_count = Arc::new(AtomicU64::new(0));

        let recv_clone = received.clone();
        let cc_clone = conn_count.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                cc_clone.fetch_add(1, Ordering::Relaxed);
                let received_inner = recv_clone.clone();
                tokio::spawn(async move {
                    let mut reader = BufReader::new(stream);
                    loop {
                        let mut req_line = String::new();
                        let Ok(n) = reader.read_line(&mut req_line).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        let parts: Vec<&str> = req_line.trim().split_whitespace().collect();
                        if parts.len() < 2 {
                            break;
                        }
                        let full = parts[1].to_string();
                        let (path, query) = full
                            .split_once('?')
                            .map(|(p, q)| (p.to_string(), q.to_string()))
                            .unwrap_or((full, String::new()));

                        let mut cl = 0usize;
                        let mut close_after = false;
                        loop {
                            let mut h = String::new();
                            if reader.read_line(&mut h).await.unwrap_or(0) == 0 {
                                break;
                            }
                            let t = h.trim();
                            if t.is_empty() {
                                break;
                            }
                            if let Some((k, v)) = t.split_once(':') {
                                let kl = k.trim().to_ascii_lowercase();
                                let vl = v.trim();
                                if kl == "content-length" {
                                    cl = vl.parse().unwrap_or(0);
                                } else if kl == "connection"
                                    && vl.to_ascii_lowercase().contains("close")
                                {
                                    close_after = true;
                                }
                            }
                        }

                        let mut body = vec![0u8; cl];
                        if cl > 0 && reader.read_exact(&mut body).await.is_err() {
                            break;
                        }

                        let (resp_status, resp_body) = match path.as_str() {
                            "/api/localsend/v2/prepare-upload" => {
                                if prepare_status != "200 OK" {
                                    (prepare_status, Vec::new())
                                } else {
                                    let req: PrepareUploadRequest =
                                        serde_json::from_slice(&body).unwrap();
                                    let mut tokens = HashMap::new();
                                    for (fid, _) in req.files {
                                        tokens.insert(fid.clone(), format!("tok_{fid}"));
                                    }
                                    let resp = PrepareUploadResponse {
                                        session_id: "sess_1".to_string(),
                                        files: tokens,
                                    };
                                    ("200 OK", serde_json::to_vec(&resp).unwrap())
                                }
                            }
                            "/api/localsend/v2/upload" => {
                                let params = parse_query(&query);
                                let fid = params.get("fileId").cloned().unwrap_or_default();
                                received_inner.lock().await.insert(fid, body);
                                ("200 OK", Vec::new())
                            }
                            _ => ("404 Not Found", Vec::new()),
                        };

                        let conn_hdr = if close_after { "close" } else { "keep-alive" };
                        let resp_hdr = format!(
                            "HTTP/1.1 {resp_status}\r\nContent-Length: {}\r\nConnection: {conn_hdr}\r\n\r\n",
                            resp_body.len()
                        );
                        if reader
                            .get_mut()
                            .write_all(resp_hdr.as_bytes())
                            .await
                            .is_err()
                        {
                            break;
                        }
                        if !resp_body.is_empty()
                            && reader.get_mut().write_all(&resp_body).await.is_err()
                        {
                            break;
                        }
                        let _ = reader.get_mut().flush().await;
                        if close_after {
                            break;
                        }
                    }
                });
            }
        });

        (port, received, conn_count)
    }

    #[tokio::test]
    async fn test_outbound_multifile_pipelined_keepalive_and_tls_fallback() {
        let (port, received, conn_count) = spawn_mock_localsend_receiver("200 OK").await;

        // Create 6 temp files of varying sizes (including 0-byte and multi-chunk > 256 KiB)
        let dir = std::env::temp_dir().join(format!("rqs_ls_test_{}", next_id("")));
        std::fs::create_dir_all(&dir).unwrap();
        let sizes = [0usize, 13, 64 * 1024, 300 * 1024, 600 * 1024, 512 * 1024];
        let mut expected_data = HashMap::new();
        let mut prepared = Vec::new();
        for (i, &sz) in sizes.iter().enumerate() {
            let p = dir.join(format!("file_{i}.bin"));
            let data: Vec<u8> = (0..sz).map(|b| ((b * 31 + i * 7) & 0xFF) as u8).collect();
            std::fs::write(&p, &data).unwrap();
            let fid = format!("f{i}");
            expected_data.insert(fid.clone(), data);
            prepared.push(PreparedLocalFile {
                id: fid,
                path: p,
                file_name: format!("file_{i}.bin"),
                size: sz as u64,
                mime_type: "application/octet-stream".to_string(),
            });
        }

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let last_ack = Arc::new(AtomicU64::new(0));
        let last_ack_cb = last_ack.clone();

        // Start with preferred_use_tls=true against plain HTTP mock server to verify automatic fallback!
        let outcome = execute_outbound_transfer(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
            true,
            test_announcement(),
            prepared,
            cancel_rx,
            move |ack, _total| {
                last_ack_cb.store(ack, Ordering::Relaxed);
            },
        )
        .await;

        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            matches!(outcome, OutboundOutcome::Finished),
            "expected Finished, got {:?}",
            outcome
        );
        let expected_total: u64 = sizes.iter().map(|&s| s as u64).sum();
        assert_eq!(last_ack.load(Ordering::Relaxed), expected_total);

        let rec = received.lock().await;
        assert_eq!(rec.len(), sizes.len());
        for (fid, exp) in &expected_data {
            assert_eq!(rec.get(fid).map(|v| v.as_slice()), Some(exp.as_slice()));
        }

        // Verify keep-alive connection reuse:
        // 1 failed TLS attempt + 1 HTTP prepare-upload + <= MAX_CONCURRENT_UPLOADS (3) upload conns
        // = at most 5 TCP connections for 6 files (instead of 1 + 1 + 6 = 8).
        let total_conns = conn_count.load(Ordering::Relaxed);
        assert!(
            total_conns <= 2 + MAX_CONCURRENT_UPLOADS as u64,
            "expected keep-alive reuse (<= 5 conns), got {total_conns}"
        );
    }

    #[tokio::test]
    async fn test_outbound_403_rejected_does_not_fallback() {
        let (port, _received, conn_count) = spawn_mock_localsend_receiver("403 Forbidden").await;

        let dir = std::env::temp_dir().join(format!("rqs_ls_rej_{}", next_id("")));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        std::fs::write(&p, b"hello").unwrap();

        let prepared = vec![PreparedLocalFile {
            id: "f0".to_string(),
            path: p,
            file_name: "a.txt".to_string(),
            size: 5,
            mime_type: "text/plain".to_string(),
        }];

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let outcome = execute_outbound_transfer(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
            false,
            test_announcement(),
            prepared,
            cancel_rx,
            |_, _| {},
        )
        .await;

        let _ = std::fs::remove_dir_all(&dir);

        assert!(matches!(outcome, OutboundOutcome::Rejected));
        // Must NOT retry on semantic HTTP 403!
        assert_eq!(conn_count.load(Ordering::Relaxed), 1);
    }
}
