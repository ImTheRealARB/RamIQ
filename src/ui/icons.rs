//! Crisp monochrome vector icons painted directly with `egui::Painter`.
//!
//! Why paint icons in code instead of bundling PNGs or emojis:
//! 1. Zero asset files to load or lose when sharing a single `ramiq.exe`.
//! 2. Scales cleanly on every Windows DPI setting (100%, 125%, 150%, 200%).
//! 3. Adapts automatically to both `Dark` and `Paper` themes.

use std::f32::consts::PI;

use eframe::egui::{self, Color32, Pos2, Rect, Rounding, Stroke, Vec2};

/// Minimal geometric icons used across the sidebar, top bar, and action cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Home,
    Startup,
    Services,
    AutoPilot,
    Tuning,
    History,
    Sparkles,
    Refresh,
    Shield,
    Search,
    Help,
    SidebarToggle,
    Minimize,
    Maximize,
    Close,
    Check,
    Alert,
    Lock,
    ChevronDown,
    ChevronRight,
    Tray,
    Power,
    Sun,
    Moon,
    Leaf,
    HardDrive,
}

/// Paints `icon` centered inside `rect` using `color` and `stroke_width`.
pub fn paint_icon(
    painter: &egui::Painter,
    rect: Rect,
    icon: Icon,
    color: Color32,
    stroke_width: f32,
) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.42;
    let stroke = Stroke::new(stroke_width, color);

    match icon {
        Icon::Home => {
            paint_arc(
                painter,
                c + Vec2::new(0.0, s * 0.12),
                s * 0.88,
                PI * 0.85,
                PI * 2.15,
                stroke,
                16,
            );
            painter.line_segment(
                [c + Vec2::new(0.0, s * 0.16), c + Vec2::new(s * 0.42, -s * 0.28)],
                stroke,
            );
            painter.circle_filled(c + Vec2::new(0.0, s * 0.16), stroke_width * 1.1, color);
        }
        Icon::Startup => {
            let top = c + Vec2::new(0.0, -s * 0.85);
            let bot = c + Vec2::new(0.0, s * 0.55);
            painter.line_segment([top, bot], stroke);
            painter.line_segment([top, top + Vec2::new(-s * 0.48, s * 0.48)], stroke);
            painter.line_segment([top, top + Vec2::new(s * 0.48, s * 0.48)], stroke);
            painter.line_segment(
                [c + Vec2::new(-s * 0.65, s * 0.85), c + Vec2::new(s * 0.65, s * 0.85)],
                stroke,
            );
        }
        Icon::Services => {
            for row in [-0.55_f32, 0.0, 0.55] {
                let y = c.y + row * s;
                painter.circle_filled(Pos2::new(c.x - s * 0.72, y), stroke_width * 0.9, color);
                painter.line_segment(
                    [Pos2::new(c.x - s * 0.3, y), Pos2::new(c.x + s * 0.82, y)],
                    stroke,
                );
            }
        }
        Icon::AutoPilot => {
            let pts = vec![
                c + Vec2::new(0.0, -s * 0.92),
                c + Vec2::new(s * 0.76, -s * 0.58),
                c + Vec2::new(s * 0.68, s * 0.22),
                c + Vec2::new(0.0, s * 0.92),
                c + Vec2::new(-s * 0.68, s * 0.22),
                c + Vec2::new(-s * 0.76, -s * 0.58),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.line_segment(
                [c + Vec2::new(-s * 0.28, s * 0.02), c + Vec2::new(-s * 0.04, s * 0.26)],
                stroke,
            );
            painter.line_segment(
                [c + Vec2::new(-s * 0.04, s * 0.26), c + Vec2::new(s * 0.34, -s * 0.22)],
                stroke,
            );
        }
        Icon::Tuning => {
            let y1 = c.y - s * 0.42;
            let y2 = c.y + s * 0.42;
            painter.line_segment([Pos2::new(c.x - s * 0.85, y1), Pos2::new(c.x + s * 0.85, y1)], stroke);
            painter.line_segment([Pos2::new(c.x - s * 0.85, y2), Pos2::new(c.x + s * 0.85, y2)], stroke);
            painter.circle_filled(Pos2::new(c.x - s * 0.25, y1), s * 0.24, color);
            painter.circle_filled(Pos2::new(c.x + s * 0.30, y2), s * 0.24, color);
        }
        Icon::History => {
            paint_arc(painter, c, s * 0.82, -PI * 0.75, PI * 0.85, stroke, 18);
            let arrow_tip = c + Vec2::new(-s * 0.58, -s * 0.58);
            painter.line_segment([arrow_tip, arrow_tip + Vec2::new(s * 0.42, 0.0)], stroke);
            painter.line_segment([arrow_tip, arrow_tip + Vec2::new(0.0, s * 0.42)], stroke);
            painter.line_segment([c, c + Vec2::new(0.0, -s * 0.42)], stroke);
            painter.line_segment([c, c + Vec2::new(s * 0.32, s * 0.16)], stroke);
        }
        Icon::Sparkles => {
            let sc = c + Vec2::new(-s * 0.1, s * 0.06);
            let r = s * 0.76;
            let inner = s * 0.20;
            let pts = vec![
                sc + Vec2::new(0.0, -r),
                sc + Vec2::new(inner, -inner),
                sc + Vec2::new(r, 0.0),
                sc + Vec2::new(inner, inner),
                sc + Vec2::new(0.0, r),
                sc + Vec2::new(-inner, inner),
                sc + Vec2::new(-r, 0.0),
                sc + Vec2::new(-inner, -inner),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
            let dot = c + Vec2::new(s * 0.62, -s * 0.62);
            painter.line_segment([dot + Vec2::new(-s * 0.22, 0.0), dot + Vec2::new(s * 0.22, 0.0)], stroke);
            painter.line_segment([dot + Vec2::new(0.0, -s * 0.22), dot + Vec2::new(0.0, s * 0.22)], stroke);
        }
        Icon::Refresh => {
            paint_arc(painter, c, s * 0.78, -PI * 0.45, PI * 1.1, stroke, 18);
            let tip = c + Vec2::new(s * 0.55, -s * 0.55);
            painter.line_segment([tip, tip + Vec2::new(-s * 0.42, -s * 0.05)], stroke);
            painter.line_segment([tip, tip + Vec2::new(s * 0.05, s * 0.42)], stroke);
        }
        Icon::Shield => {
            let pts = vec![
                c + Vec2::new(0.0, -s * 0.92),
                c + Vec2::new(s * 0.76, -s * 0.58),
                c + Vec2::new(s * 0.68, s * 0.22),
                c + Vec2::new(0.0, s * 0.92),
                c + Vec2::new(-s * 0.68, s * 0.22),
                c + Vec2::new(-s * 0.76, -s * 0.58),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Search => {
            let lens_c = c + Vec2::new(-s * 0.16, -s * 0.16);
            painter.circle_stroke(lens_c, s * 0.56, stroke);
            painter.line_segment(
                [lens_c + Vec2::new(s * 0.40, s * 0.40), c + Vec2::new(s * 0.78, s * 0.78)],
                stroke,
            );
        }
        Icon::Help => {
            painter.circle_stroke(c, s * 0.88, stroke);
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                "?",
                egui::FontId::proportional(s * 1.45),
                color,
            );
        }
        Icon::SidebarToggle => {
            let box_rect = Rect::from_center_size(c, Vec2::new(s * 1.85, s * 1.48));
            painter.rect_stroke(box_rect, Rounding::same(2.5), stroke);
            let div_x = box_rect.left() + box_rect.width() * 0.34;
            painter.line_segment(
                [Pos2::new(div_x, box_rect.top()), Pos2::new(div_x, box_rect.bottom())],
                stroke,
            );
        }
        Icon::Minimize => {
            painter.line_segment(
                [c + Vec2::new(-s * 0.65, 0.0), c + Vec2::new(s * 0.65, 0.0)],
                stroke,
            );
        }
        Icon::Maximize => {
            let box_rect = Rect::from_center_size(c, Vec2::splat(s * 1.25));
            painter.rect_stroke(box_rect, Rounding::same(2.0), stroke);
        }
        Icon::Close => {
            let d = s * 0.62;
            painter.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], stroke);
            painter.line_segment([c + Vec2::new(d, -d), c + Vec2::new(-d, d)], stroke);
        }
        Icon::Check => {
            painter.line_segment(
                [c + Vec2::new(-s * 0.65, s * 0.04), c + Vec2::new(-s * 0.14, s * 0.54)],
                stroke,
            );
            painter.line_segment(
                [c + Vec2::new(-s * 0.14, s * 0.54), c + Vec2::new(s * 0.70, -s * 0.48)],
                stroke,
            );
        }
        Icon::Alert => {
            let pts = vec![
                c + Vec2::new(0.0, -s * 0.86),
                c + Vec2::new(s * 0.86, s * 0.72),
                c + Vec2::new(-s * 0.86, s * 0.72),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.line_segment([c + Vec2::new(0.0, -s * 0.25), c + Vec2::new(0.0, s * 0.22)], stroke);
            painter.circle_filled(c + Vec2::new(0.0, s * 0.46), stroke_width * 0.9, color);
        }
        Icon::Lock => {
            let body = Rect::from_center_size(
                c + Vec2::new(0.0, s * 0.24),
                Vec2::new(s * 1.24, s * 0.94),
            );
            painter.rect_stroke(body, Rounding::same(2.0), stroke);
            paint_arc(
                painter,
                c + Vec2::new(0.0, -s * 0.24),
                s * 0.40,
                PI,
                PI * 2.0,
                stroke,
                10,
            );
        }
        Icon::ChevronDown => {
            painter.line_segment(
                [c + Vec2::new(-s * 0.52, -s * 0.24), c + Vec2::new(0.0, s * 0.30)],
                stroke,
            );
            painter.line_segment(
                [c + Vec2::new(0.0, s * 0.30), c + Vec2::new(s * 0.52, -s * 0.24)],
                stroke,
            );
        }
        Icon::ChevronRight => {
            painter.line_segment(
                [c + Vec2::new(-s * 0.24, -s * 0.52), c + Vec2::new(s * 0.30, 0.0)],
                stroke,
            );
            painter.line_segment(
                [c + Vec2::new(s * 0.30, 0.0), c + Vec2::new(-s * 0.24, s * 0.52)],
                stroke,
            );
        }
        Icon::Tray => {
            let tray = vec![
                c + Vec2::new(-s * 0.8, s * 0.24),
                c + Vec2::new(-s * 0.8, s * 0.78),
                c + Vec2::new(s * 0.8, s * 0.78),
                c + Vec2::new(s * 0.8, s * 0.24),
            ];
            painter.add(egui::Shape::line(tray, stroke));
            painter.line_segment([c + Vec2::new(0.0, -s * 0.78), c + Vec2::new(0.0, s * 0.34)], stroke);
            painter.line_segment(
                [c + Vec2::new(0.0, s * 0.34), c + Vec2::new(-s * 0.38, -s * 0.04)],
                stroke,
            );
            painter.line_segment(
                [c + Vec2::new(0.0, s * 0.34), c + Vec2::new(s * 0.38, -s * 0.04)],
                stroke,
            );
        }
        Icon::Power => {
            paint_arc(painter, c, s * 0.78, -PI * 0.28, PI * 1.28, stroke, 16);
            painter.line_segment([c + Vec2::new(0.0, -s * 0.88), c + Vec2::new(0.0, -s * 0.12)], stroke);
        }
        Icon::Sun => {
            painter.circle_stroke(c, s * 0.42, stroke);
            for i in 0..8 {
                let a = (i as f32) * (PI * 0.25);
                let dir = Vec2::new(a.cos(), a.sin());
                painter.line_segment([c + dir * (s * 0.62), c + dir * (s * 0.88)], stroke);
            }
        }
        Icon::Moon => {
            paint_arc(painter, c, s * 0.78, PI * 0.25, PI * 1.65, stroke, 16);
            paint_arc(
                painter,
                c + Vec2::new(s * 0.32, -s * 0.28),
                s * 0.62,
                PI * 0.55,
                PI * 1.45,
                stroke,
                12,
            );
        }
        Icon::Leaf => {
            // Simple organic Eco leaf + midrib vein
            let pts = vec![
                c + Vec2::new(-s * 0.68, s * 0.68),
                c + Vec2::new(-s * 0.62, -s * 0.22),
                c + Vec2::new(0.0, -s * 0.78),
                c + Vec2::new(s * 0.74, -s * 0.74),
                c + Vec2::new(s * 0.68, s * 0.14),
                c + Vec2::new(0.0, s * 0.64),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.line_segment(
                [c + Vec2::new(-s * 0.74, s * 0.74), c + Vec2::new(s * 0.36, -s * 0.36)],
                stroke,
            );
        }
        Icon::HardDrive => {
            let box_r = Rect::from_center_size(c, Vec2::new(s * 1.72, s * 1.18));
            painter.rect_stroke(box_r, Rounding::same(2.5), stroke);
            let div_y = box_r.top() + box_r.height() * 0.54;
            painter.line_segment(
                [Pos2::new(box_r.left(), div_y), Pos2::new(box_r.right(), div_y)],
                stroke,
            );
            painter.circle_filled(
                Pos2::new(box_r.right() - s * 0.32, (div_y + box_r.bottom()) * 0.5),
                stroke_width * 0.9,
                color,
            );
        }
    }
}

/// Samples a circular arc from `start_angle` to `end_angle` (radians) into a smooth polyline.
fn paint_arc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    stroke: Stroke,
    steps: usize,
) {
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let angle = start_angle + (end_angle - start_angle) * t;
        pts.push(Pos2::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        ));
    }
    painter.add(egui::Shape::line(pts, stroke));
}
