//! Shared UI primitives. Views compose these instead of hand-styling frames, so the whole
//! app follows one system: hairlines and whitespace build hierarchy, not nested boxes.

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Layout, Margin, Mesh, Pos2, Rect, Response,
    Rounding, Sense, Shape, Stroke, Ui, Vec2,
};

use super::icons::{self, Icon};
use super::theme::{self, sp, ty, with_alpha, ThemePalette, RADIUS_CONTROL, RADIUS_SURFACE};
use crate::format;

// ---------------------------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------------------------

/// Page title row: title on the left, the page's actions right-aligned on the same line.
pub fn page_header(ui: &mut Ui, p: &ThemePalette, title: &str, actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(32.0);
        ui.label(theme::semibold(title, ty::TITLE, p.text));
        ui.with_layout(Layout::right_to_left(Align::Center), actions);
    });
    ui.add_space(sp::XL);
}

/// A titled block of content. No frame: the heading and the space around it are the structure.
pub fn section(
    ui: &mut Ui,
    p: &ThemePalette,
    title: &str,
    subtitle: Option<&str>,
    body: impl FnOnce(&mut Ui),
) {
    ui.label(theme::semibold(title, ty::HEADING, p.text));
    if let Some(sub) = subtitle {
        ui.add_space(2.0);
        ui.label(theme::body(sub, ty::SMALL, p.text3));
    }
    ui.add_space(sp::MD);
    body(ui);
    ui.add_space(sp::XXL);
}

/// Raised surface for the one thing a page is about (the Home hero).
pub fn surface(ui: &mut Ui, p: &ThemePalette, body: impl FnOnce(&mut Ui)) {
    egui::Frame::none()
        .fill(p.surface)
        .stroke(if p.is_light {
            Stroke::new(1.0_f32, p.hairline)
        } else {
            Stroke::NONE
        })
        .rounding(Rounding::same(RADIUS_SURFACE))
        .inner_margin(Margin::same(sp::XL))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            body(ui);
        });
}

/// Full-width 1px separator.
pub fn hairline(ui: &mut Ui, p: &ThemePalette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, p.hairline));
    }
}

/// One settings line: title and description on the left, a control on the right.
/// The description wraps inside the left column so it never collides with the control.
pub fn setting_row(
    ui: &mut Ui,
    p: &ThemePalette,
    title: &str,
    description: &str,
    control: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        ui.set_min_height(44.0);
        let text_w = (ui.available_width() - 200.0).max(220.0);
        ui.allocate_ui_with_layout(Vec2::new(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_max_width(text_w);
            ui.label(theme::body(title, ty::BODY, p.text));
            if !description.is_empty() {
                ui.label(theme::body(description, ty::SMALL, p.text3));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

// ---------------------------------------------------------------------------------------------
// Controls
// ---------------------------------------------------------------------------------------------

/// Filled `signal` button for the single most important action on a page.
pub fn primary_button(ui: &mut Ui, p: &ThemePalette, icon: Option<Icon>, label: &str, height: f32) -> Response {
    button_impl(ui, p, icon, label, height, ButtonKind::Primary)
}

/// Quiet outlined button for everything else.
pub fn button(ui: &mut Ui, p: &ThemePalette, icon: Option<Icon>, label: &str, height: f32) -> Response {
    button_impl(ui, p, icon, label, height, ButtonKind::Secondary)
}

/// Borderless text button for low-emphasis actions ("Dismiss", "Show all").
pub fn ghost_button(ui: &mut Ui, p: &ThemePalette, label: &str) -> Response {
    button_impl(ui, p, None, label, 26.0, ButtonKind::Ghost)
}

#[derive(Clone, Copy, PartialEq)]
enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
}

fn button_impl(ui: &mut Ui, p: &ThemePalette, icon: Option<Icon>, label: &str, height: f32, kind: ButtonKind) -> Response {
    let text_color = match kind {
        ButtonKind::Primary => p.on_signal,
        ButtonKind::Secondary => p.text,
        ButtonKind::Ghost => p.text2,
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), theme::semibold_font(ty::SMALL), text_color);
    let icon_w = if icon.is_some() { 20.0 } else { 0.0 };
    let pad = if kind == ButtonKind::Ghost { sp::SM } else { sp::MD };
    let size = Vec2::new(galley.size().x + icon_w + pad * 2.0, height.max(24.0));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let pressed = resp.is_pointer_button_down_on();
        let hovered = resp.hovered();
        let (fill, stroke) = match kind {
            ButtonKind::Primary => {
                let fill = if pressed {
                    theme::lerp_color(p.signal, Color32::BLACK, 0.12)
                } else if hovered {
                    theme::lerp_color(p.signal, Color32::WHITE, if p.is_light { 0.08 } else { 0.12 })
                } else {
                    p.signal
                };
                (fill, Stroke::NONE)
            }
            ButtonKind::Secondary => {
                let fill = if pressed {
                    p.selected
                } else if hovered {
                    p.hover
                } else {
                    Color32::TRANSPARENT
                };
                (fill, Stroke::new(1.0_f32, p.hairline))
            }
            ButtonKind::Ghost => (if hovered { p.hover } else { Color32::TRANSPARENT }, Stroke::NONE),
        };
        ui.painter().rect(rect, Rounding::same(RADIUS_CONTROL), fill, stroke);

        let mut x = rect.center().x - (galley.size().x + icon_w) * 0.5;
        if let Some(ic) = icon {
            let r = Rect::from_center_size(Pos2::new(x + 7.0, rect.center().y), Vec2::splat(14.0));
            icons::paint_icon(ui.painter(), r, ic, text_color, 1.4);
            x += icon_w;
        }
        let pos = Pos2::new(x, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(pos, galley, text_color);
    }
    resp
}

/// Square icon-only button for chrome (title bar, sidebar footer).
pub fn icon_button(ui: &mut Ui, p: &ThemePalette, icon: Icon, size: Vec2, danger: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let fill = if hovered && danger {
            p.crit
        } else if resp.is_pointer_button_down_on() {
            p.selected
        } else if hovered {
            p.hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, Rounding::same(RADIUS_CONTROL), fill);
        let col = if hovered && danger {
            Color32::WHITE
        } else if hovered {
            p.text
        } else {
            p.text2
        };
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(14.0));
        icons::paint_icon(ui.painter(), icon_rect, icon, col, 1.3);
    }
    resp
}

/// Animated on/off switch (36 x 20).
pub fn toggle(ui: &mut Ui, p: &ThemePalette, id_salt: impl std::hash::Hash, value: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(36.0, 20.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(ui.make_persistent_id(id_salt), *value);
    if ui.is_rect_visible(rect) {
        let radius = rect.height() * 0.5;
        ui.painter()
            .rect_filled(rect, Rounding::same(radius), theme::lerp_color(p.track, p.signal, t));
        let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        let knob = if p.is_light || t > 0.5 { Color32::WHITE } else { p.text2 };
        ui.painter()
            .circle_filled(Pos2::new(knob_x, rect.center().y), radius - 3.0, knob);
    }
    resp
}

/// Segmented text tab used for list filters and sort order.
pub fn chip(ui: &mut Ui, p: &ThemePalette, label: &str, selected: bool) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), theme::semibold_font(ty::SMALL), p.text);
    let size = Vec2::new(galley.size().x + sp::MD * 2.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            p.selected
        } else if resp.hovered() {
            p.hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, Rounding::same(RADIUS_CONTROL), fill);
        let col = if selected {
            p.text
        } else if resp.hovered() {
            p.text2
        } else {
            p.text3
        };
        ui.painter()
            .text(rect.center(), Align2::CENTER_CENTER, label, theme::semibold_font(ty::SMALL), col);
    }
    resp
}

/// Small coloured status label (no border, soft tint).
pub fn badge(ui: &mut Ui, p: &ThemePalette, text: &str, color: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), theme::semibold_font(ty::CAPTION), color);
    let size = galley.size() + Vec2::new(sp::SM * 2.0, 6.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, Rounding::same(4.0), p.tint(color));
        ui.painter().galley(rect.min + Vec2::new(sp::SM, 3.0), galley, color);
    }
}

/// Search field with a magnifier glyph.
pub fn search_input(ui: &mut Ui, p: &ThemePalette, text: &mut String, hint: &str, width: f32) {
    egui::Frame::none()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.hairline))
        .rounding(Rounding::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(sp::SM + 2.0, 5.0))
        .show(ui, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = sp::SM;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                icons::paint_icon(ui.painter(), r, Icon::Search, p.text3, 1.3);
                ui.add(
                    egui::TextEdit::singleline(text)
                        .hint_text(theme::body(hint, ty::SMALL, p.text3))
                        .font(egui::FontId::proportional(ty::SMALL))
                        .frame(false)
                        .desired_width((width - 30.0).max(60.0)),
                );
            });
        });
}

/// `(?)` glyph that explains a term on hover: plain words first, the technical name second.
pub fn info_tip(ui: &mut Ui, p: &ThemePalette, plain: &str, technical: &str) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let col = if resp.hovered() { p.text } else { p.text3 };
        icons::paint_icon(ui.painter(), rect, Icon::Help, col, 1.1);
    }
    resp.on_hover_ui(|ui| {
        ui.label(theme::body(plain, ty::SMALL, p.text));
        if !technical.is_empty() {
            ui.add_space(sp::XS);
            ui.label(theme::body(technical, ty::CAPTION, p.text3));
        }
    });
}

/// Dismissible message strip (status after an action). Returns true when dismissed.
pub fn banner(ui: &mut Ui, p: &ThemePalette, color: Color32, icon: Icon, message: &str) -> bool {
    let mut dismissed = false;
    egui::Frame::none()
        .fill(p.tint(color))
        .rounding(Rounding::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(sp::MD, 6.0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::paint_icon(ui.painter(), r, icon, color, 1.5);
                let text_w = (ui.available_width() - 90.0).max(120.0);
                ui.allocate_ui_with_layout(Vec2::new(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(text_w);
                    ui.label(theme::body(message, ty::SMALL, p.text));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost_button(ui, p, "Dismiss").clicked() {
                        dismissed = true;
                    }
                });
            });
        });
    dismissed
}

// ---------------------------------------------------------------------------------------------
// Data visualisation
// ---------------------------------------------------------------------------------------------

/// One slice of a composition bar.
pub struct Segment<'a> {
    pub label: &'a str,
    pub bytes: u64,
    pub color: Color32,
    /// One plain sentence shown on hover.
    pub explain: &'a str,
}

/// Horizontal stacked bar whose slice widths are exact proportions of `total` (no slice
/// absorbs rounding slack). Hovering a slice dims the others and shows its size, share and
/// meaning. `marker` draws a tick at a fraction of the width (where "available" stood before
/// the last clean).
pub fn composition_bar(
    ui: &mut Ui,
    p: &ThemePalette,
    segments: &[Segment<'_>],
    total: u64,
    marker: Option<f32>,
    height: f32,
) {
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let total_f = total.max(1) as f32;

    // Slice rects are computed once and reused for painting and hit-testing.
    let mut slices: Vec<(Rect, usize)> = Vec::with_capacity(segments.len());
    let mut x = rect.left();
    for (i, s) in segments.iter().enumerate() {
        let w = rect.width() * (s.bytes as f32 / total_f).clamp(0.0, 1.0);
        if w >= 0.5 {
            slices.push((Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(x + w, rect.bottom())), i));
        }
        x += w;
    }
    let hovered_idx = resp
        .hover_pos()
        .and_then(|pos| slices.iter().find(|(r, _)| r.contains(pos)).map(|(_, i)| *i));

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let r = 4.0;
        painter.rect_filled(rect, Rounding::same(r), p.track);
        let last = slices.len().saturating_sub(1);
        for (n, (sr, i)) in slices.iter().enumerate() {
            // Only the bar's outer ends are rounded; inner joins are square with a 2px gap.
            let reaches_end = sr.right() >= rect.right() - 0.5;
            let rounding = Rounding {
                nw: if n == 0 { r } else { 0.0 },
                sw: if n == 0 { r } else { 0.0 },
                ne: if n == last && reaches_end { r } else { 0.0 },
                se: if n == last && reaches_end { r } else { 0.0 },
            };
            let mut draw = *sr;
            if n != last {
                draw.max.x = (draw.max.x - 2.0).max(draw.min.x + 0.5);
            }
            let mut col = segments[*i].color;
            if hovered_idx.is_some_and(|h| h != *i) {
                col = theme::lerp_color(col, p.track, 0.6);
            }
            painter.rect_filled(draw, rounding, col);
        }
        if let Some(m) = marker {
            let mx = rect.left() + rect.width() * m.clamp(0.0, 1.0);
            painter.vline(mx, (rect.top() - 4.0)..=(rect.bottom() + 4.0), Stroke::new(2.0_f32, p.text));
        }
    }

    if let Some(i) = hovered_idx {
        let s = &segments[i];
        resp.on_hover_ui_at_pointer(|ui| {
            ui.horizontal(|ui| {
                ui.label(theme::semibold(s.label, ty::SMALL, p.text));
                ui.label(theme::num(format::fmt_bytes(s.bytes), ty::SMALL, p.text));
                ui.label(theme::body(format!("{:.0}%", s.bytes as f32 / total_f * 100.0), ty::SMALL, p.text3));
            });
            ui.label(theme::body(s.explain, ty::SMALL, p.text2));
        });
    }

    // Legend: colour key, label and value, wrapping on narrow windows.
    ui.add_space(sp::MD);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(sp::XL, sp::XS);
        for s in segments {
            // egui cannot know a nested row's width before laying it out, so it never wraps
            // one; measure the item ourselves and break the line when it would not fit.
            let value = format::fmt_bytes(s.bytes);
            let font = egui::FontId::proportional(ty::SMALL);
            let text_w = ui.fonts(|f| {
                f.layout_no_wrap(s.label.to_string(), font.clone(), p.text2).size().x
                    + f.layout_no_wrap(value.clone(), font.clone(), p.text).size().x
            });
            // Swatch + two 6px gaps + text, plus the 24px gap egui inserts before every item
            // after the first in a row.
            let item_w = 8.0 + 6.0 + text_w + 6.0 + 2.0 + sp::XL;
            if ui.available_size_before_wrap().x < item_w {
                ui.end_row();
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (sw, _) = ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::hover());
                ui.painter().rect_filled(sw, Rounding::same(2.0), s.color);
                ui.label(theme::body(s.label, ty::SMALL, p.text2));
                ui.label(theme::num(value, ty::SMALL, p.text));
            });
        }
    });
}

/// Area chart of a byte series sampled every `step_secs` (oldest first), with an
/// auto-scaled y-axis on a 1-2-5 GB grid and a hover crosshair that snaps to samples.
/// `reference` draws a dashed horizontal line with a label (the Auto-Pilot trigger level).
pub fn area_chart(
    ui: &mut Ui,
    p: &ThemePalette,
    values: &[u64],
    step_secs: u32,
    reference: Option<(u64, &str)>,
    color: Color32,
    height: f32,
) {
    let width = ui.available_width().max(160.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    if values.len() < 2 || !ui.is_rect_visible(rect) {
        return;
    }

    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let axis_w = 44.0;
    // 8px headroom so the top gridline label is not clipped.
    let plot = Rect::from_min_max(rect.min + Vec2::new(0.0, 8.0), Pos2::new(rect.right() - axis_w, rect.bottom() - 16.0));

    // Y range: the data's min..max (plus the reference line) padded to the grid step, so a
    // 200 MB wobble is visible instead of flattening against a 0-100% axis.
    let mut lo = values.iter().copied().min().unwrap_or(0) as f64 / GB;
    let mut hi = values.iter().copied().max().unwrap_or(0) as f64 / GB;
    if let Some((v, _)) = reference {
        lo = lo.min(v as f64 / GB);
        hi = hi.max(v as f64 / GB);
    }
    let step = nice_step((hi - lo).max(0.25) / 3.0);
    let y0 = (((lo - step * 0.5) / step).floor() * step).max(0.0);
    let y1 = ((hi + step * 0.5) / step).ceil() * step;
    let to_y = |gb: f64| plot.bottom() - ((gb - y0) / (y1 - y0)) as f32 * plot.height();

    let painter = ui.painter_at(rect);
    let caption = egui::FontId::proportional(ty::CAPTION);

    let mut g = y0;
    while g <= y1 + 1e-6 {
        let y = to_y(g);
        painter.hline(plot.x_range(), y, Stroke::new(1.0_f32, p.hairline));
        painter.text(Pos2::new(rect.right(), y), Align2::RIGHT_CENTER, format!("{} GB", trim_float(g)), caption.clone(), p.text3);
        g += step;
    }

    let n = values.len();
    let span_secs = (n as u32 - 1) * step_secs;
    painter.text(Pos2::new(plot.left(), rect.bottom()), Align2::LEFT_BOTTOM, format!("{} ago", format_ago(span_secs)), caption.clone(), p.text3);
    painter.text(Pos2::new(plot.right(), rect.bottom()), Align2::RIGHT_BOTTOM, "now", caption.clone(), p.text3);

    let pts: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| Pos2::new(plot.left() + i as f32 / (n - 1) as f32 * plot.width(), to_y(v as f64 / GB)))
        .collect();

    // Area fill: vertical gradient from the line down to the plot floor.
    let mut mesh = Mesh::default();
    let top = with_alpha(color, if p.is_light { 46 } else { 56 });
    let bottom = with_alpha(color, 0);
    for (i, pt) in pts.iter().enumerate() {
        mesh.colored_vertex(*pt, top);
        mesh.colored_vertex(Pos2::new(pt.x, plot.bottom()), bottom);
        if i + 1 < n {
            let k = (i * 2) as u32;
            mesh.add_triangle(k, k + 1, k + 2);
            mesh.add_triangle(k + 1, k + 3, k + 2);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(pts.clone(), Stroke::new(1.5_f32, color)));

    if let Some((v, label)) = reference {
        let y = to_y(v as f64 / GB);
        painter.extend(Shape::dashed_line(
            &[Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            Stroke::new(1.0_f32, p.warn),
            4.0,
            4.0,
        ));
        painter.text(Pos2::new(plot.left() + 4.0, y - 3.0), Align2::LEFT_BOTTOM, label, caption, p.warn);
    }

    if let Some(pos) = resp.hover_pos() {
        if plot.x_range().contains(pos.x) {
            let i = ((((pos.x - plot.left()) / plot.width()) * (n - 1) as f32).round() as usize).min(n - 1);
            let pt = pts[i];
            painter.vline(pt.x, plot.y_range(), Stroke::new(1.0_f32, p.text3));
            painter.circle(pt, 3.5, p.bg, Stroke::new(2.0_f32, color));
            let ago = (n - 1 - i) as u32 * step_secs;
            let when = if ago == 0 { "now".to_string() } else { format!("{} ago", format_ago(ago)) };
            resp.on_hover_ui_at_pointer(|ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::num(format::fmt_bytes(values[i]), ty::SMALL, p.text));
                    ui.label(theme::body(when, ty::SMALL, p.text3));
                });
            });
        }
    }
}

/// Rounds a raw step to 1, 2 or 5 times a power of ten (gridline spacing).
fn nice_step(raw: f64) -> f64 {
    let base = 10f64.powf(raw.log10().floor());
    let f = raw / base;
    let nice = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * base
}

fn trim_float(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

fn format_ago(secs: u32) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

// ---------------------------------------------------------------------------------------------
// Semantics
// ---------------------------------------------------------------------------------------------

/// Status colour from commit pressure (commit charge vs commit limit). That ratio predicts
/// "out of memory" errors and heavy paging; used% alone does not.
pub fn pressure_color(commit_pct: f64, p: &ThemePalette) -> Color32 {
    if commit_pct >= 90.0 {
        p.crit
    } else if commit_pct >= 75.0 {
        p.warn
    } else {
        p.good
    }
}

/// Translates raw Windows executable names into plain-English app names.
pub fn friendly_app_name(exe_name: &str) -> (String, bool) {
    let trimmed = exe_name.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);

    let mapped = match stem {
        "brave" => Some("Brave Browser"),
        "chrome" => Some("Google Chrome"),
        "msedge" | "msedgewebview2" => Some("Microsoft Edge"),
        "firefox" => Some("Mozilla Firefox"),
        "zen" => Some("Zen Browser"),
        "opera" => Some("Opera Browser"),
        "vivaldi" => Some("Vivaldi Browser"),
        "code" => Some("VS Code"),
        "cursor" => Some("Cursor Editor"),
        "antigravity" => Some("Antigravity"),
        "claude" => Some("Claude Desktop"),
        "discord" => Some("Discord"),
        "spotify" => Some("Spotify"),
        "slack" => Some("Slack"),
        "teams" | "ms-teams" => Some("Microsoft Teams"),
        "whatsapp" | "whatsapp.root" => Some("WhatsApp"),
        "telegram" => Some("Telegram"),
        "notion" => Some("Notion"),
        "obsidian" => Some("Obsidian"),
        "steam" | "steamwebhelper" => Some("Steam"),
        "epicgameslauncher" | "epicwebhelper" => Some("Epic Games"),
        "localsend_app" | "localsend" => Some("LocalSend"),
        "ollama" | "ollama app" => Some("Ollama AI"),
        "figma" | "figma_agent" => Some("Figma"),
        "blender" => Some("Blender"),
        "vlc" => Some("VLC Media Player"),
        "qbittorrent" => Some("qBittorrent"),
        "winword" => Some("Microsoft Word"),
        "excel" => Some("Microsoft Excel"),
        "powerpnt" => Some("Microsoft PowerPoint"),
        "onenote" => Some("Microsoft OneNote"),
        "windowsterminal" => Some("Windows Terminal"),
        "powershell" | "pwsh" => Some("PowerShell"),
        "python" | "python3" => Some("Python"),
        "node" => Some("Node.js"),
        "rust-analyzer" => Some("Rust Analyzer"),
        "cargo" => Some("Rust Cargo"),
        "explorer" => Some("Windows Explorer"),
        "msmpeng" => Some("Windows Defender Antivirus"),
        "securityhealthservice" | "securityhealthsystray" => Some("Windows Security"),
        "memcompression" | "memory compression" => Some("Memory Compression"),
        "dwm" => Some("Desktop Window Manager"),
        "svchost" => Some("Windows Services Host"),
        "searchhost" | "searchindexer" => Some("Windows Search"),
        "shellexperiencehost" | "startmenuexperiencehost" => Some("Windows Start & Shell"),
        "widgets" | "widgetservice" => Some("Windows Widgets"),
        "vmmem" | "vmmemwsl" | "docker desktop" => Some("WSL2 / Docker VM"),
        "nvidia container" | "nvcontainer" => Some("NVIDIA Container"),
        "warp-svc" | "cloudflare warp" => Some("Cloudflare WARP"),
        "mullvad-vpn" | "mullvad-daemon" => Some("Mullvad VPN"),
        "armourycrate" | "armourycrate.usersessionhelper" => Some("ASUS Armoury Crate"),
        "ramiq" => Some("RamIQ"),
        _ => None,
    };

    if let Some(name) = mapped {
        return (name.to_string(), true);
    }

    let raw_stem = trimmed
        .strip_suffix(".exe")
        .or_else(|| trimmed.strip_suffix(".EXE"))
        .unwrap_or(trimmed);
    let mut chars = raw_stem.chars();
    let pretty = match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => trimmed.to_string(),
    };
    (pretty, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_executables_to_friendly_names() {
        assert_eq!(friendly_app_name("brave.exe"), ("Brave Browser".to_string(), true));
        assert_eq!(friendly_app_name("MsMpEng.exe"), ("Windows Defender Antivirus".to_string(), true));
        assert_eq!(friendly_app_name("MemCompression"), ("Memory Compression".to_string(), true));
        assert_eq!(friendly_app_name("customtool.exe"), ("Customtool".to_string(), false));
    }

    #[test]
    fn nice_steps_follow_the_1_2_5_series() {
        assert_eq!(nice_step(0.3), 0.5);
        assert_eq!(nice_step(0.12), 0.2);
        assert_eq!(nice_step(0.9), 1.0);
        assert_eq!(nice_step(3.0), 5.0);
    }

    #[test]
    fn ago_labels_read_naturally() {
        assert_eq!(format_ago(30), "30 s");
        assert_eq!(format_ago(120), "2 min");
        assert_eq!(format_ago(90), "1 min 30 s");
    }
}
