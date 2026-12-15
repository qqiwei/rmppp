//! Text items and anchors, ported from `rmscene.text`.
//!
//! rmdocs draws the root text block and, more importantly for positioning,
//! uses text character ids as vertical anchors for groups of strokes.

use super::rm::{order_text_items, CrdtId, RawText, TextItem, TextValue};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct Paragraph {
    pub start_id: CrdtId,
    pub char_ids: Vec<CrdtId>,
    pub text: String,
    pub style: u32,
}

pub const STYLE_PLAIN: u32 = 1;
pub const STYLE_HEADING: u32 = 2;
pub const STYLE_BOLD: u32 = 3;
pub const STYLE_BULLET: u32 = 4;
pub const STYLE_BULLET2: u32 = 5;
pub const STYLE_CHECKBOX: u32 = 6;
pub const STYLE_CHECKBOX_CHECKED: u32 = 7;
pub const TEXT_TOP_Y: f64 = -88.0;

/// Top and bottom text anchors used by reMarkable for groups that are not
/// anchored to a specific character.
pub const TOP_ANCHOR: CrdtId = CrdtId {
    part1: 0,
    part2: 281_474_976_710_654,
};
pub const BOTTOM_ANCHOR: CrdtId = CrdtId {
    part1: 0,
    part2: 281_474_976_710_655,
};

pub fn line_height(style: u32) -> f64 {
    match style {
        STYLE_BULLET | STYLE_BULLET2 | STYLE_CHECKBOX | STYLE_CHECKBOX_CHECKED => 35.0,
        STYLE_PLAIN | STYLE_BOLD => 70.0,
        STYLE_HEADING => 150.0,
        _ => 70.0,
    }
}

struct ExpandedChar {
    item_id: CrdtId,
    left_id: CrdtId,
    right_id: CrdtId,
    value: TextValue,
}

fn expand_item(item: &TextItem, out: &mut Vec<ExpandedChar>) {
    match &item.value {
        TextValue::Format => {
            out.push(ExpandedChar {
                item_id: item.item_id,
                left_id: item.left_id,
                right_id: item.right_id,
                value: item.value.clone(),
            });
        }
        TextValue::Text(text) => {
            let chars: Vec<TextValue> = if item.deleted_length > 0 {
                if !text.is_empty() {
                    return;
                }
                vec![TextValue::Text(String::new()); item.deleted_length as usize]
            } else {
                text.chars()
                    .map(|character| TextValue::Text(character.to_string()))
                    .collect()
            };
            if chars.is_empty() {
                return;
            }
            let mut item_id = item.item_id;
            let mut left_id = item.left_id;
            let last = chars.len() - 1;
            for (index, value) in chars.into_iter().enumerate() {
                let right_id = if index == last {
                    item.right_id
                } else {
                    CrdtId {
                        part1: item_id.part1,
                        part2: item_id.part2 + 1,
                    }
                };
                out.push(ExpandedChar {
                    item_id,
                    left_id,
                    right_id,
                    value,
                });
                left_id = item_id;
                item_id = CrdtId {
                    part1: item_id.part1,
                    part2: item_id.part2 + 1,
                };
            }
        }
    }
}

fn ordered_values(text: &RawText) -> Vec<(CrdtId, TextValue)> {
    let mut expanded = Vec::new();
    for item in &text.items {
        expand_item(item, &mut expanded);
    }
    let wrapped: Vec<TextItem> = expanded
        .iter()
        .map(|item| TextItem {
            item_id: item.item_id,
            left_id: item.left_id,
            right_id: item.right_id,
            deleted_length: 0,
            value: item.value.clone(),
        })
        .collect();
    order_text_items(&wrapped)
        .into_iter()
        .filter_map(|index| {
            expanded
                .get(index)
                .map(|item| (item.item_id, item.value.clone()))
        })
        .collect()
}

/// Port of `TextDocument.from_scene_item`.
pub fn paragraphs(text: &RawText) -> Vec<Paragraph> {
    let mut keys = ordered_values(text);
    let style_of = |id: CrdtId| text.styles.get(&id).copied().unwrap_or(STYLE_PLAIN);
    let mut result = Vec::new();
    while !keys.is_empty() {
        let start_id = if matches!(keys.first().map(|(_, value)| value), Some(TextValue::Text(s)) if s == "\n")
        {
            keys.remove(0).0
        } else {
            CrdtId::END_MARKER
        };
        let mut content = String::new();
        let mut char_ids = Vec::new();
        while let Some((id, value)) = keys.first().cloned() {
            match &value {
                TextValue::Format => {
                    keys.remove(0);
                }
                TextValue::Text(character) if character == "\n" => break,
                TextValue::Text(character) => {
                    content.push_str(character);
                    char_ids.push(id);
                    keys.remove(0);
                }
            }
        }
        result.push(Paragraph {
            start_id,
            char_ids,
            text: content,
            style: style_of(start_id),
        });
    }
    result
}

/// Port of rmdocs' `build_anchor_pos`: paragraph starts and every character
/// id point at that paragraph's vertical position.
pub fn anchor_positions(text: Option<&RawText>, screen_height: f64) -> HashMap<CrdtId, f64> {
    let mut anchor_pos = HashMap::new();
    match text {
        Some(text) => {
            let paragraphs = paragraphs(text);
            let mut ypos = text.pos_y + TEXT_TOP_Y;
            let top = ypos;
            for paragraph in &paragraphs {
                anchor_pos.insert(paragraph.start_id, ypos);
                for &char_id in &paragraph.char_ids {
                    anchor_pos.insert(char_id, ypos);
                }
                ypos += line_height(paragraph.style);
            }
            let bottom = ypos;
            anchor_pos.insert(TOP_ANCHOR, top);
            anchor_pos.insert(BOTTOM_ANCHOR, bottom);
        }
        None => {
            anchor_pos.insert(TOP_ANCHOR, 0.0);
            anchor_pos.insert(BOTTOM_ANCHOR, screen_height);
        }
    }
    anchor_pos
}
