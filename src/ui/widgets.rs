//! The controls every page is built from.
//!
//! All of them follow the same rules: a visible focus ring for the keyboard, a real disabled
//! state instead of ignored clicks, and one height (30 px) so rows line up by themselves.

use eframe::egui::{
    self, Align, Color32, CursorIcon, Galley, Layout, Margin, Pos2, Rect, Response, Rounding, Sense,
    Shape, Stroke, Ui, Vec2,
};
use std::sync::Arc;

use super::icons::{self, Icon};
use super::theme::{self, mix, sp, ty, Palette, RADIUS};
use crate::apps;
use crate::config::parse_list;

pub const CONTROL_H: f32 = 30.0;

// ------------------------------------------------------------------------------------------------
// Buttons
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Plain,
    Quiet,
    Danger,
}

/// A button, put together step by step: `Button::new("Trim").icon(Icon::Leaf).show(ui, p)`.
pub struct Button<'a> {
    label: &'a str,
    icon: Option<Icon>,
    kind: Kind,
    enabled: bool,
    width: Option<f32>,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str) -> Self {
        Self { label, icon: None, kind: Kind::Plain, enabled: true, width: None }
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    /// The one main action of a page.
    pub fn primary(mut self) -> Self {
        self.kind = Kind::Primary;
        self
    }
    /// No outline until hovered.
    pub fn quiet(mut self) -> Self {
        self.kind = Kind::Quiet;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn show(self, ui: &mut Ui, p: &Palette) -> Response {
        let text = match (self.enabled, self.kind) {
            (false, _) => p.text3,
            (_, Kind::Primary) => p.on_signal,
            (_, Kind::Danger) => p.crit,
            (_, Kind::Quiet) => p.text2,
            (_, Kind::Plain) => p.text,
        };
        let galley = ui.painter().layout_no_wrap(self.label.to_string(), theme::strong_font(ty::SMALL), text);
        let icon_w = if self.icon.is_some() { 15.0 + 6.0 } else { 0.0 };
        let pad = if self.kind == Kind::Quiet { sp::SM } else { 13.0 };
        let content = galley.size().x + icon_w;
        let size = Vec2::new(self.width.unwrap_or(content + pad * 2.0), CONTROL_H);
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let (rect, resp) = ui.allocate_exact_size(size, sense);
        describe(&resp, egui::WidgetType::Button, self.enabled, self.label);
        if !ui.is_rect_visible(rect) {
            return resp;
        }
        let held = resp.is_pointer_button_down_on();
        let hot = self.enabled && (resp.hovered() || held);
        let (fill, line) = match self.kind {
            _ if !self.enabled => (Color32::TRANSPARENT, if self.kind == Kind::Quiet { Color32::TRANSPARENT } else { p.line }),
            Kind::Primary if held => (mix(p.signal, Color32::BLACK, 0.14), Color32::TRANSPARENT),
            Kind::Primary if hot => (mix(p.signal, Color32::WHITE, 0.14), Color32::TRANSPARENT),
            Kind::Primary => (p.signal, Color32::TRANSPARENT),
            Kind::Quiet if hot => (if held { p.pressed } else { p.hover }, Color32::TRANSPARENT),
            Kind::Quiet => (Color32::TRANSPARENT, Color32::TRANSPARENT),
            _ if hot => (if held { p.pressed } else { p.hover }, p.text3),
            _ => (Color32::TRANSPARENT, p.line),
        };
        ui.painter().rect(rect, Rounding::same(RADIUS), fill, Stroke::new(1.0_f32, line));
        let mut x = rect.center().x - content * 0.5;
        if let Some(icon) = self.icon {
            let r = Rect::from_center_size(Pos2::new(x + 7.5, rect.center().y), Vec2::splat(15.0));
            icons::paint_icon(ui.painter(), r, icon, text, 1.4);
            x += icon_w;
        }
        ui.painter().galley(Pos2::new(x, rect.center().y - galley.size().y * 0.5), galley, text);
        focus_ring(ui, p, &resp);
        if self.enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
    }
}

/// A square button with only an icon. The name is what screen readers and the tooltip say.
pub fn icon_button(ui: &mut Ui, p: &Palette, icon: Icon, name: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(CONTROL_H), Sense::click());
    describe(&resp, egui::WidgetType::Button, true, name);
    if ui.is_rect_visible(rect) {
        let fill = if resp.is_pointer_button_down_on() {
            p.pressed
        } else if resp.hovered() {
            p.hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
        let color = if resp.hovered() { p.text } else { p.text2 };
        icons::paint_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(16.0)), icon, color, 1.4);
        focus_ring(ui, p, &resp);
    }
    resp.on_hover_text(name)
}

/// On/off switch.
pub fn switch(ui: &mut Ui, p: &Palette, name: &str, on: bool, enabled: bool) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(38.0, 22.0), sense);
    let (label, checked) = (name.to_string(), on);
    resp.widget_info(move || egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, checked, &label));
    let t = ui.ctx().animate_bool_responsive(resp.id, on);
    if ui.is_rect_visible(rect) {
        let r = rect.height() * 0.5;
        let (off, full) = if enabled { (p.pressed, p.signal) } else { (p.hover, mix(p.pressed, p.signal, 0.35)) };
        let line = if on { Color32::TRANSPARENT } else { p.text3 };
        ui.painter().rect(rect, Rounding::same(r), mix(off, full, t), Stroke::new(1.0_f32, line));
        let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
        let knob = mix(p.text2, p.on_signal, t);
        ui.painter().circle_filled(Pos2::new(x, rect.center().y), r - 5.0 + t, knob);
        focus_ring(ui, p, &resp);
    }
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

/// A row of options of which one is active.
pub fn segments<T: Copy + PartialEq>(ui: &mut Ui, p: &Palette, value: &mut T, options: &[(T, String)]) {
    let frame = egui::Frame::none().fill(p.hover).rounding(Rounding::same(RADIUS));
    frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.horizontal(|ui| {
            for (option, label) in options {
                let selected = value == option;
                let color = if selected { p.text } else { p.text2 };
                let galley = ui.painter().layout_no_wrap(label.clone(), theme::strong_font(ty::SMALL), color);
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(galley.size().x + 24.0, CONTROL_H), Sense::click());
                let (name, chosen) = (label.clone(), selected);
                resp.widget_info(move || egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, chosen, &name));
                if selected {
                    ui.painter().rect(rect, Rounding::same(RADIUS), p.pressed, Stroke::new(1.0_f32, p.text3));
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, Rounding::same(RADIUS), p.pressed);
                }
                ui.painter().galley(rect.center() - galley.size() * 0.5, galley, color);
                focus_ring(ui, p, &resp);
                if resp.clicked() {
                    *value = *option;
                }
                resp.on_hover_cursor(CursorIcon::PointingHand);
            }
        });
    });
}

/// Draws the keyboard focus around a control.
pub fn focus_ring(ui: &Ui, p: &Palette, resp: &Response) {
    if resp.has_focus() {
        ui.painter().rect_stroke(resp.rect.expand(2.0), Rounding::same(RADIUS + 2.0), Stroke::new(2.0_f32, p.signal));
    }
}

fn describe(resp: &Response, kind: egui::WidgetType, enabled: bool, label: &str) {
    let label = label.to_string();
    resp.widget_info(move || egui::WidgetInfo::labeled(kind, enabled, &label));
}

/// A button that asks once more before it acts: the first click changes its label for four
/// seconds, the second one counts.
pub fn confirm_button(ui: &mut Ui, p: &Palette, id: &str, button: Button<'_>, sure: &str) -> bool {
    let id = ui.id().with(("confirm", id));
    let now = ui.input(|i| i.time);
    let armed = ui.data(|d| d.get_temp::<f64>(id)).is_some_and(|until| now < until);
    if !armed {
        if button.show(ui, p).clicked() {
            ui.data_mut(|d| d.insert_temp(id, now + 4.0));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(4050));
        }
        return false;
    }
    let sure = Button { label: sure, width: button.width, icon: None, kind: Kind::Danger, enabled: button.enabled };
    let clicked = sure.show(ui, p).clicked();
    if clicked {
        ui.data_mut(|d| d.remove::<f64>(id));
    }
    clicked
}

// ------------------------------------------------------------------------------------------------
// Fields
// ------------------------------------------------------------------------------------------------

/// Search field with a clear button. `focus` puts the cursor in it (Ctrl+F).
pub fn search(ui: &mut Ui, p: &Palette, value: &mut String, hint: &str, width: f32, focus: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, CONTROL_H), Sense::hover());
    let field = Rect::from_min_max(rect.min + Vec2::new(30.0, 0.0), rect.max - Vec2::new(28.0, 0.0));
    let edit = egui::TextEdit::singleline(value)
        .hint_text(theme::text(hint, ty::SMALL, p.text3))
        .font(theme::text_font(ty::SMALL))
        .frame(false)
        .margin(Margin::ZERO)
        .vertical_align(Align::Center)
        .desired_width(field.width());
    // Reserve the background's place before the text is drawn over it.
    let ground = ui.painter().add(Shape::Noop);
    let resp = ui.put(field, edit);
    if focus {
        resp.request_focus();
    }
    let line = if resp.has_focus() { p.signal } else { p.line };
    ui.painter().set(ground, egui::epaint::RectShape::new(rect, Rounding::same(RADIUS), p.surface, Stroke::new(1.0_f32, line)));
    let glass = Rect::from_center_size(Pos2::new(rect.left() + 16.0, rect.center().y), Vec2::splat(14.0));
    icons::paint_icon(ui.painter(), glass, Icon::Search, p.text3, 1.4);
    if !value.is_empty() {
        let r = Rect::from_center_size(Pos2::new(rect.right() - 14.0, rect.center().y), Vec2::splat(22.0));
        let clear = ui.interact(r, resp.id.with("clear"), Sense::click()).on_hover_text("Clear");
        let color = if clear.hovered() { p.text } else { p.text3 };
        icons::paint_icon(ui.painter(), r.shrink(5.0), Icon::Close, color, 1.4);
        if clear.clicked() {
            value.clear();
        }
    }
}

/// A slider with its value written out. Returns the response; `changed()` while dragging.
pub fn slider(
    ui: &mut Ui,
    p: &Palette,
    name: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    step: f64,
    show: impl Fn(f64) -> String,
) -> Response {
    let label_w = 76.0;
    let width = ui.available_width().clamp(120.0, 420.0);
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(width, CONTROL_H), Sense::click_and_drag());
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 7.0, rect.center().y - 2.0),
        Pos2::new(rect.right() - label_w, rect.center().y + 2.0),
    );
    let (lo, hi) = (*range.start(), *range.end());
    let mut next = *value;
    if let Some(pos) = resp.interact_pointer_pos() {
        let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64;
        next = lo + t * (hi - lo);
    }
    if resp.has_focus() {
        // Keep the arrow keys for the slider instead of letting them move the focus.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() })
        });
        let steps = ui.input(|i| {
            i.num_presses(egui::Key::ArrowRight) as f64 - i.num_presses(egui::Key::ArrowLeft) as f64
        });
        next += steps * step;
    }
    next = ((next / step).round() * step).clamp(lo, hi);
    if (next - *value).abs() > step * 0.001 {
        *value = next;
        resp.mark_changed();
    }
    let (label, v) = (name.to_string(), *value);
    resp.widget_info(move || egui::WidgetInfo::slider(true, v, &label));
    if ui.is_rect_visible(rect) {
        let x = egui::remap_clamp(*value, lo..=hi, track.left() as f64..=track.right() as f64) as f32;
        ui.painter().rect_filled(track, Rounding::same(2.0), p.pressed);
        ui.painter().rect_filled(track.with_max_x(x), Rounding::same(2.0), p.signal);
        let r = if resp.hovered() || resp.dragged() { 8.0 } else { 7.0 };
        ui.painter().circle(Pos2::new(x, track.center().y), r, p.signal, Stroke::new(2.0_f32, p.bg));
        ui.painter().text(rect.right_center(), egui::Align2::RIGHT_CENTER, show(*value), theme::din_font(ty::BODY), p.text);
        focus_ring(ui, p, &resp);
    }
    resp.on_hover_cursor(CursorIcon::ResizeHorizontal)
}

/// Editor for a list of apps kept as "Discord, Spotify". Shows each as a removable tag and offers
/// running apps while typing. Returns the new text when it changed.
pub fn app_list(ui: &mut Ui, p: &Palette, id: &str, csv: &str, running: &[(String, String)]) -> Option<String> {
    let mut names = parse_list(csv);
    let mut changed = false;
    let input_id = ui.make_persistent_id(("app-list", id));
    let mut draft = ui.data_mut(|d| d.get_temp::<String>(input_id)).unwrap_or_default();

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        let mut remove = None;
        for (i, name) in names.iter().enumerate() {
            let title = title_of(name, running);
            if tag(ui, p, &title, apps::is_protected_name(name)).clicked() {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            names.remove(i);
            changed = true;
        }
        let edit = ui.add(
            egui::TextEdit::singleline(&mut draft)
                .id(input_id.with("edit"))
                .hint_text(theme::text("Add an app", ty::SMALL, p.text3))
                .font(theme::text_font(ty::SMALL))
                .margin(Margin::symmetric(9.0, 6.0))
                .desired_width(118.0),
        );
        let popup = input_id.with("popup");
        if edit.gained_focus() {
            ui.memory_mut(|m| m.open_popup(popup));
        }
        let typed = draft.trim().to_lowercase();
        let hits: Vec<&(String, String)> = running
            .iter()
            .filter(|(file, title)| {
                (title.to_lowercase().contains(&typed) || file.to_lowercase().contains(&typed))
                    && !names.iter().any(|n| n.eq_ignore_ascii_case(file))
            })
            .take(7)
            .collect();
        let mut add = None;
        // Enter takes the first match, or exactly what was typed when nothing running matches.
        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !typed.is_empty() {
            add = Some(hits.first().map_or_else(|| draft.trim().replace(',', " "), |h| h.0.clone()));
        }
        if !hits.is_empty() {
            egui::popup_below_widget(ui, popup, &edit, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                ui.set_min_width(210.0);
                for (file, title) in hits {
                    if Button::new(title).quiet().show(ui, p).clicked() {
                        add = Some(file.clone());
                        ui.memory_mut(|m| m.close_popup());
                    }
                }
            });
        }
        if let Some(name) = add {
            draft.clear();
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                names.push(name);
                changed = true;
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(input_id, draft));
    changed.then(|| names.join(", "))
}

fn title_of(name: &str, running: &[(String, String)]) -> String {
    let stem = |s: &str| s.to_lowercase().trim_end_matches(".exe").to_string();
    running
        .iter()
        .find(|(file, _)| stem(file) == stem(name))
        .map_or_else(|| name.trim_end_matches(".exe").to_string(), |(_, title)| title.clone())
}

fn tag(ui: &mut Ui, p: &Palette, title: &str, refused: bool) -> Response {
    let color = if refused { p.warn } else { p.text };
    let galley = ui.painter().layout_no_wrap(title.to_string(), theme::text_font(ty::SMALL), color);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 36.0, CONTROL_H), Sense::click());
    describe(&resp, egui::WidgetType::Button, true, &format!("Remove {title}"));
    ui.painter().rect_filled(rect, Rounding::same(RADIUS), if resp.hovered() { p.pressed } else { p.hover });
    ui.painter().galley(Pos2::new(rect.left() + 11.0, rect.center().y - galley.size().y * 0.5), galley, color);
    let x = Rect::from_center_size(Pos2::new(rect.right() - 13.0, rect.center().y), Vec2::splat(11.0));
    icons::paint_icon(ui.painter(), x, Icon::Close, if resp.hovered() { p.text } else { p.text3 }, 1.3);
    focus_ring(ui, p, &resp);
    resp.on_hover_text(if refused { "RamIQ never touches this one. Click to remove it." } else { "Remove" })
}

// ------------------------------------------------------------------------------------------------
// Layout
// ------------------------------------------------------------------------------------------------

pub fn line(ui: &mut Ui, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, p.line));
}

/// One setting: title and explanation on the left, the control on the right.
pub fn setting(ui: &mut Ui, p: &Palette, title: &str, detail: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let text_w = (ui.available_width() - 70.0).max(160.0);
        ui.allocate_ui_with_layout(Vec2::new(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(text_w);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(theme::strong(title, ty::BODY, p.text));
            if !detail.is_empty() {
                ui.label(theme::text(detail, ty::SMALL, p.text3));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Min), control);
    });
}

/// Text cut to one line with an ellipsis, plus its position helper.
pub fn one_line(ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(8.0));
    ui.fonts(|f| f.layout_job(job))
}

/// Quiet centred message for an empty list.
pub fn empty(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add_space(sp::XL);
    ui.vertical_centered(|ui| ui.label(theme::text(text, ty::BODY, p.text3)));
    ui.add_space(sp::XL);
}

/// Shown while the first scan is running.
pub fn loading(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add_space(sp::XXL);
    ui.vertical_centered(|ui| {
        ui.add(egui::Spinner::new().size(20.0).color(p.signal));
        ui.label(theme::text(text, ty::BODY, p.text3));
    });
}

/// Small line chart without axes, from 0 to a little above its highest value.
pub fn sparkline(ui: &mut Ui, p: &Palette, values: impl ExactSizeIterator<Item = u64>, slots: usize, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let values: Vec<u64> = values.collect();
    let top = values.iter().copied().max().unwrap_or(0) as f32 * 1.15;
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0_f32, p.line));
    if values.len() < 2 || top <= 0.0 {
        return;
    }
    // The newest value sits at the right edge, whatever the number of values so far.
    let dx = rect.width() / (slots.max(2) - 1) as f32;
    let n = values.len();
    let points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| Pos2::new(rect.right() - (n - 1 - i) as f32 * dx, rect.bottom() - *v as f32 / top * height))
        .collect();
    area(ui.painter(), &points, rect.bottom(), p.signal);
}

/// Fills the area under a line and draws the line over it.
pub fn area(painter: &egui::Painter, points: &[Pos2], floor: f32, color: Color32) {
    let mut mesh = egui::Mesh::default();
    let bottom = theme::with_alpha(color, 6);
    // The shade belongs to the height, not to the point, or every step would show as a stripe.
    let peak = points.iter().map(|pt| floor - pt.y).fold(1.0, f32::max);
    for (i, pt) in points.iter().enumerate() {
        mesh.colored_vertex(*pt, theme::with_alpha(color, 6 + ((floor - pt.y) / peak * 66.0) as u8));
        mesh.colored_vertex(Pos2::new(pt.x, floor), bottom);
        if i + 1 < points.len() {
            let k = i as u32 * 2;
            mesh.add_triangle(k, k + 1, k + 2);
            mesh.add_triangle(k + 1, k + 3, k + 2);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(points.to_vec(), Stroke::new(1.6_f32, color)));
}

/// Heading of a group on a page.
pub fn heading(ui: &mut Ui, p: &Palette, text: &str) {
    ui.label(theme::din(text, ty::TITLE, p.text));
    ui.add_space(sp::XS);
}

/// Two columns on a wide window, one below the other on a narrow one.
pub fn two_columns<T>(ui: &mut Ui, state: &mut T, left: impl FnOnce(&mut T, &mut Ui), right: impl FnOnce(&mut T, &mut Ui)) {
    let width = ui.available_width();
    if width < 860.0 {
        left(state, ui);
        ui.add_space(sp::XXL);
        right(state, ui);
        return;
    }
    let column = (width - sp::XXL * 1.5) * 0.5;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = sp::XXL * 1.5;
        ui.allocate_ui_with_layout(Vec2::new(column, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(column);
            ui.spacing_mut().item_spacing.x = sp::SM;
            left(state, ui);
        });
        ui.allocate_ui_with_layout(Vec2::new(column, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(column);
            ui.spacing_mut().item_spacing.x = sp::SM;
            right(state, ui);
        });
    });
}

/// The icon of a program, or its first letter on a chip when it has none.
pub fn app_icon(ui: &Ui, p: &Palette, rect: Rect, face: Option<&super::Face>, title: &str) {
    if let Some(tex) = face.and_then(|f| f.icon.as_ref()) {
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
        return;
    }
    ui.painter().rect_filled(rect, Rounding::same(3.0), p.pressed);
    let letter: String = title.chars().find(|c| c.is_alphanumeric()).into_iter().flat_map(char::to_uppercase).collect();
    let font = theme::din_font(rect.height() * 0.58);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, letter, font, p.text2);
}
