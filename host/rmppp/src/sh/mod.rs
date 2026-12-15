//! SSH/rsync transport (`rmppp sh`, `rmppp push`, `rmppp wifi`).

mod find;
mod lan_scan;
mod push;
pub mod ssh;

pub use ssh::{Captured, Mode, WifiAction};

use std::path::PathBuf;
use std::time::Duration;

/// Interactive SSH session, or one remote command.
pub fn run_ssh(mode: Mode, host: Option<String>, command: Option<String>) -> Result<i32, String> {
    ssh::run(mode, host, command)
}

pub fn run_push(
    mode: Mode,
    host: Option<String>,
    source: PathBuf,
    destination: String,
    delete: bool,
    dry_run: bool,
) -> Result<i32, String> {
    push::run(mode, host, source, destination, delete, dry_run)
}

pub fn wifi(action: WifiAction) -> Result<(), String> {
    ssh::wifi_action(action)
}

pub fn resolve_target(mode: Mode, host: Option<String>) -> Result<String, String> {
    ssh::resolve_target(mode, host, true)
}

pub fn capture(host: &str, remote: &str) -> Result<Captured, String> {
    ssh::capture(host, remote)
}

pub fn pull_file(host: &str, remote: &str, local: &std::path::Path) -> Result<u64, String> {
    ssh::pull_file(host, remote, local)
}

/// Probe for tablets and print the same table as the old `--scan` action.
pub fn scan(all: bool, mode: Mode) -> Result<(), String> {
    let (usb, lan, what) = match mode {
        Mode::Usb => (true, false, "USB (10.11.99.1)"),
        Mode::Wifi => (false, true, "the local networks"),
        Mode::Auto => (true, true, "USB and the local networks"),
    };

    eprintln!("rmppp sh --scan: probing {what} on port 22…");
    let found = find::discover_scoped(
        Duration::from_millis(1500),
        Duration::from_millis(1000),
        usb,
        lan,
    );

    let mut shown = 0;
    for probe in &found {
        if !all && !probe.is_paper_pro() {
            continue;
        }
        shown += 1;
        println!(
            "{:<15}  {:<10}  {}",
            probe.addr,
            probe.gate.as_deref().unwrap_or("-"),
            probe.banner.as_deref().unwrap_or("-"),
        );
    }

    if shown == 0 {
        if all {
            return Err(format!("no SSH host answered on {what}"));
        }
        return Err(format!(
            "no Paper Pro found on {what} (try --scan=all for every dropbear host)"
        ));
    }
    Ok(())
}
