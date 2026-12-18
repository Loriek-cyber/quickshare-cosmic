use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdns_sd::{AddrType, ServiceDaemon, ServiceInfo};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::Receiver;
use tokio::sync::watch;
use tokio::time::{interval_at, Instant};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::utils::{gen_mdns_endpoint_info, gen_mdns_name, DeviceType};

const INNER_NAME: &str = "MDnsServer";
const TICK_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum Visibility {
    Visible = 0,
    Invisible = 1,
    Temporarily = 2,
}

#[allow(dead_code)]
impl Visibility {
    pub fn from_raw_value(value: u64) -> Self {
        match value {
            0 => Visibility::Visible,
            1 => Visibility::Invisible,
            2 => Visibility::Temporarily,
            _ => Visibility::Visible,
        }
    }
}

pub struct MDnsServer {
    daemon: ServiceDaemon,
    endpoint_id: [u8; 4],
    service_port: u16,
    service_info: ServiceInfo,
    ble_receiver: Receiver<()>,
    visibility_sender: Arc<Mutex<watch::Sender<Visibility>>>,
    visibility_receiver: watch::Receiver<Visibility>,
    device_name_receiver: watch::Receiver<String>,
}

impl MDnsServer {
    pub fn new(
        endpoint_id: [u8; 4],
        service_port: u16,
        ble_receiver: Receiver<()>,
        visibility_sender: Arc<Mutex<watch::Sender<Visibility>>>,
        visibility_receiver: watch::Receiver<Visibility>,
        device_name_receiver: watch::Receiver<String>,
    ) -> Result<Self, anyhow::Error> {
        let initial_vis = *visibility_receiver.borrow();
        let service_info =
            Self::build_service(endpoint_id, service_port, DeviceType::Laptop, initial_vis)?;

        Ok(Self {
            daemon: ServiceDaemon::new()?,
            endpoint_id,
            service_port,
            service_info,
            ble_receiver,
            visibility_sender,
            visibility_receiver,
            device_name_receiver,
        })
    }

    pub async fn run(&mut self, ctk: CancellationToken) -> Result<(), anyhow::Error> {
        info!("{INNER_NAME}: service starting");
        let monitor = self.daemon.monitor()?;
        let ble_receiver = &mut self.ble_receiver;
        let mut visibility = *self.visibility_receiver.borrow();
        let mut interval = interval_at(Instant::now() + TICK_INTERVAL, TICK_INTERVAL);

        let mut ble_closed = false;

        if visibility != Visibility::Invisible {
            self.daemon.register(self.service_info.clone())?;
        }

        loop {
            tokio::select! {
                _ = ctk.cancelled() => {
                    info!("{INNER_NAME}: tracker cancelled, breaking");
                    break;
                }
                r = monitor.recv_async() => {
                    match r {
                        Ok(_) => continue,
                        Err(err) => {
                            let _ = self.daemon.shutdown();
                            return Err(err.into());
                        }
                    }
                }
                res = self.visibility_receiver.changed() => {
                    if res.is_err() {
                        break;
                    }
                    visibility = *self.visibility_receiver.borrow_and_update();
                    debug!("{INNER_NAME}: visibility changed: {visibility:?}");

                    if visibility == Visibility::Invisible {
                        if let Ok(receiver) = self.daemon.unregister(self.service_info.get_fullname()) {
                            let _ = receiver.recv_timeout(Duration::from_secs(2));
                        }
                    } else {
                        // Unregister the previous record first (sends mDNS TTL=0 goodbye)
                        // so Android's NsdManager invalidates its cached TXT record and
                        // immediately re-discovers the updated Visible/SelfShare record
                        // over WIFI_LAN instead of falling back to BLE.
                        if let Ok(receiver) = self.daemon.unregister(self.service_info.get_fullname()) {
                            let _ = receiver.recv_timeout(Duration::from_millis(500));
                        }
                        if let Ok(new_si) = Self::build_service(
                            self.endpoint_id,
                            self.service_port,
                            DeviceType::Laptop,
                            visibility,
                        ) {
                            self.service_info = new_si;
                        }
                        self.daemon.register(self.service_info.clone())?;
                        let _ = self.daemon.register_resend(self.service_info.get_fullname());
                        if visibility == Visibility::Temporarily {
                            interval.reset();
                        }
                    }
                }
                res = self.device_name_receiver.changed() => {
                    if res.is_err() {
                        break;
                    }
                    let new_name = self.device_name_receiver.borrow_and_update().clone();
                    info!("{INNER_NAME}: device name changed to '{new_name}'");
                    if visibility != Visibility::Invisible {
                        if let Ok(receiver) = self.daemon.unregister(self.service_info.get_fullname()) {
                            let _ = receiver.recv_timeout(Duration::from_millis(500));
                        }
                        if let Ok(new_si) = Self::build_service(
                            self.endpoint_id,
                            self.service_port,
                            DeviceType::Laptop,
                            visibility,
                        ) {
                            self.service_info = new_si;
                        }
                        self.daemon.register(self.service_info.clone())?;
                        let _ = self.daemon.register_resend(self.service_info.get_fullname());
                    }
                }
                res = ble_receiver.recv(), if !ble_closed => {
                    match res {
                        Ok(()) => {
                            if visibility == Visibility::Invisible {
                                continue;
                            }
                            debug!("{INNER_NAME}: ble_receiver got event, resending mDNS announcement");
                            let _ = self.daemon.register_resend(self.service_info.get_fullname());
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            ble_closed = true;
                        }
                    }
                }
                _ = interval.tick() => {
                    if visibility != Visibility::Temporarily {
                        continue;
                    }
                    let receiver = self.daemon.unregister(self.service_info.get_fullname())?;
                    let _ = receiver.recv();
                    let _ = self.visibility_sender.lock().unwrap().send(Visibility::Invisible);
                }
            }
        }

        if let Ok(receiver) = self.daemon.unregister(self.service_info.get_fullname()) {
            if let Ok(event) = receiver.recv_timeout(Duration::from_secs(2)) {
                info!("MDnsServer: service unregistered: {:?}", &event);
            }
        }
        if let Ok(shutdown_rx) = self.daemon.shutdown() {
            let _ = tokio::time::timeout(Duration::from_secs(2), shutdown_rx.recv_async()).await;
        }

        Ok(())
    }

    fn build_service(
        endpoint_id: [u8; 4],
        service_port: u16,
        device_type: DeviceType,
        _visibility: Visibility,
    ) -> Result<ServiceInfo, anyhow::Error> {
        let name = gen_mdns_name(endpoint_id);
        let device_name = crate::get_device_name();
        let hostname = sys_metrics::host::get_hostname().unwrap_or_else(|_| device_name.clone());
        info!("MDnsServer: broadcasting visible record as {device_name}");
        let endpoint_info = gen_mdns_endpoint_info(device_type as u8, &device_name);

        let properties = [("n", endpoint_info)];
        let si = ServiceInfo::new(
            "_FC9F5ED42C8A._tcp.local.",
            &name,
            &hostname,
            "",
            service_port,
            &properties[..],
        )?
        .enable_addr_auto(AddrType::V4);

        Ok(si)
    }
}
