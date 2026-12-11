use std::sync::{Arc, RwLock};
use std::time::Duration;

use bluer::l2cap::{Security, SecurityLevel, Socket, SocketAddr, Stream};
use bluer::{Adapter, AddressType};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast::Sender;
use tokio_util::sync::CancellationToken;

use crate::channel::{ChannelDirection, ChannelMessage, TransferType};
use crate::errors::AppError;
use crate::hdl::{cycle_advert_when_peer_gone, BleScanSuppressor, InboundRequest, State};

const INNER_NAME: &str = "L2capServer";

pub(crate) const SVC_HASH: [u8; 3] = [0xfc, 0x9f, 0x5e];

const CMD_REQUEST_ADVERTISEMENT: u8 = 1;
const CMD_REQUEST_ADVERTISEMENT_FINISH: u8 = 2;
pub(crate) const CMD_REQUEST_DATA_CONNECTION: u8 = 3;
const CMD_RESPONSE_ADVERTISEMENT: u8 = 21;
const CMD_RESPONSE_SERVICE_ID_NOT_FOUND: u8 = 22;
pub(crate) const CMD_RESPONSE_DATA_CONNECTION_READY: u8 = 23;

pub(crate) const SOCKET_CTRL_INTRODUCTION: u8 = 1;
pub(crate) const SOCKET_CTRL_DISCONNECTION: u8 = 2;
const SOCKET_CTRL_PACKET_ACK: u8 = 3;

pub(crate) fn build_intro_frame() -> Vec<u8> {
    let mut msg = vec![
        0u8,
        0,
        0,
        0x08,
        SOCKET_CTRL_INTRODUCTION,
        0x12,
        0x07,
        0x0a,
        0x03,
    ];
    msg.extend_from_slice(&SVC_HASH);
    msg.extend_from_slice(&[0x10, 0x02]);
    let mut frame = Vec::with_capacity(4 + msg.len());
    frame.extend_from_slice(&(msg.len() as u32).to_be_bytes());
    frame.extend_from_slice(&msg);
    frame
}

pub(crate) fn build_ack_frame(acked: usize) -> Vec<u8> {
    let mut varint = Vec::new();
    let mut v = acked as u64;
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            varint.push(byte | 0x80);
        } else {
            varint.push(byte);
            break;
        }
    }
    let sub_len = 5 + 1 + varint.len();
    let mut msg = vec![
        0u8,
        0,
        0,
        0x08,
        SOCKET_CTRL_PACKET_ACK,
        0x22,
        sub_len as u8,
        0x0a,
        0x03,
    ];
    msg.extend_from_slice(&SVC_HASH);
    msg.push(0x10);
    msg.extend_from_slice(&varint);
    let mut frame = Vec::with_capacity(4 + msg.len());
    frame.extend_from_slice(&(msg.len() as u32).to_be_bytes());
    frame.extend_from_slice(&msg);
    frame
}

const RECV_MTU: u16 = 4096;

pub struct L2capServer {
    listener: bluer::l2cap::StreamListener,
    adapter: Arc<Adapter>,
}

impl L2capServer {
    pub async fn bind() -> Result<(Self, u16), anyhow::Error> {
        let session = bluer::Session::new().await?;
        let adapter = session.default_adapter().await?;

        let socket = Socket::<Stream>::new_stream()?;
        socket.set_security(Security {
            level: SecurityLevel::Low,
            key_size: 0,
        })?;
        socket.set_recv_mtu(RECV_MTU)?;
        socket.bind(SocketAddr::new(
            adapter.address().await?,
            AddressType::LePublic,
            0,
        ))?;
        let listener = socket.listen(2)?;
        let psm = listener.as_ref().local_addr()?.psm;

        Ok((
            Self {
                listener,
                adapter: Arc::new(adapter),
            },
            psm,
        ))
    }

    pub async fn run(
        self,
        advert: Arc<RwLock<Vec<u8>>>,
        sender: Sender<ChannelMessage>,
        tcp_port: u16,
        ctk: CancellationToken,
    ) {
        info!("{INNER_NAME}: accepting Quick Share BLE L2CAP CoC connections");
        loop {
            tokio::select! {
                _ = ctk.cancelled() => {
                    info!("{INNER_NAME}: tracker cancelled, returning");
                    return;
                }
                accepted = self.listener.accept() => match accepted {
                    Ok((stream, peer)) => {
                        info!("{INNER_NAME}: connection from {}", peer.addr);
                        let advert_bytes = advert.read().unwrap().clone();
                        let sender = sender.clone();
                        let adapter = self.adapter.clone();
                        tokio::spawn(async move {
                            let _suppressor = BleScanSuppressor::new();
                            if let Err(e) =
                                serve_connection(stream, &advert_bytes, sender, tcp_port).await
                            {
                                debug!("{INNER_NAME}: connection from {} ended: {e}", peer.addr);
                            }
                            cycle_advert_when_peer_gone(adapter, Some(peer.addr)).await;
                        });
                    }
                    Err(e) => {
                        warn!("{INNER_NAME}: accept failed: {e}");
                        tokio::select! {
                            _ = ctk.cancelled() => return,
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                        }
                    }
                },
            }
        }
    }
}

async fn read_exact_lo(
    stream: &mut Stream,
    leftover: &mut Vec<u8>,
    buf: &mut [u8],
) -> Result<(), anyhow::Error> {
    let from_leftover = leftover.len().min(buf.len());
    if from_leftover > 0 {
        buf[..from_leftover].copy_from_slice(&leftover[..from_leftover]);
        leftover.drain(..from_leftover);
    }
    if from_leftover < buf.len() {
        stream.read_exact(&mut buf[from_leftover..]).await?;
    }
    Ok(())
}

async fn serve_connection(
    mut stream: Stream,
    advert: &[u8],
    sender: Sender<ChannelMessage>,
    tcp_port: u16,
) -> Result<(), anyhow::Error> {
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    let leftover = head.to_vec();

    if head[0] == 0x00 && head[1] == 0x00 {
        serve_ble_socket(stream, leftover, advert, sender, tcp_port).await
    } else if head[0] == 0x00 {
        serve_commands(stream, leftover, true, advert, sender, tcp_port).await
    } else {
        serve_commands(stream, leftover, false, advert, sender, tcp_port).await
    }
}

async fn serve_ble_socket(
    mut stream: Stream,
    mut leftover: Vec<u8>,
    advert: &[u8],
    sender: Sender<ChannelMessage>,
    tcp_port: u16,
) -> Result<(), anyhow::Error> {
    loop {
        let Some(msg) = read_frame(&mut stream, &mut leftover).await? else {
            return Ok(());
        };

        if msg.len() >= 3 && (msg[..3] == [0, 0, 0] || msg[..3] == SVC_HASH) {
            let local_eid = crate::hdl::blea::endpoint_id_from_service_data(advert);
            return serve_weave_messages(stream, leftover, Some(msg), sender, tcp_port, local_eid)
                .await;
        }

        match msg.first().copied() {
            Some(CMD_REQUEST_ADVERTISEMENT) => {
                let hash = msg.get(3..).unwrap_or_default();
                if hash.get(..3) == Some(&SVC_HASH[..]) {
                    let mut packet = Vec::with_capacity(3 + advert.len());
                    packet.push(CMD_RESPONSE_ADVERTISEMENT);
                    packet.extend_from_slice(&(advert.len() as u16).to_be_bytes());
                    packet.extend_from_slice(advert);
                    send_frame(&mut stream, &packet).await?;
                } else {
                    send_frame(&mut stream, &[CMD_RESPONSE_SERVICE_ID_NOT_FOUND]).await?;
                }
            }
            Some(CMD_REQUEST_ADVERTISEMENT_FINISH) => {}
            Some(CMD_REQUEST_DATA_CONNECTION) => {
                info!("{INNER_NAME}: data connection requested; bridging to inbound");
                send_frame(&mut stream, &[CMD_RESPONSE_DATA_CONNECTION_READY]).await?;
                let local_eid = crate::hdl::blea::endpoint_id_from_service_data(advert);
                return serve_weave_messages(stream, leftover, None, sender, tcp_port, local_eid)
                    .await;
            }
            other => anyhow::bail!("unsupported framed command {other:?}"),
        }
    }
}

pub(crate) async fn send_frame(stream: &mut Stream, packet: &[u8]) -> Result<(), anyhow::Error> {
    let mut framed = Vec::with_capacity(4 + packet.len());
    framed.extend_from_slice(&(packet.len() as u32).to_be_bytes());
    framed.extend_from_slice(packet);
    stream.write_all(&framed).await?;
    Ok(())
}

async fn serve_weave_messages(
    mut stream: Stream,
    mut leftover: Vec<u8>,
    first_msg: Option<Vec<u8>>,
    sender: Sender<ChannelMessage>,
    tcp_port: u16,
    local_eid: Option<[u8; 4]>,
) -> Result<(), anyhow::Error> {
    let (inbound_side, local) = tokio::io::duplex(64 * 1024);
    let (mut local_rd, mut local_wr) = tokio::io::split(local);
    tokio::spawn(run_inbound(
        crate::hdl::MigratableStream::Ble(inbound_side),
        sender,
        tcp_port,
        local_eid,
    ));

    // In Nearby Connections BLE V2 (MultiplexBleSocketImpl), only the client
    // sends SOCKET_CTRL_INTRODUCTION; sending one from the server causes
    // Android to log "received an unexpected intro packet as a client socket".

    let mut out_buf: Vec<u8> = Vec::new();
    let mut rbuf = [0u8; 2048];
    let mut pending_msg = first_msg;

    loop {
        if let Some(msg) = pending_msg.take() {
            if msg.len() < 3 {
                continue;
            }
            if msg[..3] == [0, 0, 0] {
                let ctrl = if msg.len() >= 5 && msg[3] == 0x08 {
                    msg[4]
                } else {
                    0
                };
                if ctrl == SOCKET_CTRL_DISCONNECTION {
                    break;
                }
            } else if msg[..3] == SVC_HASH {
                if local_wr.write_all(&msg[3..]).await.is_err() {
                    break;
                }
                stream.write_all(&build_ack_frame(msg.len() - 3)).await?;
            }
            continue;
        }

        tokio::select! {
            frame = read_frame(&mut stream, &mut leftover) => {
                match frame? {
                    Some(msg) => pending_msg = Some(msg),
                    None => break,
                }
            }
            r = local_rd.read(&mut rbuf) => {
                match r {
                    Ok(0) => break,
                    Ok(n) => {
                        out_buf.extend_from_slice(&rbuf[..n]);
                        loop {
                            if out_buf.len() < 4 { break; }
                            let len = u32::from_be_bytes(out_buf[..4].try_into().unwrap()) as usize;
                            if out_buf.len() < 4 + len { break; }
                            let entry: Vec<u8> = out_buf.drain(0..4 + len).collect();
                            let mut frame = Vec::with_capacity(4 + 3 + entry.len());
                            frame.extend_from_slice(&((3 + entry.len()) as u32).to_be_bytes());
                            frame.extend_from_slice(&SVC_HASH);
                            frame.extend_from_slice(&entry);
                            stream.write_all(&frame).await?;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }
    info!("{INNER_NAME}: BLE-socket session ended");
    Ok(())
}

pub(crate) async fn read_frame(
    stream: &mut Stream,
    leftover: &mut Vec<u8>,
) -> Result<Option<Vec<u8>>, anyhow::Error> {
    let mut len_bytes = [0u8; 4];
    if leftover.is_empty() {
        match stream.read_exact(&mut len_bytes).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    } else {
        read_exact_lo(stream, leftover, &mut len_bytes).await?;
    }
    let len = u32::from_be_bytes(len_bytes) as usize;
    if len == 0 || len > 1 << 20 {
        anyhow::bail!("implausible frame length {len}");
    }
    let mut msg = vec![0u8; len];
    read_exact_lo(stream, leftover, &mut msg).await?;
    Ok(Some(msg))
}

async fn serve_commands(
    mut stream: Stream,
    mut leftover: Vec<u8>,
    length_prefixed: bool,
    advert: &[u8],
    sender: Sender<ChannelMessage>,
    tcp_port: u16,
) -> Result<(), anyhow::Error> {
    loop {
        let packet: Vec<u8> = if length_prefixed {
            let mut len_bytes = [0u8; 2];
            read_exact_lo(&mut stream, &mut leftover, &mut len_bytes).await?;
            let len = u16::from_be_bytes(len_bytes) as usize;
            if len == 0 || len > 512 {
                anyhow::bail!("implausible packet length {len}");
            }
            let mut buf = vec![0u8; len];
            read_exact_lo(&mut stream, &mut leftover, &mut buf).await?;
            buf
        } else {
            let mut cmd = [0u8; 1];
            read_exact_lo(&mut stream, &mut leftover, &mut cmd).await?;
            let mut packet = vec![cmd[0]];
            if cmd[0] == CMD_REQUEST_ADVERTISEMENT || cmd[0] == CMD_RESPONSE_ADVERTISEMENT {
                let mut len_bytes = [0u8; 2];
                read_exact_lo(&mut stream, &mut leftover, &mut len_bytes).await?;
                let len = u16::from_be_bytes(len_bytes) as usize;
                if len == 0 || len > 512 {
                    anyhow::bail!("implausible payload length {len}");
                }
                packet.extend_from_slice(&len_bytes);
                let start = packet.len();
                packet.resize(start + len, 0);
                read_exact_lo(&mut stream, &mut leftover, &mut packet[start..]).await?;
            }
            packet
        };

        match packet[0] {
            CMD_REQUEST_ADVERTISEMENT => {
                let hash = packet.get(3..).unwrap_or_default();
                if hash.get(..3) == Some(&SVC_HASH[..]) {
                    let mut resp = Vec::with_capacity(3 + advert.len());
                    resp.push(CMD_RESPONSE_ADVERTISEMENT);
                    resp.extend_from_slice(&(advert.len() as u16).to_be_bytes());
                    resp.extend_from_slice(advert);
                    send_packet(&mut stream, length_prefixed, &resp).await?;
                } else {
                    send_packet(
                        &mut stream,
                        length_prefixed,
                        &[CMD_RESPONSE_SERVICE_ID_NOT_FOUND],
                    )
                    .await?;
                }
            }
            CMD_REQUEST_ADVERTISEMENT_FINISH => {}
            CMD_REQUEST_DATA_CONNECTION => {
                send_packet(
                    &mut stream,
                    length_prefixed,
                    &[CMD_RESPONSE_DATA_CONNECTION_READY],
                )
                .await?;
                if !leftover.is_empty() {
                    anyhow::bail!("unexpected buffered bytes at data-connection start");
                }
                let local_eid = crate::hdl::blea::endpoint_id_from_service_data(advert);
                run_inbound(
                    crate::hdl::MigratableStream::L2cap(stream),
                    sender,
                    tcp_port,
                    local_eid,
                )
                .await;
                return Ok(());
            }
            other => anyhow::bail!("unsupported command {other}"),
        }
    }
}

async fn send_packet(
    stream: &mut Stream,
    length_prefixed: bool,
    packet: &[u8],
) -> Result<(), anyhow::Error> {
    if length_prefixed {
        let mut framed = Vec::with_capacity(2 + packet.len());
        framed.extend_from_slice(&(packet.len() as u16).to_be_bytes());
        framed.extend_from_slice(packet);
        stream.write_all(&framed).await?;
    } else {
        stream.write_all(packet).await?;
    }
    Ok(())
}

async fn run_inbound(
    socket: crate::hdl::MigratableStream,
    sender: Sender<ChannelMessage>,
    tcp_port: u16,
    local_eid: Option<[u8; 4]>,
) {
    // Keep BLE background scanning suppressed for the full lifetime of the
    // transfer (including after a Wi-Fi bandwidth upgrade closes the L2CAP link).
    let _suppressor = BleScanSuppressor::new();
    let session_id = format!("ble-l2cap-{}", rand::random::<u32>());
    let mut ir = InboundRequest::new(socket, session_id.clone(), sender.clone());
    ir.set_bwu_tcp_port(tcp_port);
    if let Some(eid) = local_eid {
        ir.set_local_endpoint_id(eid);
    }
    loop {
        if let Err(e) = ir.handle().await {
            if !matches!(e.downcast_ref(), Some(AppError::NotAnError)) {
                if !matches!(
                    ir.state.state,
                    State::Initial | State::Finished | State::Cancelled | State::Rejected
                ) {
                    ir.abort_transport();
                    let _ = sender.send(ChannelMessage {
                        id: session_id.clone(),
                        direction: ChannelDirection::LibToFront,
                        rtype: Some(TransferType::Inbound),
                        state: Some(State::Disconnected),
                        ..Default::default()
                    });
                    error!("{INNER_NAME}: inbound failed ({:?}): {e}", ir.state.state);
                } else {
                    debug!("{INNER_NAME}: inbound ended: {e}");
                }
            }
            break;
        }
        if ir.take_bwu_pending() || ir.bwu_retry_due() {
            if let Err(e) = ir.do_bwu().await {
                if !matches!(e.downcast_ref(), Some(AppError::NotAnError)) {
                    if !matches!(
                        ir.state.state,
                        State::Initial
                            | State::Finished
                            | State::Cancelled
                            | State::Rejected
                            | State::Disconnected
                    ) {
                        ir.cleanup_partial_files();
                        ir.abort_transport();
                        let _ = sender.send(ChannelMessage {
                            id: session_id.clone(),
                            direction: ChannelDirection::LibToFront,
                            rtype: Some(TransferType::Inbound),
                            state: Some(State::Disconnected),
                            ..Default::default()
                        });
                        error!("{INNER_NAME}: inbound failed during BWU ({:?}): {e}", ir.state.state);
                    } else {
                        debug!("{INNER_NAME}: inbound ended during BWU: {e}");
                    }
                }
                break;
            }
        }
    }
}
