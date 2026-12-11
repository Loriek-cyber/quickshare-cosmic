//! Wi-Fi Direct / Hotspot hosting and joining via NetworkManager (`nmcli`) for
//! Quick Share bandwidth upgrades when no shared LAN is available.

use std::net::Ipv4Addr;

use rand::Rng;
use tokio::process::Command;

const CON_NAME: &str = "rqs-qs-hotspot";
pub const HOTSPOT_TCP_PORT: u16 = 61812;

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
        info!("Join: left '{}' and prior Wi-Fi restored", self.ssid);
    }
}

pub async fn join_wifi(ssid: &str, password: &str) -> Result<JoinGuard, anyhow::Error> {
    let devs = nmcli(&["-t", "-f", "DEVICE,TYPE", "device"]).await?;
    let ifname = devs
        .lines()
        .find_map(|l| l.strip_suffix(":wifi").map(str::to_owned))
        .ok_or_else(|| anyhow::anyhow!("no Wi-Fi interface"))?;

    let prior_uuid = active_wifi_uuid(&ifname).await;

    let _ = nmcli(&["connection", "delete", JOIN_CON_NAME]).await;

    nmcli(&[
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
        "wpa-psk",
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
    ])
    .await?;

    let guard = JoinGuard {
        ssid: ssid.to_string(),
        ifname: ifname.clone(),
        prior_uuid,
    };

    let mut last_err = None;
    for attempt in 1..=2u8 {
        match nmcli(&["--wait", "12", "connection", "up", JOIN_CON_NAME]).await {
            Ok(_) => {
                last_err = None;
                break;
            }
            Err(e) => {
                debug!("Join: attempt {attempt} to activate '{ssid}' failed: {e}");
                last_err = Some(e);
                if attempt < 2 {
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                }
            }
        }
    }
    if let Some(e) = last_err {
        drop(guard);
        anyhow::bail!("couldn't join '{ssid}': {e}");
    }

    for _ in 0..25 {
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
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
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
    let devs = nmcli(&["-t", "-f", "DEVICE,TYPE", "device"]).await?;
    let ifname = devs
        .lines()
        .find_map(|l| l.strip_suffix(":wifi").map(str::to_owned))
        .ok_or_else(|| anyhow::anyhow!("no Wi-Fi interface"))?;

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

    let _ = nmcli(&["connection", "delete", CON_NAME]).await;
    if let Err(e) = nmcli(&[
        "device", "wifi", "hotspot", "ifname", &ifname, "con-name", CON_NAME, "ssid", &ssid,
        "band", "bg", "password", &password,
    ])
    .await
    {
        drop(guard);
        return Err(e);
    }

    let mut gateway = None;
    for _ in 0..20 {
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
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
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
    use super::parse_prior_wifi_uuid;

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
}
