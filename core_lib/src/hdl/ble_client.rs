//! BLE initiator & discovery for Quick Share (PC -> phone / PC), supporting:
//! 1. BLE scanning for `0xFEF3` advertisements (both "Everyone" plaintext AND
//!    hidden "Your Devices" / Personal Devices resolved via `CertificateManager`!),
//! 2. BLE L2CAP CoC dialing & Weave framing bridge,
//! 3. Classic Bluetooth SDP lookup & RFCOMM dialing (Samsung & Android fallback).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use bluer::l2cap::{Security, SecurityLevel, Socket, SocketAddr, Stream};
use bluer::{
    Adapter, AdapterEvent, Address, AddressType, DiscoveryFilter, DiscoveryTransport, Uuid, UuidExt,
};
use futures::StreamExt;
use once_cell::sync::Lazy;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast::Sender;
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::hdl::{
    build_ack_frame, build_intro_frame, read_frame, send_frame, EndpointInfo, MigratableStream,
    CMD_REQUEST_DATA_CONNECTION, CMD_RESPONSE_DATA_CONNECTION_READY, SOCKET_CTRL_DISCONNECTION,
    SVC_HASH,
};
use crate::utils::{parse_endpoint_info_bytes, DeviceType, RemoteDeviceInfo};

const INNER_NAME: &str = "BleClient";

const QS_SERVICE_UUID: u16 = 0xFEF3;
const RECV_MTU: u16 = 4096;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const GHOST_WAIT: Duration = Duration::from_secs(6);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Freshness window for reusing a live `BleTarget` discovered by `ble_discovery`
/// without triggering a redundant BLE re-scan when the user clicks Send.
const TARGET_CACHE_TTL: Duration = Duration::from_secs(25);

static TARGET_CACHE: Lazy<Mutex<HashMap<String, (BleTarget, Instant)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn cache_key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Store a freshly observed live `BleTarget` so `connect_ble_task` can dial it
/// immediately (0 ms scan) before falling back to a fresh BLE scan.
pub(crate) fn cache_ble_target(target: &BleTarget) {
    cache_ble_target_at(target, Instant::now());
}

fn cache_ble_target_at(target: &BleTarget, now: Instant) {
    let key = cache_key(&target.rdi.name);
    if key.is_empty() {
        return;
    }
    if let Ok(mut map) = TARGET_CACHE.lock() {
        map.insert(key, (target.clone(), now));
    }
}

/// Look up a fresh cached `BleTarget` by device name (exact case-insensitive
/// match first, then substring match matching `scan_once` semantics).
pub fn cached_ble_target(name: &str) -> Option<BleTarget> {
    cached_ble_target_at(name, Instant::now())
}

fn cached_ble_target_at(name: &str, now: Instant) -> Option<BleTarget> {
    let needle = cache_key(name);
    if needle.is_empty() {
        return None;
    }
    let mut map = TARGET_CACHE.lock().ok()?;
    map.retain(|_, (_, seen_at)| now.saturating_duration_since(*seen_at) <= TARGET_CACHE_TTL);
    if let Some((target, _)) = map.get(&needle) {
        return Some(target.clone());
    }
    map.iter()
        .find(|(k, _)| k.contains(&needle))
        .map(|(_, (t, _))| t.clone())
}

/// Remove a cached `BleTarget` (e.g. after a dial failure due to RPA rotation).
pub fn invalidate_cached_ble_target(name: &str) {
    let needle = cache_key(name);
    if let Ok(mut map) = TARGET_CACHE.lock() {
        map.remove(&needle);
    }
}

#[derive(Debug, Clone)]
pub struct BleTarget {
    pub addr: Address,
    pub addr_type: AddressType,
    pub psm: Option<u16>,
    pub bt_mac: Option<Address>,
    pub endpoint_id: [u8; 4],
    pub rdi: RemoteDeviceInfo,
}

#[derive(Debug, Clone)]
pub struct ReceiverAdvert {
    pub endpoint_id: [u8; 4],
    pub device_type: DeviceType,
    pub name: Option<String>,
    pub psm: Option<u16>,
    pub bt_mac: Option<Address>,
    pub visible: bool,
    pub salt: Option<[u8; 2]>,
    pub encrypted_metadata_key: Option<[u8; 14]>,
}

pub fn decode_receiver_advert(sd: &[u8]) -> Option<ReceiverAdvert> {
    if sd.is_empty() || sd[0] >> 5 != 2 {
        return None;
    }
    let fast = sd[0] & 0x02 != 0;
    let (data, trailer): (&[u8], &[u8]) = if fast {
        let len = *sd.get(1)? as usize;
        (sd.get(2..2 + len)?, sd.get(2 + len..)?)
    } else {
        if sd.len() < 8 || sd[1..4] != SVC_HASH {
            return None;
        }
        let len = u32::from_be_bytes([sd[4], sd[5], sd[6], sd[7]]) as usize;
        (sd.get(8..8 + len)?, sd.get(8 + len..)?)
    };

    let eid_at = if fast { 1 } else { 4 };
    if !fast && (data.len() < 4 || data[1..4] != SVC_HASH) {
        return None;
    }
    let endpoint_id: [u8; 4] = data.get(eid_at..eid_at + 4)?.try_into().ok()?;

    let elen = *data.get(eid_at + 4)? as usize;
    let einfo = data.get(eid_at + 5..eid_at + 5 + elen)?;

    let (device_type, visible, name, salt, encrypted_metadata_key) =
        match parse_endpoint_info_bytes(einfo) {
            Ok(parsed) => (
                parsed.device_type,
                parsed.visible,
                parsed.name,
                Some(parsed.salt),
                Some(parsed.encrypted_metadata_key),
            ),
            Err(_) => {
                let (dt, vis) = match einfo.first() {
                    Some(b) => (DeviceType::from_raw_value((b >> 1) & 0x7), b & 0x10 == 0),
                    None => (DeviceType::Unknown, true),
                };
                (dt, vis, None, None, None)
            }
        };

    let bt_mac = if !fast {
        let mac_at = eid_at + 5 + elen;
        data.get(mac_at..mac_at + 6)
            .and_then(|b| <[u8; 6]>::try_from(b).ok())
            .filter(|b| b.iter().any(|&x| x != 0))
            .map(Address::new)
    } else {
        None
    };

    let psm = if !fast && trailer.len() >= 5 && trailer[2] & 0x01 != 0 {
        Some(u16::from_be_bytes([trailer[3], trailer[4]])).filter(|p| *p != 0)
    } else {
        None
    };

    Some(ReceiverAdvert {
        endpoint_id,
        device_type,
        name,
        psm,
        bt_mac,
        visible,
        salt,
        encrypted_metadata_key,
    })
}

impl ReceiverAdvert {
    /// Converts a decoded BLE advertisement into a connectable `BleTarget`.
    pub fn into_target(self, addr: Address, addr_type: AddressType) -> Option<BleTarget> {
        if !self.visible {
            return None;
        }

        if self.psm.is_none() && self.bt_mac.is_none() {
            return None;
        }

        Some(BleTarget {
            addr,
            addr_type,
            psm: self.psm,
            bt_mac: self.bt_mac,
            endpoint_id: self.endpoint_id,
            rdi: RemoteDeviceInfo {
                name: self.name.unwrap_or_else(|| addr.to_string()),
                device_type: self.device_type,
            },
        })
    }
}

pub async fn scan_once(
    adapter: &Adapter,
    timeout: Duration,
    want_name: Option<&str>,
    ctk: &CancellationToken,
) -> Result<Vec<BleTarget>, anyhow::Error> {
    if ctk.is_cancelled() {
        return Ok(Vec::new());
    }
    if let Err(e) = adapter
        .set_discovery_filter(DiscoveryFilter {
            transport: DiscoveryTransport::Le,
            duplicate_data: true,
            ..Default::default()
        })
        .await
    {
        debug!("{INNER_NAME}: set_discovery_filter: {e} (proceeding)");
    }
    let mut events = adapter.discover_devices_with_changes().await?;
    let uuid = Uuid::from_u16(QS_SERVICE_UUID);
    let deadline = Instant::now() + timeout;
    let mut wake = deadline;
    let mut targets: HashMap<Address, BleTarget> = HashMap::new();
    let mut logged: std::collections::HashSet<Address> = std::collections::HashSet::new();
    let mut ghost: Option<BleTarget> = None;

    loop {
        let ev = tokio::select! {
            _ = ctk.cancelled() => return Ok(Vec::new()),
            _ = tokio::time::sleep_until(wake) => break,
            ev = events.next() => match ev { Some(e) => e, None => break },
        };
        let addr = match ev {
            AdapterEvent::DeviceAdded(a) => a,
            _ => continue,
        };
        let Ok(dev) = adapter.device(addr) else { continue };
        let Ok(Some(sd)) = dev.service_data().await else { continue };
        let Some(bytes) = sd.get(&uuid) else { continue };
        let Some(advert) = decode_receiver_advert(bytes) else { continue };
        let addr_type = dev.address_type().await.unwrap_or(AddressType::LeRandom);
        if let Some(t) = advert.into_target(addr, addr_type) {
            if want_name.is_some_and(|w| !t.rdi.name.to_lowercase().contains(&w.to_lowercase())) {
                continue;
            }
            let live = dev.rssi().await.ok().flatten().is_some();
            if logged.insert(addr) {
                info!(
                    "{INNER_NAME}: receiver {} ({}) psm={:?} bt_mac={:?} name {:?}{}",
                    addr,
                    addr_type,
                    t.psm,
                    t.bt_mac,
                    t.rdi.name,
                    if live { "" } else { " (cached)" }
                );
            }
            if !live {
                if ghost.is_none() {
                    wake = wake.min(Instant::now() + GHOST_WAIT);
                }
                ghost.get_or_insert(t);
                continue;
            }
            cache_ble_target(&t);
            targets.insert(addr, t);
            break;
        }
    }

    if targets.is_empty() {
        if let Some(g) = ghost {
            targets.insert(g.addr, g);
        }
    }
    Ok(targets.into_values().collect())
}

static DISCOVERY_SUPPRESSORS: AtomicUsize = AtomicUsize::new(0);
static DISCOVERY_NOTIFY: Lazy<Notify> = Lazy::new(Notify::new);

#[derive(Debug)]
pub struct BleDiscoverySuppressor(());

impl BleDiscoverySuppressor {
    pub fn new() -> Self {
        DISCOVERY_SUPPRESSORS.fetch_add(1, Ordering::SeqCst);
        DISCOVERY_NOTIFY.notify_waiters();
        Self(())
    }
}

impl Default for BleDiscoverySuppressor {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BleDiscoverySuppressor {
    fn drop(&mut self) {
        if DISCOVERY_SUPPRESSORS.fetch_sub(1, Ordering::SeqCst) == 1 {
            DISCOVERY_NOTIFY.notify_waiters();
        }
    }
}

fn discovery_suppressed() -> bool {
    DISCOVERY_SUPPRESSORS.load(Ordering::SeqCst) > 0
}

async fn scan_all(
    adapter: &Adapter,
    window: Duration,
    ctk: &CancellationToken,
) -> Result<Vec<BleTarget>, anyhow::Error> {
    if discovery_suppressed() || ctk.is_cancelled() {
        return Ok(Vec::new());
    }
    if let Err(e) = adapter
        .set_discovery_filter(DiscoveryFilter {
            transport: DiscoveryTransport::Le,
            duplicate_data: true,
            ..Default::default()
        })
        .await
    {
        debug!("{INNER_NAME}: set_discovery_filter: {e} (proceeding)");
    }
    let mut events = adapter.discover_devices_with_changes().await?;
    let uuid = Uuid::from_u16(QS_SERVICE_UUID);
    let deadline = Instant::now() + window;
    let mut targets: HashMap<String, BleTarget> = HashMap::new();

    loop {
        let notified = DISCOVERY_NOTIFY.notified();
        tokio::pin!(notified);
        if discovery_suppressed() || ctk.is_cancelled() {
            break;
        }
        let ev = tokio::select! {
            _ = ctk.cancelled() => break,
            _ = tokio::time::sleep_until(deadline) => break,
            _ = &mut notified => {
                if discovery_suppressed() { break; }
                continue;
            }
            ev = events.next() => match ev { Some(e) => e, None => break },
        };
        let AdapterEvent::DeviceAdded(addr) = ev else { continue };
        let Ok(dev) = adapter.device(addr) else { continue };
        if dev.rssi().await.ok().flatten().is_none() {
            continue;
        }
        let Ok(Some(sd)) = dev.service_data().await else { continue };
        let Some(bytes) = sd.get(&uuid) else { continue };
        let Some(advert) = decode_receiver_advert(bytes) else { continue };
        let addr_type = dev.address_type().await.unwrap_or(AddressType::LeRandom);
        if let Some(t) = advert.into_target(addr, addr_type) {
            cache_ble_target(&t);
            targets.insert(t.rdi.name.clone(), t);
        }
    }
    Ok(targets.into_values().collect())
}

const DISCOVERY_WINDOW: Duration = Duration::from_secs(3);
const DISCOVERY_PAUSE: Duration = Duration::from_secs(4);

pub async fn ble_discovery(sender: Sender<EndpointInfo>, ctk: CancellationToken) {
    let adapter = match async {
        let session = bluer::Session::new().await?;
        session.default_adapter().await
    }
    .await
    {
        Ok(a) => a,
        Err(e) => {
            warn!("{INNER_NAME}: discovery couldn't open Bluetooth adapter: {e}");
            return;
        }
    };
    let _ = adapter.set_powered(true).await;
    let _scan_suppressor = crate::hdl::BleScanSuppressor::new();
    info!("{INNER_NAME}: BLE recipient discovery starting");

    loop {
        if ctk.is_cancelled() {
            break;
        }
        if discovery_suppressed() {
            let notified = DISCOVERY_NOTIFY.notified();
            tokio::pin!(notified);
            if !discovery_suppressed() {
                continue;
            }
            tokio::select! {
                _ = ctk.cancelled() => break,
                _ = &mut notified => continue,
                _ = tokio::time::sleep(Duration::from_secs(1)) => continue,
            }
        }
        match scan_all(&adapter, DISCOVERY_WINDOW, &ctk).await {
            Ok(found) => {
                if ctk.is_cancelled() {
                    break;
                }
                for t in found {
                    let _ = sender.send(EndpointInfo {
                        id: format!("ble://{}", t.rdi.name),
                        name: Some(t.rdi.name.clone()),
                        rtype: Some(t.rdi.device_type),
                        present: Some(true),
                        ble_addr: Some(t.bt_mac.unwrap_or(t.addr).to_string()),
                        ble_psm: t.psm,
                        ..Default::default()
                    });
                }
            }
            Err(e) => debug!("{INNER_NAME}: discovery scan failed: {e}"),
        }
        tokio::select! {
            _ = ctk.cancelled() => break,
            _ = tokio::time::sleep(DISCOVERY_PAUSE) => {}
        }
    }
    info!("{INNER_NAME}: BLE recipient discovery stopped");
}

pub async fn dial(
    adapter: &Adapter,
    target: &BleTarget,
) -> Result<MigratableStream, anyhow::Error> {
    let Some(psm) = target.psm else {
        if let Some(bt_mac) = target.bt_mac {
            return dial_rfcomm(bt_mac).await;
        }
        anyhow::bail!(
            "target {} has neither an L2CAP PSM nor a Classic BT MAC",
            target.addr
        );
    };

    let local = adapter.address().await?;
    // Only disconnect and settle if BlueZ actually holds an existing ACL link
    // to this peer; avoiding an unconditional 500 ms sleep cuts cold connect
    // latency by half a second.
    if let Ok(dev) = adapter.device(target.addr) {
        if dev.is_connected().await.unwrap_or(false) {
            let _ = dev.disconnect().await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    let mut stream = None;
    for attempt in 1..=5 {
        let socket = Socket::<Stream>::new_stream()?;
        socket.set_security(Security {
            level: SecurityLevel::Low,
            key_size: 0,
        })?;
        socket.set_recv_mtu(RECV_MTU)?;
        socket.bind(SocketAddr::new(local, AddressType::LePublic, 0))?;

        let t0 = Instant::now();
        let mut s = match tokio::time::timeout(
            CONNECT_TIMEOUT,
            socket.connect(SocketAddr::new(target.addr, target.addr_type, psm)),
        )
        .await
        {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                debug!("{INNER_NAME}: connect attempt {attempt} failed: {e}");
                tokio::time::sleep(Duration::from_millis(150)).await;
                continue;
            }
            Err(_) => {
                debug!("{INNER_NAME}: connect attempt {attempt} timed out");
                continue;
            }
        };

        let mut sent = false;
        for _ in 1..=30 {
            match send_frame(&mut s, &[CMD_REQUEST_DATA_CONNECTION]).await {
                Ok(()) => {
                    sent = true;
                    break;
                }
                Err(e) => {
                    let enotconn = e
                        .downcast_ref::<std::io::Error>()
                        .and_then(|io| io.raw_os_error())
                        == Some(107);
                    if !enotconn {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
        if sent {
            info!(
                "{INNER_NAME}: connected L2CAP to {} (psm {psm}) in {:?} (attempt {attempt})",
                target.addr,
                t0.elapsed()
            );
            stream = Some(s);
            break;
        }
        drop(s);
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    let mut stream = match stream {
        Some(s) => s,
        None => {
            // Fallback to Classic RFCOMM if available
            if let Some(bt_mac) = target.bt_mac {
                warn!("{INNER_NAME}: L2CAP CoC failed, falling back to Classic RFCOMM ({bt_mac})");
                return dial_rfcomm(bt_mac).await;
            }
            anyhow::bail!("couldn't establish a live L2CAP channel to {}", target.addr);
        }
    };

    let mut leftover: Vec<u8> = Vec::new();
    let ready_deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    loop {
        let msg = tokio::select! {
            _ = tokio::time::sleep_until(ready_deadline) => {
                anyhow::bail!("no DataConnectionReady from {} within {:?}", target.addr, HANDSHAKE_TIMEOUT);
            }
            frame = read_frame(&mut stream, &mut leftover) => match frame? {
                Some(m) => m,
                None => anyhow::bail!("{} closed during data-connection handshake", target.addr),
            },
        };
        if msg == [CMD_RESPONSE_DATA_CONNECTION_READY] {
            break;
        }
    }

    stream.write_all(&build_intro_frame()).await?;
    let (outbound_side, local_dup) = tokio::io::duplex(64 * 1024);
    tokio::spawn(bridge(stream, local_dup, leftover));
    Ok(MigratableStream::Ble(outbound_side))
}

async fn bridge(mut stream: Stream, local: tokio::io::DuplexStream, mut leftover: Vec<u8>) {
    let (mut local_rd, mut local_wr) = tokio::io::split(local);
    let mut out_buf: Vec<u8> = Vec::new();
    let mut rbuf = [0u8; 2048];

    loop {
        tokio::select! {
            frame = read_frame(&mut stream, &mut leftover) => {
                let msg = match frame {
                    Ok(Some(m)) => m,
                    Ok(None) => break,
                    Err(e) => { debug!("{INNER_NAME}: read error: {e}"); break; }
                };
                if msg.len() < 3 { continue; }
                if msg[..3] == [0, 0, 0] {
                    let ctrl = if msg.len() >= 5 && msg[3] == 0x08 { msg[4] } else { 0 };
                    if ctrl == SOCKET_CTRL_DISCONNECTION {
                        break;
                    }
                } else if msg[..3] == SVC_HASH {
                    if local_wr.write_all(&msg[3..]).await.is_err() { break; }
                    if stream.write_all(&build_ack_frame(msg.len() - 3)).await.is_err() { break; }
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
                            if stream.write_all(&frame).await.is_err() { return; }
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }
    info!("{INNER_NAME}: BLE send session ended");
}

const NEARBY_SHARING_RFCOMM_UUID: [u8; 16] = [
    0xa8, 0x2e, 0xfa, 0x21, 0xae, 0x5c, 0x3d, 0xde, 0x9b, 0xbc, 0xf1, 0x6d, 0xa7, 0xb1, 0x6c, 0x5a,
];

async fn sdp_lookup_rfcomm_channel(bt_mac: Address) -> Result<u8, anyhow::Error> {
    let mut pdu = Vec::with_capacity(32);
    pdu.extend_from_slice(&[0x06, 0x00, 0x01, 0x00, 0x1b]);
    pdu.extend_from_slice(&[0x35, 0x11, 0x1c]);
    pdu.extend_from_slice(&NEARBY_SHARING_RFCOMM_UUID);
    pdu.extend_from_slice(&[0x02, 0x00, 0x35, 0x03, 0x09, 0x00, 0x04, 0x00]);

    let mut last_err = None;
    for attempt in 1..=3u8 {
        let sock = Socket::<bluer::l2cap::SeqPacket>::new_seq_packet()?;
        sock.bind(SocketAddr::new(Address::any(), AddressType::BrEdr, 0))?;
        let sdp = match tokio::time::timeout(
            CONNECT_TIMEOUT,
            sock.connect(SocketAddr::new(bt_mac, AddressType::BrEdr, 1)),
        )
        .await
        {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                last_err = Some(anyhow::Error::from(e));
                if attempt < 3 { tokio::time::sleep(Duration::from_millis(200)).await; }
                continue;
            }
            Err(_) => {
                last_err = Some(anyhow::anyhow!("SDP connect to {bt_mac} timed out"));
                if attempt < 3 { tokio::time::sleep(Duration::from_millis(200)).await; }
                continue;
            }
        };

        if let Err(e) = sdp.send(&pdu).await {
            last_err = Some(anyhow::Error::from(e));
            if attempt < 3 { tokio::time::sleep(Duration::from_millis(200)).await; }
            continue;
        }
        let mut resp = [0u8; 1024];
        let n = match tokio::time::timeout(Duration::from_secs(5), sdp.recv(&mut resp)).await {
            Ok(Ok(n)) => n,
            Ok(Err(e)) => {
                last_err = Some(anyhow::Error::from(e));
                if attempt < 3 { tokio::time::sleep(Duration::from_millis(200)).await; }
                continue;
            }
            Err(_) => {
                last_err = Some(anyhow::anyhow!("SDP response from {bt_mac} timed out"));
                continue;
            }
        };

        return parse_sdp_rfcomm_channel(&resp[..n]).ok_or_else(|| {
            anyhow::anyhow!("NearbySharing RFCOMM service not advertised on {bt_mac}")
        });
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("SDP lookup on {bt_mac} failed")))
}

fn parse_sdp_rfcomm_channel(resp: &[u8]) -> Option<u8> {
    resp.windows(5)
        .find(|w| w[0..4] == [0x19, 0x00, 0x03, 0x08])
        .map(|w| w[4])
        .filter(|&ch| (1..=30).contains(&ch))
}

async fn dial_rfcomm(bt_mac: Address) -> Result<MigratableStream, anyhow::Error> {
    let channel = sdp_lookup_rfcomm_channel(bt_mac).await?;

    let t0 = Instant::now();
    let mut last_err = None;
    for attempt in 1..=2u8 {
        let sock = bluer::rfcomm::Socket::new()?;
        sock.set_security(bluer::rfcomm::Security {
            level: bluer::rfcomm::SecurityLevel::Low,
            key_size: 0,
        })?;
        sock.bind(bluer::rfcomm::SocketAddr::new(Address::any(), 0))?;
        match tokio::time::timeout(
            Duration::from_secs(10),
            sock.connect(bluer::rfcomm::SocketAddr::new(bt_mac, channel)),
        )
        .await
        {
            Ok(Ok(stream)) => {
                info!(
                    "{INNER_NAME}: connected RFCOMM to {bt_mac} (ch {channel}) in {:?} (attempt {attempt})",
                    t0.elapsed()
                );
                return Ok(MigratableStream::Rfcomm(stream));
            }
            Ok(Err(e)) => {
                last_err = Some(anyhow::Error::from(e));
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
            Err(_) => {
                last_err = Some(anyhow::anyhow!(
                    "RFCOMM connect to {bt_mac} ch {channel} timed out"
                ));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("RFCOMM connect to {bt_mac} failed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_samsung_bt_mac_without_psm() {
        let bytes = hex::decode(
            "48fc9f5e0000003723fc9f5e44534d4526227d2303dcb6a28548a064682187d1\
             ba93115175616e6727732053323420556c7472610201018007941efba200001b\
             20023fa017d1a5aed158b3ff5a90e3b07cd420717043648cdd8d4154c34450a3\
             d4e0f95262841505730000841506610000841504730000841507610000831501ffff",
        )
        .unwrap();
        let adv = decode_receiver_advert(&bytes).expect("should decode Samsung advert");
        assert!(adv.visible);
        assert_eq!(adv.name.as_deref(), Some("Quang's S24 Ultra"));
        assert_eq!(adv.endpoint_id, *b"DSME");
        assert_eq!(adv.psm, None);
        assert_eq!(
            adv.bt_mac,
            Some(Address::new([0x80, 0x07, 0x94, 0x1e, 0xfb, 0xa2]))
        );
    }

    #[test]
    fn parses_sdp_rfcomm_channel() {
        let resp =
            hex::decode("070001001900163514360011090004350c35031901003505190003080900").unwrap();
        assert_eq!(parse_sdp_rfcomm_channel(&resp), Some(9));
    }

    #[test]
    fn target_cache_hits_expires_and_invalidates() {
        let target = BleTarget {
            addr: Address::new([0x11, 0x22, 0x33, 0x44, 0x55, 0x66]),
            addr_type: AddressType::LeRandom,
            psm: Some(128),
            bt_mac: None,
            endpoint_id: *b"FAST",
            rdi: RemoteDeviceInfo {
                name: "Pixel 9 Pro".into(),
                device_type: DeviceType::Phone,
            },
        };
        let t0 = Instant::now();
        cache_ble_target_at(&target, t0);

        // Exact case-insensitive hit
        let hit = cached_ble_target_at("pixel 9 pro", t0 + Duration::from_secs(5))
            .expect("should hit fresh cache");
        assert_eq!(hit.psm, Some(128));
        assert_eq!(hit.addr, target.addr);

        // Invalidating removes entry
        invalidate_cached_ble_target("Pixel 9 Pro");
        assert!(cached_ble_target_at("Pixel 9 Pro", t0 + Duration::from_secs(5)).is_none());

        // TTL expiry evicts stale entries
        cache_ble_target_at(&target, t0);
        assert!(
            cached_ble_target_at("Pixel 9 Pro", t0 + TARGET_CACHE_TTL + Duration::from_secs(1))
                .is_none()
        );
    }
}
