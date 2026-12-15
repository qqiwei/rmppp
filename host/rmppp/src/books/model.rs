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
use std::io::{Read, Seek, SeekFrom};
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
    Rmdoc,
    Dir,
}

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Epub => "epub",
            Self::Rmdoc => "rmdoc",
            Self::Dir => "",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub name: String,
    pub kind: Kind,
    pub id: Option<String>,
    /// What this side contributes to the comparison: a PDF size, or the
    /// payload bytes of an rmdoc bundle.  The stored PDF size for a device
    /// document, regardless of its `.rm` annotations.
    pub size: Option<u64>,
    /// The device document has `.rm` ink layers.
    pub annotated: bool,
    /// Device only: `size` plus the `.rm` bytes, i.e. the rmdoc payload.
    pub bundle: Option<u64>,
}

/// What the device stores for one document: the imported PDF and the ink
/// layers, as read by one SSH `stat` batch.  No web export involved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub pdf: u64,
    pub rm_count: u64,
    pub rm_bytes: u64,
}

impl DeviceInfo {
    /// The size of the document as an rmdoc bundle: PDF plus all `.rm` ink.
    pub fn bundle(self) -> u64 {
        self.pdf + self.rm_bytes
    }

    pub fn annotated(self) -> bool {
        self.rm_count > 0
    }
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
    /// The local compare item: the PDF/EPUB, or the rmdoc when the device
    /// document is annotated and a local bundle exists.
    pub local: Option<Item>,
    /// Local `.rmdoc` waiting to be chosen as the compare item.
    pub local_rmdoc: Option<Item>,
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
            .or(self.local_rmdoc.as_ref())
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
            local_rmdoc: None,
            expanded: false,
            loaded: false,
            children: Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn file(parent: &str, device: Option<Item>, local: Option<Item>) -> Self {
        Self::file_with(parent, device, local, None)
    }

    pub fn file_with(
        parent: &str,
        device: Option<Item>,
        local: Option<Item>,
        rmdoc: Option<Item>,
    ) -> Self {
        let key = device
            .as_ref()
            .or(local.as_ref())
            .or(rmdoc.as_ref())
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
            local_rmdoc: rmdoc,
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
    sizes: Cache<Option<DeviceInfo>>,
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
                    annotated: false,
                    bundle: None,
                });
            } else if let Some(kind) = kind_of(&document.name, document.file_type.as_deref()) {
                items.push(Item {
                    name: document.name,
                    kind,
                    id: Some(document.id),
                    size: None,
                    annotated: false,
                    bundle: None,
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
                    annotated: false,
                    bundle: None,
                });
            } else if metadata.is_file() {
                // The annotated rendering of an rmdoc is a sidecar next to the
                // original and the bundle; showing it would duplicate the row.
                if is_sidecar(&name) {
                    continue;
                }
                if let Some(kind) = kind_of(&name, None) {
                    let (size, annotated) = match kind {
                        Kind::Rmdoc => match rmdoc_index(&entry.path()) {
                            Some(index) => (Some(index.payload), index.annotated),
                            None => (Some(metadata.len()), false),
                        },
                        _ => (Some(metadata.len()), false),
                    };
                    items.push(Item {
                        name,
                        kind,
                        id: None,
                        size,
                        annotated,
                        bundle: None,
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

    /// Sizes and annotation counts for device documents, read over SSH in one
    /// batch.  The download endpoint re-exports on demand, and on this
    /// firmware any HEAD or range request blocks the single web worker, so the
    /// numbers come from the `<uuid>.pdf` and `<uuid>/*.rm` files that
    /// xochitl already stores.
    fn device_info(&mut self, ids: &[String]) -> HashMap<String, DeviceInfo> {
        let mut found = HashMap::new();
        let mut wanted = Vec::new();
        for id in ids {
            match self.sizes.get(id) {
                Some(Some(info)) => {
                    found.insert(id.clone(), info);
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
            let info = measured.get(id).copied();
            if let Some(info) = info {
                found.insert(id.clone(), info);
            }
            self.sizes.put(id, info);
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
            annotated: false,
            bundle: None,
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
            local_rmdoc: None,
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
            if node.dir {
                return None;
            }
            node.device.as_ref()?.id.clone()
        })
        .collect();
    let info = if ids.is_empty() {
        HashMap::new()
    } else {
        library.device_info(&ids)
    };
    for node in nodes {
        if let Some(device) = node.device.as_mut() {
            if let Some(info) = device.id.as_deref().and_then(|id| info.get(id)) {
                device.annotated = info.annotated();
                device.bundle = Some(info.bundle());
                device.size = Some(info.pdf);
            }
        }
        select_compare_item(node);
    }
}

/// Choose the local compare item.  An annotated device document is compared
/// against its local `.rmdoc` bundle, so the size column and arrow refer to
/// the same bytes (PDF plus ink); everything else compares PDFs.
fn select_compare_item(node: &mut Node) {
    let annotated = node.device.as_ref().is_some_and(|device| device.annotated);
    if annotated {
        if let Some(rmdoc) = node.local_rmdoc.take() {
            if let Some(bundle) = node.device.as_ref().and_then(|device| device.bundle) {
                node.local = Some(rmdoc);
                if let Some(device) = node.device.as_mut() {
                    device.size = Some(bundle);
                }
            }
        }
        return;
    }
    if node.device.is_none() && node.local.is_none() {
        node.local = node.local_rmdoc.take();
    }
}

/// Generated sidecars are never comparison rows of their own.
fn is_sidecar(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".annotated.pdf")
}

/// Read `<uuid>.pdf` sizes on the device in one SSH round trip.  A failure
/// leaves the sizes unknown: the arrow is a hint, never a requirement.
fn read_sizes(host: &str, ids: &[String]) -> HashMap<String, DeviceInfo> {
    // Dropbear drops the connection when the remote command gets too long, so
    // a big folder is split into several small SSH batches.
    const CHUNK: usize = 80;
    let mut found = HashMap::new();
    for chunk in ids.chunks(CHUNK) {
        let script = size_script(chunk);
        if let Ok(captured) = sh::capture(host, &script) {
            if captured.code == 0 {
                found.extend(parse_sizes(&captured.stdout));
            }
        }
    }
    found
}

fn size_script(ids: &[String]) -> String {
    let mut quoted = String::new();
    for id in ids {
        if !is_guid(id) {
            continue;
        }
        quoted.push_str(&format!(" '{id}'"));
    }
    format!(
        "cd {} || exit 1; for i in{quoted}; do \
         if [ -f \"$i.pdf\" ]; then \
         rmn=$(ls \"$i\"/*.rm 2>/dev/null | wc -l); \
         rmb=$(cat \"$i\"/*.rm 2>/dev/null | wc -c); \
         printf '%s %s %s %s\\n' \"$i\" \"$(stat -c %s \"$i.pdf\")\" \"$rmn\" \"$rmb\"; \
         fi; done",
        crate::mkdir::LIBRARY
    )
}

fn parse_sizes(stdout: &str) -> HashMap<String, DeviceInfo> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let id = fields.next()?;
            let pdf = fields.next()?.parse().ok()?;
            let rm_count = fields.next()?.parse().ok()?;
            let rm_bytes = fields.next()?.parse().ok()?;
            Some((
                id.to_owned(),
                DeviceInfo {
                    pdf,
                    rm_count,
                    rm_bytes,
                },
            ))
        })
        .collect()
}

/// Merge one folder from both sides.  Folders pair by name; documents pair by
/// stem, so `X.epub` (local) meets the device's converted `X.pdf`.
pub fn merge(parent: &str, device: Vec<Item>, local: Vec<Item>, previous: &[Node]) -> Vec<Node> {
    #[derive(Default)]
    struct Slot {
        device: Option<Item>,
        local: Option<Item>,
        rmdoc: Option<Item>,
    }

    let mut merged: BTreeMap<(bool, String), Slot> = BTreeMap::new();
    for item in device {
        let key = pair_key(&item);
        let slot = merged.entry(key).or_default();
        set_side(&mut slot.device, item);
    }
    for item in local {
        let key = pair_key(&item);
        let slot = merged.entry(key).or_default();
        if item.kind == Kind::Rmdoc {
            // One bundle per stem; the PDF/EPUB stays the usual local side.
            if slot.rmdoc.is_none() {
                slot.rmdoc = Some(item);
            }
        } else {
            set_side(&mut slot.local, item);
        }
    }

    let old: HashMap<(bool, String), &Node> = previous
        .iter()
        .map(|node| ((node.dir, node.match_key.clone()), node))
        .collect();

    let mut nodes: Vec<Node> = merged
        .into_iter()
        .map(|((dir, match_key), slot)| {
            let mut node = if dir {
                let item = slot
                    .device
                    .clone()
                    .or(slot.local.clone())
                    .or(slot.rmdoc.clone())
                    .unwrap();
                let mut node = Node::folder(parent, item);
                node.device = slot.device;
                node.local = slot.local;
                node
            } else {
                Node::file_with(parent, slot.device, slot.local, slot.rmdoc)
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

/// Compare like with like: unannotated PDFs by size, and annotated documents
/// by the rmdoc payload (PDF plus ink) against the local bundle.  The larger
/// side is treated as the source, so the arrow points at the receiver.
/// EPUB↔PDF rows are paired but not compared — their sizes are not comparable.
pub fn suggestion(node: &Node) -> Option<Direction> {
    let device = node.device.as_ref()?;
    let local = node.local.as_ref()?;
    let comparable = match (device.annotated, local.kind) {
        (true, Kind::Rmdoc) => true,
        (false, Kind::Pdf) => device.kind == Kind::Pdf,
        _ => false,
    };
    if !comparable {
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
        Some("rmdoc") => Some(Kind::Rmdoc),
        _ => None,
    }
}

pub fn extension_of(name: &str) -> Option<String> {
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .filter(|extension| extension == "pdf" || extension == "epub" || extension == "rmdoc")
}

pub fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, extension))
            if extension.eq_ignore_ascii_case("pdf")
                || extension.eq_ignore_ascii_case("epub")
                || extension.eq_ignore_ascii_case("rmdoc") =>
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

/// What an rmdoc zip holds for comparison: the uncompressed payload of its
/// PDF and `.rm` entries, whether it has ink, and the PDF entry name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RmdocIndex {
    pub payload: u64,
    pub annotated: bool,
    pub pdf_entry: Option<String>,
}

pub fn rmdoc_index(path: &Path) -> Option<RmdocIndex> {
    let mut file = fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    if length < 22 {
        return None;
    }
    let tail_length = length.min(65_557);
    let mut tail = vec![0u8; tail_length as usize];
    file.seek(SeekFrom::Start(length - tail_length)).ok()?;
    file.read_exact(&mut tail).ok()?;

    let eocd = find_eocd(&tail)?;
    let entries = le_u16(&tail, eocd + 10)?;
    if entries == u16::MAX {
        return None; // zip64: not produced by xochitl for documents
    }
    let dir_size = le_u32(&tail, eocd + 12)?;
    let dir_offset = le_u32(&tail, eocd + 16)?;
    let mut dir = vec![0u8; dir_size as usize];
    file.seek(SeekFrom::Start(dir_offset as u64)).ok()?;
    file.read_exact(&mut dir).ok()?;
    zip_index_from_dir(&dir, entries)
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    (0..=bytes.len().saturating_sub(22))
        .rev()
        .find(|offset| le_u32(bytes, *offset) == Some(0x0605_4b50))
}

fn le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Walk a zip central directory.  Only the PDF and `.rm` payloads matter:
/// metadata and page data describe the same pages on both sides and would
/// skew the comparison with timestamps.
fn zip_index_from_dir(dir: &[u8], entries: u16) -> Option<RmdocIndex> {
    let mut pos = 0usize;
    let mut payload = 0u64;
    let mut annotated = false;
    let mut pdf_entry: Option<String> = None;
    for _ in 0..entries {
        if le_u32(dir, pos)? != 0x0201_4b50 {
            return None;
        }
        let uncompressed = le_u32(dir, pos + 24)? as u64;
        let name_len = le_u16(dir, pos + 28)? as usize;
        let extra_len = le_u16(dir, pos + 30)? as usize;
        let comment_len = le_u16(dir, pos + 32)? as usize;
        let name_start = pos + 46;
        let name =
            String::from_utf8_lossy(dir.get(name_start..name_start + name_len)?).into_owned();
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".rm") {
            payload += uncompressed;
            annotated = true;
        } else if lower.ends_with(".pdf") {
            payload += uncompressed;
            let root_entry = !name.contains('/') && !lower.contains("thumbnail");
            if pdf_entry.is_none() || root_entry {
                pdf_entry = Some(name);
            }
        }
        pos = name_start + name_len + extra_len + comment_len;
    }
    Some(RmdocIndex {
        payload,
        annotated,
        pdf_entry,
    })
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
            annotated: false,
            bundle: None,
        }
    }

    fn local_item(name: &str, kind: Kind, size: u64) -> Item {
        Item {
            name: name.to_owned(),
            kind,
            id: None,
            size: Some(size),
            annotated: false,
            bundle: None,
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
        assert_eq!(stem("Book.rmdoc"), "Book");
        assert_eq!(stem("Book"), "Book");
        assert_eq!(stem("Book.txt"), "Book.txt");
        assert_eq!(extension_of("Book.EPUB").as_deref(), Some("epub"));
        assert_eq!(extension_of("Book.rmdoc").as_deref(), Some("rmdoc"));
        assert_eq!(extension_of("Book.txt"), None);
        assert_eq!(kind_of("Book", Some("pdf")), Some(Kind::Pdf));
        assert_eq!(kind_of("Book.epub", None), Some(Kind::Epub));
        assert_eq!(kind_of("Book.rmdoc", None), Some(Kind::Rmdoc));
        assert_eq!(kind_of("Book.txt", None), None);
        assert!(is_sidecar("Book.annotated.pdf"));
        assert!(is_sidecar("Book.ANNOTATED.PDF"));
        assert!(!is_sidecar("Book.pdf"));
    }

    fn annotated(name: &str, pdf: u64, rm_count: u64, rm_bytes: u64) -> Item {
        Item {
            name: name.to_owned(),
            kind: Kind::Pdf,
            id: Some(format!("id-{name}")),
            size: Some(pdf),
            annotated: rm_count > 0,
            bundle: Some(pdf + rm_bytes),
        }
    }

    fn rmdoc(name: &str, payload: u64) -> Item {
        Item {
            name: name.to_owned(),
            kind: Kind::Rmdoc,
            id: None,
            size: Some(payload),
            annotated: true,
            bundle: None,
        }
    }

    #[test]
    fn annotated_documents_pair_with_the_local_rmdoc() {
        let mut node = Node::file_with(
            "",
            Some(annotated("Book", 100, 2, 50)),
            Some(local_item("Book.pdf", Kind::Pdf, 100)),
            Some(rmdoc("Book.rmdoc", 150)),
        );
        select_compare_item(&mut node);
        assert_eq!(node.local.as_ref().unwrap().kind, Kind::Rmdoc);
        assert_eq!(node.device.as_ref().unwrap().size, Some(150));
        assert_eq!(suggestion(&node), None);

        node.local.as_mut().unwrap().size = Some(160);
        assert_eq!(suggestion(&node), Some(Direction::ToDevice));
        node.local.as_mut().unwrap().size = Some(140);
        assert_eq!(suggestion(&node), Some(Direction::ToLocal));
    }

    #[test]
    fn annotated_without_a_local_bundle_does_not_compare_pdfs() {
        let mut node = Node::file_with(
            "",
            Some(annotated("Book", 100, 2, 50)),
            Some(local_item("Book.pdf", Kind::Pdf, 100)),
            None,
        );
        select_compare_item(&mut node);
        assert_eq!(node.local.as_ref().unwrap().kind, Kind::Pdf);
        assert_eq!(suggestion(&node), None);
    }

    #[test]
    fn a_local_only_rmdoc_is_still_visible() {
        let mut node = Node::file_with("", None, None, Some(rmdoc("Book.rmdoc", 150)));
        select_compare_item(&mut node);
        assert_eq!(node.local.as_ref().unwrap().kind, Kind::Rmdoc);
        assert_eq!(node.name(), "Book.rmdoc");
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
            local_rmdoc: None,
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
                annotated: false,
                bundle: None,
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

    fn central(name: &str, size: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 46];
        bytes[0..4].copy_from_slice(&0x0201_4b50u32.to_le_bytes());
        bytes[24..28].copy_from_slice(&size.to_le_bytes());
        bytes[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
        bytes
    }

    #[test]
    fn rmdoc_payload_counts_pdf_and_ink_only() {
        let mut dir = central("abc.pdf", 100);
        dir.extend(central("abc/0.rm", 50));
        dir.extend(central("abc.metadata", 500));
        let index = zip_index_from_dir(&dir, 3).unwrap();
        assert_eq!(index.payload, 150);
        assert!(index.annotated);
        assert_eq!(index.pdf_entry.as_deref(), Some("abc.pdf"));

        let unannotated = zip_index_from_dir(&central("abc.pdf", 100), 1).unwrap();
        assert_eq!(unannotated.payload, 100);
        assert!(!unannotated.annotated);
    }

    #[test]
    fn rmdoc_index_reads_a_zip_file() {
        let mut dir = central("abc.pdf", 100);
        dir.extend(central("abc/0.rm", 50));
        let entries = 2u16;

        let mut eocd = vec![0u8; 22];
        eocd[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        eocd[8..10].copy_from_slice(&entries.to_le_bytes());
        eocd[10..12].copy_from_slice(&entries.to_le_bytes());
        eocd[12..16].copy_from_slice(&(dir.len() as u32).to_le_bytes());
        eocd[16..20].copy_from_slice(&0u32.to_le_bytes());
        let path =
            std::env::temp_dir().join(format!("rmppp-rmdoc-index-{}.rmdoc", std::process::id()));
        let mut bytes = dir;
        bytes.extend(eocd);
        fs::write(&path, &bytes).expect("write the zip fixture");

        let index = rmdoc_index(&path).expect("the fixture must parse");
        assert_eq!(index.payload, 150);
        assert!(index.annotated);
        assert_eq!(index.pdf_entry.as_deref(), Some("abc.pdf"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn eocd_is_found_at_the_end_of_the_tail() {
        let mut tail = vec![0u8; 46];
        tail[24..28].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        assert_eq!(find_eocd(&tail), Some(24));
        assert_eq!(find_eocd(b"not a zip"), None);
    }

    #[test]
    fn ssh_size_lines_are_parsed_and_bad_lines_ignored() {
        let parsed = parse_sizes(
            "0f386ed6-709b-4375-90e4-521e1857ec96 37227229 6 123456\n\
             second 12 0 0\n\
             broken\n\
             third not-a-number 1 2\n",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed["0f386ed6-709b-4375-90e4-521e1857ec96"],
            DeviceInfo {
                pdf: 37_227_229,
                rm_count: 6,
                rm_bytes: 123_456,
            }
        );
        assert_eq!(parsed["second"].pdf, 12);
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
        assert!(script.contains("for i in '0f386ed6-709b-4375-90e4-521e1857ec96';"));
        assert!(!script.contains("rm -rf"));
        assert!(!script.contains("七杀"));
        assert_eq!(script.matches("stat -c %s").count(), 1);
        assert!(script.contains("rmn=$(ls"));
        assert!(script.contains("wc -c"));
    }
}
