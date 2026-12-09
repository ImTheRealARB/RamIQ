//! Auto-Pilot view: presets, Standby List Guard, Auto-Shrink, Auto-Eco watchlist, and logs.

use eframe::egui::{self, Rounding, Sense, Stroke};

use crate::watch;

use super::super::icons::Icon;
use super::super::theme::{self, ThemePalette};
use super::super::widgets;
use super::super::RamIQApp;

const QUICK_ADD_APPS: &[&str] = &[
    "Discord", "Spotify", "Slack", "Teams", "Steam", "WhatsApp", "Brave", "Chrome",
];

pub(crate) fn render(app: &mut RamIQApp, ui: &mut egui::Ui, p: &ThemePalette) {
    widgets::page_header(ui, p, "Auto-Pilot", |_| {});

    // === 1. ONE-CLICK BEGINNER PRESETS ===
    widgets::section(
        ui,
        p,
        "Profile",
        None,
        |ui| {
            let mut preset_chosen: Option<(&'static str, f32, u64, u64, bool)> = None;
            let is_gentle = (app.config_draft.min_free_gb - 2.0).abs() < 0.05
                && app.config_draft.interval_sec == 30
                && app.config_draft.cooldown_sec == 120
                && !app.config_draft.standby_guard_enabled;
            let is_balanced = (app.config_draft.min_free_gb - 3.0).abs() < 0.05
                && app.config_draft.interval_sec == 20
                && app.config_draft.cooldown_sec == 90
                && app.config_draft.standby_guard_enabled;
            let is_lowram = (app.config_draft.min_free_gb - 1.5).abs() < 0.05
                && app.config_draft.interval_sec == 15
                && app.config_draft.cooldown_sec == 60
                && app.config_draft.standby_guard_enabled;

            ui.columns(3, |cols| {
                if preset_card(
                    &mut cols[0],
                    p,
                    "Gentle",
                    "Acts when available memory drops under 2 GB. Suits PCs with 16 GB or more.",
                    "Every 30 s · 2 min apart · Guard off",
                    is_gentle,
                ) {
                    preset_chosen = Some(("Applied the Gentle profile.", 2.0, 30, 120, false));
                }

                if preset_card(
                    &mut cols[1],
                    p,
                    "Balanced",
                    "Acts under 3 GB and turns on Standby guard, which can help with stutter in games.",
                    "Every 20 s · 90 s apart · Guard on",
                    is_balanced,
                ) {
                    preset_chosen = Some(("Applied the Balanced profile.", 3.0, 20, 90, true));
                }

                if preset_card(
                    &mut cols[2],
                    p,
                    "8 GB PCs",
                    "Acts under 1.5 GB and checks more often, with Standby guard on.",
                    "Every 15 s · 1 min apart · Guard on",
                    is_lowram,
                ) {
                    preset_chosen = Some(("Applied the 8 GB profile.", 1.5, 15, 60, true));
                }
            });

            if !(is_gentle || is_balanced || is_lowram) {
                ui.add_space(theme::sp::SM);
                ui.label(theme::body(
                    "Your settings below are custom, so no profile is selected.",
                    theme::ty::SMALL,
                    p.text3,
                ));
            }

            if let Some((msg, min_gb, interval, cooldown, guard)) = preset_chosen {
                app.config_draft.watchdog_enabled = true;
                app.config_draft.auto_shrink_background = true;
                app.config_draft.purge_standby = true;
                app.config_draft.min_free_gb = min_gb;
                app.config_draft.interval_sec = interval;
                app.config_draft.cooldown_sec = cooldown;
                app.config_draft.standby_guard_enabled = guard;
                app.save_and_sync_config(msg);
            }
        },
    );


    // === 2. EVERYDAY SWITCHES (INSTANT SAVE) ===
    let mut toggle_changed = false;
    let mut startup_task_action: Option<bool> = None;

    widgets::section(
        ui,
        p,
        "Behavior",
        None,
        |ui| {
            if switch_row(
                ui,
                p,
                "ap_enable",
                "Turn on Auto-Pilot",
                "Checks available memory in the background every few seconds, using almost no CPU.",
                &mut app.config_draft.watchdog_enabled,
            ) {
                toggle_changed = true;
            }
            widgets::hairline(ui, p);

            if switch_row(
                ui,
                p,
                "ap_shrink_bg",
                "Trim background apps",
                "Asks apps you are not using to hand memory back. It returns when you switch to them, which can feel like a short pause.",
                &mut app.config_draft.auto_shrink_background,
            ) {
                toggle_changed = true;
            }
            widgets::hairline(ui, p);

            if switch_row(
                ui,
                p,
                "ap_standby_guard",
                "Standby guard",
                "Empties the standby list when it is large and free memory is nearly gone. Needs admin rights.",
                &mut app.config_draft.standby_guard_enabled,
            ) {
                toggle_changed = true;
            }
            widgets::hairline(ui, p);

            let mut boot_on = app.startup_task_installed;
            let boot_desc = if app.is_admin {
                "Starts in the tray when you sign in, with admin rights."
            } else {
                "Starts in the tray when you sign in. Unlock admin rights first so Auto-Pilot can clear caches."
            };
            if switch_row(
                ui,
                p,
                "ap_boot",
                "Start when you sign in",
                boot_desc,
                &mut boot_on,
            ) {
                startup_task_action = Some(boot_on);
            }
            widgets::hairline(ui, p);

            if switch_row(
                ui,
                p,
                "ap_standby",
                "Clear caches when triggered",
                "Also empties the standby list and file cache and merges identical pages. Needs admin rights.",
                &mut app.config_draft.purge_standby,
            ) {
                toggle_changed = true;
            }
            widgets::hairline(ui, p);

            if switch_row(
                ui,
                p,
                "ap_tray",
                "Close to tray",
                "Closing the window keeps Auto-Pilot running in the tray. The window itself is freed until you reopen it.",
                &mut app.config_draft.minimize_to_tray_on_close,
            ) {
                toggle_changed = true;
            }
        },
    );

    if toggle_changed {
        app.save_and_sync_config("Auto-Pilot preferences saved.");
    }
    if let Some(install) = startup_task_action {
        app.spawn_bg_action("Updating startup task...", true, false, move || {
            if install {
                watch::install_startup_task()
            } else {
                watch::uninstall_startup_task()
            }
        });
    }


    // === 3. COLLAPSIBLE FINE-TUNE DRAWER ===
    widgets::surface(ui, p, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 140.0).max(200.0));
                ui.label(theme::semibold("Thresholds and watchlists", 14.5, p.text));
                ui.label(theme::body(
                    "Exact trigger sizes, and apps to trim or keep in Efficiency mode.",
                    12.0,
                    p.text3,
                ));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if app.show_advanced_autopilot {
                    "Hide Options"
                } else {
                    "Customize"
                };
                if widgets::button(
                    ui,
                    p,
                    Some(if app.show_advanced_autopilot {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    }),
                    label,
                    30.0,
                )
                .clicked()
                {
                    app.show_advanced_autopilot = !app.show_advanced_autopilot;
                }
            });
        });

        if app.show_advanced_autopilot {
            ui.add_space(12.0);
            widgets::hairline(ui, p);
            ui.add_space(10.0);

            egui::Grid::new("autopilot_advanced_grid")
                .num_columns(2)
                .spacing([18.0, 10.0])
                .show(ui, |ui| {
                    ui.label(theme::body("Act when available memory is below", 13.0, p.text));
                    ui.add(
                        egui::Slider::new(&mut app.config_draft.min_free_gb, 0.5..=8.0)
                            .suffix(" GB")
                            .step_by(0.25),
                    );
                    ui.end_row();

                    ui.label(theme::body("Check every", 13.0, p.text));
                    ui.add(
                        egui::Slider::new(&mut app.config_draft.interval_sec, 10..=180)
                            .suffix(" sec"),
                    );
                    ui.end_row();

                    ui.label(theme::body("Minimum time between runs", 13.0, p.text));
                    ui.add(
                        egui::Slider::new(&mut app.config_draft.cooldown_sec, 60..=600)
                            .suffix(" sec"),
                    );
                    ui.end_row();

                    ui.label(theme::body("Standby guard: list larger than", 13.0, p.text));
                    ui.add(
                        egui::Slider::new(&mut app.config_draft.standby_guard_mb, 1024..=8192)
                            .suffix(" MB")
                            .step_by(256.0),
                    );
                    ui.end_row();

                    ui.label(theme::body("Standby guard: free memory below", 13.0, p.text));
                    ui.add(
                        egui::Slider::new(&mut app.config_draft.standby_min_free_mb, 256..=4096)
                            .suffix(" MB")
                            .step_by(128.0),
                    );
                    ui.end_row();

                    ui.label(theme::body("Always trim these apps", 13.0, p.text));
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config_draft.trim_targets_csv)
                            .hint_text("e.g. Discord, Spotify, Slack")
                            .desired_width(280.0),
                    );
                    ui.end_row();

                    ui.label(theme::body("Efficiency mode for these apps", 13.0, p.text));
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config_draft.auto_eco_apps_csv)
                            .hint_text("e.g. Discord, Spotify, Steam")
                            .desired_width(280.0),
                    );
                    ui.end_row();
                });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::body("Add a running app", 11.5, p.text3));
                for &app_name in QUICK_ADD_APPS {
                    let exists = app
                        .config_draft
                        .parsed_eco_targets()
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(app_name));
                    if widgets::chip(ui, p, app_name, exists).clicked() {
                        toggle_csv_token(&mut app.config_draft.auto_eco_apps_csv, app_name);
                    }
                }
            });

            ui.add_space(12.0);
            if widgets::primary_button(ui, p, Some(Icon::Check), "Save", 32.0)
                .clicked()
            {
                app.save_and_sync_config("Custom Auto-Pilot settings saved.");
            }
        }
    });


    // === 4. ACTIVITY FEED ===
    widgets::section(
        ui,
        p,
        "Recent activity",
        None,
        |ui| {
            let logs = app
                .shared
                .lock()
                .map(|g| g.logs.clone())
                .unwrap_or_default();
            if logs.is_empty() {
                ui.label(theme::body(
                    "Nothing has triggered yet.",
                    13.0,
                    p.text3,
                ));
            } else {
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for line in logs {
                            ui.label(theme::mono(line, 11.5, p.text2));
                        }
                    });
            }
        },
    );
}

fn toggle_csv_token(csv: &mut String, token: &str) {
    let mut list: Vec<String> = csv
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(pos) = list.iter().position(|x| x.eq_ignore_ascii_case(token)) {
        list.remove(pos);
    } else {
        list.push(token.to_string());
    }
    *csv = list.join(", ");
}

/// Selectable profile tile: quiet surface, signal outline when it is the active profile.
/// Height follows the text, so narrow windows wrap the copy instead of clipping it.
fn preset_card(ui: &mut egui::Ui, p: &ThemePalette, title: &str, desc: &str, footer: &str, selected: bool) -> bool {
    let id = ui.id().with(("preset_card", title));
    // Hover state from last frame decides this frame's fill (the rect is only known after layout).
    let hovered = ui.ctx().data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    let frame = egui::Frame::none()
        .fill(if hovered { p.hover } else { p.surface })
        .stroke(if selected { Stroke::new(1.5_f32, p.signal) } else { Stroke::NONE })
        .rounding(Rounding::same(theme::RADIUS_CONTROL))
        .inner_margin(egui::Margin::same(theme::sp::MD + 2.0));
    let inner = frame.show(ui, |ui| {
        // Columns hand us a justified layout, which stretches wrapped text word by word; a plain
        // left-aligned layout keeps normal word spacing.
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(theme::semibold(title, theme::ty::BODY, p.text));
                if selected {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(theme::body("Active", theme::ty::CAPTION, p.signal));
                    });
                }
            });
            ui.add_space(theme::sp::XS);
            ui.label(theme::body(desc, theme::ty::SMALL, p.text2));
            ui.add_space(theme::sp::SM);
            ui.label(theme::body(footer, theme::ty::CAPTION, p.text3));
        });
    });
    let resp = ui.interact(inner.response.rect, id, Sense::click());
    ui.ctx().data_mut(|d| d.insert_temp(id, resp.hovered()));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// A settings line with a switch on the right.
fn switch_row(ui: &mut egui::Ui, p: &ThemePalette, id_salt: &str, title: &str, subtitle: &str, value: &mut bool) -> bool {
    let mut changed = false;
    widgets::setting_row(ui, p, title, subtitle, |ui| {
        changed = widgets::toggle(ui, p, id_salt, value).changed();
    });
    changed
}

