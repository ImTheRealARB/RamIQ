//! History: every change RamIQ made, newest first, each with its own Undo.

use chrono::{DateTime, Local};
use eframe::egui::{self, Align, Layout, Ui, Vec2};

use crate::undo::{UndoAction, UndoEntry};

use super::super::theme::{self, sp, ty, Palette};
use super::super::widgets::{self, Button};
use super::super::App;

pub fn render(app: &mut App, ui: &mut Ui, p: &Palette) {
    let Some(scan) = app.scan.clone() else {
        return widgets::loading(ui, p, "Reading history");
    };
    if scan.history.is_empty() {
        ui.label(theme::din("No changes yet", ty::TITLE, p.text));
        ui.label(theme::text(
            "RamIQ changes nothing by itself in Windows. What you switch on the Startup and System pages appears here, and can be undone here.",
            ty::BODY,
            p.text2,
        ));
        return;
    }
    let ctx = ui.ctx().clone();
    let idle = app.busy.is_none();
    let open = scan.history.iter().filter(|e| !e.reverted).count();
    let mut target = None;
    ui.horizontal(|ui| {
        let text = match open {
            0 => "Everything has been undone".to_string(),
            1 => "1 change in effect".to_string(),
            n => format!("{n} changes in effect"),
        };
        ui.label(theme::din(text, ty::TITLE, p.text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if open > 1 && widgets::confirm_button(ui, p, "undo-all", Button::new("Undo all").enabled(idle), "Really undo all?") {
                target = Some("all".to_string());
            }
        });
    });
    let mut day = String::new();
    for e in scan.history.iter().rev() {
        let (date, time) = local_time(&e.timestamp_utc);
        if date != day {
            ui.add_space(sp::LG);
            ui.label(theme::din(&date, ty::HEADING, p.text2));
            widgets::line(ui, p);
            day = date;
        }
        if entry(ui, p, e, &time, idle) {
            target = Some(e.id.to_string());
        }
    }
    if let Some(target) = target {
        app.undo(&ctx, target);
    }
}

/// Draws one change. True when its Undo was clicked.
fn entry(ui: &mut Ui, p: &Palette, e: &UndoEntry, time: &str, idle: bool) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.set_min_height(38.0);
        ui.allocate_ui_with_layout(Vec2::new(52.0, 38.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(52.0);
            ui.label(theme::din(time, ty::BODY, p.text3));
        });
        let text_w = (ui.available_width() - 190.0).max(160.0);
        ui.allocate_ui_with_layout(Vec2::new(text_w, 38.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(text_w);
            let color = if e.reverted { p.text3 } else { p.text };
            // The journal marks names with backticks, which only help in a log file.
            ui.add(egui::Label::new(theme::text(e.description.replace('`', ""), ty::BODY, color)).wrap());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if e.reverted {
                ui.label(theme::text("Undone", ty::SMALL, p.text3));
            } else {
                clicked = Button::new("Undo").enabled(idle).show(ui, p).clicked();
            }
            if needs_restart(&e.action) && !e.reverted {
                ui.label(theme::text("after a restart", ty::SMALL, p.text3));
            }
        });
    });
    clicked
}

/// Changes Windows only picks up when it starts.
fn needs_restart(action: &UndoAction) -> bool {
    matches!(action, UndoAction::PagefileConfig { .. } | UndoAction::MemoryMgmtDword { .. })
}

/// Day and time in the user's time zone. A time that cannot be read is shown as it is.
fn local_time(rfc3339: &str) -> (String, String) {
    match DateTime::parse_from_rfc3339(rfc3339) {
        Ok(t) => {
            let t = t.with_timezone(&Local);
            (t.format("%-d %B %Y").to_string(), t.format("%H:%M").to_string())
        }
        Err(_) => (rfc3339.to_string(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_split_into_day_and_minute() {
        let (day, time) = local_time("2026-12-07T18:41:07.123456+00:00");
        assert!(day.ends_with("December 2026"), "{day}");
        assert_eq!(time.len(), 5, "{time}");
        assert_eq!(local_time("garbage").0, "garbage");
    }
}
