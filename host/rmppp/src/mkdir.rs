//! Create folders in the xochitl store.
//!
//! The USB web interface has no mkdir endpoint, so this writes the same small
//! objects `xochitl` uses for a folder (`<uuid>.metadata` of type
//! `CollectionType`, an empty `.content` and a `.local` with
//! `contentFormatVersion: 2`).  The script runs over SSH (via `rmppp sh`'s
//! transport) and restarts `xochitl` once so the new folders are indexed.

use crate::sh::{self, Mode};
use crate::web::http::{self, Client};
use serde_json::json;
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) const LIBRARY: &str = "/home/root/.local/share/remarkable/xochitl";
const POLL_TIMEOUT: Duration = Duration::from_secs(30);

/// Ensure every component of `target` exists.  Returns the paths that were
/// created (empty when the folder already existed).
pub fn ensure_path(
    http: &Client,
    target: &str,
    ssh_host: Option<String>,
    dry_run: bool,
) -> Result<Vec<String>, String> {
    ensure_paths(http, &[target.to_owned()], ssh_host, dry_run)
}

/// Ensure all `targets` (and their ancestors) exist.  All missing folders are
/// written in one SSH round, so uploading a directory tree restarts `xochitl`
/// once instead of once per file.
pub fn ensure_paths(
    http: &Client,
    targets: &[String],
    ssh_host: Option<String>,
    dry_run: bool,
) -> Result<Vec<String>, String> {
    let entries = http.tree()?;
    let existing: HashMap<String, String> = entries
        .iter()
        .filter(|entry| entry.document.is_folder())
        .map(|entry| (entry.path.clone(), entry.document.id.clone()))
        .collect();

    let mut missing: Vec<String> = targets
        .iter()
        .flat_map(|target| missing_prefixes(&http::normalize_target(target), &existing))
        .collect();
    missing.sort_by_key(|path| (path.matches('/').count(), path.clone()));
    missing.dedup();

    if missing.is_empty() {
        return Ok(Vec::new());
    }
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    if dry_run {
        return Ok(missing);
    }

    let host = sh::resolve_target(Mode::Auto, ssh_host)?;
    let mut created: HashMap<String, String> = HashMap::new();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| format!("cannot read the clock: {err}"))?
        .as_millis()
        .to_string();

    let mut script = String::from("#!/bin/sh\nset -e\n");
    script.push_str(&format!("cd '{LIBRARY}'\n"));
    for path in &missing {
        let parent = path
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("");
        let parent_id = existing
            .get(parent)
            .or_else(|| created.get(parent))
            .cloned()
            .unwrap_or_default();
        let id = uuid::Uuid::new_v4().to_string();
        let name = path.rsplit_once('/').map(|(_, name)| name).unwrap_or(path);
        let metadata = json!({
            "createdTime": stamp,
            "lastModified": stamp,
            "lastOpened": "0",
            "lastOpenedPage": 0,
            "new": false,
            "parent": parent_id,
            "pinned": false,
            "source": "",
            "type": "CollectionType",
            "visibleName": name,
        });
        script.push_str(&format!("cat > {id}.metadata <<'RMPPP_META_EOF'\n"));
        script.push_str(
            &serde_json::to_string_pretty(&metadata)
                .map_err(|err| format!("cannot encode folder metadata: {err}"))?,
        );
        script.push_str("\nRMPPP_META_EOF\n");
        script.push_str(&format!("printf '{{}}' > {id}.content\n"));
        script.push_str(&format!(
            "printf '{{\\n    \"contentFormatVersion\": 2\\n}}\\n' > {id}.local\n"
        ));
        created.insert(path.clone(), id);
    }
    script.push_str("echo RMPPP_MKDIR_OK\n");

    let remote = format!(
        "cat > /tmp/rmppp-mkdir.sh <<'RMPPP_SCRIPT_EOF'\n{script}RMPPP_SCRIPT_EOF\n\
         systemctl stop xochitl || true\n\
         status=0\nsh /tmp/rmppp-mkdir.sh || status=$?\n\
         systemctl start xochitl || true\nsleep 3\nsystemctl is-active xochitl\nexit $status"
    );
    let result = sh::capture(&host, &remote)?;
    if result.code != 0 {
        let detail = if result.stderr.trim().is_empty() {
            result.stdout.trim().to_owned()
        } else {
            result.stderr.trim().to_owned()
        };
        return Err(format!("creating folders over SSH failed: {detail}"));
    }
    if !result.stdout.contains("RMPPP_MKDIR_OK") && !result.stdout.trim().eq("active") {
        return Err(format!(
            "folder script did not report success: {}",
            result.stdout.trim()
        ));
    }

    let deadline = std::time::Instant::now() + POLL_TIMEOUT;
    loop {
        let refreshed = http.tree()?;
        let now: HashMap<&str, &str> = refreshed
            .iter()
            .filter(|entry| entry.document.is_folder())
            .map(|entry| (entry.path.as_str(), entry.document.id.as_str()))
            .collect();
        if missing.iter().all(|path| now.contains_key(path.as_str())) {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "folders were written but did not appear in the listing: {}",
                missing.join(", ")
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    }

    Ok(missing)
}

fn missing_prefixes(target: &str, existing: &HashMap<String, String>) -> Vec<String> {
    let parts: Vec<&str> = target.split('/').filter(|part| !part.is_empty()).collect();
    let mut missing = Vec::new();
    for depth in 1..=parts.len() {
        let prefix = parts[..depth].join("/");
        if !existing.contains_key(&prefix) {
            missing.push(prefix);
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_prefixes_follow_the_path() {
        let mut existing = HashMap::new();
        existing.insert("Books".to_owned(), "id-books".to_owned());
        assert_eq!(
            missing_prefixes("Books/2026/七杀", &existing),
            vec!["Books/2026".to_owned(), "Books/2026/七杀".to_owned()]
        );
        assert!(missing_prefixes("Books", &existing).is_empty());
    }
}
