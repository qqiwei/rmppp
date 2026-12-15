//! Lazy, paired view of the device library and a local root.
//!
//! The device is reached through the USB web interface one folder at a time;
//! nothing below a folder is fetched until the user expands it.  Both sides
//! are merged into one tree so a local `X.epub` and the device's converted
//! `X.pdf` occupy the same row.  Only PDF/EPUB files take part; folders are
//! shown but never compared.

use crate::cli::ssh_host_from;
use crate::sh;
use crate::web::http::is_guid;
use crate::web::http::Client;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Device,
    Local,
}

impl Side {
    pub fn label(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Local => "local",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Device => Self::Local,
            Self::Local => Self::Device,
        }
    }
}

/// Where a copy goes: the arrow points at the receiving side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    ToDevice,
    ToLocal,
}

impl Direction {
    pub fn arrow(self) -> &'static str {
        match self {
            Self::ToDevice => "←",
            Self::ToLocal => "→",
        }
    }

    pub fn target(self) -> Side {
        match self {
            Self::ToDevice => Side::Device,
            Self::ToLocal => Side::Local,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Epub,
    Dir,
}

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Epub => "epub",
            Self::Dir => "",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub name: String,
    pub kind: Kind,
    pub id: Option<String>,
    pub size: Option<u64>,
}

impl Item {
    pub fn stem(&self) -> &str {
        stem(&self.name)
    }

    /// Display name with an extension: device documents often omit `.pdf`
    /// from `VisibleName`, local files always have one.
    pub fn label(&self) -> String {
        match self.kind {
            Kind::Dir => format!("{}/", self.name),
            _ if extension_of(&self.name).is_some() => self.name.clone(),
            kind => format!("{}.{}", self.name, kind.extension()),
        }
    }
}

/// A merged row: the same stem on both sides, or a folder with the same name.
#[derive(Debug, Clone)]
pub struct Node {
    /// Relative directory that contains this row (empty at the root).
    pub parent: String,
    /// Path segment used for pairing files (stem, extension removed).
    pub key: String,
    /// Pairing key: directory name as-is, file stem lower-cased.
    pub match_key: String,
    pub dir: bool,
    pub device: Option<Item>,
    pub local: Option<Item>,
    pub expanded: bool,
    pub loaded: bool,
    pub children: Vec<Node>,
}

impl Node {
    pub fn rel(&self) -> String {
        join(&self.parent, &self.key)
    }

    pub fn item(&self, side: Side) -> Option<&Item> {
        match side {
            Side::Device => self.device.as_ref(),
            Side::Local => self.local.as_ref(),
        }
    }

    pub fn name(&self) -> String {
        self.device
            .as_ref()
            .or(self.local.as_ref())
            .map(Item::label)
            .unwrap_or_else(|| self.key.clone())
    }

    fn folder(parent: &str, item: Item) -> Self {
        Self {
            parent: parent.to_owned(),
            key: item.name.clone(),
            match_key: item.name.clone(),
            dir: true,
            device: None,
            local: None,
            expanded: false,
            loaded: false,
            children: Vec::new(),
        }
    }

    pub fn file(parent: &str, device: Option<Item>, local: Option<Item>) -> Self {
        let key = device
            .as_ref()
            .or(local.as_ref())
            .map(|item| item.stem().to_owned())
            .unwrap_or_default();
        let match_key = key.to_lowercase();
        Self {
            parent: parent.to_owned(),
            key,
            match_key,
            dir: false,
            device,
            local,
            expanded: false,
            loaded: true,
            children: Vec::new(),
        }
    }
}

pub struct Row {
    pub path: Vec<usize>,
    pub depth: usize,
}

pub struct Tree {
    pub root: Node,
}

#[derive(Debug, Clone)]
struct Cached<T> {
    at: Instant,
    value: T,
}

/// Directory listings keep their value for `ttl`; `0` means no reuse.
struct Cache<T> {
    ttl: Duration,
    entries: HashMap<String, Cached<T>>,
}

impl<T: Clone> Cache<T> {
    fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: HashMap::new(),
        }
    }

    fn get(&self, key: &str) -> Option<T> {
        if self.ttl.is_zero() {
            return None;
        }
        let entry = self.entries.get(key)?;
        if entry.at.elapsed() <= self.ttl {
            Some(entry.value.clone())
        } else {
            None
        }
    }

    fn put(&mut self, key: &str, value: T) {
        self.entries.insert(
            key.to_owned(),
            Cached {
                at: Instant::now(),
                value,
            },
        );
    }

    fn invalidate(&mut self, key: &str) {
        self.entries.remove(key);
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

pub struct Library {
    client: Client,
    pub root: PathBuf,
    pub host: String,
    device_prefix: String,
    device_root: Option<String>,
    device_ids: HashMap<String, String>,
    device_dirs: Cache<Vec<Item>>,
    local_dirs: Cache<Vec<Item>>,
    sizes: Cache<Option<u64>>,
}

impl Library {
    pub fn open(
        root: &Path,
        host: &str,
        device: Option<&str>,
        ttl: Duration,
    ) -> Result<Self, String> {
        let root = root
            .canonicalize()
            .map_err(|err| format!("cannot open {}: {err}", root.display()))?;
        if !root.is_dir() {
            return Err(format!("{} is not a directory", root.display()));
        }
        let mut library = Self {
            client: Client::new(host)?,
            root,
            host: host.to_owned(),
            device_prefix: device.unwrap_or("").to_owned(),
            device_root: None,
            device_ids: HashMap::new(),
            device_dirs: Cache::new(ttl),
            local_dirs: Cache::new(ttl),
            sizes: Cache::new(ttl),
        };
        library.device_root = library.resolve_device_root(&library.device_prefix.clone())?;
        Ok(library)
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn device_prefix(&self) -> &str {
        &self.device_prefix
    }

    /// Restrict the device side to `path` (defaults to the whole store).
    fn resolve_device_root(&mut self, path: &str) -> Result<Option<String>, String> {
        if path.is_empty() {
            return Ok(None);
        }
        let mut folder = None;
        let mut walked = String::new();
        for part in path.split('/') {
            let documents = self.client.list(folder.as_deref())?;
            let found = documents
                .iter()
                .find(|document| document.is_folder() && document.name == part)
                .ok_or_else(|| {
                    format!(
                        "no device folder {part:?} in {}",
                        if walked.is_empty() {
                            "the root".to_owned()
                        } else {
                            format!("{walked:?}")
                        }
                    )
                })?;
            folder = Some(found.id.clone());
            walked = join(&walked, part);
            self.device_ids.insert(walked.clone(), found.id.clone());
        }
        Ok(folder)
    }

    pub fn list(&mut self, side: Side, rel: &str) -> Result<Vec<Item>, String> {
        let cached = match side {
            Side::Device => self.device_dirs.get(rel),
            Side::Local => self.local_dirs.get(rel),
        };
        if let Some(items) = cached {
            return Ok(items);
        }
        let items = match side {
            Side::Device => self.list_device(rel)?,
            Side::Local => self.list_local(rel)?,
        };
        match side {
            Side::Device => self.device_dirs.put(rel, items.clone()),
            Side::Local => self.local_dirs.put(rel, items.clone()),
        }
        Ok(items)
    }

    fn list_device(&mut self, rel: &str) -> Result<Vec<Item>, String> {
        let folder = if rel.is_empty() {
            self.device_root.clone()
        } else {
            match self.device_ids.get(rel) {
                // A folder that only exists locally has no device id yet.
                None => return Ok(Vec::new()),
                Some(id) => Some(id.clone()),
            }
        };
        let documents = self.client.list(folder.as_deref())?;
        let mut items = Vec::new();
        for document in documents {
            if document.is_folder() {
                self.device_ids
                    .insert(join(rel, &document.name), document.id.clone());
                items.push(Item {
                    name: document.name,
                    kind: Kind::Dir,
                    id: Some(document.id),
                    size: None,
                });
            } else if let Some(kind) = kind_of(&document.name, document.file_type.as_deref()) {
                items.push(Item {
                    name: document.name,
                    kind,
                    id: Some(document.id),
                    size: None,
                });
            }
        }
        Ok(items)
    }

    fn list_local(&mut self, rel: &str) -> Result<Vec<Item>, String> {
        let directory = self.local_path(rel);
        if !directory.is_dir() {
            return Ok(Vec::new());
        }
        let entries = fs::read_dir(&directory)
            .map_err(|err| format!("cannot read {}: {err}", directory.display()))?;
        let mut items = Vec::new();
        for entry in entries {
            let entry =
                entry.map_err(|err| format!("cannot read {}: {err}", directory.display()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let metadata = entry
                .metadata()
                .map_err(|err| format!("cannot inspect {}: {err}", entry.path().display()))?;
            if metadata.is_dir() {
                items.push(Item {
                    name,
                    kind: Kind::Dir,
                    id: None,
                    size: None,
                });
            } else if metadata.is_file() {
                if let Some(kind) = kind_of(&name, None) {
                    items.push(Item {
                        name,
                        kind,
                        id: None,
                        size: Some(metadata.len()),
                    });
                }
            }
        }
        Ok(items)
    }

    pub fn local_path(&self, rel: &str) -> PathBuf {
        if rel.is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        }
    }

    /// Sizes of the device's stored PDF exports, read over SSH in one batch.
    /// The download endpoint re-exports on demand, and on this firmware any
    /// HEAD or range request blocks the single web worker, so the size comes
    /// from the `<uuid>.pdf` file that xochitl already keeps next to the UUID.
    fn device_sizes(&mut self, ids: &[String]) -> HashMap<String, u64> {
        let mut found = HashMap::new();
        let mut wanted = Vec::new();
        for id in ids {
            match self.sizes.get(id) {
                Some(Some(size)) => {
                    found.insert(id.clone(), size);
                }
                Some(None) => {}
                None => wanted.push(id.clone()),
            }
        }
        if wanted.is_empty() {
            return found;
        }
        let host = ssh_host_from(&self.host);
        let measured = read_sizes(&host, &wanted);
        for id in &wanted {
            let size = measured.get(id).copied();
            if let Some(size) = size {
                found.insert(id.clone(), size);
            }
            self.sizes.put(id, size);
        }
        found
    }

    pub fn invalidate(&mut self, rel: &str) {
        self.device_dirs.invalidate(rel);
        self.local_dirs.invalidate(rel);
    }

    /// A folder that was created after the parent row was merged (a local-only
    /// directory copied to the device) becomes visible without a full refresh.
    pub fn device_folder(&self, rel: &str) -> Option<Item> {
        if rel.is_empty() {
            return None;
        }
        let id = self.device_ids.get(rel)?.clone();
        let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
        Some(Item {
            name,
            kind: Kind::Dir,
            id: Some(id),
            size: None,
        })
    }

    pub fn clear_caches(&mut self) {
        self.device_dirs.clear();
        self.local_dirs.clear();
        self.sizes.clear();
    }

    /// Device folder ID for `rel`, creating the folder (SSH + xochitl restart)
    /// when only the local side exists.  `None` means the store root.
    pub fn ensure_device_folder(&mut self, rel: &str) -> Result<Option<String>, String> {
        if rel.is_empty() {
            return Ok(self.device_root.clone());
        }
        if let Some(id) = self.device_ids.get(rel) {
            return Ok(Some(id.clone()));
        }
        if let Some(entry) = self.client.find_entry(rel, true)? {
            self.device_ids
                .insert(rel.to_owned(), entry.document.id.clone());
            return Ok(Some(entry.document.id));
        }
        let ssh_host = Some(crate::cli::ssh_host_from(&self.host));
        crate::mkdir::ensure_path(&self.client, rel, ssh_host, false)?;
        let entry = self.client.resolve_entry(rel, true)?;
        self.device_ids
            .insert(rel.to_owned(), entry.document.id.clone());
        Ok(Some(entry.document.id))
    }
}

impl Tree {
    pub fn load(library: &mut Library) -> Result<Self, String> {
        let device = library.list(Side::Device, "")?;
        let local = library.list(Side::Local, "")?;
        let mut root = Node {
            parent: String::new(),
            key: String::new(),
            match_key: String::new(),
            dir: true,
            device: None,
            local: None,
            expanded: true,
            loaded: true,
            children: merge("", device, local, &[]),
        };
        annotate_sizes(library, &mut root.children);
        Ok(Self { root })
    }

    pub fn node_at(&self, path: &[usize]) -> Option<&Node> {
        let mut node = &self.root;
        for index in path {
            node = node.children.get(*index)?;
        }
        Some(node)
    }

    fn node_at_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        let mut node = &mut self.root;
        for index in path {
            node = node.children.get_mut(*index)?;
        }
        Some(node)
    }

    pub fn find_path(&self, rel: &str) -> Option<Vec<usize>> {
        fn walk(node: &Node, rel: &str, path: &mut Vec<usize>) -> bool {
            for (index, child) in node.children.iter().enumerate() {
                path.push(index);
                if child.dir && child.rel() == rel {
                    return true;
                }
                if walk(child, rel, path) {
                    return true;
                }
                path.pop();
            }
            false
        }
        if rel.is_empty() {
            return Some(Vec::new());
        }
        let mut path = Vec::new();
        if walk(&self.root, rel, &mut path) {
            Some(path)
        } else {
            None
        }
    }

    /// Expand a folder, loading its children lazily first (or from a fresh
    /// cache).  A second call with the node already expanded collapses it.
    pub fn toggle(&mut self, library: &mut Library, path: &[usize]) -> Result<(), String> {
        let Some(node) = self.node_at_mut(path) else {
            return Ok(());
        };
        if !node.dir {
            return Ok(());
        }
        if node.expanded {
            node.expanded = false;
            // Re-expanding consults the folder cache: a fresh entry is reused,
            // an expired one is fetched again.
            node.loaded = false;
            return Ok(());
        }
        node.expanded = true;
        if node.loaded {
            return Ok(());
        }
        if let Err(err) = load_children(library, node) {
            node.expanded = false;
            return Err(err);
        }
        Ok(())
    }

    pub fn expand(&mut self, library: &mut Library, path: &[usize]) -> Result<(), String> {
        let Some(node) = self.node_at_mut(path) else {
            return Ok(());
        };
        if !node.dir {
            return Ok(());
        }
        node.expanded = true;
        if node.loaded {
            return Ok(());
        }
        if let Err(err) = load_children(library, node) {
            node.expanded = false;
            return Err(err);
        }
        Ok(())
    }

    pub fn expand_all(
        &mut self,
        library: &mut Library,
        rels: &HashSet<String>,
    ) -> Result<(), String> {
        let mut wanted: Vec<&String> = rels.iter().collect();
        wanted.sort_by_key(|rel| rel.matches('/').count());
        for rel in wanted {
            if let Some(path) = self.find_path(rel) {
                self.expand(library, &path)?;
            }
        }
        Ok(())
    }

    pub fn expanded_dirs(&self) -> HashSet<String> {
        let mut found = HashSet::new();
        fn walk(node: &Node, found: &mut HashSet<String>) {
            for child in &node.children {
                if child.dir && child.expanded {
                    found.insert(child.rel());
                    walk(child, found);
                }
            }
        }
        walk(&self.root, &mut found);
        found
    }

    /// Forget one side of a row after a confirmed delete, without asking the
    /// device again: xochitl is restarted by a device delete, so an immediate
    /// listing would only race the reboot.
    pub fn drop_item(&mut self, side: Side, rel: &str) {
        let parent_rel = rel.rsplit_once('/').map(|(parent, _)| parent).unwrap_or("");
        let Some(path) = self.find_path(parent_rel) else {
            return;
        };
        let Some(parent) = self.node_at_mut(&path) else {
            return;
        };
        let Some(index) = parent.children.iter().position(|child| child.rel() == rel) else {
            return;
        };
        let child = &mut parent.children[index];
        match side {
            Side::Device => child.device = None,
            Side::Local => child.local = None,
        }
        if child.device.is_none() && child.local.is_none() {
            parent.children.remove(index);
        }
    }

    /// Reload one folder after a copy or delete, keeping expansion deeper in
    /// the subtree and replacing this folder's cached comparison data.
    pub fn reload(&mut self, library: &mut Library, rel: &str) -> Result<(), String> {
        let Some(path) = self.find_path(rel) else {
            return Ok(());
        };
        library.invalidate(rel);
        let Some(node) = self.node_at_mut(&path) else {
            return Ok(());
        };
        if node.loaded {
            load_children(library, node)?;
        }
        Ok(())
    }
}

fn load_children(library: &mut Library, node: &mut Node) -> Result<(), String> {
    let rel = node.rel();
    let device = library.list(Side::Device, &rel)?;
    let local = library.list(Side::Local, &rel)?;
    if node.device.is_none() {
        node.device = library.device_folder(&rel);
    }
    node.children = merge(&rel, device, local, &node.children);
    node.loaded = true;
    annotate_sizes(library, &mut node.children);
    Ok(())
}

fn annotate_sizes(library: &mut Library, nodes: &mut [Node]) {
    let ids: Vec<String> = nodes
        .iter()
        .filter_map(|node| {
            let (device, local) = (node.device.as_ref()?, node.local.as_ref()?);
            if device.kind != Kind::Pdf || local.kind != Kind::Pdf || device.size.is_some() {
                return None;
            }
            device.id.clone()
        })
        .collect();
    if ids.is_empty() {
        return;
    }
    let sizes = library.device_sizes(&ids);
    for node in nodes {
        let (Some(device), Some(local)) = (node.device.as_mut(), node.local.as_ref()) else {
            continue;
        };
        if device.kind != Kind::Pdf || local.kind != Kind::Pdf || device.size.is_some() {
            continue;
        }
        if let Some(size) = device.id.as_deref().and_then(|id| sizes.get(id)) {
            device.size = Some(*size);
        }
    }
}

/// Read `<uuid>.pdf` sizes on the device in one SSH round trip.  A failure
/// leaves the sizes unknown: the arrow is a hint, never a requirement.
fn read_sizes(host: &str, ids: &[String]) -> HashMap<String, u64> {
    let script = size_script(ids);
    match sh::capture(host, &script) {
        Ok(captured) if captured.code == 0 => parse_sizes(&captured.stdout),
        _ => HashMap::new(),
    }
}

fn size_script(ids: &[String]) -> String {
    let mut script = format!("cd {} || exit 1; ", crate::mkdir::LIBRARY);
    for id in ids {
        if !is_guid(id) {
            continue;
        }
        script.push_str(&format!(
            "if [ -f '{id}.pdf' ]; then printf '%s %s\\n' '{id}' \"$(stat -c %s '{id}.pdf')\"; fi; "
        ));
    }
    script
}

fn parse_sizes(stdout: &str) -> HashMap<String, u64> {
    stdout
        .lines()
        .filter_map(|line| {
            let (id, size) = line.split_once(' ')?;
            Some((id.to_owned(), size.trim().parse().ok()?))
        })
        .collect()
}

/// Merge one folder from both sides.  Folders pair by name; documents pair by
/// stem, so `X.epub` (local) meets the device's converted `X.pdf`.
pub fn merge(parent: &str, device: Vec<Item>, local: Vec<Item>, previous: &[Node]) -> Vec<Node> {
    let mut merged: BTreeMap<(bool, String), (Option<Item>, Option<Item>)> = BTreeMap::new();
    for item in device {
        let key = pair_key(&item);
        set_side(&mut merged.entry(key).or_default().0, item);
    }
    for item in local {
        let key = pair_key(&item);
        set_side(&mut merged.entry(key).or_default().1, item);
    }

    let old: HashMap<(bool, String), &Node> = previous
        .iter()
        .map(|node| ((node.dir, node.match_key.clone()), node))
        .collect();

    let mut nodes: Vec<Node> = merged
        .into_iter()
        .map(|((dir, match_key), (device, local))| {
            let mut node = if dir {
                let item = device.clone().or(local.clone()).unwrap();
                let mut node = Node::folder(parent, item);
                node.device = device;
                node.local = local;
                node
            } else {
                Node::file(parent, device, local)
            };
            node.match_key = match_key.clone();
            if let Some(previous) = old.get(&(dir, match_key)) {
                node.expanded = previous.expanded;
                node.loaded = previous.loaded;
                node.children = previous.children.clone();
            }
            node
        })
        .collect();

    nodes.sort_by(|left, right| {
        right
            .dir
            .cmp(&left.dir)
            .then_with(|| left.name().to_lowercase().cmp(&right.name().to_lowercase()))
    });
    nodes
}

fn pair_key(item: &Item) -> (bool, String) {
    match item.kind {
        Kind::Dir => (true, item.name.clone()),
        _ => (false, item.stem().to_lowercase()),
    }
}

/// One row per stem and side: when both `X.pdf` and `X.epub` exist, the PDF
/// is the one paired with the device; the EPUB stays on disk untouched.
fn set_side(slot: &mut Option<Item>, item: Item) {
    match slot {
        Some(existing) if existing.kind == Kind::Pdf => {}
        _ => *slot = Some(item),
    }
}

/// Compare PDFs only: the larger file is treated as the newer source, so the
/// arrow points at the side that would receive it.  EPUB↔PDF rows are paired
/// but not compared — their sizes are not comparable.
pub fn suggestion(node: &Node) -> Option<Direction> {
    let device = node.device.as_ref()?;
    let local = node.local.as_ref()?;
    if device.kind != Kind::Pdf || local.kind != Kind::Pdf {
        return None;
    }
    let device_size = device.size?;
    let local_size = local.size?;
    if device_size == local_size {
        None
    } else if device_size > local_size {
        Some(Direction::ToLocal)
    } else {
        Some(Direction::ToDevice)
    }
}

pub fn rows(root: &Node) -> Vec<Row> {
    fn walk(node: &Node, depth: usize, path: &mut Vec<usize>, rows: &mut Vec<Row>) {
        for (index, child) in node.children.iter().enumerate() {
            path.push(index);
            rows.push(Row {
                path: path.clone(),
                depth,
            });
            if child.dir && child.expanded {
                walk(child, depth + 1, path, rows);
            }
            path.pop();
        }
    }
    let mut rows = Vec::new();
    walk(root, 0, &mut Vec::new(), &mut rows);
    rows
}

pub fn kind_of(name: &str, file_type: Option<&str>) -> Option<Kind> {
    match file_type.map(str::to_ascii_lowercase).as_deref() {
        Some("pdf") => return Some(Kind::Pdf),
        Some("epub") => return Some(Kind::Epub),
        _ => {}
    }
    match extension_of(name).as_deref() {
        Some("pdf") => Some(Kind::Pdf),
        Some("epub") => Some(Kind::Epub),
        _ => None,
    }
}

pub fn extension_of(name: &str) -> Option<String> {
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .filter(|extension| extension == "pdf" || extension == "epub")
}

pub fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, extension))
            if extension.eq_ignore_ascii_case("pdf") || extension.eq_ignore_ascii_case("epub") =>
        {
            stem
        }
        _ => name,
    }
}

pub fn join(parent: &str, name: &str) -> String {
    match (parent.is_empty(), name.is_empty()) {
        (true, _) => name.to_owned(),
        (_, true) => parent.to_owned(),
        _ => format!("{parent}/{name}"),
    }
}

pub fn human_size(size: u64) -> String {
    const UNITS: [&str; 4] = ["B", "K", "M", "G"];
    let mut value = size as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{size}B")
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: Kind, size: Option<u64>) -> Item {
        Item {
            name: name.to_owned(),
            kind,
            id: Some(format!("id-{name}")),
            size,
        }
    }

    fn local_item(name: &str, kind: Kind, size: u64) -> Item {
        Item {
            name: name.to_owned(),
            kind,
            id: None,
            size: Some(size),
        }
    }

    fn suggestion_for(device_size: u64, local_size: u64) -> Option<Direction> {
        let node = Node::file(
            "",
            Some(item("Book.pdf", Kind::Pdf, Some(device_size))),
            Some(local_item("Book.pdf", Kind::Pdf, local_size)),
        );
        suggestion(&node)
    }

    #[test]
    fn stems_and_extensions_ignore_case() {
        assert_eq!(stem("Book.PDF"), "Book");
        assert_eq!(stem("Book.epub"), "Book");
        assert_eq!(stem("Book"), "Book");
        assert_eq!(stem("Book.txt"), "Book.txt");
        assert_eq!(extension_of("Book.EPUB").as_deref(), Some("epub"));
        assert_eq!(extension_of("Book.txt"), None);
        assert_eq!(kind_of("Book", Some("pdf")), Some(Kind::Pdf));
        assert_eq!(kind_of("Book.epub", None), Some(Kind::Epub));
        assert_eq!(kind_of("Book.txt", None), None);
    }

    #[test]
    fn epub_pairs_with_the_device_pdf() {
        let nodes = merge(
            "",
            vec![
                item("Book", Kind::Pdf, None),
                item("Folder", Kind::Dir, None),
            ],
            vec![
                local_item("Book.epub", Kind::Epub, 10),
                local_item("Other.epub", Kind::Epub, 10),
                local_item("Folder", Kind::Dir, 0),
            ],
            &[],
        );
        assert_eq!(nodes.len(), 3);
        assert!(nodes[0].dir, "folders are listed first");
        assert_eq!(nodes[0].key, "Folder");
        let book = nodes
            .iter()
            .find(|node| node.key == "Book")
            .expect("the epub is paired with the device pdf");
        assert_eq!(book.device.as_ref().unwrap().kind, Kind::Pdf);
        assert_eq!(book.local.as_ref().unwrap().kind, Kind::Epub);
        let other = nodes.iter().find(|node| node.key == "Other").unwrap();
        assert!(other.device.is_none());
    }

    #[test]
    fn only_pdf_pairs_get_a_size_suggestion() {
        assert_eq!(suggestion_for(200, 100), Some(Direction::ToLocal));
        assert_eq!(suggestion_for(100, 200), Some(Direction::ToDevice));
        assert_eq!(suggestion_for(100, 100), None);
        let node = Node::file(
            "",
            Some(item("Book", Kind::Pdf, Some(200))),
            Some(local_item("Book.epub", Kind::Epub, 100)),
        );
        assert_eq!(suggestion(&node), None);
    }

    #[test]
    fn rows_follow_expansion_and_depth() {
        let mut folder = Node::folder("", item("Folder", Kind::Dir, None));
        folder.expanded = true;
        folder.loaded = true;
        folder.children = vec![Node::file(
            "Folder",
            Some(item("Book", Kind::Pdf, None)),
            None,
        )];
        let root = Node {
            parent: String::new(),
            key: String::new(),
            match_key: String::new(),
            dir: true,
            device: None,
            local: None,
            expanded: true,
            loaded: true,
            children: vec![folder],
        };
        let visible = rows(&root);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].depth, 0);
        assert_eq!(visible[1].depth, 1);
        assert_eq!(root.children[0].rel(), "Folder");
    }

    #[test]
    fn cache_respects_ttl_and_invalidation() {
        let mut cache = Cache::new(Duration::from_secs(30));
        cache.put("a", vec![1]);
        assert_eq!(cache.get("a"), Some(vec![1]));
        cache.invalidate("a");
        assert_eq!(cache.get("a"), None);

        let mut instant = Cache::new(Duration::ZERO);
        instant.put("a", 1);
        assert_eq!(instant.get("a"), None);
    }

    #[test]
    fn labels_get_an_extension_when_the_device_omits_it() {
        assert_eq!(item("Book", Kind::Pdf, None).label(), "Book.pdf");
        assert_eq!(item("Book.pdf", Kind::Pdf, None).label(), "Book.pdf");
        assert_eq!(item("Folder", Kind::Dir, None).label(), "Folder/");
    }

    #[test]
    fn drop_item_removes_one_side_and_prunes_empty_rows() {
        let mut root = Node::folder(
            "",
            Item {
                name: String::new(),
                kind: Kind::Dir,
                id: None,
                size: None,
            },
        );
        root.children = vec![
            Node::file(
                "",
                Some(item("Book.pdf", Kind::Pdf, None)),
                Some(local_item("Book.pdf", Kind::Pdf, 1)),
            ),
            Node::file("", Some(item("Only.pdf", Kind::Pdf, None)), None),
        ];
        let mut tree = Tree { root };

        tree.drop_item(Side::Device, "Book");
        assert!(tree.root.children[0].device.is_none());
        assert!(tree.root.children[0].local.is_some());

        tree.drop_item(Side::Device, "Only");
        assert_eq!(tree.root.children.len(), 1);
    }

    #[test]
    fn sizes_are_short_and_stable() {
        assert_eq!(human_size(900), "900B");
        assert_eq!(human_size(2048), "2.0K");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0M");
    }

    #[test]
    fn ssh_size_lines_are_parsed_and_bad_lines_ignored() {
        let parsed = parse_sizes(
            "0f386ed6-709b-4375-90e4-521e1857ec96 37227229\n\
             second 12\n\
             broken\n\
             third not-a-number\n",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed["0f386ed6-709b-4375-90e4-521e1857ec96"], 37_227_229);
        assert_eq!(parsed["second"], 12);
        assert!(parse_sizes("").is_empty());
    }

    #[test]
    fn size_script_only_quotes_device_ids() {
        let ids = vec![
            "0f386ed6-709b-4375-90e4-521e1857ec96".to_owned(),
            "Books/七杀简史".to_owned(),
            "x'; rm -rf /".to_owned(),
        ];
        let script = size_script(&ids);
        assert!(script.starts_with("cd "));
        assert!(script.contains("0f386ed6-709b-4375-90e4-521e1857ec96.pdf"));
        assert!(!script.contains("rm -rf"));
        assert!(!script.contains("七杀"));
        assert_eq!(script.matches("stat -c %s").count(), 1);
    }
}
