//! Memory: how much is available, who has the rest, and what to do about it.

use eframe::egui::{self, Align, Layout, Pos2, Rect, Rounding, Sense, Ui, UiBuilder, Vec2};

use crate::audit::{self, Lead};
use crate::efficiency;
use crate::format::{self, fmt_bytes};
use crate::memory::{MemorySnapshot, Pressure, ProcessGroup, GB};
use crate::trim::TrimOptions;

use super::super::icons::{self, Icon};
use super::super::stick::Stick;
use super::super::theme::{self, sp, ty, Palette, RADIUS};
use super::super::widgets::{self, Button};
use super::super::{App, Page, TRAIL_LEN};
use super::startup::Tab;

const ROW_H: f32 = 40.0;
const PANEL_W: f32 = 328.0;
const NEEDS_ADMIN: &str = "Needs admin rights. Click Unlock at the top right.";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Sort {
    #[default]
    Memory,
    Reserved,
    Name,
}

#[derive(Default)]
pub struct MemoryView {
    /// The program whose details are open, by lowercase file name.
    pub selected: Option<String>,
    query: String,
    show_windows: bool,
    sort: Sort,
    /// Places of the chips on the stick, kept so they do not jump around.
    chips: Vec<String>,
}

pub fn render(app: &mut App, ui: &mut Ui, p: &Palette) {
    let Some(snap) = app.snap.clone() else {
        return widgets::loading(ui, p, "Reading memory");
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.add_space(sp::LG);
    headline(app, ui, p, &snap);
    ui.add_space(sp::LG);

    let height = (ui.available_height() * 0.36).clamp(150.0, 320.0);
    let mut chips = std::mem::take(&mut app.memory_view.chips);
    let picture = Stick {
        snap: &snap,
        parts: &app.parts,
        faces: &app.faces,
        selected: app.memory_view.selected.as_deref(),
    };
    let clicked = picture.show(ui, p, &mut chips, height);
    app.memory_view.chips = chips;
    if let Some(key) = clicked {
        select(app, key);
    }
    ui.add_space(sp::LG);

    // The list on the left takes what the panel leaves over; both reach the bottom.
    let rest = ui.available_rect_before_wrap();
    let split = rest.right() - PANEL_W;
    let list = Rect::from_min_max(rest.min, Pos2::new(split - sp::XL, rest.bottom()));
    let side = Rect::from_min_max(Pos2::new(split, rest.top()), Pos2::new(rest.right(), rest.bottom() - sp::LG));
    ui.allocate_new_ui(UiBuilder::new().max_rect(list), |ui| apps(app, ui, p, &snap));
    ui.allocate_new_ui(UiBuilder::new().max_rect(side), |ui| panel(app, ui, p, &snap));
}

/// A click on the selected program closes its details again.
fn select(app: &mut App, key: String) {
    let view = &mut app.memory_view;
    view.selected = (view.selected.as_ref() != Some(&key)).then_some(key);
}

fn headline(app: &mut App, ui: &mut Ui, p: &Palette, snap: &MemorySnapshot) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 66.0), Sense::hover());
    let q = &snap.quick;
    let color = match q.pressure() {
        Pressure::Fine => p.text,
        Pressure::Tight => p.warn,
        Pressure::Low => p.crit,
    };
    let number = format!("{:.1}", q.available_physical_bytes as f64 / GB as f64);
    let number = ui.painter().layout_no_wrap(number, theme::din_font(ty::DISPLAY), color);
    // A fixed place for four characters, so the text beside it does not move with the digits.
    let digit = ui.fonts(|f| f.glyph_width(&theme::din_font(ty::DISPLAY), '0'));
    let text_x = rect.left() + number.size().x.max(digit * 2.3) + sp::LG;
    ui.painter().galley(Pos2::new(rect.left(), rect.center().y - number.size().y * 0.5), number, color);

    let buttons = Rect::from_min_max(Pos2::new(rect.right() - 262.0, rect.top()), rect.max);
    ui.allocate_new_ui(UiBuilder::new().max_rect(buttons).layout(Layout::right_to_left(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = sp::SM;
        let idle = app.busy.is_none();
        let ctx = ui.ctx().clone();
        let clean = Button::new("Quick clean").primary().icon(Icon::Sparkles).enabled(idle && app.is_admin);
        let clean = clean.show(ui, p).on_hover_text(if app.is_admin {
            "Merges identical pages and empties the least useful cache. Apps are left alone. (Ctrl+Shift+C)"
        } else {
            NEEDS_ADMIN
        });
        if clean.clicked() {
            app.clean(&ctx, "Cleaning", TrimOptions::smart_quick_clean());
        }
        let trim = Button::new("Trim apps").enabled(idle).show(ui, p).on_hover_text(
            "Asks every app to hand back memory it is not using. It comes back as you use them, which can feel like a short pause.",
        );
        if trim.clicked() {
            app.clean(&ctx, "Trimming apps", TrimOptions::shrink_all_safe_apps());
        }
    });

    let width = buttons.left() - text_x - sp::LG;
    let first = format!("GB available of {:.1}", q.total_physical_bytes as f64 / GB as f64);
    let first = widgets::one_line(ui, &first, theme::din_font(ty::TITLE), p.text, width);
    let biggest = snap
        .groups
        .iter()
        .filter(|g| !g.is_compression_store() && !app.is_windows(&g.key))
        .max_by_key(|g| g.ram_bytes)
        .map(|g| (app.title(&g.key), g.ram_bytes));
    let text = audit::verdict(snap, &app.parts, biggest.as_ref().map(|(t, b)| (t.as_str(), *b)));
    let second = ui.painter().layout(text, theme::text_font(ty::BODY), p.text2, width);
    let y = rect.center().y - (first.size().y + second.size().y + 2.0) * 0.5;
    ui.painter().galley(Pos2::new(text_x, y), first.clone(), p.text);
    ui.painter().galley(Pos2::new(text_x, y + first.size().y + 2.0), second, p.text2);
}

// ------------------------------------------------------------------------------------------------
// List
// ------------------------------------------------------------------------------------------------

fn apps(app: &mut App, ui: &mut Ui, p: &Palette, snap: &MemorySnapshot) {
    let groups: Vec<&ProcessGroup> = snap.groups.iter().filter(|g| !g.is_compression_store()).collect();
    let windows = groups.iter().filter(|g| app.is_windows(&g.key)).count();

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = sp::MD;
        let options =
            [(false, format!("Apps {}", groups.len() - windows)), (true, format!("Windows {windows}"))];
        widgets::segments(ui, p, &mut app.memory_view.show_windows, &options);
        let width = ui.available_width().min(240.0);
        widgets::search(ui, p, &mut app.memory_view.query, "Find a program", width, app.focus_search);
    });
    ui.add_space(sp::SM);

    let query = app.memory_view.query.trim().to_lowercase();
    let mut rows: Vec<(&ProcessGroup, String)> = groups
        .into_iter()
        .map(|g| (g, app.title(&g.key)))
        .filter(|(g, title)| {
            if query.is_empty() {
                app.is_windows(&g.key) == app.memory_view.show_windows
            } else {
                // A search looks everywhere: nobody knows in advance what counts as Windows.
                g.key.contains(&query) || title.to_lowercase().contains(&query)
            }
        })
        .collect();
    match app.memory_view.sort {
        Sort::Memory => rows.sort_by_key(|(g, _)| std::cmp::Reverse(g.ram_bytes)),
        Sort::Reserved => rows.sort_by_key(|(g, _)| std::cmp::Reverse(g.commit_bytes)),
        Sort::Name => rows.sort_by_cached_key(|(_, title)| title.to_lowercase()),
    }
    table_head(app, ui, p);
    if rows.is_empty() {
        return widgets::empty(ui, p, "No program matches.");
    }

    let top = rows.iter().map(|(g, _)| g.ram_bytes).max().unwrap_or(1).max(1);
    let mut clicked = None;
    // Only the visible rows are built, so 300 programs cost as much as ten.
    egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
        for (g, title) in &rows[range] {
            if row(app, ui, p, g, title, top) {
                clicked = Some(g.key.clone());
            }
        }
    });
    if let Some(key) = clicked {
        select(app, key);
    }
}

/// Right edges of the number columns, seen from the right end of a row, and room for the bar.
struct Columns {
    reserved: f32,
    memory: f32,
    bar: Option<(f32, f32)>,
    name_end: f32,
}

fn columns(row: Rect) -> Columns {
    let reserved = row.right() - sp::MD;
    let memory = reserved - 88.0;
    let bar_right = memory - 76.0;
    let bar = (row.width() > 560.0).then(|| (bar_right - row.width() * 0.22, bar_right));
    Columns { reserved, memory, bar, name_end: bar.map_or(bar_right, |b| b.0) - sp::MD }
}

fn table_head(app: &mut App, ui: &mut Ui, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
    let c = columns(rect);
    for (sort, label, x, align) in [
        (Sort::Name, "Name", rect.left() + sp::SM, egui::Align2::LEFT_CENTER),
        (Sort::Memory, "Memory", c.memory, egui::Align2::RIGHT_CENTER),
        (Sort::Reserved, "Reserved", c.reserved, egui::Align2::RIGHT_CENTER),
    ] {
        let on = app.memory_view.sort == sort;
        let galley = ui.painter().layout_no_wrap(label.into(), theme::strong_font(ty::SMALL), p.text);
        let place = align.anchor_size(Pos2::new(x, rect.center().y), galley.size()).expand2(Vec2::new(4.0, 4.0));
        let resp = ui.interact(place, ui.id().with(("sort", label)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, format!("Sort by {label}")));
        let color = if on || resp.hovered() { p.text } else { p.text3 };
        ui.painter().text(Pos2::new(x, rect.center().y), align, label, theme::strong_font(ty::SMALL), color);
        if on {
            let line = place.shrink2(Vec2::new(4.0, 0.0));
            ui.painter().hline(line.x_range(), rect.bottom() - 1.0, egui::Stroke::new(2.0_f32, p.signal));
        }
        widgets::focus_ring(ui, p, &resp);
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            app.memory_view.sort = sort;
        }
    }
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0_f32, p.line));
}

fn row(app: &App, ui: &mut Ui, p: &Palette, g: &ProcessGroup, title: &str, top: u64) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
    let chosen = app.memory_view.selected.as_ref() == Some(&g.key);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, format!("{title}, {}", fmt_bytes(g.ram_bytes)))
    });
    if chosen || resp.hovered() {
        ui.painter().rect_filled(rect, Rounding::same(RADIUS), if chosen { p.pressed } else { p.hover });
    }
    let face = app.faces.get(&g.key);
    let c = columns(rect);
    let y = rect.center().y;
    let icon = Rect::from_center_size(Pos2::new(rect.left() + sp::SM + 11.0, y), Vec2::splat(22.0));
    widgets::app_icon(ui, p, icon, face, title);

    let x = icon.right() + 11.0;
    let name = widgets::one_line(ui, title, theme::strong_font(ty::BODY), p.text, c.name_end - x - 90.0);
    let mut after = x + name.size().x + sp::SM;
    ui.painter().galley(Pos2::new(x, y - name.size().y * 0.5), name, p.text);
    if app.eco.contains(&g.key) {
        icons::paint_icon(ui.painter(), Rect::from_center_size(Pos2::new(after + 6.0, y), Vec2::splat(13.0)), Icon::Leaf, p.good, 1.3);
        after += 18.0;
    }
    if g.pids.len() > 1 && c.name_end - after > 20.0 {
        let n = widgets::one_line(ui, &format!("{} processes", g.pids.len()), theme::text_font(ty::SMALL), p.text3, c.name_end - after);
        ui.painter().galley(Pos2::new(after, y - n.size().y * 0.5), n, p.text3);
    }
    if let Some((left, right)) = c.bar {
        let track = Rect::from_min_max(Pos2::new(left, y - 3.0), Pos2::new(right, y + 3.0));
        let width = (g.ram_bytes as f32 / top as f32 * track.width()).max(2.0);
        ui.painter().rect_filled(track.with_max_x(left + width), Rounding::same(1.0), p.signal);
    }
    let right = egui::Align2::RIGHT_CENTER;
    ui.painter().text(Pos2::new(c.memory, y), right, fmt_bytes(g.ram_bytes), theme::text_font(ty::BODY), p.text);
    ui.painter().text(Pos2::new(c.reserved, y), right, fmt_bytes(g.commit_bytes), theme::text_font(ty::BODY), p.text3);
    widgets::focus_ring(ui, p, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

// ------------------------------------------------------------------------------------------------
// Side panel
// ------------------------------------------------------------------------------------------------

fn panel(app: &mut App, ui: &mut Ui, p: &Palette, snap: &MemorySnapshot) {
    let chosen = app.memory_view.selected.as_ref().and_then(|key| snap.groups.iter().find(|g| g.key == *key)).cloned();
    egui::Frame::none().fill(p.surface).rounding(Rounding::same(RADIUS)).inner_margin(egui::Margin::same(sp::LG)).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        egui::ScrollArea::vertical().id_salt("panel").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.set_max_width(ui.available_width() - sp::SM); // keeps the text clear of the scroll bar
            match chosen {
                Some(g) => details(app, ui, p, &g),
                None => findings(app, ui, p),
            }
        });
    });
}

fn details(app: &mut App, ui: &mut Ui, p: &Palette, g: &ProcessGroup) {
    let ctx = ui.ctx().clone();
    let title = app.title(&g.key);
    ui.horizontal(|ui| {
        let (icon, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
        widgets::app_icon(ui, p, icon, app.faces.get(&g.key), &title);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.set_width((ui.available_width() - 38.0).max(80.0));
            ui.add(egui::Label::new(theme::din(&title, ty::TITLE, p.text)).truncate());
            let company = app.faces.get(&g.key).and_then(|f| f.info.company.clone());
            ui.add(egui::Label::new(theme::text(company.unwrap_or_else(|| g.name.clone()), ty::SMALL, p.text3)).truncate());
        });
        if widgets::icon_button(ui, p, Icon::Close, "Close details (Esc)").clicked() {
            app.memory_view.selected = None;
        }
    });

    let trail = app.trails.get(&g.key).cloned().unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(theme::din(fmt_bytes(g.ram_bytes), ty::FIGURE, p.text));
        let first = trail.front().copied().unwrap_or(g.ram_bytes);
        let change = g.ram_bytes as i64 - first as i64;
        // Below 8 MB it is noise that every running program makes.
        let text = if trail.len() < 5 || change.unsigned_abs() < 8 << 20 {
            "steady".to_string()
        } else {
            let seconds = (trail.len() - 1) as i64 * super::super::LIVE_EVERY.as_secs() as i64;
            format!("{} in {}", format::fmt_signed_bytes(change), format::duration(seconds))
        };
        ui.label(theme::text(text, ty::SMALL, p.text3));
    });
    widgets::sparkline(ui, p, trail.iter().copied(), TRAIL_LEN, 36.0);

    let path = app.faces.get(&g.key).and_then(|f| f.info.path.clone());
    // A program nobody has looked up yet counts as off limits until its file is known.
    let off_limits = app.faces.get(&g.key).is_none_or(|f| f.info.off_limits);
    if off_limits {
        ui.label(theme::text(
            "Windows, your security or your network depends on this program, so RamIQ leaves it alone.",
            ty::SMALL,
            p.text2,
        ));
    } else {
        let idle = app.busy.is_none();
        ui.horizontal(|ui| {
            let half = (ui.available_width() - sp::SM) * 0.5;
            let trim = Button::new("Trim").width(half).enabled(idle).show(ui, p);
            if trim.on_hover_text("Asks it to hand back memory it is not using. It comes back as you use the app.").clicked() {
                app.clean(&ctx, &format!("Trimming {title}"), TrimOptions::single_app(&g.name));
            }
            let close = Button::new("Close app").width(half).enabled(idle);
            if widgets::confirm_button(ui, p, &g.key, close, "Really close?") {
                app.close_app(&ctx, g, title.clone());
            }
        });
        ui.add_space(sp::XS);
        let on = app.eco.contains(&g.key);
        let mut flip = false;
        widgets::setting(ui, p, "Efficiency mode", "Runs slower and cooler, and gives up memory first.", |ui| {
            flip = widgets::switch(ui, p, "Efficiency mode", on, idle).clicked();
        });
        if flip {
            let (name, title) = (g.name.clone(), title.clone());
            app.act(&ctx, "Changing speed", false, false, move || efficiency::set_app(&name, &title, !on));
        }
        // The list on the Auto-Pilot page, reachable from the app itself.
        let listed = app.cfg.parsed_eco_targets().iter().any(|t| efficiency::matches_target(&g.key, t));
        let mut keep = false;
        widgets::setting(ui, p, "Always, in the background", "Auto-Pilot does it whenever you are in another app.", |ui| {
            keep = widgets::switch(ui, p, "Always in the background", listed, true).clicked();
        });
        if keep {
            let (key, name) = (g.key.clone(), g.name.clone());
            app.change(|c| {
                let mut list = c.parsed_eco_targets();
                list.retain(|t| !efficiency::matches_target(&key, t));
                if !listed {
                    list.push(name);
                }
                c.auto_eco_apps_csv = list.join(", ");
            });
            if !listed && !app.cfg.watchdog_enabled {
                app.say(format!("{title} is on the list, but Auto-Pilot is switched off."));
            }
        }
    }
    ui.add_space(sp::XS);
    ui.label(theme::text(
        format!("{} in {}, {} reserved", g.name, format::count(g.pids.len(), "process"), fmt_bytes(g.commit_bytes)),
        ty::SMALL,
        p.text3,
    ))
    .on_hover_text("Reserved memory is what Windows has promised the app, whether it uses it or not.");
    if let Some(path) = path {
        ui.add(egui::Label::new(theme::mono(&path, 11.0, p.text3)).truncate()).on_hover_text(path);
    }
}

fn findings(app: &mut App, ui: &mut Ui, p: &Palette) {
    if app.findings.is_empty() {
        let text = if app.scan.is_none() { "Looking at startup apps, services and drivers." } else { "Nothing needs your attention." };
        ui.label(theme::din(text, ty::HEADING, p.text));
        ui.label(theme::text("Select an app to see its details and what you can do with it.", ty::SMALL, p.text3));
        return;
    }
    let found = app.findings.clone();
    let mut go = None;
    for (i, f) in found.iter().enumerate() {
        if i > 0 {
            ui.add_space(sp::XS);
            widgets::line(ui, p);
            ui.add_space(sp::XS);
        }
        let color = if f.urgent { p.crit } else { p.text };
        ui.label(theme::din(&f.title, ty::HEADING, color));
        ui.label(theme::text(&f.detail, ty::SMALL, p.text2));
        let label = match f.lead {
            Lead::App(_) => "Show the app",
            Lead::Services => "Show services",
            Lead::System => "Open System",
        };
        if Button::new(label).show(ui, p).clicked() {
            go = Some(f.lead.clone());
        }
    }
    match go {
        Some(Lead::App(key)) => app.memory_view.selected = Some(key),
        Some(Lead::Services) => {
            app.startup_view.tab = Tab::Services;
            app.page = Page::Startup;
        }
        Some(Lead::System) => app.page = Page::System,
        None => {}
    }
}
