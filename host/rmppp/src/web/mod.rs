//! `rmppp list`, `rmppp upload`, `rmppp download`, `rmppp mkdir`.

pub(crate) mod http;

use crate::cli::{ssh_host_from, Format, Sort};
use crate::mkdir;
use crate::web::http::{compare_documents, Client, Document, Entry};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub fn list(
    target: Option<&str>,
    host: &str,
    json: bool,
    recursive: bool,
    sort: Sort,
) -> Result<(), String> {
    let client = Client::new(host)?;
    let entry = match target {
        None => None,
        Some(target) => Some(resolve_target(&client, target)?),
    };
    let folder = match &entry {
        None => None,
        Some(entry) => {
            if !entry.document.is_folder() {
                return Err(format!("{target:?} is a document, not a folder"));
            }
            Some(entry.document.id.clone())
        }
    };

    if json {
        let body = if recursive {
            client.list_raw_all(folder.as_deref(), sort)?
        } else {
            sort_json(&client.list_raw(folder.as_deref())?, sort)?
        };
        print_stdout(&body)?;
        if !body.ends_with(b"\n") {
            print_stdout(b"\n")?;
        }
        return Ok(());
    }

    if let Some(entry) = &entry {
        if !entry.document.is_folder() {
            say(format_args!(
                "{:<36}  {:<16}  {:<16}  {}",
                "ID", "TYPE", "MODIFIED", "NAME"
            ));
            print_document(&entry.document, 0);
            return Ok(());
        }
    }

    let base = entry.map(|entry| entry.path).unwrap_or_default();
    if recursive {
        let entries = client.tree()?;
        if !entries.iter().any(|entry| parent_path(&entry.path) == base) {
            say(format_args!("(empty)"));
            return Ok(());
        }
        say(format_args!(
            "{:<36}  {:<16}  {:<16}  {}",
            "ID", "TYPE", "MODIFIED", "NAME"
        ));
        print_tree(&entries, &base, 0, sort);
        return Ok(());
    }

    let mut documents = client.list(folder.as_deref())?;
    documents.sort_by(|left, right| compare_documents(left, right, sort));
    if documents.is_empty() {
        say(format_args!("(empty)"));
        return Ok(());
    }
    say(format_args!(
        "{:<36}  {:<16}  {:<16}  {}",
        "ID", "TYPE", "MODIFIED", "NAME"
    ));
    for document in &documents {
        print_document(document, 0);
    }
    Ok(())
}

pub fn upload(local: &Path, target: Option<&str>, host: &str) -> Result<(), String> {
    let client = Client::new(host)?;
    let ssh_host = Some(ssh_host_from(host));

    if local.is_file() {
        let folder = ensure_folder(&client, target, &ssh_host)?;
        return upload_one(&client, local, folder.as_deref());
    }
    if !local.is_dir() {
        return Err(format!("{} is not a file or directory", local.display()));
    }

    let base = base_folder(&client, target, &ssh_host)?;
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    walk(local, "", &mut dirs, &mut files)?;

    let mut wanted: Vec<String> = dirs
        .iter()
        .map(|relative| join_device(&base, relative))
        .filter(|path| !path.is_empty())
        .collect();
    wanted.sort();
    wanted.dedup();

    let created = mkdir::ensure_paths(&client, &wanted, ssh_host, false)?;
    if !created.is_empty() {
        say(format_args!("created folder(s): {}", created.join(", ")));
    }

    let entries = client.tree()?;
    let folders: HashMap<String, String> = entries
        .iter()
        .filter(|entry| entry.document.is_folder())
        .map(|entry| (entry.path.clone(), entry.document.id.clone()))
        .collect();

    let mut uploaded = 0;
    for (path, relative) in files {
        let parent = join_device(&base, parent_of(&relative));
        let folder = if parent.is_empty() {
            None
        } else {
            Some(
                folders
                    .get(&parent)
                    .ok_or_else(|| format!("folder {parent:?} did not appear after creation"))?
                    .clone(),
            )
        };
        upload_one(&client, &path, folder.as_deref())?;
        uploaded += 1;
    }
    if uploaded == 0 {
        say(format_args!(
            "no .pdf or .epub files under {}",
            local.display()
        ));
    }
    Ok(())
}

pub fn download(
    target: &str,
    local: Option<&Path>,
    format: Format,
    host: &str,
) -> Result<(), String> {
    let client = Client::new(host)?;
    let normalized = http::normalize_target(target);
    let entry = if normalized.is_empty() {
        None
    } else {
        Some(resolve_target(&client, target)?)
    };

    match entry {
        Some(entry) if !entry.document.is_folder() => {
            let destination = document_destination(local, &entry.document.name, format);
            let bytes = client.download(&entry.document.id, format, &destination)?;
            say(format_args!(
                "downloaded {} ({bytes} bytes, {})",
                destination.display(),
                format.endpoint()
            ));
            Ok(())
        }
        folder => {
            let folder_path = folder.map(|entry| entry.path).unwrap_or_default();
            let base = match local {
                None => PathBuf::from("."),
                Some(path) if path.is_dir() => path.to_path_buf(),
                Some(path) if path.extension().is_none() => {
                    fs::create_dir_all(path)
                        .map_err(|err| format!("cannot create {}: {err}", path.display()))?;
                    path.to_path_buf()
                }
                Some(_) => {
                    return Err(format!(
                        "{:?} is a file; a folder download needs a local directory",
                        local.unwrap().display()
                    ))
                }
            };
            let entries = client.tree()?;
            let documents: Vec<Entry> = entries
                .into_iter()
                .filter(|entry| {
                    !entry.document.is_folder()
                        && (folder_path.is_empty()
                            || entry.path == folder_path
                            || entry.path.starts_with(&format!("{folder_path}/")))
                })
                .collect();
            for entry in documents {
                let relative = strip_prefix(&entry.path, &folder_path);
                let mut destination = base.clone();
                if let Some(parent) = Path::new(&relative).parent() {
                    destination.push(parent);
                }
                destination.push(safe_file_name(&entry.document.name, format));
                let bytes = client.download(&entry.document.id, format, &destination)?;
                say(format_args!(
                    "downloaded {} ({bytes} bytes, {})",
                    destination.display(),
                    format.endpoint()
                ));
            }
            Ok(())
        }
    }
}

pub fn mkdir(target: &str, host: Option<&str>, dry_run: bool) -> Result<(), String> {
    let web_host = host
        .map(normalize_host)
        .unwrap_or_else(|| crate::cli::DEFAULT_HOST.to_owned());
    let client = Client::new(&web_host)?;
    let ssh_host = host.map(|host| ssh_host_from(&normalize_host(host)));
    let target = http::normalize_target(target);
    if target.is_empty() {
        return Err("mkdir needs a folder path below the root".to_owned());
    }
    let created = mkdir::ensure_path(&client, &target, ssh_host, dry_run)?;
    if created.is_empty() {
        say(format_args!("already exists: {target}"));
    } else if dry_run {
        say(format_args!("would create: {}", created.join(", ")));
    } else {
        let entries = client.tree()?;
        for path in &created {
            if let Some(entry) = entries
                .iter()
                .find(|entry| entry.document.is_folder() && &entry.path == path)
            {
                say(format_args!("created {path} ({})", entry.document.id));
            } else {
                say(format_args!("created {path}"));
            }
        }
    }
    Ok(())
}

fn resolve_target(client: &Client, target: &str) -> Result<Entry, String> {
    if http::is_guid(target) {
        client
            .entry_by_id(target)?
            .ok_or_else(|| format!("no document or folder with ID {target}"))
    } else {
        client.resolve_any(target)
    }
}

fn ensure_folder(
    client: &Client,
    target: Option<&str>,
    ssh_host: &Option<String>,
) -> Result<Option<String>, String> {
    let Some(target) = target else {
        return Ok(None);
    };
    let target = http::normalize_target(target);
    if target.is_empty() {
        return Ok(None);
    }
    if http::is_guid(&target) {
        let entry = client
            .entry_by_id(&target)?
            .ok_or_else(|| format!("no document or folder with ID {target}"))?;
        if !entry.document.is_folder() {
            return Err(format!("{target} is a document, not a folder"));
        }
        return Ok(Some(entry.document.id));
    }
    if let Some(entry) = client.find_entry(&target, true)? {
        return Ok(Some(entry.document.id));
    }
    let created = mkdir::ensure_path(client, &target, ssh_host.clone(), false)?;
    if !created.is_empty() {
        say(format_args!("created folder(s): {}", created.join(", ")));
    }
    let entry = client.resolve_entry(&target, true)?;
    Ok(Some(entry.document.id))
}

fn base_folder(
    client: &Client,
    target: Option<&str>,
    ssh_host: &Option<String>,
) -> Result<String, String> {
    let Some(target) = target else {
        return Ok(String::new());
    };
    let target = http::normalize_target(target);
    if target.is_empty() {
        return Ok(String::new());
    }
    if http::is_guid(&target) {
        let entry = client
            .entry_by_id(&target)?
            .ok_or_else(|| format!("no document or folder with ID {target}"))?;
        if !entry.document.is_folder() {
            return Err(format!("{target} is a document, not a folder"));
        }
        return Ok(entry.path);
    }
    if let Some(entry) = client.find_entry(&target, true)? {
        return Ok(entry.path);
    }
    let created = mkdir::ensure_path(client, &target, ssh_host.clone(), false)?;
    if !created.is_empty() {
        say(format_args!("created folder(s): {}", created.join(", ")));
    }
    Ok(target)
}

fn upload_one(client: &Client, path: &Path, folder: Option<&str>) -> Result<(), String> {
    let uploaded = client.upload(path, folder)?;
    match uploaded.id {
        Some(id) => say(format_args!("uploaded {} -> {id}", path.display())),
        None => say(format_args!(
            "uploaded {} (not in the listing yet; run `rmppp list`)",
            path.display()
        )),
    }
    Ok(())
}

fn walk(
    root: &Path,
    relative: &str,
    dirs: &mut Vec<String>,
    files: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    dirs.push(relative.to_owned());
    let mut children: Vec<fs::DirEntry> = fs::read_dir(root)
        .map_err(|err| format!("cannot read {}: {err}", root.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| format!("cannot read {}: {err}", root.display()))?;
    children.sort_by_key(|entry| entry.file_name());
    for child in children {
        let path = child.path();
        let name = child.file_name().to_string_lossy().into_owned();
        let child_relative = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        let kind = child
            .file_type()
            .map_err(|err| format!("cannot inspect {}: {err}", path.display()))?;
        if kind.is_dir() {
            walk(&path, &child_relative, dirs, files)?;
        } else if kind.is_file() {
            if is_document(&path) {
                files.push((path, child_relative));
            } else {
                say(format_args!(
                    "skipping {} (only .pdf and .epub are uploaded)",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn is_document(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("pdf") | Some("epub")
    )
}

fn join_device(base: &str, relative: &str) -> String {
    match (base.is_empty(), relative.is_empty()) {
        (true, _) => relative.to_owned(),
        (_, true) => base.to_owned(),
        _ => format!("{base}/{relative}"),
    }
}

fn parent_of(relative: &str) -> &str {
    relative
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("")
}

fn parent_path(path: &str) -> &str {
    path.rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("")
}

fn print_tree(entries: &[Entry], parent: &str, depth: usize, sort: Sort) {
    let mut children: Vec<&Entry> = entries
        .iter()
        .filter(|entry| parent_path(&entry.path) == parent)
        .collect();
    children.sort_by(|left, right| compare_documents(&left.document, &right.document, sort));
    for entry in children {
        print_entry(entry, depth);
        if entry.document.is_folder() {
            print_tree(entries, &entry.path, depth + 1, sort);
        }
    }
}

fn sort_json(body: &[u8], sort: Sort) -> Result<Vec<u8>, String> {
    let mut values: Vec<Value> =
        serde_json::from_slice(body).map_err(|err| format!("invalid document list: {err}"))?;
    values.sort_by(
        |left, right| match (http::document(left), http::document(right)) {
            (Some(left), Some(right)) => compare_documents(&left, &right, sort),
            _ => Ordering::Equal,
        },
    );
    serde_json::to_vec(&values).map_err(|err| format!("cannot encode the document list: {err}"))
}

fn strip_prefix<'a>(path: &'a str, prefix: &str) -> &'a str {
    if prefix.is_empty() {
        return path;
    }
    path.strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
}

fn print_entry(entry: &Entry, depth: usize) {
    print_document(&entry.document, depth);
}

fn print_document(document: &Document, depth: usize) {
    let indent = "  ".repeat(depth);
    let slash = if document.is_folder() { "/" } else { "" };
    say(format_args!(
        "{:<36}  {:<16}  {:<16}  {}{}{}",
        document.id,
        document.kind,
        format_modified(document.modified),
        indent,
        document.name,
        slash
    ));
}

fn format_modified(milliseconds: Option<i64>) -> String {
    milliseconds
        .and_then(DateTime::<Utc>::from_timestamp_millis)
        .map(|date| {
            date.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "-".to_owned())
}

fn document_destination(local: Option<&Path>, name: &str, format: Format) -> PathBuf {
    match local {
        None => PathBuf::from(safe_file_name(name, format)),
        Some(path) if path.is_dir() => path.join(safe_file_name(name, format)),
        Some(path) => path.to_path_buf(),
    }
}

fn safe_file_name(name: &str, format: Format) -> String {
    let mut cleaned = String::with_capacity(name.len());
    for character in name.chars() {
        if character == '/' || character == '\\' || character == ':' || character.is_control() {
            cleaned.push('_');
        } else {
            cleaned.push(character);
        }
    }
    let cleaned =
        cleaned.trim_matches(|character: char| character == '.' || character.is_whitespace());
    let stem = if cleaned.is_empty() {
        "document"
    } else {
        cleaned
    };
    let extension = format.extension();
    if stem.to_lowercase().ends_with(&format!(".{extension}")) {
        stem.to_owned()
    } else {
        format!("{stem}.{extension}")
    }
}

fn normalize_host(host: &str) -> String {
    let host = host.trim();
    if host.starts_with("http://") || host.starts_with("https://") {
        host.to_owned()
    } else {
        format!("http://{host}")
    }
}

fn say(arguments: std::fmt::Arguments<'_>) {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    if let Err(err) = writeln!(stdout, "{arguments}") {
        if err.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        eprintln!("rmppp: cannot write to stdout: {err}");
        std::process::exit(1);
    }
}

fn print_stdout(bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(bytes) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(format!("cannot write to stdout: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_file_names_add_one_extension_and_clean_separators() {
        assert_eq!(safe_file_name("七杀简史", Format::Pdf), "七杀简史.pdf");
        assert_eq!(safe_file_name("Books/论文", Format::Pdf), "Books_论文.pdf");
        assert_eq!(safe_file_name("already.pdf", Format::Pdf), "already.pdf");
        assert_eq!(safe_file_name("   ", Format::Pdf), "document.pdf");
    }

    #[test]
    fn device_paths_join_and_strip() {
        assert_eq!(join_device("", "Books"), "Books");
        assert_eq!(join_device("Books", ""), "Books");
        assert_eq!(join_device("Books", "2026/七杀"), "Books/2026/七杀");
        assert_eq!(strip_prefix("Books/2026/七杀", "Books"), "2026/七杀");
        assert_eq!(strip_prefix("Books/七杀", "Books"), "七杀");
        assert_eq!(parent_of("2026/七杀"), "2026");
    }
}
