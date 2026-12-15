//! Rendering a parsed document into a PDF, following rmdocs' layout rules:
//! strokes are drawn over the background PDF pages (or on sized blank pages
//! for pages reMarkable added), using `lopdf` for the PDF object model.

use super::brush::{lookup_pen_color, Pen};
use super::content::{PageVersion, RmdocDocument, RmdocPage};
use super::rm::{self, CrdtId, Group, Line, Scene, SceneChild};
use super::text;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::collections::HashMap;

const SCREEN_WIDTH: f64 = 1404.0;
const SCREEN_HEIGHT: f64 = 1872.0;
const SCALE: f64 = 72.0 / 226.0;

fn scale(value: f64) -> f64 {
    value * SCALE
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FontKind {
    Helvetica,
    HelveticaBold,
    Times,
}

impl FontKind {
    fn resource_name(self) -> &'static str {
        match self {
            FontKind::Helvetica => "RMPPF1",
            FontKind::HelveticaBold => "RMPPF2",
            FontKind::Times => "RMPPF3",
        }
    }

    fn base_font(self) -> &'static str {
        match self {
            FontKind::Helvetica => "Helvetica",
            FontKind::HelveticaBold => "Helvetica-Bold",
            FontKind::Times => "Times-Roman",
        }
    }

    fn size(self) -> f64 {
        match self {
            FontKind::HelveticaBold => 8.0,
            FontKind::Times => 14.0,
            FontKind::Helvetica => 7.0,
        }
    }
}

#[derive(Debug, Clone)]
struct Segment {
    /// Points in annotation-page coordinates (points, origin top-left).
    points: Vec<(f64, f64)>,
    color: [u8; 4],
    width: f64,
    cap: super::brush::LineCap,
}

#[derive(Debug, Clone)]
struct TextOp {
    x: f64,
    y: f64,
    text: String,
    font: FontKind,
}

#[derive(Debug, Clone)]
struct InkedPage {
    segments: Vec<Segment>,
    texts: Vec<TextOp>,
    w_svg: f64,
    h_svg: f64,
    x_shift: f64,
    y_shift: f64,
}

fn group_anchor(group: &Group, anchors: &HashMap<CrdtId, f64>) -> (f64, f64) {
    match group.anchor_id {
        Some(anchor_id) => {
            let x = group.anchor_origin_x.unwrap_or(0.0);
            let y = anchors.get(&anchor_id).copied().unwrap_or(0.0);
            (x, y)
        }
        None => (0.0, 0.0),
    }
}

fn group_bbox(group: &Group, anchors: &HashMap<CrdtId, f64>, default: [f64; 4]) -> [f64; 4] {
    let [mut x_min, mut x_max, mut y_min, mut y_max] = default;
    for child in &group.children {
        match child {
            SceneChild::Group(child) => {
                let (anchor_x, anchor_y) = group_anchor(child, anchors);
                let [a, b, c, d] = group_bbox(child, anchors, [0.0, 0.0, 0.0, 0.0]);
                x_min = x_min.min(a + anchor_x);
                x_max = x_max.max(b + anchor_x);
                y_min = y_min.min(c + anchor_y);
                y_max = y_max.max(d + anchor_y);
            }
            SceneChild::Line(line) => {
                for point in &line.points {
                    x_min = x_min.min(point.x);
                    x_max = x_max.max(point.x);
                    y_min = y_min.min(point.y);
                    y_max = y_max.max(point.y);
                }
            }
        }
    }
    [x_min, x_max, y_min, y_max]
}

fn build_inked_page(scene: &Scene) -> Result<InkedPage, String> {
    let anchors = text::anchor_positions(scene.root_text.as_ref(), SCREEN_HEIGHT);
    let [x_min, x_max, y_min, y_max] = group_bbox(
        &scene.root,
        &anchors,
        [-SCREEN_WIDTH / 2.0, SCREEN_WIDTH / 2.0, 0.0, SCREEN_HEIGHT],
    );
    let width_pt = scale(x_max - x_min + 1.0);
    let height_pt = scale(y_max - y_min + 1.0);
    let x_shift = scale(x_min);
    let y_shift = scale(y_min);

    let mut inked = InkedPage {
        segments: Vec::new(),
        texts: Vec::new(),
        w_svg: width_pt,
        h_svg: height_pt,
        x_shift,
        y_shift,
    };
    draw_group(
        &scene.root,
        &anchors,
        0.0,
        0.0,
        x_shift,
        y_shift,
        &mut inked,
    )?;

    if let Some(root_text) = &scene.root_text {
        let mut y_offset = text::TEXT_TOP_Y;
        for paragraph in text::paragraphs(root_text) {
            y_offset += text::line_height(paragraph.style);
            if paragraph.text.is_empty() {
                continue;
            }
            let x = scale(root_text.pos_x) - x_shift;
            let y = scale(root_text.pos_y + y_offset) - y_shift;
            let font = match paragraph.style {
                text::STYLE_HEADING => FontKind::Times,
                text::STYLE_BOLD => FontKind::HelveticaBold,
                _ => FontKind::Helvetica,
            };
            inked.texts.push(TextOp {
                x,
                y,
                text: paragraph.text,
                font,
            });
        }
    }
    Ok(inked)
}

fn draw_group(
    group: &Group,
    anchors: &HashMap<CrdtId, f64>,
    tx: f64,
    ty: f64,
    x_shift: f64,
    y_shift: f64,
    inked: &mut InkedPage,
) -> Result<(), String> {
    let (anchor_x, anchor_y) = group_anchor(group, anchors);
    let tx = tx + scale(anchor_x);
    let ty = ty + scale(anchor_y);
    for child in &group.children {
        match child {
            SceneChild::Group(child) => {
                draw_group(child, anchors, tx, ty, x_shift, y_shift, inked)?;
            }
            SceneChild::Line(line) => draw_line(line, tx, ty, x_shift, y_shift, inked)?,
        }
    }
    Ok(())
}

fn transform_point(x: f64, y: f64, tx: f64, ty: f64, x_shift: f64, y_shift: f64) -> (f64, f64) {
    (scale(x) - x_shift + tx, scale(y) - y_shift + ty)
}

fn draw_line(
    line: &Line,
    tx: f64,
    ty: f64,
    x_shift: f64,
    y_shift: f64,
    inked: &mut InkedPage,
) -> Result<(), String> {
    let color = lookup_pen_color(line.color, line.color_rgba);
    let pen = Pen::create(line.tool, color, line.thickness_scale)?;
    let segment_length = pen.segment_length();
    let mut current: Option<Segment> = None;
    let mut last: Option<(f64, f64)> = None;
    let mut last_width = 0.0f64;
    let mut segment_width = 0.0f64;

    for (index, point) in line.points.iter().enumerate() {
        if index % segment_length == 0 {
            if let Some(segment) = current.take() {
                if segment.points.len() >= 2 {
                    inked.segments.push(segment);
                }
            }
            let segment_color = pen.segment_color(
                point.speed,
                point.direction,
                point.width,
                point.pressure,
                last_width,
            );
            segment_width = pen.segment_width(
                point.speed,
                point.direction,
                point.width,
                point.pressure,
                last_width,
            );
            let mut segment = Segment {
                points: Vec::new(),
                color: segment_color,
                width: scale(segment_width),
                cap: pen.linecap(),
            };
            if let Some((last_x, last_y)) = last {
                segment
                    .points
                    .push(transform_point(last_x, last_y, tx, ty, x_shift, y_shift));
            }
            current = Some(segment);
        }
        last = Some((point.x, point.y));
        last_width = segment_width;
        if let Some(segment) = current.as_mut() {
            segment
                .points
                .push(transform_point(point.x, point.y, tx, ty, x_shift, y_shift));
        }
    }
    if let Some(segment) = current.take() {
        if segment.points.len() >= 2 {
            inked.segments.push(segment);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// PDF assembly
// ---------------------------------------------------------------------------

fn rewrite_object(
    src: &Document,
    out: &mut Document,
    object: &Object,
    map: &mut HashMap<ObjectId, ObjectId>,
) -> Object {
    match object {
        Object::Reference(id) => Object::Reference(import_object(src, out, *id, map)),
        Object::Array(items) => Object::Array(
            items
                .iter()
                .map(|item| rewrite_object(src, out, item, map))
                .collect(),
        ),
        Object::Dictionary(dict) => Object::Dictionary(rewrite_dict(src, out, dict, map)),
        Object::Stream(stream) => {
            let mut copied = stream.clone();
            copied.dict = rewrite_dict(src, out, &stream.dict, map);
            Object::Stream(copied)
        }
        other => other.clone(),
    }
}

fn rewrite_dict(
    src: &Document,
    out: &mut Document,
    dict: &Dictionary,
    map: &mut HashMap<ObjectId, ObjectId>,
) -> Dictionary {
    let mut copied = Dictionary::new();
    for (key, value) in dict.iter() {
        copied.set(key.clone(), rewrite_object(src, out, value, map));
    }
    copied
}

fn import_object(
    src: &Document,
    out: &mut Document,
    id: ObjectId,
    map: &mut HashMap<ObjectId, ObjectId>,
) -> ObjectId {
    if let Some(&new_id) = map.get(&id) {
        return new_id;
    }
    let new_id = out.new_object_id();
    map.insert(id, new_id);
    let copied = match src.objects.get(&id) {
        Some(object) => rewrite_object(src, out, object, map),
        None => Object::Null,
    };
    out.set_object(new_id, copied);
    new_id
}

fn deref<'a>(doc: &'a Document, mut object: &'a Object) -> &'a Object {
    for _ in 0..12 {
        match object {
            Object::Reference(id) => match doc.get_object(*id) {
                Ok(target) => object = target,
                Err(_) => break,
            },
            _ => break,
        }
    }
    object
}

fn inherited(src: &Document, page_id: ObjectId, key: &[u8]) -> Option<Object> {
    let mut current = Some(page_id);
    for _ in 0..16 {
        let id = current?;
        let dict = src.get_dictionary(id).ok()?;
        if let Ok(value) = dict.get(key) {
            if !matches!(deref(src, value), Object::Null) {
                return Some(value.clone());
            }
        }
        current = match dict.get(b"Parent") {
            Ok(Object::Reference(parent)) => Some(*parent),
            _ => None,
        };
    }
    None
}

fn page_box(src: &Document, page_id: ObjectId, key: &[u8]) -> Option<[f64; 4]> {
    let object = inherited(src, page_id, key)?;
    let Object::Array(items) = deref(src, &object) else {
        return None;
    };
    let mut numbers = Vec::new();
    for item in items {
        match deref(src, item) {
            Object::Integer(value) => numbers.push(*value as f64),
            Object::Real(value) => numbers.push(*value),
            _ => return None,
        }
    }
    if numbers.len() >= 4 {
        Some([numbers[0], numbers[1], numbers[2], numbers[3]])
    } else {
        None
    }
}

fn merge_subdict(
    out: &mut Document,
    resources: &mut Dictionary,
    key: &[u8],
    additions: Dictionary,
) {
    let mut merged = match resources.get(key) {
        Ok(Object::Dictionary(dict)) => dict.clone(),
        Ok(Object::Reference(id)) => out.get_dictionary(*id).cloned().unwrap_or_default(),
        _ => Dictionary::new(),
    };
    for (name, value) in additions.iter() {
        merged.set(name.clone(), value.clone());
    }
    resources.set(key.to_vec(), Object::Dictionary(merged));
}

fn ensure_font(
    out: &mut Document,
    fonts: &mut HashMap<FontKind, ObjectId>,
    kind: FontKind,
) -> ObjectId {
    if let Some(&id) = fonts.get(&kind) {
        return id;
    }
    let id = out.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => kind.base_font(),
        "Encoding" => "WinAnsiEncoding",
    });
    fonts.insert(kind, id);
    id
}

fn pdf_literal(text: &str) -> String {
    let mut out = String::from("(");
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if (c as u32) >= 32 && (c as u32) < 127 => out.push(c),
            _ => out.push('?'),
        }
    }
    out.push(')');
    out
}

fn format_number(value: f64) -> String {
    if value.is_finite() {
        format!("{value:.4}")
    } else {
        "0".to_owned()
    }
}

fn build_ink_ops(page: &InkedPage, x_svg: f64, y_svg: f64) -> String {
    let mut ops = String::new();
    for segment in &page.segments {
        if segment.points.len() < 2 || segment.width <= 0.0 {
            continue;
        }
        // rmdocs emits SVG inline styles like `opacity:0.7`; cairosvg ignores
        // the `opacity` presentation property and writes every stroke fully
        // opaque (its ExtGState is /ca 1 /CA 1).  Match that output exactly.
        ops.push_str("q\n");
        ops.push_str(&format!(
            "{} {} {} RG\n",
            format_number(segment.color[0] as f64 / 255.0),
            format_number(segment.color[1] as f64 / 255.0),
            format_number(segment.color[2] as f64 / 255.0)
        ));
        ops.push_str(&format!(
            "{} w\n{} J 0 j 4 M\n",
            format_number(segment.width),
            segment.cap.pdf_code()
        ));
        for (index, (sx, sy)) in segment.points.iter().enumerate() {
            let px = x_svg + sx;
            let py = y_svg + (page.h_svg - sy);
            ops.push_str(&format!(
                "{} {} {}\n",
                format_number(px),
                format_number(py),
                if index == 0 { "m" } else { "l" }
            ));
        }
        ops.push_str("S\nQ\n");
    }
    for text in &page.texts {
        let px = x_svg + text.x;
        let py = y_svg + (page.h_svg - text.y);
        ops.push_str("q\nBT\n");
        ops.push_str(&format!(
            "/{} {} Tf\n",
            text.font.resource_name(),
            format_number(text.font.size())
        ));
        ops.push_str(&format!("{} {} Td\n", format_number(px), format_number(py)));
        ops.push_str(&format!("{} Tj\nET\nQ\n", pdf_literal(&text.text)));
    }
    ops
}

fn encode_ascii_pdf_stream(content: &str) -> Vec<u8> {
    content.bytes().collect()
}

fn add_inked_page(
    out: &mut Document,
    map: &mut HashMap<ObjectId, ObjectId>,
    src: Option<&Document>,
    background: Option<ObjectId>,
    inked: &InkedPage,
    fonts: &mut HashMap<FontKind, ObjectId>,
    pages_id: ObjectId,
) -> Result<ObjectId, String> {
    let mut resources = Dictionary::new();
    let mut width_bg = 0.0f64;
    let mut height_bg = 0.0f64;
    let mut bg_box = [0.0f64; 4];
    let mut background_contents: Vec<ObjectId> = Vec::new();
    let has_background = src.is_some() && background.is_some();

    if let (Some(src), Some(background_id)) = (src, background) {
        let media = page_box(src, background_id, b"MediaBox")
            .or_else(|| page_box(src, background_id, b"CropBox"))
            .unwrap_or([0.0, 0.0, 0.0, 0.0]);
        let crop = page_box(src, background_id, b"CropBox").unwrap_or(media);
        width_bg = (crop[2] - crop[0]).max(0.0);
        height_bg = (crop[3] - crop[1]).max(0.0);
        bg_box = media;
        if let Some(resource_object) = inherited(src, background_id, b"Resources") {
            let rewritten = rewrite_object(src, out, &resource_object, map);
            resources = match rewritten {
                Object::Dictionary(dict) => dict,
                Object::Reference(id) => out.get_dictionary(id).cloned().unwrap_or_default(),
                _ => Dictionary::new(),
            };
        }
        for content_id in src.get_page_contents(background_id) {
            background_contents.push(import_object(src, out, content_id, map));
        }
    }

    let width = inked.w_svg.max(width_bg);
    let height = inked.h_svg.max(height_bg);
    let width = if width > 0.0 { width } else { 400.0 };
    let height = if height > 0.0 { height } else { 500.0 };
    let mut x_svg = 0.0;
    let mut y_svg = 0.0;
    let mut x_bg = 0.0;
    let mut y_bg = 0.0;
    if inked.w_svg > width_bg {
        x_bg = width / 2.0 - width_bg / 2.0 - (inked.w_svg / 2.0 + inked.x_shift);
    } else if inked.w_svg < width_bg {
        x_svg = width / 2.0 - inked.w_svg / 2.0 + (inked.w_svg / 2.0 + inked.x_shift);
    }
    if inked.h_svg > height_bg {
        y_bg = height - height_bg + inked.y_shift;
    } else if inked.h_svg < height_bg {
        y_svg = height - inked.h_svg - inked.y_shift;
    }

    let ink_ops = build_ink_ops(inked, x_svg, y_svg);

    let mut contents: Vec<Object> = Vec::new();
    if has_background {
        let dx = x_bg - bg_box[0];
        let dy = y_bg - bg_box[1];
        let prefix = format!("q 1 0 0 1 {} {} cm\n", format_number(dx), format_number(dy));
        let prefix_id = out.add_object(Stream::new(
            dictionary! {},
            encode_ascii_pdf_stream(&prefix),
        ));
        contents.push(Object::Reference(prefix_id));
        for content_id in background_contents {
            contents.push(Object::Reference(content_id));
        }
        let suffix = format!("Q\n{ink_ops}");
        let suffix_id = out.add_object(Stream::new(
            dictionary! {},
            encode_ascii_pdf_stream(&suffix),
        ));
        contents.push(Object::Reference(suffix_id));
    } else if !ink_ops.is_empty() {
        let ink_id = out.add_object(Stream::new(
            dictionary! {},
            encode_ascii_pdf_stream(&ink_ops),
        ));
        contents.push(Object::Reference(ink_id));
    }

    if !inked.texts.is_empty() {
        let mut font_dict = Dictionary::new();
        for text in &inked.texts {
            let id = ensure_font(out, fonts, text.font);
            font_dict.set(text.font.resource_name(), Object::Reference(id));
        }
        merge_subdict(out, &mut resources, b"Font", font_dict);
    }

    let mut page_dict = dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), Object::Real(width), Object::Real(height)],
        "Resources" => Object::Dictionary(resources),
    };
    match contents.len() {
        0 => {}
        1 => page_dict.set("Contents", contents.remove(0)),
        _ => page_dict.set("Contents", Object::Array(contents)),
    }
    Ok(out.add_object(page_dict))
}

fn add_blank_page(out: &mut Document, width: f64, height: f64, pages_id: ObjectId) -> ObjectId {
    out.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), Object::Real(width), Object::Real(height)],
        "Resources" => Object::Dictionary(Dictionary::new()),
    })
}

fn add_error_page(
    out: &mut Document,
    message: &str,
    fonts: &mut HashMap<FontKind, ObjectId>,
    pages_id: ObjectId,
) -> ObjectId {
    let font_id = ensure_font(out, fonts, FontKind::Helvetica);
    let mut ops = String::from("q\nBT\n/RMPPF1 9 Tf\n");
    let mut y = 470.0;
    for line in message.lines().take(12) {
        let clipped: String = line.chars().take(80).collect();
        ops.push_str(&format!("1 0 0 1 20 {} Tm\n", format_number(y)));
        ops.push_str(&format!("{} Tj\n", pdf_literal(&clipped)));
        y -= 12.0;
    }
    ops.push_str("ET\nQ\n");
    let content_id = out.add_object(Stream::new(dictionary! {}, encode_ascii_pdf_stream(&ops)));
    let mut resources = Dictionary::new();
    resources.set(
        "Font",
        Object::Dictionary(dictionary! {
            "RMPPF1" => Object::Reference(font_id),
        }),
    );
    out.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 400.into(), 500.into()],
        "Resources" => Object::Dictionary(resources),
        "Contents" => content_id,
    })
}

fn copy_background_page(
    out: &mut Document,
    map: &mut HashMap<ObjectId, ObjectId>,
    src: &Document,
    page_id: ObjectId,
) -> Result<ObjectId, String> {
    let media = page_box(src, page_id, b"MediaBox")
        .or_else(|| page_box(src, page_id, b"CropBox"))
        .unwrap_or([0.0, 0.0, 400.0, 500.0]);
    let mut resources = Dictionary::new();
    if let Some(resource_object) = inherited(src, page_id, b"Resources") {
        let rewritten = rewrite_object(src, out, &resource_object, map);
        resources = match rewritten {
            Object::Dictionary(dict) => dict,
            Object::Reference(id) => out.get_dictionary(id).cloned().unwrap_or_default(),
            _ => Dictionary::new(),
        };
    }
    let contents: Vec<Object> = src
        .get_page_contents(page_id)
        .into_iter()
        .map(|id| Object::Reference(import_object(src, out, id, map)))
        .collect();
    let mut dict = dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Real(media[0]),
            Object::Real(media[1]),
            Object::Real(media[2]),
            Object::Real(media[3]),
        ],
        "Resources" => Object::Dictionary(resources),
    };
    match contents.len() {
        0 => {}
        1 => dict.set("Contents", contents.into_iter().next().unwrap()),
        _ => dict.set("Contents", Object::Array(contents)),
    }
    if let Some(Object::Integer(rotate)) = inherited(src, page_id, b"Rotate")
        .as_ref()
        .map(|o| deref(src, o))
    {
        dict.set("Rotate", *rotate);
    }
    Ok(out.add_object(dict))
}

pub fn render_document(document: &RmdocDocument) -> Result<Vec<u8>, String> {
    let source = match &document.pdf {
        Some(bytes) => Some(
            Document::load_mem(bytes)
                .map_err(|err| format!("cannot read the background PDF: {err}"))?,
        ),
        None => None,
    };
    let background_pages: Vec<ObjectId> = match &source {
        Some(doc) => doc.get_pages().into_values().collect(),
        None => Vec::new(),
    };

    let mut out = Document::with_version("1.4");
    let pages_id = out.new_object_id();
    let mut kids: Vec<ObjectId> = Vec::new();
    let mut import_map: HashMap<ObjectId, ObjectId> = HashMap::new();
    let mut fonts: HashMap<FontKind, ObjectId> = HashMap::new();

    let total = document.pages.len().max(background_pages.len());
    for index in 0..total {
        let (page, bg_index): (Option<&RmdocPage>, Option<usize>) = if index < document.pages.len()
        {
            let page = &document.pages[index];
            (
                if page.version.is_some() {
                    Some(page)
                } else {
                    None
                },
                page.bg_index,
            )
        } else {
            (None, Some(index))
        };
        let background = bg_index.and_then(|idx| background_pages.get(idx).copied());
        let is_v6 = page.and_then(|page| page.version) == Some(PageVersion::V6);
        let page_id = if is_v6 {
            let page = page.expect("V6 pages have a page entry");
            let bytes = page
                .rm
                .as_deref()
                .ok_or_else(|| "V6 page has no .rm data".to_owned())?;
            match rm::parse(bytes).and_then(|scene| build_inked_page(&scene)) {
                Ok(inked) => add_inked_page(
                    &mut out,
                    &mut import_map,
                    source.as_ref(),
                    background,
                    &inked,
                    &mut fonts,
                    pages_id,
                )?,
                Err(err) => add_error_page(
                    &mut out,
                    &format!("Failed to export this page: {err}"),
                    &mut fonts,
                    pages_id,
                ),
            }
        } else if let (Some(src), Some(bg_id)) = (source.as_ref(), background) {
            copy_background_page(&mut out, &mut import_map, src, bg_id)?
        } else {
            let warning = match page.and_then(|page| page.version) {
                Some(PageVersion::V5) => "This page uses a rm v5 format, which is not supported.",
                Some(PageVersion::V3) => "This page uses a rm v3 format, which is not supported.",
                _ => "",
            };
            if warning.is_empty() {
                add_blank_page(&mut out, 400.0, 500.0, pages_id)
            } else {
                add_error_page(&mut out, warning, &mut fonts, pages_id)
            }
        };
        kids.push(page_id);
    }

    let count = kids.len() as i64;
    let pages_dict = dictionary! {
        "Type" => "Pages",
        "Kids" => kids.into_iter().map(Object::Reference).collect::<Vec<_>>(),
        "Count" => count,
    };
    out.set_object(pages_id, pages_dict);
    let catalog_id = out.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    out.trailer.set("Root", catalog_id);

    let mut bytes = Vec::new();
    out.save_to(&mut bytes)
        .map_err(|err| format!("cannot write the PDF: {err}"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rmdoc::rm::{CrdtId, Line, Point, Scene, SceneChild};

    fn point(x: f64, y: f64) -> Point {
        Point {
            x,
            y,
            speed: 0.0,
            width: 16.0,
            direction: 0.0,
            pressure: 128.0,
        }
    }

    #[test]
    fn a_page_without_text_uses_the_screen_bbox() {
        let line = Line {
            tool: 4,
            color: 6,
            thickness_scale: 2.0,
            points: vec![point(0.0, 0.0), point(100.0, 50.0)],
            color_rgba: None,
        };
        let scene = Scene {
            root: Group {
                anchor_id: None,
                anchor_origin_x: None,
                children: vec![SceneChild::Line(line)],
            },
            root_text: None,
        };
        let inked = build_inked_page(&scene).unwrap();
        assert!((inked.w_svg - 1405.0 * SCALE).abs() < 1e-6);
        assert!((inked.h_svg - 1873.0 * SCALE).abs() < 1e-6);
        assert!((inked.x_shift + 702.0 * SCALE).abs() < 1e-6);
        assert_eq!(inked.segments.len(), 1);
        let segment = &inked.segments[0];
        assert_eq!(segment.points.len(), 2);
        assert!((segment.points[0].0 - 702.0 * SCALE).abs() < 1e-6);
        assert!((segment.points[0].1).abs() < 1e-6);
        assert!((segment.width - 3.6 * SCALE).abs() < 1e-6);
        assert_eq!(segment.color, [78, 105, 201, 255]);
    }

    #[test]
    fn groups_move_their_children_by_their_anchor() {
        let inner = Group {
            anchor_id: Some(text::TOP_ANCHOR),
            anchor_origin_x: Some(10.0),
            children: vec![SceneChild::Line(Line {
                tool: 4,
                color: 0,
                thickness_scale: 1.0,
                points: vec![point(0.0, 0.0), point(10.0, 0.0)],
                color_rgba: None,
            })],
        };
        let scene = Scene {
            root: Group {
                anchor_id: None,
                anchor_origin_x: None,
                children: vec![SceneChild::Group(inner)],
            },
            root_text: None,
        };
        let inked = build_inked_page(&scene).unwrap();
        let x0 = inked.segments[0].points[0].0;
        assert!((x0 - (702.0 + 10.0) * SCALE).abs() < 1e-6);
    }

    #[test]
    fn pdf_strings_escape_parentheses_and_backslashes() {
        assert_eq!(pdf_literal("a(b)\\c"), "(a\\(b\\)\\\\c)");
        assert_eq!(pdf_literal("书"), "(?)");
    }

    #[test]
    fn text_anchor_positions_follow_paragraphs() {
        use crate::rmdoc::rm::{RawText, TextItem, TextValue};
        use crate::rmdoc::text;
        let text = RawText {
            items: vec![TextItem {
                item_id: CrdtId { part1: 1, part2: 1 },
                left_id: CrdtId::END_MARKER,
                right_id: CrdtId::END_MARKER,
                deleted_length: 0,
                value: TextValue::Text("ab".to_owned()),
            }],
            styles: std::collections::HashMap::new(),
            pos_x: -100.0,
            pos_y: 200.0,
        };
        let anchors = text::anchor_positions(Some(&text), SCREEN_HEIGHT);
        let y = anchors[&CrdtId { part1: 1, part2: 1 }];
        assert_eq!(y, 200.0 - 88.0);
        assert_eq!(anchors[&text::TOP_ANCHOR], 200.0 - 88.0);
        let paragraphs = text::paragraphs(&text);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(paragraphs[0].text, "ab");
    }
}
