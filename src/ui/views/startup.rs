//! Apps at Boot view: manages both classic desktop startup entries and Microsoft Store (UWP) apps.

use eframe::egui::{self, Align, Layout, Sense, Vec2};

use crate::format;
use crate::startup::{self, StartupItem};

use super::super::icons::{self, Icon};
use super::super::theme::{self, sp, ty, ThemePalette};
use super::super::widgets;
use super::super::{RamIQApp, StartupFilter};

pub(crate) fn render(app: &mut RamIQApp, ui: &mut egui::Ui, p: &ThemePalette) {
    let enabled_count = app.startup_items.iter().filter(|i| i.enabled).count();
    let store_count = app
        .startup_items
        .iter()
        .filter(|i| i.source_label == "Microsoft Store App")
        .count();
    let total_count = app.startup_items.len();

    widgets::page_header(ui, p, "Startup apps", |ui| {
            if widgets::button(ui, p, Some(Icon::Refresh), "Refresh", 32.0).clicked()
            {
                app.spawn_full_scan(true);
            }
        },
    );

    ui.label(theme::body(
        "Turning an app off only stops it starting at sign-in. Nothing is uninstalled, and Task Manager shows the same state.",
        theme::ty::SMALL,
        p.text3,
    ));
    ui.add_space(theme::sp::LG);

    // Search + Filter Chips
    ui.horizontal_wrapped(|ui| {
        widgets::search_input(
            ui,
            p,
            &mut app.startup_search,
            "Filter apps",
            250.0,
        );
        ui.add_space(6.0);
        if widgets::chip(
            ui,
            p,
            &format!("All ({total_count})"),
            app.startup_filter == StartupFilter::All,
        )
        .clicked()
        {
            app.startup_filter = StartupFilter::All;
        }
        if widgets::chip(
            ui,
            p,
            &format!("On ({enabled_count})"),
            app.startup_filter == StartupFilter::AutoStarting,
        )
        .clicked()
        {
            app.startup_filter = StartupFilter::AutoStarting;
        }
        if widgets::chip(
            ui,
            p,
            &format!("Store ({store_count})"),
            app.startup_filter == StartupFilter::StoreApps,
        )
        .clicked()
        {
            app.startup_filter = StartupFilter::StoreApps;
        }
    });

    ui.add_space(12.0);

    let q = app.startup_search.trim().to_ascii_lowercase();
    let items_snapshot = app.startup_items.clone();
    let mut toggle_action: Option<(StartupItem, bool)> = None;

    ui.vertical(|ui| {
        let mut shown = 0usize;
        for (idx, item) in items_snapshot.into_iter().enumerate() {
            match app.startup_filter {
                StartupFilter::All => {}
                StartupFilter::AutoStarting if !item.enabled => continue,
                StartupFilter::StoreApps if item.source_label != "Microsoft Store App" => continue,
                _ => {}
            }
            if !q.is_empty()
                && !item.name.to_ascii_lowercase().contains(&q)
                && !item.command.to_ascii_lowercase().contains(&q)
            {
                continue;
            }

            if shown > 0 {
                widgets::hairline(ui, p);
            }
            shown += 1;

            // Where the entry lives, in words a person would use. Plain text, not a coloured
            // badge: colour is reserved for data and the one primary action.
            let scope = scope_label(&item.source_label);
            let name_col = if item.enabled { p.text } else { p.text2 };

            ui.horizontal(|ui| {
                ui.set_min_height(44.0);

                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 120.0).max(180.0));
                    ui.label(theme::semibold(format::truncate(&display_name(&item), 40), ty::BODY, name_col));
                    ui.label(theme::body(
                        format!("{scope} \u{00B7} {}", format::truncate(&item.command, 72)),
                        ty::CAPTION,
                        p.text3,
                    ))
                    .on_hover_text(&item.command);
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if item.protected {
                        ui.label(theme::body("Protected", ty::SMALL, p.text3));
                        let (lr, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                        icons::paint_icon(ui.painter(), lr, Icon::Lock, p.text3, 1.3);
                    } else {
                        let mut val = item.enabled;
                        let tip = if item.enabled {
                            "Starts at sign-in. Click to turn off."
                        } else {
                            "Off. Click to start it at sign-in."
                        };
                        if widgets::toggle(ui, p, ("startup_toggle", idx, &item.name), &mut val)
                            .on_hover_text(tip)
                            .changed()
                        {
                            toggle_action = Some((item, val));
                        }
                    }
                });
            });
        }

        if shown == 0 {
            ui.add_space(sp::XL);
            ui.label(theme::body("No startup apps match this filter.", ty::BODY, p.text3));
        }
    });

    if let Some((item, enable)) = toggle_action {
        app.spawn_bg_action("Updating startup...", true, false, move || {
            startup::toggle_startup_item(&item, enable)
        });
    }
}

/// Human words for where a startup entry is registered.
fn scope_label(source_label: &str) -> &'static str {
    if source_label == "Microsoft Store App" {
        "Store app"
    } else if source_label.contains("HKCU") {
        "This user"
    } else if source_label.contains("HKLM") {
        "All users"
    } else {
        "Startup folder"
    }
}

/// Store packages sometimes register a startup task whose display name is just "App".
/// When the name says nothing, fall back to the package name ("LocalSend.App_jmy6..." becomes
/// "LocalSend"), so the row names something a person recognises.
fn display_name(item: &StartupItem) -> String {
    let generic = matches!(item.name.trim().to_ascii_lowercase().as_str(), "app" | "application" | "");
    if !generic {
        return item.name.clone();
    }
    item.command
        .split(['.', '_', ' '])
        .find(|part| !part.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| item.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, command: &str) -> StartupItem {
        StartupItem {
            name: name.into(),
            command: command.into(),
            scope: "HKCU".into(),
            source_label: "Microsoft Store App".into(),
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
        assert_eq!(scope_label("Microsoft Store App"), "Store app");
        assert_eq!(scope_label("HKCU-Run"), "This user");
        assert_eq!(scope_label("HKLM-Run"), "All users");
        assert_eq!(scope_label("UserStartupFolder"), "Startup folder");
    }
}
