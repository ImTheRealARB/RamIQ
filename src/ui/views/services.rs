//! Services view: third-party background services, and the ones left on after their app was
//! turned off in Startup.
//!
//! Switches optional third-party services to `Manual` (`SERVICE_DEMAND_START`) instead of
//! `Disabled`, so anything that asks for the service can still start it.

use eframe::egui::{self, Align, Layout, Sense, Vec2};

use crate::{format, services};

use super::super::icons::{self, Icon};
use super::super::theme::{self, sp, ty, ThemePalette};
use super::super::widgets;
use super::super::RamIQApp;

pub(crate) fn render(app: &mut RamIQApp, ui: &mut egui::Ui, p: &ThemePalette) {
    widgets::page_header(ui, p, "Services", |ui| {
        if widgets::button(ui, p, Some(Icon::Refresh), "Refresh", 32.0).clicked() {
            app.spawn_full_scan(true);
        }
    });

    // One honest line on what "Manual" means. It does not promise the app will start the
    // service by itself, because many apps cannot (starting a service needs admin rights).
    ui.label(theme::body(
        "Manual stops a service starting with Windows. It still runs when an app or Windows asks for it. If an app loses a feature, undo the change in History.",
        ty::SMALL,
        p.text3,
    ));
    if !app.is_admin {
        ui.add_space(sp::XS);
        ui.label(theme::body(
            "Changing services needs admin rights. Use the lock button at the bottom of the sidebar.",
            ty::SMALL,
            p.warn,
        ));
    }
    ui.add_space(sp::LG);

    let mut manual_target: Option<String> = None;
    let mut fix_all_ghosts = false;

    // Services still set to Automatic although their app was turned off in Startup.
    if let Some(report) = &app.audit_report {
        if !report.ghost_services.is_empty() {
            ui.horizontal(|ui| {
                ui.label(theme::semibold(
                    format!("Left on after their app was turned off ({})", report.ghost_services.len()),
                    ty::HEADING,
                    p.text,
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::primary_button(ui, p, None, "Set all to Manual", 30.0).clicked() {
                        fix_all_ghosts = true;
                    }
                });
            });
            ui.add_space(sp::XS);
            for (idx, (st_name, svc_name)) in report.ghost_services.iter().enumerate() {
                if idx > 0 {
                    widgets::hairline(ui, p);
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(40.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 150.0).max(200.0));
                        ui.label(theme::body(svc_name, ty::BODY, p.text));
                        ui.label(theme::body(
                            format!("Starts with Windows. {st_name} is off in Startup."),
                            ty::CAPTION,
                            p.text3,
                        ));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, p, None, "Set to Manual", 28.0).clicked() {
                            manual_target = Some(svc_name.clone());
                        }
                    });
                });
            }
            ui.add_space(sp::XL);
        }
    }

    // Search + Filter Chips (wrapped safely at narrow widths)
    let running_count = app
        .third_party_services
        .iter()
        .filter(|s| s.is_running)
        .count();
    let total_count = app.third_party_services.len();

    ui.horizontal_wrapped(|ui| {
        widgets::search_input(
            ui,
            p,
            &mut app.service_search,
            "Filter services",
            245.0,
        );
        ui.add_space(6.0);
        if widgets::chip(
            ui,
            p,
            &format!("Running ({running_count})"),
            app.service_running_only,
        )
        .clicked()
        {
            app.service_running_only = true;
        }
        if widgets::chip(
            ui,
            p,
            &format!("All ({total_count})"),
            !app.service_running_only,
        )
        .clicked()
        {
            app.service_running_only = false;
        }

    });

    ui.add_space(12.0);

    let q = app.service_search.trim().to_ascii_lowercase();
    let svcs_snapshot = app.third_party_services.clone();

    ui.vertical(|ui| {
        let mut shown = 0usize;
        for s in svcs_snapshot {
            if app.service_running_only && !s.is_running {
                continue;
            }
            if !q.is_empty()
                && !s.name.to_ascii_lowercase().contains(&q)
                && !s.display_name.to_ascii_lowercase().contains(&q)
            {
                continue;
            }
            if shown > 0 {
                widgets::hairline(ui, p);
            }
            shown += 1;

            let start_plain = match s.start_type_label.as_str() {
                "Automatic" | "Auto" | "Auto (Delayed)" => "Starts with Windows",
                "Manual" => "Manual",
                "Disabled" => "Disabled",
                other => other,
            };
            let is_auto = matches!(s.start_type_label.as_str(), "Automatic" | "Auto" | "Auto (Delayed)");

            ui.horizontal(|ui| {
                ui.set_min_height(44.0);

                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 150.0).max(200.0));
                    ui.label(theme::semibold(format::truncate(&s.display_name, 48), ty::BODY, p.text));
                    let mut meta = format!(
                        "{} \u{00B7} {} \u{00B7} {}",
                        if s.is_running { "Running" } else { "Stopped" },
                        start_plain,
                        format::truncate(&s.name, 28)
                    );
                    if let Some(note) = &s.note {
                        meta.push_str(" \u{00B7} ");
                        meta.push_str(note);
                    }
                    ui.label(theme::body(meta, ty::CAPTION, p.text3)).on_hover_text(&s.binary_path);
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if s.protected {
                        ui.label(theme::body("Protected", ty::SMALL, p.text3));
                        let (lr, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                        icons::paint_icon(ui.painter(), lr, Icon::Lock, p.text3, 1.3);
                    } else if is_auto {
                        if widgets::button(ui, p, None, "Set to Manual", 28.0)
                            .on_hover_text("Stops it starting with Windows, and stops it now")
                            .clicked()
                        {
                            manual_target = Some(s.name.clone());
                        }
                    }
                });
            });
        }

        if shown == 0 {
            ui.add_space(sp::XL);
            ui.label(theme::body("No services match this filter.", ty::BODY, p.text3));
        }
    });

    if fix_all_ghosts {
        if let Some(report) = app.audit_report.clone() {
            let names: Vec<String> = report.ghost_services.into_iter().map(|(_, s)| s).collect();
            app.spawn_bg_action("Setting services to Manual...", true, false, move || {
                let mut failures = Vec::new();
                for svc_name in &names {
                    if let Err(e) = services::set_service_manual(svc_name, true) {
                        failures.push(format!("{svc_name}: {e}"));
                    }
                }
                let done = names.len() - failures.len();
                if failures.is_empty() {
                    Ok(format!("Set {done} service(s) to Manual. Undo any of them in History."))
                } else {
                    Err(format!("Set {done} of {} to Manual. Failed: {}", names.len(), failures.join("; ")))
                }
            });
        }
    } else if let Some(svc_name) = manual_target {
        app.spawn_bg_action("Updating service...", true, false, move || {
            services::set_service_manual(&svc_name, true)
        });
    }
}
