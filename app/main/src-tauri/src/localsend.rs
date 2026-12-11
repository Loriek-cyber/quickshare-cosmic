use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rqs_lib::channel::{ChannelAction, ChannelDirection, ChannelMessage, TransferType};
use rqs_lib::{DeviceType, RemoteDeviceInfo, State, TextPayloadType, TransferMetadata, Visibility};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{oneshot, Mutex};

use crate::store::{get_download_path, get_visibility};
use crate::AppState;

const LOCALSEND_PORT: u16 = 53317;
const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
const PROTOCOL_VERSION: &str = "2.1";

static COUNTER: AtomicU64 = AtomicU64::new(1);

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
    protocol: String,
    #[serde(default)]
    download: bool,
    #[serde(default)]
    announce: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceInfoResponse {
    alias: String,
    version: String,
    device_model: String,
    device_type: String,
    fingerprint: String,
    download: bool,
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
    alias: String,
    fingerprint: String,
    pending_consent: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    sessions: Mutex<HashMap<String, ActiveSession>>,
}

impl LocalSendHub {
    fn device_info_response(&self) -> DeviceInfoResponse {
        DeviceInfoResponse {
            alias: self.alias.clone(),
            version: PROTOCOL_VERSION.to_string(),
            device_model: "Linux".to_string(),
            device_type: "desktop".to_string(),
            fingerprint: self.fingerprint.clone(),
            download: false,
        }
    }

    fn announcement(&self, announce: bool) -> DeviceAnnouncement {
        DeviceAnnouncement {
            alias: self.alias.clone(),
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
    let alias = sys_metrics::host::get_hostname().unwrap_or_else(|_| "Linux".to_string());
    let fingerprint = next_id("rqs-ls-");

    let hub = Arc::new(LocalSendHub {
        app: app.clone(),
        alias,
        fingerprint,
        pending_consent: Mutex::new(HashMap::new()),
        sessions: Mutex::new(HashMap::new()),
    });

    // 1. Action listener: bridges Accept/Reject/Cancel from RQuickShare UI into LocalSend sessions
    let hub_actions = hub.clone();
    tauri::async_runtime::spawn(async move {
        let state: tauri::State<'_, AppState> = hub_actions.app.state();
        let mut rx = state.message_sender.subscribe();
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    if msg.direction != ChannelDirection::FrontToLib || !msg.id.starts_with("ls_") {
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

    // 2. UDP Multicast Discovery (224.0.0.167:53317)
    let hub_udp = hub.clone();
    tauri::async_runtime::spawn(async move {
        run_udp_discovery(hub_udp).await;
    });

    // 3. HTTP Receive Server (0.0.0.0:53317)
    let hub_http = hub.clone();
    tauri::async_runtime::spawn(async move {
        run_http_server(hub_http).await;
    });
}

async fn run_udp_discovery(hub: Arc<LocalSendHub>) {
    let socket = match UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], LOCALSEND_PORT))).await {
        Ok(s) => Arc::new(s),
        Err(e) => {
            warn!("LocalSend UDP bind on port {LOCALSEND_PORT} failed: {e}");
            return;
        }
    };

    if let Err(e) = socket.join_multicast_v4(MULTICAST_ADDR, Ipv4Addr::UNSPECIFIED) {
        warn!("LocalSend join_multicast_v4 failed: {e}");
    }
    let _ = socket.set_multicast_loop_v4(true);

    info!("LocalSend UDP multicast discovery active on {MULTICAST_ADDR}:{LOCALSEND_PORT}");

    let multicast_target = SocketAddr::from((MULTICAST_ADDR, LOCALSEND_PORT));

    // Periodic multicast announcement every 10s when visible
    let sock_announce = socket.clone();
    let hub_announce = hub.clone();
    tokio::spawn(async move {
        loop {
            if get_visibility(&hub_announce.app) != Visibility::Invisible {
                if let Ok(payload) = serde_json::to_vec(&hub_announce.announcement(true)) {
                    let _ = sock_announce.send_to(&payload, multicast_target).await;
                }
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });

    // Listen for peer announcements and reply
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
        if get_visibility(&hub.app) == Visibility::Invisible {
            continue;
        }
        if peer.announce {
            // Reply via multicast (announce: false)
            if let Ok(reply) = serde_json::to_vec(&hub.announcement(false)) {
                let _ = socket.send_to(&reply, multicast_target).await;
            }
            // Also reply directly via HTTP POST /api/localsend/v2/register if peer uses HTTP
            if peer.protocol == "http" {
                let target_ip = peer_addr.ip();
                let target_port = peer.port;
                let reg_body = serde_json::to_string(&hub.announcement(false)).unwrap_or_default();
                tokio::spawn(async move {
                    let addr = SocketAddr::new(target_ip, target_port);
                    if let Ok(Ok(mut stream)) =
                        tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(addr)).await
                    {
                        let req = format!(
                            "POST /api/localsend/v2/register HTTP/1.1\r\nHost: {target_ip}:{target_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            reg_body.len(),
                            reg_body
                        );
                        let _ = stream.write_all(req.as_bytes()).await;
                    }
                });
            }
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
            Ok((stream, _peer)) => {
                let hub_clone = hub.clone();
                tokio::spawn(async move {
                    let _ = handle_http_connection(stream, hub_clone).await;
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

async fn handle_http_connection(stream: TcpStream, hub: Arc<LocalSendHub>) -> std::io::Result<()> {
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
            let _ = read_body_bytes(&mut reader, content_length, is_chunked, 64 * 1024).await;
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
                    is_personal: None,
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
                        is_personal: None,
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
                    is_personal: None,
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
                            is_personal: None,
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
