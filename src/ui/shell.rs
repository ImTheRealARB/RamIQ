//! The frame around every page: title bar with the page tabs, messages, and window edges.

use std::sync::atomic::Ordering;

use eframe::egui::{
    self, Align, Align2, CursorIcon, Layout, Pos2, Rect, ResizeDirection, Rounding, Sense, Stroke,
    UiBuilder, Vec2, ViewportCommand,
};

use super::icons::{self, Icon};
use super::theme::{self, sp, ty, with_alpha, Palette, ThemeMode, RADIUS};
use super::widgets::{self, Button};
use super::{views, App, Page, TOAST_TIME};

const BAR_H: f32 = 48.0;
/// The size Windows gives its buttons in a tall title bar.
const CAPTION: Vec2 = Vec2::new(46.0, BAR_H);
const MARGIN: f32 = 28.0;
/// Lines get hard to follow beyond this, so wider windows keep the page centred.
const MAX_W: f32 = 1500.0;

impl App {
    /// Draws the whole window.
    pub(super) fn render(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        egui::CentralPanel::default().frame(egui::Frame::none().fill(p.bg)).show(ctx, |ui| {
            let full = ui.max_rect();
            let bar = Rect::from_min_size(full.min, Vec2::new(full.width(), BAR_H));
            self.title_bar(ui, ctx, &p, bar);

            let width = (full.width() - MARGIN * 2.0).min(MAX_W);
            let page = Rect::from_min_max(
                Pos2::new(full.center().x - width * 0.5, bar.bottom()),
                Pos2::new(full.center().x + width * 0.5, full.bottom()),
            );
            ui.allocate_new_ui(UiBuilder::new().max_rect(page).id_salt(self.page.title()), |ui| match self.page {
                // The Memory page fills the window and scrolls only its list.
                Page::Memory => views::memory::render(self, ui, &p),
                Page::Startup => views::startup::render(self, ui, &p),
                Page::AutoPilot => scroll(ui, |ui| views::autopilot::render(self, ui, &p)),
                Page::System => scroll(ui, |ui| views::system::render(self, ui, &p)),
                Page::History => scroll(ui, |ui| views::history::render(self, ui, &p)),
            });
        });
        self.show_toast(ctx, &p);
    }

    fn title_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette, bar: Rect) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        // First, so that everything drawn later takes its clicks away from it.
        let drag = ui.interact(bar, ui.id().with("drag"), Sense { click: true, drag: true, focusable: false });
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0_f32, p.line));

        // Page tabs. The gold strip under the open one is a contact of the stick.
        let mut x = bar.left() + MARGIN - 12.0;
        let ghosts = self.scan.as_ref().map_or(0, |s| s.ghosts.len());
        for page in Page::ALL {
            let open = self.page == page;
            let galley = |color| ui.painter().layout_no_wrap(page.title().into(), theme::din_font(ty::HEADING), color);
            let width = galley(p.text).size().x + 24.0;
            let rect = Rect::from_min_size(Pos2::new(x, bar.top()), Vec2::new(width, BAR_H));
            let resp = ui.interact(rect, ui.id().with(("tab", page.title())), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, open, page.title()));
            let color = if open || resp.hovered() { p.text } else { p.text2 };
            let galley = galley(color);
            let at = rect.center() - galley.size() * 0.5;
            let corner = Pos2::new(at.x + galley.size().x + 5.0, at.y + 4.0);
            ui.painter().galley(at, galley, color);
            if page == Page::Startup && ghosts > 0 {
                ui.painter().circle_filled(corner, 3.0, p.warn);
            }
            if open {
                let strip = Rect::from_min_max(
                    Pos2::new(rect.left() + 12.0, bar.bottom() - 4.0),
                    Pos2::new(rect.right() - 12.0, bar.bottom()),
                );
                ui.painter().rect_filled(strip, Rounding { nw: 2.0, ne: 2.0, sw: 0.0, se: 0.0 }, p.signal);
            }
            if resp.has_focus() {
                ui.painter().rect_stroke(rect.shrink2(Vec2::new(4.0, 9.0)), Rounding::same(RADIUS), Stroke::new(2.0_f32, p.signal));
            }
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.page = page;
            }
            x = rect.right();
        }

        // Window buttons, in the order Windows has them.
        let caption = |n: f32| Rect::from_min_size(Pos2::new(bar.right() - CAPTION.x * n, bar.top()), CAPTION);
        if caption_button(ui, p, caption(3.0), Icon::Minimize, "Minimize").clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let (icon, name) = if maximized { (Icon::Restore, "Restore") } else { (Icon::Maximize, "Maximize") };
        if caption_button(ui, p, caption(2.0), icon, name).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        let name = if self.cfg.minimize_to_tray_on_close { "Close (RamIQ stays in the tray)" } else { "Quit RamIQ" };
        if caption_button(ui, p, caption(1.0), Icon::Close, name).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }

        let tools = Rect::from_min_max(Pos2::new(x + sp::LG, bar.top()), Pos2::new(caption(3.0).left() - sp::MD, bar.bottom()));
        ui.allocate_new_ui(UiBuilder::new().max_rect(tools).layout(Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = sp::XS;
            let (icon, name, next) = match self.theme {
                ThemeMode::Dark => (Icon::Sun, "Light theme (Ctrl+T)", ThemeMode::Light),
                ThemeMode::Light => (Icon::Moon, "Dark theme (Ctrl+T)", ThemeMode::Dark),
            };
            if widgets::icon_button(ui, p, icon, name).clicked() {
                self.set_theme(ctx, next);
            }
            if self.cfg.minimize_to_tray_on_close
                && widgets::icon_button(ui, p, Icon::Power, "Quit RamIQ, Auto-Pilot included").clicked()
            {
                self.quit.store(true, Ordering::SeqCst);
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            if !self.is_admin {
                let unlock = Button::new("Unlock").icon(Icon::Lock).show(ui, p).on_hover_text(
                    "Restarts RamIQ as administrator. Needed for cleaning, services and the page file.",
                );
                if unlock.clicked() {
                    self.unlock(ctx);
                }
            }
            let doing = self.busy.as_deref().or(self.scanning.then_some("Reading this PC"));
            if let Some(doing) = doing {
                ui.add_space(sp::SM);
                ui.add(egui::Label::new(theme::text(doing, ty::SMALL, p.text3)).truncate());
                ui.add(egui::Spinner::new().size(13.0).color(p.text3));
            }
        });
    }

    /// The message sits over the page, so nothing moves when it comes or goes.
    fn show_toast(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(t) = &self.toast else { return };
        let age = t.at.elapsed();
        // Errors stay until they are closed: they usually ask for something.
        if !t.is_error && age >= TOAST_TIME {
            self.toast = None;
            return;
        }
        if !t.is_error {
            ctx.request_repaint_after(TOAST_TIME - age);
        }
        let (text, color, icon, can_undo) = (
            t.text.clone(),
            if t.is_error { p.crit } else { p.good },
            if t.is_error { Icon::Alert } else { Icon::Check },
            t.undo && self.busy.is_none(),
        );
        let (mut close, mut undo) = (false, false);
        let max_w = (ctx.screen_rect().width() - 80.0).min(640.0);
        egui::Area::new(egui::Id::new("toast"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -20.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0_f32, with_alpha(color, 150)))
                    .rounding(Rounding::same(RADIUS + 2.0))
                    .shadow(theme::shadow(p))
                    .inner_margin(egui::Margin::symmetric(14.0, 8.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            icons::paint_icon(ui.painter(), r, icon, color, 1.7);
                            let buttons = if can_undo { 100.0 } else { 40.0 };
                            let wrap = max_w - 60.0 - buttons;
                            let galley = ui.painter().layout(text, theme::text_font(ty::BODY), p.text, wrap);
                            let (r, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
                            ui.painter().galley(r.min, galley, p.text);
                            if can_undo {
                                undo = Button::new("Undo").show(ui, p).clicked();
                            }
                            close = widgets::icon_button(ui, p, Icon::Close, "Dismiss").clicked();
                        });
                    });
            });
        if undo {
            self.toast = None;
            self.undo(ctx, "last".into());
        } else if close {
            self.toast = None;
        }
    }
}

fn scroll(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    // The scroll bar goes into the margin, so it never covers a switch at the right edge.
    let (width, mut place) = (ui.available_width(), ui.available_rect_before_wrap());
    place.max.x += MARGIN - 8.0;
    let mut ui = ui.new_child(UiBuilder::new().max_rect(place));
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut ui, |ui| {
        ui.set_max_width(width);
        ui.add_space(sp::XL);
        body(ui);
        // Room for a message, so it never covers the last line for good.
        ui.add_space(72.0);
    });
}

fn caption_button(ui: &mut egui::Ui, p: &Palette, rect: Rect, icon: Icon, name: &str) -> egui::Response {
    let resp = ui.interact(rect, ui.id().with(("caption", icon as u8)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let close = icon == Icon::Close;
    let hot = resp.hovered();
    // The red of Windows' own close button.
    let red = egui::Color32::from_rgb(0xC4, 0x2B, 0x1C);
    if hot || resp.has_focus() {
        ui.painter().rect_filled(rect, Rounding::ZERO, if close && hot { red } else { p.hover });
    }
    let color = if close && hot { egui::Color32::WHITE } else { p.text2 };
    icons::paint_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(12.0)), icon, color, 1.1);
    resp.on_hover_text(name)
}

/// Lets the frameless window be resized at its edges and corners, like any other window.
pub fn resize_edges(ctx: &egui::Context) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let screen = ctx.screen_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    const EDGE: f32 = 5.0;
    let left = pos.x <= screen.left() + EDGE;
    let right = pos.x >= screen.right() - EDGE;
    let bottom = pos.y >= screen.bottom() - EDGE;
    // The window buttons keep the top right corner for themselves.
    let top = pos.y <= screen.top() + EDGE && pos.x < screen.right() - CAPTION.x * 3.0;
    let (direction, cursor) = match (left, right, top, bottom) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (_, true, true, _) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (true, _, _, true) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        (true, ..) => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (_, true, ..) => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (ResizeDirection::North, CursorIcon::ResizeVertical),
        (_, _, _, true) => (ResizeDirection::South, CursorIcon::ResizeVertical),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}
