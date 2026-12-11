use std::collections::HashMap;

use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::google::certs::GLOBAL_CERT_MANAGER;
use crate::utils::{is_not_self_ip, parse_mdns_endpoint_info_full};
use crate::DeviceType;

#[derive(Debug, Clone, Default, Deserialize, Serialize, TS)]
#[ts(export)]
pub struct EndpointInfo {
    pub fullname: String,
    pub id: String,
    pub name: Option<String>,
    pub ip: Option<String>,
    pub port: Option<String>,
    pub rtype: Option<DeviceType>,
    pub present: Option<bool>,
    /// Present for endpoints discovered over Bluetooth (BLE L2CAP / Classic RFCOMM).
    #[serde(default)]
    pub ble_addr: Option<String>,
    #[serde(default)]
    pub ble_psm: Option<u16>,
    /// True if resolved via a Google / personal-device certificate.
    #[serde(default)]
    pub is_personal: Option<bool>,
    #[serde(default)]
    pub account_name: Option<String>,
}

pub struct MDnsDiscovery {
    daemon: ServiceDaemon,
    sender: broadcast::Sender<EndpointInfo>,
}

impl MDnsDiscovery {
    pub fn new(sender: broadcast::Sender<EndpointInfo>) -> Result<Self, anyhow::Error> {
        let daemon = ServiceDaemon::new()?;
        Ok(Self { daemon, sender })
    }

    pub async fn run(self, ctk: CancellationToken) -> Result<(), anyhow::Error> {
        info!("MDnsDiscovery: service starting");

        let service_type = "_FC9F5ED42C8A._tcp.local.";
        let receiver = self.daemon.browse(service_type)?;
        let mut cache: HashMap<String, EndpointInfo> = HashMap::new();

        loop {
            tokio::select! {
                _ = ctk.cancelled() => {
                    info!("MDnsDiscovery: tracker cancelled, breaking");
                    break;
                }
                r = receiver.recv_async() => {
                    match r {
                        Ok(event) => {
                            match event {
                                ServiceEvent::ServiceResolved(info) => {
                                    let port = info.get_port();
                                    let ip_hash = info.get_addresses_v4();
                                    let Some(ip) = ip_hash.iter().next() else {
                                        continue;
                                    };
                                    if !is_not_self_ip(ip) {
                                        continue;
                                    }
                                    let Some(n) = info.get_property("n") else {
                                        continue;
                                    };
                                    let Ok(parsed) = parse_mdns_endpoint_info_full(n.val_str()) else {
                                        continue;
                                    };

                                    let mut dn = parsed.name;
                                    let mut is_personal = false;
                                    let mut account_name = None;

                                    if let Some(resolved) = GLOBAL_CERT_MANAGER
                                        .resolve_encrypted_advertisement(
                                            &parsed.salt,
                                            &parsed.encrypted_metadata_key,
                                        )
                                    {
                                        info!(
                                            "MDnsDiscovery: resolved personal device {:?} via certificate",
                                            resolved.device_name
                                        );
                                        dn = Some(resolved.device_name);
                                        is_personal = true;
                                        account_name = resolved.account_name;
                                    }

                                    let Some(dn) = dn else {
                                        continue;
                                    };

                                    let ip_port = format!("{ip}:{port}");
                                    let fullname = info.get_fullname().to_string();
                                    if !ctk.is_cancelled()
                                        && tokio::time::timeout(
                                            std::time::Duration::from_secs(3),
                                            TcpStream::connect(&ip_port),
                                        )
                                        .await
                                        .is_ok_and(|r| r.is_ok())
                                        && !ctk.is_cancelled()
                                    {
                                        let ei = EndpointInfo {
                                            fullname: fullname.clone(),
                                            id: ip_port,
                                            name: Some(dn),
                                            ip: Some(ip.to_string()),
                                            port: Some(port.to_string()),
                                            rtype: Some(parsed.device_type),
                                            present: Some(true),
                                            ble_addr: None,
                                            ble_psm: None,
                                            is_personal: Some(is_personal),
                                            account_name,
                                        };
                                        info!("ServiceResolved: Resolved a new service: {:?}", ei);
                                        cache.insert(fullname.clone(), ei.clone());
                                        let _ = self.sender.send(ei);
                                    }
                                }
                                ServiceEvent::ServiceRemoved(_, fullname) => {
                                    let should_remove = cache.get(&fullname).map(|ei| ei.id.clone());
                                    if let Some(id) = should_remove {
                                        info!("ServiceRemoved: Remove a previous service: {}", fullname);
                                        cache.remove(&fullname);
                                        let _ = self.sender.send(EndpointInfo {
                                            id,
                                            ..Default::default()
                                        });
                                    }
                                }
                                _ => {}
                            }
                        }
                        Err(err) => {
                            error!("MDnsDiscovery: receiver closed/error: {}", err);
                            break;
                        }
                    }
                }
            }
        }

        let _ = self.daemon.stop_browse(service_type);
        if let Ok(shutdown_rx) = self.daemon.shutdown() {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                shutdown_rx.recv_async(),
            )
            .await;
        }
        info!("MDnsDiscovery: service daemon shut down");

        Ok(())
    }
}
