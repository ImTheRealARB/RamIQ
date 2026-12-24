//! Startup: what starts by itself when you sign in, as apps and as background services.

use std::collections::HashMap;

use eframe::egui::{self, Pos2, Rect, Rounding, Sense, Ui, Vec2};
use windows_sys::Win32::System::Services::SERVICE_AUTO_START;

use crate::audit::Scan;
use crate::format::fmt_bytes;
use crate::memory::MemorySnapshot;
use crate::services::{self, ServiceInfo};
use crate::startup::{self, StartupItem};
use crate::apps;

use super::super::icons::{self, Icon};
use super::super::theme::{self, sp, ty, Palette, RADIUS};
use super::super::widgets::{self, Button};
use super::super::{App, Face};

const ROW_H: f32 = 52.0;
/// Room for the control at the end of a row. The same everywhere, so the memory column lines up.
const CONTROL_W: f32 = 132.0;
const STORE: &str = "Microsoft Store App";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Apps,
    Services,
}

#[derive(Default)]
pub struct StartupView {
    pub tab: Tab,
    query: String,
    /// The order of the rows, fixed at the first scan. If switching an app off moved its row away,
    /// nobody could switch it back on without looking for it.
    order: Vec<String>,
}

fn item_id(item: &StartupItem) -> String {
    format!("{}|{}|{}", item.source_label, item.approved_subkey, item.name)
}

impl StartupView {
    /// Apps that start now come first, the ones using the most memory on top.
    pub fn keep_order(&mut self, scan: &Scan, snap: Option<&MemorySnapshot>) {
        let mut fresh: Vec<&StartupItem> =
            scan.startup.iter().filter(|i| !self.order.contains(&item_id(i))).collect();
        fresh.sort_by_cached_key(|i| (!i.enabled, std::cmp::Reverse(memory_of(i, snap)), display_name(i).to_lowercase()));
        self.order.extend(fresh.into_iter().map(item_id));
    }
}

fn memory_of(item: &StartupItem, snap: Option<&MemorySnapshot>) -> u64 {
    program_memory(&item.command, snap)
}

/// What a program uses right now, or 0 when it is not running.
fn program_memory(command: &str, snap: Option<&MemorySnapshot>) -> u64 {
    let key = apps::program_of(command).and_then(|p| p.rsplit('\\').next().map(str::to_lowercase));
    snap.zip(key).and_then(|(s, key)| s.groups.iter().find(|g| g.key == key)).map_or(0, |g| g.ram_bytes)
}

pub fn render(app: &mut App, ui: &mut Ui, p: &Palette) {
    let Some(scan) = app.scan.clone() else {
        return widgets::loading(ui, p, "Reading startup apps and services");
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.add_space(sp::XL);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = sp::MD;
        let on = scan.startup.iter().filter(|i| i.enabled).count();
        let running = scan.services.iter().filter(|s| s.start_type == SERVICE_AUTO_START).count();
        let tabs = [(Tab::Apps, format!("Apps {on} on")), (Tab::Services, format!("Services {running} on"))];
        widgets::segments(ui, p, &mut app.startup_view.tab, &tabs);
        let width = ui.available_width().min(260.0);
        widgets::search(ui, p, &mut app.startup_view.query, "Find", width, app.focus_search);
    });
    ui.add_space(sp::MD);
    let note = match app.startup_view.tab {
        Tab::Apps => "Off means it no longer starts when you sign in. You can still open it yourself, and Task Manager shows the same.",
        Tab::Services => "Manual means it no longer starts with Windows. Windows or its app can still start it when needed. History can undo it.",
    };
    ui.horizontal(|ui| {
        ui.label(theme::text(note, ty::SMALL, p.text3));
        let right = Pos2::new(ui.max_rect().right() - CONTROL_W - sp::XL, ui.max_rect().center().y);
        ui.painter().text(right, egui::Align2::RIGHT_CENTER, "Memory now", theme::strong_font(ty::SMALL), p.text3);
    });
    ui.add_space(sp::XS);
    widgets::line(ui, p);
    match app.startup_view.tab {
        Tab::Apps => app_rows(app, ui, p, &scan),
        Tab::Services => service_rows(app, ui, p, &scan),
    }
}

/// What a row shows besides its control.
struct Line<'a> {
    face: Option<&'a Face>,
    title: &'a str,
    /// Does not start by itself.
    off: bool,
    sub: &'a str,
    warn: bool,
    bytes: u64,
    /// The largest value in the list, for the length of the bar.
    top: u64,
}

/// Draws a row and returns the place for its control.
fn row(ui: &mut Ui, p: &Palette, l: Line<'_>) -> (Rect, egui::Response) {
    let Line { face, title, off, sub, warn, bytes, top } = l;
    let sub_color = if warn { p.warn } else { p.text3 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
    if resp.hovered() {
        ui.painter().rect_filled(rect, Rounding::same(RADIUS), p.hover);
    }
    let y = rect.center().y;
    let icon = Rect::from_center_size(Pos2::new(rect.left() + sp::SM + 14.0, y), Vec2::splat(28.0));
    widgets::app_icon(ui, p, icon, face, title);
    let x = icon.right() + sp::MD;
    let numbers = rect.right() - CONTROL_W - sp::XL;
    let bar = Rect::from_min_max(Pos2::new(numbers - 72.0 - rect.width() * 0.2, y - 3.0), Pos2::new(numbers - 72.0, y + 3.0));
    if bytes > 0 {
        let at = Pos2::new(numbers, y);
        ui.painter().text(at, egui::Align2::RIGHT_CENTER, fmt_bytes(bytes), theme::text_font(ty::BODY), p.text);
        let length = (bytes as f32 / top.max(1) as f32 * bar.width()).max(2.0);
        ui.painter().rect_filled(bar.with_max_x(bar.left() + length), Rounding::same(1.0), if off { p.text3 } else { p.signal });
    }
    let width = bar.left() - sp::LG - x;
    let color = if off { p.text2 } else { p.text };
    let name = widgets::one_line(ui, title, theme::strong_font(ty::BODY), color, width);
    let second = widgets::one_line(ui, sub, theme::text_font(ty::SMALL), sub_color, width);
    let text_y = y - (name.size().y + second.size().y + 1.0) * 0.5;
    ui.painter().galley(Pos2::new(x, text_y), name.clone(), color);
    ui.painter().galley(Pos2::new(x, text_y + name.size().y + 1.0), second, sub_color);
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0_f32, p.line));
    let control = Rect::from_min_max(Pos2::new(rect.right() - CONTROL_W - sp::SM, rect.top()), rect.max - Vec2::new(sp::SM, 0.0));
    (control, resp)
}

fn right_side<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect).layout(layout), add).inner
}

fn protected(ui: &mut Ui, p: &Palette) {
    ui.label(theme::text("Protected", ty::SMALL, p.text3))
        .on_hover_text("Windows, your security or your hardware depends on this one.");
    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    icons::paint_icon(ui.painter(), r, Icon::Lock, p.text3, 1.3);
}

fn app_rows(app: &mut App, ui: &mut Ui, p: &Palette, scan: &Scan) {
    let query = app.startup_view.query.trim().to_lowercase();
    let by_id: HashMap<String, &StartupItem> = scan.startup.iter().map(|i| (item_id(i), i)).collect();
    let rows: Vec<&StartupItem> = app
        .startup_view
        .order
        .iter()
        .filter_map(|id| by_id.get(id).copied())
        .filter(|i| query.is_empty() || display_name(i).to_lowercase().contains(&query) || i.command.to_lowercase().contains(&query))
        .collect();
    if rows.is_empty() {
        return widgets::empty(ui, p, if query.is_empty() { "Nothing starts when you sign in." } else { "No startup app matches." });
    }
    let snap = app.snap.clone();
    let top = rows.iter().map(|i| memory_of(i, snap.as_deref())).max().unwrap_or(0);
    let ctx = ui.ctx().clone();
    let idle = app.busy.is_none();
    let mut toggle = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
        for item in &rows[range] {
            let title = display_name(item);
            let ghost = scan.ghosts.iter().find(|g| g.startup_name == item.name);
            let face = face_of(app, item);
            let company = face.and_then(|f| f.info.company.as_deref());
            let sub = match ghost {
                Some(g) => format!("Off, but its service {} still starts. See Services.", g.service_name),
                None => company.into_iter().chain([scope_label(&item.source_label)]).collect::<Vec<_>>().join(", "),
            };
            let line = Line {
                face,
                title: &title,
                off: !item.enabled,
                sub: &sub,
                warn: ghost.is_some(),
                bytes: memory_of(item, snap.as_deref()),
                top,
            };
            let (place, resp) = row(ui, p, line);
            resp.on_hover_text(&item.command);
            right_side(ui, place, |ui| {
                if item.protected {
                    return protected(ui, p);
                }
                let name = format!("Start {title} when you sign in");
                if widgets::switch(ui, p, &name, item.enabled, idle).clicked() {
                    toggle = Some((*item).clone());
                }
            });
        }
    });
    if let Some(item) = toggle {
        let on = !item.enabled;
        app.act(&ctx, "Changing startup", true, true, move || startup::toggle_startup_item(&item, on));
    }
}

fn manual_button(app: &App, ui: &mut Ui, p: &Palette, idle: bool) -> bool {
    let allowed = app.is_admin;
    let resp = Button::new("Set to Manual").enabled(idle && allowed).show(ui, p);
    let resp = if allowed { resp } else { resp.on_hover_text("Needs admin rights. Click Unlock at the top right.") };
    resp.clicked()
}

/// Switches services to Manual and stops them. With several, one that refuses does not keep the
/// others from being changed, and the answer names it.
fn set_manual(app: &mut App, ctx: &egui::Context, names: Vec<String>) {
    let undo = names.len() == 1;
    app.act(ctx, "Changing services", undo, true, move || {
        if let [only] = names.as_slice() {
            return services::set_service_manual(only, true);
        }
        let failed: Vec<String> = names
            .iter()
            .filter_map(|n| services::set_service_manual(n, true).err().map(|e| format!("{n}: {e}")))
            .collect();
        if failed.is_empty() {
            Ok(format!("{} services now start only when needed. History can undo each one.", names.len()))
        } else {
            Err(format!("{} of {} changed. {}", names.len() - failed.len(), names.len(), failed.join(" ")))
        }
    });
}

fn service_rows(app: &mut App, ui: &mut Ui, p: &Palette, scan: &Scan) {
    let query = app.startup_view.query.trim().to_lowercase();
    let ghost_of = |s: &ServiceInfo| scan.ghosts.iter().find(|g| g.service_name == s.name);
    let mut rows: Vec<&ServiceInfo> = scan
        .services
        .iter()
        .filter(|s| query.is_empty() || s.display_name.to_lowercase().contains(&query) || s.name.to_lowercase().contains(&query))
        .collect();
    // First what can be acted on, last what is already fine.
    rows.sort_by_cached_key(|s| {
        (ghost_of(s).is_none(), s.start_type != SERVICE_AUTO_START, s.protected, !s.is_running, s.display_name.to_lowercase())
    });
    let ctx = ui.ctx().clone();
    let idle = app.busy.is_none();
    let mut manual = None;
    if scan.ghosts.len() > 1 && query.is_empty() {
        ui.add_space(sp::MD);
        ui.horizontal(|ui| {
            ui.label(theme::din(format!("{} belong to apps you switched off", scan.ghosts.len()), ty::HEADING, p.text));
            ui.add_space(sp::SM);
            let all = Button::new("Set all to Manual").primary().enabled(idle && app.is_admin).show(ui, p);
            if all.clicked() {
                manual = Some(scan.ghosts.iter().map(|g| g.service_name.clone()).collect());
            }
        });
        ui.add_space(sp::MD);
    }
    if rows.is_empty() {
        widgets::empty(ui, p, "No service matches.");
    }
    let snap = app.snap.clone();
    let memory = |s: &ServiceInfo| if s.is_running { program_memory(&s.binary_path, snap.as_deref()) } else { 0 };
    let top = rows.iter().map(|s| memory(s)).max().unwrap_or(0);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
        for s in &rows[range] {
            let face = apps::program_of(&s.binary_path).and_then(|path| app.files.get(&path));
            let auto = s.start_type == SERVICE_AUTO_START;
            let (sub, warn) = match ghost_of(s) {
                Some(g) => (format!("Still starts, although {} is off", g.startup_name), true),
                None => {
                    let state = if s.is_running { "running" } else { "not running" };
                    let who = s.company.as_deref().or(face.and_then(|f| f.info.company.as_deref()));
                    let about = s.note.as_deref().or(who).unwrap_or(&s.name);
                    (format!("{about}, {state}"), false)
                }
            };
            let (place, resp) = row(ui, p, Line { face, title: &s.display_name, off: !auto, sub: &sub, warn, bytes: memory(s), top });
            resp.on_hover_text(format!("{}\n{}", s.name, s.binary_path));
            right_side(ui, place, |ui| {
                if s.protected {
                    protected(ui, p);
                } else if auto {
                    if manual_button(app, ui, p, idle) {
                        manual = Some(vec![s.name.clone()]);
                    }
                } else {
                    ui.label(theme::text(&s.start_type_label, ty::SMALL, p.text3));
                }
            });
        }
    });
    if let Some(names) = manual {
        set_manual(app, &ctx, names);
    }
}

/// Finds the icon: from the program file, or for a Store app from the program while it runs.
fn face_of<'a>(app: &'a App, item: &StartupItem) -> Option<&'a Face> {
    if let Some(path) = apps::program_of(&item.command) {
        return app.files.get(&path);
    }
    // "Claude_pzs8sxrjxfjjc" lives in "...\WindowsApps\Claude_1.2.3_x64__pzs8sxrjxfjjc\".
    let family = item.command.split_whitespace().next()?.to_lowercase();
    let (name, publisher) = family.rsplit_once('_')?;
    let (start, end) = (format!(r"\windowsapps\{name}_"), format!("__{publisher}\\"));
    app.faces.values().find(|f| {
        let path = f.info.path.as_deref().unwrap_or("").to_lowercase();
        path.contains(&start) && path.contains(&end)
    })
}

/// Where the entry is registered, in words.
fn scope_label(source_label: &str) -> &'static str {
    if source_label == STORE {
        "Store app"
    } else if source_label.contains("HKCU") {
        "this user"
    } else if source_label.contains("HKLM") {
        "all users"
    } else {
        "startup folder"
    }
}

/// Some Store packages register a task that is just called "App". Then the package name says
/// more: "LocalSend.App_jmy6..." becomes "LocalSend".
fn display_name(item: &StartupItem) -> String {
    if !matches!(item.name.trim().to_ascii_lowercase().as_str(), "app" | "application" | "") {
        return item.name.clone();
    }
    let part = item.command.split(['.', '_', ' ']).find(|part| !part.is_empty());
    part.unwrap_or(&item.name).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, command: &str) -> StartupItem {
        StartupItem {
            name: name.into(),
            command: command.into(),
            scope: "HKCU".into(),
            source_label: STORE.into(),
            approved_subkey: String::new(),
            enabled: true,
            protected: false,
        }
    }

    #[test]
    fn generic_store_names_fall_back_to_the_package_name() {
        assert_eq!(display_name(&item("App", "LocalSend.App_jmy6vbphemg6y (localsend)")), "LocalSend");
        assert_eq!(display_name(&item("Claude", "Claude_pzs8sxrjxfjjc (ClaudeStartup)")), "Claude");
    }

    #[test]
    fn scope_labels_are_plain_words() {
        assert_eq!(scope_label(STORE), "Store app");
        assert_eq!(scope_label("HKCU-Run"), "this user");
        assert_eq!(scope_label("HKLM-Run"), "all users");
        assert_eq!(scope_label("UserStartupFolder"), "startup folder");
    }
}
