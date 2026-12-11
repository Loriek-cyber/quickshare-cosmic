use std::sync::{Arc, RwLock};
use std::time::Duration;

use bluer::gatt::local::{
    Application, Characteristic, CharacteristicNotifier, CharacteristicNotify,
    CharacteristicNotifyMethod, CharacteristicRead, CharacteristicWrite, CharacteristicWriteMethod,
    Service,
};
use bluer::{Adapter, Address, Uuid, UuidExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast::Sender;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::channel::{ChannelDirection, ChannelMessage, TransferType};
use crate::errors::AppError;
use crate::hdl::{request_advert_cycle, BleScanSuppressor, InboundRequest, State};

const INNER_NAME: &str = "ReceiverGattServer";

const QS_GATT_SERVICE: u16 = 0xFEF3;
const QS_ADV_SLOT0_UUID: &str = "00000000-0000-3000-8000-000000000000";
const QS_WEAVE_TO_PERIPHERAL: &str = "00000100-0004-1000-8000-001a11000101";
const QS_WEAVE_FROM_PERIPHERAL: &str = "00000100-0004-1000-8000-001a11000102";

const WEAVE_CONTROL: u8 = 0b1000_0000;
const WEAVE_CMD_MASK: u8 = 0b0000_1111;
const WEAVE_FIRST_BIT: u8 = 0b0000_1000;
const WEAVE_LAST_BIT: u8 = 0b0000_0100;
const WEAVE_CMD_CONN_REQUEST: u8 = 0;
const WEAVE_CMD_CONN_CONFIRM: u8 = 1;
const WEAVE_CMD_ERROR: u8 = 2;
const WEAVE_PROTOCOL_VERSION: u16 = 1;

const QS_SVC_HASH: [u8; 3] = [0xfc, 0x9f, 0x5e];
const SOCKET_CTRL_INTRODUCTION: u8 = 1;
const SOCKET_CTRL_DISCONNECTION: u8 = 2;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const LIVENESS_TICK: Duration = Duration::from_secs(2);
const IDLE_LIMIT: Duration = Duration::from_secs(120);
const EVICT_TIMEOUT: Duration = Duration::from_secs(2);
const PEER_GONE_WAIT: Duration = Duration::from_secs(15);
const PEER_GONE_POLL: Duration = Duration::from_millis(500);
const PEER_GONE_FALLBACK: Duration = Duration::from_secs(2);

struct WeaveChannel {
    tx: UnboundedSender<(Address, Vec<u8>)>,
    rx: Option<UnboundedReceiver<(Address, Vec<u8>)>>,
    ctk: CancellationToken,
}

impl WeaveChannel {
    fn new() -> Self {
        let (tx, rx) = unbounded_channel();
        Self {
            tx,
            rx: Some(rx),
            ctk: CancellationToken::new(),
        }
    }
}

pub struct ReceiverGattServer {
    adapter: Arc<Adapter>,
    advertisement: Arc<RwLock<Vec<u8>>>,
    sender: Sender<ChannelMessage>,
    tcp_port: u16,
}

impl ReceiverGattServer {
    pub async fn new(
        advertisement: Arc<RwLock<Vec<u8>>>,
        sender: Sender<ChannelMessage>,
        tcp_port: u16,
    ) -> Result<Self, anyhow::Error> {
        let session = bluer::Session::new().await?;
        let adapter = session.default_adapter().await?;
        adapter.set_powered(true).await?;

        Ok(Self {
            adapter: Arc::new(adapter),
            advertisement,
            sender,
            tcp_port,
        })
    }

    pub async fn run(&self, ctk: CancellationToken) -> Result<(), anyhow::Error> {
        let service_uuid = Uuid::from_u16(QS_GATT_SERVICE);
        let slot0: Uuid = QS_ADV_SLOT0_UUID.parse()?;
        let weave_write: Uuid = QS_WEAVE_TO_PERIPHERAL.parse()?;
        let weave_notify: Uuid = QS_WEAVE_FROM_PERIPHERAL.parse()?;
        let advert_lock = self.advertisement.clone();
        let advert_lock_notify = self.advertisement.clone();

        let chan = Arc::new(Mutex::new(WeaveChannel::new()));
        let write_chan = chan.clone();
        let sender = self.sender.clone();
        let tcp_port = self.tcp_port;
        let adapter = self.adapter.clone();
        let slot0_adapter = self.adapter.clone();
        let slot0_pending: Arc<std::sync::Mutex<std::collections::HashSet<Address>>> =
            Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));

        let app = Application {
            services: vec![Service {
                uuid: service_uuid,
                primary: true,
                characteristics: vec![
                    Characteristic {
                        uuid: slot0,
                        read: Some(CharacteristicRead {
                            read: true,
                            fun: Box::new(move |req| {
                                let advert = advert_lock.read().unwrap().clone();
                                let adapter = slot0_adapter.clone();
                                let pending = slot0_pending.clone();
                                Box::pin(async move {
                                    let addr = req.device_address;
                                    debug!(
                                        "{INNER_NAME}: slot0 read by {addr} ({} bytes)",
                                        advert.len()
                                    );
                                    let fresh = pending.lock().unwrap().insert(addr);
                                    if fresh {
                                        let pending = pending.clone();
                                        tokio::spawn(async move {
                                            cycle_advert_when_peer_gone(adapter, Some(addr)).await;
                                            pending.lock().unwrap().remove(&addr);
                                        });
                                    }
                                    Ok(advert)
                                })
                            }),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    Characteristic {
                        uuid: weave_write,
                        write: Some(CharacteristicWrite {
                            write: true,
                            write_without_response: false,
                            method: CharacteristicWriteMethod::Fun(Box::new(move |value, req| {
                                let write_chan = write_chan.clone();
                                Box::pin(async move {
                                    let _ = write_chan
                                        .lock()
                                        .await
                                        .tx
                                        .send((req.device_address, value));
                                    Ok(())
                                })
                            })),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    Characteristic {
                        uuid: weave_notify,
                        notify: Some(CharacteristicNotify {
                            notify: true,
                            indicate: true,
                            method: CharacteristicNotifyMethod::Fun(Box::new(move |notifier| {
                                let chan = chan.clone();
                                let sender = sender.clone();
                                let adapter = adapter.clone();
                                let local_eid = crate::hdl::blea::endpoint_id_from_service_data(
                                    &advert_lock_notify.read().unwrap(),
                                );
                                Box::pin(async move {
                                    weave_session(
                                        notifier, chan, sender, tcp_port, adapter, local_eid,
                                    )
                                    .await;
                                })
                            })),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };

        info!("{INNER_NAME}: registering GATT service 0x{QS_GATT_SERVICE:04X}");
        let handle = self.adapter.serve_gatt_application(app).await?;
        ctk.cancelled().await;
        info!("{INNER_NAME}: tracker cancelled, returning");
        drop(handle);

        Ok(())
    }
}

async fn weave_session(
    notifier: CharacteristicNotifier,
    chan: Arc<Mutex<WeaveChannel>>,
    sender: Sender<ChannelMessage>,
    tcp_port: u16,
    adapter: Arc<Adapter>,
    local_eid: Option<[u8; 4]>,
) {
    let deadline = Instant::now() + EVICT_TIMEOUT;
    let mut evicting = false;
    let (mut rx, ctk) = loop {
        {
            let mut guard = chan.lock().await;
            if let Some(rx) = guard.rx.take() {
                let ctk = CancellationToken::new();
                guard.ctk = ctk.clone();
                break (rx, ctk);
            }
            if !evicting {
                evicting = true;
            }
            guard.ctk.cancel();
        }
        if Instant::now() >= deadline {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    let _suppressor = BleScanSuppressor::new();
    let peer = weave_session_inner(notifier, &mut rx, ctk, sender, tcp_port, local_eid).await;

    *chan.lock().await = WeaveChannel::new();
    info!("{INNER_NAME}: weave: session ended");
    tokio::spawn(cycle_advert_when_peer_gone(adapter, peer));
}

pub(crate) async fn cycle_advert_when_peer_gone(adapter: Arc<Adapter>, peer: Option<Address>) {
    let _suppress = BleScanSuppressor::new();
    match peer {
        Some(addr) => {
            let deadline = Instant::now() + PEER_GONE_WAIT;
            loop {
                let connected = match adapter.device(addr) {
                    Ok(device) => device.is_connected().await.unwrap_or(false),
                    Err(_) => false,
                };
                if !connected || Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(PEER_GONE_POLL).await;
            }
        }
        None => tokio::time::sleep(PEER_GONE_FALLBACK).await,
    }
    request_advert_cycle();
}

async fn weave_session_inner(
    mut notifier: CharacteristicNotifier,
    rx: &mut UnboundedReceiver<(Address, Vec<u8>)>,
    ctk: CancellationToken,
    sender: Sender<ChannelMessage>,
    tcp_port: u16,
    local_eid: Option<[u8; 4]>,
) -> Option<Address> {
    info!("{INNER_NAME}: weave: notify session open");

    let handshake_deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let (peer, selected) = loop {
        tokio::select! {
            _ = ctk.cancelled() => return None,
            _ = tokio::time::sleep_until(handshake_deadline) => return None,
            maybe_pkt = rx.recv() => match maybe_pkt {
                Some((addr, pkt))
                    if !pkt.is_empty()
                        && pkt[0] & WEAVE_CONTROL != 0
                        && pkt[0] & WEAVE_CMD_MASK == WEAVE_CMD_CONN_REQUEST =>
                {
                    let max = if pkt.len() >= 7 {
                        u16::from_be_bytes([pkt[5], pkt[6]])
                    } else {
                        100
                    };
                    break (addr, max.clamp(20, 509));
                }
                Some(_) => continue,
                None => return None,
            },
        }
    };

    let confirm = vec![
        WEAVE_CONTROL | WEAVE_CMD_CONN_CONFIRM,
        (WEAVE_PROTOCOL_VERSION >> 8) as u8,
        (WEAVE_PROTOCOL_VERSION & 0xff) as u8,
        (selected >> 8) as u8,
        (selected & 0xff) as u8,
    ];
    if let Err(e) = notifier.notify(confirm).await {
        error!("{INNER_NAME}: weave: conn-confirm failed: {e}");
        return Some(peer);
    }
    let max_payload = (selected as usize).saturating_sub(1).max(19);

    {
        let intro_msg: &[u8] = &[
            0, 0, 0, 0x08, 0x01, 0x12, 0x07, 0x0a, 0x03, 0xfc, 0x9f, 0x5e, 0x10, 0x02,
        ];
        let mut wp = Vec::with_capacity(1 + intro_msg.len());
        wp.push(((1u8 & 0x07) << 4) | WEAVE_FIRST_BIT | WEAVE_LAST_BIT);
        wp.extend_from_slice(intro_msg);
        if let Err(e) = notifier.notify(wp).await {
            error!("{INNER_NAME}: weave: introduction failed: {e}");
            return Some(peer);
        }
    }

    let (inbound_side, weave_side) = tokio::io::duplex(64 * 1024);
    let (mut weave_rd, mut weave_wr) = tokio::io::split(weave_side);
    let isender = sender.clone();
    tokio::spawn(async move {
        let _suppressor = BleScanSuppressor::new();
        let session_id = format!("ble-weave-{}", rand::random::<u32>());
        let mut ir = InboundRequest::new(
            crate::hdl::MigratableStream::Ble(inbound_side),
            session_id.clone(),
            isender.clone(),
        );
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
                        let _ = isender.send(ChannelMessage {
                            id: session_id.clone(),
                            direction: ChannelDirection::LibToFront,
                            rtype: Some(TransferType::Inbound),
                            state: Some(State::Disconnected),
                            ..Default::default()
                        });
                        error!("{INNER_NAME}: weave inbound failed ({:?}): {e}", ir.state.state);
                    } else {
                        debug!("{INNER_NAME}: weave inbound ended: {e}");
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
                            let _ = isender.send(ChannelMessage {
                                id: session_id.clone(),
                                direction: ChannelDirection::LibToFront,
                                rtype: Some(TransferType::Inbound),
                                state: Some(State::Disconnected),
                                ..Default::default()
                            });
                            error!("{INNER_NAME}: weave inbound failed during BWU ({:?}): {e}", ir.state.state);
                        } else {
                            debug!("{INNER_NAME}: weave inbound ended during BWU: {e}");
                        }
                    }
                    break;
                }
            }
        }
    });

    let mut reasm: Vec<u8> = Vec::new();
    let mut out_buf: Vec<u8> = Vec::new();
    let mut send_counter: u8 = 2;
    let mut rbuf = [0u8; 2048];
    let mut last_activity = Instant::now();

    loop {
        tokio::select! {
            _ = ctk.cancelled() => break,
            _ = tokio::time::sleep(LIVENESS_TICK) => {
                if notifier.is_stopped() || last_activity.elapsed() >= IDLE_LIMIT {
                    break;
                }
            }
            maybe_pkt = rx.recv() => {
                let Some((addr, pkt)) = maybe_pkt else { break };
                if addr != peer || pkt.is_empty() { continue; }
                last_activity = Instant::now();
                let hdr = pkt[0];
                if hdr & WEAVE_CONTROL != 0 {
                    if hdr & WEAVE_CMD_MASK == WEAVE_CMD_ERROR {
                        break;
                    }
                    continue;
                }
                reasm.extend_from_slice(&pkt[1..]);
                if hdr & WEAVE_LAST_BIT == 0 {
                    continue;
                }
                let msg = std::mem::take(&mut reasm);
                if msg.len() < 3 {
                    continue;
                }
                if msg[0..3] == [0, 0, 0] {
                    let ctrl_type = if msg.len() >= 5 && msg[3] == 0x08 { msg[4] } else { 0 };
                    match ctrl_type {
                        SOCKET_CTRL_INTRODUCTION => debug!("{INNER_NAME}: weave INTRODUCTION"),
                        SOCKET_CTRL_DISCONNECTION => break,
                        _ => {}
                    }
                    continue;
                }
                if weave_wr.write_all(&msg[3..]).await.is_err() {
                    break;
                }
            }
            r = weave_rd.read(&mut rbuf) => {
                match r {
                    Ok(0) => break,
                    Ok(n) => {
                        last_activity = Instant::now();
                        out_buf.extend_from_slice(&rbuf[..n]);
                        loop {
                            if out_buf.len() < 4 { break; }
                            let len = u32::from_be_bytes([out_buf[0], out_buf[1], out_buf[2], out_buf[3]]) as usize;
                            if out_buf.len() < 4 + len { break; }
                            let entry: Vec<u8> = out_buf.drain(0..4 + len).collect();
                            let mut message = Vec::with_capacity(3 + entry.len());
                            message.extend_from_slice(&QS_SVC_HASH);
                            message.extend_from_slice(&entry);
                            let total = message.len();
                            let mut off = 0;
                            while off < total {
                                let end = (off + max_payload).min(total);
                                let mut wp = Vec::with_capacity(1 + (end - off));
                                let mut h = (send_counter & 0x07) << 4;
                                if off == 0 { h |= WEAVE_FIRST_BIT; }
                                if end == total { h |= WEAVE_LAST_BIT; }
                                wp.push(h);
                                wp.extend_from_slice(&message[off..end]);
                                send_counter = send_counter.wrapping_add(1);
                                if let Err(e) = notifier.notify(wp).await {
                                    error!("{INNER_NAME}: weave notify failed: {e}");
                                    return Some(peer);
                                }
                                off = end;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }

    Some(peer)
}
