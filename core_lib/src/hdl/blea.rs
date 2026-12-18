use std::sync::Arc;
use std::time::Duration;

use bluer::adv::Advertisement;
use bluer::UuidExt;
use bytes::Bytes;
use once_cell::sync::Lazy;
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::sync::{watch, Notify};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::hdl::{scanning_suppressed, BleScanSuppressor, Visibility};

static ADV_CYCLE: Lazy<Notify> = Lazy::new(Notify::new);

pub(crate) fn request_advert_cycle() {
    ADV_CYCLE.notify_one();
}

const SERVICE_DATA: Bytes = Bytes::from_static(&[
    252, 18, 142, 1, 66, 0, 0, 0, 0, 0, 0, 0, 0, 0, 191, 45, 91, 160, 225, 216, 117, 36, 202, 0,
]);

const INNER_NAME: &str = "BleAdvertiser";

#[derive(Debug, Clone)]
pub struct BleAdvertiser {
    adapter: Arc<bluer::Adapter>,
}

impl BleAdvertiser {
    pub async fn new() -> Result<Self, anyhow::Error> {
        let session = bluer::Session::new().await?;
        let adapter = session.default_adapter().await?;
        adapter.set_powered(true).await?;

        Ok(Self {
            adapter: Arc::new(adapter),
        })
    }

    pub async fn run(&self, ctk: CancellationToken) -> Result<(), anyhow::Error> {
        info!(
            "{INNER_NAME}: advertising FastInit (0xFE2C) on {} ({})",
            self.adapter.name(),
            self.adapter.address().await?
        );

        let _suppressor = BleScanSuppressor::new();
        let service_uuid = Uuid::from_u16(0xFE2C);
        let handle = self
            .adapter
            .advertise(Advertisement {
                advertisement_type: bluer::adv::Type::Broadcast,
                service_data: [(service_uuid, SERVICE_DATA.into())].into(),
                ..Default::default()
            })
            .await?;
        ctk.cancelled().await;
        info!("{INNER_NAME}: tracker cancelled, returning");
        drop(handle);

        Ok(())
    }
}

// ----------------------------------------------------------------------------
// Quick Share receiver BLE advertisement (0xFEF3) — dual extended + legacy header.
// Supports both Everyone mode (plaintext name) and SelfShare / Personal Devices
// mode (encrypted salt + metadata_encryption_key, no plaintext name).
const RX_INNER_NAME: &str = "ReceiverAdvertiser";
const QS_SERVICE_UUID: u16 = 0xFEF3;
const QS_SVC_HASH: [u8; 3] = [0xfc, 0x9f, 0x5e];
const QS_CONN_MAC_EXTRA: [u8; 8] = [0x00; 8];
const NEARBY_SERVICE_ID: &[u8] = b"NearbySharing";
const HEADER_VERSION_BYTE: u8 = (2 << 5) | (1 & 0x0f);
const HEADER_EXTENDED_BIT: u8 = 0x10;
const BLOOM_FILTER_BYTES: usize = 10;
const ADVERTISEMENT_HASH_BYTES: usize = 4;
const DUMMY_SERVICE_ID_LEN: usize = 128;

static DEVICE_TOKEN: Lazy<[u8; 2]> = Lazy::new(|| {
    let mut token = [0u8; 2];
    rand::rng().fill_bytes(&mut token);
    token
});

/// Builds the 0xFEF3 service data advertising this device as a Quick Share
/// receiver endpoint. When `self_share_identity` is `Some`, emits a hidden
/// personal-device ("Your Devices") advertisement with visibility bit = 1 and
/// encrypted `(salt || metadata_encryption_key)`.
pub fn receiver_service_data(
    endpoint_id: [u8; 4],
    device_type: u8,
    device_name: &str,
    l2cap_psm: Option<u16>,
    self_share_identity: Option<[u8; 16]>,
) -> Vec<u8> {
    let mut einfo: Vec<u8> = Vec::new();
    if let Some(enc_id) = self_share_identity {
        // Visibility bit = 1 (hidden from Everyone, resolvable by Personal Devices)
        einfo.push(0x10 | ((device_type & 0x7) << 1));
        einfo.extend_from_slice(&enc_id);
    } else {
        einfo.push((device_type & 0x7) << 1);
        einfo.extend_from_slice(crate::utils::ENDPOINT_IDENTITY.as_slice());
        let mut name = device_name.as_bytes().to_vec();
        name.truncate(255);
        einfo.push(name.len() as u8);
        einfo.extend_from_slice(&name);
    }

    let mut data: Vec<u8> = Vec::new();
    data.push(0x23);
    data.extend_from_slice(&QS_SVC_HASH);
    data.extend_from_slice(&endpoint_id);
    data.push(einfo.len() as u8);
    data.extend_from_slice(&einfo);
    data.extend_from_slice(&QS_CONN_MAC_EXTRA);

    let mut sd: Vec<u8> = Vec::new();
    sd.push(0x48);
    sd.extend_from_slice(&QS_SVC_HASH);
    sd.extend_from_slice(&(data.len() as u32).to_be_bytes());
    sd.extend_from_slice(&data);
    sd.extend_from_slice(DEVICE_TOKEN.as_slice());
    match l2cap_psm {
        Some(psm) => {
            sd.push(0x01);
            sd.extend_from_slice(&psm.to_be_bytes());
        }
        None => sd.push(0x00),
    }
    sd
}

pub(crate) fn endpoint_id_from_service_data(sd: &[u8]) -> Option<[u8; 4]> {
    if sd.len() >= 16 && sd[0] == 0x48 && sd[8] == 0x23 {
        sd[12..16].try_into().ok()
    } else {
        None
    }
}

fn murmur3_x64_128_low(data: &[u8]) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    let mut h1: u64 = 0;
    let mut h2: u64 = 0;

    let nblocks = data.len() / 16;
    for i in 0..nblocks {
        let b = i * 16;
        let mut k1 = u64::from_le_bytes(data[b..b + 8].try_into().unwrap());
        let mut k2 = u64::from_le_bytes(data[b + 8..b + 16].try_into().unwrap());

        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
        h1 = h1
            .rotate_left(27)
            .wrapping_add(h2)
            .wrapping_mul(5)
            .wrapping_add(0x52dce729);

        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
        h2 = h2
            .rotate_left(31)
            .wrapping_add(h1)
            .wrapping_mul(5)
            .wrapping_add(0x38495ab5);
    }

    let t = &data[nblocks * 16..];
    let n = t.len();
    let mut k1: u64 = 0;
    let mut k2: u64 = 0;
    if n >= 15 { k2 ^= (t[14] as u64) << 48; }
    if n >= 14 { k2 ^= (t[13] as u64) << 40; }
    if n >= 13 { k2 ^= (t[12] as u64) << 32; }
    if n >= 12 { k2 ^= (t[11] as u64) << 24; }
    if n >= 11 { k2 ^= (t[10] as u64) << 16; }
    if n >= 10 { k2 ^= (t[9] as u64) << 8; }
    if n >= 9 {
        k2 ^= t[8] as u64;
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
    }
    if n >= 8 { k1 ^= (t[7] as u64) << 56; }
    if n >= 7 { k1 ^= (t[6] as u64) << 48; }
    if n >= 6 { k1 ^= (t[5] as u64) << 40; }
    if n >= 5 { k1 ^= (t[4] as u64) << 32; }
    if n >= 4 { k1 ^= (t[3] as u64) << 24; }
    if n >= 3 { k1 ^= (t[2] as u64) << 16; }
    if n >= 2 { k1 ^= (t[1] as u64) << 8; }
    if n >= 1 {
        k1 ^= t[0] as u64;
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
    }

    let len = data.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix64(h1);
    h2 = fmix64(h2);
    h1.wrapping_add(h2)
}

fn fmix64(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
    k ^= k >> 33;
    k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    k ^= k >> 33;
    k
}

fn bloom_positions(element: &[u8], nbits: usize) -> [usize; 5] {
    let low = murmur3_x64_128_low(element);
    let hash1 = (low & 0xffff_ffff) as u32 as i32;
    let hash2 = ((low >> 32) & 0xffff_ffff) as u32 as i32;
    let mut out = [0usize; 5];
    for (idx, slot) in out.iter_mut().enumerate() {
        let i = (idx + 1) as i32;
        let mut combined = hash1.wrapping_add(i.wrapping_mul(hash2));
        if combined < 0 {
            combined = !combined;
        }
        *slot = (combined as usize) % nbits;
    }
    out
}

fn build_bloom_filter(elements: &[&[u8]]) -> [u8; BLOOM_FILTER_BYTES] {
    let nbits = BLOOM_FILTER_BYTES * 8;
    let mut bytes = [0u8; BLOOM_FILTER_BYTES];
    for element in elements {
        for pos in bloom_positions(element, nbits) {
            bytes[pos / 8] |= 1 << (pos % 8);
        }
    }
    bytes
}

fn sha256_prefix(data: &[u8], n: usize) -> Vec<u8> {
    Sha256::digest(data)[..n].to_vec()
}

fn advertisement_hash(dummy_service_id: &[u8], slots: &[&[u8]]) -> Vec<u8> {
    let mut hash = sha256_prefix(dummy_service_id, ADVERTISEMENT_HASH_BYTES);
    for slot in slots {
        let mut body = Vec::with_capacity(hash.len() + slot.len());
        body.extend_from_slice(&hash);
        body.extend_from_slice(slot);
        hash = sha256_prefix(&body, ADVERTISEMENT_HASH_BYTES);
    }
    hash
}

fn build_advertisement_header(
    full_advert: &[u8],
    extended_on_air: bool,
    l2cap_psm: Option<u16>,
) -> Vec<u8> {
    let mut dummy = [0u8; DUMMY_SERVICE_ID_LEN];
    rand::rng().fill_bytes(&mut dummy);

    let bloom = build_bloom_filter(&[&dummy, NEARBY_SERVICE_ID]);
    let hash = advertisement_hash(&dummy, &[full_advert]);

    let mut header = Vec::with_capacity(1 + BLOOM_FILTER_BYTES + ADVERTISEMENT_HASH_BYTES + 2);
    let mut version_byte = HEADER_VERSION_BYTE;
    if extended_on_air {
        version_byte |= HEADER_EXTENDED_BIT;
    }
    header.push(version_byte);
    header.extend_from_slice(&bloom);
    header.extend_from_slice(&hash);
    if let Some(psm) = l2cap_psm {
        header.extend_from_slice(&psm.to_be_bytes());
    }
    header
}

#[derive(Debug, Clone)]
pub struct ReceiverAdvertiser {
    adapter: Arc<bluer::Adapter>,
    endpoint_id: [u8; 4],
    device_type: u8,
    l2cap_psm: Option<u16>,
    /// Shared slot-0 advert buffer updated whenever visibility or device name changes.
    slot0_advert: Arc<std::sync::RwLock<Vec<u8>>>,
}

impl ReceiverAdvertiser {
    pub async fn new(
        endpoint_id: [u8; 4],
        device_type: u8,
        l2cap_psm: Option<u16>,
        slot0_advert: Arc<std::sync::RwLock<Vec<u8>>>,
    ) -> Result<Self, anyhow::Error> {
        let session = bluer::Session::new().await?;
        let adapter = session.default_adapter().await?;
        adapter.set_powered(true).await?;

        Ok(Self {
            adapter: Arc::new(adapter),
            endpoint_id,
            device_type,
            l2cap_psm,
            slot0_advert,
        })
    }

    const REFRESH: Duration = Duration::from_secs(180);
    const WATCH: Duration = Duration::from_secs(20);
    const REGISTER_TIMEOUT: Duration = Duration::from_secs(15);
    const RETRY: Duration = Duration::from_secs(3);
    const CYCLE_GRACE: Duration = Duration::from_millis(1500);

    fn build_payloads(&self, _vis: Visibility) -> Vec<(&'static str, Vec<u8>)> {
        let device_name = crate::get_device_name();
        let full_advert = receiver_service_data(
            self.endpoint_id,
            self.device_type,
            &device_name,
            self.l2cap_psm,
            None,
        );
        if let Ok(mut guard) = self.slot0_advert.write() {
            *guard = full_advert.clone();
        }
        let mode_var = std::env::var("PACKET_BLE_ADVERT").unwrap_or_default();
        if mode_var.eq_ignore_ascii_case("full") {
            vec![("full", full_advert)]
        } else if mode_var.eq_ignore_ascii_case("header") {
            vec![(
                "header",
                build_advertisement_header(&full_advert, false, self.l2cap_psm),
            )]
        } else {
            let hdr = build_advertisement_header(&full_advert, true, self.l2cap_psm);
            vec![("full", full_advert), ("header", hdr)]
        }
    }

    pub async fn run(
        &self,
        mut visibility: watch::Receiver<Visibility>,
        mut device_name_rx: watch::Receiver<String>,
        ctk: CancellationToken,
    ) -> Result<(), anyhow::Error> {
        info!(
            "{RX_INNER_NAME}: advertising QuickShare receiver (0x{QS_SERVICE_UUID:04X}) on {} ({})",
            self.adapter.name(),
            self.adapter.address().await?
        );

        loop {
            while *visibility.borrow_and_update() == Visibility::Invisible {
                info!("{RX_INNER_NAME}: visibility is Invisible; BLE advertisement off");
                tokio::select! {
                    _ = ctk.cancelled() => return Ok(()),
                    changed = visibility.changed() => {
                        if changed.is_err() {
                            return Ok(());
                        }
                    }
                    changed = device_name_rx.changed() => {
                        if changed.is_err() {
                            return Ok(());
                        }
                        let _ = device_name_rx.borrow_and_update();
                    }
                }
            }

            let cur_vis = *visibility.borrow();
            let _ = device_name_rx.borrow_and_update();
            let payloads = self.build_payloads(cur_vis);
            info!(
                "{RX_INNER_NAME}: registering BLE receiver advert for visibility={cur_vis:?}"
            );

            let handles = loop {
                match self.register_all(&payloads).await {
                    Ok(handles) => break handles,
                    Err(e) => {
                        warn!("{RX_INNER_NAME}: advertise failed ({e}); retrying");
                        tokio::select! {
                            _ = ctk.cancelled() => return Ok(()),
                            _ = tokio::time::sleep(Self::RETRY) => {}
                        }
                    }
                }
            };

            let held_since = tokio::time::Instant::now();
            let mut cycle_pending = false;
            loop {
                let watch_wait = if cycle_pending {
                    Duration::from_secs(3)
                } else {
                    Self::WATCH
                };
                tokio::select! {
                    _ = ctk.cancelled() => return Ok(()),
                    _ = ADV_CYCLE.notified() => {
                        if scanning_suppressed() {
                            debug!("{RX_INNER_NAME}: deferring advert cycle while transfer is active");
                            cycle_pending = true;
                        } else {
                            debug!("{RX_INNER_NAME}: advertisement consumed; cycling");
                            break;
                        }
                    }
                    changed = visibility.changed() => {
                        if changed.is_err() {
                            return Ok(());
                        }
                        let new_vis = *visibility.borrow();
                        if new_vis != cur_vis {
                            info!("{RX_INNER_NAME}: visibility changed {cur_vis:?} -> {new_vis:?}; re-registering");
                            break;
                        }
                    }
                    changed = device_name_rx.changed() => {
                        if changed.is_err() {
                            return Ok(());
                        }
                        let new_name = device_name_rx.borrow_and_update().clone();
                        info!("{RX_INNER_NAME}: device name changed to '{new_name}'; re-registering");
                        break;
                    }
                    _ = tokio::time::sleep(watch_wait) => {
                        if cycle_pending && !scanning_suppressed() {
                            debug!("{RX_INNER_NAME}: running deferred advert cycle");
                            break;
                        }
                        if scanning_suppressed() {
                            continue;
                        }
                        let live = self.adapter.active_advertising_instances().await.unwrap_or(0);
                        if (live as usize) < handles.len() {
                            warn!("{RX_INNER_NAME}: active instances ({live}) < expected ({}); re-registering", handles.len());
                            break;
                        }
                        if held_since.elapsed() >= Self::REFRESH {
                            debug!("{RX_INNER_NAME}: refreshing advertisement");
                            break;
                        }
                    }
                }
            }

            drop(handles);
            tokio::select! {
                _ = ctk.cancelled() => return Ok(()),
                _ = tokio::time::sleep(Self::CYCLE_GRACE) => {}
            }
        }
    }

    async fn register_all(
        &self,
        payloads: &[(&'static str, Vec<u8>)],
    ) -> Result<Vec<bluer::adv::AdvertisementHandle>, anyhow::Error> {
        let mut handles = Vec::with_capacity(payloads.len());
        for (name, data) in payloads {
            match self.register(data).await {
                Ok(handle) => handles.push(handle),
                Err(e) => warn!("{RX_INNER_NAME}: couldn't register {name} advertisement: {e}"),
            }
        }
        if handles.is_empty() {
            return Err(anyhow::anyhow!(
                "no advertising instance could be registered"
            ));
        }
        Ok(handles)
    }

    async fn register(
        &self,
        data: &[u8],
    ) -> Result<bluer::adv::AdvertisementHandle, anyhow::Error> {
        let uuid = Uuid::from_u16(QS_SERVICE_UUID);
        let build = |fast: bool| Advertisement {
            advertisement_type: bluer::adv::Type::Peripheral,
            service_data: [(uuid, data.to_vec())].into(),
            discoverable: Some(true),
            min_interval: fast.then(|| Duration::from_millis(100)),
            max_interval: fast.then(|| Duration::from_millis(150)),
            ..Default::default()
        };

        match self.advertise_bounded(build(true)).await {
            Ok(handle) => Ok(handle),
            Err(e) => {
                debug!("{RX_INNER_NAME}: fast interval rejected ({e}); falling back to defaults");
                self.advertise_bounded(build(false)).await
            }
        }
    }

    async fn advertise_bounded(
        &self,
        adv: Advertisement,
    ) -> Result<bluer::adv::AdvertisementHandle, anyhow::Error> {
        match tokio::time::timeout(Self::REGISTER_TIMEOUT, self.adapter.advertise(adv)).await {
            Ok(result) => Ok(result?),
            Err(_) => Err(anyhow::anyhow!(
                "RegisterAdvertisement timed out after {:?}",
                Self::REGISTER_TIMEOUT
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn murmur3_low64_matches_reference() {
        assert_eq!(murmur3_x64_128_low(b""), 0x0000_0000_0000_0000);
        assert_eq!(murmur3_x64_128_low(b"NearbySharing"), 0x7985_79c2_52d5_fe64);
    }

    #[test]
    fn bloom_filter_contains_nearby_sharing() {
        let full = receiver_service_data([1, 2, 3, 4], 3, "Linux PC", Some(128), None);
        let hdr = build_advertisement_header(&full, true, Some(128));
        assert_eq!(hdr.len(), 17);
        assert_eq!(hdr[0], 0x51);
        let bloom: [u8; BLOOM_FILTER_BYTES] = hdr[1..11].try_into().unwrap();
        let contained = bloom_positions(NEARBY_SERVICE_ID, BLOOM_FILTER_BYTES * 8)
            .iter()
            .all(|&p| bloom[p / 8] & (1 << (p % 8)) != 0);
        assert!(contained);
    }

    #[test]
    fn self_share_advert_has_visibility_bit_set() {
        let enc_id = [0x11u8; 16];
        let sd = receiver_service_data(*b"AB12", 3, "Linux PC", Some(130), Some(enc_id));
        assert_eq!(endpoint_id_from_service_data(&sd), Some(*b"AB12"));
        // einfo starts at byte 8 (0x23) + 1 + 3 (svc hash) + 4 (eid) + 1 (elen) = 17
        assert_eq!(sd[16], 17); // 1 header byte + 16 identity bytes, NO plaintext name
        assert_eq!(sd[17] & 0x10, 0x10); // visibility bit = 1
    }
}
