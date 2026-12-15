//! `lan-scan` as the LAN scanner, with the built-in probe as a fallback.
//!
//! `lan-scan` is the shared scanner for this family of tools, so its output
//! is consumed here instead of duplicating the /24 sweep. Only passive
//! evidence is used: the pre-banner gate line and the SSH banner. A probe
//! result is still untrusted (see `confirm_lan_host` in `ssh.rs`).
//!
//! The JSONL schema is versioned (`"schema": 1`). An older lan-scan that does
//! not understand `--jsonl`/`--no-rules`, or output that cannot be parsed,
//! yields `None` so the caller can fall back to the built-in probe.

use crate::sh::find::Probe;
use std::collections::BTreeMap;
use std::env;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::process::Command;

/// Run `lan-scan` over the local /24s, USB excluded (the caller probes USB
/// directly). `None` means lan-scan is missing, too old, or failed.
pub fn discover() -> Option<Vec<Probe>> {
    let binary = env::var_os("RMPPP_LAN_SCAN")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("lan-scan"));

    let output = Command::new(binary)
        .args([
            "--ports",
            "22",
            "--timeout",
            "1500",
            "--jsonl",
            "--no-rules",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_findings(&text)
}

/// Parse lan-scan's JSONL, keeping only the SSH evidence this tool needs.
/// Every non-empty line must parse; `None` means the output is not the
/// documented schema.
fn parse_findings(text: &str) -> Option<Vec<Probe>> {
    let mut probes = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let fields = parse_object(line)?;
        if fields.get("schema")? != "1" {
            return None;
        }
        let addr: Ipv4Addr = fields.get("ip")?.parse().ok()?;
        probes.push(Probe {
            addr: IpAddr::V4(addr),
            gate: fields.get("evidence.gate").cloned(),
            banner: fields.get("evidence.banner").cloned(),
        });
    }
    Some(probes)
}

/// A tiny JSON object reader: values are flattened to dotted keys
/// (`evidence.gate`). Arrays and unknown types are skipped — lan-scan never
/// puts evidence in an array.
fn parse_object(text: &str) -> Option<BTreeMap<String, String>> {
    let mut reader = Reader {
        bytes: text.as_bytes(),
        pos: 0,
    };
    let mut fields = BTreeMap::new();
    reader.skip_ws();
    reader.object(&mut fields, "")?;
    Some(fields)
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos += 1;
        Some(byte)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        self.skip_ws();
        (self.bump()? == byte).then_some(())
    }

    fn object(&mut self, fields: &mut BTreeMap<String, String>, prefix: &str) -> Option<()> {
        self.expect(b'{')?;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Some(());
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.expect(b':')?;
            self.skip_ws();
            let path = if prefix.is_empty() {
                key
            } else {
                format!("{prefix}.{key}")
            };
            match self.peek()? {
                b'{' => self.object(fields, &path)?,
                b'[' => self.skip_value()?,
                b'"' => {
                    let value = self.string()?;
                    fields.insert(path, value);
                }
                _ => {
                    let value = self.scalar()?;
                    fields.insert(path, value);
                }
            }
            self.skip_ws();
            match self.bump()? {
                b',' => continue,
                b'}' => return Some(()),
                _ => return None,
            }
        }
    }

    fn scalar(&mut self) -> Option<String> {
        let start = self.pos;
        while let Some(byte) = self.peek() {
            if matches!(byte, b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                break;
            }
            self.pos += 1;
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        (!raw.is_empty()).then(|| raw.to_owned())
    }

    fn string(&mut self) -> Option<String> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            match self.bump()? {
                b'"' => return Some(out),
                b'\\' => match self.bump()? {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let mut code = 0u32;
                        for _ in 0..4 {
                            let digit = self.bump()?;
                            code = code * 16 + (digit as char).to_digit(16)?;
                        }
                        out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                    }
                    _ => return None,
                },
                byte => out.push(char::from(byte)),
            }
        }
    }

    fn skip_value(&mut self) -> Option<()> {
        let mut depth = 0usize;
        loop {
            match self.bump()? {
                b'[' | b'{' => depth += 1,
                b']' | b'}' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(());
                    }
                }
                b'"' => {
                    // Skip a string, honouring escapes.
                    loop {
                        match self.bump()? {
                            b'"' => break,
                            b'\\' => {
                                self.bump()?;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"schema": 1, "ip": "192.0.2.42", "port": 22, "kind": "rmppp-tablet", "detail": "unlocked · SSH-2.0-dropbear_2025.89", "rule": "rmppp", "label": "reMarkable Paper Pro", "confidence": "definitive", "evidence": {"gate": "unlocked", "banner": "SSH-2.0-dropbear_2025.89"}}"#;

    #[test]
    fn reads_the_gate_and_banner() {
        let probes = parse_findings(LINE).expect("schema 1");
        assert_eq!(probes.len(), 1);
        assert_eq!(probes[0].addr, IpAddr::V4(Ipv4Addr::new(192, 0, 2, 42)));
        assert_eq!(probes[0].gate.as_deref(), Some("unlocked"));
        assert_eq!(
            probes[0].banner.as_deref(),
            Some("SSH-2.0-dropbear_2025.89")
        );
    }

    #[test]
    fn an_empty_scan_is_not_a_failure() {
        assert_eq!(parse_findings("").map(|probes| probes.len()), Some(0));
        assert_eq!(parse_findings("\n  \n").map(|probes| probes.len()), Some(0));
    }

    #[test]
    fn older_unversioned_output_falls_back() {
        let line =
            r#"{"ip": "192.0.2.42", "port": 22, "kind": "ssh", "detail": "SSH-2.0-dropbear"}"#;
        assert!(parse_findings(line).is_none());
    }

    #[test]
    fn malformed_output_falls_back() {
        assert!(parse_findings(r#"{"schema": 1, "ip": "#).is_none());
        assert!(parse_findings(r#"{"schema": 1, "ip": "not-an-ip"}"#).is_none());
    }

    #[test]
    fn escaped_strings_are_decoded() {
        let line = r#"{"schema": 1, "ip": "192.0.2.42", "evidence": {"gate": "unlocked", "banner": "SSH-2.0-x\"y"}}"#;
        let probes = parse_findings(line).unwrap();
        assert_eq!(probes[0].banner.as_deref(), Some("SSH-2.0-x\"y"));
    }
}
