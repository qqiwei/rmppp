//! Rendering for `rmppp books`: breadcrumb, aligned panes, direction arrows.

use super::model::{human_size, suggestion, Direction, Node, Side};
use super::App;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const GAP: u16 = 3;
const SELECTED_ACTIVE: Color = Color::Rgb(38, 56, 84);
const SELECTED_OTHER: Color = Color::Rgb(30, 33, 40);
const SELECTED_BG: Color = SELECTED_ACTIVE;

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    if area.height < 6 || area.width < 20 {
        if area.height > 0 {
            frame.buffer_mut().set_stringn(
                area.x,
                area.y,
                fit("terminal too small for rmppp books", area.width as usize),
                area.width as usize,
                Style::new().fg(Color::LightRed),
            );
        }
        return;
    }
    let [crumbs, header, list, status, help] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);

    let buffer = frame.buffer_mut();
    draw_crumbs(buffer, crumbs, app);
    draw_header(buffer, header, app);
    draw_list(buffer, list, app);
    draw_status(buffer, status, app);
    draw_help(buffer, help);
}

fn draw_crumbs(buffer: &mut Buffer, area: Rect, app: &App) {
    fill(buffer, area.x, area.y, area.width, Style::default());
    fill(buffer, area.x, area.y + 1, area.width, Style::default());
    let Some(node) = app.selected_node() else {
        buffer.set_stringn(
            area.x,
            area.y,
            "  (empty)",
            area.width as usize,
            Style::new().fg(Color::DarkGray),
        );
        return;
    };

    crumb_line(
        buffer,
        area,
        0,
        "device",
        &device_path(app, node),
        app.active == Side::Device,
        node.item(Side::Device).is_some(),
    );
    crumb_line(
        buffer,
        area,
        1,
        "local",
        &local_path(app, node),
        app.active == Side::Local,
        node.item(Side::Local).is_some(),
    );
}

fn crumb_line(
    buffer: &mut Buffer,
    area: Rect,
    offset: u16,
    label: &str,
    path: &str,
    active: bool,
    present: bool,
) {
    let y = area.y + offset;
    let label_style = if active {
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let path_style = if !present {
        Style::new().fg(Color::DarkGray)
    } else if active {
        Style::new().fg(Color::White)
    } else {
        Style::new().fg(Color::Gray)
    };
    let width = area.width as usize;
    buffer.set_stringn(area.x, y, format!("{label:<7}"), width, label_style);
    let suffix = if present {
        String::new()
    } else {
        "   (not on this side)".to_owned()
    };
    let text = format!("{path}{suffix}");
    let text_width = width.saturating_sub(7);
    buffer.set_stringn(
        area.x + 7,
        y,
        fit(&text, text_width),
        text_width,
        path_style,
    );
}

fn draw_header(buffer: &mut Buffer, area: Rect, app: &App) {
    let (left, gap, right) = panes(area);
    fill(buffer, area.x, area.y, area.width, Style::default());
    let device_root = if app.lib.device_prefix().is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", app.lib.device_prefix())
    };
    let local_root = app.lib.root.display().to_string();
    title(
        buffer,
        left,
        &format!(" DEVICE  {device_root}"),
        app.active == Side::Device,
    );
    title(
        buffer,
        right,
        &format!(" LOCAL  {local_root}"),
        app.active == Side::Local,
    );
    let x = gap.x + gap.width / 2;
    buffer.set_stringn(x, area.y, "│", 1, Style::new().fg(Color::Rgb(70, 70, 70)));
}

fn title(buffer: &mut Buffer, area: Rect, text: &str, active: bool) {
    let style = if active {
        Style::new()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(Color::Gray).bg(Color::Rgb(28, 28, 28))
    };
    fill(buffer, area.x, area.y, area.width, style);
    buffer.set_stringn(
        area.x,
        area.y,
        fit(text, area.width as usize),
        area.width as usize,
        style,
    );
}

fn draw_list(buffer: &mut Buffer, area: Rect, app: &App) {
    fill(buffer, area.x, area.y, area.width, Style::default());
    if app.rows.is_empty() {
        buffer.set_stringn(
            area.x + 1,
            area.y,
            "empty; expand a folder with enter or check the roots",
            area.width as usize,
            Style::new().fg(Color::DarkGray),
        );
        return;
    }
    let (left, gap, right) = panes(area);
    let (start, end) = window(app.selected, app.rows.len(), area.height as usize);
    for (line, index) in (start..end).enumerate() {
        let y = area.y + line as u16;
        let Some(row) = app.rows.get(index) else {
            continue;
        };
        let Some(node) = app.tree.node_at(&row.path) else {
            continue;
        };
        let cell = Cell {
            node,
            depth: row.depth,
            selected: index == app.selected,
        };
        draw_cell(buffer, left, y, &cell, Side::Device, app);
        draw_cell(buffer, right, y, &cell, Side::Local, app);
        fill(buffer, gap.x, y, gap.width, Style::default());
        if let Some((direction, actual)) = arrow(app, node) {
            let style = if actual {
                Style::new()
                    .fg(Color::LightGreen)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(Color::Yellow)
            };
            buffer.set_stringn(gap.x + gap.width / 2, y, direction.arrow(), 1, style);
        }
    }
}

struct Cell<'a> {
    node: &'a Node,
    depth: usize,
    selected: bool,
}

fn draw_cell(buffer: &mut Buffer, area: Rect, y: u16, cell: &Cell<'_>, side: Side, app: &App) {
    let node = cell.node;
    let depth = cell.depth;
    let selected = cell.selected;
    let active = app.active == side;
    let base = if selected {
        if active {
            Style::new().fg(Color::White).bg(SELECTED_BG)
        } else {
            Style::new().fg(Color::Gray).bg(SELECTED_OTHER)
        }
    } else {
        Style::default()
    };
    fill(buffer, area.x, y, area.width, base);

    let Some(item) = node.item(side) else {
        let label = format!("{}{}  {}", " ".repeat(depth * app.indent), "", node.name());
        buffer.set_stringn(
            area.x,
            y,
            fit(&label, area.width as usize),
            area.width as usize,
            base.fg(Color::DarkGray),
        );
        return;
    };

    let mut style = base;
    if node.dir {
        style = style.fg(Color::LightBlue).add_modifier(Modifier::BOLD);
    }
    if selected && active {
        style = style.add_modifier(Modifier::BOLD);
    }

    let marker = if node.dir {
        if node.expanded {
            "▾ "
        } else {
            "▸ "
        }
    } else if side == Side::Device && node.device.as_ref().is_some_and(|item| item.annotated) {
        "✎ "
    } else {
        "  "
    };
    let label = format!(
        "{}{}{}",
        " ".repeat(depth * app.indent),
        marker,
        item.label()
    );

    let size = item
        .size
        .filter(|_| !node.dir)
        .map(human_size)
        .unwrap_or_default();
    let size_width = size.width();
    let reserve = if size_width == 0 { 0 } else { size_width + 1 };
    let label_width = (area.width as usize).saturating_sub(reserve);
    buffer.set_stringn(area.x, y, fit(&label, label_width), label_width, style);
    if size_width > 0 {
        let x = area.x + area.width.saturating_sub(size_width as u16);
        buffer.set_stringn(x, y, &size, size_width, base.fg(Color::Gray));
    }
}

fn arrow(app: &App, node: &Node) -> Option<(Direction, bool)> {
    if let Some(direction) = app.copies.get(&node.rel()) {
        return Some((*direction, true));
    }
    suggestion(node).map(|direction| (direction, false))
}

fn draw_status(buffer: &mut Buffer, area: Rect, app: &App) {
    fill(buffer, area.x, area.y, area.width, Style::default());
    let style = if app.status_error {
        Style::new()
            .fg(Color::LightRed)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(Color::White)
    };
    let text = format!("  {}", app.status);
    buffer.set_stringn(
        area.x,
        area.y,
        fit(&text, area.width as usize),
        area.width as usize,
        style,
    );
}

fn draw_help(buffer: &mut Buffer, area: Rect) {
    fill(buffer, area.x, area.y, area.width, Style::default());
    let text = "  ←/→ pane   ctrl+←/→ copy   ↑/↓ move   enter fold   \
                ctrl+d delete (twice)   r refresh   q quit";
    buffer.set_stringn(
        area.x,
        area.y,
        fit(text, area.width as usize),
        area.width as usize,
        Style::new().fg(Color::DarkGray),
    );
}

fn panes(area: Rect) -> (Rect, Rect, Rect) {
    let gap = GAP.min(area.width);
    let usable = area.width.saturating_sub(gap);
    let left_width = usable / 2;
    let right_width = usable - left_width;
    (
        Rect {
            x: area.x,
            y: area.y,
            width: left_width,
            height: area.height,
        },
        Rect {
            x: area.x + left_width,
            y: area.y,
            width: gap,
            height: area.height,
        },
        Rect {
            x: area.x + left_width + gap,
            y: area.y,
            width: right_width,
            height: area.height,
        },
    )
}

fn device_path(app: &App, node: &Node) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !app.lib.device_prefix().is_empty() {
        parts.push(app.lib.device_prefix().to_owned());
    }
    if !node.parent.is_empty() {
        parts.push(node.parent.clone());
    }
    parts.push(tail(node, Side::Device));
    format!("/{}", parts.join("/"))
}

fn local_path(app: &App, node: &Node) -> String {
    let mut path = app.lib.root.clone();
    if !node.parent.is_empty() {
        path = path.join(&node.parent);
    }
    path.join(tail(node, Side::Local)).display().to_string()
}

fn tail(node: &Node, side: Side) -> String {
    match node.item(side) {
        Some(item) => item.label(),
        None => node.name(),
    }
}

fn fill(buffer: &mut Buffer, x: u16, y: u16, width: u16, style: Style) {
    for column in x..x + width {
        let cell = &mut buffer[(column, y)];
        cell.set_symbol(" ");
        cell.set_style(style);
    }
}

/// Keep the cursor visible; with less than a screenful, start at the top.
fn window(selected: usize, length: usize, height: usize) -> (usize, usize) {
    if height == 0 || length <= height {
        return (0, length.min(height));
    }
    let offset = selected.saturating_sub(height / 2).min(length - height);
    (offset, offset + height)
}

fn fit(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.width() <= width {
        return text.to_owned();
    }
    let mut fitted = String::new();
    let mut used = 0;
    for character in text.chars() {
        let character_width = character.width().unwrap_or(0);
        if used + character_width + 1 > width {
            break;
        }
        fitted.push(character);
        used += character_width;
    }
    fitted.push('…');
    fitted
}
