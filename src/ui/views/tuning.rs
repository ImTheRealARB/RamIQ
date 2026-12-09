//! Tuning view: page file, Windows memory settings, the WSL/Docker memory limit, and the
//! third-party kernel drivers that hold non-paged memory.
//!
//! Copy rule for this page: every setting says what it changes AND what it costs. Several of
//! these switches are commonly oversold elsewhere; RamIQ states the trade-off instead.

use eframe::egui::{self, Align, Layout};

use crate::trim::TrimOptions;
use crate::{format, pagefile, services};

use super::super::icons::Icon;
use super::super::theme::{self, sp, ty, ThemePalette};
use super::super::widgets;
use super::super::RamIQApp;

/// Width kept free on the right of a setting row for its button.
const ACTION_W: f32 = 200.0;

pub(crate) fn render(app: &mut RamIQApp, ui: &mut egui::Ui, p: &ThemePalette) {
    widgets::page_header(ui, p, "Tuning", |_| {});

    let Some(report) = app.audit_report.clone() else {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(12.0).color(p.text3));
            ui.label(theme::body("Reading memory settings...", ty::BODY, p.text3));
        });
        return;
    };

    // === Page file ===
    let mut pf_action: Option<PagefileAction> = None;
    widgets::section(
        ui,
        p,
        "Page file",
        Some("Disk space that backs memory apps have reserved. Keep it on. A cap saves disk space but lowers how much memory apps can reserve in total."),
        |ui| {
            let mode = if report.pagefile.auto_managed { "Managed by Windows" } else { "Custom size" };
            let drives: Vec<String> = report
                .pagefile
                .drives
                .iter()
                .map(|d| format!("{} {} free", d.letter, format::fmt_bytes(d.free_bytes)))
                .collect();
            ui.label(theme::body(
                format!("{mode} \u{00B7} {}", drives.join(" \u{00B7} ")),
                ty::SMALL,
                p.text2,
            ));
            ui.add_space(sp::MD);

            for f in &report.pagefile.live_files {
                ui.horizontal(|ui| {
                    ui.label(theme::body(&f.path, ty::BODY, p.text));
                    ui.label(theme::num(
                        format!(
                            "{} reserved \u{00B7} {} in use \u{00B7} {} peak",
                            format::fmt_bytes(f.allocated_bytes),
                            format::fmt_bytes(f.in_use_bytes),
                            format::fmt_bytes(f.peak_bytes)
                        ),
                        ty::SMALL,
                        p.text3,
                    ));
                });
                ui.add_space(sp::SM);
                widgets::composition_bar(
                    ui,
                    p,
                    &[
                        widgets::Segment { label: "In use", bytes: f.in_use_bytes, color: p.signal, explain: "Page file space holding pages right now." },
                        widgets::Segment { label: "Peak above now", bytes: f.peak_bytes.saturating_sub(f.in_use_bytes), color: p.modified, explain: "Extra space the busiest moment since boot needed." },
                        widgets::Segment { label: "Never used", bytes: f.allocated_bytes.saturating_sub(f.peak_bytes), color: p.standby, explain: "Reserved on disk but not touched since boot." },
                    ],
                    f.allocated_bytes,
                    None,
                    10.0,
                );
                ui.add_space(sp::SM);
            }

            for note in &report.pagefile.advice {
                ui.label(theme::body(note, ty::SMALL, p.text2));
            }

            // Cap preset sized from installed RAM, never below the 4096 MB floor.
            let ram_mb = ((report.pagefile.total_physical_bytes / (1024 * 1024)) as u32).max(4096);
            let cap_max_mb = 16384_u32.max(ram_mb / 2).max(4096);

            ui.add_space(sp::MD);
            ui.horizontal_wrapped(|ui| {
                if widgets::button(ui, p, None, "Let Windows manage it", 30.0)
                    .on_hover_text("Windows grows and shrinks the page file as needed. Takes effect after a restart.")
                    .clicked()
                {
                    pf_action = Some(PagefileAction::Auto);
                }
                if widgets::button(ui, p, Some(Icon::HardDrive), &format!("Cap at 4 to {} GB", cap_max_mb / 1024), 30.0)
                    .on_hover_text("Stops the page file growing past this size. Lowers the commit limit, so very heavy workloads can hit out-of-memory errors. Takes effect after a restart.")
                    .clicked()
                {
                    pf_action = Some(PagefileAction::Custom(app.pf_drive.clone(), 4096, cap_max_mb));
                }
            });

            ui.add_space(sp::SM);
            ui.collapsing("Custom size", |ui| {
                ui.label(theme::body(
                    "Pick a drive and sizes in MB. Maximums below 4096 MB are refused, and the drive needs the space plus 2 GB free.",
                    ty::SMALL,
                    p.text3,
                ));
                ui.add_space(sp::SM);
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::body("Drive", ty::SMALL, p.text2));
                    for d in &report.pagefile.drives {
                        let sel = app.pf_drive.eq_ignore_ascii_case(&d.letter);
                        if widgets::chip(ui, p, &d.letter, sel).clicked() {
                            app.pf_drive = d.letter.clone();
                        }
                    }
                    ui.add_space(sp::SM);
                    ui.label(theme::body("Initial", ty::SMALL, p.text2));
                    ui.add(egui::DragValue::new(&mut app.pf_initial_mb).range(1024..=65536).speed(256));
                    ui.label(theme::body("Maximum", ty::SMALL, p.text2));
                    ui.add(egui::DragValue::new(&mut app.pf_max_mb).range(4096..=65536).speed(256));
                    if widgets::button(ui, p, None, "Apply", 28.0).clicked() {
                        pf_action = Some(PagefileAction::Custom(app.pf_drive.clone(), app.pf_initial_mb, app.pf_max_mb));
                    }
                });
            });
        },
    );

    if let Some(act) = pf_action {
        app.spawn_bg_action("Updating page file...", true, false, move || match act {
            PagefileAction::Auto => pagefile::set_auto(),
            PagefileAction::Custom(drv, init, max) => pagefile::set_custom(&drv, init, max),
        });
    }

    // === Windows memory settings ===
    let mut sysmain_toggle: Option<bool> = None;
    let mut dword_fix: Option<(&'static str, u32, &'static str)> = None;
    let mut do_cache_sweep = false;

    widgets::section(ui, p, "Memory settings", None, |ui| {
        // SysMain. Its "RAM use" is standby memory, which Windows hands back instantly, so the
        // copy does not promise a RAM saving; the real reason to pause it is disk activity.
        let sm = &report.pagefile.sysmain;
        let sm_manual_stopped = sm.exists && sm.start_type_label == "Manual" && !sm.is_running;
        let sm_state = if !sm.exists {
            "Not installed".to_string()
        } else if sm_manual_stopped {
            "Manual, stopped".to_string()
        } else {
            format!("{}, {}", sm.start_type_label, if sm.is_running { "running" } else { "stopped" })
        };
        setting_row(
            ui,
            p,
            "SysMain",
            &sm_state,
            "Preloads apps you use often into standby memory so they open faster. Standby memory is handed back the moment anything needs it, so this rarely costs you RAM. Set it to Manual only if it causes heavy disk use.",
            |ui| {
                if sm.exists {
                    let lbl = if sm_manual_stopped { "Set to Automatic" } else { "Set to Manual" };
                    if widgets::button(ui, p, None, lbl, 28.0).clicked() {
                        sysmain_toggle = Some(!sm_manual_stopped);
                    }
                }
            },
        );

        // Memory compression is read-only here: there is no good reason to turn it off.
        let comp_state = if report.pagefile.compressed_bytes > 0 {
            format!("On, {} compressed", format::fmt_bytes(report.pagefile.compressed_bytes))
        } else {
            "Nothing compressed right now".to_string()
        };
        setting_row(
            ui,
            p,
            "Memory compression",
            &comp_state,
            "Windows compresses pages it would otherwise write to disk. Keep it on.",
            |_| {},
        );

        let flags = &report.pagefile.memory_flags;
        setting_row(
            ui,
            p,
            "Kernel paging flags",
            &format!(
                "DisablePagingExecutive {} \u{00B7} ClearPageFileAtShutdown {}",
                flags.disable_paging_executive, flags.clear_pagefile_at_shutdown
            ),
            "Both are 0 by default. DisablePagingExecutive 1 keeps all drivers in RAM. ClearPageFileAtShutdown 1 wipes the page file and makes shutdown slow.",
            |ui| {
                if flags.disable_paging_executive != 0 {
                    if widgets::button(ui, p, None, "Reset driver paging", 28.0).clicked() {
                        dword_fix = Some(("DisablePagingExecutive", 0, "Allow kernel driver paging"));
                    }
                } else if flags.clear_pagefile_at_shutdown != 0
                    && widgets::button(ui, p, None, "Reset shutdown wipe", 28.0).clicked()
                {
                    dword_fix = Some(("ClearPageFileAtShutdown", 0, "Skip page file wipe at shutdown"));
                }
            },
        );

        setting_row(
            ui,
            p,
            "Clear caches",
            "Leaves apps alone",
            "Writes out modified pages, empties the file cache and standby list, and merges identical pages. Windows refills these caches as you work, so the gain is temporary and some apps open slower afterwards.",
            |ui| {
                if widgets::button(ui, p, None, "Clear now", 28.0).clicked() {
                    do_cache_sweep = true;
                }
            },
        );
    });

    if let Some(pause) = sysmain_toggle {
        app.spawn_bg_action("Updating SysMain...", true, false, move || services::set_sysmain_manual_stopped(pause));
    } else if let Some((val_name, new_val, label)) = dword_fix {
        app.spawn_bg_action("Updating memory flag...", true, false, move || {
            pagefile::set_memory_mgmt_dword(val_name, new_val, label)
        });
    } else if do_cache_sweep {
        app.spawn_trim_job("Clearing caches...", TrimOptions::cache_only());
    }

    // === WSL / Docker ===
    let mut upsert_wsl = false;
    widgets::section(
        ui,
        p,
        "WSL and Docker",
        Some("WSL 2, which Docker Desktop runs on, can take up to half your RAM by default. A limit in .wslconfig caps it and lets Windows reclaim memory WSL no longer uses."),
        |ui| {
            if report.pagefile.wsl_config_exists {
                ui.label(theme::body(
                    format!(
                        "Current limit {} \u{00B7} reclaim {} \u{00B7} {}",
                        report.pagefile.wsl_current_memory.as_deref().unwrap_or("not set"),
                        report.pagefile.wsl_auto_reclaim.as_deref().unwrap_or("off"),
                        report.pagefile.wsl_config_path.as_deref().unwrap_or(".wslconfig")
                    ),
                    ty::SMALL,
                    p.text2,
                ));
                ui.add_space(sp::SM);
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::body("Limit", ty::BODY, p.text));
                ui.add(egui::Slider::new(&mut app.wsl_cap_gb, 2..=32).suffix(" GB"));
                let lbl = if report.pagefile.wsl_config_exists { "Update limit" } else { "Set limit" };
                if widgets::button(ui, p, None, lbl, 28.0)
                    .on_hover_text("Takes effect the next time WSL starts (wsl --shutdown restarts it).")
                    .clicked()
                {
                    upsert_wsl = true;
                }
            });
        },
    );
    if upsert_wsl {
        let gb = app.wsl_cap_gb;
        app.spawn_bg_action("Saving .wslconfig...", true, false, move || pagefile::upsert_wslconfig(gb));
    }

    // === Kernel drivers ===
    widgets::section(
        ui,
        p,
        &format!("Third-party drivers ({})", report.third_party_drivers.len()),
        Some(&format!(
            "Drivers live in non-paged memory, which can never go to disk. All drivers together hold {} right now.",
            format::fmt_bytes(report.memory.kernel_nonpaged_bytes)
        )),
        |ui| {
            if report.overlapping_vpn_av.len() >= 2 {
                ui.label(theme::body(
                    format!(
                        "Several VPN or security tools are loaded at once: {}. If you only use one, uninstalling the others frees their driver memory.",
                        report.overlapping_vpn_av.join(", ")
                    ),
                    ty::SMALL,
                    p.warn,
                ));
                ui.add_space(sp::MD);
            }
            for (i, d) in report.third_party_drivers.iter().take(25).enumerate() {
                if i > 0 {
                    widgets::hairline(ui, p);
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    ui.label(theme::body(format::truncate(&d.display_name, 40), ty::BODY, p.text));
                    ui.label(theme::body(format::truncate(&d.name, 24), ty::CAPTION, p.text3));
                    if let Some(note) = &d.note {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(theme::body(note, ty::CAPTION, p.text3));
                        });
                    }
                });
            }
        },
    );
}

/// One setting: name, its current state, what it does, and an optional action on the right.
fn setting_row(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    name: &str,
    state: &str,
    explain: &str,
    action: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((ui.available_width() - ACTION_W).max(220.0));
            ui.horizontal(|ui| {
                ui.label(theme::semibold(name, ty::BODY, p.text));
                ui.label(theme::body(state, ty::SMALL, p.text3));
            });
            ui.add_space(2.0);
            ui.label(theme::body(explain, ty::SMALL, p.text3));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), action);
    });
    ui.add_space(sp::SM);
    widgets::hairline(ui, p);
    ui.add_space(sp::SM);
}

enum PagefileAction {
    Auto,
    Custom(String, u32, u32),
}
