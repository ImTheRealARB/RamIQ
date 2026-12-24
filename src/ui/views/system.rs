//! System: page file, Windows' own memory settings, WSL, and drivers.
//!
//! Every setting says what it changes and what it costs. Several of these are oversold elsewhere.

use eframe::egui::{Pos2, Rect, Rounding, Sense, Ui, Vec2};

use crate::audit::Scan;
use crate::format::{self, fmt_bytes};
use crate::memory::GB;
use crate::pagefile::{self, PagefileEntry, PagefileReport};
use crate::services;
use crate::trim::TrimOptions;

use super::super::theme::{self, mix, sp, ty, Palette};
use super::super::widgets::{self, Button};
use super::super::App;

/// Values being entered on this page.
pub struct SystemView {
    drive: String,
    initial_mb: u32,
    max_mb: u32,
    pub custom_open: bool,
    /// `None` until the first scan says what is set now.
    wsl_gb: Option<f64>,
}

impl Default for SystemView {
    fn default() -> Self {
        Self { drive: "C:".into(), initial_mb: 4096, max_mb: 16384, custom_open: false, wsl_gb: None }
    }
}

impl SystemView {
    /// Starts the fields from what is really set, once, so a later scan does not undo typing.
    pub fn adopt(&mut self, scan: &Scan) {
        let Some(r) = scan.pagefile.as_ref().filter(|_| self.wsl_gb.is_none()) else { return };
        let installed = installed_gb(r);
        self.wsl_gb = Some(r.wsl_current_memory.as_deref().and_then(parse_gb).unwrap_or(installed / 2.0).clamp(2.0, installed).round());
        if let Some((drive, initial, max)) = r.configured_entries.iter().find_map(|e| parse_entry(e)) {
            (self.drive, self.initial_mb, self.max_mb) = (drive, initial, max);
        }
    }
}

fn installed_gb(r: &PagefileReport) -> f64 {
    (r.total_physical_bytes as f64 / GB as f64).ceil().max(4.0)
}

/// Reads "8GB", "8192MB" or a number of bytes, as `.wslconfig` allows them.
fn parse_gb(text: &str) -> Option<f64> {
    let t = text.trim().to_ascii_uppercase();
    let unit = |suffix: &str| t.strip_suffix(suffix).and_then(|n| n.trim().parse::<f64>().ok());
    unit("GB").or_else(|| unit("MB").map(|n| n / 1024.0)).or_else(|| t.parse::<f64>().ok().map(|n| n / GB as f64))
}

/// `C:\pagefile.sys 4096 16384` as Windows stores it. "0 0" means Windows decides.
fn parse_entry(entry: &str) -> Option<(String, u32, u32)> {
    let mut parts = entry.rsplitn(3, ' ');
    let max = parts.next()?.parse().ok()?;
    let initial = parts.next()?.parse().ok()?;
    let drive = parts.next()?.get(..2)?.to_uppercase();
    (max > 0 && drive.ends_with(':') && drive != "?:").then_some((drive, initial, max))
}

pub fn render(app: &mut App, ui: &mut Ui, p: &Palette) {
    let Some(scan) = app.scan.clone() else {
        return widgets::loading(ui, p, "Reading page file, settings and drivers");
    };
    let Some(report) = scan.pagefile.clone() else {
        ui.label(theme::text("The page file settings could not be read. Press F5 to try again.", ty::BODY, p.crit));
        return;
    };
    widgets::two_columns(
        ui,
        app,
        |app, ui| {
            ui.spacing_mut().item_spacing.y = sp::SM;
            page_file(app, ui, p, &report);
            ui.add_space(sp::XXL);
            wsl(app, ui, p, &report);
        },
        |app, ui| {
            ui.spacing_mut().item_spacing.y = sp::SM;
            windows_settings(app, ui, p, &report);
        },
    );
    ui.add_space(sp::XXL);
    drivers(app, ui, p, &scan);
}

/// A button that needs admin rights: visible but off without them, and it says why.
fn admin_button(app: &App, ui: &mut Ui, p: &Palette, label: &str, tip: &str) -> bool {
    let allowed = app.is_admin;
    let resp = Button::new(label).enabled(allowed && app.busy.is_none()).show(ui, p);
    resp.on_hover_text(if allowed { tip } else { "Needs admin rights. Click Unlock at the top right." }).clicked()
}

fn page_file(app: &mut App, ui: &mut Ui, p: &Palette, r: &PagefileReport) {
    let ctx = ui.ctx().clone();
    widgets::heading(ui, p, "Page file");
    ui.label(theme::text(
        "Room on the disk that backs memory apps have reserved. Keep it. A limit saves disk space, but apps can then reserve less in total.",
        ty::SMALL,
        p.text3,
    ));
    ui.add_space(sp::XS);
    for f in &r.live_files {
        file_bar(ui, p, f);
    }
    for note in &r.advice {
        ui.label(theme::text(note, ty::BODY, p.text2));
    }
    ui.add_space(sp::XS);
    ui.horizontal_wrapped(|ui| {
        if r.auto_managed {
            ui.label(theme::strong("Windows decides the size", ty::BODY, p.good));
        } else if admin_button(app, ui, p, "Let Windows decide the size", "The usual setting. Takes effect after a restart.") {
            app.act(&ctx, "Changing page file", true, true, pagefile::set_auto);
        }
        let label = if app.system_view.custom_open { "Hide own size" } else { "Set own size" };
        if Button::new(label).quiet().show(ui, p).clicked() {
            app.system_view.custom_open = !app.system_view.custom_open;
        }
    });
    if !app.system_view.custom_open {
        return;
    }
    let v = &mut app.system_view;
    let drives: Vec<(String, String)> =
        r.drives.iter().map(|d| (d.letter.clone(), format!("{}  {} free", d.letter, fmt_bytes(d.free_bytes)))).collect();
    let mut pick = drives.iter().position(|(letter, _)| letter.eq_ignore_ascii_case(&v.drive)).unwrap_or(0);
    let options: Vec<(usize, String)> = drives.iter().enumerate().map(|(i, d)| (i, d.1.clone())).collect();
    ui.horizontal_wrapped(|ui| widgets::segments(ui, p, &mut pick, &options));
    if let Some((letter, _)) = drives.get(pick) {
        v.drive = letter.clone();
    }
    let gb = |mb: f64| format!("{} GB", mb / 1024.0);
    let (mut initial, mut max) = (v.initial_mb as f64, v.max_mb as f64);
    ui.label(theme::text("Starts with", ty::SMALL, p.text2));
    widgets::slider(ui, p, "Page file starts with", &mut initial, 1024.0..=32768.0, 1024.0, gb);
    ui.label(theme::text("Grows to at most", ty::SMALL, p.text2));
    widgets::slider(ui, p, "Page file grows to at most", &mut max, 4096.0..=65536.0, 1024.0, gb);
    // The start can never be above the limit.
    (v.initial_mb, v.max_mb) = (initial.min(max) as u32, max as u32);
    let (drive, initial, max) = (v.drive.clone(), v.initial_mb, v.max_mb);
    if admin_button(app, ui, p, "Use this size", "Takes effect after a restart. RamIQ checks that the drive has room for it.") {
        app.act(&ctx, "Changing page file", true, true, move || pagefile::set_custom(&drive, initial, max));
    }
}

/// How full the page file is, and how full it has been since the PC started.
fn file_bar(ui: &mut Ui, p: &Palette, f: &PagefileEntry) {
    ui.horizontal(|ui| {
        ui.label(theme::din(fmt_bytes(f.allocated_bytes), ty::FIGURE, p.text));
        ui.label(theme::mono(&f.path, ty::SMALL, p.text3));
    });
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 12.0), Sense::hover());
    let x = |bytes: u64| rect.left() + rect.width() * (bytes as f32 / f.allocated_bytes.max(1) as f32).min(1.0);
    let round = Rounding::same(2.0);
    ui.painter().rect_filled(rect, round, p.pressed);
    ui.painter().rect_filled(rect.with_max_x(x(f.peak_bytes)), round, mix(p.pressed, p.signal, 0.42));
    ui.painter().rect_filled(rect.with_max_x(x(f.in_use_bytes)), round, p.signal);
    ui.horizontal(|ui| {
        for (color, text) in [
            (p.signal, format!("{} in use", fmt_bytes(f.in_use_bytes))),
            (mix(p.pressed, p.signal, 0.42), format!("{} at the busiest moment since start", fmt_bytes(f.peak_bytes))),
        ] {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
            ui.painter().rect_filled(r, Rounding::same(1.5), color);
            ui.label(theme::text(text, ty::SMALL, p.text2));
            ui.add_space(sp::XS);
        }
    });
}

fn wsl(app: &mut App, ui: &mut Ui, p: &Palette, r: &PagefileReport) {
    let ctx = ui.ctx().clone();
    widgets::heading(ui, p, "WSL and Docker");
    let state = match (&r.wsl_current_memory, r.wsl_auto_reclaim.is_some()) {
        (Some(limit), true) => format!("Limited to {limit}, and hands unused memory back."),
        (Some(limit), false) => format!("Limited to {limit}."),
        (None, _) => "No limit. Linux and Docker may take up to half of this PC's memory.".to_string(),
    };
    ui.label(theme::text(state, ty::BODY, p.text2));
    let installed = installed_gb(r);
    let mut limit = app.system_view.wsl_gb.unwrap_or(installed / 2.0);
    if widgets::slider(ui, p, "WSL memory limit", &mut limit, 2.0..=installed, 1.0, |v| format!("{v} GB")).changed() {
        app.system_view.wsl_gb = Some(limit);
    }
    // This is the user's own file, so it works without admin rights.
    let set = Button::new("Set limit").enabled(app.busy.is_none()).show(ui, p);
    let path = r.wsl_config_path.as_deref().unwrap_or(".wslconfig");
    if set.on_hover_text(format!("Writes {path}. Takes effect the next time WSL starts; \"wsl --shutdown\" stops it now.")).clicked() {
        app.act(&ctx, "Saving WSL limit", true, true, move || pagefile::upsert_wslconfig(limit as u32));
    }
}

fn windows_settings(app: &mut App, ui: &mut Ui, p: &Palette, r: &PagefileReport) {
    let ctx = ui.ctx().clone();
    widgets::heading(ui, p, "Windows memory settings");

    let sm = &r.sysmain;
    if sm.exists {
        let paused = sm.start_type_label == "Manual" && !sm.is_running;
        let state = if paused { "paused" } else if sm.is_running { "running" } else { "stopped" };
        item(ui, p, "SysMain", state, "Loads apps you use often into the cache before you open them. That cache is given up at once when needed, so it costs no memory. Pause it only if the disk is always busy.");
        let (label, tip) = if paused {
            ("Start it again", "Starts with Windows again.")
        } else {
            ("Pause it", "Stops it and sets it to Manual.")
        };
        if admin_button(app, ui, p, label, tip) {
            app.act(&ctx, "Changing SysMain", true, true, move || services::set_sysmain_manual_stopped(!paused));
        }
        widgets::line(ui, p);
    }

    let squeezed = app.snap.as_ref().map_or(0, |s| s.compressed_bytes);
    let state = if squeezed > 0 { format!("holds {}", fmt_bytes(squeezed)) } else { "idle".into() };
    item(ui, p, "Memory compression", &state, "Windows squeezes pages of quiet apps instead of writing them to disk. There is no good reason to switch it off, so RamIQ does not offer it.");
    widgets::line(ui, p);

    let flags = &r.memory_flags;
    for (on, title, detail, name, label) in [
        (
            flags.disable_paging_executive != 0,
            "Drivers are kept in memory",
            "Someone switched this on (DisablePagingExecutive). It holds parts of Windows in memory that could rest on disk.",
            "DisablePagingExecutive",
            "Allow kernel driver paging",
        ),
        (
            flags.clear_pagefile_at_shutdown != 0,
            "The page file is wiped at shutdown",
            "Someone switched this on (ClearPageFileAtShutdown). It makes every shutdown slow. Some companies require it.",
            "ClearPageFileAtShutdown",
            "Skip page file wipe at shutdown",
        ),
    ] {
        if on {
            item(ui, p, title, "changed from normal", detail);
            if admin_button(app, ui, p, "Back to normal", "Takes effect after a restart.") {
                app.act(&ctx, "Changing Windows setting", true, true, move || pagefile::set_memory_mgmt_dword(name, 0, label));
            }
            widgets::line(ui, p);
        }
    }

    let cache = if app.parts.cache > 0 { format!("{} now", fmt_bytes(app.parts.cache)) } else { String::new() };
    item(ui, p, "Cache", &cache, "Files Windows keeps ready. It fills again as you work, so emptying it only helps for a moment, and apps open slower afterwards.");
    if admin_button(app, ui, p, "Empty all caches", "Leaves apps alone.") {
        app.clean(&ctx, "Emptying caches", TrimOptions::cache_only());
    }
}

fn item(ui: &mut Ui, p: &Palette, title: &str, state: &str, detail: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 18.0; // a line of text, not a row of buttons
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.label(theme::strong(title, ty::BODY, p.text));
            ui.label(theme::text(state, ty::SMALL, p.text3));
        });
        ui.label(theme::text(detail, ty::SMALL, p.text2));
    });
}

fn drivers(app: &App, ui: &mut Ui, p: &Palette, scan: &Scan) {
    let held = app.snap.as_ref().map_or(0, |s| s.kernel_nonpaged_bytes);
    widgets::heading(ui, p, &format::count(scan.drivers.len(), "added driver"));
    ui.label(theme::text(
        format!("Drivers hold memory that can never move to disk. All of them and the Windows core together use {} of it.", fmt_bytes(held)),
        ty::SMALL,
        p.text3,
    ));
    ui.add_space(sp::SM);
    // As many columns as fit, filled row by row.
    let width = ui.available_width();
    let columns = (width / 340.0).floor().max(1.0);
    let cell = Vec2::new(width / columns, 38.0);
    for line in scan.drivers.chunks(columns as usize) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, cell.y), Sense::hover());
        for (i, d) in line.iter().enumerate() {
            let place = Rect::from_min_size(Pos2::new(rect.left() + i as f32 * cell.x, rect.top()), cell - Vec2::new(sp::LG, 0.0));
            let resp = ui.interact(place, ui.id().with(("driver", &d.name)), Sense::hover());
            let who = d.company.as_deref().unwrap_or(&d.name);
            let name = widgets::one_line(ui, &d.display_name, theme::text_font(ty::BODY), p.text, place.width());
            let maker = widgets::one_line(ui, who, theme::text_font(ty::SMALL), p.text3, place.width());
            let below = place.min + Vec2::new(0.0, name.size().y);
            ui.painter().galley(place.min, name, p.text);
            ui.painter().galley(below, maker, p.text3);
            resp.on_hover_text(format!("{}\n{}", d.name, d.binary_path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_limits_are_read_in_every_form() {
        assert_eq!(parse_gb("8GB"), Some(8.0));
        assert_eq!(parse_gb("6144mb"), Some(6.0));
        assert_eq!(parse_gb("8589934592"), Some(8.0));
        assert_eq!(parse_gb("half"), None);
    }

    #[test]
    fn page_file_entries_fill_the_fields_only_with_real_sizes() {
        assert_eq!(parse_entry(r"C:\pagefile.sys 4096 16384"), Some(("C:".into(), 4096, 16384)));
        assert_eq!(parse_entry(r"C:\pagefile.sys 0 0"), None);
        assert_eq!(parse_entry(r"?:\pagefile.sys"), None);
    }
}
