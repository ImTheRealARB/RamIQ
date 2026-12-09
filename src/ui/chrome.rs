//! Window chrome: frameless resize, the title bar, and the navigation sidebar.
//!
//! Anatomy (every rect comes from `shell_layout` / `sidebar_regions`, so nothing is
//! positioned by magic numbers scattered through the drawing code):
//!
//! ```text
//! +- sidebar (full height) -+- title bar: drag region, busy state, caption buttons -+
//! | toggle  RamIQ           |                                                        |
//! | nav items               | page content (scrolls)                                 |
//! | footer icon row         |                                                        |
//! +-------------------------+--------------------------------------------------------+
//! ```

use std::sync::atomic::Ordering;

use eframe::egui::{
    self, Align, Align2, CursorIcon, Layout, Pos2, Rect, ResizeDirection, Rounding, Sense,
    Stroke, Vec2, ViewportCommand,
};

use crate::{config, winapi};

use super::icons::{self, Icon};
use super::theme::{self, sp, ty, ThemeMode, ThemePalette, RADIUS_CONTROL};
use super::widgets;
use super::{RamIQApp, Tab};

pub const TITLE_BAR_H: f32 = 36.0;
pub const SIDEBAR_W: f32 = 212.0;
pub const SIDEBAR_W_COMPACT: f32 = 56.0;
const NAV_ROW_H: f32 = 32.0;
const FOOTER_BTN: f32 = 32.0;
/// Width of each Windows-style caption button on the right of the title bar.
const CAPTION_BTN_W: f32 = 46.0;

/// The screen regions of the shell for one frame.
pub struct ShellLayout {
    pub sidebar: Rect,
    pub title_bar: Rect,
    pub content: Rect,
}

/// Splits the window into sidebar, title bar and content. `sidebar_w` animates between the
/// expanded and compact widths.
pub fn shell_layout(full: Rect, sidebar_w: f32) -> ShellLayout {
    let sidebar = Rect::from_min_size(full.min, Vec2::new(sidebar_w, full.height()));
    let title_bar = Rect::from_min_max(
        Pos2::new(sidebar.right(), full.top()),
        Pos2::new(full.right(), full.top() + TITLE_BAR_H),
    );
    let content = Rect::from_min_max(Pos2::new(sidebar.right(), title_bar.bottom()), full.max);
    ShellLayout { sidebar, title_bar, content }
}

/// Splits the sidebar into header (wordmark), scrollable nav, and footer. The footer has a
/// fixed height and the nav takes what is left, so they never overlap at any window height.
pub(crate) fn sidebar_regions(sidebar: Rect, compact: bool) -> (Rect, Rect, Rect) {
    let footer_h = if compact {
        // four stacked buttons, three gaps, top and bottom padding
        FOOTER_BTN * 4.0 + sp::XS * 3.0 + sp::MD + sp::SM
    } else {
        FOOTER_BTN + sp::MD + sp::SM
    };
    let header = Rect::from_min_size(sidebar.min, Vec2::new(sidebar.width(), TITLE_BAR_H + sp::SM));
    let footer_top = (sidebar.bottom() - footer_h).max(header.bottom() + NAV_ROW_H);
    let nav = Rect::from_min_max(
        Pos2::new(sidebar.left(), header.bottom()),
        Pos2::new(sidebar.right(), footer_top),
    );
    let footer = Rect::from_min_max(Pos2::new(sidebar.left(), footer_top), sidebar.max);
    (header, nav, footer)
}

/// Native-feeling edge and corner resizing for the frameless window.
pub fn handle_frameless_resize(ctx: &egui::Context) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let screen = ctx.screen_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };

    const EDGE: f32 = 5.0;
    let left = pos.x <= screen.left() + EDGE;
    let right = pos.x >= screen.right() - EDGE;
    let bottom = pos.y >= screen.bottom() - EDGE;
    // The caption buttons own the top-right corner, so the top edge stops short of them.
    let top = pos.y <= screen.top() + EDGE && pos.x < screen.right() - CAPTION_BTN_W * 3.0;

    let dir = match (left, right, top, bottom) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };
    if let Some((resize_dir, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(resize_dir));
        }
    }
}

/// Title bar: a drag region, the busy state of background work, and the caption buttons.
pub fn render_title_bar(app: &mut RamIQApp, ui: &mut egui::Ui, ctx: &egui::Context, p: &ThemePalette, rect: Rect) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let controls = Rect::from_min_max(Pos2::new(rect.right() - CAPTION_BTN_W * 3.0, rect.top()), rect.max);
    let drag = Rect::from_min_max(rect.min, Pos2::new(controls.left(), rect.bottom()));

    let drag_resp = ui.interact(drag, ui.id().with("title_drag"), Sense::click_and_drag());
    if drag_resp.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if drag_resp.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }

    // Busy state: a quiet spinner and label while a background worker runs.
    if let Some(busy) = &app.busy_label {
        let area = drag.shrink2(Vec2::new(sp::XXL, 0.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(area), |ui| {
            ui.horizontal_centered(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(p.text3));
                ui.label(theme::body(busy, ty::SMALL, p.text3));
            });
        });
    }

    // Caption buttons in Windows order: minimize, maximize/restore, close.
    let btn = |i: usize| {
        Rect::from_min_size(
            Pos2::new(controls.left() + CAPTION_BTN_W * i as f32, rect.top()),
            Vec2::new(CAPTION_BTN_W, rect.height()),
        )
    };
    if caption_button(ui, p, btn(0), Icon::Minimize, false).on_hover_text("Minimize").clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
    let max_tip = if maximized { "Restore" } else { "Maximize" };
    if caption_button(ui, p, btn(1), Icon::Maximize, false).on_hover_text(max_tip).clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
    let close_tip = if app.config_draft.minimize_to_tray_on_close {
        "Close to tray (Auto-Pilot keeps running)"
    } else {
        "Quit RamIQ"
    };
    if caption_button(ui, p, btn(2), Icon::Close, true).on_hover_text(close_tip).clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

fn caption_button(ui: &mut egui::Ui, p: &ThemePalette, rect: Rect, icon: Icon, is_close: bool) -> egui::Response {
    let resp = ui.interact(rect, ui.id().with(("caption", rect.left() as i32)), Sense::click());
    let hovered = resp.hovered();
    let fill = match (hovered, is_close) {
        // Windows' own close-button red, so the affordance matches every other app.
        (true, true) => egui::Color32::from_rgb(0xC4, 0x2B, 0x1C),
        (true, false) => p.hover,
        _ => egui::Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, Rounding::ZERO, fill);
    let col = if hovered && is_close { egui::Color32::WHITE } else { p.text2 };
    icons::paint_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(10.0)), icon, col, 1.0);
    resp
}

/// Sidebar: wordmark, navigation, and a footer row of icon buttons.
pub fn render_sidebar(app: &mut RamIQApp, ui: &mut egui::Ui, ctx: &egui::Context, p: &ThemePalette, rect: Rect, compact: bool) {
    ui.painter().rect_filled(rect, Rounding::ZERO, p.sidebar);
    ui.painter().vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0_f32, p.hairline));
    let (header, nav, footer) = sidebar_regions(rect, compact);

    // Header doubles as a drag region for the window.
    let drag_resp = ui.interact(header, ui.id().with("sidebar_drag"), Sense::click_and_drag());
    if drag_resp.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    let toggle_rect = Rect::from_min_size(Pos2::new(header.left() + sp::MD, header.top() + 4.0), Vec2::splat(FOOTER_BTN));
    let tip = if compact { "Expand sidebar (Ctrl+B)" } else { "Collapse sidebar (Ctrl+B)" };
    let toggle = ui.allocate_new_ui(egui::UiBuilder::new().max_rect(toggle_rect), |ui| {
        widgets::icon_button(ui, p, Icon::SidebarToggle, Vec2::splat(FOOTER_BTN), false)
    });
    if toggle.inner.on_hover_text(tip).clicked() {
        app.config_draft.sidebar_compact = !app.config_draft.sidebar_compact;
        save_config_or_toast(app);
    }
    if !compact {
        ui.painter().text(
            Pos2::new(toggle_rect.right() + sp::SM, toggle_rect.center().y),
            Align2::LEFT_CENTER,
            "RamIQ",
            theme::semibold_font(ty::HEADING),
            p.text,
        );
    }

    // Navigation.
    let counts = nav_counts(app);
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(nav.shrink2(Vec2::new(sp::SM, 0.0))), |ui| {
        ui.set_clip_rect(nav);
        egui::ScrollArea::vertical()
            .id_salt("sidebar_nav")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (tab, icon, label) in NAV {
                    let count = counts.iter().find(|(t, _)| *t == tab).map(|(_, c)| c.clone());
                    let resp = nav_row(ui, p, icon, label, count, app.tab == tab, compact);
                    let resp = if compact { resp.on_hover_text(label) } else { resp };
                    if resp.clicked() {
                        app.tab = tab;
                    }
                }
            });
    });

    // Footer: theme, admin, hide to tray, quit.
    let inner = Rect::from_min_max(
        Pos2::new(footer.left() + sp::MD, footer.top() + sp::SM),
        Pos2::new(footer.right() - sp::MD, footer.bottom() - sp::MD),
    );
    let layout = if compact { Layout::top_down(Align::Center) } else { Layout::left_to_right(Align::Center) };
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner).layout(layout), |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(sp::XS);
        let size = Vec2::splat(FOOTER_BTN);

        let (theme_icon, next) = match app.active_theme {
            ThemeMode::Dark => (Icon::Moon, ThemeMode::Light),
            ThemeMode::Light => (Icon::Sun, ThemeMode::Dark),
        };
        if widgets::icon_button(ui, p, theme_icon, size, false)
            .on_hover_text(format!("Switch to {} theme (Ctrl+T)", next.display_name()))
            .clicked()
        {
            app.set_theme(next, ctx);
        }

        if app.is_admin {
            let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
            icons::paint_icon(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(14.0)), Icon::Shield, p.good, 1.3);
            resp.on_hover_text("Full Control is on (running as administrator)");
        } else {
            let resp = widgets::icon_button(ui, p, Icon::Lock, size, false);
            // A small warn dot says "something to do here" without another card.
            ui.painter().circle_filled(resp.rect.right_top() + Vec2::new(-8.0, 8.0), 3.0, p.warn);
            if resp
                .on_hover_text("Unlock Full Control: restart as administrator to allow standby purges, page combining, and service and pagefile changes")
                .clicked()
            {
                match winapi::relaunch_as_admin() {
                    Ok(()) => {
                        app.quit_flag.store(true, Ordering::SeqCst);
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    Err(e) => app.set_toast(e, true),
                }
            }
        }

        if widgets::icon_button(ui, p, Icon::Tray, size, false)
            .on_hover_text("Hide to tray (Auto-Pilot keeps running)")
            .clicked()
        {
            app.hide_to_tray(ctx);
        }
        if widgets::icon_button(ui, p, Icon::Power, size, true)
            .on_hover_text("Quit RamIQ")
            .clicked()
        {
            app.quit_flag.store(true, Ordering::SeqCst);
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    });
}

const NAV: [(Tab, Icon, &str); 6] = [
    (Tab::Home, Icon::Home, "Overview"),
    (Tab::Startup, Icon::Startup, "Startup apps"),
    (Tab::Services, Icon::Services, "Services"),
    (Tab::AutoPilot, Icon::AutoPilot, "Auto-Pilot"),
    (Tab::Tuning, Icon::Tuning, "Tuning"),
    (Tab::History, Icon::History, "History"),
];

/// Right-aligned counts in the nav: things that need a look, not decoration.
fn nav_counts(app: &RamIQApp) -> Vec<(Tab, String)> {
    let mut out = Vec::new();
    let enabled = app.startup_items.iter().filter(|i| i.enabled).count();
    if enabled > 0 {
        out.push((Tab::Startup, enabled.to_string()));
    }
    let ghosts = app.audit_report.as_ref().map(|r| r.ghost_services.len()).unwrap_or(0);
    if ghosts > 0 {
        out.push((Tab::Services, ghosts.to_string()));
    }
    if app.config_draft.watchdog_enabled {
        out.push((Tab::AutoPilot, "On".to_string()));
    }
    let undoable = app.undo_entries.iter().filter(|e| !e.reverted).count();
    if undoable > 0 {
        out.push((Tab::History, undoable.to_string()));
    }
    out
}

fn nav_row(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    icon: Icon,
    label: &str,
    count: Option<String>,
    selected: bool,
    compact: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), NAV_ROW_H), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            p.selected
        } else if resp.hovered() {
            p.hover
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, Rounding::same(RADIUS_CONTROL), fill);

        let icon_col = if selected { p.signal } else { p.text2 };
        let text_col = if selected { p.text } else { p.text2 };
        let icon_center = if compact {
            rect.center()
        } else {
            Pos2::new(rect.left() + sp::MD + 8.0, rect.center().y)
        };
        icons::paint_icon(ui.painter(), Rect::from_center_size(icon_center, Vec2::splat(16.0)), icon, icon_col, 1.4);

        if !compact {
            let font = if selected { theme::semibold_font(ty::BODY) } else { egui::FontId::proportional(ty::BODY) };
            ui.painter().text(
                Pos2::new(rect.left() + sp::MD + 16.0 + sp::MD, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                text_col,
            );
            if let Some(c) = count {
                ui.painter().text(
                    Pos2::new(rect.right() - sp::MD, rect.center().y),
                    Align2::RIGHT_CENTER,
                    c,
                    egui::FontId::proportional(ty::SMALL),
                    p.text3,
                );
            }
        } else if count.is_some() {
            ui.painter().circle_filled(rect.right_top() + Vec2::new(-10.0, 9.0), 2.5, p.text3);
        }
    }
    resp
}

/// Persists the config and surfaces a failure instead of silently dropping it.
fn save_config_or_toast(app: &mut RamIQApp) {
    if let Err(e) = config::save_config(&app.config_draft) {
        app.set_toast(e, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_regions_never_overlap_at_min_height() {
        // 580px is the window's minimum height.
        let sidebar = Rect::from_min_size(Pos2::ZERO, Vec2::new(SIDEBAR_W, 580.0));
        for compact in [false, true] {
            let (header, nav, footer) = sidebar_regions(sidebar, compact);
            assert!(header.bottom() <= nav.top() + 0.01);
            assert!(nav.bottom() <= footer.top() + 0.01);
            assert!(footer.bottom() <= sidebar.bottom() + 0.01);
            assert!(nav.height() >= NAV_ROW_H, "nav must keep at least one row visible");
        }
    }

    #[test]
    fn shell_layout_tiles_the_window_exactly() {
        let full = Rect::from_min_size(Pos2::ZERO, Vec2::new(880.0, 580.0));
        let l = shell_layout(full, SIDEBAR_W);
        assert_eq!(l.sidebar.right(), l.content.left());
        assert_eq!(l.title_bar.bottom(), l.content.top());
        assert_eq!(l.content.right(), full.right());
        assert_eq!(l.content.bottom(), full.bottom());
    }
}
