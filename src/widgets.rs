//! AutoKey's custom widgets. They read their colours from [`crate::theme`], so
//! the accent colour, theme and font size apply everywhere.

use std::ops::RangeInclusive;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Galley, Key, Margin, Pos2, Rect, Response, RichText, Role, Sense, Shape,
    Stroke, StrokeKind, TextStyle, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use crate::fonts;
use crate::theme::{self, Colors, mix};

// ---------------------------------------------------------------------------------------------
// Icons (drawn as vector shapes so they are crisp at every size)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Stop,
    Settings,
    Paste,
    Clear,
    /// An application window (tray menu: Show).
    Window,
    /// The power symbol (tray menu: Exit).
    Power,
    /// A screen on a stand (theme: System).
    Monitor,
    /// The sun (theme: Light).
    Sun,
    /// A crescent moon (theme: Dark).
    Moon,
}

pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let stroke = Stroke::new((s * 0.11).max(1.4), color);
    match icon {
        Icon::Play => {
            let pts = vec![
                pos2(c.x - 0.28 * s, c.y - 0.38 * s),
                pos2(c.x + 0.40 * s, c.y),
                pos2(c.x - 0.28 * s, c.y + 0.38 * s),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Pause => {
            for dx in [-0.19, 0.19] {
                let bar = Rect::from_center_size(pos2(c.x + dx * s, c.y), vec2(0.22 * s, 0.74 * s));
                painter.rect_filled(bar, CornerRadius::same(2), color);
            }
        }
        Icon::Stop => {
            let radius = (0.1 * s).round().clamp(1.0, 3.0) as u8;
            painter.rect_filled(Rect::from_center_size(c, Vec2::splat(0.62 * s)), CornerRadius::same(radius), color);
        }
        Icon::Settings => {
            // "Sliders" glyph: three tracks with knobs.
            let knob_r = 0.13 * s;
            for (dy, knob) in [(-0.3, 0.18), (0.0, -0.2), (0.3, 0.08)] {
                let y = c.y + dy * s;
                painter.line_segment(
                    [pos2(c.x - 0.44 * s, y), pos2(c.x + 0.44 * s, y)],
                    Stroke::new(stroke.width * 0.9, color),
                );
                painter.circle_filled(pos2(c.x + knob * s, y), knob_r, color);
            }
        }
        Icon::Paste => {
            let board = Rect::from_center_size(pos2(c.x, c.y + 0.05 * s), vec2(0.66 * s, 0.8 * s));
            painter.rect_stroke(board, CornerRadius::same(3), stroke, StrokeKind::Middle);
            let clip = Rect::from_center_size(pos2(c.x, board.top()), vec2(0.34 * s, 0.18 * s));
            painter.rect_filled(clip, CornerRadius::same(2), color);
            for dy in [0.08, 0.26] {
                let y = c.y + dy * s;
                painter.line_segment(
                    [pos2(c.x - 0.18 * s, y), pos2(c.x + 0.18 * s, y)],
                    Stroke::new(stroke.width * 0.8, color),
                );
            }
        }
        Icon::Clear => {
            let d = 0.3 * s;
            painter.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], stroke);
            painter.line_segment([pos2(c.x - d, c.y + d), pos2(c.x + d, c.y - d)], stroke);
        }
        Icon::Window => {
            let frame = Rect::from_center_size(c, vec2(0.82 * s, 0.68 * s));
            painter.rect_stroke(frame, CornerRadius::same(2), stroke, StrokeKind::Middle);
            let bar = frame.top() + 0.2 * s;
            painter.line_segment([pos2(frame.left(), bar), pos2(frame.right(), bar)], stroke);
        }
        Icon::Power => {
            // A circle open at the top, with a line through the gap.
            let radius = 0.34 * s;
            let points: Vec<Pos2> = (0..=28)
                .map(|i| {
                    let angle = (-55.0 + 290.0 * i as f32 / 28.0).to_radians();
                    pos2(c.x + radius * angle.cos(), c.y + 0.04 * s + radius * angle.sin())
                })
                .collect();
            painter.add(Shape::line(points, stroke));
            painter.line_segment([pos2(c.x, c.y - 0.42 * s), pos2(c.x, c.y - 0.04 * s)], stroke);
        }
        Icon::Monitor => {
            let screen = Rect::from_center_size(pos2(c.x, c.y - 0.1 * s), vec2(0.84 * s, 0.56 * s));
            painter.rect_stroke(screen, CornerRadius::same(2), stroke, StrokeKind::Middle);
            let foot = c.y + 0.38 * s;
            painter.line_segment([pos2(c.x, screen.bottom()), pos2(c.x, foot)], stroke);
            painter.line_segment([pos2(c.x - 0.2 * s, foot), pos2(c.x + 0.2 * s, foot)], stroke);
        }
        Icon::Sun => {
            // A small circle with eight rays.
            painter.circle_stroke(c, 0.18 * s, stroke);
            for i in 0..8 {
                let ray = Vec2::angled((45.0 * i as f32).to_radians());
                painter.line_segment([c + 0.32 * s * ray, c + 0.46 * s * ray], stroke);
            }
        }
        Icon::Moon => {
            // A circle with a bite out of its top right. The bite is a circle through the
            // crescent's two tips and the big circle's centre.
            let radius = 0.38 * s;
            let bite = c + vec2(0.5, -0.5) * radius;
            let bite_radius = radius * std::f32::consts::FRAC_1_SQRT_2;
            // Outer edge: from the top tip round the left and the bottom to the right tip.
            let outer = (0..=24).map(|i| c + radius * Vec2::angled((-90.0 - 270.0 * i as f32 / 24.0).to_radians()));
            // Inner edge: from the right tip back to the top tip (both already in `outer`).
            let inner =
                (1..12).map(|i| bite + bite_radius * Vec2::angled((45.0 + 180.0 * i as f32 / 12.0).to_radians()));
            painter.add(Shape::closed_line(outer.chain(inner).collect(), stroke));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

fn font_size(ui: &Ui, style: TextStyle) -> f32 {
    ui.style().text_styles.get(&style).map_or(14.0, |f| f.size)
}

fn bold_font(ui: &Ui, style: TextStyle) -> FontId {
    FontId::new(font_size(ui, style), fonts::bold())
}

fn layout(ui: &Ui, text: &str, font: FontId, wrap_width: f32) -> Arc<Galley> {
    ui.painter().layout(text.to_owned(), font, Color32::PLACEHOLDER, wrap_width)
}

/// Scale factor relative to the default 14 pt font.
fn scale(ui: &Ui) -> f32 {
    font_size(ui, TextStyle::Body) / 14.0
}

/// Height of capital letters as a share of the font size (about 0.7 for Segoe UI,
/// San Francisco and egui's built-in font).
const CAP_HEIGHT: f32 = 0.7;

/// Top-left position for `galley` that centres its letters vertically on `center_y`.
///
/// Centring the whole line box makes text look too low, because fonts reserve more
/// room above the letters (for accents) than below them. This centres the capital
/// letters instead, using the real baselines of the laid-out text. Wrapped text is
/// centred from the top of its first line's capitals to its last line's baseline.
fn text_pos(galley: &Galley, x: f32, center_y: f32, font_size: f32) -> Pos2 {
    let mut baselines =
        galley.rows.iter().filter_map(|row| row.row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y));
    let top = match baselines.next() {
        Some(first) => {
            let last = baselines.next_back().unwrap_or(first);
            center_y + CAP_HEIGHT * font_size / 2.0 - (first + last) / 2.0
        }
        None => center_y - galley.size().y / 2.0,
    };
    pos2(x, top)
}

// ---------------------------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// Filled with the accent colour – the main action.
    Primary,
    /// Neutral button.
    Secondary,
    /// Neutral button with a red label (e.g. Stop).
    Danger,
    /// No background until hovered.
    Ghost,
}

pub struct Button<'a> {
    text: &'a str,
    icon: Option<Icon>,
    kind: ButtonKind,
    large: bool,
    square: bool,
    min_width: f32,
    enabled: bool,
    /// Accessible name and tooltip for icon-only buttons.
    label: Option<&'a str>,
}

impl<'a> Button<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            icon: None,
            kind: ButtonKind::Secondary,
            large: false,
            square: false,
            min_width: 0.0,
            enabled: true,
            label: None,
        }
    }

    /// A square button that shows only an icon; `label` names it for tooltips and screen readers.
    pub fn icon_only(icon: Icon, label: &'a str) -> Self {
        Self { icon: Some(icon), square: true, label: Some(label), ..Self::new("") }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn kind(mut self, kind: ButtonKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn measure(&self, ui: &Ui) -> ButtonLayout {
        let font = if self.kind == ButtonKind::Ghost {
            FontId::new(font_size(ui, TextStyle::Button), egui::FontFamily::Proportional)
        } else {
            bold_font(ui, TextStyle::Button)
        };
        let galley = layout(ui, self.text, font.clone(), f32::INFINITY);
        let icon_size = (font.size * 0.92).round();
        let gap = if self.icon.is_some() && !self.text.is_empty() { 7.0 * scale(ui) } else { 0.0 };
        let pad = if self.large { 18.0 } else { 12.0 } * scale(ui);
        let content_w = galley.size().x + gap + if self.icon.is_some() { icon_size } else { 0.0 };
        let height = ui.spacing().interact_size.y + if self.large { 8.0 * scale(ui) } else { 0.0 };
        let width = if self.square { height } else { (content_w + 2.0 * pad).max(self.min_width) };
        ButtonLayout { font, galley, icon_size, gap, content_w, size: vec2(width, height) }
    }

    /// The size [`Self::show`] gives the button, so other widgets can make room for it.
    pub fn size(&self, ui: &Ui) -> Vec2 {
        self.measure(ui).size
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let c = theme::colors(ui);
        let enabled = self.enabled && ui.is_enabled();
        let ButtonLayout { font, galley, icon_size, gap, content_w, size } = self.measure(ui);
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        let name = self.label.unwrap_or(self.text);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
        let response = match self.label {
            Some(label) => response.on_hover_text(label),
            None => response,
        };

        if ui.is_rect_visible(rect) {
            let hovered = enabled && response.hovered();
            let pressed = enabled && response.is_pointer_button_down_on();
            let (mut fill, mut stroke, mut fg) = match self.kind {
                ButtonKind::Primary => {
                    let fill = if pressed {
                        mix(c.accent_hover, Color32::BLACK, 0.08)
                    } else if hovered {
                        c.accent_hover
                    } else {
                        c.accent
                    };
                    (fill, Stroke::NONE, c.on_accent)
                }
                ButtonKind::Secondary | ButtonKind::Danger => {
                    let fill = if pressed {
                        c.control_active
                    } else if hovered {
                        c.control_hover
                    } else {
                        c.control
                    };
                    let fg = if self.kind == ButtonKind::Danger { c.danger } else { c.text };
                    (fill, Stroke::new(1.0, if hovered { c.border_strong } else { c.border }), fg)
                }
                ButtonKind::Ghost => {
                    let fill = if pressed {
                        c.control_active
                    } else if hovered {
                        c.control_hover
                    } else {
                        Color32::TRANSPARENT
                    };
                    (fill, Stroke::NONE, if hovered { c.text } else { c.text_weak })
                }
            };
            if !enabled {
                fill = fill.gamma_multiply(0.55);
                stroke.color = stroke.color.gamma_multiply(0.55);
                fg = fg.gamma_multiply(0.5);
            }
            if response.has_focus() {
                stroke = Stroke::new(2.0, c.accent_text);
            }
            let painter = ui.painter();
            painter.rect(rect, CornerRadius::same(9), fill, stroke, StrokeKind::Inside);
            let mut x = rect.center().x - content_w / 2.0;
            if let Some(icon) = self.icon {
                let icon_rect =
                    Rect::from_center_size(pos2(x + icon_size / 2.0, rect.center().y), Vec2::splat(icon_size));
                paint_icon(painter, icon_rect, icon, fg);
                x += icon_size + gap;
            }
            painter.galley(text_pos(&galley, x, rect.center().y, font.size), galley, fg);
        }
        response
    }
}

/// How [`Button::show`] arranges a button.
struct ButtonLayout {
    font: FontId,
    galley: Arc<Galley>,
    icon_size: f32,
    /// Space between the icon and the label.
    gap: f32,
    /// Width of the icon, the gap and the label together.
    content_w: f32,
    size: Vec2,
}

// ---------------------------------------------------------------------------------------------
// Menu item
// ---------------------------------------------------------------------------------------------

/// A row in a menu: icon and label, highlighted while hovered or selected with the keyboard.
pub fn menu_item(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let c = theme::colors(ui);
    let s = scale(ui);
    let size = font_size(ui, TextStyle::Button);
    let height = (ui.spacing().interact_size.y + 4.0 * s).round();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::MenuItem, true, label));
    if ui.is_rect_visible(rect) {
        let active = selected || response.hovered();
        if active {
            ui.painter().rect_filled(rect, CornerRadius::same(7), c.accent_soft);
        }
        let icon_size = (size * 1.05).round();
        let icon_rect = Rect::from_center_size(
            pos2(rect.left() + 12.0 * s + icon_size / 2.0, rect.center().y),
            Vec2::splat(icon_size),
        );
        paint_icon(ui.painter(), icon_rect, icon, if active { c.accent_text } else { c.text_weak });
        let galley = layout(ui, label, FontId::new(size, egui::FontFamily::Proportional), f32::INFINITY);
        let pos = text_pos(&galley, icon_rect.right() + 11.0 * s, rect.center().y, size);
        ui.painter().galley(pos, galley, c.text);
    }
    response
}

// ---------------------------------------------------------------------------------------------
// Switches
// ---------------------------------------------------------------------------------------------

fn switch_size(ui: &Ui) -> Vec2 {
    let h = (ui.spacing().interact_size.y * 0.72).round().max(18.0);
    vec2((h * 1.75).round(), h)
}

fn paint_switch(ui: &Ui, rect: Rect, id: egui::Id, on: bool, hovered: bool, enabled: bool) {
    let c = theme::colors(ui);
    let t = ui.ctx().animate_bool_responsive(id, on);
    let off = if hovered { c.border_strong } else { mix(c.control_active, c.border_strong, 0.5) };
    let mut track = mix(off, if hovered { c.accent_hover } else { c.accent }, t);
    let mut knob = Color32::WHITE;
    if !enabled {
        track = track.gamma_multiply(0.5);
        knob = knob.gamma_multiply(0.7);
    }
    let radius = rect.height() / 2.0;
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(radius as u8), track);
    let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
    let center = pos2(x, rect.center().y);
    painter.circle_filled(center + vec2(0.0, 0.8), radius - 2.0, Color32::from_black_alpha(45));
    painter.circle_filled(center, radius - 2.5, knob);
}

/// A label (with optional explanation) and an on/off switch. The whole row is clickable.
pub fn toggle_row(ui: &mut Ui, label: &str, hint: Option<&str>, value: &mut bool) -> Response {
    let c = theme::colors(ui);
    let enabled = ui.is_enabled();
    let switch = switch_size(ui);
    let gap = 14.0 * scale(ui);
    let width = ui.available_width();
    let text_width = (width - switch.x - gap).max(40.0);
    let label_galley =
        layout(ui, label, FontId::new(font_size(ui, TextStyle::Body), egui::FontFamily::Proportional), text_width);
    let hint_galley = hint.map(|h| {
        layout(ui, h, FontId::new(font_size(ui, TextStyle::Small), egui::FontFamily::Proportional), text_width)
    });
    let line_gap = 2.0;
    let text_h = label_galley.size().y + hint_galley.as_ref().map_or(0.0, |g| g.size().y + line_gap);
    let height = text_h.max(switch.y);

    let (rect, mut response) =
        ui.allocate_exact_size(vec2(width, height), if enabled { Sense::click() } else { Sense::hover() });
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *value, label));

    if ui.is_rect_visible(rect) {
        let text_color = if enabled { c.text } else { c.text_weak };
        let mut y = rect.top() + (height - text_h) / 2.0;
        let label_h = label_galley.size().y;
        ui.painter().galley(pos2(rect.left(), y), label_galley, text_color);
        y += label_h + line_gap;
        if let Some(g) = hint_galley {
            ui.painter().galley(pos2(rect.left(), y), g, c.text_weak);
        }
        let switch_rect = Rect::from_min_size(pos2(rect.right() - switch.x, rect.center().y - switch.y / 2.0), switch);
        paint_switch(ui, switch_rect, response.id, *value, response.hovered(), enabled);
        if response.has_focus() {
            ui.painter().rect_stroke(
                switch_rect.expand(2.0),
                CornerRadius::same(99),
                Stroke::new(1.5, c.accent_text),
                StrokeKind::Outside,
            );
        }
    }
    response
}

// ---------------------------------------------------------------------------------------------
// Chip (small on/off pill)
// ---------------------------------------------------------------------------------------------

pub fn chip(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    let c = theme::colors(ui);
    let font = if *value {
        bold_font(ui, TextStyle::Button)
    } else {
        FontId::new(font_size(ui, TextStyle::Button), egui::FontFamily::Proportional)
    };
    let size = font.size;
    let galley = layout(ui, label, font, f32::INFINITY);
    let pad = 11.0 * scale(ui);
    let enabled = ui.is_enabled();
    let (rect, mut response) = ui.allocate_exact_size(
        vec2(galley.size().x + 2.0 * pad, ui.spacing().interact_size.y),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *value, label));
    let (mut fill, mut stroke, mut fg) = if *value {
        (c.accent_soft, c.accent, c.accent_text)
    } else if response.hovered() {
        (c.control_hover, c.border_strong, c.text)
    } else {
        (c.control, c.border, c.text_weak)
    };
    if !enabled {
        fill = fill.gamma_multiply(0.6);
        stroke = stroke.gamma_multiply(0.6);
        fg = fg.gamma_multiply(0.6);
    }
    ui.painter().rect(rect, CornerRadius::same(99), fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let pos = text_pos(&galley, rect.center().x - galley.size().x / 2.0, rect.center().y, size);
    ui.painter().galley(pos, galley, fg);
    response
}

// ---------------------------------------------------------------------------------------------
// Segmented control
// ---------------------------------------------------------------------------------------------

/// A row of mutually exclusive options, stretched to the full width. An option can have an
/// icon before its label.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, Option<Icon>, &str)]) -> Response {
    let c = theme::colors(ui);
    let font = FontId::new(font_size(ui, TextStyle::Button), egui::FontFamily::Proportional);
    let bold = bold_font(ui, TextStyle::Button);
    let pad = 14.0 * scale(ui);
    let inset = 3.0;
    // As tall as a large button.
    let height = ui.spacing().interact_size.y + 8.0 * scale(ui);
    let icon_size = font.size.round();
    let gap = 7.0 * scale(ui);
    // Room taken by an option's icon and the gap after it.
    let icon_w = |icon: &Option<Icon>| if icon.is_some() { icon_size + gap } else { 0.0 };
    let widest = options
        .iter()
        .map(|(_, icon, label)| icon_w(icon) + layout(ui, label, bold.clone(), f32::INFINITY).size().x)
        .fold(0.0, f32::max);
    let natural = (widest + 2.0 * pad) * options.len() as f32 + 2.0 * inset;
    let width = ui.available_width().max(natural);
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let segment_w = (width - 2.0 * inset) / options.len() as f32;

    ui.painter().rect_filled(rect, CornerRadius::same(10), c.control);
    for (i, (option, icon, label)) in options.iter().enumerate() {
        let seg = Rect::from_min_size(
            pos2(rect.left() + inset + i as f32 * segment_w, rect.top() + inset),
            vec2(segment_w, height - 2.0 * inset),
        );
        let r = ui.interact(seg, response.id.with(i), Sense::click());
        r.widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), *value == *option, *label));
        if r.clicked() && *value != *option {
            *value = *option;
            response.mark_changed();
        }
        let selected = *value == *option;
        let (fill, fg, font) = if selected {
            (c.accent, c.on_accent, bold.clone())
        } else if r.hovered() {
            (c.control_hover, c.text, font.clone())
        } else {
            (Color32::TRANSPARENT, c.text_weak, font.clone())
        };
        ui.painter().rect_filled(seg, CornerRadius::same(8), fill);
        if r.has_focus() {
            ui.painter().rect_stroke(seg, CornerRadius::same(8), Stroke::new(1.5, c.accent_text), StrokeKind::Inside);
        }
        let size = font.size;
        let galley = layout(ui, label, font, f32::INFINITY);
        let mut x = seg.center().x - (icon_w(icon) + galley.size().x) / 2.0;
        if let Some(icon) = *icon {
            let icon_rect = Rect::from_center_size(pos2(x + icon_size / 2.0, seg.center().y), Vec2::splat(icon_size));
            paint_icon(ui.painter(), icon_rect, icon, fg);
            x += icon_size + gap;
        }
        let pos = text_pos(&galley, x, seg.center().y, size);
        ui.painter().galley(pos, galley, fg);
    }
    response
}

// ---------------------------------------------------------------------------------------------
// Slider
// ---------------------------------------------------------------------------------------------

/// A full-width slider drawn with the accent colour.
pub fn slider(ui: &mut Ui, value: &mut f32, range: RangeInclusive<f32>, step: f32) -> Response {
    let c = theme::colors(ui);
    let enabled = ui.is_enabled();
    let height = (ui.spacing().interact_size.y * 0.75).round();
    let (rect, mut response) = ui.allocate_exact_size(
        vec2(ui.available_width(), height),
        if enabled { Sense::click_and_drag() } else { Sense::hover() },
    );
    let (lo, hi) = (*range.start(), *range.end());
    let knob_r = (height * 0.36).clamp(7.0, 11.0);
    let rail = Rect::from_min_max(
        pos2(rect.left() + knob_r, rect.center().y - 3.0),
        pos2(rect.right() - knob_r, rect.center().y + 3.0),
    );
    let snap = |v: f32| {
        let v = if step > 0.0 { lo + ((v - lo) / step).round() * step } else { v };
        v.clamp(lo, hi)
    };

    if let Some(pointer) = response.interact_pointer_pos() {
        let t = ((pointer.x - rail.left()) / rail.width().max(1.0)).clamp(0.0, 1.0);
        let v = snap(lo + t * (hi - lo));
        if v != *value {
            *value = v;
            response.mark_changed();
        }
    }
    if response.has_focus() {
        let (down, up) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp),
            )
        });
        let delta = if step > 0.0 { step } else { (hi - lo) / 100.0 };
        let v = snap(*value + if up { delta } else { 0.0 } - if down { delta } else { 0.0 });
        if v != *value {
            *value = v;
            response.mark_changed();
        }
    }
    response.widget_info(|| WidgetInfo::slider(enabled, f64::from(*value), ""));

    if ui.is_rect_visible(rect) {
        let t = if hi > lo { ((*value - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
        let accent = if enabled { c.accent } else { c.border_strong };
        let painter = ui.painter();
        painter.rect_filled(rail, CornerRadius::same(3), c.control_active);
        let filled = Rect::from_min_max(rail.min, pos2(egui::lerp(rail.left()..=rail.right(), t), rail.max.y));
        painter.rect_filled(filled, CornerRadius::same(3), accent);
        let knob = pos2(filled.right(), rail.center().y);
        let active = response.hovered() || response.dragged() || response.has_focus();
        if active && enabled {
            painter.circle_filled(knob, knob_r + 4.0, mix(c.surface, c.accent, 0.22));
        }
        painter.circle_filled(knob + vec2(0.0, 1.0), knob_r, Color32::from_black_alpha(40));
        painter.circle_filled(knob, knob_r, Color32::WHITE);
        painter.circle_stroke(
            knob,
            knob_r,
            Stroke::new(if active { 2.0 } else { 1.0 }, if active { accent } else { c.border_strong }),
        );
    }
    response
}

/// Label, current value and a slider underneath.
pub fn slider_row(
    ui: &mut Ui,
    label: &str,
    value_text: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    step: f32,
    hint: Option<&str>,
) -> Response {
    let c = theme::colors(ui);
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value_text).font(bold_font(ui, TextStyle::Body)).color(c.accent_text));
        });
    });
    ui.add_space(-4.0 * scale(ui));
    let response = slider(ui, value, range, step);
    let response = match hint {
        Some(hint) => response.on_hover_text(hint),
        None => response,
    };
    ui.add_space(2.0);
    response
}

// ---------------------------------------------------------------------------------------------
// Containers and text
// ---------------------------------------------------------------------------------------------

/// A rounded, bordered surface that groups related controls.
pub fn card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let c = theme::colors(ui);
    let margin = (14.0 * scale(ui)).round() as i8;
    egui::Frame::new()
        .fill(c.surface)
        .stroke(Stroke::new(1.0, c.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(margin))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

/// Bold title at the top of a card.
pub fn card_title(ui: &mut Ui, title: &str) {
    let c = theme::colors(ui);
    let font = FontId::new((font_size(ui, TextStyle::Body) * 1.08).round(), fonts::bold());
    ui.label(RichText::new(title).font(font).color(c.text));
}

/// Small, muted explanatory text.
pub fn caption(ui: &mut Ui, text: &str) -> Response {
    let c = theme::colors(ui);
    ui.add(egui::Label::new(RichText::new(text).text_style(TextStyle::Small).color(c.text_weak)).wrap())
}

/// Small coloured "pill" with a dot, used for the typing status.
pub fn status_pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let c = theme::colors(ui);
    let font = bold_font(ui, TextStyle::Small);
    let font_size = font.size;
    let galley = layout(ui, text, font, f32::INFINITY);
    let dot = 7.0 * scale(ui);
    let pad = vec2(10.0, 4.0) * scale(ui);
    let size = vec2(pad.x * 2.0 + dot + 6.0 + galley.size().x, galley.size().y + pad.y * 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(99), mix(c.surface, color, if c.dark { 0.22 } else { 0.14 }));
    painter.circle_filled(pos2(rect.left() + pad.x + dot / 2.0, rect.center().y), dot / 2.0, color);
    let text_color = if c.dark { mix(color, Color32::WHITE, 0.35) } else { mix(color, Color32::BLACK, 0.25) };
    let pos = text_pos(&galley, rect.left() + pad.x + dot + 6.0, rect.center().y, font_size);
    painter.galley(pos, galley, text_color);
    response
}

/// Keyboard-key look for shortcut hints.
pub fn keycap(ui: &mut Ui, text: &str) -> Response {
    let c = theme::colors(ui);
    let size = font_size(ui, TextStyle::Small);
    let galley = layout(ui, text, FontId::new(size, egui::FontFamily::Proportional), f32::INFINITY);
    let pad = vec2(6.0, 2.0) * scale(ui);
    let (rect, response) = ui.allocate_exact_size(galley.size() + 2.0 * pad, Sense::hover());
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(5), c.surface_alt, Stroke::new(1.0, c.border_strong), StrokeKind::Inside);
    painter.galley(text_pos(&galley, rect.min.x + pad.x, rect.center().y, size), galley, c.text);
    response
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warning,
    Danger,
}

/// A coloured message box. Returns `true` if its action button was clicked.
///
/// The icon, the text and the button are centred on the same line, also when the
/// text wraps onto several lines.
pub fn banner(ui: &mut Ui, tone: Tone, text: &str, action: Option<&str>) -> bool {
    let c = theme::colors(ui);
    let color = match tone {
        Tone::Info => c.accent,
        Tone::Warning => c.warning,
        Tone::Danger => c.danger,
    };
    let mut clicked = false;
    egui::Frame::new()
        .fill(mix(c.surface, color, if c.dark { 0.14 } else { 0.08 }))
        .stroke(Stroke::new(1.0, mix(c.surface, color, 0.45)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let width = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let size = font_size(ui, TextStyle::Body);
            let icon = size + 2.0;
            let button = action.map(Button::new);
            let button_size = button.as_ref().map_or(Vec2::ZERO, |b| b.size(ui));
            let text_x = icon + gap;
            let text_w = (width - text_x - if action.is_some() { button_size.x + 2.0 * gap } else { 0.0 }).max(80.0);
            let galley = layout(ui, text, FontId::new(size, egui::FontFamily::Proportional), text_w);

            // Lay the row out by hand: egui's horizontal layout would put the text at the top of the row.
            let height = galley.size().y.max(ui.spacing().interact_size.y);
            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), text));
            let center_y = rect.center().y;

            let icon_center = pos2(rect.left() + icon / 2.0, center_y);
            ui.painter().circle_filled(icon_center, icon / 2.0, color);
            let mark_size = icon * 0.72;
            let mark = if tone == Tone::Info { "i" } else { "!" };
            let mark = layout(ui, mark, FontId::new(mark_size, fonts::bold()), f32::INFINITY);
            let pos = text_pos(&mark, icon_center.x - mark.size().x / 2.0, center_y, mark_size);
            ui.painter().galley(pos, mark, Color32::WHITE);

            ui.painter().galley(text_pos(&galley, rect.left() + text_x, center_y, size), galley, c.text);

            if let Some(button) = button {
                let min = pos2(rect.right() - button_size.x, center_y - button_size.y / 2.0);
                let mut slot = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(min, button_size)));
                clicked = button.show(&mut slot).clicked();
            }
        });
    clicked
}

/// Accent colour presets: (name, RGB).
pub const ACCENT_PRESETS: [(&str, [u8; 3]); 12] = [
    ("AutoKey Blue", crate::settings::DEFAULT_ACCENT),
    ("Sky", [0x02, 0x84, 0xC7]),
    ("Teal", [0x0D, 0x94, 0x88]),
    ("Green", [0x16, 0xA3, 0x4A]),
    ("Lime", [0x65, 0xA3, 0x0D]),
    ("Amber", [0xD9, 0x77, 0x06]),
    ("Orange", [0xEA, 0x58, 0x0C]),
    ("Red", [0xDC, 0x26, 0x26]),
    ("Pink", [0xDB, 0x27, 0x77]),
    ("Purple", [0x93, 0x33, 0xEA]),
    ("Indigo", [0x4F, 0x46, 0xE5]),
    ("Graphite", [0x52, 0x5B, 0x6A]),
];

/// Round colour swatches plus a custom colour picker.
pub fn accent_picker(ui: &mut Ui, value: &mut [u8; 3]) {
    let c = theme::colors(ui);
    let size = (30.0 * scale(ui)).round();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0) * scale(ui);
        for (name, rgb) in ACCENT_PRESETS {
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
            let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            let selected = *value == rgb;
            let center = rect.center();
            let radius = size / 2.0 - 4.0;
            let painter = ui.painter();
            if selected {
                painter.circle_stroke(center, radius + 3.0, Stroke::new(2.0, color));
            } else if response.hovered() {
                painter.circle_stroke(center, radius + 3.0, Stroke::new(1.5, c.border_strong));
            }
            painter.circle_filled(center, radius, color);
            if selected {
                let on = Colors::new(c.dark, color).on_accent;
                let s = radius * 0.5;
                let pts = [
                    pos2(center.x - s, center.y),
                    pos2(center.x - s * 0.3, center.y + s * 0.7),
                    pos2(center.x + s, center.y - s * 0.6),
                ];
                painter.line_segment([pts[0], pts[1]], Stroke::new(2.0, on));
                painter.line_segment([pts[1], pts[2]], Stroke::new(2.0, on));
            }
            if response.clicked() {
                *value = rgb;
            }
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, name));
            response.on_hover_text(name);
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        egui::widgets::color_picker::color_edit_button_srgb(ui, value);
        let is_preset = ACCENT_PRESETS.iter().any(|(_, rgb)| rgb == value);
        ui.label(if is_preset { "Custom colour…" } else { "Custom colour" });
        ui.label(
            RichText::new(format!("#{:02X}{:02X}{:02X}", value[0], value[1], value[2])).color(c.text_weak).monospace(),
        );
    });
}

/// Thin progress bar in the accent colour.
pub fn progress_bar(ui: &mut Ui, fraction: f32) -> Response {
    let c = theme::colors(ui);
    let height = (6.0 * scale(ui)).round().max(5.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let radius = CornerRadius::same((height / 2.0) as u8);
    ui.painter().rect_filled(rect, radius, c.control_active);
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction > 0.0 {
        let fill = Rect::from_min_size(rect.min, vec2((rect.width() * fraction).max(height), height));
        ui.painter().rect_filled(fill, radius, c.accent);
    }
    response
}

/// Paints an image texture with rounded corners.
pub fn logo(ui: &mut Ui, texture: &egui::TextureHandle, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    egui::Image::new((texture.id(), Vec2::splat(size))).paint_at(ui, rect);
    response
}
