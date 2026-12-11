use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::sync::broadcast::Sender;
use tokio::sync::mpsc::Receiver;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::channel::{ChannelDirection, ChannelMessage, TransferType};
use crate::errors::AppError;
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

pub struct TcpServer {
    endpoint_id: [u8; 4],
    listeners: Listeners,
    sender: Sender<ChannelMessage>,
    connect_receiver: Receiver<SendInfo>,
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
                    let report_id = i.id.clone();
                    if let Err(e) = self.connect(cctk, i).await {
                        error!("{INNER_NAME}: error sending: {e}");
                        let _ = self.sender.send(ChannelMessage {
                            id: report_id,
                            direction: ChannelDirection::LibToFront,
                            rtype: Some(TransferType::Outbound),
                            state: Some(State::Disconnected),
                            ..Default::default()
                        });
                    }
                }
                _ = refresh.tick() => self.listeners.refresh().await,
                (socket, remote_addr) = self.listeners.accept() => {
                    trace!("{INNER_NAME}: new client: {remote_addr}");
                    let esender = self.sender.clone();
                    let csender = self.sender.clone();

                    tokio::spawn(async move {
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
                                        if ir.state.state != State::Finished {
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

    pub async fn connect(&self, ctk: CancellationToken, si: SendInfo) -> Result<(), anyhow::Error> {
        #[cfg(all(feature = "experimental", target_os = "linux"))]
        if si.ble || si.id.starts_with("ble://") {
            return self.connect_ble(ctk, si).await;
        }

        #[cfg(all(feature = "experimental", target_os = "linux"))]
        let _disc_suppressor = crate::hdl::BleDiscoverySuppressor::new();
        #[cfg(feature = "experimental")]
        let _scan_suppressor = crate::hdl::BleScanSuppressor::new();

        debug!("{INNER_NAME}: Connecting over Wi-Fi LAN to: {}", si.addr);
        let socket = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            TcpStream::connect(si.addr.clone()),
        )
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "connect to {} timed out — device may have left the network",
                si.addr
            )
        })??;
        let _ = socket.set_nodelay(true);

        #[cfg(all(feature = "experimental", target_os = "linux"))]
        let socket = crate::hdl::MigratableStream::Tcp(socket);

        let mut or = OutboundRequest::new(
            self.endpoint_id,
            socket,
            si.id.clone(),
            self.sender.clone(),
            si.ob,
            RemoteDeviceInfo {
                device_type: crate::DeviceType::Unknown,
                name: si.name,
            },
        );

        or.send_connection_request().await?;
        or.send_ukey2_client_init().await?;

        self.drive_outbound(ctk, or, si.id).await;
        Ok(())
    }

    #[cfg(all(feature = "experimental", target_os = "linux"))]
    async fn connect_ble(&self, ctk: CancellationToken, si: SendInfo) -> Result<(), anyhow::Error> {
        use std::time::Duration;

        use crate::hdl::{dial, scan_once};

        debug!("{INNER_NAME}: BLE send to {:?}", si.name);
        let session = bluer::Session::new().await?;
        let adapter = session.default_adapter().await?;
        adapter.set_powered(true).await?;

        let _disc_suppressor = crate::hdl::BleDiscoverySuppressor::new();
        let _suppressor = crate::hdl::BleScanSuppressor::new();

        let mut tried: Vec<bluer::Address> = Vec::new();
        let mut connected = None;
        let mut last_err: Option<anyhow::Error> = None;

        for round in 1..=3u8 {
            if round > 1 {
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let targets = match scan_once(&adapter, Duration::from_secs(20), Some(&si.name)).await {
                Ok(t) => t,
                Err(e) => {
                    warn!("{INNER_NAME}: BLE scan round {round} failed ({e}); retrying");
                    last_err = Some(e);
                    continue;
                }
            };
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
            match dial(&adapter, &target).await {
                Ok(stream) => {
                    connected = Some((stream, target.rdi, target.resolved_cert));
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

        let Some((stream, rdi, resolved_cert)) = connected else {
            return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("BLE connect failed")));
        };

        let OutboundPayload::Files(files) = &si.ob;
        let total_bytes: u64 = files
            .iter()
            .filter_map(|f| std::fs::metadata(f).ok().map(|m| m.len()))
            .sum();

        let report_id = si.id.clone();
        let is_rfcomm = matches!(stream, crate::hdl::MigratableStream::Rfcomm(_));
        let mut or = OutboundRequest::new(
            self.endpoint_id,
            stream,
            si.id,
            self.sender.clone(),
            si.ob,
            rdi,
        );
        or.set_remote_cert(resolved_cert);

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

        self.drive_outbound(ctk, or, report_id).await;
        Ok(())
    }

    async fn drive_outbound<S>(
        &self,
        ctk: CancellationToken,
        mut or: OutboundRequest<S>,
        report_id: String,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + crate::hdl::WifiUpgradable,
    {
        loop {
            tokio::select! {
                _ = ctk.cancelled() => {
                    info!("{INNER_NAME}: tracker cancelled, breaking");
                    break;
                }
                r = or.handle() => {
                    if let Err(e) = r {
                        match e.downcast_ref() {
                            Some(AppError::NotAnError) => break,
                            None => {
                                if or.state.state == State::Initial {
                                    break;
                                }
                                if or.state.state != State::Finished && or.state.state != State::Cancelled {
                                    let _ = self.sender.send(ChannelMessage {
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
                        }
                    }
                }
            }
        }
    }
}
