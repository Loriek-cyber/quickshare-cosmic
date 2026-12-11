//! Multi-interface TCP listeners for Wi-Fi LAN Quick Share transfers.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::RwLock;
use std::time::Duration;

use get_if_addrs::{get_if_addrs, IfAddr, Interface};
use once_cell::sync::Lazy;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const INNER_NAME: &str = "Listeners";

pub const REFRESH_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindTarget {
    Addr(Ipv4Addr),
    Iface(String),
}

static BIND_TARGETS: Lazy<RwLock<Option<Vec<BindTarget>>>> = Lazy::new(|| RwLock::new(None));

pub fn parse_bind_spec<S: AsRef<str>>(spec: &[S]) -> Option<Vec<BindTarget>> {
    let mut targets = Vec::new();
    let mut any = false;
    for raw in spec {
        let entry = raw.as_ref().trim();
        if entry.is_empty() {
            continue;
        }
        any = true;
        if entry == "*" {
            return None;
        }
        let target = match entry.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(ip)) if ip.is_unspecified() => return None,
            Ok(std::net::IpAddr::V4(ip)) => BindTarget::Addr(ip),
            Ok(std::net::IpAddr::V6(_)) => {
                warn!("{INNER_NAME}: ignoring IPv6 bind entry {entry:?}");
                continue;
            }
            Err(_) => BindTarget::Iface(entry.to_string()),
        };
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    any.then_some(targets)
}

pub fn set_bind_spec<S: AsRef<str>>(spec: &[S]) {
    let targets = parse_bind_spec(spec);
    *BIND_TARGETS.write().unwrap() = targets;
}

pub fn bind_targets() -> Option<Vec<BindTarget>> {
    BIND_TARGETS.read().unwrap().clone()
}

fn resolve(targets: &[BindTarget], interfaces: &[Interface]) -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    for ia in interfaces {
        let IfAddr::V4(v4) = &ia.addr else { continue };
        let wanted = targets.iter().any(|t| match t {
            BindTarget::Addr(ip) => *ip == v4.ip,
            BindTarget::Iface(name) => *name == ia.name,
        });
        if wanted && !out.contains(&v4.ip) {
            out.push(v4.ip);
        }
    }
    out
}

pub fn listen_addrs() -> Option<Vec<Ipv4Addr>> {
    let targets = bind_targets()?;
    Some(resolve(&targets, &get_if_addrs().unwrap_or_default()))
}

pub fn listens_on(ip: Ipv4Addr) -> bool {
    listen_addrs().map_or(true, |addrs| addrs.contains(&ip))
}

pub struct Listeners {
    port: u16,
    tx: mpsc::Sender<(TcpStream, SocketAddr)>,
    rx: mpsc::Receiver<(TcpStream, SocketAddr)>,
    active: HashMap<Ipv4Addr, CancellationToken>,
    failed: HashSet<Ipv4Addr>,
}

impl Listeners {
    pub async fn bind(port: u16) -> Result<Self, anyhow::Error> {
        let (tx, rx) = mpsc::channel(16);
        let mut this = Self {
            port,
            tx,
            rx,
            active: HashMap::new(),
            failed: HashSet::new(),
        };

        match listen_addrs() {
            None => {
                let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await?;
                this.port = listener.local_addr()?.port();
                this.spawn(Ipv4Addr::UNSPECIFIED, listener);
            }
            Some(addrs) => {
                if this.port == 0 {
                    let first = addrs.first().copied().unwrap_or(Ipv4Addr::LOCALHOST);
                    let probe = match TcpListener::bind((first, 0)).await {
                        Ok(l) => l,
                        Err(_) => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
                    };
                    this.port = probe.local_addr()?.port();
                }
                this.refresh().await;
            }
        }

        Ok(this)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn refresh(&mut self) {
        let wanted = listen_addrs().unwrap_or_else(|| vec![Ipv4Addr::UNSPECIFIED]);

        self.active.retain(|ip, ctk| {
            if ctk.is_cancelled() {
                return false;
            }
            if !wanted.contains(ip) {
                info!("{INNER_NAME}: no longer listening on {ip}:{}", self.port);
                ctk.cancel();
                return false;
            }
            true
        });
        self.failed.retain(|ip| wanted.contains(ip));

        for ip in wanted {
            if self.active.contains_key(&ip) {
                continue;
            }
            match TcpListener::bind((ip, self.port)).await {
                Ok(listener) => {
                    self.failed.remove(&ip);
                    self.spawn(ip, listener);
                }
                Err(e) => {
                    if self.failed.insert(ip) {
                        error!("{INNER_NAME}: can't listen on {ip}:{}: {e}", self.port);
                    }
                }
            }
        }
    }

    fn spawn(&mut self, ip: Ipv4Addr, listener: TcpListener) {
        info!("{INNER_NAME}: listening on {ip}:{}", self.port);
        let ctk = CancellationToken::new();
        self.active.insert(ip, ctk.clone());
        let tx = self.tx.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = ctk.cancelled() => break,
                    r = listener.accept() => match r {
                        Ok(conn) => {
                            if tx.send(conn).await.is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            error!("{INNER_NAME}: error accepting on {ip}: {e}");
                            ctk.cancel();
                            break;
                        }
                    }
                }
            }
        });
    }

    pub async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        match self.rx.recv().await {
            Some(conn) => conn,
            None => std::future::pending().await,
        }
    }
}

impl Drop for Listeners {
    fn drop(&mut self) {
        for ctk in self.active.values() {
            ctk.cancel();
        }
    }
}
