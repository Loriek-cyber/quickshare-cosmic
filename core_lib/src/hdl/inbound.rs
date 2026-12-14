use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::anyhow;
use bytes::Bytes;
use p256::ecdh::diffie_hellman;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use prost::Message;
use rand::Rng;
use sha2::{Digest, Sha256, Sha512};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast::{Receiver, Sender};

use super::{InnerState, State};
use crate::channel::{ChannelAction, ChannelDirection, ChannelMessage, TransferType};
use crate::google::certs::{PairedKeyVerificationOutcome, GLOBAL_CERT_MANAGER};
use crate::hdl::{TextPayloadInfo, TextPayloadType};
use crate::hdl::info::{InternalFileInfo, TransferMetadata};
use crate::location_nearby_connections::payload_transfer_frame::{
    PacketType, PayloadChunk, PayloadHeader, payload_header,
};
use crate::location_nearby_connections::{KeepAliveFrame, OfflineFrame, PayloadTransferFrame};
use crate::securegcm::ukey2_alert::AlertType;
use crate::securegcm::{
    DeviceToDeviceMessage, Ukey2Alert, Ukey2ClientFinished, Ukey2ClientInit,
    Ukey2HandshakeCipher, Ukey2Message, Ukey2ServerInit, ukey2_message,
};
use crate::securemessage::{
    EcP256PublicKey, GenericPublicKey, HeaderAndBody, PublicKeyType, SecureMessage,
};
use crate::sharing_nearby::{paired_key_result_frame, text_metadata};
use crate::utils::{
    DeviceType, RemoteDeviceInfo, encode_point, gen_ecdsa_keypair, gen_random, get_download_dir,
    hkdf_extract_expand, p256_public_key, stream_read_exact, to_four_digit_string,
};
use crate::{location_nearby_connections, sharing_nearby};

const SANE_FRAME_LENGTH: i32 = 5 * 1024 * 1024;
const SANITY_DURATION: Duration = Duration::from_micros(10);

#[cfg(test)]
mod dest_name_tests {
    use super::dest_file_name;

    #[test]
    fn fixes_generic_extension_from_mime() {
        // The observed case: a PDF sent as a .tmp cache file.
        assert_eq!(
            dest_file_name("cache123.tmp", "application/pdf"),
            "cache123.pdf"
        );
        // No extension + a known MIME type → gains the right one.
        assert!(dest_file_name("noext", "application/pdf").ends_with(".pdf"));
        // A good, specific extension is left alone.
        assert_eq!(dest_file_name("photo.jpg", "image/jpeg"), "photo.jpg");
        assert_eq!(dest_file_name("real.pdf", "application/pdf"), "real.pdf");
        // Unknown/default MIME type → keep the sender's name untouched.
        assert_eq!(
            dest_file_name("data.tmp", "application/octet-stream"),
            "data.tmp"
        );
    }
}

/// Pick the on-disk name for a received file: keep the sender's name, but if its
/// extension is missing or generic (e.g. a `.tmp` cache file), fix it from the
/// declared MIME type so e.g. a PDF sent as `cache123.tmp` lands as `cache123.pdf`.
fn dest_file_name(name: &str, mime_type: &str) -> String {
    let path = std::path::Path::new(name);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let generic = matches!(
        ext.as_deref(),
        None | Some("tmp") | Some("bin") | Some("dat")
    );
    if !generic || mime_type.is_empty() || mime_type == "application/octet-stream" {
        return name.to_string();
    }
    match mime_guess::get_mime_extensions_str(mime_type).and_then(|exts| exts.first()) {
        Some(good) => path.with_extension(good).to_string_lossy().into_owned(),
        None => name.to_string(),
    }
}

/// If `buf` begins with a complete `[len][OfflineFrame]` that is a bandwidth-upgrade
/// CLIENT_INTRODUCTION, returns the peer's endpoint_id. Used by the TCP server to
/// route an upgraded connection to its in-flight BLE session instead of treating it
/// as a fresh transfer. Returns None if not (yet) a client introduction.
pub fn peek_client_introduction(buf: &[u8]) -> Option<String> {
    use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;
    if buf.len() < 4 {
        return None;
    }
    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if len == 0 || buf.len() < 4 + len {
        return None;
    }
    let frame = OfflineFrame::decode(&buf[4..4 + len]).ok()?;
    let v1 = frame.v1?;
    if v1.r#type() != location_nearby_connections::v1_frame::FrameType::BandwidthUpgradeNegotiation
    {
        return None;
    }
    let bwu = v1.bandwidth_upgrade_negotiation?;
    if bwu.event_type() != EventType::ClientIntroduction {
        return None;
    }
    Some(bwu.client_introduction?.endpoint_id().to_string())
}

/// Read one length-prefixed `[4-byte len][frame]` message from a stream (plaintext).
#[cfg(all(feature = "experimental", target_os = "linux"))]
pub(crate) async fn read_frame_from<R: AsyncRead + Unpin>(
    stream: &mut R,
) -> Result<Vec<u8>, anyhow::Error> {
    let mut len_buf = [0u8; 4];
    stream_read_exact(stream, &mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > SANE_FRAME_LENGTH as usize {
        return Err(anyhow!("bad frame length {len}"));
    }
    let mut data = vec![0u8; len];
    stream_read_exact(stream, &mut data).await?;
    Ok(data)
}

/// Write a length-prefixed `[4-byte len][frame]` message to a stream (plaintext).
#[cfg(all(feature = "experimental", target_os = "linux"))]
async fn send_frame_on<W: AsyncWrite + Unpin>(
    stream: &mut W,
    data: &[u8],
) -> Result<(), anyhow::Error> {
    let mut buf = Vec::with_capacity(4 + data.len());
    buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
    buf.extend_from_slice(data);
    stream.write_all(&buf).await?;
    stream.flush().await?;
    Ok(())
}

/// Payloads at or below this finish over Bluetooth without a hotspot upgrade
/// (the receive-side twin of the send path's pure-Bluetooth size guard).
const SMALL_RECEIVE_BYTES: u64 = 1024 * 1024;

/// How long the sender gets to answer a role-switch request with its hotspot.
const ROLE_SWITCH_OFFER_TIMEOUT: Duration = Duration::from_secs(15);

/// Maximum idle time between incoming frames while actively receiving files.
/// Nearby Connections sends KeepAlives every ~5s and times out at 30s, so 45s
/// of complete silence means the link is dead / half-open — abort promptly so
/// any HotspotGuard/JoinGuard is dropped and Wi-Fi is restored.
const INBOUND_RECEIVE_STALL_TIMEOUT: Duration = Duration::from_secs(45);

/// Read one `[u32 BE len][frame]` off `socket`, accumulating in `rx_buf`.
///
/// Cancel-safe: a partly received frame stays in `rx_buf`, so dropping this
/// future (a `select!` branch losing, a timeout firing) and calling it again
/// later resumes the same frame. The bandwidth-upgrade waits rely on that --
/// they time out and then carry on over the same channel.
async fn read_frame_resumable<S: AsyncRead + Unpin>(
    socket: &mut S,
    rx_buf: &mut Vec<u8>,
) -> Result<Vec<u8>, anyhow::Error> {
    crate::utils::read_frame_resumable(socket, rx_buf, SANE_FRAME_LENGTH as usize).await
}

enum DiskWriteCmd {
    Write {
        file: Arc<File>,
        offset: u64,
        buf: Vec<u8>,
        range: std::ops::Range<usize>,
    },
    Barrier(tokio::sync::oneshot::Sender<Result<(), anyhow::Error>>),
}

/// Pipelined background disk writer for inbound file transfers.
/// Keeps blocking `pwrite64` syscalls off the Tokio network/crypto worker
/// thread and recycles `Vec<u8>` frame buffers back to the RX loop (0 allocs).
struct AsyncDiskWriter {
    cmd_tx: Option<tokio::sync::mpsc::Sender<DiskWriteCmd>>,
    free_rx: tokio::sync::mpsc::Receiver<Vec<u8>>,
    file_handles: std::collections::HashMap<i64, Arc<File>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for AsyncDiskWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsyncDiskWriter").finish_non_exhaustive()
    }
}

impl AsyncDiskWriter {
    const POOL_SIZE: usize = 16;

    fn spawn() -> Self {
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel::<DiskWriteCmd>(Self::POOL_SIZE);
        let (free_tx, free_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(Self::POOL_SIZE);
        for _ in 0..Self::POOL_SIZE {
            let _ = free_tx.try_send(Vec::with_capacity(64 * 1024 + 512));
        }

        let handle = std::thread::Builder::new()
            .name("rqs-disk-writer".into())
            .spawn(move || {
                let mut sticky_err: Option<String> = None;
                while let Some(cmd) = cmd_rx.blocking_recv() {
                    match cmd {
                        DiskWriteCmd::Write {
                            file,
                            offset,
                            buf,
                            range,
                        } => {
                            if sticky_err.is_none() {
                                if let Err(e) = file.write_all_at(&buf[range], offset) {
                                    sticky_err = Some(e.to_string());
                                }
                            }
                            let _ = free_tx.try_send(buf);
                        }
                        DiskWriteCmd::Barrier(reply) => {
                            let res = match sticky_err.take() {
                                Some(msg) => Err(anyhow!("disk write failed: {msg}")),
                                None => Ok(()),
                            };
                            let _ = reply.send(res);
                        }
                    }
                }
            })
            .expect("spawn rqs-disk-writer thread");

        Self {
            cmd_tx: Some(cmd_tx),
            free_rx,
            file_handles: std::collections::HashMap::new(),
            handle: Some(handle),
        }
    }

    fn take_recycled_buf(&mut self) -> Vec<u8> {
        match self.free_rx.try_recv() {
            Ok(mut b) => {
                b.clear();
                b
            }
            Err(_) => Vec::with_capacity(64 * 1024 + 512),
        }
    }

    async fn enqueue_write(
        &mut self,
        file: Arc<File>,
        offset: u64,
        buf: Vec<u8>,
        range: std::ops::Range<usize>,
    ) -> Result<(), anyhow::Error> {
        let tx = self
            .cmd_tx
            .as_ref()
            .ok_or_else(|| anyhow!("disk writer shut down"))?;
        tx.send(DiskWriteCmd::Write {
            file,
            offset,
            buf,
            range,
        })
        .await
        .map_err(|_| anyhow!("disk writer thread exited"))
    }

    async fn flush_barrier(&mut self) -> Result<(), anyhow::Error> {
        let Some(tx) = self.cmd_tx.as_ref() else {
            return Ok(());
        };
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        tx.send(DiskWriteCmd::Barrier(reply_tx))
            .await
            .map_err(|_| anyhow!("disk writer thread exited"))?;
        reply_rx
            .await
            .map_err(|_| anyhow!("disk writer dropped barrier"))?
    }

    fn shutdown(&mut self) {
        self.cmd_tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.file_handles.clear();
    }
}

impl Drop for AsyncDiskWriter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Debug)]
pub struct InboundRequest<S = TcpStream> {
    socket: S,
    /// The frame currently being read off `socket` (see `read_frame`).
    rx_buf: Vec<u8>,
    /// High-throughput 512 KiB buffered frame reader used during steady-state
    /// `ReceivingFiles` when no socket swap/BWU is pending.
    rx_buffered: crate::utils::BufferedFrameReader,
    /// Reusable frame buffer for zero-copy in-place decryption.
    rx_frame_buf: Vec<u8>,
    /// Reusable scratch buffers for zero-alloc encrypted control frame sends.
    d2d_scratch: Vec<u8>,
    tx_wire: Vec<u8>,
    /// Pipelined background disk writer (created on demand in ReceivingFiles).
    disk_writer: Option<AsyncDiskWriter>,
    pub state: InnerState,
    sender: Sender<ChannelMessage>,
    receiver: Receiver<ChannelMessage>,
    /// Set (BLE sessions) to enable offering a Wi-Fi bandwidth upgrade once the
    /// encrypted connection is established.
    bwu_tcp_port: Option<u16>,
    /// Set by the state machine when it's time to run the bandwidth-upgrade
    /// handoff; consumed by the BLE session loop (which owns a MigratableStream).
    bwu_pending: bool,
    /// Wi-Fi upgrade retries used so far (the phone's Wi-Fi often returns a
    /// few seconds into a BLE-only transfer).
    bwu_attempts: u8,
    /// WIFI_LAN offers made after the user accepted; caps the post-consent
    /// delay before falling back to the hotspot.
    post_accept_lan_tries: u8,
    /// When to re-offer the Wi-Fi upgrade, if scheduled.
    bwu_retry_at: Option<tokio::time::Instant>,
    /// The sender's advertised LAN address (from its ConnectionRequest's
    /// medium_metadata); decides the bandwidth-upgrade path.
    remote_ip: Option<[u8; 4]>,
    /// Whether the sender's ConnectionRequest advertised Wi-Fi Direct GO or
    /// Wi-Fi Hotspot host support in `medium_metadata.medium_role`.
    peer_can_host_wifi: bool,
    /// Host our own hotspot for the next upgrade attempt (no shared LAN with
    /// the sender, or the LAN offer already failed once).
    bwu_try_hotspot: bool,
    /// Our own 4-byte Nearby Connections endpoint ID (for CLIENT_INTRODUCTION
    /// when joining a peer-hosted Wi-Fi Direct / hotspot upgrade).
    local_endpoint_id: Option<[u8; 4]>,
    /// True once an upgraded WPA2 channel negotiated unencrypted framing
    /// (`UpgradePathInfo.supports_disabling_encryption`).
    plaintext_channel: bool,
    /// Last time a file-progress `ChannelMessage` was broadcast, used to
    /// throttle UI updates (~20 Hz) instead of broadcasting + sleeping on
    /// every 64 KiB chunk.
    last_progress_emit: Option<tokio::time::Instant>,
    /// Idle read timeout applied while `state == State::ReceivingFiles`.
    receive_stall_timeout: Duration,
    /// Keeps a hotspot we host for the upgrade alive for the length of the
    /// transfer; torn down (and Wi-Fi restored) on drop.
    #[cfg(all(feature = "experimental", target_os = "linux"))]
    hotspot_guard: Option<crate::hdl::HotspotGuard>,
    /// Keeps our membership of a phone-hosted Wi-Fi Direct / hotspot alive for
    /// the length of the transfer; leaves it (and restores Wi-Fi) on drop.
    #[cfg(all(feature = "experimental", target_os = "linux"))]
    join_guard: Option<crate::hdl::JoinGuard>,
    /// Tracks incomplete files created on disk by this inbound session so they
    /// are unlinked on drop if the session ends abnormally. Declared AFTER
    /// `state` so `state.transferred_files` closes all `File` handles first.
    partial_files_guard: PartialFilesGuard,
}

#[derive(Debug, Default)]
struct PartialFilesGuard {
    paths: std::collections::HashMap<i64, PathBuf>,
}

impl Drop for PartialFilesGuard {
    fn drop(&mut self) {
        for (_, path) in self.paths.drain() {
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    info!("inbound(drop): removed incomplete file {:?}", path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    warn!(
                        "inbound(drop): failed to remove incomplete file {:?}: {e}",
                        path
                    );
                }
            }
        }
    }
}

/// Close any open incomplete inbound file handles and delete their partial files
/// from disk. Completed files have already been removed from `transferred_files`,
/// and entries with `file: None` were never created on disk by this session.
fn cleanup_partial_files_in_state(state: &mut InnerState, guard: &mut PartialFilesGuard) {
    for (id, mut info) in state.transferred_files.drain() {
        guard.paths.remove(&id);
        if let Some(file) = info.file.take() {
            drop(file);
            match std::fs::remove_file(&info.file_url) {
                Ok(()) => {
                    info!(
                        "inbound: removed incomplete file {:?} ({}/{} bytes)",
                        info.file_url, info.bytes_transferred, info.total_size
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    warn!(
                        "inbound: failed to remove incomplete file {:?}: {e}",
                        info.file_url
                    );
                }
            }
        }
    }
    for (_, path) in guard.paths.drain() {
        match std::fs::remove_file(&path) {
            Ok(()) => {
                info!("inbound: removed incomplete file {:?}", path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                warn!("inbound: failed to remove incomplete file {:?}: {e}", path);
            }
        }
    }
}

#[allow(private_bounds)]
impl<S: AsyncRead + AsyncWrite + Unpin + crate::hdl::WifiUpgradable> InboundRequest<S> {
    pub fn new(socket: S, id: String, sender: Sender<ChannelMessage>) -> Self {
        let receiver = sender.subscribe();

        Self {
            socket,
            state: InnerState {
                id,
                server_seq: 0,
                client_seq: 0,
                state: State::Initial,
                encryption_done: false,
                ..Default::default()
            },
            sender,
            rx_buf: Vec::new(),
            rx_buffered: crate::utils::BufferedFrameReader::default(),
            rx_frame_buf: Vec::new(),
            d2d_scratch: Vec::new(),
            tx_wire: Vec::new(),
            disk_writer: None,
            receiver,
            bwu_tcp_port: None,
            bwu_pending: false,
            bwu_attempts: 0,
            post_accept_lan_tries: 0,
            bwu_retry_at: None,
            remote_ip: None,
            peer_can_host_wifi: false,
            bwu_try_hotspot: false,
            local_endpoint_id: None,
            plaintext_channel: false,
            last_progress_emit: None,
            receive_stall_timeout: INBOUND_RECEIVE_STALL_TIMEOUT,
            #[cfg(all(feature = "experimental", target_os = "linux"))]
            hotspot_guard: None,
            #[cfg(all(feature = "experimental", target_os = "linux"))]
            join_guard: None,
            partial_files_guard: PartialFilesGuard::default(),
        }
    }

    /// Abortively tear down the underlying TCP socket (SO_LINGER=0) on transfer
    /// error, stall, or cancellation so the OS immediately discards buffered data.
    pub fn abort_transport(&self) {
        self.socket.abort_transport();
    }

    /// Close still-open incomplete file handles and delete their partial files
    /// from disk so failed, stalled, or cancelled transfers don't leave corrupted
    /// files behind.
    pub fn cleanup_partial_files(&mut self) {
        if let Some(ref mut dw) = self.disk_writer {
            dw.shutdown();
        }
        self.disk_writer = None;
        cleanup_partial_files_in_state(&mut self.state, &mut self.partial_files_guard);
    }

    /// Enable Wi-Fi bandwidth upgrade for this (BLE) session.
    pub fn set_bwu_tcp_port(&mut self, port: u16) {
        self.bwu_tcp_port = Some(port);
    }

    /// Record our advertised 4-byte endpoint ID so a role-switched BWU can
    /// introduce itself on the phone's Wi-Fi Direct / hotspot socket.
    pub fn set_local_endpoint_id(&mut self, id: [u8; 4]) {
        self.local_endpoint_id = Some(id);
    }

    /// Consume the "run the bandwidth upgrade now" flag.
    pub fn take_bwu_pending(&mut self) -> bool {
        std::mem::take(&mut self.bwu_pending)
    }

    /// Schedule a Wi-Fi upgrade re-offer with backoff. A transfer that fell
    /// back to BLE stays painfully slow otherwise; the phone's Wi-Fi usually
    /// comes back a few seconds after it leaves the share-sheet scan.
    fn schedule_bwu_retry(&mut self) {
        const DELAYS: [u64; 3] = [6, 15, 30];
        if self.bwu_tcp_port.is_none() {
            return;
        }
        let Some(delay) = DELAYS.get(self.bwu_attempts as usize) else {
            return;
        };
        self.bwu_attempts += 1;
        self.bwu_retry_at = Some(tokio::time::Instant::now() + Duration::from_secs(*delay));
        info!("BWU: will re-offer the Wi-Fi upgrade in {delay}s");
    }

    /// A WIFI_LAN offer failed (or timed out). The phone's share screen drops
    /// its Wi-Fi during discovery and rejoins a few seconds after the
    /// connection lands — an early failure usually just means "not back on
    /// the network yet". The hotspot can't start before the user accepts
    /// anyway (consent gate), so LAN re-offers during the consent window are
    /// free; after acceptance one quick LAN attempt is allowed before the
    /// disruptive hotspot, keeping the genuinely-LAN-less case only a couple
    /// of seconds slower than escalating immediately.
    fn bwu_failure_fallback(&mut self) {
        // Guard the one-time initial path pick in do_bwu.
        self.bwu_attempts = self.bwu_attempts.saturating_add(1);
        let accepted = self.state.state == State::ReceivingFiles;
        let lan_plausible = crate::utils::listen_ipv4().is_some();
        if lan_plausible && !accepted {
            self.bwu_try_hotspot = false;
            self.bwu_retry_at = Some(tokio::time::Instant::now() + Duration::from_secs(4));
            info!("BWU: will re-offer WIFI_LAN in 4s (hotspot is gated on consent anyway)");
        } else if lan_plausible && self.post_accept_lan_tries == 0 {
            self.post_accept_lan_tries += 1;
            self.bwu_try_hotspot = false;
            self.bwu_retry_at = Some(tokio::time::Instant::now() + Duration::from_secs(2));
            info!("BWU: one more WIFI_LAN offer in 2s, then the hotspot");
        } else {
            self.bwu_try_hotspot = true;
            self.bwu_retry_at = Some(tokio::time::Instant::now() + Duration::from_secs(2));
            info!("BWU: falling back to the hotspot path in 2s");
        }
    }

    /// True once a scheduled upgrade re-offer is due (consumes the schedule).
    pub fn bwu_retry_due(&mut self) -> bool {
        match self.bwu_retry_at {
            Some(at) if tokio::time::Instant::now() >= at => {
                self.bwu_retry_at = None;
                true
            }
            _ => false,
        }
    }

    /// Build a BANDWIDTH_UPGRADE_NEGOTIATION OfflineFrame for the given event.
    fn bwu_frame(
        event_type: location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType,
        upgrade_path_info: Option<
            location_nearby_connections::bandwidth_upgrade_negotiation_frame::UpgradePathInfo,
        >,
        client_introduction: Option<
            location_nearby_connections::bandwidth_upgrade_negotiation_frame::ClientIntroduction,
        >,
    ) -> OfflineFrame {
        use location_nearby_connections::BandwidthUpgradeNegotiationFrame;
        OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::BandwidthUpgradeNegotiation
                        .into(),
                ),
                bandwidth_upgrade_negotiation: Some(BandwidthUpgradeNegotiationFrame {
                    event_type: Some(event_type.into()),
                    upgrade_path_info,
                    client_introduction,
                    client_introduction_ack: None,
                }),
                ..Default::default()
            }),
        }
    }

    /// Offer a Wi-Fi-LAN bandwidth upgrade: send an encrypted UPGRADE_PATH_AVAILABLE
    /// over the current (BLE) channel advertising our TCP ip:port.
    async fn send_upgrade_path_available(
        &mut self,
        ip: [u8; 4],
        port: u16,
    ) -> Result<(), anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::{
            EventType, UpgradePathInfo,
            upgrade_path_info::{Medium, WifiLanSocket},
        };

        info!(
            "BWU: offering WIFI_LAN upgrade at {}.{}.{}.{}:{port}",
            ip[0], ip[1], ip[2], ip[3]
        );

        let frame = Self::bwu_frame(
            EventType::UpgradePathAvailable,
            Some(UpgradePathInfo {
                medium: Some(Medium::WifiLan.into()),
                wifi_lan_socket: Some(WifiLanSocket {
                    ip_address: Some(ip.to_vec()),
                    wifi_port: Some(port as i32),
                }),
                supports_client_introduction_ack: Some(true),
                ..Default::default()
            }),
            None,
        );
        self.encrypt_and_send(&frame).await
    }

    /// Build a plaintext CLIENT_INTRODUCTION_ACK (sent over the new TCP channel).
    fn bwu_ack_frame() -> OfflineFrame {
        use location_nearby_connections::BandwidthUpgradeNegotiationFrame;
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::{
            ClientIntroductionAck, EventType,
        };
        OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::BandwidthUpgradeNegotiation
                        .into(),
                ),
                bandwidth_upgrade_negotiation: Some(BandwidthUpgradeNegotiationFrame {
                    event_type: Some(EventType::ClientIntroductionAck.into()),
                    client_introduction_ack: Some(ClientIntroductionAck {}),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        }
    }

    async fn read_frame(&mut self) -> Result<Vec<u8>, anyhow::Error> {
        read_frame_resumable(&mut self.socket, &mut self.rx_buf).await
    }

    /// Decode a raw wire frame body into an `OfflineFrame` (decrypting and
    /// advancing `client_seq` unless `plaintext_channel` is active).
    async fn decode_encrypted_offline_frame(
        &mut self,
        data: &[u8],
    ) -> Result<OfflineFrame, anyhow::Error> {
        if data.is_empty() {
            return Err(anyhow!("bad frame length 0"));
        }
        if self.plaintext_channel {
            return Ok(OfflineFrame::decode(data)?);
        }

        let seq = self.get_client_seq_inc().await;
        let crypto = self
            .state
            .crypto
            .as_ref()
            .ok_or_else(|| anyhow!("session crypto not initialized"))?;
        let mut buf = data.to_vec();
        let offline_range = crypto.decrypt_secure_message_in_place(&mut buf, seq)?;
        Ok(OfflineFrame::decode(&buf[offline_range])?)
    }

    /// Read one encrypted frame from the current channel and return the decrypted
    /// OfflineFrame (advancing client_seq). Used to drain the BLE channel during a
    /// bandwidth upgrade without dispatching to the payload state machine.
    async fn read_encrypted_offline_frame(&mut self) -> Result<OfflineFrame, anyhow::Error> {
        let data = self.read_frame().await?;
        self.decode_encrypted_offline_frame(&data).await
    }

    async fn handle_ui_action(&mut self, action: &ChannelAction) -> Result<(), anyhow::Error> {
        match action {
            ChannelAction::AcceptTransfer => {
                if let Err(e) = self.accept_transfer().await {
                    self.cleanup_partial_files();
                    return Err(e);
                }
            }
            ChannelAction::RejectTransfer => {
                self.cleanup_partial_files();
                self.update_state(
                    |e| {
                        e.state = State::Rejected;
                    },
                    true,
                )
                .await;

                let _ = tokio::time::timeout(
                    Duration::from_secs(1),
                    self.reject_transfer(Some(
                        sharing_nearby::connection_response_frame::Status::Reject,
                    )),
                )
                .await;
                self.abort_transport();
                return Err(anyhow!(crate::errors::AppError::NotAnError));
            }
            ChannelAction::CancelTransfer => {
                self.cleanup_partial_files();
                self.update_state(
                    |e| {
                        e.state = State::Cancelled;
                    },
                    true,
                )
                .await;
                let _ = tokio::time::timeout(Duration::from_secs(1), self.disconnection()).await;
                self.abort_transport();
                return Err(anyhow!(crate::errors::AppError::NotAnError));
            }
        }
        Ok(())
    }

    /// Fast-path zero-copy handler for a frame already stored in `self.rx_frame_buf`
    /// during steady-state `ReceivingFiles`.
    /// Decrypts AES-256-CBC in place (8-way AES-NI), parses `PayloadTransfer(File)`
    /// without copying the 64 KiB body, and hands the buffer to `AsyncDiskWriter`.
    async fn handle_receiving_frame_fast(&mut self) -> Result<(), anyhow::Error> {
        let offline_range = if self.plaintext_channel {
            0..self.rx_frame_buf.len()
        } else {
            let seq = self.get_client_seq_inc().await;
            let crypto = self
                .state
                .crypto
                .as_ref()
                .ok_or_else(|| anyhow!("session crypto not initialized"))?;
            crypto.decrypt_secure_message_in_place(&mut self.rx_frame_buf, seq)?
        };

        let maybe_chunk = crate::hdl::crypto::parse_file_data_chunk_ranges(
            &self.rx_frame_buf[offline_range.clone()],
        );
        let Some(chunk) = maybe_chunk else {
            // Control / KeepAlive / Bytes / Disconnection / AutoResume frame:
            // flush any pending disk writes and delegate to the full decoder.
            if let Some(ref mut dw) = self.disk_writer {
                dw.flush_barrier().await?;
            }
            let offline = OfflineFrame::decode(&self.rx_frame_buf[offline_range])?;
            self.rx_frame_buf.clear();
            return self.process_offline_frame(offline).await;
        };

        let payload_id = chunk.payload_id;
        *self
            .state
            .payload_chunk_counts
            .entry(payload_id)
            .or_insert(0) += 1;

        let body_start = offline_range.start + chunk.body_range.start;
        let body_end = offline_range.start + chunk.body_range.end;
        let chunk_size = body_end - body_start;

        let (current_offset, total_size) = {
            let file_internal = self
                .state
                .transferred_files
                .get(&payload_id)
                .ok_or_else(|| anyhow!("File payload ID ({}) is not known", payload_id))?;
            (file_internal.bytes_transferred, file_internal.total_size)
        };

        if chunk.offset != current_offset {
            return Err(anyhow!(
                "Invalid offset into file {}, expected {}",
                chunk.offset,
                current_offset
            ));
        }
        if current_offset + chunk_size as i64 > total_size {
            return Err(anyhow!(
                "Transferred file size exceeds previously specified value: {} vs {}",
                current_offset + chunk_size as i64,
                total_size
            ));
        }

        if chunk_size > 0 {
            let dw = self
                .disk_writer
                .get_or_insert_with(AsyncDiskWriter::spawn);
            let file_arc = if let Some(existing) = dw.file_handles.get(&payload_id) {
                Arc::clone(existing)
            } else {
                let raw_file = self
                    .state
                    .transferred_files
                    .get(&payload_id)
                    .and_then(|fi| fi.file.as_ref())
                    .ok_or_else(|| anyhow!("File handle not open for payload {payload_id}"))?;
                let dup = Arc::new(raw_file.try_clone()?);
                dw.file_handles.insert(payload_id, Arc::clone(&dup));
                dup
            };

            let replacement_buf = dw.take_recycled_buf();
            let owned_buf = std::mem::replace(&mut self.rx_frame_buf, replacement_buf);
            dw.enqueue_write(
                file_arc,
                current_offset as u64,
                owned_buf,
                body_start..body_end,
            )
            .await?;

            if let Some(fi) = self.state.transferred_files.get_mut(&payload_id) {
                fi.bytes_transferred += chunk_size as i64;
            }
            let file_done = current_offset + chunk_size as i64 >= total_size;
            let now = tokio::time::Instant::now();
            let should_emit = file_done
                || self
                    .last_progress_emit
                    .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(50));
            if should_emit {
                self.last_progress_emit = Some(now);
            }
            self.update_state(
                |e| {
                    if let Some(tmd) = e.transfer_metadata.as_mut() {
                        tmd.ack_bytes += chunk_size as u64;
                    }
                },
                should_emit,
            )
            .await;
        } else {
            self.rx_frame_buf.clear();
        }

        if (chunk.flags & 1) == 1 {
            // Ensure all background writes for this file have landed before
            // closing the file handle and sending PAYLOAD_RECEIVED_ACK.
            if let Some(ref mut dw) = self.disk_writer {
                dw.flush_barrier().await?;
                dw.file_handles.remove(&payload_id);
            }
            if let Some(fi) = self.state.transferred_files.get(&payload_id) {
                if fi.total_size >= 0 && fi.bytes_transferred < fi.total_size {
                    return Err(anyhow!(
                        "File payload {} truncated ({}/{} bytes)",
                        payload_id,
                        fi.bytes_transferred,
                        fi.total_size
                    ));
                }
            }
            let completed_size = self
                .state
                .transferred_files
                .remove(&payload_id)
                .map(|fi| fi.total_size);
            self.partial_files_guard.paths.remove(&payload_id);

            let ack_frame = location_nearby_connections::OfflineFrame {
                version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                v1: Some(location_nearby_connections::V1Frame {
                    r#type: Some(
                        location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                    ),
                    payload_transfer: Some(location_nearby_connections::PayloadTransferFrame {
                        packet_type: Some(
                            location_nearby_connections::payload_transfer_frame::PacketType::Control
                                .into(),
                        ),
                        payload_header: Some(
                            location_nearby_connections::payload_transfer_frame::PayloadHeader {
                                id: Some(payload_id),
                                r#type: Some(payload_header::PayloadType::File.into()),
                                total_size: completed_size,
                                ..Default::default()
                            },
                        ),
                        control_message: Some(
                            location_nearby_connections::payload_transfer_frame::ControlMessage {
                                event: Some(
                                    location_nearby_connections::payload_transfer_frame::control_message::EventType::PayloadReceivedAck
                                        .into(),
                                ),
                                offset: completed_size,
                            },
                        ),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            };
            let _ = tokio::time::timeout(
                Duration::from_millis(500),
                self.encrypt_and_send(&ack_frame),
            )
            .await;

            if self.state.transferred_files.is_empty() {
                if let Some(ref mut dw) = self.disk_writer {
                    dw.shutdown();
                }
                self.disk_writer = None;
                info!("Transfer finished");
                self.update_state(
                    |e| {
                        e.state = State::Finished;
                    },
                    true,
                )
                .await;
                let _ = tokio::time::timeout(Duration::from_secs(1), self.disconnection()).await;
                return Err(anyhow!(crate::errors::AppError::NotAnError));
            }
        }

        Ok(())
    }

    pub async fn handle(&mut self) -> Result<(), anyhow::Error> {
        let receiving = self.state.state == State::ReceivingFiles;
        let use_fast_rx = receiving
            && !self.socket.is_low_bandwidth()
            && !self.bwu_pending
            && self.bwu_retry_at.is_none()
            && self.rx_buf.is_empty();
        let stall_deadline = tokio::time::Instant::now() + self.receive_stall_timeout;

        if use_fast_rx {
            tokio::select! {
                i = self.receiver.recv() => {
                    match i {
                        Ok(channel_msg) => {
                            if channel_msg.id != self.state.id {
                                return Ok(());
                            }
                            if channel_msg.direction == ChannelDirection::LibToFront {
                                return Ok(());
                            }
                            if let Some(action) = &channel_msg.action {
                                debug!("inbound: got: {:?}", channel_msg);
                                self.handle_ui_action(action).await?;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            self.cleanup_partial_files();
                            return Err(anyhow!("inbound: broadcast channel closed"));
                        }
                    }
                },
                res = self.rx_buffered.read_frame_into(&mut self.socket, &mut self.rx_frame_buf, SANE_FRAME_LENGTH as usize) => {
                    match res {
                        Ok(()) => {
                            if let Err(e) = self.handle_receiving_frame_fast().await {
                                if self.state.state != State::Finished {
                                    self.cleanup_partial_files();
                                }
                                return Err(e);
                            }
                        }
                        Err(e) => {
                            if self.state.state != State::Finished {
                                self.cleanup_partial_files();
                            }
                            return Err(e);
                        }
                    }
                },
                _ = tokio::time::sleep_until(stall_deadline) => {
                    warn!("inbound: stalled in ReceivingFiles for {:?}; aborting transfer", self.receive_stall_timeout);
                    self.cleanup_partial_files();
                    self.abort_transport();
                    return Err(anyhow!("inbound transfer stalled (no data received)"));
                }
            }
            return Ok(());
        }

        tokio::select! {
            i = self.receiver.recv() => {
                match i {
                    Ok(channel_msg) => {
                        if channel_msg.id != self.state.id {
                            return Ok(());
                        }

                        if channel_msg.direction == ChannelDirection::LibToFront {
                            return Ok(());
                        }
                        if let Some(action) = &channel_msg.action {
                            debug!("inbound: got: {:?}", channel_msg);
                            self.handle_ui_action(action).await?;
                        }

                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        self.cleanup_partial_files();
                        return Err(anyhow!("inbound: broadcast channel closed"));
                    }
                }
            },
            frame = read_frame_resumable(&mut self.socket, &mut self.rx_buf) => {
                match frame {
                    Ok(data) => {
                        if let Err(e) = self._handle(data).await {
                            if self.state.state != State::Finished {
                                self.cleanup_partial_files();
                            }
                            return Err(e);
                        }
                    }
                    Err(e) => {
                        if self.state.state != State::Finished {
                            self.cleanup_partial_files();
                        }
                        return Err(e);
                    }
                }
            },
            _ = tokio::time::sleep_until(stall_deadline), if receiving => {
                warn!("inbound: stalled in ReceivingFiles for {:?}; aborting transfer", self.receive_stall_timeout);
                self.cleanup_partial_files();
                self.abort_transport();
                return Err(anyhow!("inbound transfer stalled (no data received)"));
            }
        }

        Ok(())
    }

    pub async fn _handle(&mut self, frame_data: Vec<u8>) -> Result<(), anyhow::Error> {
        let current_state = &self.state;
        // Now determine what will be the request type based on current state
        match current_state.state {
            State::Initial => {
                debug!("Handling State::Initial frame");
                let frame = location_nearby_connections::OfflineFrame::decode(&*frame_data)?;
                let rdi = self.process_connection_request(&frame)?;
                info!("RemoteDeviceInfo: {:?}", rdi);

                // Advance current state
                self.update_state(
                    |e: &mut InnerState| {
                        e.state = State::ReceivedConnectionRequest;
                        e.remote_device_info = Some(rdi);
                    },
                    false,
                )
                .await;
            }
            State::ReceivedConnectionRequest => {
                debug!("Handling State::ReceivedConnectionRequest frame");
                let msg = Ukey2Message::decode(&*frame_data)?;
                self.process_ukey2_client_init(&msg).await?;

                self.update_state(
                    |e: &mut InnerState| {
                        e.state = State::SentUkeyServerInit;
                        e.client_init_msg_data = Some(frame_data);
                    },
                    false,
                )
                .await;
            }
            State::SentUkeyServerInit => {
                debug!("Handling State::SentUkeyServerInit frame");
                let msg = Ukey2Message::decode(&*frame_data)?;
                self.process_ukey2_client_finish(&msg, &frame_data).await?;

                self.update_state(
                    |e: &mut InnerState| {
                        e.state = State::ReceivedUkeyClientFinish;
                    },
                    false,
                )
                .await;
            }
            State::ReceivedUkeyClientFinish => {
                debug!("Handling State::ReceivedUkeyClientFinish frame");
                let frame = location_nearby_connections::OfflineFrame::decode(&*frame_data)?;
                self.process_connection_response(&frame).await?;

                self.update_state(
                    |e: &mut InnerState| {
                        e.state = State::SentConnectionResponse;
                    },
                    false,
                )
                .await;

                // The encrypted connection is up: flag a Wi-Fi bandwidth upgrade
                // (BLE sessions only). The BLE session loop runs the handoff.
                if self.bwu_tcp_port.is_some() {
                    self.bwu_pending = true;
                }
            }
            _ => {
                if self.plaintext_channel {
                    let offline = OfflineFrame::decode(&*frame_data)?;
                    self.process_offline_frame(offline).await?;
                } else {
                    debug!("Handling SecureMessage frame");
                    let smsg = SecureMessage::decode(&*frame_data)?;
                    self.decrypt_and_process_secure_message(&smsg).await?;
                }
            }
        }

        Ok(())
    }

    fn process_connection_request(
        &mut self,
        frame: &location_nearby_connections::OfflineFrame,
    ) -> Result<RemoteDeviceInfo, anyhow::Error> {
        let v1_frame = frame
            .v1
            .as_ref()
            .ok_or_else(|| anyhow!("Missing required fields"))?;

        if v1_frame.r#type() != location_nearby_connections::v1_frame::FrameType::ConnectionRequest
        {
            return Err(anyhow!(format!(
                "Unexpected frame type: {:?}",
                v1_frame.r#type()
            )));
        }

        let connection_request = v1_frame
            .connection_request
            .as_ref()
            .ok_or_else(|| anyhow!("Missing required fields"))?;

        debug!(
            "ConnectionRequest: endpoint_id={:?} device_type={:?} mediums={:?} medium_metadata={:?}",
            connection_request.endpoint_id,
            connection_request.device_type,
            connection_request.mediums,
            connection_request.medium_metadata
        );
        // The sender's advertised LAN address picks the upgrade path later:
        // same subnet → offer our LAN socket; different/absent → host a hotspot.
        // `mediums` is no guide: a Pixel on our own network omits WIFI_LAN
        // here and still takes the LAN offer a few seconds in.
        self.peer_can_host_wifi = connection_request
            .medium_metadata
            .as_ref()
            .and_then(|m| m.medium_role.as_ref())
            .map(|r| {
                r.support_wifi_direct_group_owner == Some(true)
                    || r.support_wifi_hotspot_host == Some(true)
            })
            .unwrap_or(false);
        self.remote_ip = connection_request
            .medium_metadata
            .as_ref()
            .and_then(|m| m.ip_address.as_ref())
            .and_then(|b| <[u8; 4]>::try_from(b.as_slice()).ok());

        let endpoint_info = connection_request
            .endpoint_info
            .as_ref()
            .ok_or_else(|| anyhow!("Missing endpoint info"))?;

        // Support both plaintext ("Everyone") and encrypted ("Your Devices") endpoint_info!
        if let Ok(parsed) = crate::utils::parse_endpoint_info_bytes(endpoint_info) {
            if let Some(resolved) = GLOBAL_CERT_MANAGER
                .resolve_encrypted_advertisement(&parsed.salt, &parsed.encrypted_metadata_key)
            {
                return Ok(RemoteDeviceInfo {
                    name: resolved.device_name,
                    device_type: parsed.device_type,
                });
            }
            if let Some(name) = parsed.name {
                return Ok(RemoteDeviceInfo {
                    name,
                    device_type: parsed.device_type,
                });
            }
            if !parsed.visible {
                return Ok(RemoteDeviceInfo {
                    name: "Dispositivo personale".to_string(),
                    device_type: parsed.device_type,
                });
            }
        }
        if endpoint_info.len() <= 17 {
            return Err(anyhow!("Endpoint info too short"));
        }

        let device_name_length = endpoint_info[17] as usize;
        // Validate length including device name
        if endpoint_info.len() < device_name_length + 18 {
            return Err(anyhow!(
                "Endpoint info too short to contain the device name"
            ));
        }

        // Extract and validate device name based on length
        let device_name = std::str::from_utf8(&endpoint_info[18..(18 + device_name_length)])
            .map_err(|_| anyhow!("Device name is not valid UTF-8"))?;

        // Parsing the device type
        let raw_device_type = (endpoint_info[0] & 7) >> 1_usize;

        Ok(RemoteDeviceInfo {
            name: device_name.to_string(),
            device_type: DeviceType::from_raw_value(raw_device_type),
        })
    }

    async fn process_ukey2_client_init(&mut self, msg: &Ukey2Message) -> Result<(), anyhow::Error> {
        if msg.message_type() != ukey2_message::Type::ClientInit {
            self.send_ukey2_alert(AlertType::BadMessageType).await?;
            return Err(anyhow!(
                "UKey2: message_type({:?}) != ClientInit",
                msg.message_type
            ));
        }

        let client_init = match Ukey2ClientInit::decode(msg.message_data()) {
            Ok(uk2ci) => uk2ci,
            Err(e) => {
                self.send_ukey2_alert(AlertType::BadMessageData).await?;
                return Err(anyhow!("UKey2: Ukey2ClientInit::decode: {}", e));
            }
        };

        if client_init.version() != 1 {
            self.send_ukey2_alert(AlertType::BadVersion).await?;
            return Err(anyhow!("UKey2: client_init.version != 1"));
        }

        if client_init.random().len() != 32 {
            self.send_ukey2_alert(AlertType::BadRandom).await?;
            return Err(anyhow!("UKey2: client_init.random.len != 32"));
        }

        // Searching for preferred cipher commitment
        let mut found = false;
        for commitment in &client_init.cipher_commitments {
            trace!("CipherCommitment: {:?}", commitment.handshake_cipher());
            if Ukey2HandshakeCipher::P256Sha512 == commitment.handshake_cipher() {
                found = true;
                self.update_state(
                    |e| {
                        e.cipher_commitment = Some(commitment.clone());
                    },
                    false,
                )
                .await;
                break;
            }
        }

        if !found {
            self.send_ukey2_alert(AlertType::BadHandshakeCipher).await?;
            return Err(anyhow!("UKey2: badHandshakeCipher"));
        }

        if client_init.next_protocol() != "AES_256_CBC-HMAC_SHA256" {
            self.send_ukey2_alert(AlertType::BadNextProtocol).await?;
            return Err(anyhow!(
                "UKey2: badNextProtocol: {}",
                client_init.next_protocol()
            ));
        }

        let (secret_key, public_key) = gen_ecdsa_keypair();

        let encoded_point = public_key.to_encoded_point(false);
        let x = encoded_point.x().unwrap();
        let y = encoded_point.y().unwrap();

        let pkey = GenericPublicKey {
            r#type: PublicKeyType::EcP256.into(),
            ec_p256_public_key: Some(EcP256PublicKey {
                x: encode_point(Bytes::from(x.to_vec()))?,
                y: encode_point(Bytes::from(y.to_vec()))?,
            }),
            ..Default::default()
        };

        let server_init = Ukey2ServerInit {
            version: Some(1),
            random: Some(rand::rng().random::<[u8; 32]>().to_vec()),
            handshake_cipher: Some(Ukey2HandshakeCipher::P256Sha512.into()),
            public_key: Some(pkey.encode_to_vec()),
        };

        let server_init_msg = Ukey2Message {
            message_type: Some(ukey2_message::Type::ServerInit.into()),
            message_data: Some(server_init.encode_to_vec()),
        };

        let server_init_data = server_init_msg.encode_to_vec();
        self.update_state(
            |e| {
                e.private_key = Some(secret_key);
                e.public_key = Some(public_key);
                e.server_init_data = Some(server_init_data.clone());
            },
            false,
        )
        .await;

        self.send_frame(server_init_data).await?;

        Ok(())
    }

    async fn process_ukey2_client_finish(
        &mut self,
        msg: &Ukey2Message,
        frame_data: &Vec<u8>,
    ) -> Result<(), anyhow::Error> {
        if msg.message_type() != ukey2_message::Type::ClientFinish {
            self.send_ukey2_alert(AlertType::BadMessageType).await?;
            return Err(anyhow!(
                "UKey2: message_type({:?}) != ClientFinish",
                msg.message_type
            ));
        }

        let sha512 = Sha512::digest(frame_data);
        if self.state.cipher_commitment.as_ref().unwrap().commitment() != &sha512[..] {
            error!("cipher_commitment isn't equals to sha512(frame_data)");
            return Err(anyhow!("UKey2: cipher_commitment != sha512"));
        }

        let client_finish = match Ukey2ClientFinished::decode(msg.message_data()) {
            Ok(uk2cf) => uk2cf,
            Err(e) => {
                return Err(anyhow!("UKey2: Ukey2ClientFinished::decode: {}", e));
            }
        };

        if client_finish.public_key.is_none() {
            return Err(anyhow!("UKey2: client_finish.public_key None"));
        }

        let client_public_key = match GenericPublicKey::decode(client_finish.public_key()) {
            Ok(cpk) => cpk,
            Err(e) => {
                return Err(anyhow!("UKey2: GenericPublicKey::decode: {}", e));
            }
        };

        self.finalize_key_exchange(client_public_key).await?;

        Ok(())
    }

    async fn process_connection_response(
        &mut self,
        frame: &location_nearby_connections::OfflineFrame,
    ) -> Result<(), anyhow::Error> {
        let v1_frame = frame
            .v1
            .as_ref()
            .ok_or_else(|| anyhow!("Missing required fields"))?;

        if v1_frame.r#type() != location_nearby_connections::v1_frame::FrameType::ConnectionResponse
        {
            return Err(anyhow!(format!(
                "Unexpected frame type: {:?}",
                v1_frame.r#type()
            )));
        }

        // Over Bluetooth, present as WINDOWS: Android GmsCore has no
        // dynamic-role-switch rule for LINUX (`g3 test environment`), so
        // UPGRADE_PATH_REQUEST is silently ignored unless we advertise a
        // supported consumer OS. A LAN connection needs no upgrade, and another
        // Open QuickShare sending to us would wait for the offer a real
        // Windows receiver makes -- stay LINUX there.
        let os_type = if self.bwu_tcp_port.is_some() {
            location_nearby_connections::os_info::OsType::Windows
        } else {
            location_nearby_connections::os_info::OsType::Linux
        };
        let response = location_nearby_connections::OfflineFrame {
			version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
			v1: Some(location_nearby_connections::V1Frame {
				r#type: Some(location_nearby_connections::v1_frame::FrameType::ConnectionResponse.into()),
				connection_response: Some(location_nearby_connections::ConnectionResponseFrame {
					status: Some(0),
					response: Some(location_nearby_connections::connection_response_frame::ResponseStatus::Accept.into()),
					os_info: Some(location_nearby_connections::OsInfo {
						r#type: Some(os_type.into())
					}),
					nearby_connections_version: Some(1),
					..Default::default()
				}),
				..Default::default()
			})
		};

        self.send_frame(response.encode_to_vec()).await?;

        let signed_data = self
            .state
            .raw_auth_token
            .as_deref()
            .and_then(|t| GLOBAL_CERT_MANAGER.sign_paired_key_token(true, t))
            .unwrap_or_else(|| gen_random(72));
        let secret_id_hash = self
            .state
            .raw_auth_token
            .as_deref()
            .and_then(|t| GLOBAL_CERT_MANAGER.hash_auth_token_for_remote(self.state.remote_cert.as_ref(), t))
            .unwrap_or_else(|| gen_random(6));

        let paired_encryption = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::PairedKeyEncryption.into()),
                paired_key_encryption: Some(sharing_nearby::PairedKeyEncryptionFrame {
                    secret_id_hash: Some(secret_id_hash),
                    signed_data: Some(signed_data),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        self.send_encrypted_frame(&paired_encryption).await?;

        Ok(())
    }

    async fn decrypt_and_process_secure_message(
        &mut self,
        smsg: &SecureMessage,
    ) -> Result<(), anyhow::Error> {
        let crypto = self
            .state
            .crypto
            .as_ref()
            .ok_or_else(|| anyhow!("session crypto not initialized"))?;
        crypto.verify_hmac(&smsg.header_and_body, &smsg.signature)?;

        let mut header_and_body = HeaderAndBody::decode(&*smsg.header_and_body)?;
        let iv: [u8; 16] = header_and_body
            .header
            .iv()
            .try_into()
            .map_err(|_| anyhow!("invalid IV length"))?;
        let dec_len = crypto.decrypt_cbc_pkcs7_in_place(&iv, &mut header_and_body.body)?;

        let d2d_msg = DeviceToDeviceMessage::decode(&header_and_body.body[..dec_len])?;

        let seq = self.get_client_seq_inc().await;
        if d2d_msg.sequence_number() != seq {
            return Err(anyhow!(
                "Error d2d_msg.sequence_number invalid ({} vs {})",
                d2d_msg.sequence_number(),
                seq
            ));
        }

        let offline = location_nearby_connections::OfflineFrame::decode(d2d_msg.message())?;
        self.process_offline_frame(offline).await
    }

    /// Dispatch a decrypted OfflineFrame (payload transfers, keep-alives, …).
    /// Factored out so the bandwidth-upgrade drain can process non-BWU frames the
    /// phone keeps sending over BLE while the upgrade completes.
    async fn process_offline_frame(&mut self, offline: OfflineFrame) -> Result<(), anyhow::Error> {
        let v1_frame = offline
            .v1
            .as_ref()
            .ok_or_else(|| anyhow!("Missing required fields"))?;
        debug!(
            "inbound frame: type={:?} (raw={:?})",
            v1_frame.r#type(),
            v1_frame.r#type
        );
        match v1_frame.r#type() {
            location_nearby_connections::v1_frame::FrameType::PayloadTransfer => {
                trace!("Received FrameType::PayloadTransfer");
                let payload_transfer = v1_frame
                    .payload_transfer
                    .as_ref()
                    .ok_or_else(|| anyhow!("Missing required fields"))?;

                if payload_transfer.packet_type() == PacketType::Control {
                    use location_nearby_connections::payload_transfer_frame::control_message::EventType as CtrlEvent;
                    if let Some(cm) = payload_transfer.control_message.as_ref() {
                        match cm.event() {
                            CtrlEvent::PayloadCanceled => {
                                info!("inbound: peer sent PAYLOAD_CANCELED");
                                self.cleanup_partial_files();
                                self.update_state(|e| e.state = State::Cancelled, true).await;
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(1),
                                    self.disconnection(),
                                )
                                .await;
                                self.abort_transport();
                                return Err(anyhow!(crate::errors::AppError::NotAnError));
                            }
                            CtrlEvent::PayloadError => {
                                warn!("inbound: peer reported PAYLOAD_ERROR");
                                self.cleanup_partial_files();
                                self.abort_transport();
                                return Err(anyhow!("peer reported PAYLOAD_ERROR"));
                            }
                            other => {
                                debug!("inbound: ignoring PayloadTransfer control event {other:?}");
                            }
                        }
                    }
                    return Ok(());
                }

                let header = payload_transfer
                    .payload_header
                    .as_ref()
                    .ok_or_else(|| anyhow!("Missing required fields"))?;
                let chunk = payload_transfer
                    .payload_chunk
                    .as_ref()
                    .ok_or_else(|| anyhow!("Missing required fields"))?;

                // Interop forensics: a working peer's exact chunk shape is the
                // template for our own sender (Windows is stricter than
                // Android about these fields).
                debug!(
                    "payload frame: id={} type={:?} total_size={:?} name={:?} sensitive={:?} parent={:?} | chunk offset={:?} index={:?} flags={:?} body_len={}",
                    header.id(),
                    header.r#type(),
                    header.total_size,
                    header.file_name,
                    header.is_sensitive,
                    header.parent_folder,
                    chunk.offset,
                    chunk.index,
                    chunk.flags,
                    chunk.body.as_ref().map(|b| b.len()).unwrap_or(0)
                );

                // Track chunk counts per payload for the AUTO_RESUME answer
                // after a mid-transfer channel switch.
                *self
                    .state
                    .payload_chunk_counts
                    .entry(header.id())
                    .or_insert(0) += 1;

                match header.r#type() {
                    payload_header::PayloadType::Bytes => {
                        info!("Processing PayloadType::Bytes");
                        let payload_id = header.id();

                        if header.total_size() > SANE_FRAME_LENGTH.into() {
                            self.state.payload_buffers.remove(&payload_id);
                            return Err(anyhow!(
                                "Payload too large: {} bytes",
                                header.total_size()
                            ));
                        }

                        self.state
                            .payload_buffers
                            .entry(payload_id)
                            .or_insert_with(|| Vec::with_capacity(header.total_size() as usize));

                        // Get the current length of the buffer, if it exists, without holding a mutable borrow.
                        let buffer_len = self.state.payload_buffers.get(&payload_id).unwrap().len();
                        if chunk.offset() != buffer_len as i64 {
                            self.state.payload_buffers.remove(&payload_id);
                            return Err(anyhow!(
                                "Unexpected chunk offset: {}, expected: {}",
                                chunk.offset(),
                                buffer_len
                            ));
                        }

                        let buffer = self.state.payload_buffers.get_mut(&payload_id).unwrap();
                        if let Some(body) = &chunk.body {
                            buffer.extend(body);
                        }

                        if (chunk.flags() & 1) == 1 {
                            debug!("Chunk flags & 1 == 1 ?? End of data ??");
                            let buffer = self
                                .state
                                .payload_buffers
                                .remove(&payload_id)
                                .unwrap_or_default();

                            if self.state.text_payload.is_some()
                                && self.state.text_payload.as_ref().unwrap().get_i64_value()
                                    == payload_id
                            {
                                info!("Transfer finished");

                                match self.state.text_payload.clone().unwrap() {
                                    TextPayloadInfo::Url(_) => {
                                        let payload = std::str::from_utf8(&buffer)?.to_owned();
                                        self.update_state(
                                            |e| {
                                                if let Some(tmd) = e.transfer_metadata.as_mut() {
                                                    tmd.text_payload = Some(payload);
                                                    tmd.text_type = Some(TextPayloadType::Url);
                                                }
                                            },
                                            false,
                                        )
                                        .await;
                                    }
                                    TextPayloadInfo::Text(_) => {
                                        let payload = std::str::from_utf8(&buffer)?.to_owned();
                                        self.update_state(
                                            |e| {
                                                if let Some(tmd) = e.transfer_metadata.as_mut() {
                                                    tmd.text_payload = Some(payload);
                                                    tmd.text_type = Some(TextPayloadType::Text);
                                                }
                                            },
                                            false,
                                        )
                                        .await;
                                    }
                                    TextPayloadInfo::Wifi((_, ssid)) => {
                                        let pw = sharing_nearby::WifiCredentials::decode(buffer.as_slice())
                                            .ok()
                                            .and_then(|c| c.password)
                                            .unwrap_or_default();
                                        self.update_state(
                                            |e| {
                                                if let Some(tmd) = e.transfer_metadata.as_mut() {
                                                    tmd.text_payload = Some(format!("SSID: {ssid}, Password: {pw}"));
                                                    tmd.text_type = Some(TextPayloadType::Wifi);
                                                }
                                            },
                                            false,
                                        )
                                        .await;
                                    }
                                }

                                self.update_state(
                                    |e| {
                                        e.state = State::Finished;
                                    },
                                    true,
                                )
                                .await;
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(1),
                                    self.disconnection(),
                                )
                                .await;
                                return Err(anyhow!(crate::errors::AppError::NotAnError));
                            } else {
                                let inner_frame = sharing_nearby::Frame::decode(buffer.as_slice())?;
                                self.process_transfer_setup(&inner_frame).await?;
                            }
                        }
                    }
                    payload_header::PayloadType::File => {
                        trace!("Processing PayloadType::File");
                        let payload_id = header.id();

                        let file_internal = self
                            .state
                            .transferred_files
                            .get_mut(&payload_id)
                            .ok_or_else(|| {
                                anyhow!("File payload ID ({}) is not known", payload_id)
                            })?;

                        let current_offset = file_internal.bytes_transferred;
                        if chunk.offset() != current_offset {
                            return Err(anyhow!(
                                "Invalid offset into file {}, expected {}",
                                chunk.offset(),
                                current_offset
                            ));
                        }

                        let chunk_size = chunk.body().len();
                        if current_offset + chunk_size as i64 > file_internal.total_size {
                            return Err(anyhow!(
                                "Transferred file size exceeds previously specified value: {} vs {}",
                                current_offset + chunk_size as i64,
                                file_internal.total_size
                            ));
                        }

                        if !chunk.body().is_empty() {
                            file_internal
                                .file
                                .as_ref()
                                .ok_or_else(|| {
                                    anyhow!("File handle not open for payload {payload_id}")
                                })?
                                .write_all_at(chunk.body(), current_offset as u64)?;
                            file_internal.bytes_transferred += chunk_size as i64;
                            let file_done =
                                file_internal.bytes_transferred >= file_internal.total_size;

                            let now = tokio::time::Instant::now();
                            let should_emit = file_done
                                || self.last_progress_emit.is_none_or(|t| {
                                    now.duration_since(t) >= Duration::from_millis(50)
                                });
                            if should_emit {
                                self.last_progress_emit = Some(now);
                            }

                            self.update_state(
                                |e| {
                                    if let Some(tmd) = e.transfer_metadata.as_mut() {
                                        tmd.ack_bytes += chunk_size as u64;
                                    }
                                },
                                should_emit,
                            )
                            .await;
                        }
                        if (chunk.flags() & 1) == 1 {
                            if let Some(fi) = self.state.transferred_files.get(&payload_id) {
                                if fi.total_size >= 0 && fi.bytes_transferred < fi.total_size {
                                    return Err(anyhow!(
                                        "File payload {} truncated ({}/{} bytes)",
                                        payload_id,
                                        fi.bytes_transferred,
                                        fi.total_size
                                    ));
                                }
                            }
                            let completed_size = self
                                .state
                                .transferred_files
                                .remove(&payload_id)
                                .map(|fi| fi.total_size);
                            self.partial_files_guard.paths.remove(&payload_id);
                            // Send PAYLOAD_RECEIVED_ACK (safe-to-disconnect protocol)
                            // so modern Android/Windows senders can confirm immediately.
                            let ack_frame = location_nearby_connections::OfflineFrame {
                                version: Some(
                                    location_nearby_connections::offline_frame::Version::V1.into(),
                                ),
                                v1: Some(location_nearby_connections::V1Frame {
                                    r#type: Some(
                                        location_nearby_connections::v1_frame::FrameType::PayloadTransfer
                                            .into(),
                                    ),
                                    payload_transfer: Some(
                                        location_nearby_connections::PayloadTransferFrame {
                                            packet_type: Some(
                                                location_nearby_connections::payload_transfer_frame::PacketType::Control
                                                    .into(),
                                            ),
                                            payload_header: Some(
                                                location_nearby_connections::payload_transfer_frame::PayloadHeader {
                                                    id: Some(payload_id),
                                                    r#type: Some(
                                                        payload_header::PayloadType::File.into(),
                                                    ),
                                                    total_size: completed_size,
                                                    ..Default::default()
                                                },
                                            ),
                                            control_message: Some(
                                                location_nearby_connections::payload_transfer_frame::ControlMessage {
                                                    event: Some(
                                                        location_nearby_connections::payload_transfer_frame::control_message::EventType::PayloadReceivedAck
                                                            .into(),
                                                    ),
                                                    offset: completed_size,
                                                },
                                            ),
                                            ..Default::default()
                                        },
                                    ),
                                    ..Default::default()
                                }),
                            };
                            let _ = tokio::time::timeout(
                                Duration::from_millis(500),
                                self.encrypt_and_send(&ack_frame),
                            )
                            .await;
                            if self.state.transferred_files.is_empty() {
                                info!("Transfer finished");
                                self.update_state(
                                    |e| {
                                        e.state = State::Finished;
                                    },
                                    true,
                                )
                                .await;
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(1),
                                    self.disconnection(),
                                )
                                .await;
                                return Err(anyhow!(crate::errors::AppError::NotAnError));
                            }
                        }
                    }
                    payload_header::PayloadType::Stream => {
                        error!("Unhandled PayloadType::Stream: {:?}", header.r#type())
                    }
                    payload_header::PayloadType::UnknownPayloadType => {
                        error!(
                            "Invalid PayloadType::UnknownPayloadType: {:?}",
                            header.r#type()
                        )
                    }
                }
            }
            location_nearby_connections::v1_frame::FrameType::KeepAlive => {
                let is_ack = v1_frame
                    .keep_alive
                    .as_ref()
                    .and_then(|k| k.ack)
                    .unwrap_or(false);
                if !is_ack {
                    trace!("Sending keepalive ack");
                    self.send_keepalive(true).await?;
                }
            }
            location_nearby_connections::v1_frame::FrameType::BandwidthUpgradeNegotiation => {
                // A BWU frame outside do_bwu: the phone finishing (or retrying)
                // the channel switch late. Answer LAST_WRITE so it can close
                // its prior channel instead of timing the session out.
                use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;
                let event = v1_frame
                    .bandwidth_upgrade_negotiation
                    .as_ref()
                    .map(|b| b.event_type());
                debug!("Late BWU frame: {event:?}");
                if event == Some(EventType::LastWriteToPriorChannel) {
                    let frame = Self::bwu_frame(EventType::SafeToClosePriorChannel, None, None);
                    let _ = self.encrypt_and_send(&frame).await;
                }
            }
            location_nearby_connections::v1_frame::FrameType::AutoResume => {
                // The sender resumes a payload after a mid-transfer channel
                // switch: acknowledge with how many chunks we already hold.
                use location_nearby_connections::auto_resume_frame::EventType as ResumeEvent;
                let Some(ar) = v1_frame.auto_resume.as_ref() else {
                    warn!("AUTO_RESUME frame without body");
                    return Ok(());
                };
                info!(
                    "AUTO_RESUME from sender: event={:?} payload_id={:?} next_chunk={:?} version={:?}",
                    ar.event_type(),
                    ar.pending_payload_id,
                    ar.next_payload_chunk_index,
                    ar.version
                );
                if ar.event_type() == ResumeEvent::PayloadResumeTransferStart {
                    let received = ar
                        .pending_payload_id
                        .and_then(|id| self.state.payload_chunk_counts.get(&id).copied())
                        .unwrap_or(0);
                    let ack = OfflineFrame {
                        version: Some(
                            location_nearby_connections::offline_frame::Version::V1.into(),
                        ),
                        v1: Some(location_nearby_connections::V1Frame {
                            r#type: Some(
                                location_nearby_connections::v1_frame::FrameType::AutoResume.into(),
                            ),
                            auto_resume: Some(location_nearby_connections::AutoResumeFrame {
                                event_type: Some(ResumeEvent::PayloadResumeTransferAck.into()),
                                pending_payload_id: ar.pending_payload_id,
                                next_payload_chunk_index: Some(received),
                                version: ar.version,
                            }),
                            ..Default::default()
                        }),
                    };
                    info!(
                        "AUTO_RESUME: acking payload {:?} at chunk {received}",
                        ar.pending_payload_id
                    );
                    self.encrypt_and_send(&ack).await?;
                }
            }
            location_nearby_connections::v1_frame::FrameType::Disconnection => {
                debug!("inbound: peer sent DISCONNECTION");
                self.cleanup_partial_files();
                self.abort_transport();
                return Err(anyhow!("peer sent DISCONNECTION"));
            }
            _ => {
                error!("Unhandled offline frame encrypted: {:?}", offline);
            }
        }

        Ok(())
    }

    async fn process_transfer_setup(
        &mut self,
        frame: &sharing_nearby::Frame,
    ) -> Result<(), anyhow::Error> {
        let v1_frame = frame
            .v1
            .as_ref()
            .ok_or_else(|| anyhow!("Missing required fields"))?;

        debug!(
            "process_transfer_setup: state={:?} inner frame type={:?}",
            self.state.state,
            v1_frame.r#type()
        );

        if v1_frame.r#type() == sharing_nearby::v1_frame::FrameType::Cancel {
            info!("Transfer canceled");
            self.cleanup_partial_files();
            self.update_state(
                |e| {
                    e.state = State::Cancelled;
                },
                true,
            )
            .await;
            let _ = tokio::time::timeout(Duration::from_secs(1), self.disconnection()).await;
            self.abort_transport();
            return Err(anyhow!(crate::errors::AppError::NotAnError));
        }

        match self.state.state {
            State::SentConnectionResponse => {
                debug!("Processing State::SentConnectionResponse");
                self.process_paired_key_encryption_frame(v1_frame).await?;
                self.update_state(
                    |e| {
                        e.state = State::SentPairedKeyResult;
                    },
                    false,
                )
                .await;
            }
            State::SentPairedKeyResult => {
                debug!("Processing State::SentPairedKeyResult");
                self.process_paired_key_result(v1_frame).await?;
                self.update_state(
                    |e| {
                        e.state = State::ReceivedPairedKeyResult;
                    },
                    false,
                )
                .await;
            }
            State::ReceivedPairedKeyResult => {
                debug!("Processing State::ReceivedPairedKeyResult");
                // Newer senders (Pixel) may interleave extra frames before the
                // introduction; wait for the actual introduction instead of erroring.
                if let Some(ref ci) = v1_frame.certificate_info {
                    let dev_name = self.state.remote_device_info.as_ref().map(|r| r.name.clone());
                    let _ = GLOBAL_CERT_MANAGER.upsert_wire_public_certificates(
                        &ci.public_certificate,
                        dev_name,
                        true,
                    );
                }
                if v1_frame.introduction.is_some() {
                    self.process_introduction(v1_frame).await?;
                } else {
                    debug!(
                        "Awaiting introduction; ignoring frame type={:?}",
                        v1_frame.r#type()
                    );
                }
            }
            _ => {
                info!(
                    "Unhandled connection state in process_transfer_setup: {:?}",
                    self.state.state
                );
            }
        }

        Ok(())
    }

    async fn process_paired_key_encryption_frame(
        &mut self,
        v1_frame: &sharing_nearby::V1Frame,
    ) -> Result<(), anyhow::Error> {
        if v1_frame.paired_key_encryption.is_none() {
            return Err(anyhow!("Missing required fields"));
        }

        let pke = v1_frame.paired_key_encryption.as_ref().unwrap();
        let (outcome, resolved_name) = match self.state.raw_auth_token.as_deref() {
            Some(tok) => GLOBAL_CERT_MANAGER.verify_remote_paired_key(
                true,
                tok,
                pke.signed_data.as_deref().unwrap_or(&[]),
                pke.optional_signed_data.as_deref(),
                pke.secret_id_hash.as_deref().unwrap_or(&[]),
                self.state.remote_cert.as_ref(),
            ),
            None => (PairedKeyVerificationOutcome::Unable, None),
        };
        let status = match outcome {
            PairedKeyVerificationOutcome::VerifiedPersonal => {
                self.state.is_personal = true;
                if let Some(name) = resolved_name {
                    if let Some(ref mut rdi) = self.state.remote_device_info {
                        if rdi.name.is_empty() || rdi.name == "Unknown" {
                            rdi.name = name;
                        }
                    }
                }
                paired_key_result_frame::Status::Success
            }
            PairedKeyVerificationOutcome::Failed => paired_key_result_frame::Status::Fail,
            PairedKeyVerificationOutcome::Unable => paired_key_result_frame::Status::Unable,
        };

        let paired_result = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::PairedKeyResult.into()),
                paired_key_result: Some(sharing_nearby::PairedKeyResultFrame {
                    status: Some(status.into()),
                    os_type: Some(100), // LINUX
                }),
                ..Default::default()
            }),
        };

        self.send_encrypted_frame(&paired_result).await?;

        Ok(())
    }

    async fn process_paired_key_result(
        &self,
        v1_frame: &sharing_nearby::V1Frame,
    ) -> Result<(), anyhow::Error> {
        if v1_frame.paired_key_result.is_none() {
            return Err(anyhow!("Missing required fields"));
        }

        Ok(())
    }

    async fn process_introduction(
        &mut self,
        v1_frame: &sharing_nearby::V1Frame,
    ) -> Result<(), anyhow::Error> {
        let introduction = v1_frame
            .introduction
            .as_ref()
            .ok_or_else(|| anyhow!("Missing required fields"))?;

        // No need to inform the channel here, we'll do it anyway with files info
        self.update_state(
            |e| {
                e.state = State::WaitingForUserConsent;
            },
            false,
        )
        .await;

        if !introduction.file_metadata.is_empty() && introduction.text_metadata.is_empty() {
            trace!("process_introduction: handling file_metadata");
            let mut files_name = Vec::with_capacity(introduction.file_metadata.len());
            let mut saved_paths = Vec::with_capacity(introduction.file_metadata.len());
            let mut total_bytes: u64 = 0;

            for file in &introduction.file_metadata {
                let resolved_name = dest_file_name(file.name(), file.mime_type());
                info!("File name: {} (as {})", file.name(), resolved_name);

                let mut dest = get_download_dir();
                dest.push(&resolved_name);

                info!("Destination: {:?}", dest);
                if dest.exists() {
                    let mut counter = 1;
                    dest.pop();

                    loop {
                        // How name conflict resolution happens in most software,
                        // lorem.txt
                        // lorem (1).txt
                        // ...
                        let incremented_file_path = {
                            let file_path = PathBuf::from(&resolved_name);

                            let incremented_file_stem = format!(
                                "{} ({counter})",
                                file_path
                                    .file_stem()
                                    .and_then(|it| it.to_str())
                                    .expect("Must be UTF-8 since Path is derived from String"),
                            );

                            let incremented_file_path =
                                file_path.with_file_name(incremented_file_stem);

                            file_path
                                .extension()
                                .map(|it| incremented_file_path.with_extension(it))
                                .unwrap_or_else(|| incremented_file_path)
                        };

                        dest.push(incremented_file_path);
                        if !dest.exists() {
                            break;
                        }
                        dest.pop();
                        counter += 1;
                    }

                    info!("New destination: {:?}", dest);
                }

                saved_paths.push(dest.to_string_lossy().into_owned());
                let info = InternalFileInfo {
                    payload_id: file.payload_id(),
                    file_url: dest,
                    bytes_transferred: 0,
                    total_size: file.size(),
                    file: None,
                };
                total_bytes += info.total_size as u64;
                self.state.transferred_files.insert(file.payload_id(), info);
                files_name.push(resolved_name.clone());
            }

            let _ = saved_paths;
            let metadata = TransferMetadata {
                id: self.state.id.clone(),
                source: self.state.remote_device_info.clone(),
                files: Some(files_name),
                destination: Some(get_download_dir().to_string_lossy().into_owned()),
                pin_code: self.state.pin_code.clone(),
                total_bytes,
                ack_bytes: 0,
                is_personal: Some(self.state.is_personal),
                ..Default::default()
            };

            info!("Asking for user consent: {:?}", metadata);
            self.update_state(
                |e| {
                    e.transfer_metadata = Some(metadata);
                },
                true,
            )
            .await;
        } else if introduction.text_metadata.len() == 1 {
            trace!("process_introduction: handling text_metadata");
            let meta = introduction.text_metadata.first().unwrap();

            match meta.r#type() {
                text_metadata::Type::Url => {
                    let metadata = TransferMetadata {
                        id: self.state.id.clone(),
                        source: self.state.remote_device_info.clone(),
                        text_type: Some(TextPayloadType::Url),
                        text_description: meta.text_title.clone(),
                        pin_code: self.state.pin_code.clone(),
                        is_personal: Some(self.state.is_personal),
                        ..Default::default()
                    };

                    info!("Asking for user consent: {:?}", metadata);
                    self.update_state(
                        |e| {
                            e.text_payload = Some(TextPayloadInfo::Url(meta.payload_id()));
                            e.transfer_metadata = Some(metadata);
                        },
                        true,
                    )
                    .await;
                }
                text_metadata::Type::PhoneNumber
                | text_metadata::Type::Address
                | text_metadata::Type::Text => {
                    let metadata = TransferMetadata {
                        id: self.state.id.clone(),
                        source: self.state.remote_device_info.clone(),
                        text_type: Some(TextPayloadType::Text),
                        text_description: meta.text_title.clone(),
                        pin_code: self.state.pin_code.clone(),
                        is_personal: Some(self.state.is_personal),
                        ..Default::default()
                    };

                    info!("Asking for user consent: {:?}", metadata);
                    self.update_state(
                        |e| {
                            e.text_payload = Some(TextPayloadInfo::Text(meta.payload_id()));
                            e.transfer_metadata = Some(metadata);
                        },
                        true,
                    )
                    .await;
                }
                text_metadata::Type::Unknown => {
                    // Reject transfer
                    self.reject_transfer(Some(
						sharing_nearby::connection_response_frame::Status::UnsupportedAttachmentType,
					))
					.await?;
                }
            }
        } else if introduction.wifi_credentials_metadata.len() == 1 {
            trace!("process_introduction: handling wifi_credentials_metadata");
            let meta = introduction.wifi_credentials_metadata.first().unwrap();

            let metadata = TransferMetadata {
                id: self.state.id.clone(),
                source: self.state.remote_device_info.clone(),
                text_type: Some(TextPayloadType::Wifi),
                text_description: meta.ssid.clone(),
                pin_code: self.state.pin_code.clone(),
                is_personal: Some(self.state.is_personal),
                ..Default::default()
            };

            self.update_state(
                |e| {
                    e.text_payload = Some(TextPayloadInfo::Wifi((
                        meta.payload_id(),
                        meta.ssid().to_owned(),
                    )));
                    e.transfer_metadata = Some(metadata);
                },
                true,
            )
            .await;
        } else {
            // Reject transfer
            self.reject_transfer(Some(
                sharing_nearby::connection_response_frame::Status::UnsupportedAttachmentType,
            ))
            .await?;
        }

        Ok(())
    }

    async fn disconnection(&mut self) -> Result<(), anyhow::Error> {
        let frame = location_nearby_connections::OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::Disconnection.into(),
                ),
                disconnection: Some(location_nearby_connections::DisconnectionFrame {
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        if self.state.encryption_done && self.state.encrypt_key.is_some() {
            self.encrypt_and_send(&frame).await
        } else {
            self.send_frame(frame.encode_to_vec()).await
        }
    }

    async fn accept_transfer(&mut self) -> Result<(), anyhow::Error> {
        if self.state.state != State::WaitingForUserConsent {
            debug!(
                "inbound: ignoring duplicate/out-of-state AcceptTransfer in state {:?}",
                self.state.state
            );
            return Ok(());
        }

        let ids: Vec<i64> = self.state.transferred_files.keys().cloned().collect();

        for id in ids {
            let mfi = self.state.transferred_files.get_mut(&id).unwrap();

            let file = File::create(&mfi.file_url)?;
            #[cfg(target_os = "linux")]
            if mfi.total_size > 0 {
                use std::os::fd::AsRawFd;
                // Best-effort extent preallocation to avoid per-chunk filesystem
                // metadata allocations and fragmentation on large transfers.
                unsafe {
                    let _ = libc::posix_fallocate(file.as_raw_fd(), 0, mfi.total_size as libc::off_t);
                }
            }
            info!("Created file: {:?}", file);
            mfi.file = Some(file);
            self.partial_files_guard
                .paths
                .insert(id, mfi.file_url.clone());
        }

        let frame = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                    status: Some(sharing_nearby::connection_response_frame::Status::Accept.into()),
                }),
                ..Default::default()
            }),
        };

        self.send_encrypted_frame(&frame).await?;

        self.update_state(
            |e| {
                e.state = State::ReceivingFiles;
            },
            true,
        )
        .await;

        if self.bwu_try_hotspot {
            self.bwu_pending = true;
            self.bwu_retry_at = None;
        }

        Ok(())
    }

    async fn reject_transfer(
        &mut self,
        reason: Option<sharing_nearby::connection_response_frame::Status>,
    ) -> Result<(), anyhow::Error> {
        let sreason = if let Some(r) = reason {
            r
        } else {
            sharing_nearby::connection_response_frame::Status::Reject
        };

        let frame = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                    status: Some(sreason.into()),
                }),
                ..Default::default()
            }),
        };

        self.send_encrypted_frame(&frame).await?;

        Ok(())
    }

    async fn finalize_key_exchange(
        &mut self,
        raw_peer_key: GenericPublicKey,
    ) -> Result<(), anyhow::Error> {
        let peer_p256_key = raw_peer_key
            .ec_p256_public_key
            .ok_or_else(|| anyhow!("Missing required fields"))?;

        let peer_key = p256_public_key(&peer_p256_key.x, &peer_p256_key.y)?;
        let priv_key = self.state.private_key.as_ref().unwrap();

        let dhs = diffie_hellman(priv_key.to_nonzero_scalar(), peer_key.as_affine());
        let derived_secret = Sha256::digest(dhs.raw_secret_bytes());

        let mut ukey_info: Vec<u8> = vec![];
        ukey_info.extend_from_slice(self.state.client_init_msg_data.as_ref().unwrap());
        ukey_info.extend_from_slice(self.state.server_init_data.as_ref().unwrap());

        let auth_label = "UKEY2 v1 auth".as_bytes();
        let next_label = "UKEY2 v1 next".as_bytes();

        let auth_string = hkdf_extract_expand(auth_label, &derived_secret, &ukey_info, 32)?;
        let next_secret = hkdf_extract_expand(next_label, &derived_secret, &ukey_info, 32)?;

        let salt_hex = "82AA55A0D397F88346CA1CEE8D3909B95F13FA7DEB1D4AB38376B8256DA85510";
        let salt =
            hex::decode(salt_hex).map_err(|e| anyhow!("Failed to decode salt_hex: {}", e))?;

        let d2d_client = hkdf_extract_expand(&salt, &next_secret, "client".as_bytes(), 32)?;
        let d2d_server = hkdf_extract_expand(&salt, &next_secret, "server".as_bytes(), 32)?;

        let key_salt_hex = "BF9D2A53C63616D75DB0A7165B91C1EF73E537F2427405FA23610A4BE657642E";
        let key_salt = hex::decode(key_salt_hex)
            .map_err(|e| anyhow!("Failed to decode key_salt_hex: {}", e))?;

        let client_key = hkdf_extract_expand(&key_salt, &d2d_client, "ENC:2".as_bytes(), 32)?;
        let client_hmac_key = hkdf_extract_expand(&key_salt, &d2d_client, "SIG:1".as_bytes(), 32)?;
        let server_key = hkdf_extract_expand(&key_salt, &d2d_server, "ENC:2".as_bytes(), 32)?;
        let server_hmac_key = hkdf_extract_expand(&key_salt, &d2d_server, "SIG:1".as_bytes(), 32)?;

        let session_crypto = crate::hdl::crypto::SessionCrypto::new(
            &server_key,
            &server_hmac_key,
            &client_key,
            &client_hmac_key,
        )?;

        self.update_state(
            |e| {
                e.decrypt_key = Some(client_key);
                e.recv_hmac_key = Some(client_hmac_key);
                e.encrypt_key = Some(server_key);
                e.send_hmac_key = Some(server_hmac_key);
                e.crypto = Some(session_crypto);
                e.raw_auth_token = Some(auth_string.clone());
                e.pin_code = Some(to_four_digit_string(&auth_string));
                e.encryption_done = true;
            },
            false,
        )
        .await;

        info!("Pin code: {:?}", self.state.pin_code);

        Ok(())
    }

    async fn send_ukey2_alert(&mut self, atype: AlertType) -> Result<(), anyhow::Error> {
        let alert = Ukey2Alert {
            r#type: Some(atype.into()),
            error_message: None,
        };

        let data = Ukey2Message {
            message_type: Some(atype.into()),
            message_data: Some(alert.encode_to_vec()),
        };

        self.send_frame(data.encode_to_vec()).await
    }

    async fn send_encrypted_frame(
        &mut self,
        frame: &sharing_nearby::Frame,
    ) -> Result<(), anyhow::Error> {
        let frame_data = frame.encode_to_vec();
        let body_size = frame_data.len();

        let payload_header = PayloadHeader {
            id: Some(rand::rng().random_range(i64::MIN..i64::MAX)),
            r#type: Some(payload_header::PayloadType::Bytes.into()),
            total_size: Some(body_size as i64),
            is_sensitive: Some(false),
            ..Default::default()
        };

        let transfer = PayloadTransferFrame {
            packet_type: Some(PacketType::Data.into()),
            payload_chunk: Some(PayloadChunk {
                offset: Some(0),
                flags: Some(0),
                body: Some(frame_data),
                ..Default::default()
            }),
            payload_header: Some(payload_header.clone()),
            ..Default::default()
        };

        let wrapper = location_nearby_connections::OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
                payload_transfer: Some(transfer),
                ..Default::default()
            }),
        };

        // Encrypt and send offline
        self.encrypt_and_send(&wrapper).await?;

        // Send lastChunk
        let transfer = PayloadTransferFrame {
            packet_type: Some(PacketType::Data.into()),
            payload_chunk: Some(PayloadChunk {
                offset: Some(body_size as i64),
                flags: Some(1), // lastChunk
                body: Some(vec![]),
                ..Default::default()
            }),
            payload_header: Some(payload_header),
            ..Default::default()
        };

        let wrapper = location_nearby_connections::OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
                payload_transfer: Some(transfer),
                ..Default::default()
            }),
        };

        // Encrypt and send offline
        self.encrypt_and_send(&wrapper).await?;

        Ok(())
    }

    async fn encrypt_and_send(&mut self, frame: &OfflineFrame) -> Result<(), anyhow::Error> {
        if self.plaintext_channel {
            return self.send_frame(frame.encode_to_vec()).await;
        }
        let seq = self.get_server_seq_inc().await;
        let crypto = self
            .state
            .crypto
            .as_ref()
            .ok_or_else(|| anyhow!("session crypto not initialized"))?;
        crypto.encode_offline_frame_wire(seq, frame, &mut self.d2d_scratch, &mut self.tx_wire)?;
        self.socket.write_all(&self.tx_wire).await?;
        self.socket.flush().await?;
        Ok(())
    }

    async fn send_keepalive(&mut self, ack: bool) -> Result<(), anyhow::Error> {
        let ack_frame = location_nearby_connections::OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(location_nearby_connections::v1_frame::FrameType::KeepAlive.into()),
                keep_alive: Some(KeepAliveFrame { ack: Some(ack) }),
                ..Default::default()
            }),
        };

        if self.state.encryption_done && self.state.encrypt_key.is_some() {
            self.encrypt_and_send(&ack_frame).await
        } else {
            self.send_frame(ack_frame.encode_to_vec()).await
        }
    }

    async fn send_frame(&mut self, data: Vec<u8>) -> Result<(), anyhow::Error> {
        let length = data.len();

        // Prepare length prefix in big-endian format
        let length_bytes = [
            (length >> 24) as u8,
            (length >> 16) as u8,
            (length >> 8) as u8,
            length as u8,
        ];

        let mut prefixed_length = Vec::with_capacity(length + 4);
        prefixed_length.extend_from_slice(&length_bytes);
        prefixed_length.extend_from_slice(&data);

        self.socket.write_all(&prefixed_length).await?;
        self.socket.flush().await?;

        Ok(())
    }

    async fn get_server_seq_inc(&mut self) -> i32 {
        self.update_state(
            |e| {
                e.server_seq += 1;
            },
            false,
        )
        .await;

        self.state.server_seq
    }

    async fn get_client_seq_inc(&mut self) -> i32 {
        self.update_state(
            |e| {
                e.client_seq += 1;
            },
            false,
        )
        .await;

        self.state.client_seq
    }

    async fn update_state<F>(&mut self, f: F, inform: bool)
    where
        F: FnOnce(&mut InnerState),
    {
        f(&mut self.state);

        if !inform {
            return;
        }

        trace!("Sending msg into the channel");
        let _ = self.sender.send(ChannelMessage {
            id: self.state.id.clone(),
            direction: ChannelDirection::LibToFront,
            rtype: Some(TransferType::Inbound),
            state: Some(self.state.state.clone()),
            meta: self.state.transfer_metadata.clone(),
            ..Default::default()
        });
        // Add a small sleep timer to allow the Tokio runtime to have
        // some spare time to process channel's message. Otherwise it
        // get spammed by new requests. Currently set to 10 micro secs.
        tokio::time::sleep(SANITY_DURATION).await;
    }
}

#[cfg(all(feature = "experimental", target_os = "linux"))]
impl InboundRequest<crate::hdl::MigratableStream> {
    /// Fully drain the prior (BLE) channel after the peer has connected on the
    /// new one. The peer keeps streaming payload over BLE until it sends
    /// LAST_WRITE_TO_PRIOR_CHANNEL, so the drain must be uncapped: process every
    /// in-flight frame, answer the peer's LAST_WRITE with SAFE_TO_CLOSE, and
    /// wait for its SAFE_TO_CLOSE to our own LAST_WRITE. Reading everything
    /// before the swap is what guarantees no payload bytes are lost — a
    /// fixed-count drain deadlocks a mid-payload switch (the count is consumed
    /// by chunks, the peer's LAST_WRITE is never read, and it waits forever).
    async fn drain_prior_channel(&mut self) -> Result<Vec<OfflineFrame>, anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;

        if let Err(e) = self
            .encrypt_and_send(&Self::bwu_frame(
                EventType::LastWriteToPriorChannel,
                None,
                None,
            ))
            .await
        {
            debug!("BWU drain: prior channel already closed on LAST_WRITE ({e})");
            return Ok(Vec::new());
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        let mut peer_last_write = false;
        let mut peer_safe_to_close = false;
        let mut buffered = Vec::new();
        while !(peer_last_write && peer_safe_to_close) {
            let offline = match tokio::time::timeout_at(
                deadline,
                self.read_encrypted_offline_frame(),
            )
            .await
            {
                Ok(Ok(f)) => f,
                Ok(Err(e)) => {
                    debug!("BWU drain: prior channel ended ({e})");
                    break;
                }
                Err(_) => {
                    warn!("BWU drain: deadline reached; proceeding with the swap");
                    break;
                }
            };
            match offline.v1.as_ref().map(|v| v.r#type()) {
                Some(
                    location_nearby_connections::v1_frame::FrameType::BandwidthUpgradeNegotiation,
                ) => {
                    let event = offline
                        .v1
                        .as_ref()
                        .and_then(|v| v.bandwidth_upgrade_negotiation.as_ref())
                        .map(|b| b.event_type());
                    match event {
                        Some(EventType::LastWriteToPriorChannel) => {
                            debug!("BWU drain: peer LAST_WRITE → sending SAFE_TO_CLOSE");
                            peer_last_write = true;
                            let _ = self
                                .encrypt_and_send(&Self::bwu_frame(
                                    EventType::SafeToClosePriorChannel,
                                    None,
                                    None,
                                ))
                                .await;
                        }
                        Some(EventType::SafeToClosePriorChannel) => {
                            debug!("BWU drain: peer SAFE_TO_CLOSE");
                            peer_safe_to_close = true;
                        }
                        other => debug!("BWU drain: event {other:?}"),
                    }
                }
                Some(location_nearby_connections::v1_frame::FrameType::KeepAlive) => {
                    // Never write to a channel we already LAST_WRITE'd.
                }
                _ => {
                    // Defer non-BWU frames until AFTER swapping to TCP so any
                    // response (e.g. PairedKeyResult) is written on the new
                    // channel instead of the already-LAST_WRITE'd prior channel.
                    buffered.push(offline);
                }
            }
        }
        Ok(buffered)
    }

    /// Close out the prior (BLE) channel after `drain_prior_channel`: send the
    /// unencrypted `DISCONNECTION` frame and give it a brief moment to flush
    /// through the weave bridge before dropping the BLE side.
    async fn close_prior_channel(&mut self) {
        let disc = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::Disconnection.into(),
                ),
                disconnection: Some(location_nearby_connections::DisconnectionFrame {
                    request_safe_to_disconnect: Some(false),
                    ack_safe_to_disconnect: Some(false),
                }),
                ..Default::default()
            }),
        };
        let _ = self.send_frame(disc.encode_to_vec()).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    /// Run the Wi-Fi bandwidth upgrade: offer a TCP path over the (encrypted) BLE
    /// channel, accept the phone, exchange the plaintext CLIENT_INTRODUCTION/ACK,
    /// drain the BLE channel, then swap the socket to TCP so the (large) payload
    /// streams over Wi-Fi with the same keys/sequence numbers. On failure the
    /// session stays on BLE — never worse than BLE-only.
    pub async fn do_bwu(&mut self) -> Result<(), anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;

        if matches!(self.socket, crate::hdl::MigratableStream::Tcp(_)) {
            return Ok(());
        }

        // Pick the upgrade path. Same LAN → offer our LAN ip:port (phone
        // connects to us over the network). Different or unknown network →
        // host a hotspot the phone joins. A failed attempt flips the choice
        // for the retry, so a wrong guess costs one round, never the transfer.
        if self.bwu_attempts == 0 {
            self.bwu_try_hotspot = match self.remote_ip {
                Some(ip) => !crate::utils::same_subnet(ip),
                None => crate::utils::listen_ipv4().is_none(),
            };
        }
        if self.bwu_try_hotspot {
            // Hosting a hotspot tears this machine off its own Wi-Fi -- don't
            // do that before the user has even accepted the transfer. The
            // harmless WIFI_LAN offer still goes out early (matching Android),
            // but the disruptive path waits for consent; poll again shortly
            // without burning a retry-ladder slot.
            if self.state.state != State::ReceivingFiles {
                debug!("BWU: hotspot path deferred until the transfer is accepted");
                self.bwu_retry_at = Some(tokio::time::Instant::now() + Duration::from_secs(2));
                return Ok(());
            }
            // A small payload is over Bluetooth sooner than a hotspot comes
            // up, and bringing one up drops the Wi-Fi this machine is on --
            // which cut exactly those transfers short. Stay on Bluetooth.
            let total_bytes = self
                .state
                .transfer_metadata
                .as_ref()
                .map(|m| m.total_bytes)
                .unwrap_or(0);
            if total_bytes <= SMALL_RECEIVE_BYTES {
                info!("BWU: {total_bytes}-byte payload; staying on Bluetooth, no hotspot");
                return Ok(());
            }
            return self.do_bwu_hotspot().await;
        }

        // The offer names one address; with a bind list in force, listen on
        // just that one rather than the wildcard.
        let Some(ip) = crate::utils::listen_ipv4() else {
            warn!("BWU: no local IPv4 address for bandwidth upgrade; falling back");
            self.bwu_failure_fallback();
            return Ok(());
        };
        let bind_ip = match crate::listen::bind_targets() {
            Some(_) => std::net::Ipv4Addr::from(ip),
            None => std::net::Ipv4Addr::UNSPECIFIED,
        };
        let listener = match tokio::net::TcpListener::bind((bind_ip, 0)).await {
            Ok(l) => l,
            Err(e) => {
                warn!("BWU: TCP bind failed ({e}); staying on BLE");
                self.bwu_failure_fallback();
                return Ok(());
            }
        };
        let port = match listener.local_addr() {
            Ok(a) => a.port(),
            Err(e) => {
                warn!("BWU: couldn't read listener local_addr ({e}); staying on BLE");
                self.bwu_failure_fallback();
                return Ok(());
            }
        };

        // Offer WIFI_LAN over the encrypted BLE channel.
        if let Err(e) = self.send_upgrade_path_available(ip, port).await {
            if self.state.state != State::Finished {
                self.cleanup_partial_files();
            }
            return Err(e);
        }

        // Wait for the phone to connect over TCP -- while KEEPING the BLE
        // channel and UI actions read: a phone whose Wi-Fi is still down reports
        // UPGRADE_FAILURE over BLE and then waits for the session to carry on,
        // and user Accept/Reject/Cancel or peer Cancel/Disconnection must take
        // effect immediately.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut rx_closed = false;
        let mut tcp = loop {
            enum LanEv {
                Accepted(Result<(tokio::net::TcpStream, std::net::SocketAddr), std::io::Error>),
                UiAction(ChannelAction),
                Frame(Result<Vec<u8>, anyhow::Error>),
                Timeout,
                None,
            }
            let ev = tokio::select! {
                accepted = listener.accept() => LanEv::Accepted(accepted),
                msg = self.receiver.recv(), if !rx_closed => match msg {
                    Ok(cm)
                        if cm.id == self.state.id
                            && cm.direction != ChannelDirection::LibToFront =>
                    {
                        match cm.action {
                            Some(action) => LanEv::UiAction(action),
                            None => LanEv::None,
                        }
                    }
                    Ok(_) => LanEv::None,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => LanEv::None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        rx_closed = true;
                        LanEv::None
                    }
                },
                frame = read_frame_resumable(&mut self.socket, &mut self.rx_buf) => LanEv::Frame(frame),
                _ = tokio::time::sleep_until(deadline) => LanEv::Timeout,
            };
            match ev {
                LanEv::Accepted(Ok((s, peer))) => {
                    info!("BWU: phone connected over TCP from {peer}");
                    break s;
                }
                LanEv::Accepted(Err(e)) => {
                    warn!("BWU: TCP accept failed ({e}); staying on BLE");
                    self.bwu_failure_fallback();
                    return Ok(());
                }
                LanEv::UiAction(action) => {
                    self.handle_ui_action(&action).await?;
                }
                LanEv::Frame(raw) => {
                    let offline = match raw {
                        Ok(data) => match self.decode_encrypted_offline_frame(&data).await {
                            Ok(f) => f,
                            Err(e) => {
                                if self.state.state != State::Finished {
                                    self.cleanup_partial_files();
                                }
                                return Err(e);
                            }
                        },
                        Err(e) => {
                            if self.state.state != State::Finished {
                                self.cleanup_partial_files();
                            }
                            return Err(e);
                        }
                    };
                    let is_upgrade_failure = offline
                        .v1
                        .as_ref()
                        .filter(|v| {
                            v.r#type()
                                == location_nearby_connections::v1_frame::FrameType::BandwidthUpgradeNegotiation
                        })
                        .and_then(|v| v.bandwidth_upgrade_negotiation.as_ref())
                        .map(|b| b.event_type() == EventType::UpgradeFailure)
                        .unwrap_or(false);
                    if is_upgrade_failure {
                        warn!("BWU: phone reported UPGRADE_FAILURE; continuing over BLE");
                        self.bwu_failure_fallback();
                        return Ok(());
                    }
                    // Keep the handshake moving (paired-key frames, keep-alives,
                    // consent/cancel/disconnection arrive here).
                    if let Err(e) = self.process_offline_frame(offline).await {
                        if self.state.state != State::Finished {
                            self.cleanup_partial_files();
                        }
                        return Err(e);
                    }
                }
                LanEv::Timeout => {
                    warn!("BWU: no TCP upgrade within timeout; staying on BLE");
                    self.bwu_failure_fallback();
                    return Ok(());
                }
                LanEv::None => {}
            }
        };

        // Plaintext CLIENT_INTRODUCTION → CLIENT_INTRODUCTION_ACK on the new socket.
        let intro = match tokio::time::timeout(Duration::from_secs(5), read_frame_from(&mut tcp))
            .await
        {
            Ok(Ok(data)) => data,
            Ok(Err(e)) => {
                warn!("BWU: upgrade TCP closed before CLIENT_INTRODUCTION ({e}); staying on BLE");
                self.bwu_failure_fallback();
                return Ok(());
            }
            Err(_) => {
                warn!("BWU: timed out waiting for CLIENT_INTRODUCTION on TCP; staying on BLE");
                self.bwu_failure_fallback();
                return Ok(());
            }
        };
        if let Ok(f) = OfflineFrame::decode(&*intro) {
            debug!(
                "BWU: TCP intro frame type={:?}",
                f.v1.as_ref().map(|v| v.r#type())
            );
        }
        if let Err(e) = send_frame_on(&mut tcp, &Self::bwu_ack_frame().encode_to_vec()).await {
            warn!("BWU: failed sending CLIENT_INTRODUCTION_ACK on TCP ({e}); staying on BLE");
            self.bwu_failure_fallback();
            return Ok(());
        }

        crate::hdl::outbound::configure_tcp_socket(&tcp);
        // Drain the BLE channel completely, then close & swap.
        let drained = self.drain_prior_channel().await?;
        self.close_prior_channel().await;

        // Swap to the TCP channel; the payload loop resumes over Wi-Fi.
        self.rx_buf.clear();
        self.socket = crate::hdl::MigratableStream::Tcp(tcp);
        info!("BWU: upgraded to Wi-Fi-LAN; payload continues over TCP");
        // Announce ourselves on the new channel (both sides restart keep-alives
        // after a channel switch); also un-sticks a sender waiting to see the
        // receiver's traffic before resuming the payload.
        let _ = self.send_keepalive(false).await;
        for frame in drained {
            if let Err(e) = self.process_offline_frame(frame).await {
                if self.state.state != State::Finished {
                    self.cleanup_partial_files();
                }
                return Err(e);
            }
        }
        Ok(())
    }

    /// Ask the sending phone to host a Wi-Fi Direct / hotspot group via
    /// Nearby Connections' dynamic role switch (`UPGRADE_PATH_REQUEST`), then
    /// join it as a Wi-Fi client (`join_wifi`).
    ///
    /// Letting the phone host avoids Linux client-card SoftAP limits (Intel LAR
    /// `no IR`, EU channel restrictions, 2.4 GHz ceiling) and needs zero
    /// incoming firewall rules on Linux because the TCP connection is outbound.
    /// Returns `Ok(true)` if upgraded, `Ok(false)` to fall back to a local AP.
    async fn try_role_switch_join(&mut self) -> Result<bool, anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::{
            Medium as UpMedium, UpgradePathRequest,
        };
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::{
            ClientIntroduction, EventType, UpgradePathInfo,
        };
        use location_nearby_connections::medium_metadata::WifiDirectAuthType;
        use location_nearby_connections::v1_frame::FrameType;
        use location_nearby_connections::{MediumMetadata, MediumRole};

        let Some(local_eid) = self.local_endpoint_id else {
            return Ok(false);
        };
        if !self.peer_can_host_wifi {
            info!("BWU: sender didn't advertise Wi-Fi host role; skipping role switch");
            return Ok(false);
        }

        // Request WIFI_HOTSPOT specifically: when the receiver presents as
        // WINDOWS, Android's WIFI_DIRECT handler switches to WinRT device-name
        // / WPS-PIN auth and leaves `ssid`/`password` empty, whereas
        // WIFI_HOTSPOT always spawns a 5 GHz WPA2 hotspot with explicit
        // SSID + password + gateway + port.
        let caps = crate::hdl::wifi_capabilities();
        let available_channels = (!caps.sta_channels.is_empty()).then(|| {
            location_nearby_connections::AvailableChannels {
                channels: caps.sta_channels.clone(),
            }
        });
        let wifi_direct_cli_usable_channels = (!caps.sta_channels.is_empty()).then(|| {
            location_nearby_connections::WifiDirectCliUsableChannels {
                channels: caps.sta_channels.clone(),
            }
        });
        let wifi_hotspot_sta_usable_channels = (!caps.sta_channels.is_empty()).then(|| {
            location_nearby_connections::WifiHotspotStaUsableChannels {
                channels: caps.sta_channels.clone(),
            }
        });

        let req_info = UpgradePathInfo {
            medium: Some(UpMedium::WifiHotspot.into()),
            upgrade_path_request: Some(UpgradePathRequest {
                mediums: vec![UpMedium::WifiHotspot.into()],
                medium_meta_data: Some(MediumMetadata {
                    supports_5_ghz: Some(caps.supports_5_ghz),
                    supports_6_ghz: Some(caps.supports_6_ghz),
                    ap_frequency: Some(-1),
                    available_channels,
                    wifi_direct_cli_usable_channels,
                    wifi_hotspot_sta_usable_channels,
                    medium_role: Some(MediumRole {
                        support_wifi_direct_group_client: Some(true),
                        support_wifi_hotspot_client: Some(true),
                        support_wifi_direct_group_owner: Some(false),
                        support_wifi_hotspot_host: Some(false),
                        ..Default::default()
                    }),
                    supported_wifi_direct_auth_types: vec![
                        WifiDirectAuthType::WifiDirectWithPassword.into(),
                    ],
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };

        info!(
            "BWU: requesting role switch (UPGRADE_PATH_REQUEST) so phone hosts 5 GHz Wi-Fi Hotspot"
        );
        self.encrypt_and_send(&Self::bwu_frame(
            EventType::UpgradePathRequest,
            Some(req_info),
            None,
        ))
        .await?;

        // A phone that declines says so at once (UPGRADE_FAILURE); one that
        // agrees first has to bring its hotspot up, which takes a Pixel
        // anywhere from one to several seconds. Giving up early and hosting
        // our own while the phone's is still starting loses the transfer.
        let deadline = tokio::time::Instant::now() + ROLE_SWITCH_OFFER_TIMEOUT;
        let mut rx_closed = false;
        let offer = loop {
            enum RoleEv {
                UiAction(ChannelAction),
                Frame(Result<Vec<u8>, anyhow::Error>),
                Timeout,
                None,
            }
            let ev = tokio::select! {
                msg = self.receiver.recv(), if !rx_closed => match msg {
                    Ok(cm)
                        if cm.id == self.state.id
                            && cm.direction != ChannelDirection::LibToFront =>
                    {
                        match cm.action {
                            Some(action) => RoleEv::UiAction(action),
                            None => RoleEv::None,
                        }
                    }
                    Ok(_) => RoleEv::None,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => RoleEv::None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        rx_closed = true;
                        RoleEv::None
                    }
                },
                frame = read_frame_resumable(&mut self.socket, &mut self.rx_buf) => RoleEv::Frame(frame),
                _ = tokio::time::sleep_until(deadline) => RoleEv::Timeout,
            };
            let offline = match ev {
                RoleEv::UiAction(action) => {
                    self.handle_ui_action(&action).await?;
                    continue;
                }
                RoleEv::Timeout => {
                    info!(
                        "BWU: phone didn't answer UPGRADE_PATH_REQUEST in time; falling back to local hotspot"
                    );
                    return Ok(false);
                }
                RoleEv::None => continue,
                RoleEv::Frame(raw) => match raw {
                    Ok(data) => match self.decode_encrypted_offline_frame(&data).await {
                        Ok(f) => f,
                        Err(e) => {
                            if self.state.state != State::Finished {
                                self.cleanup_partial_files();
                            }
                            return Err(e);
                        }
                    },
                    Err(e) => {
                        if self.state.state != State::Finished {
                            self.cleanup_partial_files();
                        }
                        return Err(e);
                    }
                },
            };
            let frame_type = offline.v1.as_ref().map(|v| v.r#type());
            if frame_type == Some(FrameType::BandwidthUpgradeNegotiation) {
                if let Some(bwu) = offline
                    .v1
                    .as_ref()
                    .and_then(|v| v.bandwidth_upgrade_negotiation.as_ref())
                {
                    match bwu.event_type() {
                        EventType::UpgradePathAvailable => {
                            if let Some(upi) = bwu.upgrade_path_info.clone() {
                                break upi;
                            }
                            info!("BWU: role-switch offer had no UpgradePathInfo; falling back");
                            return Ok(false);
                        }
                        EventType::UpgradeFailure => {
                            info!(
                                "BWU: phone declined UPGRADE_PATH_REQUEST (UPGRADE_FAILURE); falling back to local hotspot"
                            );
                            return Ok(false);
                        }
                        other => {
                            debug!("BWU: role-switch wait: ignoring BWU event {other:?}");
                            continue;
                        }
                    }
                }
            }
            if let Err(e) = self.process_offline_frame(offline).await {
                if self.state.state != State::Finished {
                    self.cleanup_partial_files();
                }
                return Err(e);
            }
        };

        let medium = offer.medium();
        let offer_disables_enc = offer.supports_disabling_encryption == Some(true);
        let wants_ack = offer.supports_client_introduction_ack == Some(true);
        let creds = offer
            .wifi_direct_credentials
            .as_ref()
            .map(|c| {
                (
                    c.ssid().to_owned(),
                    c.password().to_owned(),
                    c.gateway().to_owned(),
                    c.port(),
                    c.frequency(),
                )
            })
            .or_else(|| {
                offer.wifi_hotspot_credentials.as_ref().map(|c| {
                    (
                        c.ssid().to_owned(),
                        c.password().to_owned(),
                        c.gateway().to_owned(),
                        c.port(),
                        c.frequency(),
                    )
                })
            });
        let Some((ssid, password, gateway, port, freq)) = creds else {
            info!("BWU: role-switch {medium:?} offer had no Wi-Fi credentials; falling back");
            return Ok(false);
        };
        if ssid.is_empty() || password.is_empty() {
            info!("BWU: role-switch {medium:?} offer had empty SSID/password; falling back");
            return Ok(false);
        }

        info!(
            "BWU: phone hosts {medium:?} '{ssid}' (gateway {gateway}:{port}, freq {freq} MHz, unencrypted={offer_disables_enc}); joining"
        );
        let guard = match crate::hdl::join_wifi(&ssid, &password, freq).await {
            Ok(g) => g,
            Err(e) => {
                warn!("BWU: couldn't join phone's '{ssid}' ({e}); falling back to local hotspot");
                return Ok(false);
            }
        };
        let gw: std::net::Ipv4Addr = match gateway.parse() {
            Ok(ip) => ip,
            Err(_) => {
                warn!("BWU: unusable phone gateway '{gateway}'; falling back to local hotspot");
                return Ok(false);
            }
        };

        let conn_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut tcp = loop {
            match tokio::time::timeout(
                Duration::from_secs(5),
                tokio::net::TcpStream::connect((gw, port as u16)),
            )
            .await
            {
                Ok(Ok(s)) => break s,
                _ if tokio::time::Instant::now() < conn_deadline => {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
                _ => {
                    warn!("BWU: couldn't reach phone at {gw}:{port} on '{ssid}'; falling back");
                    return Ok(false);
                }
            }
        };
        let _ = tcp.set_nodelay(true);
        info!("BWU: connected outbound to phone at {gw}:{port} over '{ssid}'");

        let intro = Self::bwu_frame(
            EventType::ClientIntroduction,
            None,
            Some(ClientIntroduction {
                endpoint_id: Some(String::from_utf8_lossy(&local_eid).to_string()),
                supports_disabling_encryption: Some(offer_disables_enc),
            }),
        );
        if let Err(e) = send_frame_on(&mut tcp, &intro.encode_to_vec()).await {
            warn!("BWU: role-switch TCP failed sending CLIENT_INTRODUCTION ({e}); falling back");
            return Ok(false);
        }
        if wants_ack {
            match tokio::time::timeout(Duration::from_secs(3), read_frame_from(&mut tcp)).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    warn!("BWU: role-switch TCP closed before CLIENT_INTRODUCTION_ACK ({e}); falling back");
                    return Ok(false);
                }
                Err(_) => {
                    warn!("BWU: role-switch timed out waiting for CLIENT_INTRODUCTION_ACK; proceeding");
                }
            }
        }

        // Drain the BLE channel while it's still encrypted, then close & swap.
        let drained = self.drain_prior_channel().await?;
        self.close_prior_channel().await;

        self.join_guard = Some(guard);
        self.rx_buf.clear();
        self.socket = crate::hdl::MigratableStream::Tcp(tcp);
        if offer_disables_enc {
            self.plaintext_channel = true;
            info!("BWU: new channel is unencrypted (phone's choice; the link is WPA2)");
        }
        info!("BWU: upgraded via phone-hosted {medium:?} ({freq} MHz); payload continues over TCP");
        let _ = self.send_keepalive(false).await;
        for frame in drained {
            if let Err(e) = self.process_offline_frame(frame).await {
                if self.state.state != State::Finished {
                    self.cleanup_partial_files();
                }
                return Err(e);
            }
        }
        Ok(true)
    }

    /// Host a hotspot and offer it to the sender (no shared LAN): tries
    /// dynamic role switch first so the phone hosts 5 GHz Wi-Fi Direct, and
    /// falls back to hosting our own 2.4 GHz hotspot if declined.
    async fn do_bwu_hotspot(&mut self) -> Result<(), anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::UpgradePathInfo;
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::{
            Medium as UpMedium, WifiHotspotCredentials,
        };

        match self.try_role_switch_join().await {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(e) => return Err(e),
        }

        let guard = match crate::hdl::start_hotspot().await {
            Ok(g) => g,
            Err(e) => {
                warn!("BWU: couldn't host a hotspot ({e}); staying on BLE");
                // Only fall back to the LAN offer if we actually have a LAN.
                self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
                self.schedule_bwu_retry();
                return Ok(());
            }
        };
        let listener = match tokio::net::TcpListener::bind((
            guard.gateway,
            crate::hdl::HOTSPOT_TCP_PORT,
        ))
        .await
        {
            Ok(l) => l,
            Err(_) => match tokio::net::TcpListener::bind((guard.gateway, 0)).await {
                Ok(l) => l,
                Err(e) => {
                    warn!("BWU: couldn't bind hotspot TCP listener ({e}); staying on BLE");
                    drop(guard);
                    self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
                    self.schedule_bwu_retry();
                    return Ok(());
                }
            },
        };
        let port = match listener.local_addr() {
            Ok(a) => a.port(),
            Err(e) => {
                warn!("BWU: couldn't inspect hotspot TCP listener addr ({e}); staying on BLE");
                drop(guard);
                self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
                self.schedule_bwu_retry();
                return Ok(());
            }
        };
        info!(
            "BWU: hosting hotspot '{}' (gateway {}:{port}) for the sender to join",
            guard.ssid, guard.gateway
        );

        let info = UpgradePathInfo {
            medium: Some(UpMedium::WifiHotspot.into()),
            wifi_hotspot_credentials: Some(WifiHotspotCredentials {
                ssid: Some(guard.ssid.clone()),
                password: Some(guard.password.clone()),
                port: Some(port as i32),
                gateway: Some(guard.gateway.to_string()),
                frequency: Some(guard.frequency),
            }),
            supports_client_introduction_ack: Some(true),
            ..Default::default()
        };
        if let Err(e) = self
            .encrypt_and_send(&Self::bwu_frame(
                EventType::UpgradePathAvailable,
                Some(info),
                None,
            ))
            .await
        {
            drop(guard);
            if self.state.state != State::Finished {
                self.cleanup_partial_files();
            }
            return Err(e);
        }

        // The phone must enable its radio, join our network and get DHCP —
        // allow generously, while keeping the BLE channel and UI actions read.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        let mut rx_closed = false;
        let mut tcp = loop {
            enum HotspotEv {
                Accepted(Result<(tokio::net::TcpStream, std::net::SocketAddr), std::io::Error>),
                UiAction(ChannelAction),
                Frame(Result<Vec<u8>, anyhow::Error>),
                Timeout,
                None,
            }
            let ev = tokio::select! {
                accepted = listener.accept() => HotspotEv::Accepted(accepted),
                msg = self.receiver.recv(), if !rx_closed => match msg {
                    Ok(cm)
                        if cm.id == self.state.id
                            && cm.direction != ChannelDirection::LibToFront =>
                    {
                        match cm.action {
                            Some(action) => HotspotEv::UiAction(action),
                            None => HotspotEv::None,
                        }
                    }
                    Ok(_) => HotspotEv::None,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => HotspotEv::None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        rx_closed = true;
                        HotspotEv::None
                    }
                },
                frame = read_frame_resumable(&mut self.socket, &mut self.rx_buf) => HotspotEv::Frame(frame),
                _ = tokio::time::sleep_until(deadline) => HotspotEv::Timeout,
            };
            match ev {
                HotspotEv::Accepted(Ok((s, peer))) => {
                    info!("BWU: sender joined our hotspot and connected from {peer}");
                    break s;
                }
                HotspotEv::Accepted(Err(e)) => {
                    warn!("BWU: accept on the hotspot failed ({e}); staying on BLE");
                    drop(guard);
                    self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
                    self.schedule_bwu_retry();
                    return Ok(());
                }
                HotspotEv::UiAction(action) => {
                    if let Err(e) = self.handle_ui_action(&action).await {
                        drop(guard);
                        return Err(e);
                    }
                }
                HotspotEv::Frame(raw) => {
                    let offline = match raw {
                        Ok(data) => match self.decode_encrypted_offline_frame(&data).await {
                            Ok(f) => f,
                            Err(e) => {
                                drop(guard);
                                if self.state.state != State::Finished {
                                    self.cleanup_partial_files();
                                }
                                return Err(e);
                            }
                        },
                        Err(e) => {
                            drop(guard);
                            if self.state.state != State::Finished {
                                self.cleanup_partial_files();
                            }
                            return Err(e);
                        }
                    };
                    let is_upgrade_failure = offline
                        .v1
                        .as_ref()
                        .filter(|v| {
                            v.r#type()
                                == location_nearby_connections::v1_frame::FrameType::BandwidthUpgradeNegotiation
                        })
                        .and_then(|v| v.bandwidth_upgrade_negotiation.as_ref())
                        .map(|b| b.event_type() == EventType::UpgradeFailure)
                        .unwrap_or(false);
                    if is_upgrade_failure {
                        warn!("BWU: sender couldn't join our hotspot (UPGRADE_FAILURE); staying on BLE");
                        drop(guard);
                        self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
                        self.schedule_bwu_retry();
                        return Ok(());
                    }
                    if let Err(e) = self.process_offline_frame(offline).await {
                        drop(guard);
                        if self.state.state != State::Finished {
                            self.cleanup_partial_files();
                        }
                        return Err(e);
                    }
                }
                HotspotEv::Timeout => {
                    warn!("BWU: sender never joined our hotspot; staying on BLE");
                    drop(guard);
                    self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
                    self.schedule_bwu_retry();
                    return Ok(());
                }
                HotspotEv::None => {}
            }
        };

        // Plaintext CLIENT_INTRODUCTION → CLIENT_INTRODUCTION_ACK on the new socket.
        let intro = match tokio::time::timeout(Duration::from_secs(5), read_frame_from(&mut tcp))
            .await
        {
            Ok(Ok(data)) => data,
            Ok(Err(e)) => {
                warn!("BWU: hotspot TCP closed before CLIENT_INTRODUCTION ({e}); staying on BLE");
                drop(guard);
                self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
                self.schedule_bwu_retry();
                return Ok(());
            }
            Err(_) => {
                warn!("BWU: timed out waiting for CLIENT_INTRODUCTION on hotspot TCP; staying on BLE");
                drop(guard);
                self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
                self.schedule_bwu_retry();
                return Ok(());
            }
        };
        if let Ok(f) = OfflineFrame::decode(&*intro) {
            debug!(
                "BWU: hotspot intro frame type={:?}",
                f.v1.as_ref().map(|v| v.r#type())
            );
        }
        if let Err(e) = send_frame_on(&mut tcp, &Self::bwu_ack_frame().encode_to_vec()).await {
            warn!("BWU: failed sending CLIENT_INTRODUCTION_ACK on hotspot TCP ({e}); staying on BLE");
            drop(guard);
            self.bwu_try_hotspot = crate::utils::listen_ipv4().is_none();
            self.schedule_bwu_retry();
            return Ok(());
        }

        crate::hdl::outbound::configure_tcp_socket(&tcp);
        // Drain the BLE channel completely, then close & swap.
        let drained = self.drain_prior_channel().await?;
        self.close_prior_channel().await;

        self.hotspot_guard = Some(guard);
        self.rx_buf.clear();
        self.socket = crate::hdl::MigratableStream::Tcp(tcp);
        info!("BWU: upgraded to our hosted hotspot; payload continues over TCP");
        // Announce ourselves on the new channel (both sides restart keep-alives
        // after a channel switch); also un-sticks a sender waiting to see the
        // receiver's traffic before resuming the payload.
        let _ = self.send_keepalive(false).await;
        for frame in drained {
            if let Err(e) = self.process_offline_frame(frame).await {
                if self.state.state != State::Finished {
                    self.cleanup_partial_files();
                }
                return Err(e);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod read_frame_tests {
    use tokio::io::AsyncWriteExt;

    use super::read_frame_resumable;

    #[tokio::test]
    async fn a_cancelled_read_resumes_the_same_frame() {
        let (mut tx, mut rx) = tokio::io::duplex(64);
        let mut buf = Vec::new();

        // Half a header, then give up waiting.
        tx.write_all(&[0, 0]).await.unwrap();
        let timed_out = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            read_frame_resumable(&mut rx, &mut buf),
        )
        .await;
        assert!(timed_out.is_err());

        // Rest of the header and half the body, give up again.
        tx.write_all(&[0, 5, b'h', b'e']).await.unwrap();
        let timed_out = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            read_frame_resumable(&mut rx, &mut buf),
        )
        .await;
        assert!(timed_out.is_err());

        // The rest, with the next frame right behind it.
        tx.write_all(b"llo\x00\x00\x00\x02ok").await.unwrap();
        assert_eq!(
            read_frame_resumable(&mut rx, &mut buf).await.unwrap(),
            b"hello"
        );
        // Nothing of the next frame was swallowed.
        assert!(buf.is_empty());
        assert_eq!(
            read_frame_resumable(&mut rx, &mut buf).await.unwrap(),
            b"ok"
        );

        drop(tx);
        assert!(read_frame_resumable(&mut rx, &mut buf).await.is_err());
    }

    #[tokio::test]
    async fn inbound_receiving_files_aborts_on_stall_timeout() {
        use tokio::net::TcpListener;
        use tokio::sync::broadcast;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _silent_peer = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (srv, _) = listener.accept().await.unwrap();

        let (tx, _rx) = broadcast::channel(16);
        let mut ir = super::InboundRequest::new(srv, "stall-test".into(), tx);
        ir.state.state = crate::hdl::State::ReceivingFiles;
        ir.receive_stall_timeout = std::time::Duration::from_millis(120);

        let res = tokio::time::timeout(std::time::Duration::from_secs(2), ir.handle())
            .await
            .expect("stalled ReceivingFiles must not hang forever");
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("stalled"));
    }

    #[tokio::test]
    async fn inbound_handles_combined_data_and_last_chunk_flag() {
        use tokio::net::TcpListener;
        use tokio::sync::broadcast;
        use crate::location_nearby_connections::{
            offline_frame, payload_transfer_frame::{payload_header, PacketType, PayloadChunk, PayloadHeader},
            v1_frame, OfflineFrame, PayloadTransferFrame, V1Frame,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _peer = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (srv, _) = listener.accept().await.unwrap();

        let tmp_file = std::env::temp_dir().join(format!(
            "rqs_combined_last_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        let file = std::fs::File::create(&tmp_file).unwrap();

        let (tx, _rx) = broadcast::channel(16);
        let mut ir = super::InboundRequest::new(srv, "combined-last".into(), tx);
        ir.plaintext_channel = true;
        ir.state.state = crate::hdl::State::ReceivingFiles;
        ir.state.transferred_files.insert(
            777,
            crate::hdl::info::InternalFileInfo {
                payload_id: 777,
                file_url: tmp_file.clone(),
                bytes_transferred: 0,
                total_size: 5,
                file: Some(file),
            },
        );

        let frame = OfflineFrame {
            version: Some(offline_frame::Version::V1.into()),
            v1: Some(V1Frame {
                r#type: Some(v1_frame::FrameType::PayloadTransfer.into()),
                payload_transfer: Some(PayloadTransferFrame {
                    packet_type: Some(PacketType::Data.into()),
                    payload_header: Some(PayloadHeader {
                        id: Some(777),
                        r#type: Some(payload_header::PayloadType::File.into()),
                        total_size: Some(5),
                        ..Default::default()
                    }),
                    payload_chunk: Some(PayloadChunk {
                        offset: Some(0),
                        flags: Some(1), // BOTH non-empty body AND lastChunk flag!
                        body: Some(b"hello".to_vec()),
                        index: Some(0),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        let res = ir.process_offline_frame(frame).await;
        assert!(res.is_err()); // NotAnError signals normal completion
        assert_eq!(ir.state.state, crate::hdl::State::Finished);
        assert_eq!(std::fs::read(&tmp_file).unwrap(), b"hello");
        drop(ir);
        assert!(
            tmp_file.exists(),
            "completed file must remain on disk after InboundRequest is dropped"
        );
        let _ = std::fs::remove_file(&tmp_file);
    }

    #[tokio::test]
    async fn inbound_cleans_up_partial_file_on_stall_timeout() {
        use std::io::Write;
        use tokio::net::TcpListener;
        use tokio::sync::broadcast;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _silent_peer = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (srv, _) = listener.accept().await.unwrap();

        let partial_file = std::env::temp_dir().join(format!(
            "rqs_partial_stall_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        let mut f = std::fs::File::create(&partial_file).unwrap();
        f.write_all(&[0xAB; 512]).unwrap();

        let (tx, _rx) = broadcast::channel(16);
        let mut ir = super::InboundRequest::new(srv, "stall-cleanup".into(), tx);
        ir.state.state = crate::hdl::State::ReceivingFiles;
        ir.receive_stall_timeout = std::time::Duration::from_millis(80);
        ir.state.transferred_files.insert(
            901,
            crate::hdl::info::InternalFileInfo {
                payload_id: 901,
                file_url: partial_file.clone(),
                bytes_transferred: 512,
                total_size: 100_000,
                file: Some(f),
            },
        );

        let res = tokio::time::timeout(std::time::Duration::from_secs(2), ir.handle())
            .await
            .expect("stalled ReceivingFiles must not hang");
        assert!(res.is_err());
        assert!(
            !partial_file.exists(),
            "incomplete partial file must be removed on stall timeout"
        );
        assert!(ir.state.transferred_files.is_empty());
    }

    #[tokio::test]
    async fn inbound_cleans_up_partial_file_on_cancel_and_preserves_completed_and_unopened() {
        use std::io::Write;
        use tokio::net::TcpListener;
        use tokio::sync::broadcast;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _peer = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (srv, _) = listener.accept().await.unwrap();

        let completed_file = std::env::temp_dir().join(format!(
            "rqs_done_keep_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::write(&completed_file, b"complete-file-1").unwrap();

        let partial_file = std::env::temp_dir().join(format!(
            "rqs_partial_cancel_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        let mut f = std::fs::File::create(&partial_file).unwrap();
        f.write_all(b"half-written").unwrap();

        let unopened_existing = std::env::temp_dir().join(format!(
            "rqs_unopened_keep_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::write(&unopened_existing, b"must-not-delete").unwrap();

        let (tx, _rx) = broadcast::channel(16);
        let mut ir = super::InboundRequest::new(srv, "cancel-cleanup".into(), tx.clone());
        ir.plaintext_channel = true;
        ir.state.state = crate::hdl::State::ReceivingFiles;
        ir.state.transferred_files.insert(
            902,
            crate::hdl::info::InternalFileInfo {
                payload_id: 902,
                file_url: partial_file.clone(),
                bytes_transferred: 12,
                total_size: 50_000,
                file: Some(f),
            },
        );
        ir.state.transferred_files.insert(
            903,
            crate::hdl::info::InternalFileInfo {
                payload_id: 903,
                file_url: unopened_existing.clone(),
                bytes_transferred: 0,
                total_size: 1000,
                file: None,
            },
        );

        let _ = tx.send(crate::channel::ChannelMessage {
            id: "cancel-cleanup".into(),
            direction: crate::channel::ChannelDirection::FrontToLib,
            action: Some(crate::channel::ChannelAction::CancelTransfer),
            ..Default::default()
        });

        let res = ir.handle().await;
        assert!(res.is_err());
        assert_eq!(ir.state.state, crate::hdl::State::Cancelled);
        assert!(
            !partial_file.exists(),
            "incomplete partial file must be removed on UI cancel"
        );
        assert!(
            completed_file.exists(),
            "previously completed file must not be touched"
        );
        assert!(
            unopened_existing.exists(),
            "file entry with file=None (never created by session) must not be deleted"
        );

        let _ = std::fs::remove_file(&completed_file);
        let _ = std::fs::remove_file(&unopened_existing);
    }

    #[tokio::test]
    async fn inbound_cleans_up_partial_file_on_control_cancel_disconnect_and_drop() {
        use tokio::net::TcpListener;
        use tokio::sync::broadcast;

        use crate::location_nearby_connections::payload_transfer_frame::control_message::EventType as CtrlEvent;
        use crate::location_nearby_connections::payload_transfer_frame::{ControlMessage, PacketType};
        use crate::location_nearby_connections::{
            offline_frame, v1_frame, DisconnectionFrame, OfflineFrame, PayloadTransferFrame, V1Frame,
        };

        // 1. Peer PAYLOAD_CANCELED control frame
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _peer1 = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (srv1, _) = listener.accept().await.unwrap();

        let p1 = std::env::temp_dir().join(format!(
            "rqs_partial_ctrl_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        let f1 = std::fs::File::create(&p1).unwrap();
        let (tx1, _rx1) = broadcast::channel(16);
        let mut ir1 = super::InboundRequest::new(srv1, "ctrl-cancel".into(), tx1);
        ir1.plaintext_channel = true;
        ir1.state.state = crate::hdl::State::ReceivingFiles;
        ir1.state.transferred_files.insert(
            1,
            crate::hdl::info::InternalFileInfo {
                payload_id: 1,
                file_url: p1.clone(),
                bytes_transferred: 0,
                total_size: 4096,
                file: Some(f1),
            },
        );

        let ctrl_cancel = OfflineFrame {
            version: Some(offline_frame::Version::V1.into()),
            v1: Some(V1Frame {
                r#type: Some(v1_frame::FrameType::PayloadTransfer.into()),
                payload_transfer: Some(PayloadTransferFrame {
                    packet_type: Some(PacketType::Control.into()),
                    control_message: Some(ControlMessage {
                        event: Some(CtrlEvent::PayloadCanceled.into()),
                        offset: Some(0),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        let res1 = ir1.process_offline_frame(ctrl_cancel).await;
        assert!(res1.is_err());
        assert_eq!(ir1.state.state, crate::hdl::State::Cancelled);
        assert!(!p1.exists(), "partial file must be removed on PAYLOAD_CANCELED");

        // 2. Peer DISCONNECTION frame mid-file
        let _peer2 = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (srv2, _) = listener.accept().await.unwrap();
        let p2 = std::env::temp_dir().join(format!(
            "rqs_partial_disc_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        let f2 = std::fs::File::create(&p2).unwrap();
        let (tx2, _rx2) = broadcast::channel(16);
        let mut ir2 = super::InboundRequest::new(srv2, "disc-clean".into(), tx2);
        ir2.plaintext_channel = true;
        ir2.state.state = crate::hdl::State::ReceivingFiles;
        ir2.state.transferred_files.insert(
            2,
            crate::hdl::info::InternalFileInfo {
                payload_id: 2,
                file_url: p2.clone(),
                bytes_transferred: 0,
                total_size: 4096,
                file: Some(f2),
            },
        );
        let disc = OfflineFrame {
            version: Some(offline_frame::Version::V1.into()),
            v1: Some(V1Frame {
                r#type: Some(v1_frame::FrameType::Disconnection.into()),
                disconnection: Some(DisconnectionFrame::default()),
                ..Default::default()
            }),
        };
        let res2 = ir2.process_offline_frame(disc).await;
        assert!(res2.is_err());
        assert!(!p2.exists(), "partial file must be removed on DISCONNECTION");

        // 3. Drop while still ReceivingFiles after accept_transfer created the file
        let _peer3 = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (srv3, _) = listener.accept().await.unwrap();
        let p3 = std::env::temp_dir().join(format!(
            "rqs_partial_drop_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        let (tx3, _rx3) = broadcast::channel(16);
        {
            let mut ir3 = super::InboundRequest::new(srv3, "drop-clean".into(), tx3);
            ir3.plaintext_channel = true;
            ir3.state.state = crate::hdl::State::WaitingForUserConsent;
            ir3.state.transferred_files.insert(
                3,
                crate::hdl::info::InternalFileInfo {
                    payload_id: 3,
                    file_url: p3.clone(),
                    bytes_transferred: 0,
                    total_size: 4096,
                    file: None,
                },
            );
            ir3.accept_transfer().await.unwrap();
            assert!(p3.exists(), "accept_transfer must have created the file on disk");
        }
        assert!(!p3.exists(), "partial file must be removed on Drop");
    }
}
