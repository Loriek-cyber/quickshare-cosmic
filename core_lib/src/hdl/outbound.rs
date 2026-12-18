use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use anyhow::anyhow;
use bytes::Bytes;
#[cfg(test)]
use hmac::{Hmac, Mac};
#[cfg(test)]
use libaes::{AES_256_KEY_LEN, Cipher};
use p256::ecdh::diffie_hellman;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use prost::Message;
use rand::Rng;
use sha2::{Digest, Sha256, Sha512};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast::{Receiver, Sender};

use super::info::{InternalFileInfo, TransferMetadata};
use super::{InnerState, State};
use crate::channel::{ChannelAction, ChannelDirection, ChannelMessage, TransferType};
use crate::location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::Medium;
use crate::location_nearby_connections::connection_response_frame::ResponseStatus;
use crate::location_nearby_connections::payload_transfer_frame::{
    PacketType, PayloadChunk, PayloadHeader, payload_header,
};
use crate::location_nearby_connections::{KeepAliveFrame, OfflineFrame, PayloadTransferFrame};
use crate::securegcm::ukey2_alert::AlertType;
use crate::securegcm::ukey2_client_init::CipherCommitment;
#[cfg(test)]
use crate::securegcm::{GcmMetadata, Type};
use crate::securegcm::{
    DeviceToDeviceMessage, Ukey2Alert, Ukey2ClientFinished, Ukey2ClientInit,
    Ukey2HandshakeCipher, Ukey2Message, Ukey2ServerInit, ukey2_message,
};
#[cfg(test)]
use crate::securemessage::{EncScheme, Header, SigScheme};
use crate::securemessage::{
    EcP256PublicKey, GenericPublicKey, HeaderAndBody, PublicKeyType, SecureMessage,
};
use crate::sharing_nearby::{
    FileMetadata, IntroductionFrame, file_metadata, paired_key_result_frame,
};
use crate::utils::{
    DeviceType, RemoteDeviceInfo, encode_point, gen_ecdsa_keypair, gen_random, hkdf_extract_expand,
    p256_public_key, stream_read_exact, to_four_digit_string,
};
use crate::{DEVICE_NAME, location_nearby_connections, sharing_nearby};

#[cfg(test)]
type HmacSha256 = Hmac<Sha256>;

const SANE_FRAME_LENGTH: i32 = 5 * 1024 * 1024;
const SANITY_DURATION: Duration = Duration::from_micros(10);

/// Classifies a transport as low-bandwidth (BLE) or not, and lets a BLE link be
/// swapped to a fresh TCP socket during a Wi-Fi bandwidth upgrade. `TcpStream`
/// (the Wi-Fi send path) is never low-bandwidth and never swaps.
pub(crate) trait WifiUpgradable {
    fn is_low_bandwidth(&self) -> bool;
    /// Replace the underlying transport with `tcp`; returns false if unsupported.
    fn upgrade_to_tcp(&mut self, tcp: TcpStream) -> bool;
    /// Bytes written but not yet acknowledged by the peer's TCP stack, when
    /// the transport can tell (TCP on Linux); None otherwise.
    fn unsent_bytes(&self) -> Option<usize> {
        None
    }
    /// Abortively tear down the transport (e.g. TCP SO_LINGER=0 RST) on transfer
    /// error/cancellation so the OS immediately discards buffered unsent data
    /// instead of flooding Wi-Fi with unacked retransmissions.
    fn abort_transport(&self) {}
}

/// Bytes in a TCP socket's send queue not yet ACKed by the peer (TIOCOUTQ).
#[cfg(target_os = "linux")]
pub(crate) fn tcp_unsent_bytes(tcp: &TcpStream) -> Option<usize> {
    use std::os::fd::AsRawFd;
    let mut n: libc::c_int = 0;
    // SAFETY: TIOCOUTQ writes one c_int into `n`; the fd is valid for the
    // lifetime of `tcp`.
    let rc = unsafe { libc::ioctl(tcp.as_raw_fd(), libc::TIOCOUTQ, &mut n) };
    (rc == 0 && n >= 0).then_some(n as usize)
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn tcp_unsent_bytes(_tcp: &TcpStream) -> Option<usize> {
    None
}

/// Configure TCP socket options for high-throughput Nearby Connections transfers
/// (`TCP_NODELAY` and `SO_KEEPALIVE`). Intentionally leaves `SO_SNDBUF` and
/// `SO_RCVBUF` unlocked so the Linux kernel's TCP dynamic buffer autotuning
/// scales the window to match the link's Bandwidth-Delay Product (BDP).
#[cfg(target_os = "linux")]
pub(crate) fn configure_tcp_socket(tcp: &TcpStream) {
    use std::os::fd::AsRawFd;
    let _ = tcp.set_nodelay(true);
    let fd = tcp.as_raw_fd();
    let one: libc::c_int = 1;
    // SAFETY: Valid fd for the lifetime of `tcp`, passing a properly initialized
    // `c_int` of matching size.
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_KEEPALIVE,
            (&one as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn configure_tcp_socket(tcp: &TcpStream) {
    let _ = tcp.set_nodelay(true);
}

/// Set SO_LINGER(on=1, linger=0) so dropping a failed TCP socket sends RST and
/// drops any unsent kernel send-buffer bytes immediately instead of retrying
/// over a broken Wi-Fi link.
#[cfg(target_os = "linux")]
pub(crate) fn abort_tcp_socket(tcp: &TcpStream) {
    use std::os::fd::AsRawFd;
    let linger = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: Valid fd for the lifetime of `tcp`, passing a properly initialized
    // `libc::linger` struct of matching size.
    unsafe {
        libc::setsockopt(
            tcp.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_LINGER,
            (&linger as *const libc::linger).cast(),
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        );
    }
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn abort_tcp_socket(_tcp: &TcpStream) {}

impl WifiUpgradable for TcpStream {
    fn is_low_bandwidth(&self) -> bool {
        false
    }
    fn upgrade_to_tcp(&mut self, _tcp: TcpStream) -> bool {
        false
    }
    fn unsent_bytes(&self) -> Option<usize> {
        tcp_unsent_bytes(self)
    }
    fn abort_transport(&self) {
        abort_tcp_socket(self);
    }
}

/// Read one plaintext `[u32 len][frame]` message (the new TCP channel during a
/// bandwidth upgrade, before encryption resumes).
async fn read_plain_frame<R: tokio::io::AsyncRead + Unpin>(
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

/// Write one plaintext `[u32 len][frame]` message.
async fn send_plain_frame<W: AsyncWrite + Unpin>(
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

/// Largest payload we'll attempt over a pure-BLE link when no Wi-Fi upgrade
/// happened. Above this the phone gives up, so we fail fast with guidance.
const BLE_SEND_MAX_BYTES: i64 = 1024 * 1024;
/// How long to wait, after consent, for the phone (advertiser) to offer a Wi-Fi
/// upgrade path before falling back to sending over BLE. When it comes, the
/// offer arrives within a few hundred ms, so this only bounds the give-up time.
const BWU_OFFER_TIMEOUT: Duration = Duration::from_secs(6);
/// How long to wait for the phone's retry offer after declining its first
/// Wi-Fi Direct/hotspot offer in favour of a possible WIFI_LAN one (Nearby's
/// BWU manager retries a failed upgrade after a short backoff).
const BWU_RETRY_WAIT: Duration = Duration::from_secs(15);
/// A single chunk write that blocks this long means the peer stopped reading;
/// abort cleanly instead of hanging the transfer (and the UI).
const CHUNK_WRITE_TIMEOUT: Duration = Duration::from_secs(20);
/// Payload chunk size over a pure-BLE link. Each file chunk becomes one
/// length-prefixed frame on the L2CAP socket; a frame larger than the BLE MTU
/// (~4 KB here) is never delivered/parsed by the phone — it accepts the
/// transfer, waits for bytes that never arrive, then fails with "Can't
/// transfer files". Keeping each chunk comfortably under the MTU (leaving room
/// for the socket tag, protobuf and encryption overhead) lets big files stream
/// over pure Bluetooth as a sequence of small frames, the way the protocol
/// intends. Over a high-bandwidth (Wi-Fi/TCP) link we use a big buffer instead.
const BLE_PAYLOAD_CHUNK: usize = 3 * 1024;
/// 64 KiB matches Google Nearby Connections / Android / Windows over Wi-Fi;
/// larger 512 KiB chunks force stop-and-wait decryption stalls on Android.
const WIFI_PAYLOAD_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub enum OutboundPayload {
    Files(Vec<String>),
}

#[derive(Debug)]
pub struct OutboundRequest<S = TcpStream> {
    endpoint_id: [u8; 4],
    socket: Option<S>,
    /// Cancel-safe partial-frame receive buffer (used by `read_frame_resumable`).
    rx_buf: Vec<u8>,
    pub state: InnerState,
    sender: Sender<ChannelMessage>,
    receiver: Receiver<ChannelMessage>,
    payload: OutboundPayload,
    /// Mediums advertised to the peer in the ConnectionRequest. Defaults to
    /// Wi-Fi-LAN (the mDNS/TCP send path); a BLE send sets `[Ble, WifiLan]` so
    /// the phone knows the link is BLE and may offer a Wi-Fi upgrade.
    mediums: Vec<i32>,
    /// A BandwidthUpgradeNegotiation frame that arrived while the state machine
    /// was mid-handshake; consumed by the upgrade wait after consent.
    pending_bwu: Option<OfflineFrame>,
    /// The peer's OS as reported in its ConnectionResponse. Windows receivers
    /// require the payload over a bandwidth-upgraded channel even when the
    /// initial connection is already TCP, so the upgrade wait runs for them.
    peer_os: Option<i32>,
    /// Set once a Wi-Fi Direct/hotspot offer has been declined to nudge the
    /// phone into re-evaluating (the LAN-preference dance in
    /// [`Self::try_wifi_upgrade_client`]); the next offer is taken as-is.
    bwu_declined_direct: bool,
    /// Keeps a hotspot we host for a bandwidth upgrade alive for the length of
    /// the transfer; torn down (and Wi-Fi restored) on drop.
    #[cfg(all(feature = "experimental", target_os = "linux"))]
    hotspot_guard: Option<crate::hdl::HotspotGuard>,
    /// Keeps our membership of a phone-hosted Wi-Fi Direct group/hotspot alive
    /// for the length of the transfer; leaves it (and restores Wi-Fi) on drop.
    #[cfg(all(feature = "experimental", target_os = "linux"))]
    join_guard: Option<crate::hdl::JoinGuard>,
    /// The upgrade offer we're answering asked for an unencrypted new channel
    /// (UpgradePathInfo.supports_disabling_encryption).
    bwu_offer_disables_encryption: bool,
    /// Whether the peer's UPGRADE_PATH_AVAILABLE advertised
    /// `supports_client_introduction_ack = true`.
    bwu_wants_client_intro_ack: bool,
    /// After such an upgrade the new channel carries plain OfflineFrames: the
    /// phone turns UKEY2 framing off on its WPA2 hotspot whatever we answer
    /// ("ignoring wire CLIENT_INTRODUCTION.supportsDisablingEncryption=false
    /// ... using true"), so we must match or it discards every frame.
    plaintext_channel: bool,
    /// Last time a file-progress `ChannelMessage` was broadcast, throttling
    /// UI updates to ~20 Hz instead of broadcasting + sleeping on every chunk.
    last_progress_emit: Option<tokio::time::Instant>,
    /// Test-only override for the post-send peer-close grace window.
    #[cfg(test)]
    close_grace_override: Option<Duration>,
}

#[allow(private_bounds)]
impl<S: AsyncRead + AsyncWrite + Unpin + WifiUpgradable> OutboundRequest<S> {
    #[allow(dead_code)]
    pub fn new(
        endpoint_id: [u8; 4],
        socket: S,
        id: String,
        sender: Sender<ChannelMessage>,
        payload: OutboundPayload,
        rdi: RemoteDeviceInfo,
    ) -> Self {
        let receiver = sender.subscribe();
        Self::new_with_receiver(endpoint_id, socket, id, sender, receiver, payload, rdi)
    }

    pub fn new_with_receiver(
        endpoint_id: [u8; 4],
        socket: S,
        id: String,
        sender: Sender<ChannelMessage>,
        receiver: Receiver<ChannelMessage>,
        payload: OutboundPayload,
        rdi: RemoteDeviceInfo,
    ) -> Self {
        let OutboundPayload::Files(files) = &payload;

        Self {
            endpoint_id,
            socket: Some(socket),
            rx_buf: Vec::new(),
            state: InnerState {
                id,
                server_seq: 0,
                client_seq: 0,
                state: State::Initial,
                encryption_done: false,
                transfer_metadata: Some(TransferMetadata {
                    id: Default::default(),
                    source: Some(rdi),
                    files: Some(files.to_vec()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            sender,
            receiver,
            payload,
            mediums: vec![Medium::WifiLan.into()],
            pending_bwu: None,
            peer_os: None,
            bwu_declined_direct: false,
            #[cfg(all(feature = "experimental", target_os = "linux"))]
            hotspot_guard: None,
            #[cfg(all(feature = "experimental", target_os = "linux"))]
            join_guard: None,
            bwu_offer_disables_encryption: false,
            bwu_wants_client_intro_ack: false,
            plaintext_channel: false,
            last_progress_emit: None,
            #[cfg(test)]
            close_grace_override: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_close_grace(&mut self, grace: Duration) {
        self.close_grace_override = Some(grace);
    }

    #[cfg(test)]
    pub(crate) fn set_plaintext_for_test(&mut self, peer_os: Option<i32>) {
        self.plaintext_channel = true;
        self.peer_os = peer_os;
    }

    /// Override the mediums advertised in the ConnectionRequest. Call before
    /// [`Self::send_connection_request`]. Used by the BLE send path.
    pub fn set_mediums(&mut self, mediums: Vec<i32>) {
        self.mediums = mediums;
    }

    /// Abortively tear down the underlying TCP socket (SO_LINGER=0) when an
    /// outbound transfer fails or is cancelled so buffered kernel data is
    /// discarded immediately rather than retransmitted over Wi-Fi.
    pub fn abort_transport(&self) {
        if let Some(ref s) = self.socket {
            s.abort_transport();
        }
    }

    fn sock(&self) -> Result<&S, anyhow::Error> {
        self.socket.as_ref().ok_or_else(|| anyhow!("socket closed"))
    }

    fn sock_mut(&mut self) -> Result<&mut S, anyhow::Error> {
        self.socket.as_mut().ok_or_else(|| anyhow!("socket closed"))
    }

    async fn read_frame(&mut self) -> Result<Vec<u8>, anyhow::Error> {
        let socket = self.socket.as_mut().ok_or_else(|| anyhow!("socket closed"))?;
        crate::utils::read_frame_resumable(socket, &mut self.rx_buf, SANE_FRAME_LENGTH as usize)
            .await
    }

    pub async fn handle(&mut self) -> Result<(), anyhow::Error> {
        let socket = self.socket.as_mut().ok_or_else(|| anyhow!("socket closed"))?;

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
                            debug!("outbound: got: {:?}", channel_msg);
                            match action {
                                ChannelAction::CancelTransfer => {
                                    self.update_state(
                                        |e| {
                                            e.state = State::Cancelled;
                                        },
                                        true,
                                    ).await;
                                    let _ = tokio::time::timeout(
                                        Duration::from_secs(1),
                                        self.disconnection(),
                                    ).await;
                                    self.abort_transport();
                                    return Err(anyhow!(crate::errors::AppError::NotAnError));
                                },
                                _ => {}
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        return Err(anyhow!("outbound: broadcast channel closed"));
                    }
                }
            },
            frame = crate::utils::read_frame_resumable(socket, &mut self.rx_buf, SANE_FRAME_LENGTH as usize) => {
                let frame_data = frame?;
                self._handle(frame_data).await?;
            }
        }

        Ok(())
    }

    pub async fn _handle(&mut self, frame_data: Vec<u8>) -> Result<(), anyhow::Error> {
        let current_state = &self.state;
        // Now determine what will be the request type based on current state
        match current_state.state {
            State::SentUkeyClientInit => {
                debug!("Handling State::SentUkeyClientInit frame");
                let msg = Ukey2Message::decode(&*frame_data)?;
                self.update_state(
                    |e| {
                        e.server_init_data = Some(frame_data);
                    },
                    false,
                )
                .await;
                self.process_ukey2_server_init(&msg).await?;

                // Advance current state
                self.update_state(
                    |e: &mut InnerState| {
                        e.state = State::SentUkeyClientFinish;
                        e.encryption_done = true;
                    },
                    false,
                )
                .await;
            }
            State::SentUkeyClientFinish => {
                debug!("Handling State::SentUkeyClientFinish frame");
                let frame = location_nearby_connections::OfflineFrame::decode(&*frame_data)?;
                self.process_connection_response(&frame).await?;

                // Advance current state
                self.update_state(
                    |e: &mut InnerState| {
                        e.state = State::SentPairedKeyEncryption;
                        e.server_init_data = Some(frame_data);
                        e.encryption_done = true;
                    },
                    false,
                )
                .await;
            }
            _ => {
                if self.plaintext_channel {
                    debug!("Handling plaintext OfflineFrame");
                    let offline = OfflineFrame::decode(&*frame_data)?;
                    self.process_offline_frame(&offline).await?;
                } else {
                    debug!("Handling SecureMessage frame");
                    let smsg = SecureMessage::decode(&*frame_data)?;
                    self.decrypt_and_process_secure_message(&smsg).await?;
                }
            }
        }

        Ok(())
    }

    pub async fn send_connection_request(&mut self) -> Result<(), anyhow::Error> {
        let device_name = DEVICE_NAME.read().unwrap().clone();
        // Experiment knob for the paired-key-disconnect hunt: `PACKET_SEND_META`
        // = `plain` (no medium_metadata at all), `norole` (metadata without the
        // host-role/auth fields), `linux` (full metadata; only the os_info shim
        // is dropped, see send of the connection response). Unset = default.
        let meta_exp = std::env::var("PACKET_SEND_META")
            .ok()
            .map(|v| v.to_ascii_lowercase());
        #[cfg(all(feature = "experimental", target_os = "linux"))]
        let (supports_5_ghz, supports_6_ghz, sta_channels) = {
            let caps = crate::hdl::wifi_capabilities();
            (caps.supports_5_ghz, caps.supports_6_ghz, caps.sta_channels.clone())
        };
        #[cfg(not(all(feature = "experimental", target_os = "linux")))]
        let (supports_5_ghz, supports_6_ghz, sta_channels): (bool, bool, Vec<i32>) =
            (true, false, Vec::new());

        let available_channels = (!sta_channels.is_empty()).then(|| {
            location_nearby_connections::AvailableChannels {
                channels: sta_channels.clone(),
            }
        });
        let wifi_direct_cli_usable_channels = (!sta_channels.is_empty()).then(|| {
            location_nearby_connections::WifiDirectCliUsableChannels {
                channels: sta_channels.clone(),
            }
        });
        let wifi_lan_usable_channels = (!sta_channels.is_empty()).then(|| {
            location_nearby_connections::WifiLanUsableChannels {
                channels: sta_channels.clone(),
            }
        });
        let wifi_hotspot_sta_usable_channels = (!sta_channels.is_empty()).then(|| {
            location_nearby_connections::WifiHotspotStaUsableChannels {
                channels: sta_channels,
            }
        });

        let medium_metadata = match meta_exp.as_deref() {
            Some("plain") => None,
            Some("norole") => Some(location_nearby_connections::MediumMetadata {
                supports_5_ghz: Some(supports_5_ghz),
                supports_6_ghz: Some(supports_6_ghz),
                ip_address: crate::utils::local_ipv4().map(|ip| ip.to_vec()),
                ap_frequency: Some(-1),
                available_channels,
                wifi_direct_cli_usable_channels,
                wifi_lan_usable_channels,
                wifi_hotspot_sta_usable_channels,
                ..Default::default()
            }),
            _ => Some(location_nearby_connections::MediumMetadata {
                supports_5_ghz: Some(supports_5_ghz),
                supports_6_ghz: Some(supports_6_ghz),
                ip_address: crate::utils::local_ipv4().map(|ip| ip.to_vec()),
                ap_frequency: Some(-1),
                available_channels,
                wifi_direct_cli_usable_channels,
                wifi_lan_usable_channels,
                wifi_hotspot_sta_usable_channels,
                medium_role: Some(location_nearby_connections::MediumRole {
                    support_wifi_direct_group_owner: Some(true),
                    support_wifi_direct_group_client: Some(true),
                    support_wifi_hotspot_host: Some(true),
                    support_wifi_hotspot_client: Some(true),
                    ..Default::default()
                }),
                supported_wifi_direct_auth_types: vec![
                    location_nearby_connections::medium_metadata::WifiDirectAuthType::WifiDirectWithPassword.into(),
                ],
                ..Default::default()
            }),
        };
        let request = location_nearby_connections::OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::ConnectionRequest.into(),
                ),
                connection_request: Some(location_nearby_connections::ConnectionRequestFrame {
                    endpoint_id: Some(String::from_utf8_lossy(&self.endpoint_id).to_string()),
                    endpoint_name: Some(device_name.clone().into()),
                    endpoint_info: Some(
                        RemoteDeviceInfo {
                            name: device_name.clone().into(),
                            device_type: DeviceType::Laptop,
                        }
                        .serialize(),
                    ),
                    mediums: self.mediums.clone(),
                    // Tell the phone how we can carry the upgraded medium: our
                    // LAN address (so it can offer WIFI_LAN for us to connect
                    // to), and that we can HOST a Wi-Fi Direct group / hotspot
                    // ourselves (the dynamic role switch it uses when there is
                    // no shared LAN — the Quick Share for Windows path).
                    medium_metadata,
                    keep_alive_interval_millis: Some(5000),
                    keep_alive_timeout_millis: Some(30000),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        self.send_frame(request.encode_to_vec()).await?;

        Ok(())
    }

    pub async fn send_ukey2_client_init(&mut self) -> Result<(), anyhow::Error> {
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

        let finish_frame = Ukey2Message {
            message_type: Some(ukey2_message::Type::ClientFinish.into()),
            message_data: Some(
                Ukey2ClientFinished {
                    public_key: Some(pkey.encode_to_vec()),
                }
                .encode_to_vec(),
            ),
        };

        let sha512 = Sha512::digest(finish_frame.encode_to_vec());
        let frame = Ukey2Message {
            message_type: Some(ukey2_message::Type::ClientInit.into()),
            message_data: Some(
                Ukey2ClientInit {
                    version: Some(1),
                    random: Some(gen_random(32)),
                    next_protocol: Some(String::from("AES_256_CBC-HMAC_SHA256")),
                    cipher_commitments: vec![CipherCommitment {
                        handshake_cipher: Some(Ukey2HandshakeCipher::P256Sha512.into()),
                        commitment: Some(sha512.to_vec()),
                    }],
                }
                .encode_to_vec(),
            ),
        };

        self.send_frame(frame.encode_to_vec()).await?;

        self.update_state(
            |e| {
                e.state = State::SentUkeyClientInit;
                e.private_key = Some(secret_key);
                e.public_key = Some(public_key);
                e.client_init_msg_data = Some(frame.encode_to_vec());
                e.ukey_client_finish_msg_data = Some(finish_frame.encode_to_vec());
            },
            false,
        )
        .await;

        Ok(())
    }

    async fn process_ukey2_server_init(&mut self, msg: &Ukey2Message) -> Result<(), anyhow::Error> {
        if msg.message_type() != ukey2_message::Type::ServerInit {
            self.send_ukey2_alert(AlertType::BadMessageType).await?;
            return Err(anyhow!(
                "UKey2: message_type({:?}) != ServerInit",
                msg.message_type
            ));
        }

        let server_init = match Ukey2ServerInit::decode(msg.message_data()) {
            Ok(uk2si) => uk2si,
            Err(e) => {
                return Err(anyhow!("UKey2: Ukey2ClientFinished::decode: {}", e));
            }
        };

        if server_init.version() != 1 {
            self.send_ukey2_alert(AlertType::BadVersion).await?;
            return Err(anyhow!("UKey2: server_init.version != 1"));
        }

        if server_init.random().len() != 32 {
            self.send_ukey2_alert(AlertType::BadRandom).await?;
            return Err(anyhow!("UKey2: server_init.random.len != 32"));
        }

        if server_init.handshake_cipher() != Ukey2HandshakeCipher::P256Sha512 {
            self.send_ukey2_alert(AlertType::BadHandshakeCipher).await?;
            return Err(anyhow!("UKey2: handshake_cipher != P256Sha512"));
        }

        let server_public_key = match GenericPublicKey::decode(server_init.public_key()) {
            Ok(spk) => spk,
            Err(e) => {
                return Err(anyhow!("UKey2: GenericPublicKey::decode: {}", e));
            }
        };

        self.finalize_key_exchange(server_public_key).await?;
        self.send_frame(self.state.ukey_client_finish_msg_data.clone().unwrap())
            .await?;

        let frame = location_nearby_connections::OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::ConnectionResponse.into(),
                ),
                connection_response: Some(location_nearby_connections::ConnectionResponseFrame {
                    response: Some(
                        location_nearby_connections::connection_response_frame::ResponseStatus::Accept.into(),
                    ),
                    // Present as WINDOWS: GmsCore's dynamic role switch (the phone
                    // asking US to host the Wi-Fi Direct/hotspot link when there is
                    // no shared LAN) only fires for an Android⇄Windows pair — it has
                    // no rule for LINUX. Same interop shim as Quick Share for
                    // Windows; the protocol is identical from here on.
                    // `PACKET_SEND_META=plain|linux` drops the shim (paired-key
                    // disconnect experiment).
                    os_info: match std::env::var("PACKET_SEND_META")
                        .ok()
                        .map(|v| v.to_ascii_lowercase())
                        .as_deref()
                    {
                        Some("plain") | Some("linux") => None,
                        _ => Some(location_nearby_connections::OsInfo {
                            r#type: Some(
                                location_nearby_connections::os_info::OsType::Windows.into(),
                            ),
                        }),
                    },
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        self.send_frame(frame.encode_to_vec()).await?;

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

        if v1_frame.connection_response.is_none() {
            return Err(anyhow!(format!("Unexpected None connection_response",)));
        }

        // Remember who we're talking to: Windows receivers need the payload
        // over an upgraded channel (see try_wifi_upgrade_client).
        self.peer_os = v1_frame
            .connection_response
            .as_ref()
            .unwrap()
            .os_info
            .as_ref()
            .and_then(|o| o.r#type);
        info!("peer os_info: {:?}", self.peer_os);

        if v1_frame.connection_response.as_ref().unwrap().response() != ResponseStatus::Accept {
            return Err(anyhow!(format!("Connection rejected by third party",)));
        }

        let paired_encryption = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::PairedKeyEncryption.into()),
                paired_key_encryption: Some(sharing_nearby::PairedKeyEncryptionFrame {
                    secret_id_hash: Some(gen_random(6)),
                    signed_data: Some(gen_random(72)),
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
        self.process_offline_frame(&offline).await
    }

    async fn process_offline_frame(&mut self, offline: &OfflineFrame) -> Result<(), anyhow::Error> {
        let v1_frame = offline
            .v1
            .as_ref()
            .ok_or_else(|| anyhow!("Missing required fields"))?;
        debug!(
            "outbound recv offline frame: type={:?} (state={:?})",
            v1_frame.r#type(),
            self.state.state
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
                                info!("outbound: peer sent PAYLOAD_CANCELED");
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
                                warn!("outbound: peer reported PAYLOAD_ERROR");
                                self.abort_transport();
                                return Err(anyhow!("peer reported PAYLOAD_ERROR"));
                            }
                            other => {
                                debug!("outbound: ignoring PayloadTransfer control event {other:?}");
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

                            let inner_frame = sharing_nearby::Frame::decode(buffer.as_slice())?;
                            self.process_transfer_setup(&inner_frame).await?;
                        }
                    }
                    payload_header::PayloadType::File => {
                        error!("Unhandled PayloadType::File: {:?}", header.r#type())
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
                use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;
                use location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::Medium as UpMedium;

                let bwu = v1_frame.bandwidth_upgrade_negotiation.as_ref();
                match bwu.map(|b| b.event_type()) {
                    Some(EventType::UpgradePathAvailable) => {
                        let upi = bwu.and_then(|b| b.upgrade_path_info.as_ref());
                        let is_wifi_lan = upi.map(|u| u.medium()) == Some(UpMedium::WifiLan);
                        let peer_is_windows = self.peer_os
                            == Some(location_nearby_connections::os_info::OsType::Windows as i32);
                        let low_bw = self.sock().map(|s| s.is_low_bandwidth()).unwrap_or(false);

                        // A WIFI_LAN offer is completely non-disruptive (it never touches
                        // Wi-Fi settings) and Android's BwuManager times it out in a few
                        // seconds if we wait until the user taps Accept. Take it immediately!
                        if is_wifi_lan && (low_bw || peer_is_windows) {
                            if let Some(w) = upi.and_then(|u| u.wifi_lan_socket.as_ref()) {
                                let ipb = w.ip_address();
                                if ipb.len() == 4 {
                                    let ip = std::net::Ipv4Addr::new(
                                        ipb[0], ipb[1], ipb[2], ipb[3],
                                    );
                                    let port = w.wifi_port() as u16;
                                    self.bwu_offer_disables_encryption = upi
                                        .and_then(|u| u.supports_disabling_encryption)
                                        == Some(true);
                                    self.bwu_wants_client_intro_ack = upi
                                        .and_then(|u| u.supports_client_introduction_ack)
                                        == Some(true);
                                    info!(
                                        "BWU(send): phone offered WIFI_LAN mid-handshake at {ip}:{port}; upgrading immediately"
                                    );
                                    match tokio::time::timeout(
                                        Duration::from_secs(8),
                                        tokio::net::TcpStream::connect((ip, port)),
                                    )
                                    .await
                                    {
                                        Ok(Ok(tcp)) => {
                                            match self.finish_upgrade_over(tcp).await {
                                                Ok(true) => {}
                                                Ok(false) => {
                                                    self.send_bwu_failure(Some(
                                                        UpMedium::WifiLan.into(),
                                                    ))
                                                    .await;
                                                }
                                                Err(e) => {
                                                    return Err(e);
                                                }
                                            }
                                        }
                                        _ => {
                                            warn!("BWU(send): couldn't reach phone's mid-handshake WIFI_LAN socket {ip}:{port}; reporting UPGRADE_FAILURE");
                                            self.send_bwu_failure(Some(UpMedium::WifiLan.into()))
                                                .await;
                                        }
                                    }
                                    return Ok(());
                                }
                            }
                        }

                        // Disruptive offers (Wi-Fi Direct / Hotspot) wait for user consent.
                        debug!("Stashing a BWU offer that arrived mid-handshake");
                        self.pending_bwu = Some(offline.clone());
                    }
                    Some(EventType::UpgradePathRequest) => {
                        debug!("Stashing a BWU role-switch request that arrived mid-handshake");
                        self.pending_bwu = Some(offline.clone());
                    }
                    Some(EventType::UpgradeFailure) => {
                        debug!("Ignoring mid-handshake BWU UPGRADE_FAILURE (clearing stale pending offer)");
                        self.pending_bwu = None;
                    }
                    Some(EventType::LastWriteToPriorChannel) => {
                        debug!("Answering late LAST_WRITE_TO_PRIOR_CHANNEL");
                        let _ = self
                            .encrypt_and_send(&Self::bwu_frame(
                                EventType::SafeToClosePriorChannel,
                                None,
                                None,
                            ))
                            .await;
                    }
                    other => {
                        debug!("Ignoring mid-handshake BWU frame event={other:?}");
                    }
                }
            }
            location_nearby_connections::v1_frame::FrameType::Disconnection => {
                debug!("outbound: peer sent DISCONNECTION");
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
            "outbound recv sharing frame: type={:?} (state={:?})",
            v1_frame.r#type(),
            self.state.state
        );

        if v1_frame.r#type() == sharing_nearby::v1_frame::FrameType::Cancel {
            info!("Transfer canceled");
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
            State::SentPairedKeyEncryption => {
                debug!("Processing State::SentPairedKeyEncryption");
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
                        e.state = State::SentIntroduction;
                    },
                    true,
                )
                .await;
            }
            State::SentIntroduction => {
                debug!("Processing State::SentIntroduction");
                self.process_consent(v1_frame).await?;
            }
            State::SendingFiles => {}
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

        let paired_result = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::PairedKeyResult.into()),
                paired_key_result: Some(sharing_nearby::PairedKeyResultFrame {
                    status: Some(paired_key_result_frame::Status::Unable.into()),
                    os_type: Some(100), // LINUX
                }),
                ..Default::default()
            }),
        };

        self.send_encrypted_frame(&paired_result).await?;

        Ok(())
    }

    async fn process_paired_key_result(
        &mut self,
        v1_frame: &sharing_nearby::V1Frame,
    ) -> Result<(), anyhow::Error> {
        if v1_frame.paired_key_result.is_none() {
            return Err(anyhow!("Missing required fields"));
        }

        let mut file_metadata: Vec<FileMetadata> = vec![];
        let mut transferred_files: HashMap<i64, InternalFileInfo> = HashMap::new();
        let mut total_to_send = 0;
        // TODO - Handle sending Text
        match &self.payload {
            OutboundPayload::Files(files) => {
                for f in files {
                    let path = Path::new(f);
                    if !path.is_file() {
                        warn!("Path is not a file: {}", f);
                        continue;
                    }

                    let file = match File::open(f) {
                        Ok(_f) => _f,
                        Err(e) => {
                            error!("Failed to open file: {f}: {:?}", e);
                            continue;
                        }
                    };
                    let fmetadata = match file.metadata() {
                        Ok(_fm) => _fm,
                        Err(e) => {
                            error!("Failed to get metadata for: {f}: {:?}", e);
                            continue;
                        }
                    };

                    let ftype = mime_guess::from_path(path)
                        .first_or_octet_stream()
                        .to_string();

                    let meta_type = if ftype.starts_with("image/") {
                        file_metadata::Type::Image
                    } else if ftype.starts_with("video/") {
                        file_metadata::Type::Video
                    } else if ftype.starts_with("audio/") {
                        file_metadata::Type::Audio
                    } else if path.extension().unwrap_or_default() == "apk" {
                        file_metadata::Type::App
                    } else {
                        file_metadata::Type::Unknown
                    };

                    info!("File type to send: {}", ftype);
                    let fname = path
                        .file_name()
                        .ok_or_else(|| anyhow!("Failed to get file_name for {f}"))?;
                    let fmeta = FileMetadata {
                        // Positive non-zero like Google's own implementations generate —
                        // a strict receiver (Windows) may discard payloads with
                        // a non-positive id as invalid.
                        payload_id: Some(rand::rng().random_range(1..=i64::MAX)),
                        name: Some(fname.to_string_lossy().into_owned()),
                        size: Some(fmetadata.size() as i64),
                        mime_type: Some(ftype),
                        r#type: Some(meta_type.into()),
                        // The attachment uuid ("Should be unique across all
                        // attachments"). Receivers key their transfer
                        // bookkeeping on it — Android tolerates its absence,
                        // Windows sits at "Connecting…" without it while the
                        // payload still saves.
                        id: Some(rand::rng().random_range(1..=i64::MAX)),
                        ..Default::default()
                    };
                    info!(
                        "introduction attachment: id={:?} payload_id={:?} name={:?} size={:?} mime={:?}",
                        fmeta.id, fmeta.payload_id, fmeta.name, fmeta.size, fmeta.mime_type
                    );
                    transferred_files.insert(
                        fmeta.payload_id(),
                        InternalFileInfo {
                            payload_id: fmeta.payload_id(),
                            file_url: path.to_path_buf(),
                            bytes_transferred: 0,
                            total_size: fmeta.size(),
                            file: Some(file),
                        },
                    );
                    file_metadata.push(fmeta);
                    total_to_send += fmetadata.size();
                }
            }
        }

        if file_metadata.is_empty() {
            return Err(anyhow!("no readable files to send"));
        }

        self.update_state(
            |e| {
                if let Some(tmd) = e.transfer_metadata.as_mut() {
                    tmd.total_bytes = total_to_send;
                }
                e.transferred_files = transferred_files;
            },
            false,
        )
        .await;

        let introduction = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::Introduction.into()),
                introduction: Some(IntroductionFrame {
                    file_metadata,
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        self.send_encrypted_frame(&introduction).await?;

        // Consent is mutual in the sharing layer: real senders (Android and
        // Windows alike) follow the INTRODUCTION with their own
        // Response(ACCEPT). Android receivers don't miss it, but Windows
        // waits for the sender's accept before leaving "Connecting…" — and
        // reports "Can't complete transfer" without it even after saving the
        // whole payload.
        let sender_accept = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                    status: Some(sharing_nearby::connection_response_frame::Status::Accept.into()),
                }),
                ..Default::default()
            }),
        };
        self.send_encrypted_frame(&sender_accept).await?;

        Ok(())
    }

    /// Build a BandwidthUpgradeNegotiation OfflineFrame.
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

    /// Plaintext CLIENT_INTRODUCTION_ACK, sent over the newly-established
    /// upgrade channel.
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

    /// Decode a raw frame body (after the 4-byte length prefix) into an
    /// `OfflineFrame`, verifying HMAC, AES-256-CBC decrypting, and advancing
    /// `client_seq` unless `plaintext_channel` is active.
    async fn decode_offline_wire_frame(
        &mut self,
        data: &[u8],
    ) -> Result<OfflineFrame, anyhow::Error> {
        if self.plaintext_channel {
            return Ok(OfflineFrame::decode(data)?);
        }

        let smsg = match SecureMessage::decode(data) {
            Ok(m) => m,
            Err(e) => {
                // Not an encrypted frame. Say what it was: a plaintext
                // OfflineFrame here means the peer no longer treats this
                // channel as encrypted (e.g. it is tearing the session down).
                match OfflineFrame::decode(data) {
                    Ok(f) => warn!(
                        "peer sent a PLAINTEXT frame on the encrypted channel ({} bytes): {:?}",
                        data.len(),
                        f
                    ),
                    Err(_) => warn!(
                        "peer sent an undecodable frame ({} bytes): {}",
                        data.len(),
                        hex::encode(&data[..data.len().min(64)])
                    ),
                }
                return Err(e.into());
            }
        };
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
                "seq invalid ({} vs {})",
                d2d_msg.sequence_number(),
                seq
            ));
        }
        Ok(OfflineFrame::decode(d2d_msg.message())?)
    }

    /// Read one encrypted frame from the current channel (cancel-safe via
    /// `self.rx_buf`), decrypt it (advancing client_seq), and return the
    /// OfflineFrame without dispatching to the payload state machine.
    async fn read_encrypted_offline_frame(&mut self) -> Result<OfflineFrame, anyhow::Error> {
        let data = self.read_frame().await?;
        self.decode_offline_wire_frame(&data).await
    }

    /// Notify the peer that a bandwidth upgrade attempt failed so Android's
    /// BwuManager immediately falls back to another upgrade medium instead of
    /// hanging until its internal timeout.
    async fn send_bwu_failure(&mut self, medium: Option<i32>) {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::{
            EventType, UpgradePathInfo,
        };
        let failure = UpgradePathInfo {
            medium,
            ..Default::default()
        };
        let _ = self
            .encrypt_and_send(&Self::bwu_frame(
                EventType::UpgradeFailure,
                Some(failure),
                None,
            ))
            .await;
    }

    /// Replay non-BWU frames that arrived on the prior channel during
    /// `drain_prior_channel` AFTER swapping `self.socket` to the upgraded TCP
    /// link (never before, since dispatching may send replies and writing after
    /// LAST_WRITE is forbidden by Nearby Connections).
    async fn replay_drained_frames(
        &mut self,
        drained: Vec<OfflineFrame>,
    ) -> Result<(), anyhow::Error> {
        for frame in drained {
            Box::pin(self.process_offline_frame(&frame)).await?;
        }
        Ok(())
    }

    /// As the SENDER (the *discoverer*), take the Wi-Fi upgrade the phone (the
    /// *advertiser*) offers: the phone hosts and sends UPGRADE_PATH_AVAILABLE
    /// with its own ip:port; we connect out to it, introduce ourselves, drain the
    /// BLE channel, and swap the socket to TCP. This is the correct role — Google's
    /// bwu_manager drops a discoverer-hosted offer as "ignored by Advertiser", so
    /// we must be the client, not the host. `Ok(true)` if upgraded.
    async fn try_wifi_upgrade_client(&mut self) -> Result<bool, anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::Medium as UpMedium;
        use location_nearby_connections::v1_frame::FrameType;

        let peer_is_windows =
            self.peer_os == Some(location_nearby_connections::os_info::OsType::Windows as i32);
        if !self.sock()?.is_low_bandwidth() && !peer_is_windows {
            return Ok(false); // already on Wi-Fi/TCP and the peer is fine with it.
        }
        if !self.sock()?.is_low_bandwidth() {
            // Windows accepts the transfer but never consumes the payload on
            // the initial connection — it offers an upgraded channel and spins
            // "Connecting…" until the sender joins it. Take the offer.
            info!("BWU(send): peer is Windows; waiting for its upgrade offer");
        }

        // Wait for the phone's move: an UPGRADE_PATH_AVAILABLE (WIFI_LAN — same
        // LAN, we connect to it) or an UPGRADE_PATH_REQUEST (no shared LAN —
        // the phone asks US to host; the Quick Share for Windows path).
        let mut deadline = tokio::time::Instant::now() + BWU_OFFER_TIMEOUT;
        let mut rx_closed = false;
        let (ip, port) = loop {
            let offline = if let Some(stashed) = self.pending_bwu.take() {
                stashed
            } else {
                enum OfferEv {
                    Timeout,
                    Cancel,
                    Frame(Result<Vec<u8>, anyhow::Error>),
                    None,
                }
                let ev = {
                    let sock = self.socket.as_mut().ok_or_else(|| anyhow!("socket closed"))?;
                    tokio::select! {
                        _ = tokio::time::sleep_until(deadline) => OfferEv::Timeout,
                        msg = self.receiver.recv(), if !rx_closed => match msg {
                            Ok(cm)
                                if cm.id == self.state.id
                                    && cm.direction != ChannelDirection::LibToFront
                                    && cm.action == Some(ChannelAction::CancelTransfer) => OfferEv::Cancel,
                            Ok(_) => OfferEv::None,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => OfferEv::None,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                rx_closed = true;
                                OfferEv::None
                            }
                        },
                        frame = crate::utils::read_frame_resumable(sock, &mut self.rx_buf, SANE_FRAME_LENGTH as usize) => OfferEv::Frame(frame),
                    }
                };
                match ev {
                    OfferEv::Timeout => {
                        info!("BWU(send): phone offered no Wi-Fi upgrade within timeout; staying on BLE");
                        return Ok(false);
                    }
                    OfferEv::Cancel => {
                        self.update_state(|e| e.state = State::Cancelled, true).await;
                        let _ = tokio::time::timeout(
                            Duration::from_secs(1),
                            self.disconnection(),
                        )
                        .await;
                        self.abort_transport();
                        return Err(anyhow!(crate::errors::AppError::NotAnError));
                    }
                    OfferEv::None => continue,
                    OfferEv::Frame(raw) => self.decode_offline_wire_frame(&raw?).await?,
                }
            };
            let ftype = offline.v1.as_ref().map(|v| v.r#type());
            if ftype == Some(FrameType::Disconnection) {
                return Err(anyhow!("peer disconnected while awaiting BWU"));
            }
            if ftype == Some(FrameType::PayloadTransfer) {
                // Allow Cancel frames (or other sharing setup frames) to abort promptly.
                Box::pin(self.process_offline_frame(&offline)).await?;
                continue;
            }
            let bwu = offline
                .v1
                .as_ref()
                .filter(|v| v.r#type() == FrameType::BandwidthUpgradeNegotiation)
                .and_then(|v| v.bandwidth_upgrade_negotiation.as_ref());
            let Some(bwu) = bwu else {
                // KeepAlive or other in-band frame while waiting; ack pings so
                // the peer's keepalive timer doesn't kill the session, then
                // keep waiting.
                if ftype == Some(FrameType::KeepAlive) {
                    let is_ack = offline
                        .v1
                        .as_ref()
                        .and_then(|v| v.keep_alive.as_ref())
                        .and_then(|k| k.ack)
                        .unwrap_or(false);
                    if !is_ack {
                        let _ = self.send_keepalive(true).await;
                    }
                }
                continue;
            };
            match bwu.event_type() {
                EventType::UpgradePathAvailable => {
                    let upi = bwu.upgrade_path_info.as_ref();
                    self.bwu_offer_disables_encryption =
                        upi.and_then(|u| u.supports_disabling_encryption) == Some(true);
                    self.bwu_wants_client_intro_ack =
                        upi.and_then(|u| u.supports_client_introduction_ack) == Some(true);
                    let medium = upi.map(|u| u.medium());
                    match medium {
                        Some(UpMedium::WifiLan) => {
                            if let Some(w) = upi.and_then(|u| u.wifi_lan_socket.as_ref()) {
                                let ipb = w.ip_address();
                                if ipb.len() == 4 {
                                    let ip =
                                        std::net::Ipv4Addr::new(ipb[0], ipb[1], ipb[2], ipb[3]);
                                    break (ip, w.wifi_port() as u16);
                                }
                            }
                            info!("BWU(send): WIFI_LAN offer had no usable socket; reporting UPGRADE_FAILURE");
                            self.send_bwu_failure(Some(UpMedium::WifiLan.into())).await;
                            return Ok(false);
                        }
                        Some(UpMedium::WifiDirect) | Some(UpMedium::WifiHotspot) => {
                            // LAN-preference dance: a phone sitting on its
                            // receive screen drops off Wi-Fi for discovery and
                            // only rejoins after the connection lands, so its
                            // FIRST offer says Wi-Fi Direct even when both
                            // devices share a network. Declining one offer
                            // makes the phone's BWU manager retry a few
                            // seconds later with Wi-Fi back up: same LAN → the
                            // retry offers WIFI_LAN (no need to drop this
                            // machine off its own network); genuinely no
                            // shared network → Direct again, taken as-is.
                            // `PACKET_BWU_LAN_PREF=off` disables the dance.
                            if !self.bwu_declined_direct
                                && crate::utils::local_ipv4().is_some()
                                && !std::env::var("PACKET_BWU_LAN_PREF")
                                    .map(|v| v.eq_ignore_ascii_case("off"))
                                    .unwrap_or(false)
                            {
                                self.bwu_declined_direct = true;
                                info!(
                                    "BWU(send): declining the first {medium:?} offer in case the phone re-offers WIFI_LAN now that its Wi-Fi is back"
                                );
                                self.send_bwu_failure(upi.and_then(|u| u.medium)).await;
                                deadline = tokio::time::Instant::now() + BWU_RETRY_WAIT;
                                continue;
                            }
                            // The phone hosts its own Wi-Fi Direct group /
                            // hotspot (the no-shared-LAN path): join it and
                            // connect to its gateway.
                            let creds = upi
                                .and_then(|u| u.wifi_direct_credentials.as_ref())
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
                                    upi.and_then(|u| u.wifi_hotspot_credentials.as_ref())
                                        .map(|c| {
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
                                info!(
                                    "BWU(send): {medium:?} offer carried no credentials; reporting UPGRADE_FAILURE"
                                );
                                self.send_bwu_failure(upi.and_then(|u| u.medium)).await;
                                return Ok(false);
                            };
                            info!(
                                "BWU(send): phone hosts {medium:?} '{ssid}' (gateway {gateway}:{port}, freq {freq}); joining"
                            );
                            #[cfg(all(feature = "experimental", target_os = "linux"))]
                            return self
                                .join_and_upgrade(
                                    upi.and_then(|u| u.medium),
                                    &ssid,
                                    &password,
                                    &gateway,
                                    port as u16,
                                    freq,
                                )
                                .await;
                            #[cfg(not(all(feature = "experimental", target_os = "linux")))]
                            {
                                self.send_bwu_failure(upi.and_then(|u| u.medium)).await;
                                return Ok(false);
                            }
                        }
                        other => {
                            info!(
                                "BWU(send): phone offered unsupported medium {other:?}; reporting UPGRADE_FAILURE"
                            );
                            self.send_bwu_failure(upi.and_then(|u| u.medium)).await;
                            return Ok(false);
                        }
                    }
                }
                EventType::UpgradeFailure => {
                    if self.bwu_declined_direct {
                        debug!("BWU(send): phone acknowledged declined direct offer with UPGRADE_FAILURE; waiting for retry offer");
                        continue;
                    }
                    warn!("BWU(send): phone reported UPGRADE_FAILURE; staying on BLE");
                    return Ok(false);
                }
                EventType::UpgradePathRequest => {
                    // Dynamic role switch: no shared LAN, so the phone asks US
                    // to host the upgraded medium.
                    let request = bwu
                        .upgrade_path_info
                        .as_ref()
                        .and_then(|u| u.upgrade_path_request.as_ref());
                    let has_wifi_direct = request
                        .map(|r| r.mediums.iter().any(|m| *m == UpMedium::WifiDirect as i32))
                        .unwrap_or(false);
                    let phone_role = request
                        .and_then(|r| r.medium_meta_data.as_ref())
                        .and_then(|m| m.medium_role.as_ref());
                    info!(
                        "BWU(send): phone requested a role switch (we host); wifi_direct={has_wifi_direct} phone_role={phone_role:?}"
                    );
                    #[cfg(all(feature = "experimental", target_os = "linux"))]
                    return self.host_wifi_upgrade(has_wifi_direct).await;
                    #[cfg(not(all(feature = "experimental", target_os = "linux")))]
                    return Ok(false);
                }
                other => {
                    debug!("BWU(send): awaiting offer, got event {other:?}");
                }
            }
        };

        info!("BWU(send): phone offered WIFI_LAN at {ip}:{port}; connecting");
        let tcp = match tokio::time::timeout(
            Duration::from_secs(8),
            tokio::net::TcpStream::connect((ip, port)),
        )
        .await
        {
            Ok(Ok(s)) => s,
            _ => {
                warn!("BWU(send): couldn't reach the phone's Wi-Fi socket; reporting UPGRADE_FAILURE");
                self.send_bwu_failure(Some(UpMedium::WifiLan.into())).await;
                return Ok(false);
            }
        };

        let upgraded = self.finish_upgrade_over(tcp).await?;
        if !upgraded {
            self.send_bwu_failure(Some(UpMedium::WifiLan.into())).await;
        }
        Ok(upgraded)
    }

    /// Join the phone-hosted Wi-Fi network, connect to its gateway and run the
    /// upgrade over that link. The network membership lives until the transfer
    /// ends (`join_guard`); the previous Wi-Fi connection is then restored.
    #[cfg(all(feature = "experimental", target_os = "linux"))]
    async fn join_and_upgrade(
        &mut self,
        medium: Option<i32>,
        ssid: &str,
        password: &str,
        gateway: &str,
        port: u16,
        frequency: i32,
    ) -> Result<bool, anyhow::Error> {
        let guard = match crate::hdl::join_wifi(ssid, password, frequency).await {
            Ok(g) => g,
            Err(e) => {
                warn!("BWU(send): couldn't join '{ssid}' ({e}); reporting UPGRADE_FAILURE");
                self.send_bwu_failure(medium).await;
                return Ok(false);
            }
        };
        let gw: std::net::Ipv4Addr = match gateway.parse() {
            Ok(ip) => ip,
            Err(_) => {
                warn!("BWU(send): unusable gateway '{gateway}'; reporting UPGRADE_FAILURE");
                drop(guard);
                self.send_bwu_failure(medium).await;
                return Ok(false);
            }
        };
        // The phone's listener may lag DHCP by a moment; retry briefly.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let tcp = loop {
            match tokio::time::timeout(
                Duration::from_secs(5),
                tokio::net::TcpStream::connect((gw, port)),
            )
            .await
            {
                Ok(Ok(s)) => break s,
                _ if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                _ => {
                    warn!("BWU(send): couldn't reach {gw}:{port} on '{ssid}'; reporting UPGRADE_FAILURE");
                    drop(guard);
                    self.send_bwu_failure(medium).await;
                    return Ok(false);
                }
            }
        };
        info!("BWU(send): connected to the phone at {gw}:{port} over '{ssid}'");
        self.join_guard = Some(guard);
        let res = self.finish_upgrade_over(tcp).await;
        match &res {
            Ok(true) => {}
            Ok(false) => {
                self.join_guard = None;
                self.send_bwu_failure(medium).await;
            }
            Err(_) => {
                if self.sock().map(|s| s.is_low_bandwidth()).unwrap_or(false) {
                    self.join_guard = None;
                }
            }
        }
        res
    }

    /// Close out the prior (BLE) channel before swapping sockets: send our
    /// LAST_WRITE, then keep reading until we have seen BOTH the phone's
    /// SAFE_TO_CLOSE (its answer to our LAST_WRITE) and its own LAST_WRITE —
    /// which we answer with SAFE_TO_CLOSE. Any non-BWU frames (such as
    /// `PairedKeyResult` or `Response(Accept)`) that arrive before the peer's
    /// LAST_WRITE are buffered and returned so they can be replayed AFTER
    /// swapping to the upgraded TCP channel without ever writing after LAST_WRITE.
    async fn drain_prior_channel(&mut self) -> Result<Vec<OfflineFrame>, anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;
        use location_nearby_connections::v1_frame::FrameType;

        if let Err(e) = self
            .encrypt_and_send(&Self::bwu_frame(
                EventType::LastWriteToPriorChannel,
                None,
                None,
            ))
            .await
        {
            debug!("BWU(send) drain: prior channel already closed on LAST_WRITE ({e})");
            return Ok(Vec::new());
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        let (mut peer_last_write, mut peer_safe_to_close) = (false, false);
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
                    debug!("BWU(send) drain: prior channel ended ({e})");
                    break;
                }
                Err(_) => {
                    warn!(
                        "BWU(send) drain: deadline reached (last_write={peer_last_write}, \
                             safe_to_close={peer_safe_to_close}); proceeding with the swap"
                    );
                    break;
                }
            };
            let Some(v1) = offline.v1.as_ref() else {
                continue;
            };
            match v1.r#type() {
                FrameType::BandwidthUpgradeNegotiation => {
                    match v1
                        .bandwidth_upgrade_negotiation
                        .as_ref()
                        .map(|b| b.event_type())
                    {
                        Some(EventType::LastWriteToPriorChannel) => {
                            debug!("BWU(send) drain: phone LAST_WRITE → sending SAFE_TO_CLOSE");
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
                            debug!("BWU(send) drain: phone SAFE_TO_CLOSE");
                            peer_safe_to_close = true;
                        }
                        other => debug!("BWU(send) drain: event {other:?}"),
                    }
                }
                // Never write to a channel we already LAST_WRITE'd.
                FrameType::KeepAlive => {}
                other => {
                    debug!("BWU(send) drain: buffering {other:?} frame for post-swap replay");
                    buffered.push(offline);
                }
            }
        }
        Ok(buffered)
    }

    /// Send plaintext DISCONNECTION on the prior (BLE/RFCOMM) channel before
    /// dropping it during a socket swap, matching `InboundRequest::close_prior_channel`.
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
    }

    /// Common tail of a client-role upgrade: introduce ourselves on the new TCP
    /// channel, drain the BLE channel, swap the socket, and replay any buffered
    /// in-flight frames over the new TCP link.
    async fn finish_upgrade_over(
        &mut self,
        mut tcp: tokio::net::TcpStream,
    ) -> Result<bool, anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType;

        configure_tcp_socket(&tcp);
        // Introduce ourselves on the new channel (plaintext), then read the ack
        // ONLY when the peer advertised `supports_client_introduction_ack = true`
        // (reading unconditionally would stall 3s or swallow the first encrypted
        // frame and desync `client_seq`).
        let intro = Self::bwu_frame(
            EventType::ClientIntroduction,
            None,
            Some(location_nearby_connections::bandwidth_upgrade_negotiation_frame::ClientIntroduction {
                endpoint_id: Some(String::from_utf8_lossy(&self.endpoint_id).to_string()),
                supports_disabling_encryption: Some(self.bwu_offer_disables_encryption),
            }),
        );
        if let Err(e) = send_plain_frame(&mut tcp, &intro.encode_to_vec()).await {
            warn!("BWU(send): failed sending CLIENT_INTRODUCTION on upgrade TCP ({e})");
            return Ok(false);
        }
        if self.bwu_wants_client_intro_ack {
            match tokio::time::timeout(Duration::from_secs(3), read_plain_frame(&mut tcp)).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    warn!("BWU(send): upgrade TCP closed before CLIENT_INTRODUCTION_ACK ({e})");
                    return Ok(false);
                }
                Err(_) => {
                    warn!("BWU(send): timed out waiting for CLIENT_INTRODUCTION_ACK; proceeding");
                }
            }
        }

        // Drain the BLE channel: our LAST_WRITE, then read the phone's frames
        // until it is safe to close the prior channel.
        let drained = match self.drain_prior_channel().await {
            Ok(frames) => frames,
            Err(e) => {
                debug!("BWU(send): prior channel drain ended early ({e}); proceeding with TCP swap");
                Vec::new()
            }
        };
        self.close_prior_channel().await;

        self.rx_buf.clear();
        if self.sock_mut()?.upgrade_to_tcp(tcp) {
            if self.bwu_offer_disables_encryption {
                self.plaintext_channel = true;
                info!("BWU(send): new channel is unencrypted (phone's choice; the link is WPA2)");
            }
            info!("BWU(send): upgraded to Wi-Fi; payload continues over TCP");
            let _ = self.send_keepalive(false).await;
            self.replay_drained_frames(drained).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Host the upgraded medium ourselves (the dynamic role switch): bring up a
    /// hotspot, offer its credentials over the BLE channel, wait for the phone
    /// to join our network and connect, introduce, drain the BLE channel and
    /// swap the socket. Mirror of Quick Share for Windows when sender and
    /// receiver share no LAN. The hotspot lives until the transfer ends.
    #[cfg(all(feature = "experimental", target_os = "linux"))]
    async fn host_wifi_upgrade(&mut self, wifi_direct: bool) -> Result<bool, anyhow::Error> {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::{
            Medium as UpMedium, WifiDirectCredentials, WifiHotspotCredentials,
        };
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::{
            EventType, UpgradePathInfo,
        };
        use location_nearby_connections::v1_frame::FrameType;

        let medium = if wifi_direct {
            UpMedium::WifiDirect
        } else {
            UpMedium::WifiHotspot
        };
        let guard = match crate::hdl::start_hotspot().await {
            Ok(g) => g,
            Err(e) => {
                warn!("BWU(send): couldn't host a hotspot ({e}); staying on BLE");
                self.send_bwu_failure(Some(medium.into())).await;
                return Ok(false);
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
                    warn!("BWU(send): couldn't bind hosted TCP listener ({e}); staying on BLE");
                    drop(guard);
                    self.send_bwu_failure(Some(medium.into())).await;
                    return Ok(false);
                }
            },
        };
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(e) => {
                warn!("BWU(send): couldn't inspect hosted TCP listener addr ({e}); staying on BLE");
                drop(guard);
                self.send_bwu_failure(Some(medium.into())).await;
                return Ok(false);
            }
        };
        info!(
            "BWU(send): hosting '{}' as {:?} (gateway {}:{port}); waiting for the phone to join",
            guard.ssid, medium, guard.gateway
        );

        let mut info = UpgradePathInfo {
            medium: Some(medium.into()),
            supports_client_introduction_ack: Some(true),
            ..Default::default()
        };
        if wifi_direct {
            info.wifi_direct_credentials = Some(WifiDirectCredentials {
                ssid: Some(guard.ssid.clone()),
                password: Some(guard.password.clone()),
                port: Some(port as i32),
                frequency: Some(guard.frequency),
                gateway: Some(guard.gateway.to_string()),
            });
        } else {
            info.wifi_hotspot_credentials = Some(WifiHotspotCredentials {
                ssid: Some(guard.ssid.clone()),
                password: Some(guard.password.clone()),
                port: Some(port as i32),
                gateway: Some(guard.gateway.to_string()),
                frequency: Some(guard.frequency),
            });
        }
        self.encrypt_and_send(&Self::bwu_frame(
            EventType::UpgradePathAvailable,
            Some(info),
            None,
        ))
        .await?;

        // The phone enables its Wi-Fi radio, joins our network, gets DHCP, then
        // connects — allow generously, while ACKing KeepAlives and honoring UI Cancel.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        let mut rx_closed = false;
        let mut tcp = loop {
            enum HostEv {
                Accepted(Result<(tokio::net::TcpStream, std::net::SocketAddr), std::io::Error>),
                Cancel,
                Frame(Result<Vec<u8>, anyhow::Error>),
                Timeout,
                None,
            }
            let ev = {
                let sock = self.socket.as_mut().ok_or_else(|| anyhow!("socket closed"))?;
                tokio::select! {
                    accepted = listener.accept() => HostEv::Accepted(accepted),
                    msg = self.receiver.recv(), if !rx_closed => match msg {
                        Ok(cm)
                            if cm.id == self.state.id
                                && cm.direction != ChannelDirection::LibToFront
                                && cm.action == Some(ChannelAction::CancelTransfer) => HostEv::Cancel,
                        Ok(_) => HostEv::None,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => HostEv::None,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            rx_closed = true;
                            HostEv::None
                        }
                    },
                    frame = crate::utils::read_frame_resumable(sock, &mut self.rx_buf, SANE_FRAME_LENGTH as usize) => HostEv::Frame(frame),
                    _ = tokio::time::sleep_until(deadline) => HostEv::Timeout,
                }
            };
            match ev {
                HostEv::Accepted(Ok((s, peer))) => {
                    info!("BWU(send): phone joined our network and connected from {peer}");
                    break s;
                }
                HostEv::Accepted(Err(e)) => {
                    warn!("BWU(send): accept on the hosted network failed ({e}); staying on BLE");
                    drop(guard);
                    self.send_bwu_failure(Some(medium.into())).await;
                    return Ok(false);
                }
                HostEv::Cancel => {
                    drop(guard);
                    self.update_state(|e| e.state = State::Cancelled, true).await;
                    let _ = tokio::time::timeout(Duration::from_secs(1), self.disconnection()).await;
                    self.abort_transport();
                    return Err(anyhow!(crate::errors::AppError::NotAnError));
                }
                HostEv::Frame(raw) => {
                    let offline = self.decode_offline_wire_frame(&raw?).await?;
                    match offline.v1.as_ref().map(|v| v.r#type()) {
                        Some(FrameType::KeepAlive) => {
                            let is_ack = offline
                                .v1
                                .as_ref()
                                .and_then(|v| v.keep_alive.as_ref())
                                .and_then(|k| k.ack)
                                .unwrap_or(false);
                            if !is_ack {
                                let _ = self.send_keepalive(true).await;
                            }
                        }
                        Some(FrameType::Disconnection) => {
                            return Err(anyhow!("peer disconnected while joining hosted hotspot"));
                        }
                        Some(FrameType::BandwidthUpgradeNegotiation) => {
                            let event = offline
                                .v1
                                .as_ref()
                                .and_then(|v| v.bandwidth_upgrade_negotiation.as_ref())
                                .map(|b| b.event_type());
                            if event == Some(EventType::UpgradeFailure) {
                                warn!("BWU(send): phone couldn't join our network (UPGRADE_FAILURE); staying on BLE");
                                return Ok(false);
                            }
                            debug!("BWU(send): while hosting, got BWU event {event:?}");
                        }
                        Some(FrameType::PayloadTransfer) => {
                            Box::pin(self.process_offline_frame(&offline)).await?;
                        }
                        other => {
                            debug!("BWU(send): while hosting, ignoring frame {other:?}");
                        }
                    }
                }
                HostEv::Timeout => {
                    warn!("BWU(send): phone never joined our hosted network; staying on BLE");
                    drop(guard);
                    self.send_bwu_failure(Some(medium.into())).await;
                    return Ok(false);
                }
                HostEv::None => {}
            }
        };

        // Plaintext CLIENT_INTRODUCTION from the phone → our ACK.
        let intro = match tokio::time::timeout(Duration::from_secs(5), read_plain_frame(&mut tcp))
            .await
        {
            Ok(Ok(data)) => data,
            Ok(Err(e)) => {
                warn!("BWU(send): hosted TCP closed before CLIENT_INTRODUCTION ({e}); staying on BLE");
                drop(guard);
                self.send_bwu_failure(Some(medium.into())).await;
                return Ok(false);
            }
            Err(_) => {
                warn!("BWU(send): timed out waiting for CLIENT_INTRODUCTION on hosted TCP; staying on BLE");
                drop(guard);
                self.send_bwu_failure(Some(medium.into())).await;
                return Ok(false);
            }
        };
        if let Ok(f) = OfflineFrame::decode(&*intro) {
            debug!(
                "BWU(send): hosted-channel intro frame type={:?}",
                f.v1.as_ref().map(|v| v.r#type())
            );
        }
        if let Err(e) = send_plain_frame(&mut tcp, &Self::bwu_ack_frame().encode_to_vec()).await {
            warn!("BWU(send): failed sending CLIENT_INTRODUCTION_ACK on hosted TCP ({e}); staying on BLE");
            drop(guard);
            self.send_bwu_failure(Some(medium.into())).await;
            return Ok(false);
        }

        configure_tcp_socket(&tcp);
        // Drain the BLE channel, then swap the socket to the hosted TCP link.
        let drained = match self.drain_prior_channel().await {
            Ok(frames) => frames,
            Err(e) => {
                debug!("BWU(send): hosted prior channel drain ended early ({e}); proceeding with TCP swap");
                Vec::new()
            }
        };
        self.close_prior_channel().await;

        self.rx_buf.clear();
        if self.sock_mut()?.upgrade_to_tcp(tcp) {
            self.hotspot_guard = Some(guard);
            info!("BWU(send): upgraded to our hosted Wi-Fi; payload continues over TCP");
            let _ = self.send_keepalive(false).await;
            self.replay_drained_frames(drained).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn process_consent(
        &mut self,
        v1_frame: &sharing_nearby::V1Frame,
    ) -> Result<(), anyhow::Error> {
        if v1_frame.r#type() != sharing_nearby::v1_frame::FrameType::Response
            || v1_frame.connection_response.is_none()
        {
            return Err(anyhow!("Missing required fields"));
        }

        match v1_frame.connection_response.as_ref().unwrap().status() {
            sharing_nearby::connection_response_frame::Status::Accept => {
                info!("State is now State::SendingFiles");
                self.update_state(
                    |e| {
                        e.state = State::SendingFiles;
                    },
                    true,
                )
                .await;

                let total: i64 = self
                    .state
                    .transferred_files
                    .values()
                    .map(|f| f.total_size)
                    .sum();

                // Take the phone's Wi-Fi upgrade if it offers one (we connect out
                // to it — the phone, as advertiser, hosts). No-op on a Wi-Fi/TCP
                // send. If it upgrades, the transfer streams fast over Wi-Fi.
                // A payload that fits over BLE skips the upgrade outright: a
                // multi-second Wi-Fi Direct join (which also drops this machine
                // off its own network) is never worth it for a few bytes.
                let upgraded = if self.sock()?.is_low_bandwidth() && total <= BLE_SEND_MAX_BYTES {
                    info!("BWU(send): {total}-byte payload stays on BLE; skipping Wi-Fi upgrade");
                    false
                } else {
                    match self.try_wifi_upgrade_client().await {
                        Ok(v) => v,
                        Err(e) => {
                            // Recoverable upgrade-path failures return `Ok(false)` inside
                            // `try_wifi_upgrade_client` / `join_and_upgrade` / `host_wifi_upgrade`.
                            // Any `Err` here means cancellation, primary-channel loss/desync, or
                            // a post-swap failure — always abort and propagate.
                            if !matches!(
                                e.downcast_ref(),
                                Some(crate::errors::AppError::NotAnError)
                            ) && !matches!(
                                self.state.state,
                                State::Cancelled
                                    | State::Rejected
                                    | State::Disconnected
                                    | State::Finished
                            ) {
                                warn!(
                                    "BWU(send): primary/upgraded channel failed during upgrade ({e}); aborting"
                                );
                                self.abort_transport();
                            }
                            return Err(e);
                        }
                    }
                };

                // If we're still on a pure-BLE link, a large payload would stall
                // then get dropped by the phone. Refuse it up front with guidance.
                if !upgraded && self.sock()?.is_low_bandwidth() {
                    if total > BLE_SEND_MAX_BYTES {
                        warn!(
                            "Payload {total} bytes is too large to send over Bluetooth; \
                             put both devices on the same Wi-Fi and send over Wi-Fi instead"
                        );
                        self.update_state(|e| e.state = State::Cancelled, true)
                            .await;
                        let _ = tokio::time::timeout(Duration::from_secs(1), self.disconnection())
                            .await;
                        self.abort_transport();
                        return Err(anyhow!(crate::errors::AppError::NotAnError));
                    }
                }

                // TODO - Handle sending Text
                let ids: Vec<i64> = self.state.transferred_files.keys().cloned().collect();
                info!("We are sending: {:?}", ids);

                // Over pure BLE the socket MTU caps how big a single frame can be
                // delivered, so stream the payload in small chunks; over Wi-Fi a
                // large buffer keeps throughput high.
                let peer_is_windows = self.peer_os
                    == Some(location_nearby_connections::os_info::OsType::Windows as i32);
                let payload_buf_len = if self.sock()?.is_low_bandwidth() {
                    BLE_PAYLOAD_CHUNK
                } else if peer_is_windows {
                    // Mirror Windows' own chunking (its sender uses 64 KB).
                    64 * 1024
                } else {
                    WIFI_PAYLOAD_CHUNK
                };

                self.send_all_files(ids, payload_buf_len).await?;

                info!("All files have been transferred");
                // Let the RECEIVER hang up first. Windows finalizes the share
                // after the payload completes, and a DISCONNECTION frame from
                // us in that window makes it abort with "Can't complete
                // transfer". Android receivers close / send their own
                // disconnection once they finish moving the received file out
                // of staging storage — allow a longer grace window for large files.
                let already_closed = self.wait_until_sent().await?;
                let default_close_grace = if total > 10 * 1024 * 1024 {
                    Duration::from_secs(30)
                } else {
                    Duration::from_secs(15)
                };
                #[cfg(test)]
                let close_grace = self.close_grace_override.unwrap_or(default_close_grace);
                #[cfg(not(test))]
                let close_grace = default_close_grace;
                let peer_closed = if already_closed {
                    true
                } else {
                    self.wait_for_peer_close(close_grace).await?
                };
                if !peer_closed {
                    if peer_is_windows {
                        debug!("windows peer: closing quietly, no disconnection frame");
                    } else {
                        debug!("peer still connected after grace; sending disconnection");
                        let _ = tokio::time::timeout(
                            Duration::from_secs(1),
                            self.disconnection(),
                        )
                        .await;
                        #[cfg(test)]
                        let post_disc_grace = self
                            .close_grace_override
                            .map(|d| d.min(Duration::from_secs(2)))
                            .unwrap_or(Duration::from_secs(2));
                        #[cfg(not(test))]
                        let post_disc_grace = Duration::from_secs(2);
                        let _ = self.wait_for_peer_close(post_disc_grace).await;
                    }
                }
                // An Android receiver confirms by hanging up once it finalizes
                // the share. If it never did, don't claim success.
                let confirmed = peer_closed || peer_is_windows;
                if !confirmed {
                    warn!("receiver never confirmed the transfer; reporting it as failed");
                    self.abort_transport();
                }
                self.update_state(
                    |e| {
                        e.state = if confirmed {
                            State::Finished
                        } else {
                            State::Disconnected
                        };
                    },
                    true,
                )
                .await;
                return Err(anyhow!(crate::errors::AppError::NotAnError));
            }
            sharing_nearby::connection_response_frame::Status::Reject
            | sharing_nearby::connection_response_frame::Status::NotEnoughSpace
            | sharing_nearby::connection_response_frame::Status::UnsupportedAttachmentType
            | sharing_nearby::connection_response_frame::Status::TimedOut => {
                // An explicit answer from the peer (declined, out of space, or
                // its accept prompt timed out — Windows expires the prompt
                // after ~60s) — surface it as Rejected, not "unexpected
                // disconnection".
                warn!(
                    "Cannot process: consent denied: {:?}",
                    v1_frame.connection_response.as_ref().unwrap().status()
                );
                self.update_state(
                    |e| {
                        e.state = State::Rejected;
                    },
                    true,
                )
                .await;
                let _ = tokio::time::timeout(Duration::from_secs(1), self.disconnection()).await;
                self.abort_transport();
                return Err(anyhow!(crate::errors::AppError::NotAnError));
            }
            sharing_nearby::connection_response_frame::Status::Unknown => {
                error!("Unknown consent type: aborting");
                self.update_state(
                    |e| {
                        e.state = State::Disconnected;
                    },
                    true,
                )
                .await;
                let _ = tokio::time::timeout(Duration::from_secs(1), self.disconnection()).await;
                self.abort_transport();
                return Err(anyhow!(crate::errors::AppError::NotAnError));
            }
        }
    }

    /// Stream all files to the peer using a bidirectional, cancel-safe I/O pump:
    /// - Writes encrypted/framed chunks with incremental progress and stall timeout.
    /// - Concurrently reads incoming peer frames (`KeepAlive`, `Disconnection`,
    ///   `Cancel`, `PayloadTransfer(Control)`), queuing `KeepAlive(ack=true)`
    ///   between frames while strictly preserving `server_seq` ordering.
    /// - Handles UI `CancelTransfer` immediately even if the socket is backpressured.
    /// - Guards against unexpected EOF (`bytes_read == 0`) and supports 0-byte files.
    async fn send_all_files(
        &mut self,
        ids: Vec<i64>,
        payload_buf_len: usize,
    ) -> Result<(), anyhow::Error> {
        use location_nearby_connections::payload_transfer_frame::control_message::EventType as CtrlEvent;
        use location_nearby_connections::v1_frame::FrameType;

        enum PrefetchedChunk {
            Data {
                file_id: i64,
                header_idx: usize,
                offset: i64,
                index: i32,
                buf: Vec<u8>,
            },
            LastChunk {
                file_id: i64,
                header_idx: usize,
                total_size: i64,
                index: i32,
            },
            Error(anyhow::Error),
        }

        struct FileJob {
            file_id: i64,
            file_url: std::path::PathBuf,
            file: Option<File>,
            bytes_transferred: i64,
            total_size: i64,
        }

        let mut preencoded_headers: Vec<Vec<u8>> = Vec::with_capacity(ids.len());
        let mut jobs: Vec<FileJob> = Vec::with_capacity(ids.len());
        for fid in ids {
            let Some(curr_state) = self.state.transferred_files.get_mut(&fid) else {
                continue;
            };
            let file_name = curr_state
                .file_url
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            preencoded_headers.push(crate::hdl::crypto::preencode_file_payload_header(
                fid,
                curr_state.total_size,
                file_name.as_deref(),
            ));
            jobs.push(FileJob {
                file_id: fid,
                file_url: curr_state.file_url.clone(),
                file: curr_state.file.take(),
                bytes_transferred: curr_state.bytes_transferred,
                total_size: curr_state.total_size,
            });
        }

        // Validate crypto availability before launching the pipeline stages.
        let stage_crypto = if self.plaintext_channel {
            None
        } else {
            Some(
                self.state
                    .crypto
                    .clone()
                    .ok_or_else(|| anyhow!("session crypto not initialized"))?,
            )
        };
        let initial_server_seq = self.state.server_seq;
        let is_plaintext = self.plaintext_channel;

        // Stage 1 (Disk Prefetcher): read file chunks on a dedicated blocking
        // thread using a bounded pool of reusable buffers so disk I/O never
        // stalls encryption or network writes.
        const POOL_SIZE: usize = 8;
        let (ready_tx, mut ready_rx) = tokio::sync::mpsc::channel::<PrefetchedChunk>(POOL_SIZE);
        let (free_tx, mut free_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(POOL_SIZE);
        for _ in 0..POOL_SIZE {
            let _ = free_tx.try_send(Vec::with_capacity(payload_buf_len));
        }

        let reader_handle = tokio::task::spawn_blocking(move || {
            for (header_idx, job) in jobs.into_iter().enumerate() {
                let mut offset = job.bytes_transferred;
                let mut chunk_index: i32 = 0;

                if offset < job.total_size {
                    let Some(mut file) = job.file else {
                        warn!("File {} handle missing; skipping", job.file_id);
                        continue;
                    };

                    #[cfg(target_os = "linux")]
                    {
                        use std::os::fd::AsRawFd;
                        // SAFETY: Valid open fd; advisory hint only.
                        unsafe {
                            libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_SEQUENTIAL);
                        }
                    }

                    while offset < job.total_size {
                        let Some(mut buf) = free_rx.blocking_recv() else {
                            return;
                        };
                        let remaining = (job.total_size - offset).max(0) as usize;
                        let to_read = remaining.min(payload_buf_len);
                        buf.resize(to_read, 0);
                        match file.read(&mut buf) {
                            Ok(0) => {
                                let _ = ready_tx.blocking_send(PrefetchedChunk::Error(anyhow!(
                                    "unexpected EOF reading {:?} at offset {}/{} (file shrunk during transfer)",
                                    job.file_url,
                                    offset,
                                    job.total_size
                                )));
                                return;
                            }
                            Ok(bytes_read) => {
                                buf.truncate(bytes_read);
                                let idx = chunk_index;
                                chunk_index = chunk_index.saturating_add(1);
                                let chunk_offset = offset;
                                offset += bytes_read as i64;
                                if ready_tx
                                    .blocking_send(PrefetchedChunk::Data {
                                        file_id: job.file_id,
                                        header_idx,
                                        offset: chunk_offset,
                                        index: idx,
                                        buf,
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                            Err(e) => {
                                let _ = ready_tx.blocking_send(PrefetchedChunk::Error(e.into()));
                                return;
                            }
                        }
                    }
                }

                // Emit final empty lastChunk (flags=1) for this file.
                if ready_tx
                    .blocking_send(PrefetchedChunk::LastChunk {
                        file_id: job.file_id,
                        header_idx,
                        total_size: job.total_size,
                        index: chunk_index,
                    })
                    .is_err()
                {
                    return;
                }
            }
        });

        // Stage 2 (Dedicated Crypto & Framing): runs AES-256-CBC + HMAC-SHA256
        // and protobuf wire framing on a dedicated blocking thread in parallel
        // with Stage 1 (disk) and Stage 3 (TCP socket writes), so total per-chunk
        // latency is max(t_disk, t_crypto, t_net) instead of t_crypto + t_net.
        enum EncodedFrame {
            Wire {
                buf: Vec<u8>,
                seq: Option<i32>,
                chunk_meta: Option<(i64, i64, bool)>,
            },
            Error(anyhow::Error),
        }

        const WIRE_POOL_SIZE: usize = 4;
        let (wire_tx, mut wire_rx) = tokio::sync::mpsc::channel::<EncodedFrame>(WIRE_POOL_SIZE);
        let (wire_free_tx, mut wire_free_rx) =
            tokio::sync::mpsc::channel::<Vec<u8>>(WIRE_POOL_SIZE);
        for _ in 0..WIRE_POOL_SIZE {
            let _ = wire_free_tx.try_send(Vec::with_capacity(payload_buf_len + 512));
        }
        let pending_keepalive_acks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stage2_ka_acks = pending_keepalive_acks.clone();

        let crypto_handle = tokio::task::spawn_blocking(move || {
            use std::sync::atomic::Ordering;

            let mut d2d_scratch: Vec<u8> = Vec::with_capacity(payload_buf_len + 256);
            let mut next_seq = initial_server_seq;

            let take_ka = |counter: &std::sync::atomic::AtomicUsize| -> bool {
                let mut cur = counter.load(Ordering::Acquire);
                while cur > 0 {
                    match counter.compare_exchange_weak(
                        cur,
                        cur - 1,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => return true,
                        Err(actual) => cur = actual,
                    }
                }
                false
            };

            let flush_keepalive_acks = |next_seq: &mut i32,
                                        d2d_scratch: &mut Vec<u8>,
                                        wire_free_rx: &mut tokio::sync::mpsc::Receiver<Vec<u8>>,
                                        wire_tx: &tokio::sync::mpsc::Sender<EncodedFrame>|
             -> bool {
                while take_ka(&stage2_ka_acks) {
                    let Some(mut wire) = wire_free_rx.blocking_recv() else {
                        return false;
                    };
                    let ack_frame = location_nearby_connections::OfflineFrame {
                        version: Some(
                            location_nearby_connections::offline_frame::Version::V1.into(),
                        ),
                        v1: Some(location_nearby_connections::V1Frame {
                            r#type: Some(FrameType::KeepAlive.into()),
                            keep_alive: Some(KeepAliveFrame { ack: Some(true) }),
                            ..Default::default()
                        }),
                    };
                    let seq = if let Some(ref crypto) = stage_crypto {
                        *next_seq += 1;
                        let s = *next_seq;
                        if let Err(e) =
                            crypto.encode_offline_frame_wire(s, &ack_frame, d2d_scratch, &mut wire)
                        {
                            let _ = wire_tx.blocking_send(EncodedFrame::Error(e));
                            return false;
                        }
                        Some(s)
                    } else {
                        let raw_len = ack_frame.encoded_len();
                        wire.clear();
                        wire.reserve(4 + raw_len);
                        wire.extend_from_slice(&(raw_len as u32).to_be_bytes());
                        if let Err(e) = ack_frame.encode(&mut wire) {
                            let _ = wire_tx.blocking_send(EncodedFrame::Error(e.into()));
                            return false;
                        }
                        None
                    };
                    if wire_tx
                        .blocking_send(EncodedFrame::Wire {
                            buf: wire,
                            seq,
                            chunk_meta: None,
                        })
                        .is_err()
                    {
                        return false;
                    }
                }
                true
            };

            while let Some(next_chunk) = ready_rx.blocking_recv() {
                if !flush_keepalive_acks(
                    &mut next_seq,
                    &mut d2d_scratch,
                    &mut wire_free_rx,
                    &wire_tx,
                ) {
                    return;
                }

                match next_chunk {
                    PrefetchedChunk::Error(e) => {
                        let _ = wire_tx.blocking_send(EncodedFrame::Error(e));
                        return;
                    }
                    PrefetchedChunk::Data {
                        file_id,
                        header_idx,
                        offset,
                        index,
                        buf,
                    } => {
                        let Some(mut wire) = wire_free_rx.blocking_recv() else {
                            return;
                        };
                        let seq = if is_plaintext {
                            None
                        } else {
                            next_seq += 1;
                            Some(next_seq)
                        };
                        let body_len = buf.len() as i64;
                        crate::hdl::crypto::encode_file_chunk_wire_into(
                            stage_crypto.as_ref(),
                            seq.unwrap_or(0),
                            &preencoded_headers[header_idx],
                            offset,
                            0,
                            index,
                            &buf,
                            &mut d2d_scratch,
                            &mut wire,
                        );
                        // Recycle raw disk buffer immediately back to Stage 1
                        let _ = free_tx.try_send(buf);
                        if wire_tx
                            .blocking_send(EncodedFrame::Wire {
                                buf: wire,
                                seq,
                                chunk_meta: Some((file_id, body_len, false)),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    PrefetchedChunk::LastChunk {
                        file_id,
                        header_idx,
                        total_size,
                        index,
                    } => {
                        let Some(mut wire) = wire_free_rx.blocking_recv() else {
                            return;
                        };
                        let seq = if is_plaintext {
                            None
                        } else {
                            next_seq += 1;
                            Some(next_seq)
                        };
                        crate::hdl::crypto::encode_file_chunk_wire_into(
                            stage_crypto.as_ref(),
                            seq.unwrap_or(0),
                            &preencoded_headers[header_idx],
                            total_size,
                            1, // lastChunk
                            index,
                            &[],
                            &mut d2d_scratch,
                            &mut wire,
                        );
                        if wire_tx
                            .blocking_send(EncodedFrame::Wire {
                                buf: wire,
                                seq,
                                chunk_meta: Some((file_id, 0, true)),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        });

        // Stage 3 (Async Network Writer): continuously drains pre-encrypted
        // wire frames into the socket while concurrently reading peer control
        // frames and honoring UI cancellation.
        let socket = self.socket.take().ok_or_else(|| anyhow!("socket closed"))?;
        let (mut rd, mut wr) = tokio::io::split(socket);

        let mut tx_buf: Option<Vec<u8>> = None;
        let mut tx_pos: usize = 0;
        let mut tx_seq: Option<i32> = None;
        // Metadata for the frame currently being written: `(file_id, data_bytes, is_last_chunk)`
        let mut tx_chunk_meta: Option<(i64, i64, bool)> = None;
        let mut ui_cancel_requested = false;
        let mut rx_closed = false;
        let mut write_deadline = tokio::time::Instant::now() + CHUNK_WRITE_TIMEOUT;

        let result: Result<(), anyhow::Error> = async {
            loop {
                // 1. If the previous wire frame finished writing, recycle its buffer,
                //    commit `server_seq` + progress, and pull the next ready frame.
                let need_next = tx_buf.as_ref().is_none_or(|b| tx_pos >= b.len());
                if need_next {
                    if let Some(done_buf) = tx_buf.take() {
                        let _ = wire_free_tx.try_send(done_buf);
                    }
                    if let Some(seq) = tx_seq.take() {
                        self.state.server_seq = seq;
                    }
                    if let Some((fid, chunk_bytes, is_last)) = tx_chunk_meta.take() {
                        if chunk_bytes > 0 {
                            let now = tokio::time::Instant::now();
                            let should_emit = is_last
                                || self
                                    .state
                                    .transferred_files
                                    .get(&fid)
                                    .is_some_and(|f| f.bytes_transferred + chunk_bytes >= f.total_size)
                                || self
                                    .last_progress_emit
                                    .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(50));
                            if should_emit {
                                self.last_progress_emit = Some(now);
                            }
                            self.update_state(
                                |e| {
                                    if let Some(mu) = e.transferred_files.get_mut(&fid) {
                                        mu.bytes_transferred += chunk_bytes;
                                    }
                                    if let Some(tmd) = e.transfer_metadata.as_mut() {
                                        tmd.ack_bytes += chunk_bytes as u64;
                                    }
                                },
                                should_emit,
                            )
                            .await;
                        }
                        if is_last {
                            debug!("File {fid} finished (lastChunk sent)");
                            self.state.transferred_files.remove(&fid);
                        }
                    }

                    let Some(next_frame) = wire_rx.recv().await else {
                        break; // All files & lastChunks completely written!
                    };
                    match next_frame {
                        EncodedFrame::Error(e) => return Err(e),
                        EncodedFrame::Wire {
                            buf,
                            seq,
                            chunk_meta,
                        } => {
                            tx_buf = Some(buf);
                            tx_pos = 0;
                            tx_seq = seq;
                            tx_chunk_meta = chunk_meta;
                            write_deadline = tokio::time::Instant::now() + CHUNK_WRITE_TIMEOUT;
                        }
                    }
                }

                // 2. Drive write progress, incoming peer control frames, UI cancel, and stall timeout concurrently.
                let slice = &tx_buf.as_ref().unwrap()[tx_pos..];
                tokio::select! {
                    w = wr.write(slice) => {
                        let n = w?;
                        if n == 0 {
                            return Err(anyhow!("socket write returned 0 bytes (peer disconnected)"));
                        }
                        tx_pos += n;
                        write_deadline = tokio::time::Instant::now() + CHUNK_WRITE_TIMEOUT;
                    }
                    r = crate::utils::read_frame_resumable(&mut rd, &mut self.rx_buf, SANE_FRAME_LENGTH as usize) => {
                        let frame_data = r?;
                        let offline = self.decode_offline_wire_frame(&frame_data).await?;
                        if let Some(v1) = offline.v1.as_ref() {
                            match v1.r#type() {
                                FrameType::KeepAlive => {
                                    let is_ack = v1
                                        .keep_alive
                                        .as_ref()
                                        .and_then(|k| k.ack)
                                        .unwrap_or(false);
                                    if !is_ack {
                                        trace!("outbound(send): received KeepAlive ping, queuing ack");
                                        pending_keepalive_acks.fetch_add(1, std::sync::atomic::Ordering::Release);
                                    }
                                }
                                FrameType::Disconnection => {
                                    warn!("outbound(send): peer sent DISCONNECTION during file transfer");
                                    return Err(anyhow!("peer disconnected during file transfer"));
                                }
                                FrameType::PayloadTransfer => {
                                    if let Some(pt) = v1.payload_transfer.as_ref() {
                                        if pt.packet_type() == PacketType::Control {
                                            if let Some(cm) = pt.control_message.as_ref() {
                                                warn!("outbound(send): peer sent payload control {:?}", cm.event());
                                                match cm.event() {
                                                    CtrlEvent::PayloadCanceled => {
                                                        self.update_state(|e| e.state = State::Cancelled, true).await;
                                                        return Err(anyhow!(crate::errors::AppError::NotAnError));
                                                    }
                                                    CtrlEvent::PayloadError => {
                                                        return Err(anyhow!("peer reported PAYLOAD_ERROR"));
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        } else if let (Some(hdr), Some(chk)) =
                                            (pt.payload_header.as_ref(), pt.payload_chunk.as_ref())
                                        {
                                            if hdr.r#type() == payload_header::PayloadType::Bytes
                                                && hdr.total_size() <= SANE_FRAME_LENGTH.into()
                                            {
                                                let pid = hdr.id();
                                                let entry = self
                                                    .state
                                                    .payload_buffers
                                                    .entry(pid)
                                                    .or_default();
                                                if chk.offset() == entry.len() as i64 {
                                                    if let Some(body) = &chk.body {
                                                        entry.extend_from_slice(body);
                                                    }
                                                    if (chk.flags() & 1) == 1 {
                                                        if let Some(buf) =
                                                            self.state.payload_buffers.remove(&pid)
                                                        {
                                                            if let Ok(inner) =
                                                                sharing_nearby::Frame::decode(
                                                                    buf.as_slice(),
                                                                )
                                                            {
                                                                if inner
                                                                    .v1
                                                                    .as_ref()
                                                                    .map(|v| v.r#type())
                                                                    == Some(
                                                                        sharing_nearby::v1_frame::FrameType::Cancel,
                                                                    )
                                                                {
                                                                    info!("outbound(send): peer cancelled transfer");
                                                                    self.update_state(
                                                                        |e| e.state = State::Cancelled,
                                                                        true,
                                                                    )
                                                                    .await;
                                                                    return Err(anyhow!(
                                                                        crate::errors::AppError::NotAnError
                                                                    ));
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    msg = self.receiver.recv(), if !rx_closed => {
                        match msg {
                            Ok(channel_msg)
                                if channel_msg.id == self.state.id
                                    && channel_msg.direction != ChannelDirection::LibToFront =>
                            {
                                if let Some(ChannelAction::CancelTransfer) = &channel_msg.action {
                                    debug!("outbound(send): UI requested CancelTransfer");
                                    ui_cancel_requested = true;
                                    break;
                                }
                            }
                            Ok(_) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                rx_closed = true;
                            }
                        }
                    }
                    _ = tokio::time::sleep_until(write_deadline) => {
                        return Err(anyhow!("chunk write stalled (peer stopped reading)"));
                    }
                }
            }

            // Flush any KeepAlive acks that arrived after Stage 2 finished encoding
            // the last file chunk.
            let remaining_kas = pending_keepalive_acks.swap(0, std::sync::atomic::Ordering::AcqRel);
            if remaining_kas > 0 {
                let mut d2d_scratch = Vec::with_capacity(128);
                let mut ka_wire = Vec::with_capacity(256);
                let ack_frame = location_nearby_connections::OfflineFrame {
                    version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                    v1: Some(location_nearby_connections::V1Frame {
                        r#type: Some(FrameType::KeepAlive.into()),
                        keep_alive: Some(KeepAliveFrame { ack: Some(true) }),
                        ..Default::default()
                    }),
                };
                for _ in 0..remaining_kas {
                    self.encode_offline_wire_frame_into(&ack_frame, &mut d2d_scratch, &mut ka_wire)
                        .await?;
                    tokio::time::timeout(CHUNK_WRITE_TIMEOUT, wr.write_all(&ka_wire))
                        .await
                        .map_err(|_| anyhow!("keepalive ack write stalled"))??;
                }
            }

            tokio::time::timeout(CHUNK_WRITE_TIMEOUT, wr.flush())
                .await
                .map_err(|_| anyhow!("socket flush stalled"))??;
            Ok(())
        }
        .await;

        // Drop Stage 3 receivers/senders first so Stage 2 and Stage 1 exit immediately.
        drop(wire_rx);
        drop(wire_free_tx);
        let _ = crypto_handle.await;
        let _ = reader_handle.await;

        // Always reassemble the socket before returning.
        self.socket = Some(rd.unsplit(wr));

        if ui_cancel_requested {
            self.update_state(
                |e| {
                    e.state = State::Cancelled;
                },
                true,
            )
            .await;
            // Only send a Disconnection frame on a clean frame boundary and with
            // a short timeout so cancelling a stalled socket never hangs.
            let on_boundary = tx_buf.as_ref().is_none_or(|b| tx_pos == 0 || tx_pos >= b.len());
            if on_boundary {
                let _ = tokio::time::timeout(Duration::from_millis(500), self.disconnection()).await;
            }
            self.abort_transport();
            return Err(anyhow!(crate::errors::AppError::NotAnError));
        }

        if result.is_err() {
            self.abort_transport();
        }
        result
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

    /// After the last payload chunk, give the receiver time to finish writing
    /// the file and close the connection on its own. We drain (and discard) any
    /// trailing frames it sends — its own keep-alives / disconnection — and
    /// return as soon as the peer closes (EOF) or `grace` elapses. This prevents
    /// a fast caller from ripping the TCP socket down before the phone has
    /// finalized the transfer.
    /// Drain incoming frames until the peer closes the connection or `grace`
    /// elapses, ACKING ITS KEEPALIVES along the way — a receiver that pings
    /// every 5s (Windows) tears the session down if the pings go unanswered
    /// while it finalizes. Returns `true` if the peer closed (EOF or an
    /// explicit DISCONNECTION frame).
    /// Wait (bounded) until the transport's send queue is empty, i.e. the peer's
    /// TCP stack has acknowledged every byte. Gives up if the queue stops
    /// shrinking for 10 s. No-op where the transport can't tell (BLE).
    /// Inspect an incoming `OfflineFrame` during `wait_until_sent` or
    /// `wait_for_peer_close`: ACK KeepAlives, detect peer Disconnection (`Ok(true)`),
    /// or detect peer Cancel / PAYLOAD_CANCELED (`Err(NotAnError)` after setting
    /// `State::Cancelled`).
    async fn handle_post_send_frame(&mut self, frame: OfflineFrame) -> Result<bool, anyhow::Error> {
        use location_nearby_connections::payload_transfer_frame::control_message::EventType as CtrlEvent;
        use location_nearby_connections::v1_frame::FrameType;

        let Some(v1) = frame.v1.as_ref() else {
            return Ok(false);
        };
        match v1.r#type() {
            FrameType::KeepAlive => {
                let is_ack = v1
                    .keep_alive
                    .as_ref()
                    .and_then(|k| k.ack)
                    .unwrap_or(false);
                if !is_ack {
                    let _ = self.send_keepalive(true).await;
                }
            }
            FrameType::Disconnection => {
                debug!("peer sent DISCONNECTION during close-wait");
                return Ok(true);
            }
            FrameType::PayloadTransfer => {
                if let Some(pt) = v1.payload_transfer.as_ref() {
                    if pt.packet_type() == PacketType::Control {
                        if let Some(cm) = pt.control_message.as_ref() {
                            if cm.event() == CtrlEvent::PayloadCanceled {
                                info!("peer sent PAYLOAD_CANCELED during close-wait");
                                self.update_state(|e| e.state = State::Cancelled, true).await;
                                self.abort_transport();
                                return Err(anyhow!(crate::errors::AppError::NotAnError));
                            }
                            if cm.event() == CtrlEvent::PayloadError {
                                self.abort_transport();
                                return Err(anyhow!("peer reported PAYLOAD_ERROR during close-wait"));
                            }
                            if cm.event() == CtrlEvent::PayloadReceivedAck {
                                debug!("peer sent PAYLOAD_RECEIVED_ACK during close-wait");
                                return Ok(true);
                            }
                        }
                    } else if let (Some(hdr), Some(chk)) =
                        (pt.payload_header.as_ref(), pt.payload_chunk.as_ref())
                    {
                        if hdr.r#type() == payload_header::PayloadType::Bytes
                            && hdr.total_size() <= SANE_FRAME_LENGTH.into()
                        {
                            let pid = hdr.id();
                            let entry = self.state.payload_buffers.entry(pid).or_default();
                            if chk.offset() == entry.len() as i64 {
                                if let Some(body) = &chk.body {
                                    entry.extend_from_slice(body);
                                }
                                if (chk.flags() & 1) == 1 {
                                    if let Some(buf) = self.state.payload_buffers.remove(&pid) {
                                        if let Ok(inner) =
                                            sharing_nearby::Frame::decode(buf.as_slice())
                                        {
                                            if inner.v1.as_ref().map(|v| v.r#type())
                                                == Some(sharing_nearby::v1_frame::FrameType::Cancel)
                                            {
                                                info!("peer cancelled transfer during close-wait");
                                                self.update_state(
                                                    |e| e.state = State::Cancelled,
                                                    true,
                                                )
                                                .await;
                                                self.abort_transport();
                                                return Err(anyhow!(
                                                    crate::errors::AppError::NotAnError
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(false)
    }

    fn is_clean_close_error(e: &anyhow::Error) -> bool {
        e.chain().any(|c| {
            c.downcast_ref::<std::io::Error>().is_some_and(|io| {
                matches!(
                    io.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::BrokenPipe
                )
            })
        })
    }

    /// Wait (bounded) until the transport's send queue is empty, i.e. the peer's
    /// TCP stack has acknowledged every byte — while still ACKing incoming
    /// KeepAlive pings and honoring peer Disconnection / Cancel and UI Cancel.
    /// Returns `Ok(true)` if the peer already closed/disconnected cleanly while
    /// draining, or `Ok(false)` when the queue is drained and we should wait for
    /// peer close.
    async fn wait_until_sent(&mut self) -> Result<bool, anyhow::Error> {
        let Some(mut last) = self.socket.as_ref().and_then(|s| s.unsent_bytes()) else {
            return Ok(false);
        };
        let mut last_progress = tokio::time::Instant::now();
        let mut rx_closed = false;
        while last > 0 {
            if last_progress.elapsed() > Duration::from_secs(10) {
                warn!(
                    "send queue stuck at {last} unsent bytes for >10s; aborting transport to stop retransmissions"
                );
                self.abort_transport();
                return Err(anyhow!("send queue stalled with {last} unsent bytes"));
            }
            let tick = tokio::time::sleep(Duration::from_millis(100));
            tokio::pin!(tick);

            enum Ev {
                Tick,
                Frame(Result<Vec<u8>, anyhow::Error>),
                Cancel,
                None,
            }
            let ev = {
                let sock = self.socket.as_mut().ok_or_else(|| anyhow!("socket closed"))?;
                tokio::select! {
                    _ = &mut tick => Ev::Tick,
                    r = crate::utils::read_frame_resumable(sock, &mut self.rx_buf, SANE_FRAME_LENGTH as usize) => Ev::Frame(r),
                    msg = self.receiver.recv(), if !rx_closed => match msg {
                        Ok(cm)
                            if cm.id == self.state.id
                                && cm.direction != ChannelDirection::LibToFront
                                && cm.action == Some(ChannelAction::CancelTransfer) => Ev::Cancel,
                        Ok(_) => Ev::None,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Ev::None,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            rx_closed = true;
                            Ev::None
                        }
                    }
                }
            };

            match ev {
                Ev::Tick => {
                    let now = self
                        .socket
                        .as_ref()
                        .and_then(|s| s.unsent_bytes())
                        .unwrap_or(0);
                    if now < last {
                        last_progress = tokio::time::Instant::now();
                    }
                    last = now;
                }
                Ev::Frame(Ok(raw)) => {
                    let frame = self.decode_offline_wire_frame(&raw).await?;
                    if self.handle_post_send_frame(frame).await? {
                        return Ok(true);
                    }
                }
                Ev::Frame(Err(e)) => {
                    if Self::is_clean_close_error(&e) {
                        return Ok(true);
                    }
                    warn!("wait_until_sent: peer read error: {e}");
                    return Ok(false);
                }
                Ev::Cancel => {
                    self.update_state(|e| e.state = State::Cancelled, true).await;
                    self.abort_transport();
                    return Err(anyhow!(crate::errors::AppError::NotAnError));
                }
                Ev::None => {}
            }
        }
        debug!("send queue drained");
        Ok(false)
    }

    async fn wait_for_peer_close(&mut self, grace: Duration) -> Result<bool, anyhow::Error> {
        let deadline = tokio::time::Instant::now() + grace;
        let mut rx_closed = false;
        loop {
            enum Ev {
                Timeout,
                Frame(Result<Vec<u8>, anyhow::Error>),
                Cancel,
                None,
            }
            let ev = {
                let sock = self.socket.as_mut().ok_or_else(|| anyhow!("socket closed"))?;
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => Ev::Timeout,
                    r = crate::utils::read_frame_resumable(sock, &mut self.rx_buf, SANE_FRAME_LENGTH as usize) => Ev::Frame(r),
                    msg = self.receiver.recv(), if !rx_closed => match msg {
                        Ok(cm)
                            if cm.id == self.state.id
                                && cm.direction != ChannelDirection::LibToFront
                                && cm.action == Some(ChannelAction::CancelTransfer) => Ev::Cancel,
                        Ok(_) => Ev::None,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Ev::None,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            rx_closed = true;
                            Ev::None
                        }
                    }
                }
            };

            match ev {
                Ev::Timeout => return Ok(false),
                Ev::Frame(Err(e)) => {
                    let closed = Self::is_clean_close_error(&e);
                    if !closed {
                        warn!("close-wait: peer sent something other than a hang-up: {e}");
                    }
                    return Ok(closed);
                }
                Ev::Frame(Ok(raw)) => match self.decode_offline_wire_frame(&raw).await {
                    Ok(frame) => {
                        if self.handle_post_send_frame(frame).await? {
                            return Ok(true);
                        }
                    }
                    Err(e) => {
                        warn!("close-wait: peer sent undecodable frame: {e}");
                        return Ok(false);
                    }
                },
                Ev::Cancel => {
                    self.update_state(|e| e.state = State::Cancelled, true).await;
                    let _ = tokio::time::timeout(Duration::from_millis(500), self.disconnection())
                        .await;
                    self.abort_transport();
                    return Err(anyhow!(crate::errors::AppError::NotAnError));
                }
                Ev::None => {}
            }
        }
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
            &client_key,
            &client_hmac_key,
            &server_key,
            &server_hmac_key,
        )?;

        self.update_state(
            |e| {
                e.decrypt_key = Some(server_key);
                e.recv_hmac_key = Some(server_hmac_key);
                e.encrypt_key = Some(client_key);
                e.send_hmac_key = Some(client_hmac_key);
                e.crypto = Some(session_crypto);
                e.raw_auth_token = Some(auth_string.clone());
                e.pin_code = Some(to_four_digit_string(&auth_string));
                e.encryption_done = true;

                if let Some(ref mut tm) = e.transfer_metadata {
                    tm.pin_code = Some(to_four_digit_string(&auth_string));
                }
            },
            true,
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
                index: Some(0),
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
                index: Some(1),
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

    /// Encode an `OfflineFrame` into its length-prefixed wire bytes (encrypting
    /// and advancing `server_seq` unless `plaintext_channel` is active).
    async fn encode_offline_wire_frame(
        &mut self,
        frame: &OfflineFrame,
    ) -> Result<Vec<u8>, anyhow::Error> {
        let mut wire = Vec::new();
        let mut scratch = Vec::new();
        self.encode_offline_wire_frame_into(frame, &mut scratch, &mut wire)
            .await?;
        Ok(wire)
    }

    async fn encode_offline_wire_frame_into(
        &mut self,
        frame: &OfflineFrame,
        d2d_scratch: &mut Vec<u8>,
        wire: &mut Vec<u8>,
    ) -> Result<(), anyhow::Error> {
        if self.plaintext_channel {
            let len = frame.encoded_len();
            wire.clear();
            wire.reserve(4 + len);
            wire.extend_from_slice(&(len as u32).to_be_bytes());
            frame.encode(wire)?;
            return Ok(());
        }
        let seq = self.get_server_seq_inc().await;
        let crypto = self
            .state
            .crypto
            .as_ref()
            .ok_or_else(|| anyhow!("session crypto not initialized"))?;
        crypto.encode_offline_frame_wire(seq, frame, d2d_scratch, wire)
    }

    async fn encrypt_and_send(&mut self, frame: &OfflineFrame) -> Result<(), anyhow::Error> {
        let wire = self.encode_offline_wire_frame(frame).await?;
        let sock = self.sock_mut()?;
        sock.write_all(&wire).await?;
        sock.flush().await?;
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

        let sock = self.sock_mut()?;
        sock.write_all(&prefixed_length).await?;
        sock.flush().await?;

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

        let _ = self.sender.send(ChannelMessage {
            id: self.state.id.clone(),
            direction: ChannelDirection::LibToFront,
            rtype: Some(TransferType::Outbound),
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

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
    use tokio::net::TcpListener;
    use tokio::sync::broadcast;

    use super::*;
    use crate::hdl::InboundRequest;

    /// Minimal migratable test stream that starts as a low-bandwidth `DuplexStream`
    /// (simulating BLE/RFCOMM) and upgrades to a real loopback `TcpStream`.
    #[derive(Debug)]
    enum TestStream {
        LowBw(DuplexStream),
        Tcp(TcpStream),
    }

    impl WifiUpgradable for TestStream {
        fn is_low_bandwidth(&self) -> bool {
            matches!(self, TestStream::LowBw(_))
        }
        fn upgrade_to_tcp(&mut self, tcp: TcpStream) -> bool {
            *self = TestStream::Tcp(tcp);
            true
        }
        fn unsent_bytes(&self) -> Option<usize> {
            match self {
                TestStream::Tcp(s) => tcp_unsent_bytes(s),
                TestStream::LowBw(_) => None,
            }
        }
        fn abort_transport(&self) {
            if let TestStream::Tcp(s) = self {
                abort_tcp_socket(s);
            }
        }
    }

    impl AsyncRead for TestStream {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            match self.get_mut() {
                TestStream::LowBw(s) => Pin::new(s).poll_read(cx, buf),
                TestStream::Tcp(s) => Pin::new(s).poll_read(cx, buf),
            }
        }
    }

    impl AsyncWrite for TestStream {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            match self.get_mut() {
                TestStream::LowBw(s) => Pin::new(s).poll_write(cx, buf),
                TestStream::Tcp(s) => Pin::new(s).poll_write(cx, buf),
            }
        }
        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            match self.get_mut() {
                TestStream::LowBw(s) => Pin::new(s).poll_flush(cx),
                TestStream::Tcp(s) => Pin::new(s).poll_flush(cx),
            }
        }
        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            match self.get_mut() {
                TestStream::LowBw(s) => Pin::new(s).poll_shutdown(cx),
                TestStream::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            }
        }
    }

    struct MockPeerCrypto {
        decrypt_key: Vec<u8>,
        recv_hmac_key: Vec<u8>,
        encrypt_key: Vec<u8>,
        send_hmac_key: Vec<u8>,
        recv_seq: i32,
        send_seq: i32,
    }

    impl MockPeerCrypto {
        async fn server_handshake<S: AsyncRead + AsyncWrite + Unpin>(
            stream: &mut S,
        ) -> Result<Self, anyhow::Error> {
            // 1. Read ConnectionRequest
            let _conn_req = read_plain_frame(stream).await?;
            // 2. Read Ukey2ClientInit
            let client_init_raw = read_plain_frame(stream).await?;
            let ci_msg = Ukey2Message::decode(&*client_init_raw)?;
            assert_eq!(ci_msg.message_type(), ukey2_message::Type::ClientInit);

            // 3. Send Ukey2ServerInit
            let (priv_key, pub_key) = gen_ecdsa_keypair();
            let ep = pub_key.to_encoded_point(false);
            let pkey = GenericPublicKey {
                r#type: PublicKeyType::EcP256.into(),
                ec_p256_public_key: Some(EcP256PublicKey {
                    x: encode_point(Bytes::from(ep.x().unwrap().to_vec()))?,
                    y: encode_point(Bytes::from(ep.y().unwrap().to_vec()))?,
                }),
                ..Default::default()
            };
            let server_init_raw = Ukey2Message {
                message_type: Some(ukey2_message::Type::ServerInit.into()),
                message_data: Some(
                    Ukey2ServerInit {
                        version: Some(1),
                        random: Some(gen_random(32)),
                        handshake_cipher: Some(Ukey2HandshakeCipher::P256Sha512.into()),
                        public_key: Some(pkey.encode_to_vec()),
                    }
                    .encode_to_vec(),
                ),
            }
            .encode_to_vec();
            send_plain_frame(stream, &server_init_raw).await?;

            // 4. Read Ukey2ClientFinish
            let cf_raw = read_plain_frame(stream).await?;
            let cf_msg = Ukey2Message::decode(&*cf_raw)?;
            let cf = Ukey2ClientFinished::decode(cf_msg.message_data())?;
            let client_pk_proto = GenericPublicKey::decode(cf.public_key())?;
            let client_ec = client_pk_proto.ec_p256_public_key.unwrap();
            let client_pk = p256_public_key(&client_ec.x, &client_ec.y)?;

            // Derive UKEY2 keys (server perspective: decrypt client, encrypt server)
            let dhs = diffie_hellman(priv_key.to_nonzero_scalar(), client_pk.as_affine());
            let derived = Sha256::digest(dhs.raw_secret_bytes());
            let mut ukey_info = Vec::new();
            ukey_info.extend_from_slice(&client_init_raw);
            ukey_info.extend_from_slice(&server_init_raw);
            let next_secret = hkdf_extract_expand(b"UKEY2 v1 next", &derived, &ukey_info, 32)?;
            let salt = hex::decode(
                "82AA55A0D397F88346CA1CEE8D3909B95F13FA7DEB1D4AB38376B8256DA85510",
            )?;
            let d2d_client = hkdf_extract_expand(&salt, &next_secret, b"client", 32)?;
            let d2d_server = hkdf_extract_expand(&salt, &next_secret, b"server", 32)?;
            let key_salt = hex::decode(
                "BF9D2A53C63616D75DB0A7165B91C1EF73E537F2427405FA23610A4BE657642E",
            )?;
            let client_key = hkdf_extract_expand(&key_salt, &d2d_client, b"ENC:2", 32)?;
            let client_hmac = hkdf_extract_expand(&key_salt, &d2d_client, b"SIG:1", 32)?;
            let server_key = hkdf_extract_expand(&key_salt, &d2d_server, b"ENC:2", 32)?;
            let server_hmac = hkdf_extract_expand(&key_salt, &d2d_server, b"SIG:1", 32)?;

            // 5. Read client's ConnectionResponse, send server's ConnectionResponse(Accept)
            let _client_conn_resp = read_plain_frame(stream).await?;
            let server_conn_resp = OfflineFrame {
                version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                v1: Some(location_nearby_connections::V1Frame {
                    r#type: Some(
                        location_nearby_connections::v1_frame::FrameType::ConnectionResponse.into(),
                    ),
                    connection_response: Some(location_nearby_connections::ConnectionResponseFrame {
                        response: Some(ResponseStatus::Accept.into()),
                        os_info: Some(location_nearby_connections::OsInfo {
                            r#type: Some(
                                location_nearby_connections::os_info::OsType::Android.into(),
                            ),
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            };
            send_plain_frame(stream, &server_conn_resp.encode_to_vec()).await?;

            Ok(Self {
                decrypt_key: client_key,
                recv_hmac_key: client_hmac,
                encrypt_key: server_key,
                send_hmac_key: server_hmac,
                recv_seq: 0,
                send_seq: 0,
            })
        }

        async fn send_offline<S: AsyncWrite + Unpin>(
            &mut self,
            stream: &mut S,
            frame: &OfflineFrame,
        ) -> Result<(), anyhow::Error> {
            self.send_seq += 1;
            let d2d = DeviceToDeviceMessage {
                sequence_number: Some(self.send_seq),
                message: Some(frame.encode_to_vec()),
            };
            let iv = gen_random(16);
            let mut cipher =
                Cipher::new_256(&self.encrypt_key[..AES_256_KEY_LEN].try_into().unwrap());
            cipher.set_auto_padding(true);
            let encrypted = cipher.cbc_encrypt(&iv, &d2d.encode_to_vec());
            let hb = HeaderAndBody {
                body: encrypted,
                header: Header {
                    encryption_scheme: EncScheme::Aes256Cbc.into(),
                    signature_scheme: SigScheme::HmacSha256.into(),
                    iv: Some(iv),
                    public_metadata: Some(
                        GcmMetadata {
                            r#type: Type::DeviceToDeviceMessage.into(),
                            version: Some(1),
                        }
                        .encode_to_vec(),
                    ),
                    ..Default::default()
                },
            };
            let hb_bytes = hb.encode_to_vec();
            let mut hmac = HmacSha256::new_from_slice(&self.send_hmac_key)?;
            hmac.update(&hb_bytes);
            let smsg = SecureMessage {
                header_and_body: hb_bytes,
                signature: hmac.finalize().into_bytes().to_vec(),
            };
            send_plain_frame(stream, &smsg.encode_to_vec()).await
        }

        async fn recv_offline<S: AsyncRead + Unpin>(
            &mut self,
            stream: &mut S,
        ) -> Result<OfflineFrame, anyhow::Error> {
            let raw = read_plain_frame(stream).await?;
            let smsg = SecureMessage::decode(&*raw)?;
            let mut hmac = HmacSha256::new_from_slice(&self.recv_hmac_key)?;
            hmac.update(&smsg.header_and_body);
            hmac.verify_slice(&smsg.signature)
                .map_err(|_| anyhow!("mock peer hmac mismatch"))?;
            let hb = HeaderAndBody::decode(&*smsg.header_and_body)?;
            let mut cipher =
                Cipher::new_256(&self.decrypt_key[..AES_256_KEY_LEN].try_into().unwrap());
            cipher.set_auto_padding(true);
            let dec = cipher.cbc_decrypt(hb.header.iv(), &hb.body);
            let d2d = DeviceToDeviceMessage::decode(&*dec)?;
            self.recv_seq += 1;
            assert_eq!(
                d2d.sequence_number(),
                self.recv_seq,
                "sender sequence number must stay strictly monotonic"
            );
            Ok(OfflineFrame::decode(d2d.message())?)
        }

        async fn send_sharing<S: AsyncWrite + Unpin>(
            &mut self,
            stream: &mut S,
            frame: &sharing_nearby::Frame,
        ) -> Result<(), anyhow::Error> {
            let bytes = frame.encode_to_vec();
            let pid = rand::rng().random_range(1..=i64::MAX);
            let hdr = PayloadHeader {
                id: Some(pid),
                r#type: Some(payload_header::PayloadType::Bytes.into()),
                total_size: Some(bytes.len() as i64),
                is_sensitive: Some(false),
                ..Default::default()
            };
            let f1 = OfflineFrame {
                version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                v1: Some(location_nearby_connections::V1Frame {
                    r#type: Some(
                        location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                    ),
                    payload_transfer: Some(PayloadTransferFrame {
                        packet_type: Some(PacketType::Data.into()),
                        payload_chunk: Some(PayloadChunk {
                            offset: Some(0),
                            flags: Some(0),
                            body: Some(bytes.clone()),
                            index: Some(0),
                            ..Default::default()
                        }),
                        payload_header: Some(hdr.clone()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            };
            let f2 = OfflineFrame {
                version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                v1: Some(location_nearby_connections::V1Frame {
                    r#type: Some(
                        location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                    ),
                    payload_transfer: Some(PayloadTransferFrame {
                        packet_type: Some(PacketType::Data.into()),
                        payload_chunk: Some(PayloadChunk {
                            offset: Some(bytes.len() as i64),
                            flags: Some(1),
                            body: Some(vec![]),
                            index: Some(1),
                            ..Default::default()
                        }),
                        payload_header: Some(hdr),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            };
            self.send_offline(stream, &f1).await?;
            self.send_offline(stream, &f2).await
        }

        async fn recv_sharing<S: AsyncRead + Unpin>(
            &mut self,
            stream: &mut S,
        ) -> Result<sharing_nearby::Frame, anyhow::Error> {
            let mut buf = Vec::new();
            loop {
                let f = self.recv_offline(stream).await?;
                let v1 = f.v1.unwrap();
                if v1.r#type() == location_nearby_connections::v1_frame::FrameType::KeepAlive {
                    continue;
                }
                let pt = v1.payload_transfer.unwrap();
                let chk = pt.payload_chunk.unwrap();
                if let Some(ref b) = chk.body {
                    buf.extend_from_slice(b);
                }
                if (chk.flags() & 1) == 1 {
                    return Ok(sharing_nearby::Frame::decode(buf.as_slice())?);
                }
            }
        }
    }

    fn make_temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "rqs_test_{}_{}_{}",
            std::process::id(),
            rand::rng().random::<u32>(),
            name
        ));
        let mut f = File::create(&path).unwrap();
        f.write_all(bytes).unwrap();
        f.flush().unwrap();
        path
    }

    #[tokio::test]
    async fn large_file_transfer_replies_to_mid_transfer_keepalives_and_completes() {
        // 3 MiB deterministic payload (~48 chunks of 64 KiB)
        let payload_bytes: Vec<u8> = (0..(3 * 1024 * 1024))
            .map(|i| ((i * 31 + 17) & 0xff) as u8)
            .collect();
        let file_path = make_temp_file("large_3mb.bin", &payload_bytes);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let expected = payload_bytes.clone();
        let peer_task = tokio::spawn(async move {
            let (mut srv, _) = listener.accept().await.unwrap();
            let mut crypto = MockPeerCrypto::server_handshake(&mut srv).await.unwrap();

            // PairedKeyEncryption exchange
            let _pke = crypto.recv_sharing(&mut srv).await.unwrap();
            crypto
                .send_sharing(
                    &mut srv,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(
                                sharing_nearby::v1_frame::FrameType::PairedKeyEncryption.into(),
                            ),
                            paired_key_encryption: Some(sharing_nearby::PairedKeyEncryptionFrame {
                                secret_id_hash: Some(vec![0; 6]),
                                signed_data: Some(vec![0; 72]),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            // PairedKeyResult exchange
            let _pkr = crypto.recv_sharing(&mut srv).await.unwrap();
            crypto
                .send_sharing(
                    &mut srv,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(
                                sharing_nearby::v1_frame::FrameType::PairedKeyResult.into(),
                            ),
                            paired_key_result: Some(sharing_nearby::PairedKeyResultFrame {
                                status: Some(paired_key_result_frame::Status::Unable.into()),
                                os_type: Some(1),
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            // Receive Introduction + sender's Accept
            let intro = crypto.recv_sharing(&mut srv).await.unwrap();
            assert_eq!(
                intro.v1.unwrap().introduction.unwrap().file_metadata[0].size(),
                expected.len() as i64
            );
            let _sender_accept = crypto.recv_sharing(&mut srv).await.unwrap();

            // Send receiver's Accept
            crypto
                .send_sharing(
                    &mut srv,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                            connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                                status: Some(
                                    sharing_nearby::connection_response_frame::Status::Accept
                                        .into(),
                                ),
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            // Receive all file chunks while injecting KeepAlive pings mid-transfer!
            let mut received = Vec::with_capacity(expected.len());
            let mut expected_chunk_idx = 0i32;
            let mut keepalive_acks_seen = 0usize;
            let mut pings_sent = 0usize;
            let keepalive_ping = OfflineFrame {
                version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                v1: Some(location_nearby_connections::V1Frame {
                    r#type: Some(location_nearby_connections::v1_frame::FrameType::KeepAlive.into()),
                    keep_alive: Some(KeepAliveFrame { ack: Some(false) }),
                    ..Default::default()
                }),
            };

            loop {
                let f = crypto.recv_offline(&mut srv).await.unwrap();
                let v1 = f.v1.unwrap();
                match v1.r#type() {
                    location_nearby_connections::v1_frame::FrameType::KeepAlive => {
                        if v1.keep_alive.and_then(|k| k.ack) == Some(true) {
                            keepalive_acks_seen += 1;
                        }
                    }
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer => {
                        let pt = v1.payload_transfer.unwrap();
                        let chk = pt.payload_chunk.unwrap();
                        assert_eq!(chk.offset(), received.len() as i64);
                        assert_eq!(chk.index(), expected_chunk_idx);
                        expected_chunk_idx += 1;
                        if let Some(ref body) = chk.body {
                            received.extend_from_slice(body);
                        }
                        if matches!(expected_chunk_idx, 5 | 20 | 35) {
                            crypto.send_offline(&mut srv, &keepalive_ping).await.unwrap();
                            pings_sent += 1;
                        }
                        if (chk.flags() & 1) == 1 {
                            break;
                        }
                    }
                    other => panic!("unexpected frame during transfer: {other:?}"),
                }
            }

            // Drain any remaining KeepAlive ACK before closing cleanly.
            while keepalive_acks_seen < pings_sent {
                let f = tokio::time::timeout(
                    Duration::from_secs(3),
                    crypto.recv_offline(&mut srv),
                )
                .await
                .expect("expected KeepAlive ACK from sender")
                .unwrap();
                let v1 = f.v1.unwrap();
                if v1.r#type() == location_nearby_connections::v1_frame::FrameType::KeepAlive
                    && v1.keep_alive.and_then(|k| k.ack) == Some(true)
                {
                    keepalive_acks_seen += 1;
                }
            }

            assert_eq!(received, expected, "3 MiB file bytes must match exactly");
            assert_eq!(keepalive_acks_seen, 3, "sender must ACK all 3 mid-transfer KeepAlives");
            drop(srv);
        });

        let (tx, _rx) = broadcast::channel(64);
        let client_sock = TcpStream::connect(addr).await.unwrap();
        let mut or = OutboundRequest::new(
            *b"TEST",
            client_sock,
            "peer-1".into(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "MockAndroid".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.send_connection_request().await.unwrap();
        or.send_ukey2_client_init().await.unwrap();

        loop {
            match or.handle().await {
                Ok(()) => {
                    if or.state.state == State::Finished {
                        break;
                    }
                }
                Err(_) if or.state.state == State::Finished => break,
                Err(e) => panic!("outbound failed unexpectedly: {e} ({:?})", or.state.state),
            }
        }

        peer_task.await.unwrap();
        assert_eq!(or.state.state, State::Finished);
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn zero_byte_file_sends_last_chunk_and_completes() {
        let file_path = make_temp_file("empty_zero.txt", b"");
        let dl_dir = std::env::temp_dir().join(format!(
            "rqs_test_dl_{}_{}",
            std::process::id(),
            rand::rng().random::<u32>()
        ));
        std::fs::create_dir_all(&dl_dir).unwrap();
        {
            let mut g = crate::CUSTOM_DOWNLOAD.write().unwrap();
            *g = Some(dl_dir.clone());
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let (in_tx, mut in_rx) = broadcast::channel::<ChannelMessage>(64);
        let in_tx_auto = in_tx.clone();
        let auto_accept = tokio::spawn(async move {
            while let Ok(msg) = in_rx.recv().await {
                if msg.state == Some(State::WaitingForUserConsent) {
                    let _ = in_tx_auto.send(ChannelMessage {
                        id: msg.id,
                        direction: ChannelDirection::FrontToLib,
                        action: Some(ChannelAction::AcceptTransfer),
                        ..Default::default()
                    });
                }
            }
        });

        let inbound_task = tokio::spawn(async move {
            let (srv, peer) = listener.accept().await.unwrap();
            let mut ir = InboundRequest::new(srv, peer.to_string(), in_tx);
            loop {
                match ir.handle().await {
                    Ok(()) => {}
                    Err(_) => break,
                }
            }
            ir.state.state
        });

        let (out_tx, _out_rx) = broadcast::channel(64);
        let client_sock = TcpStream::connect(addr).await.unwrap();
        let mut or = OutboundRequest::new(
            *b"ZERO",
            client_sock,
            "peer-zero".into(),
            out_tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "MockReceiver".into(),
                device_type: DeviceType::Laptop,
            },
        );
        or.send_connection_request().await.unwrap();
        or.send_ukey2_client_init().await.unwrap();

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match or.handle().await {
                    Ok(()) if or.state.state == State::Finished => break,
                    Ok(()) => {}
                    Err(_) if or.state.state == State::Finished => break,
                    Err(e) => panic!("0-byte outbound error: {e}"),
                }
            }
        })
        .await
        .expect("0-byte transfer must not hang");

        let in_state = tokio::time::timeout(Duration::from_secs(5), inbound_task)
            .await
            .unwrap()
            .unwrap();
        auto_accept.abort();
        assert_eq!(in_state, State::Finished);
        assert_eq!(or.state.state, State::Finished);

        let _ = std::fs::remove_file(&file_path);
        let _ = std::fs::remove_dir_all(&dl_dir);
    }

    #[tokio::test]
    async fn truncated_file_returns_error_instead_of_infinite_loop() {
        // Create a 128 KiB file, open it, then truncate it to 1 KiB while total_size says 128 KiB.
        let file_path = make_temp_file("shrunk.bin", &vec![0xAA; 128 * 1024]);
        let file = File::open(&file_path).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&file_path)
            .unwrap()
            .write_all(&[0xBB; 1024])
            .unwrap();

        let (client_dup, mut server_dup) = tokio::io::duplex(256 * 1024);
        // Drain server side so writes don't block.
        let drainer = tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while tokio::io::AsyncReadExt::read(&mut server_dup, &mut buf)
                .await
                .unwrap_or(0)
                > 0
            {}
        });

        let (tx, _rx) = broadcast::channel(16);
        let mut or = OutboundRequest::new(
            *b"TRNC",
            TestStream::LowBw(client_dup),
            "peer-trunc".into(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "Mock".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.plaintext_channel = true;
        or.state.transferred_files.insert(
            42,
            InternalFileInfo {
                payload_id: 42,
                file_url: file_path.clone(),
                bytes_transferred: 0,
                total_size: 128 * 1024,
                file: Some(file),
            },
        );

        let res = tokio::time::timeout(
            Duration::from_secs(3),
            or.send_all_files(vec![42], 64 * 1024),
        )
        .await
        .expect("must fail fast instead of looping infinitely");
        assert!(res.is_err(), "truncated file must return Err");
        assert!(res.unwrap_err().to_string().contains("unexpected EOF"));

        drainer.abort();
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn peer_cancel_mid_transfer_stops_immediately() {
        let payload_bytes = vec![0x5Au8; 2 * 1024 * 1024];
        let file_path = make_temp_file("cancel_mid.bin", &payload_bytes);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let peer_task = tokio::spawn(async move {
            let (mut srv, _) = listener.accept().await.unwrap();
            let mut crypto = MockPeerCrypto::server_handshake(&mut srv).await.unwrap();

            let _pke = crypto.recv_sharing(&mut srv).await.unwrap();
            crypto
                .send_sharing(
                    &mut srv,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(
                                sharing_nearby::v1_frame::FrameType::PairedKeyEncryption.into(),
                            ),
                            paired_key_encryption: Some(sharing_nearby::PairedKeyEncryptionFrame {
                                secret_id_hash: Some(vec![0; 6]),
                                signed_data: Some(vec![0; 72]),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            let _pkr = crypto.recv_sharing(&mut srv).await.unwrap();
            crypto
                .send_sharing(
                    &mut srv,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(
                                sharing_nearby::v1_frame::FrameType::PairedKeyResult.into(),
                            ),
                            paired_key_result: Some(sharing_nearby::PairedKeyResultFrame {
                                status: Some(paired_key_result_frame::Status::Unable.into()),
                                os_type: Some(1),
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            let _intro = crypto.recv_sharing(&mut srv).await.unwrap();
            let _sender_accept = crypto.recv_sharing(&mut srv).await.unwrap();
            crypto
                .send_sharing(
                    &mut srv,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                            connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                                status: Some(
                                    sharing_nearby::connection_response_frame::Status::Accept
                                        .into(),
                                ),
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            // Read 1 chunk, then send PAYLOAD_CANCELED control frame!
            let f = crypto.recv_offline(&mut srv).await.unwrap();
            let pid = f
                .v1
                .unwrap()
                .payload_transfer
                .unwrap()
                .payload_header
                .unwrap()
                .id();
            let cancel = OfflineFrame {
                version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                v1: Some(location_nearby_connections::V1Frame {
                    r#type: Some(
                        location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                    ),
                    payload_transfer: Some(PayloadTransferFrame {
                        packet_type: Some(PacketType::Control.into()),
                        payload_header: Some(PayloadHeader {
                            id: Some(pid),
                            r#type: Some(payload_header::PayloadType::File.into()),
                            ..Default::default()
                        }),
                        control_message: Some(
                            location_nearby_connections::payload_transfer_frame::ControlMessage {
                                event: Some(
                                    location_nearby_connections::payload_transfer_frame::control_message::EventType::PayloadCanceled.into(),
                                ),
                                offset: Some(0),
                            },
                        ),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            };
            crypto.send_offline(&mut srv, &cancel).await.unwrap();
            // Keep reading briefly until sender closes.
            while crypto.recv_offline(&mut srv).await.is_ok() {}
        });

        let (tx, _rx) = broadcast::channel(64);
        let client_sock = TcpStream::connect(addr).await.unwrap();
        let mut or = OutboundRequest::new(
            *b"CNCL",
            client_sock,
            "peer-cancel".into(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "MockAndroid".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.send_connection_request().await.unwrap();
        or.send_ukey2_client_init().await.unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match or.handle().await {
                    Ok(()) => {}
                    Err(_) => break,
                }
            }
        })
        .await
        .expect("sender must abort promptly on PAYLOAD_CANCELED");

        assert_eq!(or.state.state, State::Cancelled);
        drop(or);
        let _ = peer_task.await;
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn mid_handshake_wifi_lan_bwu_upgrades_before_consent_for_large_file() {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::{
            Medium as UpMedium, WifiLanSocket,
        };
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::{
            EventType, UpgradePathInfo,
        };

        // > 1 MiB file (would fail on BLE if BWU did not upgrade!)
        let payload_bytes: Vec<u8> = (0..(1536 * 1024))
            .map(|i| ((i * 13 + 7) & 0xff) as u8)
            .collect();
        let file_path = make_temp_file("bwu_large.bin", &payload_bytes);

        let (client_ble, mut server_ble) = tokio::io::duplex(64 * 1024);
        let bwu_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bwu_port = bwu_listener.local_addr().unwrap().port();

        let expected = payload_bytes.clone();
        let peer_task = tokio::spawn(async move {
            let mut crypto = MockPeerCrypto::server_handshake(&mut server_ble)
                .await
                .unwrap();

            // PairedKeyEncryption exchange on BLE
            let _pke = crypto.recv_sharing(&mut server_ble).await.unwrap();
            crypto
                .send_sharing(
                    &mut server_ble,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(
                                sharing_nearby::v1_frame::FrameType::PairedKeyEncryption.into(),
                            ),
                            paired_key_encryption: Some(sharing_nearby::PairedKeyEncryptionFrame {
                                secret_id_hash: Some(vec![0; 6]),
                                signed_data: Some(vec![0; 72]),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();
            let _pkr = crypto.recv_sharing(&mut server_ble).await.unwrap();

            // Offer WIFI_LAN BWU BEFORE user consent (just like Android Quick Share does!)
            let offer = OutboundRequest::<TestStream>::bwu_frame(
                EventType::UpgradePathAvailable,
                Some(UpgradePathInfo {
                    medium: Some(UpMedium::WifiLan.into()),
                    wifi_lan_socket: Some(WifiLanSocket {
                        ip_address: Some(vec![127, 0, 0, 1]),
                        wifi_port: Some(bwu_port as i32),
                    }),
                    supports_client_introduction_ack: Some(true),
                    ..Default::default()
                }),
                None,
            );
            crypto.send_offline(&mut server_ble, &offer).await.unwrap();

            // Sender must connect IMMEDIATELY (before consent!) to our WIFI_LAN TCP socket!
            let (mut tcp, _) = tokio::time::timeout(Duration::from_secs(5), bwu_listener.accept())
                .await
                .expect("sender must accept mid-handshake WIFI_LAN upgrade before consent")
                .unwrap();
            let _intro = read_plain_frame(&mut tcp).await.unwrap();
            send_plain_frame(
                &mut tcp,
                &OutboundRequest::<TestStream>::bwu_ack_frame().encode_to_vec(),
            )
            .await
            .unwrap();

            // Drain BLE prior channel: read sender's LAST_WRITE, send SAFE_TO_CLOSE + LAST_WRITE, read SAFE_TO_CLOSE
            let lw = crypto.recv_offline(&mut server_ble).await.unwrap();
            assert_eq!(
                lw.v1
                    .unwrap()
                    .bandwidth_upgrade_negotiation
                    .unwrap()
                    .event_type(),
                EventType::LastWriteToPriorChannel
            );
            crypto
                .send_offline(
                    &mut server_ble,
                    &OutboundRequest::<TestStream>::bwu_frame(
                        EventType::SafeToClosePriorChannel,
                        None,
                        None,
                    ),
                )
                .await
                .unwrap();
            crypto
                .send_offline(
                    &mut server_ble,
                    &OutboundRequest::<TestStream>::bwu_frame(
                        EventType::LastWriteToPriorChannel,
                        None,
                        None,
                    ),
                )
                .await
                .unwrap();
            let stc = crypto.recv_offline(&mut server_ble).await.unwrap();
            assert_eq!(
                stc.v1
                    .unwrap()
                    .bandwidth_upgrade_negotiation
                    .unwrap()
                    .event_type(),
                EventType::SafeToClosePriorChannel
            );
            drop(server_ble);

            // Continue session OVER TCP: send PairedKeyResult -> receive Introduction + sender Accept -> send Accept
            crypto
                .send_sharing(
                    &mut tcp,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(
                                sharing_nearby::v1_frame::FrameType::PairedKeyResult.into(),
                            ),
                            paired_key_result: Some(sharing_nearby::PairedKeyResultFrame {
                                status: Some(paired_key_result_frame::Status::Unable.into()),
                                os_type: Some(1),
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            let _intro = crypto.recv_sharing(&mut tcp).await.unwrap();
            let _sender_accept = crypto.recv_sharing(&mut tcp).await.unwrap();

            crypto
                .send_sharing(
                    &mut tcp,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                            connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                                status: Some(
                                    sharing_nearby::connection_response_frame::Status::Accept
                                        .into(),
                                ),
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            // Receive the 1.5 MiB file over the upgraded TCP socket!
            let mut received = Vec::with_capacity(expected.len());
            loop {
                let f = crypto.recv_offline(&mut tcp).await.unwrap();
                let v1 = f.v1.unwrap();
                if v1.r#type() == location_nearby_connections::v1_frame::FrameType::KeepAlive {
                    continue;
                }
                let pt = v1.payload_transfer.unwrap();
                let chk = pt.payload_chunk.unwrap();
                if let Some(ref b) = chk.body {
                    received.extend_from_slice(b);
                }
                if (chk.flags() & 1) == 1 {
                    break;
                }
            }
            assert_eq!(received, expected);
            drop(tcp);
        });

        let (tx, _rx) = broadcast::channel(64);
        let mut or = OutboundRequest::new(
            *b"BWUT",
            TestStream::LowBw(client_ble),
            "ble://MockAndroid".into(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "MockAndroid".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.set_mediums(vec![5, 8, 3, 2]);
        or.send_connection_request().await.unwrap();
        or.send_ukey2_client_init().await.unwrap();

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match or.handle().await {
                    Ok(()) if or.state.state == State::Finished => break,
                    Ok(()) => {}
                    Err(_) if or.state.state == State::Finished => break,
                    Err(e) => panic!("BWU outbound failed: {e} ({:?})", or.state.state),
                }
            }
        })
        .await
        .expect("BWU large file send must complete");

        peer_task.await.unwrap();
        assert_eq!(or.state.state, State::Finished);
        assert!(!or.sock().unwrap().is_low_bandwidth());
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn mid_handshake_bwu_preserves_in_flight_frames_during_drain_and_skips_unadvertised_ack() {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::{
            Medium as UpMedium, WifiLanSocket,
        };
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::{
            EventType, UpgradePathInfo,
        };

        // > 1 MiB file requiring Wi-Fi upgrade
        let payload_bytes: Vec<u8> = (0..(1200 * 1024))
            .map(|i| ((i * 29 + 3) & 0xff) as u8)
            .collect();
        let file_path = make_temp_file("bwu_drain_replay.bin", &payload_bytes);

        let (client_ble, mut server_ble) = tokio::io::duplex(64 * 1024);
        let bwu_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bwu_port = bwu_listener.local_addr().unwrap().port();

        let expected = payload_bytes.clone();
        let peer_task = tokio::spawn(async move {
            let mut crypto = MockPeerCrypto::server_handshake(&mut server_ble)
                .await
                .unwrap();

            // PairedKeyEncryption exchange on BLE
            let _pke = crypto.recv_sharing(&mut server_ble).await.unwrap();
            crypto
                .send_sharing(
                    &mut server_ble,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(
                                sharing_nearby::v1_frame::FrameType::PairedKeyEncryption.into(),
                            ),
                            paired_key_encryption: Some(sharing_nearby::PairedKeyEncryptionFrame {
                                secret_id_hash: Some(vec![0; 6]),
                                signed_data: Some(vec![0; 72]),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();
            let _pkr = crypto.recv_sharing(&mut server_ble).await.unwrap();

            // Offer WIFI_LAN with supports_client_introduction_ack = FALSE!
            let offer = OutboundRequest::<TestStream>::bwu_frame(
                EventType::UpgradePathAvailable,
                Some(UpgradePathInfo {
                    medium: Some(UpMedium::WifiLan.into()),
                    wifi_lan_socket: Some(WifiLanSocket {
                        ip_address: Some(vec![127, 0, 0, 1]),
                        wifi_port: Some(bwu_port as i32),
                    }),
                    supports_client_introduction_ack: Some(false),
                    ..Default::default()
                }),
                None,
            );
            crypto.send_offline(&mut server_ble, &offer).await.unwrap();

            // Accept TCP and read ClientIntroduction — DO NOT send ClientIntroductionAck!
            let (mut tcp, _) = tokio::time::timeout(Duration::from_secs(5), bwu_listener.accept())
                .await
                .expect("sender must connect to WIFI_LAN")
                .unwrap();
            let _intro = read_plain_frame(&mut tcp).await.unwrap();

            // Read sender's LAST_WRITE on BLE.
            let lw = crypto.recv_offline(&mut server_ble).await.unwrap();
            assert_eq!(
                lw.v1
                    .unwrap()
                    .bandwidth_upgrade_negotiation
                    .unwrap()
                    .event_type(),
                EventType::LastWriteToPriorChannel
            );

            // Send PairedKeyResult IN-FLIGHT on BLE BEFORE our LAST_WRITE!
            // Prior code silently dropped this in drain_prior_channel and hung forever.
            crypto
                .send_sharing(
                    &mut server_ble,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(
                                sharing_nearby::v1_frame::FrameType::PairedKeyResult.into(),
                            ),
                            paired_key_result: Some(sharing_nearby::PairedKeyResultFrame {
                                status: Some(paired_key_result_frame::Status::Unable.into()),
                                os_type: Some(1),
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            crypto
                .send_offline(
                    &mut server_ble,
                    &OutboundRequest::<TestStream>::bwu_frame(
                        EventType::SafeToClosePriorChannel,
                        None,
                        None,
                    ),
                )
                .await
                .unwrap();
            crypto
                .send_offline(
                    &mut server_ble,
                    &OutboundRequest::<TestStream>::bwu_frame(
                        EventType::LastWriteToPriorChannel,
                        None,
                        None,
                    ),
                )
                .await
                .unwrap();

            // Sender must send ONLY SAFE_TO_CLOSE (NOT Introduction!) on BLE after LAST_WRITE.
            let stc = crypto.recv_offline(&mut server_ble).await.unwrap();
            assert_eq!(
                stc.v1
                    .unwrap()
                    .bandwidth_upgrade_negotiation
                    .unwrap()
                    .event_type(),
                EventType::SafeToClosePriorChannel
            );
            drop(server_ble);

            // Now on TCP, immediately inject an encrypted KeepAlive (which would have been
            // swallowed if sender erroneously tried to read ClientIntroductionAck!) and then
            // receive Introduction + sender Accept that sender replayed after swapping to TCP!
            crypto
                .send_offline(
                    &mut tcp,
                    &OfflineFrame {
                        version: Some(
                            location_nearby_connections::offline_frame::Version::V1.into(),
                        ),
                        v1: Some(location_nearby_connections::V1Frame {
                            r#type: Some(
                                location_nearby_connections::v1_frame::FrameType::KeepAlive.into(),
                            ),
                            keep_alive: Some(KeepAliveFrame { ack: Some(false) }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            let _intro = crypto.recv_sharing(&mut tcp).await.unwrap();
            let _sender_accept = crypto.recv_sharing(&mut tcp).await.unwrap();

            crypto
                .send_sharing(
                    &mut tcp,
                    &sharing_nearby::Frame {
                        version: Some(sharing_nearby::frame::Version::V1.into()),
                        v1: Some(sharing_nearby::V1Frame {
                            r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                            connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                                status: Some(
                                    sharing_nearby::connection_response_frame::Status::Accept
                                        .into(),
                                ),
                            }),
                            ..Default::default()
                        }),
                    },
                )
                .await
                .unwrap();

            let mut received = Vec::with_capacity(expected.len());
            loop {
                let f = crypto.recv_offline(&mut tcp).await.unwrap();
                let v1 = f.v1.unwrap();
                if v1.r#type() == location_nearby_connections::v1_frame::FrameType::KeepAlive {
                    continue;
                }
                let pt = v1.payload_transfer.unwrap();
                let chk = pt.payload_chunk.unwrap();
                if let Some(ref b) = chk.body {
                    received.extend_from_slice(b);
                }
                if (chk.flags() & 1) == 1 {
                    break;
                }
            }
            assert_eq!(received, expected);
            drop(tcp);
        });

        let (tx, _rx) = broadcast::channel(64);
        let mut or = OutboundRequest::new(
            *b"DRAN",
            TestStream::LowBw(client_ble),
            "ble://MockAndroid".into(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "MockAndroid".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.set_mediums(vec![5, 8, 3, 2]);
        or.send_connection_request().await.unwrap();
        or.send_ukey2_client_init().await.unwrap();

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match or.handle().await {
                    Ok(()) if or.state.state == State::Finished => break,
                    Ok(()) => {}
                    Err(_) if or.state.state == State::Finished => break,
                    Err(e) => panic!("BWU drain-replay outbound failed: {e} ({:?})", or.state.state),
                }
            }
        })
        .await
        .expect("BWU with in-flight PairedKeyResult and no intro ack must complete");

        peer_task.await.unwrap();
        assert_eq!(or.state.state, State::Finished);
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn mid_handshake_wifi_lan_failure_sends_upgrade_failure() {
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::{
            Medium as UpMedium, WifiLanSocket,
        };
        use location_nearby_connections::bandwidth_upgrade_negotiation_frame::{
            EventType, UpgradePathInfo,
        };

        let file_path = make_temp_file("bwu_fail.bin", b"small");
        // Bind and immediately drop a TCP listener so we have a guaranteed refused port.
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed_listener.local_addr().unwrap().port();
        drop(closed_listener);

        let (client_ble, mut server_ble) = tokio::io::duplex(64 * 1024);

        let peer_task = tokio::spawn(async move {
            let mut crypto = MockPeerCrypto::server_handshake(&mut server_ble)
                .await
                .unwrap();
            let _pke = crypto.recv_sharing(&mut server_ble).await.unwrap();

            let offer = OutboundRequest::<TestStream>::bwu_frame(
                EventType::UpgradePathAvailable,
                Some(UpgradePathInfo {
                    medium: Some(UpMedium::WifiLan.into()),
                    wifi_lan_socket: Some(WifiLanSocket {
                        ip_address: Some(vec![127, 0, 0, 1]),
                        wifi_port: Some(closed_port as i32),
                    }),
                    supports_client_introduction_ack: Some(true),
                    ..Default::default()
                }),
                None,
            );
            crypto.send_offline(&mut server_ble, &offer).await.unwrap();

            // Sender must report UPGRADE_FAILURE so peer's BwuManager can fall back!
            let reply = tokio::time::timeout(
                Duration::from_secs(5),
                crypto.recv_offline(&mut server_ble),
            )
            .await
            .expect("expected UPGRADE_FAILURE from sender")
            .unwrap();
            let v1 = reply.v1.unwrap();
            assert_eq!(
                v1.r#type(),
                location_nearby_connections::v1_frame::FrameType::BandwidthUpgradeNegotiation
            );
            let bwu = v1.bandwidth_upgrade_negotiation.unwrap();
            assert_eq!(bwu.event_type(), EventType::UpgradeFailure);
            assert_eq!(bwu.upgrade_path_info.unwrap().medium(), UpMedium::WifiLan);
            drop(server_ble);
        });

        let (tx, _rx) = broadcast::channel(16);
        let mut or = OutboundRequest::new(
            *b"FAIL",
            TestStream::LowBw(client_ble),
            "ble://MockFail".into(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "MockFail".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.set_mediums(vec![5, 8, 3, 2]);
        or.send_connection_request().await.unwrap();
        or.send_ukey2_client_init().await.unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while or.handle().await.is_ok() {}
        })
        .await
        .expect("should finish once peer closes after receiving UPGRADE_FAILURE");

        peer_task.await.unwrap();
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn ui_cancel_during_backpressured_send_aborts_immediately() {
        let payload_bytes = vec![0xCCu8; 512 * 1024];
        let file_path = make_temp_file("stalled_cancel.bin", &payload_bytes);

        // Tiny 4 KiB duplex buffer and a peer that NEVER reads -> write immediately blocks mid-frame!
        let (client_dup, _silent_server) = tokio::io::duplex(4 * 1024);
        let (tx, _rx) = broadcast::channel(16);

        let mut or = OutboundRequest::new(
            *b"STAL",
            TestStream::LowBw(client_dup),
            "peer-stalled".into(),
            tx.clone(),
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "SilentPeer".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.plaintext_channel = true;
        or.state.transferred_files.insert(
            99,
            InternalFileInfo {
                payload_id: 99,
                file_url: file_path.clone(),
                bytes_transferred: 0,
                total_size: payload_bytes.len() as i64,
                file: Some(File::open(&file_path).unwrap()),
            },
        );

        let tx_cancel = tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = tx_cancel.send(ChannelMessage {
                id: "peer-stalled".into(),
                direction: ChannelDirection::FrontToLib,
                action: Some(ChannelAction::CancelTransfer),
                ..Default::default()
            });
        });

        let res = tokio::time::timeout(
            Duration::from_secs(2),
            or.send_all_files(vec![99], 64 * 1024),
        )
        .await
        .expect("UI cancel on a backpressured socket must NOT hang");
        assert!(res.is_err());
        assert_eq!(or.state.state, State::Cancelled);
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn process_offline_frame_handles_control_payload_canceled_and_error() {
        use location_nearby_connections::payload_transfer_frame::control_message::EventType as CtrlEvent;
        use location_nearby_connections::payload_transfer_frame::ControlMessage;

        // 1. PAYLOAD_CANCELED with NO payload_chunk and NO payload_header
        let (client_dup, _server_dup) = tokio::io::duplex(4 * 1024);
        let (tx, _rx) = broadcast::channel(16);
        let mut or = OutboundRequest::new(
            *b"CTRL",
            TestStream::LowBw(client_dup),
            "peer-ctrl-cancel".into(),
            tx,
            OutboundPayload::Files(vec![]),
            RemoteDeviceInfo {
                name: "Mock".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.plaintext_channel = true;

        let cancel_frame = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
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

        let res = or.process_offline_frame(&cancel_frame).await;
        let err = res.expect_err("PAYLOAD_CANCELED must abort");
        assert!(
            matches!(err.downcast_ref(), Some(crate::errors::AppError::NotAnError)),
            "expected AppError::NotAnError, got: {err}"
        );
        assert_eq!(or.state.state, State::Cancelled);

        // 2. PAYLOAD_ERROR with NO payload_chunk
        let (client_dup2, _server_dup2) = tokio::io::duplex(4 * 1024);
        let (tx2, _rx2) = broadcast::channel(16);
        let mut or2 = OutboundRequest::new(
            *b"ERRC",
            TestStream::LowBw(client_dup2),
            "peer-ctrl-err".into(),
            tx2,
            OutboundPayload::Files(vec![]),
            RemoteDeviceInfo {
                name: "Mock".into(),
                device_type: DeviceType::Phone,
            },
        );
        or2.plaintext_channel = true;

        let err_frame = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
                payload_transfer: Some(PayloadTransferFrame {
                    packet_type: Some(PacketType::Control.into()),
                    control_message: Some(ControlMessage {
                        event: Some(CtrlEvent::PayloadError.into()),
                        offset: Some(0),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        let res2 = or2.process_offline_frame(&err_frame).await;
        let err2 = res2.expect_err("PAYLOAD_ERROR must return Err");
        assert!(
            err2.to_string().contains("PAYLOAD_ERROR"),
            "expected PAYLOAD_ERROR error (not Missing required fields), got: {err2}"
        );
    }

    #[tokio::test]
    async fn ui_cancel_during_try_wifi_upgrade_client_propagates_without_duplicate_cancel() {
        let payload_bytes = vec![0x77u8; 1500 * 1024]; // > BLE_SEND_MAX_BYTES -> enters try_wifi_upgrade_client
        let file_path = make_temp_file("bwu_cancel_ui.bin", &payload_bytes);

        let (client_ble, mut server_ble) = tokio::io::duplex(64 * 1024);
        let (tx, mut rx) = broadcast::channel(32);

        let mut or = OutboundRequest::new(
            *b"BWUC",
            TestStream::LowBw(client_ble),
            "ble://CancelDuringBwu".into(),
            tx.clone(),
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "CancelDuringBwu".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.plaintext_channel = true;
        or.state.state = State::SentIntroduction;
        or.state.transferred_files.insert(
            55,
            InternalFileInfo {
                payload_id: 55,
                file_url: file_path.clone(),
                bytes_transferred: 0,
                total_size: payload_bytes.len() as i64,
                file: Some(File::open(&file_path).unwrap()),
            },
        );

        // Peer sends Response(Accept) and then stalls without offering a BWU.
        let accept_inner = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                    status: Some(sharing_nearby::connection_response_frame::Status::Accept.into()),
                }),
                ..Default::default()
            }),
        };
        let accept_bytes = accept_inner.encode_to_vec();
        let accept_offline = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
                payload_transfer: Some(PayloadTransferFrame {
                    packet_type: Some(PacketType::Data.into()),
                    payload_header: Some(PayloadHeader {
                        id: Some(101),
                        r#type: Some(payload_header::PayloadType::Bytes.into()),
                        total_size: Some(accept_bytes.len() as i64),
                        ..Default::default()
                    }),
                    payload_chunk: Some(PayloadChunk {
                        offset: Some(0),
                        flags: Some(1),
                        body: Some(accept_bytes),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        send_plain_frame(&mut server_ble, &accept_offline.encode_to_vec())
            .await
            .unwrap();

        let tx_cancel = tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = tx_cancel.send(ChannelMessage {
                id: "ble://CancelDuringBwu".into(),
                direction: ChannelDirection::FrontToLib,
                action: Some(ChannelAction::CancelTransfer),
                ..Default::default()
            });
        });

        let res = tokio::time::timeout(Duration::from_secs(2), or.handle())
            .await
            .expect("UI cancel during try_wifi_upgrade_client must return promptly, not wait for BWU timeout");
        let err = res.expect_err("cancel must propagate Err(NotAnError) out of process_consent");
        assert!(matches!(
            err.downcast_ref(),
            Some(crate::errors::AppError::NotAnError)
        ));
        assert_eq!(or.state.state, State::Cancelled);

        // Verify Cancelled was emitted exactly ONCE (not duplicated by the BLE-size fallback!).
        let mut cancelled_count = 0;
        while let Ok(cm) = rx.try_recv() {
            if cm.id == "ble://CancelDuringBwu"
                && cm.direction == ChannelDirection::LibToFront
                && cm.state == Some(State::Cancelled)
            {
                cancelled_count += 1;
            }
        }
        assert_eq!(
            cancelled_count, 1,
            "must emit State::Cancelled exactly once, not fall through to BLE-size check"
        );
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn peer_disconnect_during_try_wifi_upgrade_client_propagates_error() {
        let payload_bytes = vec![0x88u8; 1500 * 1024]; // > BLE_SEND_MAX_BYTES -> enters try_wifi_upgrade_client
        let file_path = make_temp_file("bwu_disc_peer.bin", &payload_bytes);

        let (client_ble, mut server_ble) = tokio::io::duplex(64 * 1024);
        let (tx, _rx) = broadcast::channel(32);

        let mut or = OutboundRequest::new(
            *b"BWUD",
            TestStream::LowBw(client_ble),
            "ble://DiscDuringBwu".into(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "DiscDuringBwu".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.plaintext_channel = true;
        or.state.state = State::SentIntroduction;
        or.state.transferred_files.insert(
            56,
            InternalFileInfo {
                payload_id: 56,
                file_url: file_path.clone(),
                bytes_transferred: 0,
                total_size: payload_bytes.len() as i64,
                file: Some(File::open(&file_path).unwrap()),
            },
        );

        let accept_inner = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                    status: Some(sharing_nearby::connection_response_frame::Status::Accept.into()),
                }),
                ..Default::default()
            }),
        };
        let accept_bytes = accept_inner.encode_to_vec();
        let accept_offline = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
                payload_transfer: Some(PayloadTransferFrame {
                    packet_type: Some(PacketType::Data.into()),
                    payload_header: Some(PayloadHeader {
                        id: Some(102),
                        r#type: Some(payload_header::PayloadType::Bytes.into()),
                        total_size: Some(accept_bytes.len() as i64),
                        ..Default::default()
                    }),
                    payload_chunk: Some(PayloadChunk {
                        offset: Some(0),
                        flags: Some(1),
                        body: Some(accept_bytes),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        let disc_offline = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::Disconnection.into(),
                ),
                disconnection: Some(location_nearby_connections::DisconnectionFrame::default()),
                ..Default::default()
            }),
        };
        send_plain_frame(&mut server_ble, &accept_offline.encode_to_vec())
            .await
            .unwrap();
        send_plain_frame(&mut server_ble, &disc_offline.encode_to_vec())
            .await
            .unwrap();

        let res = tokio::time::timeout(Duration::from_secs(2), or.handle())
            .await
            .expect("peer DISCONNECTION during BWU must return promptly");
        let err = res.expect_err("peer DISCONNECTION must propagate error instead of falling through");
        assert!(
            err.downcast_ref::<crate::errors::AppError>().is_none(),
            "disconnect should propagate transport error (not NotAnError/Cancelled), got: {err}"
        );
        assert_ne!(
            or.state.state,
            State::Cancelled,
            "disconnect must NOT fall through to BLE-size Cancelled branch"
        );
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn peer_payload_canceled_control_during_try_wifi_upgrade_client_propagates() {
        use location_nearby_connections::payload_transfer_frame::control_message::EventType as CtrlEvent;
        use location_nearby_connections::payload_transfer_frame::ControlMessage;

        let payload_bytes = vec![0x99u8; 1500 * 1024];
        let file_path = make_temp_file("bwu_ctrl_cancel.bin", &payload_bytes);

        let (client_ble, mut server_ble) = tokio::io::duplex(64 * 1024);
        let (tx, _rx) = broadcast::channel(32);

        let mut or = OutboundRequest::new(
            *b"BWUP",
            TestStream::LowBw(client_ble),
            "ble://CtrlCancelBwu".into(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "CtrlCancelBwu".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.plaintext_channel = true;
        or.state.state = State::SentIntroduction;
        or.state.transferred_files.insert(
            57,
            InternalFileInfo {
                payload_id: 57,
                file_url: file_path.clone(),
                bytes_transferred: 0,
                total_size: payload_bytes.len() as i64,
                file: Some(File::open(&file_path).unwrap()),
            },
        );

        let accept_inner = sharing_nearby::Frame {
            version: Some(sharing_nearby::frame::Version::V1.into()),
            v1: Some(sharing_nearby::V1Frame {
                r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                    status: Some(sharing_nearby::connection_response_frame::Status::Accept.into()),
                }),
                ..Default::default()
            }),
        };
        let accept_bytes = accept_inner.encode_to_vec();
        let accept_offline = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
                payload_transfer: Some(PayloadTransferFrame {
                    packet_type: Some(PacketType::Data.into()),
                    payload_header: Some(PayloadHeader {
                        id: Some(103),
                        r#type: Some(payload_header::PayloadType::Bytes.into()),
                        total_size: Some(accept_bytes.len() as i64),
                        ..Default::default()
                    }),
                    payload_chunk: Some(PayloadChunk {
                        offset: Some(0),
                        flags: Some(1),
                        body: Some(accept_bytes),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };
        let ctrl_cancel = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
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
        send_plain_frame(&mut server_ble, &accept_offline.encode_to_vec())
            .await
            .unwrap();
        send_plain_frame(&mut server_ble, &ctrl_cancel.encode_to_vec())
            .await
            .unwrap();

        let res = tokio::time::timeout(Duration::from_secs(2), or.handle())
            .await
            .expect("PAYLOAD_CANCELED during BWU must return promptly");
        let err = res.expect_err("PAYLOAD_CANCELED must propagate Err(NotAnError)");
        assert!(matches!(
            err.downcast_ref(),
            Some(crate::errors::AppError::NotAnError)
        ));
        assert_eq!(or.state.state, State::Cancelled);
        let _ = std::fs::remove_file(&file_path);
    }

    #[tokio::test]
    async fn end_to_end_tcp_handshake_and_3stage_encrypted_pipeline_benchmark() {
        use tokio::net::TcpListener;

        // 16 MiB payload (256 x 64 KiB encrypted chunks) over real loopback TCP.
        const PAYLOAD_SIZE: usize = 16 * 1024 * 1024;
        let payload: Vec<u8> = (0..PAYLOAD_SIZE).map(|i| (i.wrapping_mul(31) & 0xFF) as u8).collect();
        let file_path = make_temp_file("bench_16mb.bin", &payload);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let t_start = tokio::time::Instant::now();

        // Peer task: full UKEY2 P-256 ECDH + HKDF-SHA256 + PairedKey + Accept + drain & decrypt.
        let peer_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            configure_tcp_socket(&sock);

            // 1. Read ConnectionRequest + Ukey2ClientInit
            let _conn_req = read_plain_frame(&mut sock).await.unwrap();
            let client_init_raw = read_plain_frame(&mut sock).await.unwrap();
            let client_init_msg = Ukey2Message::decode(client_init_raw.as_slice()).unwrap();
            let _client_init = Ukey2ClientInit::decode(client_init_msg.message_data()).unwrap();

            // 2. Generate server P-256 keypair and send Ukey2ServerInit
            let (srv_priv, srv_pub) = gen_ecdsa_keypair();
            let pt = srv_pub.to_encoded_point(false);
            let srv_pkey = GenericPublicKey {
                r#type: PublicKeyType::EcP256.into(),
                ec_p256_public_key: Some(EcP256PublicKey {
                    x: encode_point(Bytes::from(pt.x().unwrap().to_vec())).unwrap(),
                    y: encode_point(Bytes::from(pt.y().unwrap().to_vec())).unwrap(),
                }),
                ..Default::default()
            };
            let srv_init = Ukey2Message {
                message_type: Some(ukey2_message::Type::ServerInit.into()),
                message_data: Some(
                    Ukey2ServerInit {
                        version: Some(1),
                        random: Some(gen_random(32)),
                        handshake_cipher: Some(Ukey2HandshakeCipher::P256Sha512.into()),
                        public_key: Some(srv_pkey.encode_to_vec()),
                    }
                    .encode_to_vec(),
                ),
            };
            let srv_init_raw = srv_init.encode_to_vec();
            send_plain_frame(&mut sock, &srv_init_raw).await.unwrap();

            // 3. Read Ukey2ClientFinish + ConnectionResponse
            let client_finish_raw = read_plain_frame(&mut sock).await.unwrap();
            let client_finish_msg = Ukey2Message::decode(client_finish_raw.as_slice()).unwrap();
            let client_finish =
                Ukey2ClientFinished::decode(client_finish_msg.message_data()).unwrap();
            let cli_pkey = GenericPublicKey::decode(client_finish.public_key()).unwrap();
            let _conn_resp = read_plain_frame(&mut sock).await.unwrap();

            // Derive UKEY2 session keys (server perspective: client/server keys swapped vs sender)
            let ec = cli_pkey.ec_p256_public_key.as_ref().unwrap();
            let cli_pub = p256_public_key(&ec.x, &ec.y).unwrap();
            let shared = diffie_hellman(srv_priv.to_nonzero_scalar(), cli_pub.as_affine());
            let derived_secret = Sha256::digest(shared.raw_secret_bytes());
            let mut ukey_info = Vec::with_capacity(client_init_raw.len() + srv_init_raw.len());
            ukey_info.extend_from_slice(&client_init_raw);
            ukey_info.extend_from_slice(&srv_init_raw);
            let next_secret = hkdf_extract_expand(b"UKEY2 v1 next", &derived_secret, &ukey_info, 32).unwrap();
            let salt = Sha256::digest(b"D2D");
            let d2d_client_key = hkdf_extract_expand(&salt, &next_secret, b"client", 32).unwrap();
            let d2d_server_key = hkdf_extract_expand(&salt, &next_secret, b"server", 32).unwrap();
            let key_salt = Sha256::digest(b"SecureMessage");
            let cli_enc = hkdf_extract_expand(&key_salt, &d2d_client_key, b"ENC:2", 32).unwrap();
            let cli_hmac = hkdf_extract_expand(&key_salt, &d2d_client_key, b"SIG:1", 32).unwrap();
            let srv_enc = hkdf_extract_expand(&key_salt, &d2d_server_key, b"ENC:2", 32).unwrap();
            let srv_hmac = hkdf_extract_expand(&key_salt, &d2d_server_key, b"SIG:1", 32).unwrap();
            // Server encrypts with srv_* and decrypts with cli_*
            let peer_crypto =
                crate::hdl::crypto::SessionCrypto::new(&srv_enc, &srv_hmac, &cli_enc, &cli_hmac)
                    .unwrap();

            // Send server ConnectionResponse(Accept)
            let accept_conn = OfflineFrame {
                version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                v1: Some(location_nearby_connections::V1Frame {
                    r#type: Some(
                        location_nearby_connections::v1_frame::FrameType::ConnectionResponse.into(),
                    ),
                    connection_response: Some(
                        location_nearby_connections::ConnectionResponseFrame {
                            response: Some(ResponseStatus::Accept.into()),
                            ..Default::default()
                        },
                    ),
                    ..Default::default()
                }),
            };
            send_plain_frame(&mut sock, &accept_conn.encode_to_vec())
                .await
                .unwrap();

            let mut srv_seq = 0i32;
            let mut cli_seq = 0i32;
            let mut d2d_scratch = Vec::new();
            let mut wire = Vec::new();

            let encode_sharing = |srv_seq: &mut i32,
                                  d2d_scratch: &mut Vec<u8>,
                                  wire: &mut Vec<u8>,
                                  inner: &sharing_nearby::Frame,
                                  pid: i64|
             -> Vec<u8> {
                let body = inner.encode_to_vec();
                let of = OfflineFrame {
                    version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                    v1: Some(location_nearby_connections::V1Frame {
                        r#type: Some(
                            location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                        ),
                        payload_transfer: Some(PayloadTransferFrame {
                            packet_type: Some(PacketType::Data.into()),
                            payload_header: Some(PayloadHeader {
                                id: Some(pid),
                                r#type: Some(payload_header::PayloadType::Bytes.into()),
                                total_size: Some(body.len() as i64),
                                ..Default::default()
                            }),
                            payload_chunk: Some(PayloadChunk {
                                offset: Some(0),
                                flags: Some(1),
                                body: Some(body),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                };
                *srv_seq += 1;
                peer_crypto
                    .encode_offline_frame_wire(*srv_seq, &of, d2d_scratch, wire)
                    .unwrap();
                wire.clone()
            };

            async fn read_sharing_bytes(
                sock: &mut TcpStream,
                crypto: &crate::hdl::crypto::SessionCrypto,
                cli_seq: &mut i32,
            ) {
                loop {
                    let mut f = read_plain_frame(sock).await.unwrap();
                    *cli_seq += 1;
                    let range = crypto
                        .decrypt_secure_message_in_place(&mut f, *cli_seq)
                        .unwrap();
                    let of = OfflineFrame::decode(&f[range]).unwrap();
                    if let Some(chk) = of
                        .v1
                        .and_then(|v| v.payload_transfer)
                        .and_then(|pt| pt.payload_chunk)
                    {
                        if (chk.flags() & 1) == 1 {
                            return;
                        }
                    }
                }
            }

            // 4. Read PairedKeyEncryption → reply PairedKeyEncryption
            read_sharing_bytes(&mut sock, &peer_crypto, &mut cli_seq).await;
            let pke = sharing_nearby::Frame {
                version: Some(sharing_nearby::frame::Version::V1.into()),
                v1: Some(sharing_nearby::V1Frame {
                    r#type: Some(sharing_nearby::v1_frame::FrameType::PairedKeyEncryption.into()),
                    paired_key_encryption: Some(sharing_nearby::PairedKeyEncryptionFrame {
                        secret_id_hash: Some(gen_random(6)),
                        signed_data: Some(gen_random(72)),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            };
            let bytes = encode_sharing(&mut srv_seq, &mut d2d_scratch, &mut wire, &pke, 1);
            sock.write_all(&bytes).await.unwrap();

            // 5. Read PairedKeyResult → reply PairedKeyResult
            read_sharing_bytes(&mut sock, &peer_crypto, &mut cli_seq).await;
            let pkr = sharing_nearby::Frame {
                version: Some(sharing_nearby::frame::Version::V1.into()),
                v1: Some(sharing_nearby::V1Frame {
                    r#type: Some(sharing_nearby::v1_frame::FrameType::PairedKeyResult.into()),
                    paired_key_result: Some(sharing_nearby::PairedKeyResultFrame {
                        status: Some(paired_key_result_frame::Status::Unable.into()),
                        os_type: Some(1),
                    }),
                    ..Default::default()
                }),
            };
            let bytes = encode_sharing(&mut srv_seq, &mut d2d_scratch, &mut wire, &pkr, 2);
            sock.write_all(&bytes).await.unwrap();

            // 6. Read Introduction + sender Accept
            read_sharing_bytes(&mut sock, &peer_crypto, &mut cli_seq).await;
            read_sharing_bytes(&mut sock, &peer_crypto, &mut cli_seq).await;
            let handshake_done = tokio::time::Instant::now();

            // Send receiver Accept
            let resp = sharing_nearby::Frame {
                version: Some(sharing_nearby::frame::Version::V1.into()),
                v1: Some(sharing_nearby::V1Frame {
                    r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                    connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                        status: Some(sharing_nearby::connection_response_frame::Status::Accept.into()),
                    }),
                    ..Default::default()
                }),
            };
            let bytes = encode_sharing(&mut srv_seq, &mut d2d_scratch, &mut wire, &resp, 3);
            sock.write_all(&bytes).await.unwrap();

            // 7. Receive, verify HMAC, decrypt in-place, and count every byte until lastChunk
            let t_xfer = tokio::time::Instant::now();
            let mut received_bytes = 0usize;
            loop {
                let mut f = read_plain_frame(&mut sock).await.unwrap();
                cli_seq += 1;
                let range = peer_crypto
                    .decrypt_secure_message_in_place(&mut f, cli_seq)
                    .unwrap();
                let slice = crate::hdl::crypto::parse_file_data_chunk_ranges(&f[range.clone()])
                    .expect("expected FILE data chunk");
                received_bytes += slice.body_range.len();
                if (slice.flags & 1) == 1 {
                    break;
                }
            }
            let xfer_dur = t_xfer.elapsed();
            (handshake_done, received_bytes, xfer_dur)
        });

        let stream = TcpStream::connect(addr).await.unwrap();
        configure_tcp_socket(&stream);
        let (tx, _rx) = broadcast::channel(64);
        let mut or = OutboundRequest::new(
            *b"BNCH",
            stream,
            addr.to_string(),
            tx,
            OutboundPayload::Files(vec![file_path.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "BenchPhone".into(),
                device_type: DeviceType::Phone,
            },
        );
        or.send_connection_request().await.unwrap();
        or.send_ukey2_client_init().await.unwrap();

        loop {
            match or.handle().await {
                Ok(()) => {}
                Err(e) if matches!(e.downcast_ref(), Some(crate::errors::AppError::NotAnError)) => {
                    break;
                }
                Err(e) => panic!("unexpected outbound error: {e}"),
            }
        }

        let (handshake_done, received_bytes, xfer_dur) = peer_task.await.unwrap();
        let handshake_ms = handshake_done.duration_since(t_start).as_secs_f64() * 1000.0;
        let mb_per_sec = (received_bytes as f64 / (1024.0 * 1024.0)) / xfer_dur.as_secs_f64();
        eprintln!(
            "[BENCH] Full TCP+UKEY2+Sharing handshake: {:.2} ms | 16 MiB encrypted 3-stage transfer: {:.1} MB/s ({:.2} ms)",
            handshake_ms,
            mb_per_sec,
            xfer_dur.as_secs_f64() * 1000.0
        );

        assert_eq!(received_bytes, PAYLOAD_SIZE);
        assert_eq!(or.state.state, State::Finished);
        assert!(
            handshake_ms < 2000.0,
            "full handshake must be well under 2000 ms (got {handshake_ms:.2} ms)"
        );
        let _ = std::fs::remove_file(&file_path);
    }
}
