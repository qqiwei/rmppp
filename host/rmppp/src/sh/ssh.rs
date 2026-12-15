//! `rmppp` — interactive SSH with automatic password.
//!
//! This is a thin wrapper around the system OpenSSH client: it picks a host
//! (USB first, cached Wi-Fi next), prepares an askpass helper and then *execs*
//! ssh, so the session keeps a real TTY — job control, Ctrl-C, full-screen
//! programs and exit codes behave exactly like plain ssh.
//!
//! A pure-Rust client (russh) would have to proxy a PTY to match that; it is
//! a project of its own, not a prerequisite for daily use.
//!
//! Password resolution: `$RMPPP_PASS`, then `$RMPPP_PASS_FILE` (default
//! `~/.config/rmppp/ssh.pass`). Neither present → ssh prompts normally.
//! Nothing secret is stored in the repository or in argv.

use std::env;
use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Where the tablet shows its SSH password (used by the first-run hint).
pub const PASSWORD_SOURCE: &str =
    "the tablet's SSH password is under Settings -> Help -> Copyrights and licenses";

/// Fixed address on the USB ethernet gadget.
pub const USB: &str = "10.11.99.1";
/// The tablet has one SSH account and one dropbear port.
pub const USER: &str = "root";
pub const PORT: u16 = 22;
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Usb,
    Wifi,
}

/// `rmppp wifi --on|--off`: a device action over the USB cable, not a host selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiAction {
    On,
    Off,
}

/// Parse `--through=usb|wifi|auto` (also accepted as `--through usb`).
pub fn parse_through(value: &str) -> Result<Mode, String> {
    match value {
        "usb" => Ok(Mode::Usb),
        "wifi" => Ok(Mode::Wifi),
        "auto" => Ok(Mode::Auto),
        other => Err(format!(
            "unknown --through value {other:?} (expected usb, wifi or auto)"
        )),
    }
}

/// Open a session — or run `rmppp sh COMMAND` remotely — and hand the TTY to ssh.
pub fn run(mode: Mode, host: Option<String>, sh: Option<String>) -> Result<i32, String> {
    let (host, _source) = resolve_host(mode, host, PORT, true)?;
    if host != USB {
        let _ = remember_wifi(&host);
    }
    let command = prepare_command(&host, USER, PORT, sh.as_deref(), true)?;
    run_ssh(command)
}

/// `rmppp wifi --on|--off`: toggle the tablet's SSH-over-WLAN channel through the USB
/// cable. There is no session afterwards; the command prints the outcome and
/// exits.
pub fn wifi_action(action: WifiAction) -> Result<(), String> {
    let port = PORT;
    match action {
        WifiAction::On => {
            eprintln!("rmppp: enabling SSH over Wi-Fi through USB…");
            let ip =
                enable_wifi_via_usb(port)?.ok_or_else(|| usb_missing("enable SSH over Wi-Fi"))?;
            // The address is fresh; make it the default Wi-Fi target.
            let _ = remember_wifi(&ip);
            println!("SSH over Wi-Fi is on; wlan0 {ip}");
        }
        WifiAction::Off => {
            eprintln!("rmppp: disabling SSH over Wi-Fi through USB…");
            let state =
                disable_wifi_via_usb(port)?.ok_or_else(|| usb_missing("disable SSH over Wi-Fi"))?;
            if state == "active" {
                eprintln!(
                    "rmppp: dropbear-wlan.socket is still active; check \
                     `systemctl status dropbear-wlan.socket` on the tablet"
                );
            }
            println!("SSH over Wi-Fi is off.");
        }
    }
    Ok(())
}

fn usb_missing(what: &str) -> String {
    format!(
        "cannot {what}: nothing answers on USB (10.11.99.1) — the Wi-Fi SSH channel is \
         switched through the cable, so plug it in"
    )
}

/// Where a resolved host came from. Only [`Source::LanScan`] is untrusted:
/// everything else was given by the user, or probed over the USB cable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Command line (`--host`).
    Explicit,
    /// The fixed USB address (10.11.99.1), or a Wi-Fi address learned through
    /// the USB Wi-Fi switch — both are reached over the cable, which is
    /// physical trust.
    Usb,
    /// Cached address of a previously confirmed connection.
    CachedWifi,
    /// Found by scanning the LAN — a spoofable banner, so a stored password
    /// must not be attached to it without consent (see [`confirm_lan_host`]).
    LanScan,
}

/// Resolve a host without running anything. Used by `rmppp push`.
///
/// `allow_write == false` keeps resolution read-only: enabling SSH over
/// Wi-Fi through USB (`rmppp wifi --on`, or the `--through=wifi` fallback) is a
/// write to the tablet, so read-only callers (`rmppp push --dry-run`) refuse it
/// instead of performing it.
pub fn resolve_target(
    mode: Mode,
    host: Option<String>,
    allow_write: bool,
) -> Result<String, String> {
    resolve_host(mode, host, PORT, allow_write).map(|(host, _source)| host)
}

/// Run one remote command and capture its output (used by the `rmppp wifi --on` /
/// `rmppp wifi --off` switch over USB).
#[derive(Debug, Clone)]
pub struct Captured {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn capture(host: &str, remote: &str) -> Result<Captured, String> {
    let mut command = prepare_command(host, USER, PORT, Some(remote), false)?;
    // Never let a captured ssh read the caller's stdin: in `rmppp books` that
    // stdin is the raw TUI terminal, and ssh would swallow the next keypress.
    command.stdin(Stdio::null());
    let output = command.output().map_err(|err| format!("run ssh: {err}"))?;
    Ok(Captured {
        code: output.status.code().unwrap_or(1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Copy one file from the device with rsync over the same ssh transport.
/// Used when the web export cannot produce a PDF but the stored original is
/// still on the tablet.
pub fn pull_file(host: &str, remote: &str, local: &Path) -> Result<u64, String> {
    let mut command = Command::new("rsync");
    command.arg("-a").arg("--no-owner").arg("--no-group");
    let mut transport = rsync_transport(PORT);
    if !attach_password(&mut command)? {
        // A captured pull must fail fast instead of prompting on the TUI.
        transport.push_str(" -o BatchMode=yes");
    }
    command
        .arg("-e")
        .arg(transport)
        .arg(format!("{USER}@{host}:{remote}"))
        .arg(local)
        .stdin(Stdio::null());
    let status = command
        .status()
        .map_err(|err| format!("run rsync: {err} (is rsync on PATH?)"))?;
    // 24 = "some files vanished during transfer"; the file still arrived.
    let code = status.code().unwrap_or(1);
    if code != 0 && code != 24 {
        return Err(format!("rsync exited with {code}"));
    }
    fs::metadata(local)
        .map(|meta| meta.len())
        .map_err(|err| format!("cannot inspect {}: {err}", local.display()))
}

fn prepare_command(
    host: &str,
    user: &str,
    port: u16,
    remote: Option<&str>,
    interactive: bool,
) -> Result<Command, String> {
    let mut command = Command::new("ssh");
    // A captured command must never wait for a password prompt on the TUI's
    // raw terminal: without a stored password, fail fast instead.
    let have_password = attach_password(&mut command)?;
    command.args(ssh_args(
        host,
        user,
        port,
        remote,
        !interactive && !have_password,
    ));

    if !have_password && interactive {
        eprintln!(
            "rmppp: no password configured (RMPPP_PASS or ~/.config/rmppp/ssh.pass); ssh will prompt."
        );
        eprintln!("rmppp: {PASSWORD_SOURCE}.");
    }
    Ok(command)
}

fn ssh_args(host: &str, user: &str, port: u16, remote: Option<&str>, batch: bool) -> Vec<String> {
    let mut args = ssh_options(port);
    if batch {
        args.push("-o".to_owned());
        args.push("BatchMode=yes".to_owned());
    }
    args.push(format!("{user}@{host}"));
    if let Some(remote) = remote {
        // One argv element: the remote shell parses it, we never do.
        args.push(remote.to_owned());
    }
    args
}

/// Connection options shared by `ssh` and `rsync -e`.
fn ssh_options(port: u16) -> Vec<String> {
    vec![
        "-o".to_owned(),
        "ConnectTimeout=8".to_owned(),
        "-o".to_owned(),
        "StrictHostKeyChecking=accept-new".to_owned(),
        "-o".to_owned(),
        "NumberOfPasswordPrompts=1".to_owned(),
        "-o".to_owned(),
        "ServerAliveInterval=30".to_owned(),
        "-o".to_owned(),
        "ServerAliveCountMax=3".to_owned(),
        "-o".to_owned(),
        "TCPKeepAlive=yes".to_owned(),
        "-p".to_owned(),
        port.to_string(),
    ]
}

/// The value for `rsync -e`: rsync runs the transport itself, so this is a
/// plain argv string (no shell, no quoting needed — every token is fixed).
pub fn rsync_transport(port: u16) -> String {
    format!("ssh {}", ssh_options(port).join(" "))
}

/// Attach the stored password to a process that will spawn `ssh` itself
/// (rsync). Returns false when no password is configured, so the caller can
/// decide whether ssh may prompt.
pub fn attach_password(command: &mut Command) -> Result<bool, String> {
    match password() {
        Some(pass) => {
            configure_askpass(command, &pass)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

fn resolve_host(
    mode: Mode,
    host: Option<String>,
    port: u16,
    allow_write: bool,
) -> Result<(String, Source), String> {
    if let Some(host) = host {
        return Ok((host, Source::Explicit));
    }

    let wifi = cached_wifi().map(|host| (host, Source::CachedWifi));

    // Default order: USB first, then the last known Wi-Fi address (a memoized
    // result of an earlier discovery/explicit connection), and only if both
    // fail do we scan the LAN below.
    let order = candidate_hosts(mode, wifi);

    for (host, source) in &order {
        if port_open(host, port) {
            return Ok((host.clone(), *source));
        }
    }

    // `--through=wifi` is not just a filter: if the cached address is dead,
    // use USB to enable the SSH-over-WLAN channel, read the current wlan0
    // address and retry. This writes to the tablet, so read-only callers
    // (`rmppp push --dry-run`) must not get here.
    if mode == Mode::Wifi {
        if !allow_write {
            return Err(
                "no Wi-Fi address reachable; read-only resolution will not enable SSH \
                 over Wi-Fi through USB (that writes to the tablet). Use --through=usb, \
                 or run `rmppp wifi --on` once"
                    .to_owned(),
            );
        }
        eprintln!("rmppp: no Wi-Fi address reachable; enabling SSH over Wi-Fi through USB…");
        if let Some(host) = enable_wifi_via_usb(port)? {
            eprintln!("rmppp: SSH over Wi-Fi is ready at {host}");
            return Ok((host, Source::Usb));
        }
    }

    // Nothing known answered. In auto mode, fall back to the LAN probe: a
    // fresh setup, or a DHCP lease change, should just work. The scan itself
    // is read-only (TCP connect + banner read), so it runs for read-only
    // callers too — but the result is untrusted, see confirm_lan_host.
    if mode == Mode::Auto {
        eprintln!("rmppp: no known host reachable; scanning the LAN for a Paper Pro…");
        let found = crate::sh::find::discover_scoped(
            Duration::from_millis(1500),
            Duration::from_millis(1000),
            true,
            true,
        );
        if let Some(probe) = found.iter().find(|probe| probe.is_paper_pro()) {
            let host = probe.addr.to_string();
            confirm_lan_host(&host)?;
            let _ = remember_wifi(&host);
            eprintln!("rmppp: found {host}");
            return Ok((host, Source::LanScan));
        }
    }

    let hint = match mode {
        Mode::Wifi => "no Wi-Fi address reachable, and USB (10.11.99.1) is not connected to enable it — plug in the cable, or run `rmppp wifi --on` while connected",
        Mode::Usb => "nothing answering on USB (10.11.99.1) — is the cable plugged in?",
        Mode::Auto => {
            "no tablet found on USB, in the Wi-Fi cache, or on the LAN — check the cable/Wi-Fi"
        }
    };
    Err(hint.to_owned())
}

/// The LAN scan only proves that *something* prints the Paper Pro pre-banner;
/// any host on the network can do that. Attaching the stored root password to
/// an unconfirmed host would hand it to whoever answered first, so a
/// scan-discovered host needs consent — once. The address is cached on
/// confirmation, so the next run treats it as known (`Source::CachedWifi`).
///
/// `RMPPP_TRUST_LAN=1` skips the question for scripted use.
fn confirm_lan_host(host: &str) -> Result<(), String> {
    let trusted = env::var("RMPPP_TRUST_LAN")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if trusted {
        return Ok(());
    }

    use std::io::IsTerminal as _;
    if !std::io::stdin().is_terminal() {
        return Err(format!(
            "host {host} was found by a LAN scan and is not a known host; \
             refusing to use it unattended — pass --host={host} explicitly, \
             or set RMPPP_TRUST_LAN=1 to trust scanned hosts"
        ));
    }

    eprintln!("rmppp: {host} was discovered by a LAN scan (not a known host).");
    eprintln!("rmppp: anything on this network can fake that banner and capture the SSH password.");
    eprint!("rmppp: use root@{host}? [y/N] ");
    let _ = std::io::Write::flush(&mut std::io::stderr());
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return Err(format!("cancelled: could not read an answer for {host}"));
    }
    match answer.trim() {
        "" | "n" | "N" | "no" | "no." => Err(format!("cancelled: not trusting {host}")),
        _ => Ok(()),
    }
}

/// Enable the tablet's SSH-over-WLAN channel the way the stock helper does:
/// write the marker and restart `dropbear-wlan.socket` (or call
/// `rm-ssh-over-wlan on`). This does **not** touch the Wi-Fi radio — the
/// tablet must already be on a network. Then print the wlan0 address.
const WIFI_ON: &str = r#"if command -v rm-ssh-over-wlan >/dev/null 2>&1; then
    rm-ssh-over-wlan on >/dev/null 2>&1 || true
else
    mkdir -p /data/internal
    touch /data/internal/rm_enable_ssh_wifi_marker
    systemctl restart dropbear-wlan.socket 2>/dev/null || true
fi
i=0
while [ "$i" -lt 10 ]; do
    ip=$(ip -4 addr show wlan0 2>/dev/null | sed -n 's/.*inet \([0-9.]*\)\/.*/\1/p' | head -n 1)
    if [ -n "$ip" ]; then echo "$ip"; exit 0; fi
    i=$((i + 1))
    sleep 0.5
done
echo "wlan0 has no IPv4 address; connect the tablet to a Wi-Fi network first" >&2
exit 1"#;

/// Disable the channel (`rm-ssh-over-wlan off`: remove the marker and stop
/// the socket), then report the socket state so a failure is visible.
const WIFI_OFF: &str = r#"if command -v rm-ssh-over-wlan >/dev/null 2>&1; then
    rm-ssh-over-wlan off >/dev/null 2>&1 || true
else
    rm -f /data/internal/rm_enable_ssh_wifi_marker
    systemctl stop dropbear-wlan.socket 2>/dev/null || true
fi
if systemctl is-active dropbear-wlan.socket >/dev/null 2>&1; then
    echo active
else
    echo off
fi"#;

/// If USB is connected, enable SSH over Wi-Fi and return the wlan0 address
/// once it answers. `Ok(None)` means USB is not available.
fn enable_wifi_via_usb(port: u16) -> Result<Option<String>, String> {
    if !port_open(USB, port) {
        return Ok(None);
    }

    let enabled = capture(USB, WIFI_ON)?;
    if enabled.code != 0 {
        return Err(format!(
            "could not enable SSH over Wi-Fi: {}",
            enabled.stderr.trim()
        ));
    }
    let Some(ip) = extract_ipv4(&enabled.stdout) else {
        return Err(
            "SSH over Wi-Fi is enabled, but the tablet has no wlan0 IPv4 address; \
             connect it to a Wi-Fi network first"
                .to_owned(),
        );
    };

    // dropbear-wlan.socket may need a moment to start listening.
    for _ in 0..4 {
        if port_open(&ip, port) {
            return Ok(Some(ip));
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    Err(format!(
        "SSH over Wi-Fi is enabled at {ip}, but ssh on {ip}:{port} does not answer; \
         is this computer on the same LAN?"
    ))
}

/// If USB is connected, disable SSH over Wi-Fi. `Ok(None)` means USB is not
/// available; the string is the socket state after the switch ("off" or
/// "active", the latter meaning the tablet did not stop it).
fn disable_wifi_via_usb(port: u16) -> Result<Option<String>, String> {
    if !port_open(USB, port) {
        return Ok(None);
    }

    let answer = capture(USB, WIFI_OFF)?;
    if answer.code != 0 {
        return Err(format!(
            "could not disable SSH over Wi-Fi: {}",
            answer.stderr.trim()
        ));
    }
    Ok(Some(answer.stdout.trim().to_owned()))
}

fn extract_ipv4(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|token| token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.'))
        .find(|token| !token.is_empty() && token.parse::<std::net::Ipv4Addr>().is_ok())
        .map(str::to_owned)
}

fn candidate_hosts(mode: Mode, wifi: Option<(String, Source)>) -> Vec<(String, Source)> {
    match mode {
        Mode::Usb => vec![(USB.to_owned(), Source::Usb)],
        Mode::Wifi => wifi.into_iter().collect(),
        Mode::Auto => match wifi {
            Some((wifi, source)) => vec![(USB.to_owned(), Source::Usb), (wifi, source)],
            None => vec![(USB.to_owned(), Source::Usb)],
        },
    }
}

fn port_open(host: &str, port: u16) -> bool {
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, PROBE_TIMEOUT).is_ok() {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// password + askpass
// ---------------------------------------------------------------------------

fn password() -> Option<String> {
    if let Ok(pass) = env::var("RMPPP_PASS") {
        if !pass.is_empty() {
            return Some(pass);
        }
    }

    let path = env::var_os("RMPPP_PASS_FILE")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".config/rmppp/ssh.pass")))?;
    let text = fs::read_to_string(&path).ok()?;
    #[cfg(unix)]
    {
        // The file is documented as 0600; a looser mode leaks the root
        // password to every local account, so say so instead of ignoring it.
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&path) {
            if meta.permissions().mode() & 0o077 != 0 {
                eprintln!(
                    "rmppp: {} is readable by other users; run: chmod 600 {}",
                    path.display(),
                    path.display()
                );
            }
        }
    }
    let pass = text.trim_end_matches(['\r', '\n']);
    if pass.is_empty() {
        None
    } else {
        Some(pass.to_owned())
    }
}

#[cfg(unix)]
fn configure_askpass(command: &mut Command, pass: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let dir = cache_dir().ok_or_else(|| "cannot determine the cache directory".to_owned())?;
    fs::create_dir_all(&dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    // Owner-only: the directory holds the askpass helper and the Wi-Fi cache.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
        .map_err(|err| format!("chmod {}: {err}", dir.display()))?;
    // Rewrite every time: a pre-existing helper (left by an older version or
    // planted by someone else) must never be executed as-is.
    let askpass = dir.join("askpass");
    fs::write(&askpass, "#!/bin/sh\nprintf '%s\\n' \"$RMPPP_PASS\"\n")
        .map_err(|err| format!("write {}: {err}", askpass.display()))?;
    fs::set_permissions(&askpass, fs::Permissions::from_mode(0o700))
        .map_err(|err| format!("chmod {}: {err}", askpass.display()))?;

    command
        .env("RMPPP_PASS", pass)
        .env("SSH_ASKPASS", &askpass)
        .env("SSH_ASKPASS_REQUIRE", "force");
    Ok(())
}

// On Windows there is no /bin/sh helper; let ssh prompt instead.
#[cfg(not(unix))]
fn configure_askpass(_command: &mut Command, _pass: &str) -> Result<(), String> {
    eprintln!("rmppp: automatic password is not implemented on this platform; ssh will prompt.");
    Ok(())
}

// ---------------------------------------------------------------------------
// cache
// ---------------------------------------------------------------------------

fn cache_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("XDG_CACHE_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("rmppp"));
        }
    }
    home_dir().map(|home| home.join(".cache/rmppp"))
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(PathBuf::from))
}

fn cached_wifi() -> Option<String> {
    let path = cache_dir()?.join("wifi_host");
    let host = fs::read_to_string(path).ok()?;
    let host = host.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_owned())
    }
}

fn remember_wifi(host: &str) -> Result<(), String> {
    let dir = cache_dir().ok_or_else(|| "cannot determine the cache directory".to_owned())?;
    fs::create_dir_all(&dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    fs::write(dir.join("wifi_host"), format!("{host}\n"))
        .map_err(|err| format!("write wifi cache: {err}"))
}

// ---------------------------------------------------------------------------
// exec
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn run_ssh(mut command: Command) -> Result<i32, String> {
    use std::os::unix::process::CommandExt;

    // Replaces this process, so signals and the TTY belong to ssh from here on.
    let err = command.exec();
    Err(format!("exec ssh: {err}"))
}

#[cfg(not(unix))]
fn run_ssh(mut command: Command) -> Result<i32, String> {
    let status = command.status().map_err(|err| format!("run ssh: {err}"))?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cached Wi-Fi candidate for `candidate_hosts`.
    fn wifi(host: &str) -> Option<(String, Source)> {
        Some((host.to_owned(), Source::CachedWifi))
    }

    fn hosts(items: &[(&str, Source)]) -> Vec<(String, Source)> {
        items
            .iter()
            .map(|(host, source)| ((*host).to_owned(), *source))
            .collect()
    }

    #[test]
    fn auto_mode_tries_usb_before_wifi() {
        let order = candidate_hosts(Mode::Auto, wifi("192.0.2.2"));
        assert_eq!(
            order,
            hosts(&[(USB, Source::Usb), ("192.0.2.2", Source::CachedWifi)])
        );
    }

    #[test]
    fn auto_mode_without_a_cached_wifi_is_usb_only() {
        assert_eq!(
            candidate_hosts(Mode::Auto, None),
            hosts(&[(USB, Source::Usb)])
        );
    }

    #[test]
    fn forced_modes_do_not_mix_hosts() {
        assert_eq!(
            candidate_hosts(Mode::Usb, wifi("192.0.2.2")),
            hosts(&[(USB, Source::Usb)])
        );
        assert_eq!(
            candidate_hosts(Mode::Wifi, wifi("192.0.2.2")),
            hosts(&[("192.0.2.2", Source::CachedWifi)])
        );
    }

    #[test]
    fn only_scan_results_are_untrusted() {
        // Everything a password may be attached to without a question.
        for source in [Source::Explicit, Source::Usb, Source::CachedWifi] {
            assert_ne!(source, Source::LanScan, "{source:?}");
        }
    }

    #[test]
    fn trust_lan_env_var_skips_the_confirmation() {
        // The gate itself reads stdin; only the env escape hatch is testable
        // without a TTY. Set + unset around the call.
        env::set_var("RMPPP_TRUST_LAN", "1");
        let result = confirm_lan_host("192.168.7.7");
        env::remove_var("RMPPP_TRUST_LAN");
        assert!(result.is_ok());
    }

    #[test]
    fn builds_ssh_argv_without_injecting_a_shell() {
        let argv = ssh_args("10.11.99.1", "root", 22, Some("echo hi"), false);
        assert!(argv.contains(&"root@10.11.99.1".to_owned()));
        assert_eq!(argv.last().map(String::as_str), Some("echo hi"));
        assert!(argv.windows(2).any(|w| w == ["-p", "22"]));
        assert!(!argv.contains(&"BatchMode=yes".to_owned()));

        // No `--sh`: the session stays interactive, with no command argument.
        let argv = ssh_args("10.11.99.1", "root", 22, None, false);
        assert_eq!(argv.last().map(String::as_str), Some("root@10.11.99.1"));

        // Captured commands fail fast instead of prompting on the TUI.
        let argv = ssh_args("10.11.99.1", "root", 22, Some("true"), true);
        assert!(argv.contains(&"BatchMode=yes".to_owned()));
        assert!(
            argv.iter().position(|arg| arg == "BatchMode=yes").unwrap()
                < argv
                    .iter()
                    .position(|arg| arg == "root@10.11.99.1")
                    .unwrap()
        );
    }
}
