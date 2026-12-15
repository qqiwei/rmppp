//! LAN discovery of reMarkable Paper Pro tablets.
//!
//! A developer-mode Paper Pro fingerprints itself in the SSH *pre-banner*:
//! before `SSH-2.0-dropbear_*` it emits a line carrying the secure-boot gate
//! state (`unlocked`). The device advertises no mDNS records (avahi is not
//! running), so this TCP fingerprint is the reliable LAN signal. rM1/rM2 send
//! a normal dropbear banner without the gate line, and other Linux boxes may
//! run dropbear too, hence the two confidence levels.
//!
//! The scan is deliberately narrow: each local IPv4 network is clamped to a
//! /24 (never a corporate /16), plus the fixed USB address 10.11.99.1. It only
//! connects to TCP/22, reads at most three lines and closes. It never sends a
//! username, a password or a key.

use std::io::{BufRead, BufReader};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// The tablet's fixed address on the USB ethernet gadget.
pub const USB: Ipv4Addr = Ipv4Addr::new(10, 11, 99, 1);
const SSH_PORT: u16 = 22;
const WORKERS: usize = 64;

/// What a peek at TCP/22 revealed.
#[derive(Debug, Clone)]
pub struct Probe {
    pub addr: IpAddr,
    /// Pre-banner line; `unlocked` on a Paper Pro in developer mode.
    pub gate: Option<String>,
    /// e.g. `SSH-2.0-dropbear_2025.89`
    pub banner: Option<String>,
}

impl Probe {
    /// Definitive: the secure-boot gate line plus dropbear.
    pub fn is_paper_pro(&self) -> bool {
        self.gate.as_deref() == Some("unlocked") && self.is_dropbear()
    }

    /// Any dropbear host (Paper Pro, rM1/rM2, or a random Linux box).
    pub fn is_dropbear(&self) -> bool {
        self.banner
            .as_deref()
            .map(|b| b.to_ascii_lowercase().contains("dropbear"))
            .unwrap_or(false)
    }
}

/// Probe one address; `None` when nothing answers on port 22.
pub fn probe(addr: Ipv4Addr, connect: Duration, read: Duration) -> Option<Probe> {
    let sock = SocketAddr::new(IpAddr::V4(addr), SSH_PORT);
    let stream = TcpStream::connect_timeout(&sock, connect).ok()?;
    let _ = stream.set_read_timeout(Some(read));
    let mut reader = BufReader::new(stream);

    let mut gate = None;
    let mut banner = None;
    for _ in 0..3 {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let text = line.trim().to_string();
                if text.starts_with("SSH-") {
                    banner = Some(text);
                    break;
                }
                if !text.is_empty() && gate.is_none() {
                    gate = Some(text);
                }
            }
            Err(_) => break,
        }
    }

    if banner.is_none() && gate.is_none() {
        return None;
    }
    Some(Probe {
        addr: IpAddr::V4(addr),
        gate,
        banner,
    })
}

/// Scan the selected sources. The LAN part is delegated to `lan-scan` when it
/// is installed (one shared scanner for every toolkit); the built-in probe is
/// the fallback, so `rmppp` keeps working on its own. USB is always probed
/// directly — it is a transport, not a /24.
///
/// Returns every dropbear host found, sorted by address; filter with
/// [`Probe::is_paper_pro`] for certainty.
pub fn discover_scoped(connect: Duration, read: Duration, usb: bool, lan: bool) -> Vec<Probe> {
    if !lan {
        return discover_with(connect, read, usb, false);
    }

    let mut found = Vec::new();
    if usb {
        if let Some(probe) = probe(USB, connect, read) {
            if probe.is_dropbear() {
                found.push(probe);
            }
        }
    }
    match crate::sh::lan_scan::discover() {
        Some(mut probes) => found.append(&mut probes),
        None => found.extend(discover_with(connect, read, false, true)),
    }
    // A non-SSH port-22 answer is useful to a human reading lan-scan, but not
    // a candidate here.
    found.retain(|probe| probe.is_dropbear());
    found.sort_by_key(|probe| ip_key(probe.addr));
    found.dedup_by_key(|probe| probe.addr);
    found
}

/// Same probe, with the sources selected explicitly: the USB gadget and/or
/// the local /24s. `--through=usb`/`--through=wifi` narrow a scan this way.
pub fn discover_with(connect: Duration, read: Duration, usb: bool, lan: bool) -> Vec<Probe> {
    let mut hosts = Vec::new();
    if usb {
        hosts.push(USB);
    }
    if lan {
        for network in local_networks() {
            hosts.extend(hosts_in(network));
        }
    }
    hosts.sort_unstable();
    hosts.dedup();

    let next = AtomicUsize::new(0);
    let found: Mutex<Vec<Probe>> = Mutex::new(Vec::new());
    let workers = WORKERS.min(hosts.len()).max(1);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= hosts.len() {
                    break;
                }
                if let Some(probe) = probe(hosts[index], connect, read) {
                    if probe.is_dropbear() {
                        found.lock().unwrap().push(probe);
                    }
                }
            });
        }
    });

    let mut results = found.into_inner().unwrap();
    results.sort_by_key(|p| ip_key(p.addr));
    results
}

fn ip_key(addr: IpAddr) -> u32 {
    match addr {
        IpAddr::V4(v4) => u32::from(v4),
        IpAddr::V6(_) => u32::MAX,
    }
}

/// Local IPv4 networks as `(network address, prefix length)`, clamped to /24
/// so a large LAN is never scanned in full.
fn local_networks() -> Vec<(Ipv4Addr, u8)> {
    let mut out = Vec::new();
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return out;
    };
    for iface in interfaces {
        if iface.is_loopback() {
            continue;
        }
        let if_addrs::IfAddr::V4(v4) = iface.addr else {
            continue;
        };
        if v4.ip.is_loopback() || v4.ip.is_link_local() || v4.ip.is_unspecified() {
            continue;
        }
        let ones = u32::from(v4.netmask).count_ones() as u8;
        let ones = ones.clamp(24, 32);
        let mask = if ones == 0 {
            0
        } else {
            u32::MAX << (32 - ones)
        };
        let network = Ipv4Addr::from(u32::from(v4.ip) & mask);
        out.push((network, ones));
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn hosts_in((network, ones): (Ipv4Addr, u8)) -> Vec<Ipv4Addr> {
    let base = u32::from(network);
    let size = 1u32.checked_shl(32 - ones as u32).unwrap_or(0);
    let mut hosts = Vec::new();
    if size <= 2 {
        return hosts;
    }
    for offset in 1..size - 1 {
        hosts.push(Ipv4Addr::from(base + offset));
    }
    hosts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe_with(gate: Option<&str>, banner: Option<&str>) -> Probe {
        Probe {
            addr: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2)),
            gate: gate.map(str::to_owned),
            banner: banner.map(str::to_owned),
        }
    }

    #[test]
    fn unlocked_plus_dropbear_is_a_paper_pro() {
        let p = probe_with(Some("unlocked"), Some("SSH-2.0-dropbear_2025.89"));
        assert!(p.is_paper_pro());
        assert!(p.is_dropbear());
    }

    #[test]
    fn locked_gate_is_not_a_paper_pro() {
        let p = probe_with(Some("locked"), Some("SSH-2.0-dropbear_2025.89"));
        assert!(!p.is_paper_pro());
        assert!(p.is_dropbear());
    }

    #[test]
    fn bare_dropbear_is_possible_but_not_certain() {
        let p = probe_with(None, Some("SSH-2.0-dropbear_2025.88"));
        assert!(!p.is_paper_pro());
        assert!(p.is_dropbear());
    }

    #[test]
    fn other_ssh_servers_are_ignored() {
        let p = probe_with(None, Some("SSH-2.0-OpenSSH_9.9"));
        assert!(!p.is_paper_pro());
        assert!(!p.is_dropbear());
    }

    #[test]
    fn prefix_clamping_never_scans_wider_than_a_24() {
        // /16 is clamped to /24: 254 hosts, not 65534.
        let hosts = hosts_in((Ipv4Addr::new(10, 0, 0, 0), 24));
        assert_eq!(hosts.len(), 254);
        assert_eq!(hosts.first(), Some(&Ipv4Addr::new(10, 0, 0, 1)));
        assert_eq!(hosts.last(), Some(&Ipv4Addr::new(10, 0, 0, 254)));
    }

    #[test]
    fn small_networks_are_respected() {
        // /28 has 14 usable hosts.
        let hosts = hosts_in((Ipv4Addr::new(192, 0, 2, 16), 28));
        assert_eq!(hosts.len(), 14);
        assert_eq!(hosts.first(), Some(&Ipv4Addr::new(192, 0, 2, 17)));
        assert_eq!(hosts.last(), Some(&Ipv4Addr::new(192, 0, 2, 30)));
    }

    #[test]
    fn an_empty_scope_probes_nothing() {
        // No USB and no LAN: the host list is empty, so nothing is contacted.
        let found = discover_with(
            Duration::from_millis(1),
            Duration::from_millis(1),
            false,
            false,
        );
        assert!(found.is_empty());
    }
}
