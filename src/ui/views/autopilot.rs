//! Auto-Pilot: when RamIQ steps in by itself, and what it does then.
//!
//! The last 24 hours are the control: the line across the chart is the limit, and dragging it
//! shows at once how often memory would have crossed it.

use chrono::{DateTime, Local, Timelike, Utc};
use eframe::egui::{self, Align, Align2, CursorIcon, Layout, Pos2, Rect, Rounding, Sense, Stroke, Ui, Vec2};

use crate::autostart::{self, Autostart};
use crate::efficiency;
use crate::format::{self, fmt_bytes};
use crate::memory::GB;
use crate::watch::{self, Day};

use super::super::theme::{self, sp, ty, with_alpha, Palette, RADIUS};
use super::super::widgets;
use super::super::App;

const DAY: i64 = 24 * 3600;
const CHART_H: f32 = 210.0;
const LIMITS: std::ops::RangeInclusive<f32> = 0.5..=8.0;

/// Name, limit in GB, seconds between checks, seconds to rest after a clean. Profiles only set
/// when to step in. What happens then stays the user's own choice, trimming apps above all.
const PROFILES: [(&str, f32, u64, u64); 3] =
    [("Gentle", 2.0, 30, 120), ("Balanced", 3.0, 20, 90), ("For 8 GB PCs", 1.5, 15, 60)];

pub fn render(app: &mut App, ui: &mut Ui, p: &Palette) {
    ui.spacing_mut().item_spacing.y = sp::XS;
    status(app, ui, p);
    ui.add_space(sp::LG);
    let day = watch::lock(&app.shared).day.clone();
    let total = app.snap.as_ref().map_or(16 * GB, |s| s.quick.total_physical_bytes);
    if let Some(limit) = chart(ui, p, &day, total, app.cfg.min_free_gb, app.cfg.watchdog_enabled) {
        app.change(|c| c.min_free_gb = limit);
    }
    ui.add_space(sp::SM);
    ui.horizontal(|ui| {
        let c = &app.cfg;
        let now = PROFILES.iter().position(|(_, gb, check, rest)| {
            (c.min_free_gb - gb).abs() < 0.05 && c.interval_sec == *check && c.cooldown_sec == *rest
        });
        let mut pick = now;
        let options = [0, 1, 2].map(|i| (Some(i), format!("{}: {} GB", PROFILES[i].0, trim_zeros(PROFILES[i].1))));
        widgets::segments(ui, p, &mut pick, &options);
        if let Some(i) = pick.filter(|_| pick != now) {
            let (_, gb, check, rest) = PROFILES[i];
            app.change(|c| (c.min_free_gb, c.interval_sec, c.cooldown_sec) = (gb, check, rest));
        }
    });
    ui.add_space(sp::XXL);
    widgets::two_columns(ui, app, |app, ui| stepping_in(app, ui, p), |app, ui| always(app, ui, p));
    ui.add_space(sp::XXL);
    activity(app, ui, p);
}

fn status(app: &mut App, ui: &mut Ui, p: &Palette) {
    let on = app.cfg.watchdog_enabled;
    let limit = app.cfg.min_free_gb;
    let (title, sub, color) = if !on {
        ("Auto-Pilot is off".to_string(), "Nothing happens by itself, however full memory gets.".to_string(), p.text2)
    } else if !app.cfg.can_step_in(app.is_admin) {
        let why = if app.is_admin {
            "Nothing is switched on that it could do. Pick something below."
        } else {
            "It is allowed to clean caches, but that needs admin rights. Click Unlock at the top right."
        };
        ("Auto-Pilot is on, but cannot help".to_string(), why.to_string(), p.warn)
    } else {
        let cleans = watch::lock(&app.shared).day.cleans.len();
        let sub = match cleans {
            0 => "It has not been needed in the last 24 hours.".to_string(),
            1 => "It stepped in once in the last 24 hours.".to_string(),
            n => format!("It stepped in {n} times in the last 24 hours."),
        };
        (format!("Steps in when less than {} GB is available", trim_zeros(limit)), sub, p.text2)
    };
    ui.horizontal(|ui| {
        if widgets::switch(ui, p, "Auto-Pilot", on, true).clicked() {
            app.change(|c| c.watchdog_enabled = !on);
        }
        ui.add_space(sp::SM);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(theme::din(title, ty::FIGURE, p.text));
            ui.label(theme::text(sub, ty::BODY, color));
        });
    });
}

/// 2.50 becomes "2.5", 3.00 becomes "3".
fn trim_zeros(gb: f32) -> String {
    format!("{gb:.2}").trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Available memory over the last day with the limit drawn across it. Returns a new limit while
/// it is dragged or moved with the arrow keys.
fn chart(ui: &mut Ui, p: &Palette, day: &Day, total: u64, limit: f32, active: bool) -> Option<f32> {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), CHART_H + 20.0), Sense::hover());
    let plot = Rect::from_min_max(Pos2::new(rect.left() + 30.0, rect.top() + 6.0), Pos2::new(rect.right(), rect.top() + CHART_H));
    let now = Utc::now().timestamp();
    // The highest reading sets the scale, but never below the limit's own range.
    let peak = day.samples.iter().map(|s| s.available).max().unwrap_or(total / 2) as f32 / GB as f32;
    let top = (peak * 1.12).max(limit * 1.3).max(4.0).ceil();
    let y_of = |gb: f32| plot.bottom() - gb / top * plot.height();
    let x_of = |at: i64| plot.right() - (now - at) as f32 / DAY as f32 * plot.width();
    let painter = ui.painter().clone();
    let font = theme::din_font(ty::SMALL);

    let step = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0].into_iter().find(|s| top / s <= 5.0).unwrap_or(64.0);
    let mut gb = 0.0;
    while gb <= top {
        painter.hline(plot.x_range(), y_of(gb), Stroke::new(1.0_f32, p.line));
        painter.text(Pos2::new(rect.left(), y_of(gb)), Align2::LEFT_CENTER, format!("{gb}"), font.clone(), p.text3);
        gb += step;
    }
    // Full hours on the user's clock, every four.
    let local = Local::now();
    let mut back = (local.hour() % 4) as i64 * 3600 + local.minute() as i64 * 60;
    while back < DAY {
        let x = x_of(now - back);
        if x > plot.left() + 20.0 && x < plot.right() - 16.0 {
            painter.text(Pos2::new(x, rect.bottom()), Align2::CENTER_BOTTOM, clock(now - back), font.clone(), p.text3);
        }
        back += 4 * 3600;
    }

    // A gap in the readings (PC off or asleep) stays a gap. A line across it would be invented.
    let mut run: Vec<Pos2> = Vec::new();
    let mut last = day.samples.front().map_or(0, |s| s.at);
    for s in &day.samples {
        if s.at - last > 300 && !run.is_empty() {
            widgets::area(&painter, &run, plot.bottom(), p.good);
            run.clear();
        }
        last = s.at;
        // One point per pixel is all a screen can show.
        let x = x_of(s.at);
        if run.last().is_none_or(|q| x - q.x >= 1.0) {
            run.push(Pos2::new(x, y_of(s.available as f32 / GB as f32)));
        }
    }
    if run.len() > 1 {
        widgets::area(&painter, &run, plot.bottom(), p.good);
    }
    if day.samples.len() < 2 {
        painter.text(plot.center(), Align2::CENTER_CENTER, "The chart fills up while RamIQ runs", theme::text_font(ty::BODY), p.text3);
    }
    for at in &day.cleans {
        let x = painter.round_to_pixel(x_of(*at)) + 0.5;
        painter.vline(x, plot.y_range(), Stroke::new(1.0_f32, with_alpha(p.signal, 90)));
        painter.circle_filled(Pos2::new(x, plot.bottom()), 3.5, p.signal);
    }

    // The limit: a line with a grip, wide enough to catch easily.
    let color = if active { p.signal } else { p.text3 };
    let y = y_of(limit);
    let grab = Rect::from_min_max(Pos2::new(plot.left(), y - 10.0), Pos2::new(plot.right(), y + 10.0));
    let resp = ui.interact(grab, ui.id().with("limit"), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::slider(true, limit as f64, "Step in below, in GB"));
    painter.hline(plot.x_range(), y, Stroke::new(if resp.hovered() || resp.dragged() { 2.5_f32 } else { 1.5 }, color));
    let label = painter.layout_no_wrap(format!("{} GB", trim_zeros(limit)), theme::din_font(ty::BODY), p.on_signal);
    let grip = Rect::from_min_size(
        Pos2::new(plot.right() - label.size().x - 20.0, y - 12.0),
        Vec2::new(label.size().x + 20.0, 24.0),
    );
    painter.rect_filled(grip, Rounding::same(RADIUS), if active { p.signal } else { p.text3 });
    painter.galley(grip.center() - label.size() * 0.5, label, p.on_signal);
    if resp.has_focus() {
        painter.rect_stroke(grip.expand(2.0), Rounding::same(RADIUS + 2.0), Stroke::new(2.0_f32, p.text));
    }

    // Reading under the pointer, unless the limit is being moved.
    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|pos| plot.contains(*pos) && !grab.contains(*pos) && ui.rect_contains_pointer(plot));
    if let Some(pos) = hover {
        let at = now - ((plot.right() - pos.x) / plot.width() * DAY as f32) as i64;
        if let Some(s) = day.samples.iter().min_by_key(|s| (s.at - at).abs()).filter(|s| (s.at - at).abs() < 300) {
            let dot = Pos2::new(x_of(s.at), y_of(s.available as f32 / GB as f32));
            painter.vline(dot.x, plot.y_range(), Stroke::new(1.0_f32, p.text3));
            painter.circle(dot, 4.0, p.good, Stroke::new(2.0_f32, p.bg));
            let text = format!("{}  {} available", clock(s.at), fmt_bytes(s.available));
            let galley = painter.layout_no_wrap(text, theme::din_font(ty::SMALL), p.text);
            let left = (dot.x + 10.0).min(plot.right() - galley.size().x - 16.0);
            let tag = Rect::from_min_size(Pos2::new(left, plot.top()), galley.size() + Vec2::new(16.0, 8.0));
            painter.rect(tag, Rounding::same(RADIUS), p.surface, Stroke::new(1.0_f32, p.line));
            painter.galley(tag.min + Vec2::new(8.0, 4.0), galley, p.text);
        }
    }

    let mut next = limit;
    // `drag_delta` keeps working when the pointer leaves the line, and the scale follows it.
    if resp.dragged() {
        if let Some(pos) = resp.interact_pointer_pos() {
            next = (plot.bottom() - pos.y) / plot.height() * top;
        }
    }
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
        next += ui.input(|i| i.num_presses(egui::Key::ArrowUp) as f32 - i.num_presses(egui::Key::ArrowDown) as f32) * 0.25;
    }
    resp.on_hover_cursor(CursorIcon::ResizeVertical);
    let next = ((next * 4.0).round() / 4.0).clamp(*LIMITS.start(), LIMITS.end().min(total as f32 / GB as f32 * 0.5));
    ((next - limit).abs() > 0.01).then_some(next)
}

fn clock(at: i64) -> String {
    DateTime::from_timestamp(at, 0).map_or_else(String::new, |t| t.with_timezone(&Local).format("%H:%M").to_string())
}

fn stepping_in(app: &mut App, ui: &mut Ui, p: &Palette) {
    ui.spacing_mut().item_spacing.y = sp::SM;
    widgets::heading(ui, p, "When memory runs short");
    let cfg = app.cfg.clone();
    let needs_admin = if app.is_admin { "" } else { " Needs admin rights." };
    toggle(ui, p, "Clean caches", &format!("Merges identical pages and empties the least useful cache. Apps are left alone.{needs_admin}"), cfg.purge_standby, || {
        app.change(|c| c.purge_standby = !c.purge_standby)
    });
    widgets::line(ui, p);
    toggle(ui, p, "Trim every background app", "Asks them all to hand memory back. They read it in again when you use them, which can feel like a short pause.", cfg.auto_shrink_background, || {
        app.change(|c| c.auto_shrink_background = !c.auto_shrink_background)
    });
    let running = app.running_apps();
    if !cfg.auto_shrink_background {
        ui.label(theme::strong("Trim only these", ty::BODY, p.text));
        if let Some(csv) = widgets::app_list(ui, p, "trim", &cfg.trim_targets_csv, &running) {
            app.change(|c| c.trim_targets_csv = csv);
        }
    }
    widgets::line(ui, p);
    let mut every = cfg.interval_sec as f64;
    ui.label(theme::strong("Check every", ty::BODY, p.text));
    if widgets::slider(ui, p, "Check every", &mut every, 10.0..=180.0, 5.0, |v| format!("{v} s")).changed() {
        app.change(|c| c.interval_sec = every as u64);
    }
    let mut rest = cfg.cooldown_sec as f64;
    ui.label(theme::strong("Rest after a clean", ty::BODY, p.text));
    if widgets::slider(ui, p, "Rest after a clean", &mut rest, 60.0..=600.0, 30.0, |v| format!("{v} s")).changed() {
        app.change(|c| c.cooldown_sec = rest as u64);
    }
    ui.label(theme::text("When cleaning does not help, it waits longer each time, up to 30 minutes.", ty::SMALL, p.text3));
}

fn always(app: &mut App, ui: &mut Ui, p: &Palette) {
    ui.spacing_mut().item_spacing.y = sp::SM;
    widgets::heading(ui, p, "All the time");
    let cfg = app.cfg.clone();
    widgets::setting(ui, p, "Keep these in Efficiency mode", "They run slower and cooler until you switch to them.", |_| {});
    let running = app.running_apps();
    if let Some(csv) = widgets::app_list(ui, p, "eco", &cfg.auto_eco_apps_csv, &running) {
        app.change(|c| c.auto_eco_apps_csv = csv);
    }
    let refused = efficiency::refused_targets(&cfg.parsed_eco_targets());
    if !refused.is_empty() {
        ui.label(theme::text(format!("RamIQ never touches {}.", format::list(&refused)), ty::SMALL, p.warn));
    }
    widgets::line(ui, p);
    let needs_admin = if app.is_admin { "" } else { " Needs admin rights." };
    toggle(ui, p, "Empty a large cache", &format!("For games that stutter when unused memory is nearly gone while the cache is full.{needs_admin}"), cfg.standby_guard_enabled, || {
        app.change(|c| c.standby_guard_enabled = !c.standby_guard_enabled)
    });
    if cfg.standby_guard_enabled {
        let gb = |mb: f64| fmt_bytes(mb as u64 * 1024 * 1024);
        let mut size = cfg.standby_guard_mb as f64;
        ui.label(theme::text("Cache larger than", ty::SMALL, p.text2));
        if widgets::slider(ui, p, "Cache larger than", &mut size, 1024.0..=8192.0, 256.0, gb).changed() {
            app.change(|c| c.standby_guard_mb = size as u32);
        }
        let mut free = cfg.standby_min_free_mb as f64;
        ui.label(theme::text("Free memory below", ty::SMALL, p.text2));
        if widgets::slider(ui, p, "Free memory below", &mut free, 256.0..=4096.0, 128.0, gb).changed() {
            app.change(|c| c.standby_min_free_mb = free as u32);
        }
    }
    widgets::line(ui, p);
    toggle(ui, p, "Tell me when memory runs low", "A Windows notification, at most every 30 minutes.", cfg.notify_low_memory, || {
        app.change(|c| c.notify_low_memory = !c.notify_low_memory)
    });
    widgets::line(ui, p);
    autostart_row(app, ui, p);
    widgets::line(ui, p);
    toggle(ui, p, "Stay in the tray when closed", "The window is freed, Auto-Pilot keeps running.", cfg.minimize_to_tray_on_close, || {
        app.change(|c| c.minimize_to_tray_on_close = !c.minimize_to_tray_on_close)
    });
}

fn toggle(ui: &mut Ui, p: &Palette, title: &str, detail: &str, on: bool, flip: impl FnOnce()) {
    let mut clicked = false;
    widgets::setting(ui, p, title, detail, |ui| clicked = widgets::switch(ui, p, title, on, true).clicked());
    if clicked {
        flip();
    }
}

fn autostart_row(app: &mut App, ui: &mut Ui, p: &Palette) {
    let state = app.scan.as_ref().map(|s| s.autostart);
    let (detail, color) = match state {
        Some(Autostart::Admin) => ("Starts in the tray with admin rights.", p.text3),
        Some(Autostart::Standard) => ("Starts in the tray without admin rights, so it cannot clean caches.", p.text3),
        Some(Autostart::UnsafeAdmin) => (
            "An older version set this up in an unsafe way: any program could replace RamIQ and get admin rights. Switch it off and on again to repair it.",
            p.warn,
        ),
        _ => ("Starts in the tray, without a window.", p.text3),
    };
    let on = state.is_some_and(|s| s != Autostart::Off);
    let ready = state.is_some() && app.busy.is_none();
    let mut clicked = false;
    ui.horizontal_top(|ui| {
        let text_w = (ui.available_width() - 70.0).max(160.0);
        ui.allocate_ui_with_layout(Vec2::new(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(text_w);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(theme::strong("Start when I sign in", ty::BODY, p.text));
            ui.label(theme::text(detail, ty::SMALL, color));
        });
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            clicked = widgets::switch(ui, p, "Start when I sign in", on, ready).clicked();
        });
    });
    if clicked {
        let ctx = ui.ctx().clone();
        app.act(&ctx, "Changing sign-in start", false, true, move || {
            if on { autostart::disable() } else { autostart::enable() }
        });
    }
}

fn activity(app: &App, ui: &mut Ui, p: &Palette) {
    widgets::heading(ui, p, "What it did");
    let lines: Vec<_> = watch::lock(&app.shared).logs.iter().rev().take(40).cloned().collect();
    if lines.is_empty() {
        ui.label(theme::text("Nothing yet.", ty::BODY, p.text3));
        return;
    }
    let today = Local::now().date_naive();
    egui::ScrollArea::vertical().id_salt("log").max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
        for l in lines {
            ui.horizontal_top(|ui| {
                let when = match l.at {
                    Some(t) if t.date() == today => t.format("%H:%M").to_string(),
                    Some(t) => t.format("%-d %b, %H:%M").to_string(),
                    None => String::new(),
                };
                ui.allocate_ui_with_layout(Vec2::new(96.0, 20.0), Layout::left_to_right(Align::Min), |ui| {
                    ui.set_width(96.0);
                    ui.label(theme::din(when, ty::BODY, p.text3));
                });
                ui.add(egui::Label::new(theme::text(l.text, ty::BODY, p.text2)).wrap());
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_read_like_people_write_them() {
        assert_eq!(trim_zeros(2.5), "2.5");
        assert_eq!(trim_zeros(3.0), "3");
        assert_eq!(trim_zeros(1.25), "1.25");
    }
}
