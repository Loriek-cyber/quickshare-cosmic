#[macro_use]
extern crate log;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use anyhow::anyhow;
use channel::ChannelMessage;
#[cfg(all(feature = "experimental", target_os = "linux"))]
use hdl::BleAdvertiser;
use hdl::MDnsDiscovery;
use once_cell::sync::Lazy;
use rand::distr::Alphanumeric;
use rand::Rng;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

#[cfg(feature = "experimental")]
use crate::hdl::BleListener;
use crate::hdl::MDnsServer;
use crate::listen::Listeners;
use crate::manager::TcpServer;

pub mod channel;
mod errors;
mod hdl;
pub mod listen;
mod manager;
mod utils;

pub use hdl::info::TransferMetadata;
pub use hdl::{EndpointInfo, OutboundPayload, State, TextPayloadType, Visibility};
pub use manager::SendInfo;
pub use utils::{DeviceType, RemoteDeviceInfo};

pub mod sharing_nearby {
    include!(concat!(env!("OUT_DIR"), "/sharing.nearby.rs"));
}

pub mod securemessage {
    include!(concat!(env!("OUT_DIR"), "/securemessage.rs"));
}

pub mod securegcm {
    include!(concat!(env!("OUT_DIR"), "/securegcm.rs"));
}

pub mod location_nearby_connections {
    include!(concat!(env!("OUT_DIR"), "/location.nearby.connections.rs"));
}

static CUSTOM_DOWNLOAD: Lazy<RwLock<Option<PathBuf>>> = Lazy::new(|| RwLock::new(None));
pub(crate) static DEVICE_NAME: Lazy<RwLock<String>> = Lazy::new(|| {
    RwLock::new(sys_metrics::host::get_hostname().unwrap_or_else(|_| "RQuickShare".to_string()))
});

pub fn get_device_name() -> String {
    DEVICE_NAME.read().unwrap().clone()
}

#[derive(Debug)]
pub struct RQS {
    tracker: Option<TaskTracker>,
    ctoken: Option<CancellationToken>,
    discovery_ctk: Option<CancellationToken>,

    pub visibility_sender: Arc<Mutex<watch::Sender<Visibility>>>,
    visibility_receiver: watch::Receiver<Visibility>,
    device_name_sender: Arc<Mutex<watch::Sender<String>>>,
    device_name_receiver: watch::Receiver<String>,

    ble_sender: broadcast::Sender<()>,
    port_number: Option<u32>,
    pub message_sender: broadcast::Sender<ChannelMessage>,
}

impl Default for RQS {
    fn default() -> Self {
        Self::new(Visibility::Visible, None, None)
    }
}

impl RQS {
    pub fn new(
        visibility: Visibility,
        port_number: Option<u32>,
        download_path: Option<PathBuf>,
    ) -> Self {
        {
            let mut guard = CUSTOM_DOWNLOAD.write().unwrap();
            *guard = download_path;
        }

        let (message_sender, _) = broadcast::channel(50);
        let (ble_sender, _) = broadcast::channel(5);

        let (visibility_sender, visibility_receiver) = watch::channel(Visibility::Invisible);
        let _ = visibility_sender.send(visibility);
        let (device_name_sender, device_name_receiver) = watch::channel(get_device_name());

        Self {
            tracker: None,
            ctoken: None,
            discovery_ctk: None,
            visibility_sender: Arc::new(Mutex::new(visibility_sender)),
            visibility_receiver,
            device_name_sender: Arc::new(Mutex::new(device_name_sender)),
            device_name_receiver,
            ble_sender,
            port_number,
            message_sender,
        }
    }

    pub async fn run(
        &mut self,
    ) -> Result<(mpsc::Sender<SendInfo>, broadcast::Receiver<()>), anyhow::Error> {
        let tracker = TaskTracker::new();
        let ctoken = CancellationToken::new();
        self.tracker = Some(tracker.clone());
        self.ctoken = Some(ctoken.clone());

        let endpoint_id: Vec<u8> = rand::rng()
            .sample_iter(Alphanumeric)
            .take(4)
            .map(u8::from)
            .collect();
        let endpoint_id_arr: [u8; 4] = endpoint_id[..4].try_into()?;

        let listeners = Listeners::bind(self.port_number.unwrap_or(0) as u16).await?;
        let binded_port = listeners.port();
        self.port_number = Some(binded_port as u32);
        info!("TcpServer listening on port: {binded_port}");

        let send_channel = mpsc::channel(10);
        let mut server = TcpServer::new(
            endpoint_id_arr,
            listeners,
            self.message_sender.clone(),
            send_channel.1,
        )?;
        let ctk = ctoken.clone();
        tracker.spawn(async move { server.run(ctk).await });

        #[cfg(feature = "experimental")]
        {
            if let Ok(ble) = BleListener::new(self.ble_sender.clone()).await {
                let ctk = ctoken.clone();
                tracker.spawn(async move { ble.run(ctk).await });
            }
        }

        let mut mdns = MDnsServer::new(
            endpoint_id_arr,
            binded_port,
            self.ble_sender.subscribe(),
            self.visibility_sender.clone(),
            self.visibility_receiver.clone(),
            self.device_name_receiver.clone(),
        )?;
        let ctk = ctoken.clone();
        tracker.spawn(async move { mdns.run(ctk).await });

        // Full Quick Share BLE receiver stack (0xFEF3):
        // - L2CAP CoC server (dynamic PSM, fast connect)
        // - GATT Weave server (slot-0 advert + Weave TX/RX characteristics)
        // - Dual BLE Advertiser (extended + legacy 15/17B Bloom-filter header,
        //   dynamically adapting to Visible / Temporarily / SelfShare / Invisible)
        #[cfg(all(feature = "experimental", target_os = "linux"))]
        {
            let rx_device_name = get_device_name();
            let l2cap = if std::env::var("PACKET_BLE_L2CAP")
                .map(|v| v.eq_ignore_ascii_case("off"))
                .unwrap_or(false)
            {
                None
            } else {
                match crate::hdl::L2capServer::bind().await {
                    Ok((srv, psm)) => {
                        info!("L2capServer: listening on PSM {psm}");
                        Some((srv, psm))
                    }
                    Err(e) => {
                        warn!("Couldn't start L2capServer ({e}); falling back to GATT");
                        None
                    }
                }
            };
            let l2cap_psm = l2cap.as_ref().map(|(_, psm)| *psm);

            let initial_advert = crate::hdl::receiver_service_data(
                endpoint_id_arr,
                DeviceType::Laptop as u8,
                &rx_device_name,
                l2cap_psm,
                None,
            );
            let slot0_advert = Arc::new(RwLock::new(initial_advert));

            if let Some((srv, _)) = l2cap {
                let l2cap_advert = slot0_advert.clone();
                let l2cap_sender = self.message_sender.clone();
                let lctk = ctoken.clone();
                tracker.spawn(async move {
                    srv.run(l2cap_advert, l2cap_sender, binded_port, lctk).await;
                });
            }

            {
                let gatt_advert = slot0_advert.clone();
                let gatt_sender = self.message_sender.clone();
                let gctk = ctoken.clone();
                tracker.spawn(async move {
                    match crate::hdl::ReceiverGattServer::new(gatt_advert, gatt_sender, binded_port)
                        .await
                    {
                        Ok(srv) => {
                            if let Err(e) = srv.run(gctk).await {
                                error!("ReceiverGattServer: {e}");
                            }
                        }
                        Err(e) => warn!("Couldn't init ReceiverGattServer: {e}"),
                    }
                });
            }

            {
                let adv_slot0 = slot0_advert.clone();
                let adv_vis = self.visibility_receiver.clone();
                let adv_name = self.device_name_receiver.clone();
                let actk = ctoken.clone();
                tracker.spawn(async move {
                    match crate::hdl::ReceiverAdvertiser::new(
                        endpoint_id_arr,
                        DeviceType::Laptop as u8,
                        l2cap_psm,
                        adv_slot0,
                    )
                    .await
                    {
                        Ok(adv) => {
                            if let Err(e) = adv.run(adv_vis, adv_name, actk).await {
                                error!("ReceiverAdvertiser: {e}");
                            }
                        }
                        Err(e) => warn!("Couldn't init ReceiverAdvertiser: {e}"),
                    }
                });
            }
        }

        tracker.close();
        Ok((send_channel.0, self.ble_sender.subscribe()))
    }

    pub fn discovery(
        &mut self,
        sender: broadcast::Sender<EndpointInfo>,
    ) -> Result<(), anyhow::Error> {
        // Cancel any previous discovery tasks before starting new ones so
        // mDNS daemons and BLE advertisers/scanners are never orphaned.
        self.stop_discovery();

        let tracker = self
            .tracker
            .as_ref()
            .ok_or_else(|| anyhow!("The service wasn't first started"))?;

        let ctk = CancellationToken::new();
        self.discovery_ctk = Some(ctk.clone());

        #[cfg(all(feature = "experimental", target_os = "linux"))]
        {
            let ctk_blea = ctk.clone();
            tracker.spawn(async move {
                let blea = match BleAdvertiser::new().await {
                    Ok(b) => b,
                    Err(e) => {
                        error!("Couldn't init BleAdvertiser: {e}");
                        return;
                    }
                };
                if let Err(e) = blea.run(ctk_blea).await {
                    error!("Couldn't start BleAdvertiser: {e}");
                }
            });

            if !std::env::var("PACKET_BLE_SEND")
                .map(|v| v.eq_ignore_ascii_case("off"))
                .unwrap_or(false)
            {
                let ble_sender = sender.clone();
                let ctk_bled = ctk.clone();
                tracker.spawn(async move {
                    crate::hdl::ble_discovery(ble_sender, ctk_bled).await;
                });
            }
        }

        if !std::env::var("PACKET_PREFER_BLE")
            .map(|v| v.eq_ignore_ascii_case("on") || v == "1")
            .unwrap_or(false)
        {
            let discovery = MDnsDiscovery::new(sender)?;
            tracker.spawn(async move { discovery.run(ctk.clone()).await });
        }

        Ok(())
    }

    pub fn stop_discovery(&mut self) {
        if let Some(discovery_ctk) = &self.discovery_ctk {
            discovery_ctk.cancel();
            self.discovery_ctk = None;
        }
    }

    pub fn change_visibility(&mut self, nv: Visibility) {
        self.visibility_sender
            .lock()
            .unwrap()
            .send_modify(|state| *state = nv);
    }

    pub async fn stop(&mut self) {
        self.stop_discovery();

        if let Some(ctoken) = &self.ctoken {
            ctoken.cancel();
        }

        if let Some(tracker) = &self.tracker {
            tracker.close();
            tracker.wait().await;
        }

        self.ctoken = None;
        self.tracker = None;
    }

    pub fn set_download_path(&self, p: Option<PathBuf>) {
        debug!("Setting the download path to {:?}", p);
        let mut guard = CUSTOM_DOWNLOAD.write().unwrap();
        *guard = p;
    }

    pub fn set_device_name(&self, name: String) {
        let trimmed = name.trim();
        let resolved = if trimmed.is_empty() {
            sys_metrics::host::get_hostname().unwrap_or_else(|_| "RQuickShare".to_string())
        } else {
            trimmed.to_string()
        };
        info!("Setting device name to '{resolved}'");
        {
            let mut guard = DEVICE_NAME.write().unwrap();
            *guard = resolved.clone();
        }
        let _ = self.device_name_sender.lock().unwrap().send(resolved);
    }
}
