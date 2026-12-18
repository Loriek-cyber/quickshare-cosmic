use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::sync::broadcast::Sender;
use tokio::sync::mpsc::Receiver;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::channel::{ChannelAction, ChannelDirection, ChannelMessage, TransferType};
use crate::errors::AppError;
use crate::hdl::info::TransferMetadata;
use crate::hdl::{InboundRequest, OutboundPayload, OutboundRequest, State};
use crate::listen::{Listeners, REFRESH_INTERVAL};
use crate::utils::RemoteDeviceInfo;

const INNER_NAME: &str = "TcpServer";

#[cfg(all(feature = "experimental", target_os = "linux"))]
const SMALL_SEND_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize, TS)]
#[ts(export)]
pub struct SendInfo {
    pub id: String,
    pub name: String,
    pub addr: String,
    pub ob: OutboundPayload,
    /// When true, send over Bluetooth (BLE L2CAP CoC / Classic RFCOMM) with
    /// automatic Wi-Fi LAN / Wi-Fi Direct / Hotspot bandwidth upgrade.
    #[serde(default)]
    pub ble: bool,
}

/// Normalizes the target key used to deduplicate concurrent outbound transfers
/// to the same peer (regardless of whether the peer is addressed by Wi-Fi IP or BLE).
pub(crate) fn outbound_dedup_key(si: &SendInfo) -> String {
    let name = si.name.trim();
    if !name.is_empty() && !name.eq_ignore_ascii_case("unknown") {
        name.to_ascii_lowercase()
    } else {
        si.id.clone()
    }
}

struct ActiveOutboundGuard {
    active: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl ActiveOutboundGuard {
    fn try_acquire(active: &Arc<Mutex<HashSet<String>>>, key: String) -> Option<Self> {
        let mut set = active.lock().unwrap();
        if set.insert(key.clone()) {
            Some(Self {
                active: active.clone(),
                key,
            })
        } else {
            None
        }
    }
}

impl Drop for ActiveOutboundGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.active.lock() {
            set.remove(&self.key);
        }
    }
}

pub struct TcpServer {
    endpoint_id: [u8; 4],
    listeners: Listeners,
    sender: Sender<ChannelMessage>,
    connect_receiver: Receiver<SendInfo>,
    active_outbound: Arc<Mutex<HashSet<String>>>,
}

impl TcpServer {
    pub fn new(
        endpoint_id: [u8; 4],
        listeners: Listeners,
        sender: Sender<ChannelMessage>,
        connect_receiver: Receiver<SendInfo>,
    ) -> Result<Self, anyhow::Error> {
        Ok(Self {
            endpoint_id,
            listeners,
            sender,
            connect_receiver,
            active_outbound: Arc::new(Mutex::new(HashSet::new())),
        })
    }

    pub async fn run(&mut self, ctk: CancellationToken) -> Result<(), anyhow::Error> {
        info!("{INNER_NAME}: service starting");
        let mut refresh = tokio::time::interval(REFRESH_INTERVAL);
        refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            let cctk = ctk.clone();

            tokio::select! {
                _ = ctk.cancelled() => {
                    info!("{INNER_NAME}: tracker cancelled, breaking");
                    break;
                }
                Some(i) = self.connect_receiver.recv() => {
                    info!("{INNER_NAME}: connect_receiver: got {:?}", i);
                    let dedup_key = outbound_dedup_key(&i);
                    let Some(guard) = ActiveOutboundGuard::try_acquire(&self.active_outbound, dedup_key) else {
                        warn!(
                            "{INNER_NAME}: ignoring duplicate send_payload to {:?} ({}) while a transfer to this device is already in progress",
                            i.name, i.id
                        );
                        continue;
                    };

                    // Spawn outbound transfers so `TcpServer::run` stays responsive:
                    // 1) duplicate clicks arriving while connecting are drained & dropped
                    //    immediately instead of queuing up and sending the file twice,
                    // 2) inbound transfers & listener refreshes are never blocked.
                    let endpoint_id = self.endpoint_id;
                    let sender = self.sender.clone();
                    tokio::spawn(async move {
                        let _guard = guard;
                        let report_id = i.id.clone();
                        let OutboundPayload::Files(ref files) = i.ob;

                        // Subscribe BEFORE emitting SentUkeyClientInit so there is zero
                        // window where a UI CancelTransfer can be missed.
                        let transfer_rx = sender.subscribe();
                        let connect_ctk = cctk.child_token();
                        let cancel_ctk = connect_ctk.clone();
                        let mut cancel_rx = sender.subscribe();
                        let cancel_id = report_id.clone();
                        let cancel_watcher = tokio::spawn(async move {
                            loop {
                                tokio::select! {
                                    _ = cancel_ctk.cancelled() => break,
                                    msg = cancel_rx.recv() => match msg {
                                        Ok(cm)
                                            if cm.id == cancel_id
                                                && cm.direction != ChannelDirection::LibToFront
                                                && cm.action == Some(ChannelAction::CancelTransfer) =>
                                        {
                                            debug!("{INNER_NAME}: UI cancelled outbound {cancel_id} during connect");
                                            cancel_ctk.cancel();
                                            break;
                                        }
                                        Ok(_) => {}
                                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                                    }
                                }
                            }
                        });

                        let _ = sender.send(ChannelMessage {
                            id: report_id.clone(),
                            direction: ChannelDirection::LibToFront,
                            rtype: Some(TransferType::Outbound),
                            state: Some(State::SentUkeyClientInit),
                            meta: Some(TransferMetadata {
                                id: report_id.clone(),
                                source: Some(RemoteDeviceInfo {
                                    device_type: crate::DeviceType::Unknown,
                                    name: i.name.clone(),
                                }),
                                files: Some(files.clone()),
                                ..Default::default()
                            }),
                            ..Default::default()
                        });

                        let res = Self::connect_task(
                            endpoint_id,
                            sender.clone(),
                            transfer_rx,
                            cctk.clone(),
                            connect_ctk.clone(),
                            &cancel_watcher,
                            i,
                        )
                        .await;
                        cancel_watcher.abort();

                        match res {
                            Ok(()) => {}
                            Err(e) if matches!(e.downcast_ref(), Some(AppError::NotAnError)) => {}
                            Err(e) => {
                                if connect_ctk.is_cancelled() && !cctk.is_cancelled() {
                                    let _ = sender.send(ChannelMessage {
                                        id: report_id,
                                        direction: ChannelDirection::LibToFront,
                                        rtype: Some(TransferType::Outbound),
                                        state: Some(State::Cancelled),
                                        ..Default::default()
                                    });
                                } else {
                                    error!("{INNER_NAME}: error sending: {e}");
                                    let _ = sender.send(ChannelMessage {
                                        id: report_id,
                                        direction: ChannelDirection::LibToFront,
                                        rtype: Some(TransferType::Outbound),
                                        state: Some(State::Disconnected),
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    });
                }
                _ = refresh.tick() => self.listeners.refresh().await,
                (socket, remote_addr) = self.listeners.accept() => {
                    trace!("{INNER_NAME}: new client: {remote_addr}");
                    let esender = self.sender.clone();
                    let csender = self.sender.clone();

                    tokio::spawn(async move {
                        #[cfg(feature = "experimental")]
                        let _scan_suppressor = crate::hdl::BleScanSuppressor::new();
                        let mut ir = InboundRequest::new(socket, remote_addr.to_string(), csender);

                        loop {
                            match ir.handle().await {
                                Ok(_) => {}
                                Err(e) => match e.downcast_ref() {
                                    Some(AppError::NotAnError) => break,
                                    None => {
                                        if ir.state.state == State::Initial {
                                            break;
                                        }
                                        if !matches!(
                                            ir.state.state,
                                            State::Finished | State::Cancelled | State::Rejected
                                        ) {
                                            ir.abort_transport();
                                            let _ = esender.send(ChannelMessage {
                                                id: remote_addr.to_string(),
                                                direction: ChannelDirection::LibToFront,
                                                rtype: Some(TransferType::Inbound),
                                                state: Some(State::Disconnected),
                                                ..Default::default()
                                            });
                                        }
                                        if ir.state.state == State::Finished {
                                            debug!("{INNER_NAME}: connection closed after transfer: {e}");
                                        } else {
                                            error!("{INNER_NAME}: error while handling client: {e} ({:?})", ir.state.state);
                                        }
                                        break;
                                    }
                                },
                            }
                        }
                    });
                }
            }
        }

        Ok(())
    }

    async fn connect_task(
        endpoint_id: [u8; 4],
        sender: Sender<ChannelMessage>,
        transfer_rx: tokio::sync::broadcast::Receiver<ChannelMessage>,
        ctk: CancellationToken,
        connect_ctk: CancellationToken,
        cancel_watcher: &tokio::task::JoinHandle<()>,
        si: SendInfo,
    ) -> Result<(), anyhow::Error> {
        #[cfg(all(feature = "experimental", target_os = "linux"))]
        if si.ble || si.id.starts_with("ble://") {
            return Self::connect_ble_task(
                endpoint_id,
                sender,
                transfer_rx,
                ctk,
                connect_ctk,
                cancel_watcher,
                si,
            )
            .await;
        }

        #[cfg(all(feature = "experimental", target_os = "linux"))]
        let _disc_suppressor = crate::hdl::BleDiscoverySuppressor::new();
        #[cfg(feature = "experimental")]
        let _scan_suppressor = crate::hdl::BleScanSuppressor::new();

        debug!("{INNER_NAME}: Connecting over Wi-Fi LAN to: {}", si.addr);
        let socket = tokio::select! {
            _ = connect_ctk.cancelled() => {
                return Err(anyhow::anyhow!("transfer cancelled while connecting"));
            }
            conn = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                TcpStream::connect(si.addr.clone()),
            ) => {
                conn.map_err(|_| {
                    anyhow::anyhow!(
                        "connect to {} timed out — device may have left the network",
                        si.addr
                    )
                })??
            }
        };
        crate::hdl::configure_tcp_socket(&socket);

        #[cfg(all(feature = "experimental", target_os = "linux"))]
        let socket = crate::hdl::MigratableStream::Tcp(socket);

        let mut or = OutboundRequest::new_with_receiver(
            endpoint_id,
            socket,
            si.id.clone(),
            sender.clone(),
            transfer_rx,
            si.ob,
            RemoteDeviceInfo {
                device_type: crate::DeviceType::Unknown,
                name: si.name,
            },
        );
        // OutboundRequest owns `transfer_rx` (subscribed before SentUkeyClientInit),
        // so it will receive any CancelTransfer sent during or after connect.
        cancel_watcher.abort();
        if connect_ctk.is_cancelled() {
            or.abort_transport();
            return Err(anyhow::anyhow!("transfer cancelled before handshake"));
        }

        or.send_connection_request().await?;
        or.send_ukey2_client_init().await?;

        Self::drive_outbound(sender, ctk, or, si.id).await;
        Ok(())
    }

    #[cfg(all(feature = "experimental", target_os = "linux"))]
    async fn connect_ble_task(
        endpoint_id: [u8; 4],
        sender: Sender<ChannelMessage>,
        transfer_rx: tokio::sync::broadcast::Receiver<ChannelMessage>,
        ctk: CancellationToken,
        connect_ctk: CancellationToken,
        cancel_watcher: &tokio::task::JoinHandle<()>,
        si: SendInfo,
    ) -> Result<(), anyhow::Error> {
        use std::time::Duration;

        use crate::hdl::{cached_ble_target, dial, invalidate_cached_ble_target, scan_once};

        debug!("{INNER_NAME}: BLE send to {:?}", si.name);
        let session = bluer::Session::new().await?;
        let adapter = session.default_adapter().await?;
        adapter.set_powered(true).await?;

        let _disc_suppressor = crate::hdl::BleDiscoverySuppressor::new();
        let _suppressor = crate::hdl::BleScanSuppressor::new();

        let mut tried: Vec<bluer::Address> = Vec::new();
        let mut connected = None;
        let mut last_err: Option<anyhow::Error> = None;

        // Fast path (0 ms scan): if `ble_discovery` already observed a fresh
        // live advertisement for this peer, dial it immediately instead of
        // paying for a redundant BLE scan before connecting.
        if let Some(target) = cached_ble_target(&si.name) {
            if connect_ctk.is_cancelled() {
                return Err(anyhow::anyhow!("transfer cancelled while dialing BLE"));
            }
            info!(
                "{INNER_NAME}: fast-dialing cached BLE target {} (psm={:?} bt_mac={:?})",
                target.addr, target.psm, target.bt_mac
            );
            let dial_res = tokio::select! {
                _ = connect_ctk.cancelled() => {
                    return Err(anyhow::anyhow!("transfer cancelled while dialing BLE"));
                }
                r = dial(&adapter, &target) => r,
            };
            match dial_res {
                Ok(stream) => {
                    connected = Some((stream, target.rdi));
                }
                Err(e) => {
                    warn!(
                        "{INNER_NAME}: cached fast-dial {} failed ({e}); falling back to fresh BLE scan",
                        target.addr
                    );
                    invalidate_cached_ble_target(&si.name);
                    tried.push(target.addr);
                    last_err = Some(e);
                }
            }
        }

        if connected.is_none() {
            for round in 1..=3u8 {
                if connect_ctk.is_cancelled() {
                    return Err(anyhow::anyhow!("transfer cancelled while scanning BLE"));
                }
                if round > 1 {
                    tokio::select! {
                        _ = connect_ctk.cancelled() => {
                            return Err(anyhow::anyhow!("transfer cancelled while retrying BLE"));
                        }
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                    }
                }
                let targets =
                    match scan_once(&adapter, Duration::from_secs(20), Some(&si.name), &connect_ctk)
                        .await
                    {
                        Ok(t) => t,
                        Err(e) => {
                            warn!("{INNER_NAME}: BLE scan round {round} failed ({e}); retrying");
                            last_err = Some(e);
                            continue;
                        }
                    };
                if connect_ctk.is_cancelled() {
                    return Err(anyhow::anyhow!("transfer cancelled while scanning BLE"));
                }
                let (fresh, retry): (Vec<_>, Vec<_>) =
                    targets.into_iter().partition(|t| !tried.contains(&t.addr));
                let Some(target) = fresh
                    .into_iter()
                    .next()
                    .or_else(|| retry.into_iter().next())
                else {
                    last_err = Some(anyhow::anyhow!(
                        "{} is no longer advertising over BLE",
                        si.name
                    ));
                    continue;
                };
                let dial_res = tokio::select! {
                    _ = connect_ctk.cancelled() => {
                        return Err(anyhow::anyhow!("transfer cancelled while dialing BLE"));
                    }
                    r = dial(&adapter, &target) => r,
                };
                match dial_res {
                    Ok(stream) => {
                        connected = Some((stream, target.rdi));
                        break;
                    }
                    Err(e) => {
                        warn!(
                            "{INNER_NAME}: dial {} failed on round {round} ({e}); re-scanning",
                            target.addr
                        );
                        tried.push(target.addr);
                        last_err = Some(e);
                    }
                }
            }
        }

        let Some((stream, rdi)) = connected else {
            return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("BLE connect failed")));
        };

        let OutboundPayload::Files(files) = &si.ob;
        let total_bytes: u64 = files
            .iter()
            .filter_map(|f| std::fs::metadata(f).ok().map(|m| m.len()))
            .sum();

        let report_id = si.id.clone();
        let is_rfcomm = matches!(stream, crate::hdl::MigratableStream::Rfcomm(_));
        let mut or = OutboundRequest::new_with_receiver(
            endpoint_id,
            stream,
            si.id,
            sender.clone(),
            transfer_rx,
            si.ob,
            rdi,
        );
        cancel_watcher.abort();
        if connect_ctk.is_cancelled() {
            or.abort_transport();
            return Err(anyhow::anyhow!("transfer cancelled before handshake"));
        }

        if total_bytes <= SMALL_SEND_BYTES {
            info!("{INNER_NAME}: {total_bytes}-byte payload; staying on Bluetooth");
            or.set_mediums(if is_rfcomm { vec![2] } else { vec![10] });
        } else if is_rfcomm {
            or.set_mediums(vec![5, 8, 3, 2]);
        } else {
            or.set_mediums(vec![5, 8, 3, 10]);
        }

        or.send_connection_request().await?;
        or.send_ukey2_client_init().await?;

        Self::drive_outbound(sender, ctk, or, report_id).await;
        Ok(())
    }

    async fn drive_outbound<S>(
        sender: Sender<ChannelMessage>,
        ctk: CancellationToken,
        mut or: OutboundRequest<S>,
        report_id: String,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + crate::hdl::WifiUpgradable,
    {
        loop {
            if matches!(
                or.state.state,
                State::Finished | State::Cancelled | State::Rejected | State::Disconnected
            ) {
                break;
            }
            tokio::select! {
                _ = ctk.cancelled() => {
                    info!("{INNER_NAME}: tracker cancelled, breaking");
                    if !matches!(
                        or.state.state,
                        State::Finished | State::Cancelled | State::Rejected | State::Disconnected
                    ) {
                        or.abort_transport();
                        let _ = sender.send(ChannelMessage {
                            id: report_id.clone(),
                            direction: ChannelDirection::LibToFront,
                            rtype: Some(TransferType::Outbound),
                            state: Some(State::Cancelled),
                            ..Default::default()
                        });
                    }
                    break;
                }
                r = or.handle() => {
                    match r {
                        Ok(()) => {
                            if matches!(
                                or.state.state,
                                State::Finished
                                    | State::Cancelled
                                    | State::Rejected
                                    | State::Disconnected
                            ) {
                                break;
                            }
                        }
                        Err(e) => match e.downcast_ref() {
                            Some(AppError::NotAnError) => break,
                            None => {
                                if or.state.state == State::Initial {
                                    break;
                                }
                                if !matches!(
                                    or.state.state,
                                    State::Finished
                                        | State::Cancelled
                                        | State::Rejected
                                        | State::Disconnected
                                ) {
                                    or.abort_transport();
                                    let _ = sender.send(ChannelMessage {
                                        id: report_id.clone(),
                                        direction: ChannelDirection::LibToFront,
                                        rtype: Some(TransferType::Outbound),
                                        state: Some(State::Disconnected),
                                        ..Default::default()
                                    });
                                }
                                if or.state.state == State::Finished {
                                    debug!("{INNER_NAME}: connection closed after transfer: {e}");
                                } else {
                                    error!("{INNER_NAME}: error while handling outbound: {e} ({:?})", or.state.state);
                                }
                                break;
                            }
                        },
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_key_merges_ble_and_wifi_for_same_device_name() {
        let ble = SendInfo {
            id: "ble://S23 di Arjel".into(),
            name: "S23 di Arjel".into(),
            addr: "DC:C4:9C:52:02:EE".into(),
            ob: OutboundPayload::Files(vec!["/tmp/a.bin".into()]),
            ble: true,
        };
        let wifi = SendInfo {
            id: "10.89.56.33:53601".into(),
            name: "s23 di arjel".into(),
            addr: "10.89.56.33:53601".into(),
            ob: OutboundPayload::Files(vec!["/tmp/a.bin".into()]),
            ble: false,
        };
        assert_eq!(outbound_dedup_key(&ble), outbound_dedup_key(&wifi));

        let active = Arc::new(Mutex::new(HashSet::new()));
        let g1 = ActiveOutboundGuard::try_acquire(&active, outbound_dedup_key(&ble));
        assert!(g1.is_some());
        // Duplicate send while first is active must be rejected.
        let g2 = ActiveOutboundGuard::try_acquire(&active, outbound_dedup_key(&wifi));
        assert!(g2.is_none());
        // Dropping first guard releases the slot for the next legitimate send.
        drop(g1);
        let g3 = ActiveOutboundGuard::try_acquire(&active, outbound_dedup_key(&ble));
        assert!(g3.is_some());
    }

    #[tokio::test]
    async fn tcp_server_deduplicates_rapid_duplicate_send_requests() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::net::TcpListener;
        use tokio::sync::{broadcast, mpsc};

        // Mock receiver that holds the TCP socket open briefly and counts how many
        // times a sender connects to it.
        let mock_peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = mock_peer.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let connections_bg = connections.clone();
        let accept_task = tokio::spawn(async move {
            while let Ok((_sock, _)) = mock_peer.accept().await {
                connections_bg.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let _hold = _sock;
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                });
            }
        });

        let listeners = Listeners::bind(0).await.unwrap();
        let (msg_tx, _msg_rx) = broadcast::channel(32);
        let (send_tx, send_rx) = mpsc::channel(10);
        let mut srv = TcpServer::new(*b"DEDP", listeners, msg_tx, send_rx).unwrap();
        let ctk = CancellationToken::new();
        let srv_ctk = ctk.clone();
        let srv_task = tokio::spawn(async move { srv.run(srv_ctk).await });

        let si = SendInfo {
            id: peer_addr.to_string(),
            name: "S23 di Arjel".into(),
            addr: peer_addr.to_string(),
            ob: OutboundPayload::Files(vec![]),
            ble: false,
        };
        // Rapidly enqueue two identical SendInfo requests (simulating double-click).
        send_tx.send(si.clone()).await.unwrap();
        send_tx.send(si).await.unwrap();

        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(
            connections.load(Ordering::SeqCst),
            1,
            "duplicate SendInfo while transfer is active must NOT initiate a second connection"
        );

        ctk.cancel();
        let _ = srv_task.await;
        accept_task.abort();
    }

    #[tokio::test]
    async fn ui_cancel_during_connect_aborts_and_releases_dedup_slot() {
        use tokio::net::TcpListener;
        use tokio::sync::{broadcast, mpsc};

        // Peer accepts TCP socket and holds it silent (never finishes UKEY2),
        // while we cancel from the UI.
        let mock_peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = mock_peer.local_addr().unwrap();
        let accept_task = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((sock, _)) = mock_peer.accept().await {
                held.push(sock);
            }
        });

        let listeners = Listeners::bind(0).await.unwrap();
        let (msg_tx, mut msg_rx) = broadcast::channel(32);
        let (send_tx, send_rx) = mpsc::channel(10);
        let mut srv = TcpServer::new(*b"CNCL", listeners, msg_tx.clone(), send_rx).unwrap();
        let active_ref = srv.active_outbound.clone();
        let ctk = CancellationToken::new();
        let srv_ctk = ctk.clone();
        let srv_task = tokio::spawn(async move { srv.run(srv_ctk).await });

        let si = SendInfo {
            id: peer_addr.to_string(),
            name: "CancelTarget".into(),
            addr: peer_addr.to_string(),
            ob: OutboundPayload::Files(vec![]),
            ble: false,
        };
        send_tx.send(si).await.unwrap();

        // Wait for SentUkeyClientInit, then immediately send CancelTransfer from UI.
        let got_init = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while let Ok(cm) = msg_rx.recv().await {
                if cm.id == peer_addr.to_string() && cm.state == Some(State::SentUkeyClientInit) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(got_init);

        let _ = msg_tx.send(ChannelMessage {
            id: peer_addr.to_string(),
            direction: ChannelDirection::FrontToLib,
            action: Some(ChannelAction::CancelTransfer),
            ..Default::default()
        });

        let got_cancelled = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while let Ok(cm) = msg_rx.recv().await {
                if cm.id == peer_addr.to_string() && cm.state == Some(State::Cancelled) {
                    return true;
                }
            }
            false
        })
        .await
        .expect("CancelTransfer must transition outbound to Cancelled promptly");
        assert!(got_cancelled);

        // Give the spawned task a tick to drop ActiveOutboundGuard.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            active_ref.lock().unwrap().is_empty(),
            "ActiveOutboundGuard must be released after CancelTransfer"
        );

        ctk.cancel();
        let _ = srv_task.await;
        accept_task.abort();
    }

    #[tokio::test]
    async fn drive_outbound_exits_and_releases_guard_when_peer_holds_socket_open() {
        use prost::Message;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use tokio::sync::broadcast;

        use crate::hdl::info::InternalFileInfo;
        use crate::location_nearby_connections::payload_transfer_frame::{
            payload_header, PacketType, PayloadChunk, PayloadHeader,
        };
        use crate::location_nearby_connections::{
            offline_frame, v1_frame, OfflineFrame, PayloadTransferFrame, V1Frame,
        };
        use crate::sharing_nearby;

        let tmp_file = std::env::temp_dir().join(format!(
            "rqs_drive_outbound_hold_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::write(&tmp_file, b"payload-held-open-test").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = listener.local_addr().unwrap();

        // Peer accepts, reads the file chunks, and INTENTIONALLY holds the TCP
        // socket open (simulating a stalled Android peer or a Windows peer that
        // never sends EOF/Disconnection).
        let peer_task = tokio::spawn(async move {
            let (mut srv, _) = listener.accept().await.unwrap();

            let accept_inner = sharing_nearby::Frame {
                version: Some(sharing_nearby::frame::Version::V1.into()),
                v1: Some(sharing_nearby::V1Frame {
                    r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                    connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                        status: Some(
                            sharing_nearby::connection_response_frame::Status::Accept.into(),
                        ),
                    }),
                    ..Default::default()
                }),
            };
            let accept_bytes = accept_inner.encode_to_vec();
            let accept_offline = OfflineFrame {
                version: Some(offline_frame::Version::V1.into()),
                v1: Some(V1Frame {
                    r#type: Some(v1_frame::FrameType::PayloadTransfer.into()),
                    payload_transfer: Some(PayloadTransferFrame {
                        packet_type: Some(PacketType::Data.into()),
                        payload_header: Some(PayloadHeader {
                            id: Some(501),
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
            let wire = accept_offline.encode_to_vec();
            srv.write_all(&(wire.len() as u32).to_be_bytes())
                .await
                .unwrap();
            srv.write_all(&wire).await.unwrap();
            srv.flush().await.unwrap();

            // Drain until sender drops/resets the socket — NEVER close from peer side!
            let mut buf = [0u8; 4096];
            loop {
                match srv.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });

        let client_sock = TcpStream::connect(peer_addr).await.unwrap();
        let (tx, mut rx) = broadcast::channel(32);
        let active = Arc::new(Mutex::new(HashSet::new()));
        let guard = ActiveOutboundGuard::try_acquire(&active, "heldpeer".into()).unwrap();

        let mut or = OutboundRequest::new(
            *b"HOLD",
            client_sock,
            "held-peer-id".into(),
            tx.clone(),
            OutboundPayload::Files(vec![tmp_file.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "HeldPeer".into(),
                device_type: crate::DeviceType::Phone,
            },
        );
        or.set_plaintext_for_test(None);
        or.set_close_grace(std::time::Duration::from_millis(80));
        or.state.state = State::SentIntroduction;
        or.state.transferred_files.insert(
            701,
            InternalFileInfo {
                payload_id: 701,
                file_url: tmp_file.clone(),
                bytes_transferred: 0,
                total_size: 22,
                file: Some(std::fs::File::open(&tmp_file).unwrap()),
            },
        );

        let ctk = CancellationToken::new();
        let drive_task = tokio::spawn(async move {
            let _guard = guard;
            TcpServer::drive_outbound(tx, ctk, or, "held-peer-id".into()).await;
        });

        // Must exit promptly after close_grace expires (NOT hang forever on read_frame!)
        tokio::time::timeout(std::time::Duration::from_secs(2), drive_task)
            .await
            .expect("drive_outbound must exit promptly even when peer holds socket open")
            .unwrap();

        assert!(
            active.lock().unwrap().is_empty(),
            "ActiveOutboundGuard must be released when drive_outbound finishes"
        );

        // Peer must also observe connection close/reset because `or` was dropped.
        tokio::time::timeout(std::time::Duration::from_secs(2), peer_task)
            .await
            .expect("peer should observe socket close/RST once OutboundRequest is dropped")
            .unwrap();

        // Confirm State::Disconnected was reported (receiver never confirmed) and no extra duplicates.
        let mut states = Vec::new();
        while let Ok(cm) = rx.try_recv() {
            if cm.id == "held-peer-id" && cm.direction == ChannelDirection::LibToFront {
                if let Some(st) = cm.state {
                    states.push(st);
                }
            }
        }
        assert_eq!(
            states.last(),
            Some(&State::Disconnected),
            "expected final state Disconnected, got {states:?}"
        );
        assert_eq!(
            states.iter().filter(|s| **s == State::Disconnected).count(),
            1,
            "must emit State::Disconnected once, got {states:?}"
        );

        let _ = std::fs::remove_file(&tmp_file);
    }

    #[tokio::test]
    async fn drive_outbound_breaks_on_ok_if_state_is_already_terminal() {
        use tokio::net::TcpListener;
        use tokio::sync::broadcast;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = listener.local_addr().unwrap();
        let _peer = tokio::spawn(async move {
            let (_srv, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let client_sock = TcpStream::connect(peer_addr).await.unwrap();
        let (tx, _rx) = broadcast::channel(16);
        let active = Arc::new(Mutex::new(HashSet::new()));
        let guard = ActiveOutboundGuard::try_acquire(&active, "termpeer".into()).unwrap();

        let mut or = OutboundRequest::new(
            *b"TERM",
            client_sock,
            "term-peer-id".into(),
            tx.clone(),
            OutboundPayload::Files(vec![]),
            RemoteDeviceInfo {
                name: "TermPeer".into(),
                device_type: crate::DeviceType::Laptop,
            },
        );
        or.state.state = State::Finished;

        // Trigger a broadcast message for another id so `or.handle()` returns `Ok(())`.
        let tx_trigger = tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            let _ = tx_trigger.send(ChannelMessage {
                id: "other-id".into(),
                direction: ChannelDirection::LibToFront,
                ..Default::default()
            });
        });

        let ctk = CancellationToken::new();
        let drive_task = tokio::spawn(async move {
            let _guard = guard;
            TcpServer::drive_outbound(tx, ctk, or, "term-peer-id".into()).await;
        });

        tokio::time::timeout(std::time::Duration::from_secs(1), drive_task)
            .await
            .expect("drive_outbound must break on Ok(()) when state is terminal")
            .unwrap();

        assert!(active.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn drive_outbound_exits_finished_and_releases_guard_when_windows_peer_holds_socket_open() {
        use prost::Message;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use tokio::sync::broadcast;

        use crate::hdl::info::InternalFileInfo;
        use crate::location_nearby_connections::os_info::OsType;
        use crate::location_nearby_connections::payload_transfer_frame::{
            payload_header, PacketType, PayloadChunk, PayloadHeader,
        };
        use crate::location_nearby_connections::{
            offline_frame, v1_frame, OfflineFrame, PayloadTransferFrame, V1Frame,
        };
        use crate::sharing_nearby;

        let tmp_file = std::env::temp_dir().join(format!(
            "rqs_drive_outbound_win_hold_{}_{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::write(&tmp_file, b"windows-held-open-test").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = listener.local_addr().unwrap();

        let peer_task = tokio::spawn(async move {
            let (mut srv, _) = listener.accept().await.unwrap();

            let accept_inner = sharing_nearby::Frame {
                version: Some(sharing_nearby::frame::Version::V1.into()),
                v1: Some(sharing_nearby::V1Frame {
                    r#type: Some(sharing_nearby::v1_frame::FrameType::Response.into()),
                    connection_response: Some(sharing_nearby::ConnectionResponseFrame {
                        status: Some(
                            sharing_nearby::connection_response_frame::Status::Accept.into(),
                        ),
                    }),
                    ..Default::default()
                }),
            };
            let accept_bytes = accept_inner.encode_to_vec();
            let accept_offline = OfflineFrame {
                version: Some(offline_frame::Version::V1.into()),
                v1: Some(V1Frame {
                    r#type: Some(v1_frame::FrameType::PayloadTransfer.into()),
                    payload_transfer: Some(PayloadTransferFrame {
                        packet_type: Some(PacketType::Data.into()),
                        payload_header: Some(PayloadHeader {
                            id: Some(502),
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
            let wire = accept_offline.encode_to_vec();
            srv.write_all(&(wire.len() as u32).to_be_bytes())
                .await
                .unwrap();
            srv.write_all(&wire).await.unwrap();
            srv.flush().await.unwrap();

            // Windows peer offers no upgrade (test uses short timeout/already on TCP via UpgradeFailure)
            let no_bwu = OfflineFrame {
                version: Some(offline_frame::Version::V1.into()),
                v1: Some(V1Frame {
                    r#type: Some(v1_frame::FrameType::BandwidthUpgradeNegotiation.into()),
                    bandwidth_upgrade_negotiation: Some(
                        crate::location_nearby_connections::BandwidthUpgradeNegotiationFrame {
                            event_type: Some(
                                crate::location_nearby_connections::bandwidth_upgrade_negotiation_frame::EventType::UpgradeFailure.into(),
                            ),
                            ..Default::default()
                        },
                    ),
                    ..Default::default()
                }),
            };
            let bwu_wire = no_bwu.encode_to_vec();
            srv.write_all(&(bwu_wire.len() as u32).to_be_bytes())
                .await
                .unwrap();
            srv.write_all(&bwu_wire).await.unwrap();
            srv.flush().await.unwrap();

            // Hold socket open until sender drops it after close_grace.
            let mut buf = [0u8; 4096];
            loop {
                match srv.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });

        let client_sock = TcpStream::connect(peer_addr).await.unwrap();
        let (tx, mut rx) = broadcast::channel(32);
        let active = Arc::new(Mutex::new(HashSet::new()));
        let guard = ActiveOutboundGuard::try_acquire(&active, "winpeer".into()).unwrap();

        let mut or = OutboundRequest::new(
            *b"WINH",
            client_sock,
            "win-held-id".into(),
            tx.clone(),
            OutboundPayload::Files(vec![tmp_file.to_string_lossy().into_owned()]),
            RemoteDeviceInfo {
                name: "WinPeer".into(),
                device_type: crate::DeviceType::Laptop,
            },
        );
        or.set_plaintext_for_test(Some(OsType::Windows as i32));
        or.set_close_grace(std::time::Duration::from_millis(80));
        or.state.state = State::SentIntroduction;
        or.state.transferred_files.insert(
            702,
            InternalFileInfo {
                payload_id: 702,
                file_url: tmp_file.clone(),
                bytes_transferred: 0,
                total_size: 22,
                file: Some(std::fs::File::open(&tmp_file).unwrap()),
            },
        );

        let ctk = CancellationToken::new();
        let drive_task = tokio::spawn(async move {
            let _guard = guard;
            TcpServer::drive_outbound(tx, ctk, or, "win-held-id".into()).await;
        });

        tokio::time::timeout(std::time::Duration::from_secs(2), drive_task)
            .await
            .expect("drive_outbound must exit promptly for Windows peer holding socket open")
            .unwrap();

        assert!(active.lock().unwrap().is_empty());

        tokio::time::timeout(std::time::Duration::from_secs(2), peer_task)
            .await
            .expect("Windows peer should observe socket close once OutboundRequest drops")
            .unwrap();

        let mut states = Vec::new();
        while let Ok(cm) = rx.try_recv() {
            if cm.id == "win-held-id" && cm.direction == ChannelDirection::LibToFront {
                if let Some(st) = cm.state {
                    states.push(st);
                }
            }
        }
        assert_eq!(
            states.last(),
            Some(&State::Finished),
            "Windows peer holding socket open must still finalize as Finished, got {states:?}"
        );
        let _ = std::fs::remove_file(&tmp_file);
    }
}
