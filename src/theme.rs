//! Light and dark themes, the accent colour and the font size.

use eframe::egui::style::ScrollStyle;
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Id, Margin, Shadow, Stroke, Style, SystemTheme, TextStyle, Theme,
    ThemePreference, ViewportCommand, Visuals, vec2,
};

use crate::fonts;
use crate::settings::{Settings, ThemeMode};

/// Colours used by AutoKey's own widgets, for one theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub dark: bool,
    /// Window background.
    pub bg: Color32,
    /// Cards and panels.
    pub surface: Color32,
    /// Subtle fill inside cards.
    pub surface_alt: Color32,
    /// Text field background.
    pub input: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub text_weak: Color32,
    pub control: Color32,
    pub control_hover: Color32,
    pub control_active: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    /// Accent tint for backgrounds.
    pub accent_soft: Color32,
    /// Accent colour that is readable as text on the background.
    pub accent_text: Color32,
    /// Text colour on top of an accent fill.
    pub on_accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Linear blend in sRGB space (`t = 0` → `a`, `t = 1` → `b`).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// WCAG relative luminance.
fn luminance(c: Color32) -> f32 {
    let channel = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// WCAG contrast ratio between two colours (1 … 21).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Moves `color` towards `target` until it reaches `ratio` contrast against `bg`.
fn ensure_contrast(color: Color32, bg: Color32, target: Color32, ratio: f32) -> Color32 {
    let mut t = 0.0;
    let mut c = color;
    while contrast(c, bg) < ratio && t < 1.0 {
        t += 0.05;
        c = mix(color, target, t);
    }
    c
}

impl Colors {
    pub fn new(dark: bool, accent: Color32) -> Self {
        let base = if dark {
            Self {
                dark,
                bg: hex(0x141518),
                surface: hex(0x1D1F23),
                surface_alt: hex(0x24262B),
                input: hex(0x16171A),
                border: hex(0x2E3137),
                border_strong: hex(0x434750),
                text: hex(0xE7E9EC),
                text_weak: hex(0x9CA3AD),
                control: hex(0x2A2D33),
                control_hover: hex(0x33373E),
                control_active: hex(0x3D4149),
                accent,
                accent_hover: accent,
                accent_soft: accent,
                accent_text: accent,
                on_accent: Color32::WHITE,
                success: hex(0x3CCB7F),
                warning: hex(0xF0B429),
                danger: hex(0xF26B6B),
            }
        } else {
            Self {
                dark,
                bg: hex(0xF1F2F4),
                surface: hex(0xFFFFFF),
                surface_alt: hex(0xF6F7F9),
                input: hex(0xFFFFFF),
                border: hex(0xE0E3E8),
                border_strong: hex(0xC4C9D1),
                text: hex(0x1B1E23),
                text_weak: hex(0x68707B),
                control: hex(0xEDEFF2),
                control_hover: hex(0xE3E6EA),
                control_active: hex(0xD8DCE2),
                accent,
                accent_hover: accent,
                accent_soft: accent,
                accent_text: accent,
                on_accent: Color32::WHITE,
                success: hex(0x1E8E4E),
                warning: hex(0xB4690E),
                danger: hex(0xD03C3C),
            }
        };
        let (towards, soft) = if dark { (Color32::WHITE, 0.2) } else { (Color32::BLACK, 0.12) };
        Self {
            accent_hover: if dark { mix(accent, Color32::WHITE, 0.12) } else { mix(accent, Color32::BLACK, 0.1) },
            accent_soft: mix(base.surface, accent, soft),
            accent_text: ensure_contrast(accent, base.surface, towards, 4.5),
            on_accent: if contrast(Color32::WHITE, accent) >= 3.0 { Color32::WHITE } else { hex(0x111317) },
            ..base
        }
    }

    pub fn id(dark: bool) -> Id {
        Id::unique(("autokey-colors", dark))
    }
}

/// AutoKey's colours for the theme a `Ui` is drawn with.
pub fn colors(ui: &egui::Ui) -> Colors {
    let dark = ui.visuals().dark_mode;
    ui.ctx()
        .data(|d| d.get_temp::<Colors>(Colors::id(dark)))
        .unwrap_or_else(|| Colors::new(dark, Color32::from_rgb(0x1E, 0x63, 0xE9)))
}

pub fn accent_color(settings: &Settings) -> Color32 {
    let [r, g, b] = settings.accent;
    Color32::from_rgb(r, g, b)
}

/// Applies theme mode, accent colour and font size to every window.
pub fn apply(ctx: &egui::Context, settings: &Settings) {
    let accent = accent_color(settings);
    for theme in [Theme::Light, Theme::Dark] {
        let colors = Colors::new(theme == Theme::Dark, accent);
        ctx.set_style_of(theme, build_style(&colors, settings.font_size));
        ctx.data_mut(|d| d.insert_temp(Colors::id(colors.dark), colors));
    }
    ctx.set_theme(match settings.theme {
        ThemeMode::System => ThemePreference::System,
        ThemeMode::Light => ThemePreference::Light,
        ThemeMode::Dark => ThemePreference::Dark,
    });
}

/// Makes the native title bar follow the chosen theme (for the viewport being drawn).
pub fn sync_title_bar(ctx: &egui::Context, mode: ThemeMode) {
    ctx.send_viewport_cmd(ViewportCommand::SetTheme(match mode {
        ThemeMode::System => SystemTheme::SystemDefault,
        ThemeMode::Light => SystemTheme::Light,
        ThemeMode::Dark => SystemTheme::Dark,
    }));
}

fn build_style(c: &Colors, font_size: f32) -> Style {
    let mut style = Style { visuals: if c.dark { Visuals::dark() } else { Visuals::light() }, ..Style::default() };

    let v = &mut style.visuals;
    v.panel_fill = c.bg;
    v.window_fill = c.surface;
    v.window_stroke = Stroke::new(1.0, c.border);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_shadow = Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(if c.dark { 110 } else { 30 }),
    };
    v.popup_shadow =
        Shadow { offset: [0, 6], blur: 16, spread: 0, color: Color32::from_black_alpha(if c.dark { 100 } else { 28 }) };
    v.extreme_bg_color = c.input;
    v.text_edit_bg_color = Some(c.input);
    v.faint_bg_color = c.surface_alt;
    v.code_bg_color = c.surface_alt;
    v.hyperlink_color = c.accent_text;
    v.warn_fg_color = c.warning;
    v.error_fg_color = c.danger;
    v.selection.bg_fill = mix(c.input, c.accent, if c.dark { 0.45 } else { 0.28 });
    v.selection.stroke = Stroke::new(1.0, c.accent_text);
    v.text_cursor.stroke = Stroke::new(2.0, c.accent);
    v.slider_trailing_fill = true;
    v.indent_has_left_vline = false;
    v.striped = false;

    let radius = CornerRadius::same(8);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = c.surface;
    w.noninteractive.weak_bg_fill = c.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, c.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, c.text);
    w.noninteractive.corner_radius = radius;

    for (visuals, fill, stroke) in [
        (&mut w.inactive, c.control, c.border),
        (&mut w.hovered, c.control_hover, c.border_strong),
        (&mut w.active, c.control_active, c.accent),
        (&mut w.open, c.control_active, c.border_strong),
    ] {
        visuals.bg_fill = fill;
        visuals.weak_bg_fill = fill;
        visuals.bg_stroke = Stroke::new(1.0, stroke);
        visuals.fg_stroke = Stroke::new(1.5, c.text);
        visuals.corner_radius = radius;
        visuals.expansion = 0.0;
    }

    // Spacing grows with the font size so larger text never feels cramped.
    let s = font_size / 14.0;
    let sp = &mut style.spacing;
    sp.item_spacing = vec2(8.0 * s, 8.0 * s);
    sp.button_padding = vec2(12.0 * s, 5.0 * s);
    sp.interact_size = vec2(40.0 * s, (font_size + 14.0 * s).round());
    sp.icon_width = (font_size + 3.0).round();
    sp.icon_width_inner = ((font_size + 3.0) * 0.55).round();
    sp.icon_spacing = 6.0 * s;
    sp.slider_rail_height = 6.0;
    sp.combo_width = 160.0 * s;
    sp.window_margin = Margin::same(14);
    sp.menu_margin = Margin::same(6);
    sp.indent = 18.0 * s;
    sp.scroll = ScrollStyle::solid();
    sp.scroll.bar_width = 8.0;

    style.text_styles = [
        (TextStyle::Small, FontId::new((font_size * 0.84).round(), FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(font_size, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(font_size, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new((font_size * 1.45).round(), fonts::bold())),
        (TextStyle::Monospace, FontId::new(font_size, FontFamily::Monospace)),
    ]
    .into();
    style.interaction.selectable_labels = false;
    style.animation_time = 0.12;
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_of_black_and_white_is_21() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
    }

    #[test]
    fn accent_text_is_readable_for_every_accent() {
        for rgb in [0x1E63E9u32, 0xFACC15, 0x22C55E, 0x111111, 0xFFFFFF, 0x7C3AED] {
            for dark in [false, true] {
                let c = Colors::new(dark, hex(rgb));
                assert!(contrast(c.accent_text, c.surface) >= 4.4, "{rgb:06x} dark={dark}");
                assert!(contrast(c.on_accent, c.accent) >= 2.5, "{rgb:06x}");
            }
        }
    }
}
