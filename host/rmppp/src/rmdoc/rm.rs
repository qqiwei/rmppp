//! Reader for the reMarkable `.rm` version 6 page format.
//!
//! This is a focused port of the reader side of `rmscene` (MIT, by Rick
//! Lupton): tagged blocks, CRDT sequences, the scene tree and text.  Only what
//! a PDF renderer needs is decoded (groups, strokes, root text); unknown or
//! unreadable blocks are skipped, just as `rmscene` keeps unreadable blocks.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fmt;

pub const HEADER_V6: &[u8] = b"reMarkable .lines file, version=6          ";

const TAG_ID: u8 = 0xF;
const TAG_LENGTH4: u8 = 0xC;
const TAG_BYTE8: u8 = 0x8;
const TAG_BYTE4: u8 = 0x4;
const TAG_BYTE1: u8 = 0x1;

const BLOCK_SCENE_TREE: u8 = 0x01;
const BLOCK_TREE_NODE: u8 = 0x02;
const BLOCK_GROUP_ITEM: u8 = 0x04;
const BLOCK_LINE_ITEM: u8 = 0x05;
const BLOCK_ROOT_TEXT: u8 = 0x07;

type PResult<T> = Result<T, ()>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Default)]
pub struct CrdtId {
    pub part1: u8,
    pub part2: u64,
}

impl CrdtId {
    pub const END_MARKER: CrdtId = CrdtId { part1: 0, part2: 0 };
    pub const ROOT: CrdtId = CrdtId { part1: 0, part2: 1 };
}

impl fmt::Display for CrdtId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CrdtId({}, {})", self.part1, self.part2)
    }
}

#[derive(Debug, Clone)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub speed: f64,
    pub width: f64,
    pub direction: f64,
    pub pressure: f64,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub tool: u32,
    pub color: u32,
    pub thickness_scale: f64,
    pub points: Vec<Point>,
    pub color_rgba: Option<[u8; 4]>,
}

#[derive(Debug, Clone)]
pub enum TextValue {
    Text(String),
    Format,
}

#[derive(Debug, Clone)]
pub struct TextItem {
    pub item_id: CrdtId,
    pub left_id: CrdtId,
    pub right_id: CrdtId,
    pub deleted_length: u32,
    pub value: TextValue,
}

#[derive(Debug, Clone)]
pub struct RawText {
    pub items: Vec<TextItem>,
    /// Paragraph style per paragraph start id.
    pub styles: HashMap<CrdtId, u32>,
    pub pos_x: f64,
    pub pos_y: f64,
}

#[derive(Debug, Clone)]
pub enum SceneChild {
    Group(Group),
    Line(Line),
}

#[derive(Debug, Clone)]
pub struct Group {
    pub anchor_id: Option<CrdtId>,
    pub anchor_origin_x: Option<f64>,
    pub children: Vec<SceneChild>,
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub root: Group,
    pub root_text: Option<RawText>,
}

// ---------------------------------------------------------------------------
// CRDT sequence ordering (Kahn's algorithm with a deterministic heap, exactly
// like rmscene's CrdtSequence).
// ---------------------------------------------------------------------------

struct SeqItem<T> {
    item_id: CrdtId,
    left_id: CrdtId,
    right_id: CrdtId,
    value: T,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeapNode {
    Start,
    End,
    Item(CrdtId),
}

impl Ord for HeapNode {
    fn cmp(&self, other: &Self) -> Ordering {
        // Matches rmscene's sort_key: start < items (higher author first, then
        // lower id) < end.
        let rank = |node: &HeapNode| match node {
            HeapNode::Start => 0u8,
            HeapNode::Item(_) => 1,
            HeapNode::End => 2,
        };
        rank(self)
            .cmp(&rank(other))
            .then_with(|| match (self, other) {
                (HeapNode::Item(a), HeapNode::Item(b)) => {
                    // Higher part1 first, then lower part2.
                    b.part1.cmp(&a.part1).then_with(|| a.part2.cmp(&b.part2))
                }
                _ => Ordering::Equal,
            })
    }
}

impl PartialOrd for HeapNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn toposort<T: Clone>(items: &[SeqItem<T>]) -> Vec<usize> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut index_of: HashMap<CrdtId, usize> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        index_of.insert(item.item_id, index);
    }
    // Graph nodes: Start, End, or item index.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum Node {
        Start,
        End,
        Item(usize),
    }
    fn heap_key(node: Node, items: &[SeqItem<impl Clone>]) -> HeapNode {
        match node {
            Node::Start => HeapNode::Start,
            Node::End => HeapNode::End,
            Node::Item(index) => HeapNode::Item(items[index].item_id),
        }
    }
    let side = |side_id: CrdtId, left: bool| -> Node {
        if side_id == CrdtId::END_MARKER {
            return if left { Node::Start } else { Node::End };
        }
        match index_of.get(&side_id) {
            Some(&index) => Node::Item(index),
            None => {
                if left {
                    Node::Start
                } else {
                    Node::End
                }
            }
        }
    };

    let mut in_degree: HashMap<Node, usize> = HashMap::new();
    let mut dependents: HashMap<Node, Vec<Node>> = HashMap::new();
    let mut all_nodes: HashSet<Node> = HashSet::new();
    all_nodes.insert(Node::Start);
    all_nodes.insert(Node::End);
    for (index, item) in items.iter().enumerate() {
        let item_node = Node::Item(index);
        let left_node = side(item.left_id, true);
        let right_node = side(item.right_id, false);
        all_nodes.insert(item_node);
        all_nodes.insert(left_node);
        all_nodes.insert(right_node);
        *in_degree.entry(item_node).or_default() += 1;
        dependents.entry(left_node).or_default().push(item_node);
        *in_degree.entry(right_node).or_default() += 1;
        dependents.entry(item_node).or_default().push(right_node);
    }
    for node in &all_nodes {
        in_degree.entry(*node).or_insert(0);
    }
    let mut ready: BinaryHeap<std::cmp::Reverse<HeapNode>> = BinaryHeap::new();
    for node in &all_nodes {
        if in_degree[node] == 0 {
            ready.push(std::cmp::Reverse(heap_key(*node, items)));
        }
    }
    let mut ordered = Vec::new();
    while let Some(std::cmp::Reverse(key)) = ready.pop() {
        let node = match key {
            HeapNode::Start => Node::Start,
            HeapNode::End => Node::End,
            HeapNode::Item(id) => match index_of.get(&id) {
                Some(&index) if items[index].item_id == id => Node::Item(index),
                _ => continue,
            },
        };
        if let Node::Item(index) = node {
            ordered.push(index);
        }
        if node == Node::End {
            break;
        }
        if let Some(next) = dependents.get(&node) {
            for &dependent in next {
                if let Some(count) = in_degree.get_mut(&dependent) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        ready.push(std::cmp::Reverse(heap_key(dependent, items)));
                    }
                }
            }
        }
    }
    ordered
}

/// Toposort for text items, which carry the same shape as scene items.
pub fn order_text_items(items: &[TextItem]) -> Vec<usize> {
    let wrapped: Vec<SeqItem<()>> = items
        .iter()
        .map(|item| SeqItem {
            item_id: item.item_id,
            left_id: item.left_id,
            right_id: item.right_id,
            value: (),
        })
        .collect();
    toposort(&wrapped)
}

// ---------------------------------------------------------------------------
// Low-level reader
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct BlockInfo {
    offset: usize,
    size: usize,
    current_version: u8,
    block_type: u8,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    block: Option<BlockInfo>,
}

impl<'a> Reader<'a> {
    fn read_bytes(&mut self, count: usize) -> PResult<&'a [u8]> {
        let end = self.pos.checked_add(count).ok_or(())?;
        if end > self.data.len() {
            return Err(());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> PResult<u8> {
        Ok(self.read_bytes(1)?[0])
    }

    fn bool(&mut self) -> PResult<bool> {
        Ok(self.u8()? != 0)
    }

    fn u16(&mut self) -> PResult<u16> {
        let bytes = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> PResult<u32> {
        let bytes = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn f32(&mut self) -> PResult<f32> {
        let bytes = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn f64(&mut self) -> PResult<f64> {
        let bytes = self.read_bytes(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(f64::from_le_bytes(array))
    }

    fn varuint(&mut self) -> PResult<u64> {
        let mut shift = 0u32;
        let mut result = 0u64;
        loop {
            let byte = self.u8()?;
            if shift < 64 {
                result |= ((byte & 0x7F) as u64) << shift;
            }
            shift += 7;
            if byte & 0x80 == 0 {
                break;
            }
            if shift > 70 {
                return Err(());
            }
        }
        Ok(result)
    }

    fn crdt_id(&mut self) -> PResult<CrdtId> {
        let part1 = self.u8()?;
        let part2 = self.varuint()?;
        Ok(CrdtId { part1, part2 })
    }

    fn tag_values(&mut self) -> PResult<(u64, u8)> {
        let x = self.varuint()?;
        Ok((x >> 4, (x & 0xF) as u8))
    }

    fn check_tag(&mut self, index: u32, tag: u8) -> bool {
        let save = self.pos;
        let ok = match self.tag_values() {
            Ok((read_index, read_tag)) => read_index == index as u64 && read_tag == tag,
            Err(()) => false,
        };
        self.pos = save;
        ok
    }

    fn read_tag(&mut self, index: u32, tag: u8) -> PResult<()> {
        let save = self.pos;
        let (read_index, read_tag) = self.tag_values()?;
        if read_index != index as u64 || read_tag != tag {
            self.pos = save;
            return Err(());
        }
        Ok(())
    }

    fn id(&mut self, index: u32) -> PResult<CrdtId> {
        self.read_tag(index, TAG_ID)?;
        self.crdt_id()
    }

    fn id_optional(&mut self, index: u32) -> Option<CrdtId> {
        self.id(index).ok()
    }

    fn bool_at(&mut self, index: u32) -> PResult<bool> {
        self.read_tag(index, TAG_BYTE1)?;
        self.bool()
    }

    fn byte_at(&mut self, index: u32) -> PResult<u8> {
        self.read_tag(index, TAG_BYTE1)?;
        self.u8()
    }

    fn int_at(&mut self, index: u32) -> PResult<u32> {
        self.read_tag(index, TAG_BYTE4)?;
        self.u32()
    }

    fn float_at(&mut self, index: u32) -> PResult<f32> {
        self.read_tag(index, TAG_BYTE4)?;
        self.f32()
    }

    fn double_at(&mut self, index: u32) -> PResult<f64> {
        self.read_tag(index, TAG_BYTE8)?;
        self.f64()
    }

    fn bytes_remaining(&self) -> usize {
        match self.block {
            Some(block) => (block.offset + block.size).saturating_sub(self.pos),
            None => 0,
        }
    }

    fn has_subblock(&mut self, index: u32) -> bool {
        if self.block.is_some() && self.bytes_remaining() == 0 {
            return false;
        }
        self.check_tag(index, TAG_LENGTH4)
    }

    fn subblock<R>(&mut self, index: u32, f: impl FnOnce(&mut Self) -> PResult<R>) -> PResult<R> {
        self.subblock_sized(index, |reader, _| f(reader))
    }

    fn subblock_sized<R>(
        &mut self,
        index: u32,
        f: impl FnOnce(&mut Self, usize) -> PResult<R>,
    ) -> PResult<R> {
        self.read_tag(index, TAG_LENGTH4)?;
        let length = self.u32()? as usize;
        let end = self.pos.checked_add(length).ok_or(())?;
        let value = f(self, length)?;
        if self.pos > end {
            return Err(());
        }
        self.pos = end;
        Ok(value)
    }

    fn lww_id(&mut self, index: u32) -> PResult<CrdtId> {
        self.subblock(index, |reader| {
            let _timestamp = reader.id(1)?;
            reader.id(2)
        })
    }

    fn lww_bool(&mut self, index: u32) -> PResult<bool> {
        self.subblock(index, |reader| {
            let _timestamp = reader.id(1)?;
            reader.bool_at(2)
        })
    }

    fn lww_byte(&mut self, index: u32) -> PResult<u8> {
        self.subblock(index, |reader| {
            let _timestamp = reader.id(1)?;
            reader.byte_at(2)
        })
    }

    fn lww_float(&mut self, index: u32) -> PResult<f64> {
        self.subblock(index, |reader| {
            let _timestamp = reader.id(1)?;
            reader.float_at(2).map(|value| value as f64)
        })
    }

    fn lww_string(&mut self, index: u32) -> PResult<String> {
        self.subblock(index, |reader| {
            let _timestamp = reader.id(1)?;
            reader_string(reader, 2)
        })
    }

    fn string_with_format(&mut self, index: u32) -> PResult<(String, Option<u32>)> {
        self.subblock(index, |reader| {
            let length = reader.varuint()? as usize;
            let _is_ascii = reader.bool()?;
            let bytes = reader.read_bytes(length)?;
            let text = String::from_utf8_lossy(bytes).into_owned();
            let format = if reader.check_tag(2, TAG_BYTE4) {
                Some(reader.int_at(2)?)
            } else {
                None
            };
            Ok((text, format))
        })
    }

    fn color_optional(&mut self, index: u32) -> Option<[u8; 4]> {
        if !self.check_tag(index, TAG_BYTE4) {
            return None;
        }
        let packed = self.int_at(index).ok()?;
        Some([
            ((packed >> 16) & 0xFF) as u8,
            ((packed >> 8) & 0xFF) as u8,
            (packed & 0xFF) as u8,
            ((packed >> 24) & 0xFF) as u8,
        ])
    }
}

fn reader_string(reader: &mut Reader<'_>, index: u32) -> PResult<String> {
    reader.subblock(index, |reader| {
        let length = reader.varuint()? as usize;
        let _is_ascii = reader.bool()?;
        let bytes = reader.read_bytes(length)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    })
}

// ---------------------------------------------------------------------------
// Scene builder
// ---------------------------------------------------------------------------

#[derive(Default)]
struct GroupData {
    anchor_id: Option<CrdtId>,
    anchor_origin_x: Option<f64>,
}

#[derive(Clone)]
enum ChildValue {
    Group(CrdtId),
    Line(Line),
    Empty,
}

struct SceneBuilder {
    groups: HashMap<CrdtId, GroupData>,
    sequences: HashMap<CrdtId, Vec<SeqItem<ChildValue>>>,
    root_text: Option<RawText>,
}

impl SceneBuilder {
    fn new() -> Self {
        let mut builder = Self {
            groups: HashMap::new(),
            sequences: HashMap::new(),
            root_text: None,
        };
        builder.groups.entry(CrdtId::ROOT).or_default();
        builder
    }

    fn add_item(&mut self, parent: CrdtId, item: SeqItem<ChildValue>) {
        self.groups.entry(parent).or_default();
        self.sequences.entry(parent).or_default().push(item);
    }

    fn read_block(&mut self, reader: &mut Reader<'_>, block: BlockInfo) -> PResult<()> {
        match block.block_type {
            BLOCK_SCENE_TREE => {
                // tree_id, node_id, is_update, subblock(4){ parent_id }
                let _tree_id = reader.id(1)?;
                let node_id = reader.id(2)?;
                let _is_update = reader.bool_at(3)?;
                reader.subblock(4, |reader| reader.id(1))?;
                self.groups.entry(node_id).or_default();
            }
            BLOCK_TREE_NODE => {
                let node_id = reader.id(1)?;
                let _label = reader.lww_string(2)?;
                let _visible = reader.lww_bool(3)?;
                let data = self.groups.entry(node_id).or_default();
                if reader.bytes_remaining() > 0 && reader.has_subblock(7) {
                    data.anchor_id = reader.lww_id(7).ok();
                    let _anchor_type = reader.lww_byte(8).ok();
                    let _anchor_threshold = reader.lww_float(9).ok();
                    data.anchor_origin_x = reader.lww_float(10).ok();
                }
            }
            BLOCK_GROUP_ITEM | BLOCK_LINE_ITEM => {
                let parent_id = reader.id(1)?;
                let item_id = reader.id(2)?;
                let left_id = reader.id(3)?;
                let right_id = reader.id(4)?;
                let _deleted_length = reader.int_at(5)?;
                let mut value = ChildValue::Empty;
                if reader.has_subblock(6) {
                    reader.subblock(6, |reader| {
                        let item_type = reader.u8()?;
                        if block.block_type == BLOCK_GROUP_ITEM {
                            if item_type != 2 {
                                return Err(());
                            }
                            let group_id = reader.id(2)?;
                            value = ChildValue::Group(group_id);
                        } else {
                            if item_type != 3 {
                                return Err(());
                            }
                            value = ChildValue::Line(read_line(reader, block.current_version)?);
                        }
                        Ok(())
                    })?;
                }
                self.add_item(
                    parent_id,
                    SeqItem {
                        item_id,
                        left_id,
                        right_id,
                        value,
                    },
                );
            }
            BLOCK_ROOT_TEXT => {
                let block_id = reader.id(1)?;
                if block_id != (CrdtId { part1: 0, part2: 0 }) {
                    return Err(());
                }
                let mut items = Vec::new();
                let mut styles = HashMap::new();
                reader.subblock(2, |reader| {
                    reader.subblock(1, |reader| {
                        reader.subblock(1, |reader| {
                            let count = reader.varuint()? as usize;
                            for _ in 0..count {
                                items.push(read_text_item(reader)?);
                            }
                            Ok(())
                        })
                    })?;
                    reader.subblock(2, |reader| {
                        reader.subblock(1, |reader| {
                            let count = reader.varuint()? as usize;
                            for _ in 0..count {
                                if let Ok((id, style)) = read_text_format(reader) {
                                    styles.insert(id, style);
                                }
                            }
                            Ok(())
                        })
                    })
                })?;
                let (pos_x, pos_y) =
                    reader.subblock(3, |reader| Ok((reader.f64()?, reader.f64()?)))?;
                let _width = reader.float_at(4)?;
                self.root_text = Some(RawText {
                    items,
                    styles,
                    pos_x,
                    pos_y,
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(self) -> Scene {
        fn resolve(id: CrdtId, builder: &SceneBuilder, visiting: &mut HashSet<CrdtId>) -> Group {
            let data = builder.groups.get(&id);
            let anchor_id = data.and_then(|group| group.anchor_id);
            let anchor_origin_x = data.and_then(|group| group.anchor_origin_x);
            let mut children = Vec::new();
            if visiting.insert(id) {
                if let Some(items) = builder.sequences.get(&id) {
                    for index in toposort(items) {
                        match &items[index].value {
                            ChildValue::Group(child_id) => {
                                if !visiting.contains(child_id) {
                                    children.push(SceneChild::Group(resolve(
                                        *child_id, builder, visiting,
                                    )));
                                }
                            }
                            ChildValue::Line(line) => {
                                children.push(SceneChild::Line(line.clone()));
                            }
                            ChildValue::Empty => {}
                        }
                    }
                }
                visiting.remove(&id);
            }
            Group {
                anchor_id,
                anchor_origin_x,
                children,
            }
        }
        let empty = HashSet::new();
        let mut visiting = empty;
        let root = resolve(CrdtId::ROOT, &self, &mut visiting);
        Scene {
            root,
            root_text: self.root_text,
        }
    }
}

fn read_line(reader: &mut Reader<'_>, version: u8) -> PResult<Line> {
    let tool = reader.int_at(1)?;
    let color = reader.int_at(2)?;
    let thickness_scale = reader.double_at(3)?;
    let _starting_length = reader.float_at(4)?;
    let points = reader.subblock_sized(5, |reader, length| {
        let point_size = match version {
            1 => 24usize,
            2 => 14,
            _ => return Err(()),
        };
        if length % point_size != 0 {
            return Err(());
        }
        let count = length / point_size;
        let mut points = Vec::with_capacity(count);
        for _ in 0..count {
            let x = reader.f32()? as f64;
            let y = reader.f32()? as f64;
            if version == 1 {
                let speed = reader.f32()? as f64 * 4.0;
                let direction = 255.0 * (reader.f32()? as f64) / std::f64::consts::TAU;
                let width = ((reader.f32()? as f64) * 4.0).round();
                let pressure = reader.f32()? as f64 * 255.0;
                points.push(Point {
                    x,
                    y,
                    speed,
                    width,
                    direction,
                    pressure,
                });
            } else {
                let speed = reader.u16()? as f64;
                let width = reader.u16()? as f64;
                let direction = reader.u8()? as f64;
                let pressure = reader.u8()? as f64;
                points.push(Point {
                    x,
                    y,
                    speed,
                    width,
                    direction,
                    pressure,
                });
            }
        }
        Ok(points)
    })?;
    let _timestamp = reader.id(6)?;
    if reader.bytes_remaining() >= 3 {
        let _ = reader.id_optional(7);
    }
    let color_rgba = reader.color_optional(8);
    Ok(Line {
        tool,
        color,
        thickness_scale,
        points,
        color_rgba,
    })
}

fn read_text_item(reader: &mut Reader<'_>) -> PResult<TextItem> {
    reader.subblock(0, |reader| {
        let item_id = reader.id(2)?;
        let left_id = reader.id(3)?;
        let right_id = reader.id(4)?;
        let deleted_length = reader.int_at(5)?;
        let value = if reader.has_subblock(6) {
            let (text, format) = reader.string_with_format(6)?;
            match format {
                Some(_format) => TextValue::Format,
                None => TextValue::Text(text),
            }
        } else {
            TextValue::Text(String::new())
        };
        Ok(TextItem {
            item_id,
            left_id,
            right_id,
            deleted_length,
            value,
        })
    })
}

fn read_text_format(reader: &mut Reader<'_>) -> PResult<(CrdtId, u32)> {
    let char_id = reader.crdt_id()?;
    let _timestamp = reader.id(1)?;
    let style = reader.subblock(2, |reader| {
        let marker = reader.u8()?;
        if marker != 17 {
            return Err(());
        }
        reader.u8()
    })?;
    Ok((char_id, style as u32))
}

/// Parse one V6 `.rm` page.
pub fn parse(data: &[u8]) -> Result<Scene, String> {
    if data.len() < HEADER_V6.len() || &data[..HEADER_V6.len()] != HEADER_V6 {
        return Err("not a version 6 reMarkable page (wrong header)".to_owned());
    }
    let mut reader = Reader {
        data,
        pos: HEADER_V6.len(),
        block: None,
    };
    let mut builder = SceneBuilder::new();
    loop {
        if reader.pos + 8 > data.len() {
            break;
        }
        let Ok(length) = reader.u32() else {
            break;
        };
        let Ok(_unknown) = reader.u8() else {
            break;
        };
        let Ok(_min_version) = reader.u8() else {
            break;
        };
        let Ok(current_version) = reader.u8() else {
            break;
        };
        let Ok(block_type) = reader.u8() else {
            break;
        };
        let block = BlockInfo {
            offset: reader.pos,
            size: length as usize,
            current_version,
            block_type,
        };
        reader.block = Some(block);
        let _ = builder.read_block(&mut reader, block);
        let end = block.offset.saturating_add(block.size);
        reader.pos = end.min(data.len());
        reader.block = None;
    }
    Ok(builder.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varuint_reads_multibyte_values() {
        let bytes = [0xAC, 0x02];
        let mut reader = Reader {
            data: &bytes,
            pos: 0,
            block: None,
        };
        assert_eq!(reader.varuint().unwrap(), 300);
        assert!(reader.varuint().is_err());
    }

    #[test]
    fn crdt_id_is_byte_then_varuint() {
        let bytes = [0x01, 0x96, 0x01];
        let mut reader = Reader {
            data: &bytes,
            pos: 0,
            block: None,
        };
        assert_eq!(
            reader.crdt_id().unwrap(),
            CrdtId {
                part1: 1,
                part2: 150
            }
        );
    }

    #[test]
    fn toposort_orders_by_left_right_links() {
        let item = |id: u64, left: u64, right: u64| SeqItem {
            item_id: CrdtId {
                part1: 1,
                part2: id,
            },
            left_id: CrdtId {
                part1: 1,
                part2: left,
            },
            right_id: CrdtId {
                part1: 1,
                part2: right,
            },
            value: (),
        };
        // b is between a and end: a -> b.
        let items = vec![
            SeqItem {
                item_id: CrdtId { part1: 1, part2: 2 },
                left_id: CrdtId { part1: 1, part2: 1 },
                right_id: CrdtId::END_MARKER,
                value: (),
            },
            item(1, 0, 2),
        ];
        let order = toposort(&items);
        assert_eq!(order, vec![1, 0]);
        assert_eq!(toposort::<()>(&[]).len(), 0);
    }

    #[test]
    fn header_must_be_version_six() {
        assert!(parse(b"reMarkable .lines file, version=5").is_err());
        // A valid header with no blocks is an empty scene.
        let scene = parse(HEADER_V6).unwrap();
        assert!(scene.root.children.is_empty());
        assert!(scene.root_text.is_none());
    }
}
