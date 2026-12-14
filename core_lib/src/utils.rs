use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::anyhow;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use bytes::Bytes;
use get_if_addrs::{get_if_addrs, IfAddr};
use hkdf::Hkdf;
use num_bigint::{BigUint, ToBigInt};
use once_cell::sync::Lazy;
use p256::elliptic_curve::rand_core::OsRng;
use p256::{PublicKey, SecretKey};
use rand::{Rng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::io::AsyncReadExt;
use ts_rs::TS;

use crate::CUSTOM_DOWNLOAD;

#[derive(Debug, Clone, Deserialize, PartialEq, Serialize, TS)]
#[ts(export)]
#[allow(dead_code)]
pub enum DeviceType {
    Unknown = 0,
    Phone = 1,
    Tablet = 2,
    Laptop = 3,
}

#[allow(dead_code)]
impl DeviceType {
    pub fn from_raw_value(value: u8) -> Self {
        match value {
            0 => DeviceType::Unknown,
            1 => DeviceType::Phone,
            2 => DeviceType::Tablet,
            3 => DeviceType::Laptop,
            _ => DeviceType::Unknown,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, TS)]
#[ts(export)]
pub struct RemoteDeviceInfo {
    pub name: String,
    pub device_type: DeviceType,
}

impl RemoteDeviceInfo {
    pub fn serialize(&self) -> Vec<u8> {
        let mut endpoint_info: Vec<u8> = vec![((self.device_type.clone() as u8) << 1) & 0b1110];
        endpoint_info.extend_from_slice(ENDPOINT_IDENTITY.as_slice());

        let mut name_chars = self.name.as_bytes().to_vec();
        if name_chars.len() > 255 {
            name_chars.truncate(255);
        }
        endpoint_info.push(name_chars.len() as u8);
        endpoint_info.extend(name_chars);

        endpoint_info
    }

    pub fn serialize_with_identity(&self, identity: &[u8; 16], include_name: bool) -> Vec<u8> {
        let vis_bit: u8 = if include_name { 0 } else { 1 << 4 };
        let mut endpoint_info: Vec<u8> =
            vec![vis_bit | (((self.device_type.clone() as u8) & 0x7) << 1)];
        endpoint_info.extend_from_slice(identity);
        if include_name {
            let mut name_chars = self.name.as_bytes().to_vec();
            if name_chars.len() > 255 {
                name_chars.truncate(255);
            }
            endpoint_info.push(name_chars.len() as u8);
            endpoint_info.extend(name_chars);
        }
        endpoint_info
    }
}

/// Shared 16-byte identity (2B salt + 14B metadata key) so mDNS and BLE present
/// the exact same device identity and Android merges them into one tile.
pub static ENDPOINT_IDENTITY: Lazy<[u8; 16]> = Lazy::new(|| rand::rng().random());

#[derive(Debug, Clone)]
pub struct ParsedEndpointInfo {
    pub device_type: DeviceType,
    /// `true` = visible to Everyone (plaintext name present); `false` = Self-Share / Contacts (encrypted metadata key).
    pub visible: bool,
    pub salt: [u8; 2],
    pub encrypted_metadata_key: [u8; 14],
    pub name: Option<String>,
}

pub fn parse_endpoint_info_bytes(bytes: &[u8]) -> Result<ParsedEndpointInfo, anyhow::Error> {
    if bytes.len() < 17 {
        return Err(anyhow!("Endpoint info too short ({} bytes)", bytes.len()));
    }

    let first = bytes[0];
    let visible = (first & 0x10) == 0;
    let device_type = DeviceType::from_raw_value((first >> 1) & 0x7);
    let salt: [u8; 2] = bytes[1..3].try_into()?;
    let encrypted_metadata_key: [u8; 14] = bytes[3..17].try_into()?;

    let name = if visible && bytes.len() >= 18 {
        let name_len = bytes[17] as usize;
        if 18 + name_len <= bytes.len() {
            String::from_utf8(bytes[18..18 + name_len].to_vec()).ok()
        } else {
            None
        }
    } else {
        None
    };

    Ok(ParsedEndpointInfo {
        device_type,
        visible,
        salt,
        encrypted_metadata_key,
        name,
    })
}

pub fn gen_mdns_name(endpoint_id: [u8; 4]) -> String {
    let mut name_b = Vec::new();
    name_b.push(0x23);
    name_b.extend_from_slice(&endpoint_id);
    name_b.extend_from_slice(&[0xFC, 0x9F, 0x5E]);
    name_b.extend_from_slice(&[0x00, 0x00]);
    URL_SAFE_NO_PAD.encode(&name_b)
}

pub fn gen_mdns_endpoint_info(device_type: u8, device_name: &str) -> String {
    let mut record = Vec::new();
    record.push((device_type & 0x7) << 1);
    record.extend_from_slice(ENDPOINT_IDENTITY.as_slice());

    let device_name = device_name.as_bytes();
    let length = device_name.len().min(255) as u8;
    record.push(length);
    record.extend_from_slice(&device_name[..length as usize]);

    URL_SAFE_NO_PAD.encode(&record)
}

/// Builds an encrypted Self-Share ("Your Devices") mDNS endpoint_info record
/// (visibility bit = 1, no plaintext device name, carrying `salt || encrypted_metadata_key`).
pub fn gen_self_share_mdns_endpoint_info(device_type: u8, encrypted_identity: &[u8; 16]) -> String {
    let mut record = Vec::with_capacity(17);
    record.push(0x10 | ((device_type & 0x7) << 1));
    record.extend_from_slice(encrypted_identity);
    URL_SAFE_NO_PAD.encode(&record)
}

pub fn parse_mdns_endpoint_info_full(encoded_str: &str) -> Result<ParsedEndpointInfo, anyhow::Error> {
    let decoded_bytes = URL_SAFE_NO_PAD.decode(encoded_str)?;
    parse_endpoint_info_bytes(&decoded_bytes)
}

pub fn parse_mdns_endpoint_info(encoded_str: &str) -> Result<(DeviceType, String), anyhow::Error> {
    let parsed = parse_mdns_endpoint_info_full(encoded_str)?;
    let name = parsed
        .name
        .ok_or_else(|| anyhow!("No plaintext device name in endpoint info"))?;
    Ok((parsed.device_type, name))
}

pub async fn stream_read_exact<S: tokio::io::AsyncRead + Unpin>(
    socket: &mut S,
    buf: &mut [u8],
) -> Result<(), anyhow::Error> {
    match socket.read_exact(buf).await {
        Ok(_) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Read one `[u32 BE len][frame]` off `socket`, accumulating in `rx_buf`.
///
/// Cancel-safe: a partly received frame stays in `rx_buf`, so dropping this
/// future (a `select!` branch losing, a timeout firing) and calling it again
/// later resumes the same frame without losing bytes or corrupting framing.
pub async fn read_frame_resumable<S: tokio::io::AsyncRead + Unpin>(
    socket: &mut S,
    rx_buf: &mut Vec<u8>,
    max_frame_len: usize,
) -> Result<Vec<u8>, anyhow::Error> {
    loop {
        let have = rx_buf.len();
        let want = if have < 4 {
            4
        } else {
            let len = u32::from_be_bytes(rx_buf[..4].try_into()?) as usize;
            if len == 0 || len > max_frame_len {
                error!("Message length invalid: {len}");
                return Err(anyhow!("bad frame length {len}"));
            }
            if have == 4 + len {
                let mut frame = std::mem::take(rx_buf);
                frame.drain(..4);
                return Ok(frame);
            }
            if rx_buf.capacity() < 4 + len {
                rx_buf.reserve(4 + len - have);
            }
            4 + len
        };

        // Never read past the current frame: nothing of the next one may be
        // left behind in `rx_buf` when the socket is swapped.
        let n = (&mut *socket)
            .take((want - have) as u64)
            .read_buf(rx_buf)
            .await?;
        if n == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
    }
}

/// Cancel-safe, zero-allocation buffered frame reader for steady-state file
/// reception (when no socket swap/BWU is pending). Reads up to 512 KiB per
/// `read()` syscall to cut kernel transitions by ~8x compared to per-frame
/// 4-byte + payload reads.
#[derive(Debug)]
pub struct BufferedFrameReader {
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    /// Partial frame header (0..4 bytes) if a read was cancelled mid-header.
    hdr: [u8; 4],
    hdr_have: usize,
    /// Expected payload length once `hdr_have == 4`.
    expected_len: Option<usize>,
}

impl Default for BufferedFrameReader {
    fn default() -> Self {
        Self {
            buf: Vec::new(),
            pos: 0,
            end: 0,
            hdr: [0u8; 4],
            hdr_have: 0,
            expected_len: None,
        }
    }
}

impl BufferedFrameReader {
    const BUF_CAP: usize = 512 * 1024;

    /// Read one complete frame payload into `out` (reusing `out`'s capacity).
    /// Cancel-safe: if dropped mid-frame inside `tokio::select!`, calling again
    /// with the same `out` resumes cleanly without losing bytes.
    pub async fn read_frame_into<S: tokio::io::AsyncRead + Unpin>(
        &mut self,
        socket: &mut S,
        out: &mut Vec<u8>,
        max_frame_len: usize,
    ) -> Result<(), anyhow::Error> {
        if self.buf.is_empty() {
            self.buf.resize(Self::BUF_CAP, 0);
        }

        loop {
            if let Some(len) = self.expected_len {
                let need = len.saturating_sub(out.len());
                if need == 0 {
                    self.hdr_have = 0;
                    self.expected_len = None;
                    return Ok(());
                }
                let avail = self.end - self.pos;
                if avail > 0 {
                    let take = avail.min(need);
                    out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
                    self.pos += take;
                    if out.len() == len {
                        self.hdr_have = 0;
                        self.expected_len = None;
                        return Ok(());
                    }
                    continue;
                }
            } else {
                // Need 4-byte BE length header
                while self.hdr_have < 4 {
                    let avail = self.end - self.pos;
                    if avail == 0 {
                        break;
                    }
                    let take = avail.min(4 - self.hdr_have);
                    self.hdr[self.hdr_have..self.hdr_have + take]
                        .copy_from_slice(&self.buf[self.pos..self.pos + take]);
                    self.pos += take;
                    self.hdr_have += take;
                }
                if self.hdr_have == 4 {
                    let len = u32::from_be_bytes(self.hdr) as usize;
                    if len == 0 || len > max_frame_len {
                        error!("Message length invalid: {len}");
                        self.hdr_have = 0;
                        return Err(anyhow!("bad frame length {len}"));
                    }
                    out.clear();
                    if out.capacity() < len {
                        out.reserve(len);
                    }
                    self.expected_len = Some(len);
                    continue;
                }
            }

            // Refill stream buffer with a single large read syscall
            self.pos = 0;
            self.end = 0;
            let n = socket.read(&mut self.buf).await?;
            if n == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
            }
            self.end = n;
        }
    }
}

pub fn gen_ecdsa_keypair() -> (SecretKey, PublicKey) {
    let secret_key = SecretKey::random(&mut OsRng);
    let public_key = secret_key.public_key();
    (secret_key, public_key)
}

fn p256_coordinate(c: &[u8]) -> Result<[u8; 32], anyhow::Error> {
    let significant = match c.iter().position(|&b| b != 0) {
        Some(i) => &c[i..],
        None => &[][..],
    };
    if significant.len() > 32 {
        return Err(anyhow!("P-256 coordinate too long ({} bytes)", c.len()));
    }
    let mut out = [0u8; 32];
    out[32 - significant.len()..].copy_from_slice(significant);
    Ok(out)
}

pub fn p256_public_key(x: &[u8], y: &[u8]) -> Result<PublicKey, anyhow::Error> {
    let mut sec1 = Vec::with_capacity(65);
    sec1.push(0x04);
    sec1.extend_from_slice(&p256_coordinate(x)?);
    sec1.extend_from_slice(&p256_coordinate(y)?);
    PublicKey::from_sec1_bytes(&sec1)
        .map_err(|_| anyhow!("Peer sent an invalid P-256 public key"))
}

pub fn encode_point(unsigned: Bytes) -> Result<Vec<u8>, anyhow::Error> {
    let big_int = BigUint::from_bytes_be(&unsigned)
        .to_bigint()
        .ok_or_else(|| anyhow!("Failed to convert to bigint"))?;
    Ok(big_int.to_signed_bytes_be())
}

pub fn hkdf_extract_expand(
    salt: &[u8],
    input: &[u8],
    info: &[u8],
    output_len: usize,
) -> Result<Vec<u8>, anyhow::Error> {
    let hkdf = Hkdf::<Sha256>::new(Some(salt), input);
    let mut okm = vec![0u8; output_len];
    hkdf.expand(info, &mut okm)
        .map_err(|e| anyhow!("HKDF expand failed: {}", e))?;
    Ok(okm)
}

pub fn to_four_digit_string(bytes: &Vec<u8>) -> String {
    let k_hash_modulo = 9973;
    let k_hash_base_multiplier = 31;

    let mut hash = 0;
    let mut multiplier = 1;
    for &byte in bytes {
        let byte = byte as i8 as i32;
        hash = (hash + byte * multiplier) % k_hash_modulo;
        multiplier = (multiplier * k_hash_base_multiplier) % k_hash_modulo;
    }

    format!("{:04}", hash.abs())
}

pub fn gen_random(size: usize) -> Vec<u8> {
    let mut data = vec![0; size];
    rand::rng().fill_bytes(&mut data);
    data
}

pub fn get_download_dir() -> PathBuf {
    let cdown = CUSTOM_DOWNLOAD.read();
    if let Ok(mg) = cdown {
        if let Some(ref p) = *mg {
            return p.to_path_buf();
        }
    }

    if let Some(user_dirs) = directories::UserDirs::new() {
        if let Some(dd) = user_dirs.download_dir() {
            return dd.to_path_buf();
        }
        return user_dirs.home_dir().to_path_buf();
    }

    Path::new("/").to_path_buf()
}

pub fn local_ipv4() -> Option<[u8; 4]> {
    pick_ipv4(None)
}

pub fn listen_ipv4() -> Option<[u8; 4]> {
    pick_ipv4(crate::listen::listen_addrs().as_deref())
}

pub(crate) fn is_virtual_iface_name(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "docker", "br-", "veth", "virbr", "podman", "cni", "flannel", "kube", "lxc", "lxd",
        "incus", "tun", "tap", "wg", "tailscale", "zt", "vmnet", "vboxnet", "waydroid", "cali",
        "cilium", "p2p-", "lo",
    ];
    let lower = name.to_ascii_lowercase();
    PREFIXES.iter().any(|p| lower.starts_with(p))
}

fn is_iface_down(name: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(state) = std::fs::read_to_string(format!("/sys/class/net/{name}/operstate")) {
            let s = state.trim();
            return s.eq_ignore_ascii_case("down")
                || s.eq_ignore_ascii_case("dormant")
                || s.eq_ignore_ascii_case("notpresent")
                || s.eq_ignore_ascii_case("lowerlayerdown");
        }
    }
    let _ = name;
    false
}

fn is_preferred_lan_iface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("wl") || lower.starts_with("en") || lower.starts_with("eth")
}

fn pick_ipv4(scope: Option<&[Ipv4Addr]>) -> Option<[u8; 4]> {
    let addrs = get_if_addrs().ok()?;
    let mut preferred_private: Option<[u8; 4]> = None;
    let mut other_private: Option<[u8; 4]> = None;
    let mut fallback: Option<[u8; 4]> = None;
    for ia in addrs {
        if let std::net::IpAddr::V4(v4) = ia.ip() {
            if v4.is_loopback() || v4.is_link_local() {
                continue;
            }
            if scope.is_some_and(|s| !s.contains(&v4)) {
                continue;
            }
            // When not explicitly bound to a specific IP/iface, ignore container,
            // VPN, bridge, and administratively down interfaces (e.g. docker0).
            if scope.is_none() && (is_virtual_iface_name(&ia.name) || is_iface_down(&ia.name)) {
                continue;
            }
            if v4.is_private() {
                if is_preferred_lan_iface(&ia.name) {
                    preferred_private.get_or_insert(v4.octets());
                } else {
                    other_private.get_or_insert(v4.octets());
                }
            } else {
                fallback.get_or_insert(v4.octets());
            }
        }
    }
    preferred_private.or(other_private).or(fallback)
}

pub fn same_subnet(remote: [u8; 4]) -> bool {
    let Ok(addrs) = get_if_addrs() else {
        return false;
    };
    let scope = crate::listen::listen_addrs();
    let r = u32::from(Ipv4Addr::from(remote));
    for ia in addrs {
        if let IfAddr::V4(v4) = &ia.addr {
            if v4.ip.is_loopback() || v4.ip.is_link_local() {
                continue;
            }
            if scope.as_ref().is_some_and(|s| !s.contains(&v4.ip)) {
                continue;
            }
            if scope.is_none() && (is_virtual_iface_name(&ia.name) || is_iface_down(&ia.name)) {
                continue;
            }
            let ip = u32::from(v4.ip);
            let mask = u32::from(v4.netmask);
            if mask != 0 && (ip & mask) == (r & mask) {
                return true;
            }
        }
    }
    false
}

pub fn is_not_self_ip(ip_address: &Ipv4Addr) -> bool {
    if let Ok(if_addrs) = get_if_addrs() {
        for if_addr in if_addrs {
            if if_addr.ip() == *ip_address {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gen_and_parse_mdns_info() {
        let device_name = "a_device_name";
        let device_type = DeviceType::Laptop;
        let info = gen_mdns_endpoint_info(device_type.clone() as u8, device_name);
        let parse_info = parse_mdns_endpoint_info(&info).unwrap();
        assert_eq!(parse_info.1, device_name);
        assert_eq!(parse_info.0, device_type);
    }

    #[test]
    fn test_gen_and_parse_self_share_mdns_info() {
        let id = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let info = gen_self_share_mdns_endpoint_info(DeviceType::Laptop as u8, &id);
        let parsed = parse_mdns_endpoint_info_full(&info).unwrap();
        assert!(!parsed.visible);
        assert_eq!(parsed.device_type, DeviceType::Laptop);
        assert_eq!(parsed.salt, [1, 2]);
        assert_eq!(parsed.encrypted_metadata_key, id[2..]);
        assert!(parsed.name.is_none());
    }

    #[test]
    fn test_virtual_iface_filter() {
        assert!(is_virtual_iface_name("docker0"));
        assert!(is_virtual_iface_name("br-123456"));
        assert!(is_virtual_iface_name("veth0abc"));
        assert!(is_virtual_iface_name("virbr0"));
        assert!(is_virtual_iface_name("wg0"));
        assert!(is_virtual_iface_name("tailscale0"));
        assert!(!is_virtual_iface_name("wlp4s0"));
        assert!(!is_virtual_iface_name("wlan0"));
        assert!(!is_virtual_iface_name("enp3s0"));
        assert!(!is_virtual_iface_name("eth0"));
    }
}
