//! Wi-Fi Direct / Hotspot hosting and joining via NetworkManager (`nmcli`) for
//! Quick Share bandwidth upgrades when no shared LAN is available.

use std::net::Ipv4Addr;

use rand::Rng;
use tokio::process::Command;

const CON_NAME: &str = "rqs-qs-hotspot";
pub const HOTSPOT_TCP_PORT: u16 = 61812;

pub struct HotspotGuard {
    pub ssid: String,
    pub password: String,
    pub gateway: Ipv4Addr,
    pub frequency: i32,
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
        let _ = std::process::Command::new("nmcli")
            .args(["connection", "delete", CON_NAME])
            .output();
        info!("Hotspot: '{}' torn down", self.ssid);
    }
}

const JOIN_CON_NAME: &str = "rqs-qs-join";

pub struct JoinGuard {
    ssid: String,
    prior: Option<String>,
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
        let _ = std::process::Command::new("nmcli")
            .args(["connection", "delete", JOIN_CON_NAME])
            .output();
        if let Some(prior) = &self.prior {
            let _ = std::process::Command::new("nmcli")
                .args(["connection", "up", prior])
                .output();
        }
        info!("Join: left '{}'", self.ssid);
    }
}

pub async fn join_wifi(ssid: &str, password: &str) -> Result<JoinGuard, anyhow::Error> {
    let devs = nmcli(&["-t", "-f", "DEVICE,TYPE", "device"]).await?;
    let ifname = devs
        .lines()
        .find_map(|l| l.strip_suffix(":wifi").map(str::to_owned))
        .ok_or_else(|| anyhow::anyhow!("no Wi-Fi interface"))?;

    let suffix = format!(":{ifname}");
    let prior = nmcli(&["-t", "-f", "NAME,DEVICE", "connection", "show", "--active"])
        .await
        .ok()
        .and_then(|out| {
            out.lines()
                .find_map(|l| l.strip_suffix(suffix.as_str()).map(str::to_owned))
        });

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
        prior,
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

    let _ = nmcli(&["connection", "delete", CON_NAME]).await;
    nmcli(&[
        "device", "wifi", "hotspot", "ifname", &ifname, "con-name", CON_NAME, "ssid", &ssid,
        "band", "bg", "password", &password,
    ])
    .await?;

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
        let _ = nmcli(&["connection", "delete", CON_NAME]).await;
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

    info!(
        "Hotspot: '{ssid}' up on {ifname}, gateway {gateway}, freq {frequency} MHz"
    );

    Ok(HotspotGuard {
        ssid,
        password,
        gateway,
        frequency,
    })
}
