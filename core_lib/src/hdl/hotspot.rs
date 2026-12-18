//! Wi-Fi Direct / Hotspot hosting and joining via NetworkManager (`nmcli`) for
//! Quick Share bandwidth upgrades when no shared LAN is available.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use rand::Rng;
use tokio::process::Command;

const CON_NAME: &str = "rqs-qs-hotspot";
pub const HOTSPOT_TCP_PORT: u16 = 61812;

/// Prevents concurrent hotspot/join operations from tearing down each other's
/// Wi-Fi state (mirrors Nearby Connections' single-active-SoftAP guard).
static WIFI_SWITCH_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Hardware Wi-Fi band & usable channel capabilities probed from `iw list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiCapabilities {
    pub supports_5_ghz: bool,
    pub supports_6_ghz: bool,
    /// Non-disabled channel center frequencies in MHz usable in client (STA / WFD-GC) mode.
    pub sta_channels: Vec<i32>,
}

/// Parses `iw list` output to detect 5 GHz / 6 GHz (Wi-Fi 6E) support and
/// usable STA/client channel frequencies (excluding `(disabled)` channels).
pub(crate) fn parse_iw_list_capabilities(iw_out: &str) -> WifiCapabilities {
    let mut sta_channels = Vec::new();
    let mut supports_5_ghz = false;
    let mut supports_6_ghz = false;

    for line in iw_out.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('*') || !trimmed.contains("MHz") {
            continue;
        }
        if trimmed.to_ascii_lowercase().contains("(disabled)") {
            continue;
        }
        // Format: `* 5180.0 MHz [36] (22.0 dBm)` or `* 5180 MHz [36] ...`
        let after_star = trimmed.trim_start_matches('*').trim();
        let Some(mhz_str) = after_star.split_whitespace().next() else {
            continue;
        };
        let Ok(freq_f) = mhz_str.parse::<f32>() else {
            continue;
        };
        let freq = freq_f.round() as i32;
        if !(2400..=7200).contains(&freq) {
            continue;
        }
        if (5000..5925).contains(&freq) {
            supports_5_ghz = true;
        } else if freq >= 5925 {
            supports_6_ghz = true;
        }
        if !sta_channels.contains(&freq) {
            sta_channels.push(freq);
        }
    }

    WifiCapabilities {
        supports_5_ghz,
        supports_6_ghz,
        sta_channels,
    }
}

/// Cached local Wi-Fi capabilities (probed once from `iw list`).
pub fn wifi_capabilities() -> &'static WifiCapabilities {
    static CAPS: OnceLock<WifiCapabilities> = OnceLock::new();
    CAPS.get_or_init(|| {
        if let Ok(out) = std::process::Command::new("iw").arg("list").output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let parsed = parse_iw_list_capabilities(&text);
                if !parsed.sta_channels.is_empty() {
                    info!(
                        "Wi-Fi capabilities: 5GHz={} 6GHz(Wi-Fi 6E)={} ({} usable channels)",
                        parsed.supports_5_ghz,
                        parsed.supports_6_ghz,
                        parsed.sta_channels.len()
                    );
                    return parsed;
                }
            }
        }
        WifiCapabilities {
            supports_5_ghz: true,
            supports_6_ghz: false,
            sta_channels: Vec::new(),
        }
    })
}

/// Map a Wi-Fi channel center frequency (MHz) to NetworkManager's
/// `802-11-wireless.band` (`"bg"` or `"a"`) and channel number so `wpa_supplicant`
/// probes the exact target channel first instead of scanning all bands.
/// Returns `None` for 6 GHz (>= 5925 MHz, where NM's `band` enum has no 6 GHz value)
/// or unknown/zero frequencies.
pub(crate) fn frequency_to_nm_band_channel(frequency: i32) -> Option<(&'static str, u16)> {
    if frequency == 2484 {
        Some(("bg", 14))
    } else if (2412..=2472).contains(&frequency) && (frequency - 2407) % 5 == 0 {
        Some(("bg", ((frequency - 2407) / 5) as u16))
    } else if (5180..=5885).contains(&frequency) && (frequency - 5000) % 5 == 0 {
        Some(("a", ((frequency - 5000) / 5) as u16))
    } else {
        None
    }
}

/// Key-management preference order for joining a phone-hosted hotspot / Wi-Fi Direct group.
/// 6 GHz (Wi-Fi 6E, >= 5925 MHz) mandates WPA3-SAE (`sae`); 2.4/5 GHz tries WPA2 (`wpa-psk`)
/// first and falls back to WPA3-SAE (`sae`) if the peer enforces WPA3.
pub(crate) fn join_key_mgmt_order(frequency: i32) -> [&'static str; 2] {
    if frequency >= 5925 {
        ["sae", "wpa-psk"]
    } else {
        ["wpa-psk", "sae"]
    }
}

fn teardown_and_restore_sync(con_name: &str, ifname: &str, prior_uuid: Option<&str>) {
    let _ = std::process::Command::new("nmcli")
        .args(["connection", "down", con_name])
        .output();
    let _ = std::process::Command::new("nmcli")
        .args(["connection", "delete", con_name])
        .output();
    let mut restored = false;
    if let Some(uuid) = prior_uuid {
        if let Ok(out) = std::process::Command::new("nmcli")
            .args(["--wait", "10", "connection", "up", "uuid", uuid])
            .output()
        {
            restored = out.status.success();
        }
    }
    if !restored && !ifname.is_empty() {
        let _ = std::process::Command::new("nmcli")
            .args(["device", "connect", ifname])
            .output();
    }
}

fn teardown_and_restore(con_name: &str, ifname: &str, prior_uuid: Option<&str>) {
    // Avoid blocking a multi-threaded Tokio worker thread for up to 10s+ when
    // HotspotGuard / JoinGuard drops inside an async transfer task.
    if tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
    {
        tokio::task::block_in_place(|| teardown_and_restore_sync(con_name, ifname, prior_uuid));
    } else {
        teardown_and_restore_sync(con_name, ifname, prior_uuid);
    }
}

fn parse_prior_wifi_uuid(nmcli_out: &str, ifname: &str) -> Option<String> {
    let suffix = format!(":{ifname}");
    nmcli_out.lines().find_map(|line| {
        // Format: UUID:NAME:DEVICE (UUID has no colons; NAME may contain escaped colons)
        let without_dev = line.strip_suffix(suffix.as_str())?;
        let (uuid, name) = without_dev.split_once(':')?;
        let uuid = uuid.trim();
        let name = name.trim();
        if uuid.is_empty() || name == CON_NAME || name == JOIN_CON_NAME {
            return None;
        }
        Some(uuid.to_owned())
    })
}

async fn active_wifi_uuid(ifname: &str) -> Option<String> {
    nmcli(&["-t", "-f", "UUID,NAME,DEVICE", "connection", "show", "--active"])
        .await
        .ok()
        .and_then(|out| parse_prior_wifi_uuid(&out, ifname))
}

pub struct HotspotGuard {
    pub ssid: String,
    pub password: String,
    pub gateway: Ipv4Addr,
    pub frequency: i32,
    ifname: String,
    prior_uuid: Option<String>,
}

impl std::fmt::Debug for HotspotGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HotspotGuard")
            .field("ssid", &self.ssid)
            .field("gateway", &self.gateway)
            .field("frequency", &self.frequency)
            .finish_non_exhaustive()
    }
}

impl Drop for HotspotGuard {
    fn drop(&mut self) {
        teardown_and_restore(CON_NAME, &self.ifname, self.prior_uuid.as_deref());
        WIFI_SWITCH_ACTIVE.store(false, Ordering::SeqCst);
        info!("Hotspot: '{}' torn down and prior Wi-Fi restored", self.ssid);
    }
}

const JOIN_CON_NAME: &str = "rqs-qs-join";

pub struct JoinGuard {
    ssid: String,
    ifname: String,
    prior_uuid: Option<String>,
}

impl std::fmt::Debug for JoinGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinGuard")
            .field("ssid", &self.ssid)
            .finish_non_exhaustive()
    }
}

impl Drop for JoinGuard {
    fn drop(&mut self) {
        teardown_and_restore(JOIN_CON_NAME, &self.ifname, self.prior_uuid.as_deref());
        WIFI_SWITCH_ACTIVE.store(false, Ordering::SeqCst);
        info!("Join: left '{}' and prior Wi-Fi restored", self.ssid);
    }
}

pub async fn join_wifi(
    ssid: &str,
    password: &str,
    frequency: i32,
) -> Result<JoinGuard, anyhow::Error> {
    if WIFI_SWITCH_ACTIVE
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        anyhow::bail!("another Wi-Fi hotspot/join upgrade is already active");
    }
    let devs = match nmcli(&["-t", "-f", "DEVICE,TYPE", "device"]).await {
        Ok(d) => d,
        Err(e) => {
            WIFI_SWITCH_ACTIVE.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    let Some(ifname) = devs
        .lines()
        .find_map(|l| l.strip_suffix(":wifi").map(str::to_owned))
    else {
        WIFI_SWITCH_ACTIVE.store(false, Ordering::SeqCst);
        anyhow::bail!("no Wi-Fi interface");
    };

    let prior_uuid = active_wifi_uuid(&ifname).await;

    let guard = JoinGuard {
        ssid: ssid.to_string(),
        ifname: ifname.clone(),
        prior_uuid,
    };

    let key_mgmts = join_key_mgmt_order(frequency);
    let band_channel = frequency_to_nm_band_channel(frequency);
    let channel_str = band_channel.map(|(_, ch)| ch.to_string());
    let mut last_err = None;
    'outer: for key_mgmt in key_mgmts {
        let _ = nmcli(&["connection", "delete", JOIN_CON_NAME]).await;
        let mut add_args = vec![
            "connection",
            "add",
            "type",
            "wifi",
            "con-name",
            JOIN_CON_NAME,
            "ifname",
            &ifname,
            "ssid",
            ssid,
            "wifi-sec.key-mgmt",
            key_mgmt,
            "wifi-sec.psk",
            password,
            "802-11-wireless.hidden",
            "yes",
            "802-11-wireless.powersave",
            "2",
            "connection.autoconnect",
            "no",
            "ipv6.method",
            "disabled",
        ];
        if let (Some((band, _)), Some(ch_s)) = (band_channel, channel_str.as_deref()) {
            add_args.extend(["802-11-wireless.band", band, "802-11-wireless.channel", ch_s]);
        }
        if let Err(e) = nmcli(&add_args).await {
            debug!("Join: failed creating '{ssid}' profile with {key_mgmt}: {e}");
            last_err = Some(e);
            continue;
        }

        for attempt in 1..=2u8 {
            match nmcli(&["--wait", "12", "connection", "up", JOIN_CON_NAME]).await {
                Ok(_) => {
                    info!("Join: activated '{ssid}' using {key_mgmt} (freq {frequency} MHz)");
                    last_err = None;
                    break 'outer;
                }
                Err(e) => {
                    debug!(
                        "Join: attempt {attempt} to activate '{ssid}' ({key_mgmt}) failed: {e}"
                    );
                    last_err = Some(e);
                    if attempt < 2 {
                        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    }
                }
            }
        }
    }
    if let Some(e) = last_err {
        drop(guard);
        anyhow::bail!("couldn't join '{ssid}': {e}");
    }

    for _ in 0..200 {
        if let Ok(out) = nmcli(&["-g", "IP4.ADDRESS", "device", "show", &ifname]).await {
            if out
                .split('/')
                .next()
                .and_then(|s| s.trim().parse::<Ipv4Addr>().ok())
                .is_some()
            {
                info!("Join: connected to '{ssid}'");
                return Ok(guard);
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    drop(guard);
    anyhow::bail!("joined '{ssid}' but got no address")
}

async fn nmcli(args: &[&str]) -> Result<String, anyhow::Error> {
    let out = Command::new("nmcli").args(args).output().await?;
    if !out.status.success() {
        anyhow::bail!(
            "nmcli {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn start_hotspot() -> Result<HotspotGuard, anyhow::Error> {
    if WIFI_SWITCH_ACTIVE
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        anyhow::bail!("another Wi-Fi hotspot/join upgrade is already active");
    }
    let devs = match nmcli(&["-t", "-f", "DEVICE,TYPE", "device"]).await {
        Ok(d) => d,
        Err(e) => {
            WIFI_SWITCH_ACTIVE.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    let Some(ifname) = devs
        .lines()
        .find_map(|l| l.strip_suffix(":wifi").map(str::to_owned))
    else {
        WIFI_SWITCH_ACTIVE.store(false, Ordering::SeqCst);
        anyhow::bail!("no Wi-Fi interface");
    };

    let prior_uuid = active_wifi_uuid(&ifname).await;

    let (ssid, password) = {
        let mut rng = rand::rng();
        let suffix: String = (0..2)
            .map(|_| rng.sample(rand::distr::Alphanumeric) as char)
            .collect();
        let password: String = (0..12)
            .map(|_| rng.sample(rand::distr::Alphanumeric) as char)
            .collect();
        (format!("DIRECT-{suffix}-rquickshare"), password)
    };

    // Construct the guard BEFORE creating the hotspot so even if
    // `nmcli device wifi hotspot` disconnects the user's Wi-Fi and then fails,
    // Drop still tears down any partial AP profile and restores prior Wi-Fi.
    let mut guard = HotspotGuard {
        ssid: ssid.clone(),
        password: password.clone(),
        gateway: Ipv4Addr::UNSPECIFIED,
        frequency: 2437,
        ifname: ifname.clone(),
        prior_uuid,
    };

    // Prefer 5 GHz (`band a`) so AP traffic does not contend with 2.4 GHz BLE
    // on combo Wi-Fi/BT cards (e.g. MediaTek MT7922); fall back to 2.4 GHz
    // (`band bg`) if regulatory/driver limits disallow 5 GHz AP.
    let _ = nmcli(&["connection", "delete", CON_NAME]).await;
    let ap_res = match nmcli(&[
        "device", "wifi", "hotspot", "ifname", &ifname, "con-name", CON_NAME, "ssid", &ssid,
        "band", "a", "password", &password,
    ])
    .await
    {
        Ok(out) => Ok(out),
        Err(e5) => {
            debug!("Hotspot: 5 GHz AP failed ({e5}); falling back to 2.4 GHz (band bg)");
            let _ = nmcli(&["connection", "delete", CON_NAME]).await;
            nmcli(&[
                "device", "wifi", "hotspot", "ifname", &ifname, "con-name", CON_NAME, "ssid",
                &ssid, "band", "bg", "password", &password,
            ])
            .await
        }
    };
    if let Err(e) = ap_res {
        drop(guard);
        return Err(e);
    }

    let mut gateway = None;
    for _ in 0..120 {
        if let Ok(out) = nmcli(&["-g", "IP4.ADDRESS", "device", "show", &ifname]).await {
            if let Some(ip) = out
                .split('/')
                .next()
                .and_then(|s| s.trim().parse::<Ipv4Addr>().ok())
            {
                gateway = Some(ip);
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let Some(gateway) = gateway else {
        drop(guard);
        anyhow::bail!("hotspot came up without an IPv4 gateway");
    };

    let mut frequency = 2437;
    if let Ok(o) = Command::new("iw")
        .args(["dev", &ifname, "info"])
        .output()
        .await
    {
        let s = String::from_utf8_lossy(&o.stdout).into_owned();
        if let Some(pos) = s.find(" MHz") {
            let head = &s[..pos];
            if let Some(start) = head.rfind(|c: char| !c.is_ascii_digit()) {
                if let Ok(f) = head[start + 1..].parse::<i32>() {
                    frequency = f;
                }
            }
        }
    }

    guard.gateway = gateway;
    guard.frequency = frequency;

    info!(
        "Hotspot: '{ssid}' up on {ifname}, gateway {gateway}, freq {frequency} MHz"
    );

    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::{
        frequency_to_nm_band_channel, join_key_mgmt_order, parse_iw_list_capabilities,
        parse_prior_wifi_uuid,
    };

    #[test]
    fn skips_stale_rqs_profiles_when_parsing_prior_wifi_uuid() {
        let out = "\
11111111-1111-1111-1111-111111111111:rqs-qs-hotspot:wlp4s0
22222222-2222-2222-2222-222222222222:rqs-qs-join:wlp4s0
33333333-3333-3333-3333-333333333333:S23 di Arjel:wlp4s0
44444444-4444-4444-4444-444444444444:docker0:docker0
";
        assert_eq!(
            parse_prior_wifi_uuid(out, "wlp4s0").as_deref(),
            Some("33333333-3333-3333-3333-333333333333")
        );
        assert_eq!(
            parse_prior_wifi_uuid("11111111-1111-1111-1111-111111111111:rqs-qs-hotspot:wlp4s0\n", "wlp4s0"),
            None
        );
    }

    #[test]
    fn parses_iw_list_5ghz_and_6ghz_capabilities_and_skips_disabled() {
        let sample = "\
\tBand 1:
\t\tFrequencies:
\t\t\t* 2412.0 MHz [1] (20.0 dBm)
\tBand 2:
\t\tFrequencies:
\t\t\t* 5180.0 MHz [36] (22.0 dBm)
\t\t\t* 5720.0 MHz [144] (disabled)
\tBand 4:
\t\tFrequencies:
\t\t\t* 5955.0 MHz [1] (22.0 dBm) (no IR)
\t\t\t* 6415.0 MHz [93] (22.0 dBm) (no IR)
";
        let caps = parse_iw_list_capabilities(sample);
        assert!(caps.supports_5_ghz);
        assert!(caps.supports_6_ghz);
        assert_eq!(caps.sta_channels, vec![2412, 5180, 5955, 6415]);
        assert_eq!(join_key_mgmt_order(6015), ["sae", "wpa-psk"]);
        assert_eq!(join_key_mgmt_order(5180), ["wpa-psk", "sae"]);
    }

    #[test]
    fn maps_wifi_frequencies_to_nm_band_and_channel() {
        assert_eq!(frequency_to_nm_band_channel(2412), Some(("bg", 1)));
        assert_eq!(frequency_to_nm_band_channel(2437), Some(("bg", 6)));
        assert_eq!(frequency_to_nm_band_channel(2484), Some(("bg", 14)));
        assert_eq!(frequency_to_nm_band_channel(5180), Some(("a", 36)));
        assert_eq!(frequency_to_nm_band_channel(5745), Some(("a", 149)));
        assert_eq!(frequency_to_nm_band_channel(6015), None);
        assert_eq!(frequency_to_nm_band_channel(0), None);
    }
}
