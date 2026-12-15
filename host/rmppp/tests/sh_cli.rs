//! End-to-end checks for `rmppp`'s CLI contract.

use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    run_with(args, &[])
}

fn run_with(args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rmppp"));
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("the rmppp binary must run")
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn help_lists_the_verbs() {
    let out = run(&["help"]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    for verb in [
        "sh", "push", "wifi", "list", "upload", "download", "mkdir", "books", "version", "help",
    ] {
        assert!(stdout.contains(verb), "missing {verb:?} in:\n{stdout}");
    }
}

#[test]
fn version_and_help_options_work() {
    let out = run(&["--version"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains(env!("CARGO_PKG_VERSION")));

    let out = run(&["--help"]);
    assert!(out.status.success());
}

#[test]
fn sh_rejects_unknown_flags_before_connecting() {
    let out = run(&["sh", "--bogus"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unknown flag"), "{}", stderr(&out));
}

#[test]
fn sh_scan_rejects_an_unknown_value() {
    let out = run(&["sh", "--scan=maybe"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("rmppp or all"), "{}", stderr(&out));
}

#[test]
fn push_requires_two_paths() {
    let out = run(&["push", "./only-source"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("push needs a local path"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn push_rejects_a_missing_local_path_before_touching_the_network() {
    let out = run(&["push", "/nonexistent/rmppp-test", "/home/root/x/"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("no such file or directory"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn push_rejects_unknown_flags() {
    let out = run(&["push", "./a", "/b", "--force"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unknown flag"), "{}", stderr(&out));
}

#[test]
fn through_and_host_are_alternatives() {
    let out = run(&["push", "./a", "/b", "--through=usb", "--host=10.11.99.1"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("alternatives"), "{}", stderr(&out));
}

#[test]
fn wifi_requires_on_or_off() {
    let out = run(&["wifi"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--on or --off"), "{}", stderr(&out));

    let out = run(&["wifi", "--maybe"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--on or --off"), "{}", stderr(&out));
}

#[cfg(unix)]
#[test]
fn scan_consumes_lan_scan_jsonl_when_it_is_available() {
    use std::os::unix::fs::PermissionsExt;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rmppp-lan-scan-{stamp}"));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("lan-scan");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' '{\"schema\": 1, \"ip\": \"10.11.99.7\", \"port\": 22, \"kind\": \"ssh\", \"detail\": \"unlocked · SSH-2.0-dropbear\", \"evidence\": {\"gate\": \"unlocked\", \"banner\": \"SSH-2.0-dropbear\"}}'\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let out = run_with(
        &["sh", "--scan", "--through=wifi"],
        &[("RMPPP_LAN_SCAN", script.to_str().unwrap())],
    );
    let _ = std::fs::remove_dir_all(&dir);

    assert!(out.status.success(), "stderr:\n{}", stderr(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("10.11.99.7"), "stdout:\n{stdout}");
    assert!(stdout.contains("unlocked"), "stdout:\n{stdout}");
}
