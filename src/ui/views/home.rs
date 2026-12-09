//! Overview: one focal point (how much memory is available, and what the rest is doing),
//! then findings that need a decision, then the apps using memory.
//!
//! Composition follows Task Manager's definitions so the numbers match what users already
//! trust: In use (with Compressed carved out), Modified, Standby, Free. They sum to the
//! installed RAM exactly.

use std::sync::atomic::Ordering;

use eframe::egui::{self, Align, Align2, Layout, Pos2, Rect, Rounding, Sense, Ui, UiBuilder, Vec2};

use crate::memory::MemorySnapshot;
use crate::trim::{self, TrimOptions};
use crate::{format, memory, winapi};

use super::super::icons::{self, Icon};
use super::super::theme::{self, sp, ty, ThemePalette};
use super::super::widgets::{self, Segment};
use super::super::{ProcessSort, RamIQApp, Tab, LIVE_INTERVAL};

const GB: u64 = 1024 * 1024 * 1024;
/// Findings shown before "Show all".
const FINDINGS_PREVIEW: usize = 3;

pub(crate) fn render(app: &mut RamIQApp, ui: &mut Ui, p: &ThemePalette) {
    widgets::page_header(ui, p, "Overview", |ui| {
        // Quick Clean only runs admin-level kernel stages, so without admin it is shown
        // disabled with the reason rather than offered and then failing.
        let admin = app.is_admin;
        let clicked = ui
            .add_enabled_ui(admin, |ui| widgets::primary_button(ui, p, Some(Icon::Sparkles), "Quick Clean", 32.0))
            .inner
            .on_hover_text("Merges identical pages, writes out modified pages and drops low-priority cache. Apps keep their memory. Ctrl+Shift+C")
            .on_disabled_hover_text("Needs admin rights. Use the lock button in the sidebar. To shrink a specific app, use Trim in the list below.")
            .clicked();
        if clicked {
            app.trigger_quick_clean();
        }
        if widgets::button(ui, p, Some(Icon::Refresh), "Rescan", 32.0)
            .on_hover_text("Re-check memory, startup apps and services (F5)")
            .clicked()
        {
            app.spawn_full_scan(true);
        }
    });

    let Some(snap) = app.snapshot.clone() else {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(14.0).color(p.text3));
            ui.label(theme::body("Reading memory counters", ty::BODY, p.text3));
        });
        return;
    };

    hero(app, ui, p, &snap);
    ui.add_space(sp::XXL);
    findings(app, ui, p, &snap);
    apps(app, ui, p, &snap);
}

/// The memory composition in Task Manager's buckets, summing exactly to installed RAM.
pub(crate) struct Composition {
    pub in_use: u64,
    pub compressed: u64,
    pub modified: u64,
    pub standby: u64,
    pub free: u64,
}

pub(crate) fn composition(s: &MemorySnapshot) -> Composition {
    let available = s.available_physical_bytes.min(s.total_physical_bytes);
    let used = s.total_physical_bytes - available;
    let standby = s.standby_total_bytes.min(available);
    let free = available - standby;
    let modified = s.modified_bytes.min(used);
    let in_use_all = used - modified;
    let compressed = s.compressed_bytes.min(in_use_all);
    Composition { in_use: in_use_all - compressed, compressed, modified, standby, free }
}

fn hero(app: &mut RamIQApp, ui: &mut Ui, p: &ThemePalette, snap: &MemorySnapshot) {
    let c = composition(snap);
    let total = snap.total_physical_bytes;
    let headroom = snap.commit_limit_bytes.saturating_sub(snap.commit_total_bytes);
    let status_col = widgets::pressure_color(snap.commit_pct, p);
    let clean = app.last_clean.as_ref().map(|r| &r.outcome).filter(|o| !o.skipped_healthy);

    widgets::surface(ui, p, |ui| {
        // 1. The focal number.
        ui.label(theme::body("Available", ty::SMALL, p.text3));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = sp::MD;
            ui.label(theme::num(format::fmt_bytes(snap.available_physical_bytes), ty::DISPLAY, p.text));
            if let Some(o) = clean {
                let delta = o.after_avail_bytes as i64 - o.before_avail_bytes as i64;
                let col = if delta >= 0 { p.good } else { p.text3 };
                ui.label(theme::num(format!("{} since clean", format::fmt_signed_bytes(delta)), ty::BODY, col));
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = sp::SM;
            ui.label(theme::body(
                format!("of {} · {:.0}% in use", format::fmt_bytes(total), snap.used_pct),
                ty::BODY,
                p.text2,
            ));
            ui.label(theme::body("·", ty::BODY, p.text3));
            let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, status_col);
            let pressure = if snap.commit_pct >= 90.0 {
                "Commit nearly full"
            } else if snap.commit_pct >= 75.0 {
                "Commit getting tight"
            } else {
                "Healthy"
            };
            ui.label(theme::body(
                format!("{pressure}: {} commit headroom", format::fmt_bytes(headroom)),
                ty::BODY,
                p.text2,
            ));
            widgets::info_tip(
                ui,
                p,
                "Commit is memory apps have reserved, backed by RAM plus the pagefile. When it reaches the limit, apps fail to allocate and Windows warns about low memory. High RAM use with plenty of commit headroom is normal.",
                &format!(
                    "Commit charge {} of {} limit ({:.0}%)",
                    format::fmt_bytes(snap.commit_total_bytes),
                    format::fmt_bytes(snap.commit_limit_bytes),
                    snap.commit_pct
                ),
            );
        });

        ui.add_space(sp::XL);

        // 2. Composition bar. The marker shows where "available" started before the last clean.
        let marker = clean.map(|o| (total.saturating_sub(o.before_avail_bytes)) as f32 / total.max(1) as f32);
        widgets::composition_bar(
            ui,
            p,
            &[
                Segment { label: "In use", bytes: c.in_use, color: p.signal, explain: "Memory apps, drivers and Windows are actively using." },
                Segment { label: "Compressed", bytes: c.compressed, color: p.compressed, explain: "In-use pages Windows packed tighter instead of writing them to disk. Fast to unpack." },
                Segment { label: "Modified", bytes: c.modified, color: p.modified, explain: "Changed pages waiting to be written to disk before they can be reused." },
                Segment { label: "Standby", bytes: c.standby, color: p.standby, explain: "Cached files and data from recently used apps. Counts as available: Windows hands it out instantly when an app needs memory." },
                Segment { label: "Free", bytes: c.free, color: p.track, explain: "Pages holding nothing at all. A small number here is normal and healthy." },
            ],
            total,
            marker,
            20.0,
        );

        ui.add_space(sp::XL);

        // 3. Two-minute history of used memory (total minus available). That is In use +
        // Compressed + Modified in the bar above, and it is what Auto-Pilot's trigger measures,
        // so the caption says "Used" rather than reusing the narrower "In use" label.
        let history: Vec<u64> = app.in_use_history.iter().copied().collect();
        if history.len() >= 2 {
            ui.label(theme::body("Used, last 2 minutes", ty::SMALL, p.text3)).on_hover_text(
                "Everything except Standby and Free: In use, Compressed and Modified. Auto-Pilot measures the same number.",
            );
            ui.add_space(sp::XS);
            let reference = app.config_draft.watchdog_enabled.then(|| {
                let trigger = total.saturating_sub((app.config_draft.min_free_gb as f64 * GB as f64) as u64);
                (trigger, "Auto-Pilot acts above this line")
            });
            widgets::area_chart(ui, p, &history, LIVE_INTERVAL.as_secs() as u32, reference, p.signal, 120.0);
        }
    });
}

/// What a finding's button does.
enum FindingAction {
    Unlock,
    Open(Tab),
}

struct Finding {
    color: egui::Color32,
    title: String,
    detail: String,
    action: Option<(&'static str, FindingAction)>,
}

fn collect_findings(app: &RamIQApp, p: &ThemePalette, snap: &MemorySnapshot) -> Vec<Finding> {
    let mut out = Vec::new();

    if snap.commit_pct >= 75.0 {
        out.push(Finding {
            color: widgets::pressure_color(snap.commit_pct, p),
            title: format!("Commit charge is at {:.0}% of the limit", snap.commit_pct),
            detail: "This is what causes out-of-memory errors. Close heavy apps, or keep the pagefile on Automatic so the limit can grow.".into(),
            action: Some(("Pagefile", FindingAction::Open(Tab::Tuning))),
        });
    }

    if let Some(report) = &app.audit_report {
        if !report.ghost_services.is_empty() {
            out.push(Finding {
                color: p.warn,
                title: format!("{} disabled startup apps still start a service", report.ghost_services.len()),
                detail: "You turned these off in Startup, but their background service is still set to Automatic.".into(),
                action: Some(("Review", FindingAction::Open(Tab::Services))),
            });
        }
        if report.overlapping_vpn_av.len() >= 2 {
            out.push(Finding {
                color: p.warn,
                title: "Several VPN or security drivers are loaded".into(),
                detail: format!(
                    "{}. Each keeps memory in the non-paged pool, which can never be paged out.",
                    report.overlapping_vpn_av.join(", ")
                ),
                action: Some(("Review", FindingAction::Open(Tab::Services))),
            });
        }
        if report.pagefile.memory_flags.disable_paging_executive == 1 {
            out.push(Finding {
                color: p.warn,
                title: "Kernel paging is disabled".into(),
                detail: "DisablePagingExecutive = 1 pins kernel code in RAM permanently. Windows' default (0) uses less.".into(),
                action: Some(("Tuning", FindingAction::Open(Tab::Tuning))),
            });
        }
        let allocated: u64 = report.pagefile.live_files.iter().map(|f| f.allocated_bytes).sum();
        let peak: u64 = report.pagefile.live_files.iter().map(|f| f.peak_bytes).sum();
        if allocated > snap.total_physical_bytes * 3 / 2 && peak < allocated / 3 {
            out.push(Finding {
                color: p.info,
                title: format!("Pagefile has grown to {}", format::fmt_bytes(allocated)),
                detail: format!(
                    "Peak use since boot was {}. A capped size would return disk space. RAM is not affected.",
                    format::fmt_bytes(peak)
                ),
                action: Some(("Pagefile", FindingAction::Open(Tab::Tuning))),
            });
        }
    }

    let enabled_startup = app.startup_items.iter().filter(|i| i.enabled).count();
    if enabled_startup > 8 {
        out.push(Finding {
            color: p.info,
            title: format!("{enabled_startup} apps start with Windows"),
            detail: "Each one takes memory from the moment you sign in. Turn off the ones you open yourself anyway.".into(),
            action: Some(("Review", FindingAction::Open(Tab::Startup))),
        });
    }

    for (level, msg) in memory::diagnose_findings(snap) {
        let color = match level {
            "HIGH" => p.crit,
            "WARN" => p.warn,
            _ => continue,
        };
        out.push(Finding { color, title: msg, detail: String::new(), action: None });
    }

    if !app.is_admin {
        out.push(Finding {
            color: p.text3,
            title: "Running with standard rights".into(),
            detail: "Standby purges, page combining, and service and pagefile changes need administrator rights.".into(),
            action: Some(("Unlock", FindingAction::Unlock)),
        });
    }
    out
}

fn findings(app: &mut RamIQApp, ui: &mut Ui, p: &ThemePalette, snap: &MemorySnapshot) {
    let list = collect_findings(app, p, snap);
    let mut clicked: Option<usize> = None;
    let show_all = app.show_all_findings;

    widgets::section(ui, p, "Findings", None, |ui| {
        if list.is_empty() {
            ui.label(theme::body("Nothing needs attention.", ty::BODY, p.text3));
            return;
        }
        let visible = if show_all { list.len() } else { list.len().min(FINDINGS_PREVIEW) };
        for (i, f) in list.iter().take(visible).enumerate() {
            if i > 0 {
                widgets::hairline(ui, p);
            }
            ui.horizontal(|ui| {
                ui.set_min_height(48.0);
                // Indent for the status dot, which is painted beside the title line below.
                ui.add_space(sp::LG);
                let text_w = (ui.available_width() - 120.0).max(200.0);
                ui.allocate_ui_with_layout(Vec2::new(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(text_w);
                    let title = ui.label(theme::body(&f.title, ty::BODY, p.text));
                    let dot = Pos2::new(title.rect.left() - sp::MD, title.rect.top() + title.rect.height().min(18.0) / 2.0);
                    ui.painter().circle_filled(dot, 3.5, f.color);
                    if !f.detail.is_empty() {
                        ui.label(theme::body(&f.detail, ty::SMALL, p.text3));
                    }
                });
                if let Some((label, _)) = &f.action {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, p, None, label, 28.0).clicked() {
                            clicked = Some(i);
                        }
                    });
                }
            });
        }
        if list.len() > FINDINGS_PREVIEW {
            let label = if show_all { "Show fewer".to_string() } else { format!("Show all {}", list.len()) };
            if widgets::ghost_button(ui, p, &label).clicked() {
                app.show_all_findings = !show_all;
            }
        }
    });

    match clicked.and_then(|i| list.into_iter().nth(i)).and_then(|f| f.action) {
        Some((_, FindingAction::Open(tab))) => app.tab = tab,
        Some((_, FindingAction::Unlock)) => match winapi::relaunch_as_admin() {
            Ok(()) => {
                app.quit_flag.store(true, Ordering::SeqCst);
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => app.set_toast(e, true),
        },
        None => {}
    }
}

/// What a click in the apps table asked for. Applied after drawing, so the table can borrow
/// the snapshot while it renders.
enum AppAction {
    TrimAll,
    Trim(String),
    Eco(String, bool),
}

fn apps(app: &mut RamIQApp, ui: &mut Ui, p: &ThemePalette, snap: &MemorySnapshot) {
    let mut action: Option<AppAction> = None;

    ui.horizontal(|ui| {
        ui.label(theme::semibold("Apps", ty::HEADING, p.text));
        ui.label(theme::body(format!("{} processes", snap.process_count), ty::SMALL, p.text3));
    });
    ui.add_space(sp::MD);

    ui.horizontal(|ui| {
        widgets::search_input(ui, p, &mut app.proc_search, "Filter apps", 200.0);
        ui.add_space(sp::SM);
        for (label, sort) in [("Memory", ProcessSort::Ram), ("Commit", ProcessSort::Commit), ("Name", ProcessSort::Name)] {
            if widgets::chip(ui, p, label, app.proc_sort == sort).clicked() {
                app.proc_sort = sort;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::button(ui, p, None, "Trim background apps", 28.0)
                .on_hover_text("Asks every background app over 12 MB to release memory it is not touching. Pages move to standby and come back when the app uses them, so the effect is temporary.")
                .clicked()
            {
                action = Some(AppAction::TrimAll);
            }
        });
    });
    ui.add_space(sp::SM);

    // Sort indices, not the groups themselves (no per-frame clone of 60 groups).
    let groups = &snap.top_processes;
    let mut order: Vec<usize> = (0..groups.len()).collect();
    match app.proc_sort {
        ProcessSort::Ram => order.sort_by(|&a, &b| groups[b].display_ram_bytes.cmp(&groups[a].display_ram_bytes)),
        ProcessSort::Commit => order.sort_by(|&a, &b| groups[b].private_bytes.cmp(&groups[a].private_bytes)),
        ProcessSort::Name => order.sort_by_cached_key(|&i| widgets::friendly_app_name(&groups[i].name).0.to_lowercase()),
    }
    let max_ram = groups.iter().map(|g| g.display_ram_bytes).max().unwrap_or(1).max(1) as f32;
    let q = app.proc_search.trim().to_ascii_lowercase();

    let mut shown = 0usize;
    for &i in &order {
        let g = &groups[i];
        let (friendly, mapped) = widgets::friendly_app_name(&g.name);
        if !q.is_empty() && !g.name.to_ascii_lowercase().contains(&q) && !friendly.to_ascii_lowercase().contains(&q) {
            continue;
        }
        shown += 1;
        if let Some(a) = app_row(ui, p, g, &friendly, mapped, max_ram) {
            action = Some(a);
        }
    }
    if shown == 0 {
        ui.add_space(sp::SM);
        ui.label(theme::body("No running apps match this filter.", ty::BODY, p.text3));
    }

    match action {
        Some(AppAction::TrimAll) => app.spawn_trim_job("Trimming background apps", TrimOptions::shrink_all_safe_apps()),
        Some(AppAction::Trim(name)) => {
            let label = format!("Trimming {}", widgets::friendly_app_name(&name).0);
            app.spawn_trim_job(&label, TrimOptions::single_app(name));
        }
        Some(AppAction::Eco(name, enable)) => {
            app.spawn_bg_action("Updating Efficiency mode", false, true, move || trim::toggle_app_efficiency_mode(&name, enable));
        }
        None => {}
    }
}

const ROW_H: f32 = 44.0;
const ACTIONS_W: f32 = 150.0;
const MEM_W: f32 = 200.0;

/// One table row. Actions appear only while the pointer is over the row, so the resting
/// table reads as data, not as a wall of buttons.
fn app_row(
    ui: &mut Ui,
    p: &ThemePalette,
    g: &crate::memory::ProcessGroup,
    friendly: &str,
    mapped: bool,
    max_ram: f32,
) -> Option<AppAction> {
    let mut action = None;
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
    if !ui.is_rect_visible(row) {
        return None;
    }
    let hovered = ui.rect_contains_pointer(row);
    if hovered {
        ui.painter().rect_filled(row, Rounding::same(theme::RADIUS_CONTROL), p.hover);
    } else {
        ui.painter().hline(row.x_range(), row.bottom() - 0.5, egui::Stroke::new(1.0_f32, p.hairline));
    }
    let protected = trim::is_protected_process(&g.name);

    // Columns: name (flex) | memory bar + value | actions.
    let inner = row.shrink2(Vec2::new(sp::MD, 0.0));
    let actions_rect = Rect::from_min_max(Pos2::new(inner.right() - ACTIONS_W, inner.top()), inner.max);
    let mem_rect = Rect::from_min_max(Pos2::new(actions_rect.left() - MEM_W - sp::LG, inner.top()), Pos2::new(actions_rect.left() - sp::LG, inner.bottom()));
    let name_rect = Rect::from_min_max(inner.min, Pos2::new(mem_rect.left() - sp::LG, inner.bottom()));

    // Name and subtitle.
    let painter = ui.painter_at(name_rect);
    let max_chars = ((name_rect.width() / 7.5) as usize).max(8);
    painter.text(
        Pos2::new(name_rect.left(), name_rect.center().y - 1.0),
        Align2::LEFT_BOTTOM,
        format::truncate(friendly, max_chars),
        egui::FontId::proportional(ty::BODY),
        p.text,
    );
    let sub = match (mapped, g.count > 1) {
        (true, true) => format!("{} · {} processes", g.name, g.count),
        (true, false) => g.name.clone(),
        (false, true) => format!("{} processes", g.count),
        (false, false) => "1 process".to_string(),
    };
    painter.text(
        Pos2::new(name_rect.left(), name_rect.center().y + 1.0),
        Align2::LEFT_TOP,
        format::truncate(&sub, max_chars + 6),
        egui::FontId::proportional(ty::CAPTION),
        p.text3,
    );

    // Memory: proportional bar plus a right-aligned value.
    let value_w = 72.0;
    let bar = Rect::from_center_size(
        Pos2::new(mem_rect.left() + (mem_rect.width() - value_w - sp::SM) / 2.0, mem_rect.center().y),
        Vec2::new(mem_rect.width() - value_w - sp::SM, 4.0),
    );
    ui.painter().rect_filled(bar, Rounding::same(2.0), p.track);
    let frac = (g.display_ram_bytes as f32 / max_ram).clamp(0.02, 1.0);
    let fill_col = if protected { p.text3 } else { p.signal };
    ui.painter().rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height())), Rounding::same(2.0), fill_col);
    ui.painter().text(
        Pos2::new(mem_rect.right(), mem_rect.center().y),
        Align2::RIGHT_CENTER,
        format::fmt_bytes(g.display_ram_bytes),
        egui::FontId::proportional(ty::BODY),
        p.text,
    );
    let mem_resp = ui.interact(mem_rect, ui.id().with(("mem", &g.name)), Sense::hover());
    mem_resp.on_hover_text(format!(
        "Private working set: {}\nTotal working set: {}\nCommitted: {}\nProcesses: {}",
        format::fmt_bytes(g.private_working_set_bytes),
        format::fmt_bytes(g.working_set_bytes),
        format::fmt_bytes(g.private_bytes),
        g.count
    ));

    // Actions (hover) or resting state (badges).
    ui.allocate_new_ui(UiBuilder::new().max_rect(actions_rect).layout(Layout::right_to_left(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = sp::XS;
        if protected {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
            icons::paint_icon(ui.painter(), r, Icon::Lock, p.text3, 1.2);
            resp.on_hover_text("Windows core process. RamIQ never trims it.");
        } else if hovered {
            let eco_label = if g.eco_mode_active { "Normal" } else { "Eco" };
            let eco_tip = if g.eco_mode_active {
                "Restore normal CPU and memory priority"
            } else {
                "Efficiency mode: lower CPU priority and low memory priority, so Windows trims this app first under pressure"
            };
            if widgets::button(ui, p, Some(Icon::Leaf), eco_label, 26.0).on_hover_text(eco_tip).clicked() {
                action = Some(AppAction::Eco(g.name.clone(), !g.eco_mode_active));
            }
            if widgets::button(ui, p, None, "Trim", 26.0)
                .on_hover_text("Ask this app to release memory it is not touching. It stays open; pages come back as it uses them.")
                .clicked()
            {
                action = Some(AppAction::Trim(g.name.clone()));
            }
        } else if g.eco_mode_active {
            widgets::badge(ui, p, "Eco", p.good);
        }
    });

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(total: u64, avail: u64, standby: u64, modified: u64, compressed: u64) -> MemorySnapshot {
        let mut s = memory::capture_snapshot(1).expect("snapshot");
        s.total_physical_bytes = total;
        s.available_physical_bytes = avail;
        s.standby_total_bytes = standby;
        s.modified_bytes = modified;
        s.compressed_bytes = compressed;
        s
    }

    #[test]
    fn composition_sums_to_installed_ram() {
        let s = snap(16 * GB, 4 * GB, 3 * GB, GB / 2, GB);
        let c = composition(&s);
        assert_eq!(c.in_use + c.compressed + c.modified + c.standby + c.free, 16 * GB);
        assert_eq!(c.standby + c.free, 4 * GB, "standby + free = available");
        assert_eq!(c.free, GB);
    }

    #[test]
    fn composition_clamps_inconsistent_counters() {
        // Counters are read at slightly different instants; standby can exceed available.
        let s = snap(8 * GB, GB, 2 * GB, 10 * GB, 10 * GB);
        let c = composition(&s);
        assert_eq!(c.in_use + c.compressed + c.modified + c.standby + c.free, 8 * GB);
        assert_eq!(c.free, 0);
    }
}
