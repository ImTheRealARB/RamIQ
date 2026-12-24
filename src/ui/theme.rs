//! The look of RamIQ in one place: colours, type sizes, spacing and fonts.
//!
//! The picture behind it is a memory stick: a green circuit board, matte black chips, gold
//! contacts. That object sits in the middle of the Memory page and keeps its colours in both
//! themes, like a real one would. Everything around it is quiet grey, so colour always means
//! data, a state, or the one main action on the page.
//!
//! Views take colours from [`Palette`] and sizes from [`ty`] and [`sp`] and never write their own.

use std::fs;

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, FontTweak, RichText, Rounding, Stroke, Vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    /// Reads the saved name. "paper" is what older versions called the light theme.
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "light" | "paper" => ThemeMode::Light,
            _ => ThemeMode::Dark,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            ThemeMode::Dark => Palette {
                is_light: false,
                bg: rgb(0x0D, 0x12, 0x10),
                surface: rgb(0x15, 0x1C, 0x19),
                hover: rgb(0x1D, 0x26, 0x22),
                pressed: rgb(0x25, 0x30, 0x2B),
                line: Color32::from_rgba_premultiplied(22, 26, 24, 26),
                text: rgb(0xEC, 0xF1, 0xEE),
                text2: rgb(0xB0, 0xBD, 0xB6),
                text3: rgb(0x84, 0x93, 0x8B),
                signal: rgb(0xE3, 0xB9, 0x5B),
                on_signal: rgb(0x22, 0x18, 0x04),
                good: rgb(0x63, 0xC7, 0x9A),
                warn: rgb(0xF2, 0xA0, 0x54),
                crit: rgb(0xFF, 0x82, 0x6E),
                board: rgb(0x1B, 0x5B, 0x44),
            },
            ThemeMode::Light => Palette {
                is_light: true,
                bg: rgb(0xF4, 0xF6, 0xF4),
                surface: rgb(0xFF, 0xFF, 0xFF),
                hover: rgb(0xE8, 0xEC, 0xE9),
                pressed: rgb(0xDB, 0xE1, 0xDD),
                line: Color32::from_rgba_premultiplied(0, 0, 0, 28),
                text: rgb(0x11, 0x1B, 0x17),
                text2: rgb(0x43, 0x51, 0x4A),
                text3: rgb(0x64, 0x72, 0x6A),
                signal: rgb(0x0B, 0x6B, 0x4F),
                on_signal: rgb(0xFF, 0xFF, 0xFF),
                good: rgb(0x17, 0x78, 0x52),
                warn: rgb(0xA3, 0x56, 0x0A),
                crit: rgb(0xBE, 0x35, 0x22),
                board: rgb(0x1F, 0x6A, 0x50),
            },
        }
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Every colour the window may use, except for the parts of the stick below.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub is_light: bool,
    pub bg: Color32,
    /// Panels, fields, menus and messages.
    pub surface: Color32,
    pub hover: Color32,
    /// Held down, selected, and the empty part of bars and switches.
    pub pressed: Color32,
    pub line: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub text3: Color32,
    /// The accent: gold in the dark theme, board green in the light one.
    pub signal: Color32,
    pub on_signal: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub crit: Color32,
    /// The green of the memory stick.
    pub board: Color32,
}

/// Materials of the memory stick. The same in both themes.
pub mod stick {
    use super::{rgb, Color32};
    pub const CHIP: Color32 = rgb(0x17, 0x1A, 0x1C);
    pub const CHIP_TEXT: Color32 = rgb(0xF4, 0xF6, 0xF5);
    pub const CHIP_TEXT2: Color32 = rgb(0xBC, 0xC4, 0xC0);
    /// Chips that are not an app: Windows, drivers, compressed memory.
    pub const PACKAGE: Color32 = rgb(0x33, 0x40, 0x3B);
    pub const GOLD: Color32 = rgb(0xEB, 0xC2, 0x66);
    pub const GOLD_DULL: Color32 = rgb(0x5E, 0x5A, 0x3A);
    /// The white print on the board.
    pub const PRINT: Color32 = rgb(0xDC, 0xEE, 0xE5);
}

pub fn with_alpha(c: Color32, a: u8) -> Color32 {
    c.gamma_multiply(a as f32 / 255.0)
}

/// Blend between two opaque colours (`t` from 0 to 1).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()), ch(a.a(), b.a()))
}

/// Text sizes in points. Nothing in between.
pub mod ty {
    pub const DISPLAY: f32 = 60.0;
    pub const FIGURE: f32 = 26.0;
    pub const TITLE: f32 = 19.0;
    pub const HEADING: f32 = 15.0;
    pub const BODY: f32 = 13.5;
    pub const SMALL: f32 = 12.5;
}

/// Spacing on a 4 px grid.
pub mod sp {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 32.0;
}

pub const RADIUS: f32 = 5.0;

const DIN: &str = "din";
const STRONG: &str = "strong";

/// Loads three fonts that come with every Windows 10 and 11: Bahnschrift (Microsoft's cut of the
/// DIN lettering used on machines and road signs) for figures and headings, Segoe UI for text,
/// Cascadia Mono for paths. egui's own fonts stay behind them for characters they lack.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut load = |name: &str, files: &[&str]| -> bool {
        let bytes = files.iter().find_map(|f| fs::read(format!(r"C:\Windows\Fonts\{f}")).ok());
        let found = bytes.is_some();
        if let Some(bytes) = bytes {
            // Bahnschrift sits high in its line. This puts its capitals level with Segoe UI's.
            let y_offset_factor = if name == DIN { 0.11 } else { 0.0 };
            let tweak = FontTweak { y_offset_factor, ..Default::default() };
            fonts.font_data.insert(name.into(), FontData::from_owned(bytes).tweak(tweak));
        }
        found
    };
    let ui = load("ui", &["segoeui.ttf"]);
    let strong = load(STRONG, &["seguisb.ttf"]);
    let din = load(DIN, &["bahnschrift.ttf"]);
    let mono = load("mono", &["CascadiaMono.ttf", "consola.ttf"]);
    debug_assert!(ui && strong && din && mono, "a Windows system font is missing");

    let mut text = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if ui {
        text.insert(0, "ui".into());
    }
    let chain = |first: &str, found: bool| -> Vec<String> {
        found.then(|| first.to_string()).into_iter().chain(text.iter().cloned()).collect()
    };
    fonts.families.insert(FontFamily::Name(STRONG.into()), chain(STRONG, strong));
    fonts.families.insert(FontFamily::Name(DIN.into()), chain(DIN, din));
    if mono {
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "mono".into());
    }
    fonts.families.insert(FontFamily::Proportional, text);
    ctx.set_fonts(fonts);
}

pub fn text_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn strong_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(STRONG.into()))
}

pub fn din_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(DIN.into()))
}

/// Running text.
pub fn text(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(text_font(size)).color(color)
}

/// Emphasised text: names in lists, button labels.
pub fn strong(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(strong_font(size)).color(color)
}

/// Headings and single figures. Its digits differ in width, so a column of numbers uses
/// [`text_font`], whose digits line up (`digits_line_up` checks it).
pub fn din(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(din_font(size)).color(color)
}

/// File paths.
pub fn mono(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(FontId::new(size, FontFamily::Monospace)).color(color)
}

/// Dresses egui's own widgets (text fields, scroll bars, tooltips, menus) in our colours.
pub fn apply(ctx: &egui::Context, p: &Palette) {
    let mut v = if p.is_light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0_f32, p.line);
    v.window_rounding = Rounding::same(RADIUS);
    v.menu_rounding = Rounding::same(RADIUS);
    v.window_shadow = shadow(p);
    v.popup_shadow = v.window_shadow;
    v.extreme_bg_color = p.surface;
    v.faint_bg_color = p.hover;
    v.override_text_color = Some(p.text);
    for (w, fill, stroke) in [
        (&mut v.widgets.noninteractive, p.bg, p.line),
        (&mut v.widgets.inactive, p.pressed, p.line),
        (&mut v.widgets.hovered, p.pressed, p.text3),
        (&mut v.widgets.active, p.pressed, p.signal),
        (&mut v.widgets.open, p.hover, p.line),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0_f32, stroke);
        w.fg_stroke = Stroke::new(1.0_f32, p.text);
        w.rounding = Rounding::same(RADIUS);
        w.expansion = 0.0;
    }
    v.selection.bg_fill = with_alpha(p.signal, 80);
    v.selection.stroke = Stroke::new(1.5_f32, p.signal);
    v.hyperlink_color = p.signal;
    ctx.set_visuals(v);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::splat(sp::SM);
    style.spacing.interact_size.y = 28.0;
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    style.spacing.scroll.bar_width = 7.0;
    style.spacing.scroll.floating_allocated_width = 0.0;
    style.spacing.tooltip_width = 320.0;
    style.interaction.tooltip_delay = 0.3;
    style.interaction.selectable_labels = false; // this is an app, not a page of text
    style.text_styles.insert(egui::TextStyle::Body, text_font(ty::BODY));
    style.text_styles.insert(egui::TextStyle::Button, text_font(ty::BODY));
    style.text_styles.insert(egui::TextStyle::Small, text_font(ty::SMALL));
    style.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(ty::SMALL));
    ctx.set_style(style);
}

pub fn shadow(p: &Palette) -> egui::Shadow {
    egui::Shadow {
        offset: Vec2::new(0.0, 6.0),
        blur: 20.0,
        spread: 0.0,
        color: with_alpha(Color32::BLACK, if p.is_light { 34 } else { 120 }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [ThemeMode; 2] = [ThemeMode::Dark, ThemeMode::Light];

    #[test]
    fn saved_theme_names_from_every_version_load() {
        assert_eq!(ThemeMode::from_key("light"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_key("paper"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_key("twilight"), ThemeMode::Dark);
    }

    /// Contrast as defined by WCAG 2.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |c: Color32| {
            let ch = |v: u8| {
                let s = v as f32 / 255.0;
                if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
        };
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn every_text_colour_is_readable_on_every_ground() {
        for mode in BOTH {
            let p = mode.palette();
            for ground in [p.bg, p.surface, p.hover] {
                assert!(contrast(p.text, ground) >= 10.0, "{mode:?} text");
                for (name, c) in [("text2", p.text2), ("text3", p.text3), ("good", p.good), ("warn", p.warn), ("crit", p.crit)] {
                    assert!(contrast(c, ground) >= 4.1, "{mode:?} {name}: {}", contrast(c, ground));
                }
            }
            assert!(contrast(p.on_signal, p.signal) >= 4.5, "{mode:?} main button");
            assert!(contrast(p.signal, p.bg) >= 3.0, "{mode:?} accent");
            assert!(contrast(stick::PRINT, p.board) >= 4.5, "{mode:?} print on the board");
        }
        assert!(contrast(stick::CHIP_TEXT2, stick::PACKAGE) >= 4.5);
    }

    #[test]
    fn digits_line_up() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |ctx| {
            let font = text_font(ty::BODY);
            let widths: Vec<f32> = ('0'..='9').map(|d| ctx.fonts(|f| f.glyph_width(&font, d))).collect();
            assert!(widths.iter().all(|w| (w - widths[0]).abs() < 0.01), "{widths:?}");
        });
    }
}
