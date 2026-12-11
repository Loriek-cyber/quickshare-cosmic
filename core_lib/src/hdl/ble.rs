use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::anyhow;
use btleplug::api::{Central, CentralEvent, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::{Adapter, Manager};
use futures::stream::StreamExt;
use tokio::sync::broadcast::Sender;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::{uuid, Uuid};

const SERVICE_UUID_SHARING: Uuid = uuid!("0000fe2c-0000-1000-8000-00805f9b34fb");

const INNER_NAME: &str = "BleListener";

const SCAN_WINDOW: Duration = Duration::from_secs(3);
const SCAN_PAUSE: Duration = Duration::from_secs(7);
const SCAN_BUSY_BACKOFF: Duration = Duration::from_secs(30);
const DBUS_CALL_TIMEOUT: Duration = Duration::from_secs(5);
const ALERT_RATE_LIMIT: Duration = Duration::from_secs(10);

static SCAN_SUPPRESSORS: AtomicUsize = AtomicUsize::new(0);

/// Suppresses background BLE Fast-Initiation scanning while active advertising,
/// discovery, or BLE transfers need the radio.
#[derive(Debug)]
pub struct BleScanSuppressor(());

impl BleScanSuppressor {
    pub fn new() -> Self {
        SCAN_SUPPRESSORS.fetch_add(1, Ordering::SeqCst);
        Self(())
    }
}

impl Default for BleScanSuppressor {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BleScanSuppressor {
    fn drop(&mut self) {
        SCAN_SUPPRESSORS.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn scanning_suppressed() -> bool {
    SCAN_SUPPRESSORS.load(Ordering::SeqCst) > 0
}

pub struct BleListener {
    adapter: Adapter,
    sender: Sender<()>,
}

impl BleListener {
    pub async fn new(sender: Sender<()>) -> Result<Self, anyhow::Error> {
        let manager = Manager::new().await?;
        let adapters = manager.adapters().await?;
        if adapters.is_empty() {
            return Err(anyhow!("no bluetooth adapter"));
        }

        Ok(Self {
            adapter: adapters[0].clone(),
            sender,
        })
    }

    pub async fn run(self, ctk: CancellationToken) -> Result<(), anyhow::Error> {
        info!("{INNER_NAME}: service starting");

        let mut events = self.adapter.events().await?;
        let mut last_alert: SystemTime = SystemTime::UNIX_EPOCH;
        let mut scanning = false;
        let mut scan_dirty = false;
        // Let ReceiverAdvertiser & GATT register cleanly before starting the first BLE scan.
        let mut phase_deadline = Instant::now() + Duration::from_secs(2);

        loop {
            let wake = if scanning || scan_dirty {
                phase_deadline.min(Instant::now() + Duration::from_millis(500))
            } else {
                phase_deadline
            };

            tokio::select! {
                _ = ctk.cancelled() => {
                    info!("{INNER_NAME}: tracker cancelled, breaking");
                    break;
                }
                _ = tokio::time::sleep_until(wake) => {
                    if scanning && Instant::now() < phase_deadline && !scanning_suppressed() {
                        continue;
                    }
                    if scanning || (scan_dirty && (scanning_suppressed() || Instant::now() >= phase_deadline)) {
                        match tokio::time::timeout(DBUS_CALL_TIMEOUT, self.adapter.stop_scan()).await {
                            Ok(Ok(())) => {
                                scan_dirty = false;
                            }
                            Ok(Err(e)) => {
                                debug!("{INNER_NAME}: couldn't stop scan: {e}");
                                scan_dirty = false;
                            }
                            Err(_) => {
                                debug!("{INNER_NAME}: stop_scan timed out");
                            }
                        }
                        scanning = false;
                        phase_deadline = Instant::now() + SCAN_PAUSE;
                    } else if scanning_suppressed() {
                        phase_deadline = Instant::now() + SCAN_PAUSE;
                    } else {
                        match tokio::time::timeout(
                            DBUS_CALL_TIMEOUT,
                            self.adapter.start_scan(ScanFilter::default()),
                        ).await {
                            Ok(Ok(())) => {
                                scanning = true;
                                scan_dirty = false;
                                phase_deadline = Instant::now() + SCAN_WINDOW;
                            }
                            Ok(Err(e)) => {
                                let msg = e.to_string();
                                if msg.to_ascii_lowercase().contains("in progress") {
                                    // BlueZ already has a discovery session active (e.g. after a
                                    // prior start_scan timeout, or another D-Bus client); try
                                    // stopping our own stale session. If stop_scan fails, another
                                    // client owns the scan, so back off longer instead of hammering BlueZ.
                                    debug!("{INNER_NAME}: scan already in progress; stopping stale scan");
                                    match tokio::time::timeout(
                                        DBUS_CALL_TIMEOUT,
                                        self.adapter.stop_scan(),
                                    ).await {
                                        Ok(Ok(())) => {
                                            scan_dirty = false;
                                            phase_deadline = Instant::now() + SCAN_PAUSE;
                                        }
                                        _ => {
                                            scan_dirty = false;
                                            phase_deadline = Instant::now() + SCAN_BUSY_BACKOFF;
                                        }
                                    }
                                } else {
                                    warn!("{INNER_NAME}: couldn't start scan: {e}");
                                    phase_deadline = Instant::now() + SCAN_PAUSE;
                                }
                            }
                            Err(_) => {
                                warn!("{INNER_NAME}: start_scan timed out; stopping potentially active scan");
                                // BlueZ may have started discovery right after our D-Bus timeout;
                                // mark dirty and attempt stop_scan so the radio is released.
                                scan_dirty = true;
                                let _ = tokio::time::timeout(
                                    DBUS_CALL_TIMEOUT,
                                    self.adapter.stop_scan(),
                                ).await;
                                phase_deadline = Instant::now() + SCAN_PAUSE;
                            }
                        }
                    }
                }
                Some(e) = events.next() => {
                    match e {
                        CentralEvent::ServiceDataAdvertisement { id, service_data } => {
                            if let Some(sd) = service_data.get(&SERVICE_UUID_SHARING) {
                                if self.alert(&mut last_alert) {
                                    debug!("{INNER_NAME}: device ({id}) sharing nearby ({})", hex::encode(sd));
                                }
                            }
                        }
                        CentralEvent::DeviceDiscovered(id) => {
                            let Ok(peripheral) = self.adapter.peripheral(&id).await else { continue };
                            let Ok(Some(props)) = peripheral.properties().await else { continue };
                            if let Some(sd) = props.service_data.get(&SERVICE_UUID_SHARING) {
                                if self.alert(&mut last_alert) {
                                    debug!("{INNER_NAME}: device ({id}) sharing nearby ({})", hex::encode(sd));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if scanning || scan_dirty {
            let _ = tokio::time::timeout(DBUS_CALL_TIMEOUT, self.adapter.stop_scan()).await;
        }
        Ok(())
    }

    fn alert(&self, last_alert: &mut SystemTime) -> bool {
        let now = SystemTime::now();
        if matches!(now.duration_since(*last_alert), Ok(d) if d <= ALERT_RATE_LIMIT) {
            return false;
        }
        *last_alert = now;
        self.sender.send(()).is_ok()
    }
}
