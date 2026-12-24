//! Small line icons drawn in code.
//!
//! No image files means nothing to load or lose with a single `ramiq.exe`, sharp edges at every
//! Windows scaling, and icons that follow the theme by themselves.

use std::f32::consts::PI;

use eframe::egui::{self, Color32, Pos2, Rect, Rounding, Stroke, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Sparkles,
    Search,
    Minimize,
    Maximize,
    Restore,
    Close,
    Check,
    Alert,
    Lock,
    Power,
    Sun,
    Moon,
    Leaf,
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
        Icon::Search => {
            let lens_c = c + Vec2::new(-s * 0.16, -s * 0.16);
            painter.circle_stroke(lens_c, s * 0.56, stroke);
            painter.line_segment(
                [lens_c + Vec2::new(s * 0.40, s * 0.40), c + Vec2::new(s * 0.78, s * 0.78)],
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
        Icon::Restore => {
            // Two overlapping windows: the front one whole, the back one as a corner.
            let front = Rect::from_min_size(c + Vec2::new(-s * 0.68, -s * 0.32), Vec2::splat(s));
            painter.rect_stroke(front, Rounding::same(1.5), stroke);
            let (left, top) = (c.x - s * 0.34, c.y - s * 0.68);
            let (right, bottom) = (c.x + s * 0.68, c.y + s * 0.34);
            let back = vec![
                Pos2::new(left, top + s * 0.18),
                Pos2::new(left, top),
                Pos2::new(right, top),
                Pos2::new(right, bottom),
                Pos2::new(right - s * 0.18, bottom),
            ];
            painter.add(egui::Shape::line(back, stroke));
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
