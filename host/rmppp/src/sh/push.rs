//! `rmppp push` — sync a directory to the tablet with rsync.
//!
//! Large, one-way payloads (the Chromium engine is ~800 MB) need a resumable
//! transfer, so this uses **rsync over the same ssh transport**: `--partial`
//! resumes after a dropped link, re-runs only send deltas, and everything
//! `rmppp` knows (USB first, cached Wi-Fi, LAN discovery, askpass) applies
//! unchanged.
//!
//! rsync is not a transport layer of its own; it speaks the rsync protocol
//! over ssh.

use crate::sh::ssh::{self, Mode};
use std::path::PathBuf;
use std::process::Command;

pub fn run(
    mode: Mode,
    host: Option<String>,
    source: PathBuf,
    destination: String,
    delete: bool,
    dry_run: bool,
) -> Result<i32, String> {
    if !source.exists() {
        return Err(format!("no such file or directory: {}", source.display()));
    }
    let host = ssh::resolve_target(mode, host, !dry_run)?;
    let user = ssh::USER;
    let port = ssh::PORT;

    let mut command = Command::new("rsync");
    command
        .arg("-a")
        // The tablet's files are root-owned; -a would try to recreate the
        // host's uid/gid (e.g. 503:staff) because rsync runs as root there.
        .arg("--no-owner")
        .arg("--no-group")
        .arg("--partial")
        .arg("--human-readable")
        .arg("--progress")
        .arg("--stats")
        .arg("-e")
        .arg(ssh::rsync_transport(port));
    if delete {
        command.arg("--delete");
    }
    if dry_run {
        command.arg("--dry-run");
    }
    // Trailing slash on a directory means "its contents", which is what
    // pushing an app tree or an engine bundle into an existing directory
    // wants; keep it exactly as the user typed it.
    command
        .arg(&source)
        .arg(format!("{user}@{host}:{destination}"))
        .stdin(std::process::Stdio::null());

    if !ssh::attach_password(&mut command)? {
        eprintln!("rmppp push: no password configured; ssh may prompt.");
        eprintln!("rmppp: {}.", ssh::PASSWORD_SOURCE);
    }

    println!(
        "push: {} -> {user}@{host}:{destination}{}",
        source.display(),
        if dry_run { " (dry run)" } else { "" }
    );

    let status = command
        .status()
        .map_err(|err| format!("run rsync: {err} (is rsync on PATH?)"))?;
    // 24 = "some files vanished during transfer"; the transfer itself is fine.
    let code = status.code().unwrap_or(1);
    if code != 0 && code != 24 {
        return Err(format!("rsync exited with {code}"));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// rsync's `-e` value is argv, not a shell command: the fixed option
    /// string must stay whitespace-separated and contain the port.
    #[test]
    fn transport_is_a_plain_argv_string() {
        let transport = ssh::rsync_transport(2222);
        assert!(transport.starts_with("ssh "));
        assert!(transport.contains("-p 2222"));
        assert!(transport.contains("StrictHostKeyChecking=accept-new"));
        assert!(!transport.contains(';'));
    }
}
