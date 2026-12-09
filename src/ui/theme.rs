//! Design tokens for RamIQ's "Instrument" look: palette, type scale, spacing, and fonts.
//!
//! The rule of the system: neutral greys carry every piece of chrome, and colour is reserved
//! for data (the memory composition) and the single primary action (the `signal` hue).
//! Every view reads colours from `ThemePalette` and sizes from `ty` / `sp`, so restyling the
//! whole app means editing this one file.

use std::fs;

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, RichText, Rounding, Stroke, Vec2,
};

/// The two themes. `Light` is stored as `"light"`; the old `"paper"` key still maps to it so
/// existing `config.json` files keep working.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    /// Parses a persisted config key. Anything unknown (including legacy `"twilight"`) is Dark.
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "light" | "paper" => ThemeMode::Light,
            _ => ThemeMode::Dark,
        }
    }

    /// Stable identifier saved in `%LOCALAPPDATA%\ramiq\config.json`.
    pub const fn key(self) -> &'static str {
        match self {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }

    /// Resolves the full colour set for this theme.
    pub fn palette(self) -> ThemePalette {
        match self {
            ThemeMode::Dark => ThemePalette {
                is_light: false,
                bg: rgb(0x0F, 0x10, 0x12),
                sidebar: rgb(0x0B, 0x0C, 0x0E),
                surface: rgb(0x17, 0x18, 0x1B),
                hover: rgb(0x1E, 0x20, 0x24),
                selected: rgb(0x22, 0x25, 0x29),
                track: rgb(0x26, 0x28, 0x2D),
                hairline: Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                text: rgb(0xED, 0xEE, 0xF0),
                text2: rgb(0xA3, 0xA7, 0xAE),
                text3: rgb(0x6C, 0x70, 0x78),
                signal: rgb(0x4F, 0xC1, 0xB3),
                on_signal: rgb(0x06, 0x1A, 0x17),
                good: rgb(0x7C, 0xC4, 0x8E),
                warn: rgb(0xE2, 0xA9, 0x57),
                crit: rgb(0xE8, 0x70, 0x5F),
                info: rgb(0x8A, 0xA4, 0xC0),
                compressed: rgb(0x2E, 0x7F, 0x76),
                modified: rgb(0xC9, 0x8E, 0x3E),
                standby: rgb(0x5C, 0x6E, 0x82),
            },
            ThemeMode::Light => ThemePalette {
                is_light: true,
                bg: rgb(0xF7, 0xF7, 0xF5),
                sidebar: rgb(0xEF, 0xEF, 0xEC),
                surface: rgb(0xFF, 0xFF, 0xFF),
                hover: rgb(0xE9, 0xE9, 0xE6),
                selected: rgb(0xE2, 0xE2, 0xDE),
                track: rgb(0xE4, 0xE4, 0xE0),
                hairline: Color32::from_rgba_unmultiplied(0, 0, 0, 22),
                text: rgb(0x16, 0x17, 0x1A),
                text2: rgb(0x5A, 0x5E, 0x66),
                text3: rgb(0x8A, 0x8E, 0x95),
                signal: rgb(0x0E, 0x7C, 0x70),
                on_signal: rgb(0xFF, 0xFF, 0xFF),
                good: rgb(0x2F, 0x8A, 0x4C),
                warn: rgb(0xA8, 0x6A, 0x12),
                crit: rgb(0xC2, 0x41, 0x2F),
                info: rgb(0x4A, 0x63, 0x80),
                compressed: rgb(0x6F, 0xB5, 0xAC),
                modified: rgb(0xD8, 0xA4, 0x5C),
                standby: rgb(0x9F, 0xB0, 0xC2),
            },
        }
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Every colour the UI may use. Chrome uses only the neutral roles; `signal` marks the one
/// primary action and the "in use" data series; `good` / `warn` / `crit` only mark status.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_light: bool,
    /// Window background (page content sits directly on it).
    pub bg: Color32,
    /// Navigation rail, one step darker than `bg`.
    pub sidebar: Color32,
    /// Raised surfaces: the Home hero, inputs, menus, tooltips.
    pub surface: Color32,
    /// Pointer-over fill for rows and quiet buttons.
    pub hover: Color32,
    /// Selected nav item / pressed state.
    pub selected: Color32,
    /// Empty part of bars, toggles and meters.
    pub track: Color32,
    /// 1px separators and input outlines.
    pub hairline: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub text3: Color32,
    /// The single chromatic accent.
    pub signal: Color32,
    /// Text drawn on top of a `signal` fill.
    pub on_signal: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub crit: Color32,
    /// Neutral-cool tone for informational badges.
    pub info: Color32,
    /// Memory composition data series.
    pub compressed: Color32,
    pub modified: Color32,
    pub standby: Color32,
}

impl ThemePalette {
    /// A translucent tint of `c` for badge and banner backgrounds.
    pub fn tint(&self, c: Color32) -> Color32 {
        with_alpha(c, if self.is_light { 26 } else { 34 })
    }
}

/// Returns `c` with a new alpha (unmultiplied).
pub fn with_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Type scale (points). Six sizes, nothing in between.
pub mod ty {
    pub const DISPLAY: f32 = 40.0;
    pub const TITLE: f32 = 20.0;
    pub const HEADING: f32 = 14.0;
    pub const BODY: f32 = 13.0;
    pub const SMALL: f32 = 12.0;
    pub const CAPTION: f32 = 11.0;
}

/// Spacing scale on a 4px grid.
pub mod sp {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 32.0;
}

/// Corner radii: small on controls, larger only on the hero surface.
pub const RADIUS_CONTROL: f32 = 6.0;
pub const RADIUS_SURFACE: f32 = 10.0;

/// Loads Segoe UI (regular + semibold) and Cascadia Mono from the Windows font folder.
///
/// Fails loudly in debug builds if Segoe UI is missing, because every metric in the type
/// scale is tuned for it. egui's bundled fonts stay in the chain as glyph fallbacks.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let regular = fs::read(r"C:\Windows\Fonts\segoeui.ttf");
    debug_assert!(regular.is_ok(), "Segoe UI not found in C:\\Windows\\Fonts");
    if let Ok(bytes) = regular {
        fonts.font_data.insert("segoe_ui".into(), FontData::from_owned(bytes));
        if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
            list.insert(0, "segoe_ui".into());
        }
    }

    // Semibold family: Segoe UI Semibold first, then the regular chain for missing glyphs.
    let mut semibold_chain = Vec::new();
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\seguisb.ttf") {
        fonts.font_data.insert("segoe_ui_semibold".into(), FontData::from_owned(bytes));
        semibold_chain.push("segoe_ui_semibold".to_string());
    }
    if let Some(prop) = fonts.families.get(&FontFamily::Proportional) {
        semibold_chain.extend(prop.iter().cloned());
    }
    fonts.families.insert(FontFamily::Name("semibold".into()), semibold_chain);

    // Monospace is only for file paths and registry keys, never for numbers.
    let mono = fs::read(r"C:\Windows\Fonts\CascadiaMono.ttf")
        .or_else(|_| fs::read(r"C:\Windows\Fonts\consola.ttf"));
    if let Ok(bytes) = mono {
        fonts.font_data.insert("mono".into(), FontData::from_owned(bytes));
        if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
            list.insert(0, "mono".into());
        }
    }

    ctx.set_fonts(fonts);
}

/// Maps the palette onto egui's built-in widget visuals (text edits, scrollbars, tooltips,
/// combo boxes, sliders) so stock widgets match the custom ones.
pub fn apply_theme(ctx: &egui::Context, p: &ThemePalette) {
    let mut v = if p.is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };

    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0_f32, p.hairline);
    v.window_rounding = Rounding::same(RADIUS_SURFACE);
    v.window_shadow = egui::Shadow {
        offset: Vec2::new(0.0, 4.0),
        blur: 16.0,
        spread: 0.0,
        color: with_alpha(Color32::BLACK, if p.is_light { 28 } else { 90 }),
    };
    v.popup_shadow = v.window_shadow;
    v.menu_rounding = Rounding::same(RADIUS_CONTROL);
    v.extreme_bg_color = p.surface;
    v.faint_bg_color = p.hover;
    v.override_text_color = Some(p.text);

    let rounding = Rounding::same(RADIUS_CONTROL);
    for (w, fill, stroke) in [
        (&mut v.widgets.noninteractive, p.bg, p.hairline),
        (&mut v.widgets.inactive, p.surface, p.hairline),
        (&mut v.widgets.hovered, p.hover, p.text3),
        (&mut v.widgets.active, p.selected, p.signal),
        (&mut v.widgets.open, p.hover, p.hairline),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0_f32, stroke);
        w.fg_stroke = Stroke::new(1.0_f32, p.text);
        w.rounding = rounding;
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text2);

    v.selection.bg_fill = with_alpha(p.signal, 70);
    v.selection.stroke = Stroke::new(1.0_f32, p.signal);
    v.hyperlink_color = p.signal;
    ctx.set_visuals(v);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(sp::SM, sp::SM);
    style.spacing.button_padding = Vec2::new(sp::MD, 5.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    style.spacing.scroll.bar_width = 6.0;
    // The bar floats over the page's 32px right margin instead of taking layout width, so the
    // content edge stays put whether or not a page is long enough to scroll.
    style.spacing.scroll.floating_allocated_width = 0.0;
    style.spacing.tooltip_width = 300.0;
    style.interaction.tooltip_delay = 0.25;
    style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(ty::BODY));
    style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(ty::BODY));
    style.text_styles.insert(egui::TextStyle::Small, FontId::proportional(ty::CAPTION));
    style.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(ty::SMALL));
    ctx.set_style(style);
}

/// Linear blend between two colours (`t` in `0.0..=1.0`).
pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

pub fn semibold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Segoe UI Semibold text.
pub fn semibold(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(semibold_font(size)).color(color)
}

/// Segoe UI regular text.
pub fn body(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text)
        .font(FontId::new(size, FontFamily::Proportional))
        .color(color)
}

/// Cascadia Mono text, for file paths and registry keys only.
pub fn mono(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text)
        .font(FontId::new(size, FontFamily::Monospace))
        .color(color)
}

/// Live numeric readout. Segoe UI Regular gives every digit one advance width (tabular figures),
/// so live values never shift sideways as they change.
/// `tests::segoe_digits_are_tabular` guards that assumption.
pub fn num(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    // Regular weight on purpose: Segoe UI Regular has tabular digits, Semibold does not
    // (its "1" is narrower) and egui cannot enable the OpenType `tnum` feature.
    body(text, size, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_theme_keys_including_legacy_ones() {
        assert_eq!(ThemeMode::from_key("dark"), ThemeMode::Dark);
        assert_eq!(ThemeMode::from_key("light"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_key("paper"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_key("LIGHT"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_key("twilight"), ThemeMode::Dark);
        assert_eq!(ThemeMode::Light.toggled(), ThemeMode::Dark);
    }

    /// WCAG relative luminance, used to check text contrast against the background.
    fn luminance(c: Color32) -> f32 {
        let ch = |v: u8| {
            let s = v as f32 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn text_roles_meet_contrast_targets_in_both_themes() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            // Body text: WCAG AA (4.5:1). Tertiary text is for captions and hints: 3:1.
            assert!(contrast(p.text, p.bg) >= 12.0, "{mode:?} text");
            assert!(contrast(p.text2, p.bg) >= 4.5, "{mode:?} text2");
            assert!(contrast(p.text3, p.bg) >= 3.0, "{mode:?} text3");
            assert!(contrast(p.on_signal, p.signal) >= 4.5, "{mode:?} primary button label");
            assert!(contrast(p.signal, p.bg) >= 3.0, "{mode:?} signal as a graphic");
        }
    }

    #[test]
    fn palettes_contain_no_purple() {
        // Purple = red and blue both clearly above green. No role may sit in that region.
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            for c in [p.signal, p.good, p.warn, p.crit, p.info, p.compressed, p.modified, p.standby] {
                let purple = c.r() as i32 > c.g() as i32 + 20 && c.b() as i32 > c.g() as i32 + 20;
                assert!(!purple, "{mode:?} has a purple role: {c:?}");
            }
        }
    }

    #[test]
    fn segoe_digits_are_tabular() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |ctx| {
            let widths: Vec<f32> = ('0'..='9')
                .map(|d| {
                    ctx.fonts(|f| f.glyph_width(&FontId::proportional(ty::DISPLAY), d))
                })
                .collect();
            let first = widths[0];
            for (i, w) in widths.iter().enumerate() {
                assert!((w - first).abs() < 0.01, "digit {i} width {w} != {first}");
            }
        });
    }
}
