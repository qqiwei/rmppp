//! File operations behind `rmppp books`: copy one row to the other side and
//! delete a file on one side.

use super::model::{Direction, Kind, Library, Node, Side};
use crate::cli::Format;
use crate::sh;
use crate::web::http::is_guid;
use std::fs;
use std::path::PathBuf;

/// Copy one file from its current side to the other.  Folders are navigation
/// only and are never copied recursively.
pub fn copy(library: &mut Library, node: &Node, direction: Direction) -> Result<String, String> {
    if node.dir {
        return Err("folders are only for navigation; open one and copy a file".to_owned());
    }
    match direction {
        Direction::ToLocal => copy_to_local(library, node),
        Direction::ToDevice => copy_to_device(library, node),
    }
}

fn copy_to_local(library: &mut Library, node: &Node) -> Result<String, String> {
    let device = node
        .device
        .as_ref()
        .ok_or_else(|| format!("{} does not exist on the device", node.name()))?;
    let id = device
        .id
        .as_deref()
        .ok_or_else(|| format!("{} has no device ID", node.name()))?;

    let directory = library.local_path(&node.parent);
    fs::create_dir_all(&directory)
        .map_err(|err| format!("cannot create {}: {err}", directory.display()))?;
    let destination = destination_path(node, &directory);
    let bytes = library.client().download(id, Format::Pdf, &destination)?;
    Ok(format!(
        "downloaded {} ({} bytes) -> {}",
        device.label(),
        bytes,
        destination.display()
    ))
}

/// Where a device PDF lands locally: the paired PDF keeps its name; a paired
/// EPUB gets a PDF next to it (epub and PDF are different files).
fn destination_path(node: &Node, directory: &std::path::Path) -> PathBuf {
    match node.local.as_ref() {
        Some(local) if local.kind == Kind::Pdf => directory.join(&local.name),
        _ => directory.join(format!("{}.pdf", node.key)),
    }
}

fn copy_to_device(library: &mut Library, node: &Node) -> Result<String, String> {
    let local = node
        .local
        .as_ref()
        .ok_or_else(|| format!("{} does not exist locally", node.name()))?;
    let source = library.local_path(&node.parent).join(&local.name);
    let folder = library.ensure_device_folder(&node.parent)?;
    let uploaded = library.client().upload(&source, folder.as_deref())?;
    Ok(match uploaded.id {
        Some(id) => format!(
            "uploaded {} -> device {} (the PDF appears after conversion)",
            source.display(),
            id
        ),
        None => format!(
            "uploaded {} (not in the device listing yet; press r to refresh)",
            source.display()
        ),
    })
}

/// Delete one file on `side`.  Directories are refused: the view only offers
/// deletion for documents.
pub fn delete(library: &Library, node: &Node, side: Side) -> Result<String, String> {
    if node.dir {
        return Err("open the folder and delete a file instead".to_owned());
    }
    let item = node.item(side).ok_or_else(|| {
        format!(
            "{} does not exist on the {} side",
            node.name(),
            side.label()
        )
    })?;
    match side {
        Side::Local => {
            let path = library.local_path(&node.parent).join(&item.name);
            fs::remove_file(&path)
                .map_err(|err| format!("cannot delete {}: {err}", path.display()))?;
            Ok(format!("deleted {}", path.display()))
        }
        Side::Device => delete_device(library, item.id.as_deref(), &item.label()),
    }
}

fn delete_device(library: &Library, id: Option<&str>, name: &str) -> Result<String, String> {
    let id = id.ok_or_else(|| format!("{name} has no device ID"))?;
    if !is_guid(id) {
        return Err(format!("refusing to delete non-UUID device ID {id:?}"));
    }
    let host = crate::cli::ssh_host_from(&library.host);
    let remote = format!(
        "cd {} && rm -rf -- '{id}' '{id}'.* && systemctl restart xochitl && sleep 2 \
         && echo RMPPP_DELETE_OK",
        crate::mkdir::LIBRARY
    );
    let result = sh::capture(&host, &remote)?;
    if result.code == 0 && result.stdout.contains("RMPPP_DELETE_OK") {
        Ok(format!("deleted {name} ({id}) from the device"))
    } else {
        let detail = if result.stderr.trim().is_empty() {
            result.stdout.trim()
        } else {
            result.stderr.trim()
        };
        Err(format!("device delete failed ({}): {detail}", result.code))
    }
}
