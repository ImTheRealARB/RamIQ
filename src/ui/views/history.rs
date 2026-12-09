//! History view: every change RamIQ made, newest first, each with its own Undo.
//! Backed by the journal at `%LOCALAPPDATA%\ramiq\history.json`.

use chrono::{DateTime, Local};
use eframe::egui::{self, Align, Layout};

use crate::undo;

use super::super::theme::{self, sp, ty, ThemePalette};
use super::super::widgets;
use super::super::RamIQApp;

pub(crate) fn render(app: &mut RamIQApp, ui: &mut egui::Ui, p: &ThemePalette) {
    let mut undo_target: Option<String> = None;
    let active = app.undo_entries.iter().filter(|e| !e.reverted).count();

    // "Undo all" reverts many system changes at once, so it takes two clicks: the first arms it
    // (the label changes to ask for confirmation), the second runs it. The armed flag lives in
    // egui's temporary memory, so leaving the page disarms it.
    let arm_id = egui::Id::new("history_undo_all_armed");
    let armed = ui.data(|d| d.get_temp::<bool>(arm_id).unwrap_or(false));

    widgets::page_header(ui, p, "History", |ui| {
        if active == 0 {
            return;
        }
        let label = if armed { "Confirm: undo all" } else { "Undo all" };
        if widgets::button(ui, p, None, label, 32.0).clicked() {
            if armed {
                undo_target = Some("all".to_string());
                ui.data_mut(|d| d.remove::<bool>(arm_id));
            } else {
                ui.data_mut(|d| d.insert_temp(arm_id, true));
            }
        }
        ui.add_space(sp::SM);
        if widgets::button(ui, p, None, "Undo last", 32.0).clicked() {
            undo_target = Some("last".to_string());
        }
    });

    let entries = app.undo_entries.clone();
    if entries.is_empty() {
        ui.add_space(sp::XL);
        ui.label(theme::semibold("No changes yet", ty::HEADING, p.text));
        ui.add_space(sp::XS);
        ui.label(theme::body(
            "RamIQ changes nothing until you flip a switch or press a button. Every change lands here with its own Undo.",
            ty::SMALL,
            p.text3,
        ));
    } else {
        for (shown, entry) in entries.iter().rev().enumerate() {
            if shown > 0 {
                widgets::hairline(ui, p);
            }
            let text_col = if entry.reverted { p.text3 } else { p.text };
            ui.horizontal(|ui| {
                ui.set_min_height(44.0);
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 120.0).max(180.0));
                    ui.label(theme::body(plain_description(&entry.description), ty::BODY, text_col));
                    ui.label(theme::body(
                        format!("#{} \u{00B7} {}", entry.id, local_time(&entry.timestamp_utc)),
                        ty::CAPTION,
                        p.text3,
                    ));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if entry.reverted {
                        ui.label(theme::body("Undone", ty::SMALL, p.text3));
                    } else if widgets::button(ui, p, None, "Undo", 28.0).clicked() {
                        undo_target = Some(entry.id.to_string());
                    }
                });
            });
        }
    }

    if let Some(target) = undo_target {
        app.spawn_bg_action("Undoing...", true, false, move || undo::revert(&target));
    }
}

/// Journal descriptions wrap identifiers in backticks for logs; on screen they are just noise.
fn plain_description(desc: &str) -> String {
    desc.replace('`', "")
}

/// RFC 3339 UTC timestamp from the journal, shown in the user's own time zone.
/// An unparseable timestamp is shown raw rather than hidden, so nothing is silently lost.
fn local_time(rfc3339: &str) -> String {
    match DateTime::parse_from_rfc3339(rfc3339) {
        Ok(t) => t.with_timezone(&Local).format("%-d %b %Y, %H:%M").to_string(),
        Err(_) => rfc3339.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_drop_log_backticks() {
        assert_eq!(
            plain_description("Set service `Everything` (Everything) from Automatic to Manual"),
            "Set service Everything (Everything) from Automatic to Manual"
        );
    }

    #[test]
    fn timestamps_render_without_fractional_seconds() {
        let shown = local_time("2026-12-07T18:41:07.123456+00:00");
        assert!(shown.contains("2026"), "{shown}");
        assert!(!shown.contains('.'), "{shown}");
        assert_eq!(local_time("garbage"), "garbage");
    }
}
