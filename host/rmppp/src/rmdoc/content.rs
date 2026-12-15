//! Reading an `.rmdoc` archive: document metadata, content page list and the
//! per-page `.rm` files.  Mirrors `rmdocs.parse` / `rmdocs.io` for the single
//! document archives the tablet produces.

use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageVersion {
    V3,
    V5,
    V6,
}

#[derive(Debug, Clone)]
pub struct RmdocPage {
    /// Index into the background PDF pages (`redir.value`), if any.
    pub bg_index: Option<usize>,
    /// Raw `.rm` bytes; `None` when the page has no page file (e.g. deleted).
    pub rm: Option<Vec<u8>>,
    pub version: Option<PageVersion>,
}

#[derive(Debug, Clone)]
pub struct RmdocDocument {
    /// Background PDF bytes, if the document has one.
    pub pdf: Option<Vec<u8>>,
    pub pages: Vec<RmdocPage>,
}

const UUID_LEN: usize = 36;

fn uuid_prefix(name: &str) -> Option<&str> {
    let bytes = name.as_bytes();
    if bytes.len() < UUID_LEN {
        return None;
    }
    let head = &name[..UUID_LEN];
    let mut chars = head.chars().enumerate();
    for (index, character) in chars.by_ref() {
        let ok = match index {
            8 | 13 | 18 | 23 => character == '-',
            _ => character.is_ascii_alphanumeric(),
        };
        if !ok {
            return None;
        }
    }
    Some(head)
}

fn read_entry<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<Option<Vec<u8>>, String> {
    match archive.by_name(name) {
        Ok(mut file) => {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .map_err(|err| format!("cannot read {name}: {err}"))?;
            Ok(Some(bytes))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(err) => Err(format!("cannot open {name}: {err}")),
    }
}

fn page_version(bytes: &[u8]) -> Option<PageVersion> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(48)]);
    if text.starts_with("reMarkable .lines file, version=6") {
        Some(PageVersion::V6)
    } else if text.starts_with("reMarkable .lines file, version=5") {
        Some(PageVersion::V5)
    } else if text.starts_with("reMarkable .lines file, version=3") {
        Some(PageVersion::V3)
    } else {
        None
    }
}

fn json_number(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_u64().map(|v| v as i64))
}

fn parse_pages<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    uuid: &str,
    content: &Value,
) -> Result<Vec<RmdocPage>, String> {
    let format_version = content
        .get("formatVersion")
        .and_then(json_number)
        .ok_or_else(|| "content has no formatVersion".to_owned())?;
    let mut pages = Vec::new();
    if format_version == 1 {
        let page_ids = content
            .get("pages")
            .and_then(Value::as_array)
            .ok_or_else(|| "content has no pages".to_owned())?;
        let redirects = content
            .get("redirectionPageMap")
            .and_then(Value::as_array)
            .ok_or_else(|| "content has no redirectionPageMap".to_owned())?;
        for (index, page_id) in page_ids.iter().enumerate() {
            let Some(id) = page_id.as_str() else {
                continue;
            };
            let bg_index = redirects
                .get(index)
                .and_then(json_number)
                .and_then(|value| usize::try_from(value).ok());
            let rm = read_entry(archive, &format!("{uuid}/{id}.rm"))?;
            let version = rm.as_deref().and_then(page_version);
            pages.push(RmdocPage {
                bg_index,
                rm,
                version,
            });
        }
    } else if format_version == 2 {
        let page_list = content
            .get("cPages")
            .and_then(|c_pages| c_pages.get("pages"))
            .and_then(Value::as_array)
            .ok_or_else(|| "content has no cPages.pages".to_owned())?;
        for page in page_list {
            let Some(id) = page.get("id").and_then(Value::as_str) else {
                return Err("a cPages entry has no id".to_owned());
            };
            let bg_index = page
                .get("redir")
                .and_then(|redir| redir.get("value"))
                .and_then(json_number)
                .and_then(|value| usize::try_from(value).ok());
            let rm = read_entry(archive, &format!("{uuid}/{id}.rm"))?;
            let version = rm.as_deref().and_then(page_version);
            pages.push(RmdocPage {
                bg_index,
                rm,
                version,
            });
        }
    } else {
        return Err(format!(
            "unsupported content formatVersion {format_version}"
        ));
    }
    Ok(pages)
}

fn read_documents<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<Vec<RmdocDocument>, String> {
    let mut uuids: Vec<String> = Vec::new();
    let mut seen = HashMap::new();
    for index in 0..archive.len() {
        let name = {
            let entry = archive
                .by_index(index)
                .map_err(|err| format!("cannot list archive: {err}"))?;
            entry
                .name()
                .map_err(|err| format!("cannot list archive: {err}"))?
                .into_owned()
        };
        if let Some(uuid) = uuid_prefix(&name) {
            if !seen.contains_key(uuid) {
                seen.insert(uuid.to_owned(), ());
                uuids.push(uuid.to_owned());
            }
        }
    }
    uuids.sort();

    let mut documents = Vec::new();
    for uuid in uuids {
        let metadata_names = format!("{uuid}.metadata");
        let Some(metadata_bytes) = read_entry(archive, &metadata_names)? else {
            continue;
        };
        let metadata: Value = serde_json::from_slice(&metadata_bytes)
            .map_err(|err| format!("invalid metadata for {uuid}: {err}"))?;
        let kind = metadata.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "DocumentType" {
            continue;
        }
        let content_name = format!("{uuid}.content");
        let Some(content_bytes) = read_entry(archive, &content_name)? else {
            continue;
        };
        let content: Value = serde_json::from_slice(&content_bytes)
            .map_err(|err| format!("invalid content for {uuid}: {err}"))?;
        let pages = parse_pages(archive, &uuid, &content)?;
        let pdf = read_entry(archive, &format!("{uuid}.pdf"))?;
        documents.push(RmdocDocument { pdf, pages });
    }
    Ok(documents)
}

/// Read every document inside an rmdoc file.
pub fn read_file(path: &Path) -> Result<Vec<RmdocDocument>, String> {
    let file = File::open(path).map_err(|err| format!("cannot open {}: {err}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|err| format!("{} is not a readable rmdoc: {err}", path.display()))?;
    read_documents(&mut archive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_prefixes_match_archive_entry_names() {
        assert_eq!(
            uuid_prefix("0f386ed6-709b-4375-90e4-521e1857ec96.metadata"),
            Some("0f386ed6-709b-4375-90e4-521e1857ec96")
        );
        assert_eq!(
            uuid_prefix("0f386ed6-709b-4375-90e4-521e1857ec96/abc.rm"),
            Some("0f386ed6-709b-4375-90e4-521e1857ec96")
        );
        assert_eq!(uuid_prefix("readme.txt"), None);
        assert_eq!(uuid_prefix("0f386ed6_709b_4375_90e4_521e1857ec96"), None);
    }

    #[test]
    fn page_versions_come_from_the_rm_header() {
        assert_eq!(
            page_version(b"reMarkable .lines file, version=6          \n"),
            Some(PageVersion::V6)
        );
        assert_eq!(
            page_version(b"reMarkable .lines file, version=5          \n"),
            Some(PageVersion::V5)
        );
        assert_eq!(page_version(b"not a page"), None);
    }
}
