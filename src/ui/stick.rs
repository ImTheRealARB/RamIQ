//! The memory stick: installed memory drawn to scale as a circuit board.
//!
//! One gigabyte has the same width everywhere. From the left: a chip for every app (its area is
//! its share), then Windows, drivers, compressed memory. What is available is board without
//! chips: first the cache, printed as an empty socket, then free memory. The gold contacts below
//! are the scale, and the bright ones are the memory still to be had.

use std::collections::HashMap;
use std::f32::consts::FRAC_PI_2;

use eframe::egui::{self, Align2, Color32, CursorIcon, Painter, Pos2, Rect, Rounding, Sense, Shape, Stroke, Ui, Vec2};

use super::theme::{self, mix, sp, stick, ty, with_alpha, Palette};
use super::{widgets, Face};
use crate::format::fmt_bytes;
use crate::memory::{Breakdown, MemorySnapshot, ProcessGroup, GB};

const RULER_H: f32 = 22.0;
const CONTACT_H: f32 = 17.0;
const GAP: f32 = 4.0;
/// Chips smaller than this (in square pixels) are put together into one.
const MIN_CHIP: f32 = 900.0;

pub struct Stick<'a> {
    pub snap: &'a MemorySnapshot,
    pub parts: &'a Breakdown,
    pub faces: &'a HashMap<String, Face>,
    pub selected: Option<&'a str>,
}

/// One rectangle of the app area.
struct Chip {
    /// The program, or `None` for "all the small ones".
    key: Option<String>,
    label: String,
    bytes: u64,
}

impl Stick<'_> {
    /// Draws the stick and returns the program that was clicked. `order` keeps the chips in place
    /// from one frame to the next.
    pub fn show(&self, ui: &mut Ui, p: &Palette, order: &mut Vec<String>, height: f32) -> Option<String> {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
        let board = rect.with_max_y(rect.bottom() - RULER_H);
        let area = Rect::from_min_max(
            board.min + Vec2::new(14.0, 11.0),
            board.max - Vec2::new(14.0, CONTACT_H + 9.0),
        );
        let total = self.parts.total().max(1) as f32;
        let x_at = |bytes: u64| area.left() + bytes as f32 / total * area.width();
        let used = self.parts.total() - self.parts.cache - self.parts.free;

        let painter = ui.painter().clone();
        paint_board(&painter, p, board);
        paint_contacts(&painter, p, board, area, x_at(used));
        paint_ruler(&painter, p, rect, area, self.parts.total());

        let mut clicked = None;
        let mut from = 0u64;
        let mut region = |bytes: u64| {
            let r = Rect::from_min_max(Pos2::new(x_at(from), area.top()), Pos2::new(x_at(from + bytes), area.bottom()));
            from += bytes;
            r
        };

        // Apps.
        let apps = region(self.parts.apps);
        let chips = self.chips(order, apps.area());
        let sizes: Vec<f32> = chips.iter().map(|c| c.bytes as f32).collect();
        for (chip, target) in chips.iter().zip(squarify(&sizes, apps)) {
            let name = chip.key.as_deref().unwrap_or("*");
            let r = glide(ui, name, target).shrink(GAP * 0.5);
            if r.width() < 2.0 || r.height() < 2.0 {
                continue;
            }
            let id = ui.id().with(("chip", name));
            // Not reachable with Tab: the list below has the same apps in a better order for it.
            let resp = ui.interact(r, id, Sense { click: chip.key.is_some(), drag: false, focusable: false });
            let face = chip.key.as_ref().and_then(|k| self.faces.get(k));
            let mut fill = face.map_or(stick::CHIP, |f| mix(stick::CHIP, f.color, 0.24));
            let chosen = chip.key.is_some() && chip.key.as_deref() == self.selected;
            if resp.hovered() && chip.key.is_some() {
                fill = mix(fill, Color32::WHITE, 0.10);
            }
            paint_chip(&painter, r, fill, chosen);
            paint_label(ui, r.shrink(8.0), face, &chip.label, chip.bytes, stick::CHIP_TEXT, stick::CHIP_TEXT2);
            if resp.clicked() {
                clicked = chip.key.clone();
            }
            if chip.key.is_some() {
                resp.clone().on_hover_cursor(CursorIcon::PointingHand);
            }
            match chip.key {
                Some(_) => tip(resp, p, &chip.label, chip.bytes, total, ""),
                None => tip(resp, p, "Small apps", chip.bytes, total, "All of them are in the list below."),
            }
        }

        // The rest of what is in use.
        for (label, bytes, why) in [
            ("Windows", self.parts.windows, "Windows itself: the desktop, search, Defender and its services."),
            ("Shared", self.parts.shared, "Memory several programs use together, and what the graphics chip borrows if it has none of its own. It belongs to no single app."),
            ("Drivers", self.parts.drivers, "What drivers and the Windows core hold. It can never move to disk."),
            ("Compressed", self.parts.compressed, "Pages of quiet apps that Windows has squeezed to save room. Much faster than moving them to disk."),
        ] {
            let r = glide(ui, label, region(bytes)).shrink2(Vec2::splat(GAP * 0.5));
            if r.width() < 1.0 {
                continue;
            }
            let resp = ui.interact(r, ui.id().with(label), Sense::hover());
            let fill = if resp.hovered() { mix(stick::PACKAGE, Color32::WHITE, 0.08) } else { stick::PACKAGE };
            paint_chip(&painter, r, fill, false);
            paint_label(ui, r.shrink2(Vec2::new(8.0, 8.0)), None, label, bytes, stick::CHIP_TEXT, stick::CHIP_TEXT2);
            tip(resp, p, label, bytes, total, why);
        }

        // What is available.
        let known = self.snap.lists.is_ok();
        let cache = glide(ui, "cache", region(self.parts.cache)).shrink(GAP * 0.5);
        if cache.width() >= 3.0 {
            let resp = ui.interact(cache, ui.id().with("cache"), Sense::hover());
            paint_socket(&painter, cache);
            let label = if known { "Cache" } else { "Available" };
            paint_label(ui, cache.shrink(9.0), None, label, self.parts.cache, stick::PRINT, stick::PRINT);
            let why = if known {
                "Files Windows keeps ready in case you open them again. It gives this memory up at once when an app needs it, so it counts as available."
            } else {
                "Windows did not say how much of this is cache."
            };
            tip(resp, p, label, self.parts.cache, total, why);
        }
        let free = glide(ui, "free", region(self.parts.free)).shrink(GAP * 0.5);
        if known && free.width() >= 3.0 {
            let resp = ui.interact(free, ui.id().with("free"), Sense::hover());
            paint_traces(&painter, free);
            paint_label(ui, free.shrink2(Vec2::new(5.0, 9.0)), None, "Free", self.parts.free, stick::PRINT, stick::PRINT);
            tip(resp, p, "Free", self.parts.free, total, "Holds nothing at all right now.");
        }
        clicked
    }

    /// The apps as chips, large ones first, with the small ones put together at the end.
    fn chips(&self, order: &mut Vec<String>, area: f32) -> Vec<Chip> {
        let is_windows = |g: &ProcessGroup| {
            self.faces.get(&g.key).map_or_else(|| crate::apps::is_protected_name(&g.key), |f| f.info.is_windows)
        };
        let apps: HashMap<&str, &ProcessGroup> = self
            .snap
            .groups
            .iter()
            .filter(|g| !g.is_compression_store() && !is_windows(g))
            .map(|g| (g.key.as_str(), g))
            .collect();
        settle(order, &self.snap.groups, |key| apps.get(key).map(|g| g.ram_bytes));

        let sum: u64 = apps.values().map(|g| g.ram_bytes).sum();
        let min_bytes = (MIN_CHIP / area.max(1.0) * sum as f32) as u64;
        let mut chips = Vec::new();
        let (mut rest, mut rest_bytes) = (0usize, 0u64);
        for key in order.iter() {
            let g = apps[key.as_str()];
            if g.ram_bytes < min_bytes.max(1) {
                rest += 1;
                rest_bytes += g.ram_bytes;
                continue;
            }
            chips.push(Chip {
                key: Some(key.clone()),
                label: self.faces.get(key).map_or_else(|| g.name.clone(), |f| f.info.title.clone()),
                bytes: g.ram_bytes,
            });
        }
        if rest > 0 {
            chips.push(Chip { key: None, label: format!("+{rest}"), bytes: rest_bytes });
        }
        chips
    }
}

/// Keeps `order` sorted by size but lets two neighbours swap only when the smaller one has grown
/// clearly larger. Without this, two apps of similar size would trade places every two seconds.
fn settle(order: &mut Vec<String>, groups: &[ProcessGroup], size: impl Fn(&str) -> Option<u64>) {
    order.retain(|key| size(key).is_some());
    for g in groups {
        if size(&g.key).is_some() && !order.contains(&g.key) {
            order.push(g.key.clone());
        }
    }
    let bytes = |key: &String| size(key).unwrap_or(0);
    for i in 1..order.len() {
        let mut j = i;
        while j > 0 && bytes(&order[j]) > bytes(&order[j - 1]) + bytes(&order[j - 1]) / 8 {
            order.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// Squarified treemap (Bruls, Huizing and van Wijk): fills `area` with one rectangle per value,
/// each with exactly its share of the area and as close to a square as possible.
fn squarify(values: &[f32], area: Rect) -> Vec<Rect> {
    let sum: f32 = values.iter().sum();
    let mut out = Vec::with_capacity(values.len());
    if sum <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return vec![Rect::from_min_size(area.min, Vec2::ZERO); values.len()];
    }
    let scale = area.area() / sum;
    let mut left = area;
    let mut start = 0;
    while start < values.len() {
        let side = left.width().min(left.height()).max(0.001);
        // Grow the row while its worst shape keeps getting better.
        let worst = |row: &[f32]| {
            let s: f32 = row.iter().sum::<f32>() * scale;
            row.iter().map(|v| (v * scale).max(0.001)).fold(0.0f32, |w, a| w.max(side * side * a / (s * s)).max(s * s / (side * side * a)))
        };
        let mut end = start + 1;
        while end < values.len() && worst(&values[start..=end]) <= worst(&values[start..end]) {
            end += 1;
        }
        let row = &values[start..end];
        let thick = row.iter().sum::<f32>() * scale / side;
        let wide = left.width() >= left.height();
        let mut at = left.min;
        for v in row {
            let long = v * scale / thick.max(0.001);
            let size = if wide { Vec2::new(thick, long) } else { Vec2::new(long, thick) };
            out.push(Rect::from_min_size(at, size));
            if wide { at.y += long } else { at.x += long }
        }
        if wide { left.min.x += thick } else { left.min.y += thick }
        start = end;
    }
    out
}

/// Moves a rectangle smoothly to its new place.
fn glide(ui: &Ui, name: &str, to: Rect) -> Rect {
    let id = ui.id().with(("glide", name));
    // An animation redraws the window 20 times. The small changes of every snapshot are not worth
    // that, so they are shown at once and only a visible move is animated.
    let from = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or(id, to), to));
    let far = |a: Pos2, b: Pos2| (a - b).abs().max_elem() > 6.0;
    let moving = ui.data(|d| d.get_temp::<f64>(id.with("until"))).is_some_and(|t| ui.input(|i| i.time) < t);
    let start = far(from.min, to.min) || far(from.max, to.max);
    if start {
        let end = ui.input(|i| i.time) + 0.35;
        ui.data_mut(|d| d.insert_temp(id.with("until"), end));
    }
    let seconds = if start || moving { 0.35 } else { 0.0 };
    let ease = |n: u8, v: f32| ui.ctx().animate_value_with_time(id.with(n), v, seconds);
    Rect::from_min_max(Pos2::new(ease(0, to.min.x), ease(1, to.min.y)), Pos2::new(ease(2, to.max.x), ease(3, to.max.y)))
}

fn tip(resp: egui::Response, p: &Palette, label: &str, bytes: u64, total: f32, why: &str) {
    resp.on_hover_ui_at_pointer(|ui| {
        ui.horizontal(|ui| {
            ui.label(theme::strong(label, ty::BODY, p.text));
            ui.label(theme::din(fmt_bytes(bytes), ty::BODY, p.text));
            ui.label(theme::text(format!("{:.0}%", bytes as f32 / total * 100.0), ty::SMALL, p.text3));
        });
        if !why.is_empty() {
            ui.label(theme::text(why, ty::SMALL, p.text2));
        }
    });
}

// ------------------------------------------------------------------------------------------------
// Painting
// ------------------------------------------------------------------------------------------------

fn paint_board(painter: &Painter, p: &Palette, board: Rect) {
    painter.rect_filled(board, Rounding::same(4.0), p.board);
    // A thin light edge on top and a dark one below give the board its thickness.
    let inside = board.shrink2(Vec2::new(4.0, 0.0));
    painter.hline(inside.x_range(), board.top() + 0.5, Stroke::new(1.0_f32, with_alpha(Color32::WHITE, 46)));
    painter.hline(inside.x_range(), board.bottom() - 0.5, Stroke::new(1.0_f32, with_alpha(Color32::BLACK, 90)));
    // The half-round notches where the clips of the slot hold it.
    let y = board.top() + board.height() * 0.42;
    for x in [board.left(), board.right()] {
        painter.circle_filled(Pos2::new(x, y), 6.0, p.bg);
    }
}

fn paint_contacts(painter: &Painter, p: &Palette, board: Rect, area: Rect, used_to: f32) {
    let n = (area.width() / 11.0).floor().max(8.0);
    let pitch = area.width() / n;
    let top = board.bottom() - CONTACT_H;
    // The key: a gap off the middle, so a stick only fits one way round.
    let key = (n * 0.54).floor();
    for i in 0..n as usize {
        let x = area.left() + (i as f32 + 0.5) * pitch;
        if i as f32 == key {
            let gap = Rect::from_center_size(Pos2::new(x, board.bottom() - 6.0), Vec2::new(pitch * 0.8, 13.0));
            painter.rect_filled(gap, Rounding { nw: 4.0, ne: 4.0, sw: 0.0, se: 0.0 }, p.bg);
            continue;
        }
        let contact = Rect::from_min_max(
            Pos2::new(x - pitch * 0.32, top),
            Pos2::new(x + pitch * 0.32, board.bottom() - 1.0),
        );
        let color = if x >= used_to { stick::GOLD } else { stick::GOLD_DULL };
        painter.rect_filled(contact, Rounding { nw: 1.5, ne: 1.5, sw: 0.0, se: 0.0 }, color);
    }
}

fn paint_ruler(painter: &Painter, p: &Palette, rect: Rect, area: Rect, total: u64) {
    let gb = total as f32 / GB as f32;
    let px = area.width() / gb.max(0.1);
    // The finest step whose labels stay apart.
    let step = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0].into_iter().find(|s| s * px >= 64.0).unwrap_or(128.0);
    let font = theme::din_font(ty::SMALL);
    let y = rect.bottom() - 2.0;
    let mut at = step;
    painter.text(Pos2::new(area.left(), y), Align2::LEFT_BOTTOM, "0", font.clone(), p.text3);
    while at * px < area.width() - 58.0 {
        painter.text(Pos2::new(area.left() + at * px, y), Align2::CENTER_BOTTOM, format!("{at}"), font.clone(), p.text3);
        at += step;
    }
    painter.text(Pos2::new(area.right(), y), Align2::RIGHT_BOTTOM, format!("{gb:.1} GB"), font, p.text3);
}

fn paint_chip(painter: &Painter, r: Rect, fill: Color32, chosen: bool) {
    let round = Rounding::same(3.0);
    // The legs, soldered to the board above and below.
    if r.width() > 22.0 && r.height() > 22.0 {
        let n = ((r.width() - 12.0) / 8.0).floor();
        let first = r.center().x - (n - 1.0) * 4.0;
        for i in 0..n as usize {
            for y in [r.top(), r.bottom()] {
                let leg = Rect::from_center_size(Pos2::new(first + i as f32 * 8.0, y), Vec2::new(3.0, 3.6));
                painter.rect_filled(leg, Rounding::ZERO, with_alpha(stick::GOLD, 150));
            }
        }
    }
    painter.rect_filled(r, round, fill);
    let inner = r.shrink2(Vec2::new(3.0, 0.5));
    painter.hline(inner.x_range(), inner.top(), Stroke::new(1.0_f32, with_alpha(Color32::WHITE, 34)));
    painter.hline(inner.x_range(), inner.bottom(), Stroke::new(1.0_f32, with_alpha(Color32::BLACK, 90)));
    if chosen {
        painter.rect_stroke(r.expand(1.0), Rounding::same(4.0), Stroke::new(2.5_f32, stick::GOLD));
    }
}

/// An empty place for a chip: the printed outline and its rows of pads.
fn paint_socket(painter: &Painter, r: Rect) {
    painter.rect(r, Rounding::same(3.0), with_alpha(Color32::BLACK, 30), Stroke::new(1.0_f32, with_alpha(stick::PRINT, 120)));
    if r.width() < 24.0 {
        return;
    }
    let n = ((r.width() - 12.0) / 8.0).floor();
    let first = r.center().x - (n - 1.0) * 4.0;
    for i in 0..n as usize {
        for y in [r.top() + 4.0, r.bottom() - 4.0] {
            let pad = Rect::from_center_size(Pos2::new(first + i as f32 * 8.0, y), Vec2::new(3.0, 4.0));
            painter.rect_filled(pad, Rounding::ZERO, with_alpha(stick::GOLD, 120));
        }
    }
}

/// Bare board: a few copper tracks that end in round holes.
fn paint_traces(painter: &Painter, r: Rect) {
    let painter = painter.with_clip_rect(r);
    let color = with_alpha(Color32::WHITE, 26);
    for i in 0..6 {
        let y = r.top() + r.height() * (0.50 + 0.085 * i as f32);
        let bend = r.right() - 12.0 - i as f32 * 9.0 - r.width() * 0.22;
        let end = Pos2::new(bend + 14.0, y + 14.0);
        painter.add(Shape::line(vec![Pos2::new(r.left(), y), Pos2::new(bend, y), end], Stroke::new(1.5_f32, color)));
        painter.circle_stroke(end + Vec2::splat(2.0), 2.6, Stroke::new(1.4_f32, color));
    }
}

/// Icon, name and size, as many of them as fit. Narrow columns get their text turned sideways.
fn paint_label(ui: &Ui, r: Rect, face: Option<&Face>, label: &str, bytes: u64, color: Color32, color2: Color32) {
    let painter = ui.painter();
    let size = fmt_bytes(bytes);
    let icon = |at: Rect| {
        if let Some(tex) = face.and_then(|f| f.icon.as_ref()) {
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.image(tex.id(), at, uv, Color32::WHITE);
        }
    };
    let (w, h) = (r.width(), r.height());
    // An app name may be cut, because its icon still says what it is. Other names must fit.
    let width = |text: &str, font| ui.painter().layout_no_wrap(text.into(), font, color).size().x;
    let name_w = width(label, theme::strong_font(ty::SMALL));
    let has_icon = face.is_some_and(|f| f.icon.is_some());
    if h >= 34.0 && (w >= name_w || (w >= 58.0 && has_icon)) {
        let name = widgets::one_line(ui, label, theme::strong_font(ty::SMALL), color, w);
        let value = widgets::one_line(ui, &size, theme::din_font(ty::SMALL), color2, w);
        let text_h = name.size().y + value.size().y;
        if h >= text_h + 24.0 {
            let side = (h - text_h - 8.0).clamp(16.0, 30.0);
            icon(Rect::from_min_size(r.min, Vec2::splat(side)));
        }
        let y = if face.is_some() { r.bottom() - text_h + 2.0 } else { r.top() };
        painter.galley(Pos2::new(r.left(), y), name.clone(), color);
        if width(&size, theme::din_font(ty::SMALL)) <= w + 4.0 {
            painter.galley(Pos2::new(r.left(), y + name.size().y), value, color2);
        }
    } else if has_icon {
        // Small chips give the icon nearly all their room.
        let side = (w.min(h) + 8.0).min(26.0);
        if side >= 12.0 {
            icon(Rect::from_center_size(r.center(), Vec2::splat(side)));
        }
    } else if (face.is_some() || label.starts_with('+')) && w >= 8.0 && h >= 8.0 {
        // No icon and no room for the name: its first letter, or the number of small apps.
        let short = if face.is_some() { label.get(..1).unwrap_or("") } else { label };
        painter.text(r.center(), Align2::CENTER_CENTER, short, theme::strong_font(ty::SMALL), color2);
    } else if w >= 6.0 && h >= 60.0 {
        // The size goes first when there is no room for both: the ruler below shows it too.
        let both = format!("{label}  {size}");
        let text = if width(&both, theme::strong_font(ty::SMALL)) <= h { &both } else { label };
        let text = widgets::one_line(ui, text, theme::strong_font(ty::SMALL), color, h);
        // Turned a quarter to the left, it reads from bottom to top.
        let at = Pos2::new(r.center().x - text.size().y * 0.5, r.bottom());
        if text.size().y <= w + sp::MD {
            painter.add(egui::epaint::TextShape::new(at, text, color).with_angle(-FRAC_PI_2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chip_gets_its_exact_share_and_none_overlap() {
        let area = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(500.0, 150.0));
        let values = [900.0, 640.0, 410.0, 180.0, 90.0, 40.0, 12.0];
        let rects = squarify(&values, area);
        let sum: f32 = values.iter().sum();
        for (v, r) in values.iter().zip(&rects) {
            assert!((r.area() / area.area() - v / sum).abs() < 0.001, "{v}: {r:?}");
            assert!(area.expand(0.1).contains_rect(*r));
        }
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                let both = a.intersect(*b);
                assert!(both.width().max(0.0) * both.height().max(0.0) < 0.5, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn nothing_to_show_is_not_a_crash() {
        assert!(squarify(&[], Rect::from_min_size(Pos2::ZERO, Vec2::splat(10.0))).is_empty());
        assert_eq!(squarify(&[0.0, 0.0], Rect::NOTHING).len(), 2);
    }

    #[test]
    fn chips_only_trade_places_after_a_clear_change() {
        let groups = |a: u64, b: u64| {
            vec![ProcessGroup::for_test("a.exe", vec![1], a), ProcessGroup::for_test("b.exe", vec![2], b)]
        };
        let mut order = Vec::new();
        let mut run = |a: u64, b: u64| {
            let g = groups(a, b);
            settle(&mut order, &g, |key| g.iter().find(|g| g.key == key).map(|g| g.ram_bytes));
            order.clone()
        };
        assert_eq!(run(100, 90), ["a.exe", "b.exe"]);
        assert_eq!(run(100, 108), ["a.exe", "b.exe"], "nearly the same: stay");
        assert_eq!(run(100, 130), ["b.exe", "a.exe"]);
    }
}
