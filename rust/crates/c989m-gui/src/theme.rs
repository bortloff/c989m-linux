//! High-contrast dark charcoal + Electric Cyan + Cloud Nine Magenta visual theme,
//! embedded OFL/DejaVu typography, and crisp geometric vector icons.

#![allow(dead_code)]

use std::f32::consts::TAU;
use std::sync::{Arc, LazyLock};

use c989m_core::Rgb;
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2,
    Rect, Stroke, StrokeKind, Style, TextStyle, Vec2, Visuals, pos2, vec2,
};

// ---------------------------------------------------------------------------
// Surface & border tokens (DESIGN.md §3.1)
// ---------------------------------------------------------------------------

/// App window backdrop & keyboard stage (`#12151B`).
pub const BG_CANVAS: Color32 = Color32::from_rgb(0x12, 0x15, 0x1B);
/// Left navigation rail, sidebars, inspector cards (`#1A1F28`).
pub const BG_PANEL: Color32 = Color32::from_rgb(0x1A, 0x1F, 0x28);
/// Interactive cards, dropdowns, modal surfaces, segmented controls (`#232A36`).
pub const BG_ELEVATED: Color32 = Color32::from_rgb(0x23, 0x2A, 0x36);
/// Hovered interactive surfaces (`#2C3545`).
pub const BG_ELEVATED_HOVER: Color32 = Color32::from_rgb(0x2C, 0x35, 0x45);
/// Panel dividers & inactive keycap borders (`#2E3748`).
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x2E, 0x37, 0x48);
/// Focused inputs & hovered keycap edges (`#46536A`).
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x46, 0x53, 0x6A);

// ---------------------------------------------------------------------------
// Keycap tokens
// ---------------------------------------------------------------------------

/// Keycap lower bevel / skirt (`#262D3B`).
pub const KEYCAP_BASE: Color32 = Color32::from_rgb(0x26, 0x2D, 0x3B);
/// Keycap top face (`#313A4B`).
pub const KEYCAP_FACE: Color32 = Color32::from_rgb(0x31, 0x3A, 0x4B);
/// Firmware-locked keycap face (`LFn`, `Backlight`, `RFn`) (`#3A232B`).
pub const KEYCAP_LOCKED: Color32 = Color32::from_rgb(0x3A, 0x23, 0x2B);
/// Subtle crimson border for locked firmware keys (`#F43F5E`).
pub const KEYCAP_LOCKED_BORDER: Color32 = Color32::from_rgb(0xF4, 0x3F, 0x5E);

// ---------------------------------------------------------------------------
// Typography tokens
// ---------------------------------------------------------------------------

/// Headings, keycap legends, primary labels (`#F1F5F9`).
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF1, 0xF5, 0xF9);
/// Subtitles, metadata, inactive tabs (`#A5B2C6`).
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xA5, 0xB2, 0xC6);
/// Hints, matrix coordinates, disabled text (`#6E7B91`).
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x6E, 0x7B, 0x91);
/// Dark foreground legend color used on high-luminance LED keycaps (`#0F172A`).
pub const TEXT_DARK: Color32 = Color32::from_rgb(0x0F, 0x17, 0x2A);

// ---------------------------------------------------------------------------
// Signature accents & semantic status tokens
// ---------------------------------------------------------------------------

/// Active nav indicator, selected keycap glow ring, sliders, focus states (`#22D3EE`).
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(0x22, 0xD3, 0xEE);
/// Cloud Nine signature accent: staged edits, Fn layer, primary Apply CTA (`#E040FB`).
pub const ACCENT_MAGENTA: Color32 = Color32::from_rgb(0xE0, 0x40, 0xFB);
/// Connected / Ready / Verified badges (`#34D399`).
pub const STATUS_OK: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
/// Warnings, BPF patch missing, pending changes (`#FBBF24`).
pub const STATUS_WARN: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);
/// Validation errors, permission denied, destructive confirm (`#F87171`).
pub const STATUS_ERR: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);

// ---------------------------------------------------------------------------
// Embedded fonts
// ---------------------------------------------------------------------------

const FONT_REGULAR_BYTES: &[u8] = include_bytes!("../../../assets/fonts/FiraSans-Regular.ttf");
const FONT_SEMIBOLD_BYTES: &[u8] = include_bytes!("../../../assets/fonts/FiraSans-SemiBold.ttf");
const FONT_MONO_BYTES: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSansMono.ttf");

/// Custom font family name for SemiBold headings and keycap legends.
pub const FONT_FAMILY_SEMIBOLD: &str = "semibold";

/// Cached [`FontFamily`] handle avoiding ~200 per-frame `Arc<str>` heap allocations across keycaps & chrome.
static SEMIBOLD_FAMILY: LazyLock<FontFamily> =
    LazyLock::new(|| FontFamily::Name(Arc::from(FONT_FAMILY_SEMIBOLD)));

/// Build a proportional Regular [`FontId`].
pub fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// Build a SemiBold [`FontId`] for headings, pill CTAs, and crisp keycap legends.
pub fn font_semibold(size: f32) -> FontId {
    FontId::new(size, SEMIBOLD_FAMILY.clone())
}

/// Build a Monospace [`FontId`] for hex codes, slot coordinates, diffs, and shell commands.
pub fn font_mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Convert [`c989m_core::Rgb`] into an opaque [`Color32`].
pub const fn rgb_to_color32(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

/// Convert [`Color32`] into [`c989m_core::Rgb`].
pub const fn color32_to_rgb(c: Color32) -> Rgb {
    Rgb::new(c.r(), c.g(), c.b())
}

/// Return a tinted translucent background derived from an accent/status color.
pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

/// Choose a high-contrast foreground text color (`TEXT_DARK` or `TEXT_PRIMARY`) for `bg`.
pub fn contrast_text_for(bg: Color32) -> Color32 {
    // Perceived sRGB relative luminance approximation (ITU-R BT.709).
    let luma = 0.2126 * f32::from(bg.r()) + 0.7152 * f32::from(bg.g()) + 0.0722 * f32::from(bg.b());
    if luma >= 145.0 {
        TEXT_DARK
    } else {
        TEXT_PRIMARY
    }
}

/// Install embedded fonts and the custom dark charcoal + cyan/magenta theme on `ctx`.
pub fn apply_theme(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    fonts.font_data.insert(
        "fira_regular".to_owned(),
        Arc::new(FontData::from_static(FONT_REGULAR_BYTES)),
    );
    fonts.font_data.insert(
        "fira_semibold".to_owned(),
        Arc::new(FontData::from_static(FONT_SEMIBOLD_BYTES)),
    );
    fonts.font_data.insert(
        "dejavu_mono".to_owned(),
        Arc::new(FontData::from_static(FONT_MONO_BYTES)),
    );

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "fira_regular".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "dejavu_mono".to_owned());
    fonts.families.insert(
        SEMIBOLD_FAMILY.clone(),
        vec!["fira_semibold".to_owned(), "fira_regular".to_owned()],
    );

    ctx.set_fonts(fonts);

    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_ELEVATED;
    visuals.faint_bg_color = BG_CANVAS;
    visuals.extreme_bg_color = BG_CANVAS;
    visuals.code_bg_color = BG_CANVAS;
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.selection.bg_fill = with_alpha(ACCENT_CYAN, 48);
    visuals.selection.stroke = Stroke::new(1.2_f32, ACCENT_CYAN);
    visuals.hyperlink_color = ACCENT_CYAN;
    visuals.warn_fg_color = STATUS_WARN;
    visuals.error_fg_color = STATUS_ERR;

    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(3);

    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.weak_bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(3);

    visuals.widgets.hovered.bg_fill = BG_ELEVATED_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_ELEVATED_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.2_f32, ACCENT_CYAN);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(3);

    visuals.widgets.active.bg_fill = with_alpha(ACCENT_CYAN, 36);
    visuals.widgets.active.weak_bg_fill = with_alpha(ACCENT_CYAN, 36);
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, ACCENT_CYAN);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, TEXT_PRIMARY);
    visuals.widgets.active.corner_radius = CornerRadius::same(3);

    visuals.widgets.open.bg_fill = BG_ELEVATED_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_ELEVATED_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::same(3);

    let mut style = Style {
        visuals,
        ..Style::default()
    };

    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.menu_margin = egui::Margin::same(8);
    style.spacing.indent = 16.0;
    style.spacing.interact_size = vec2(36.0, 28.0);
    style.spacing.slider_width = 160.0;
    style.spacing.combo_width = 150.0;

    style
        .text_styles
        .insert(TextStyle::Heading, font_semibold(18.0));
    style
        .text_styles
        .insert(TextStyle::Body, font_regular(13.5));
    style
        .text_styles
        .insert(TextStyle::Button, font_semibold(13.0));
    style
        .text_styles
        .insert(TextStyle::Small, font_regular(11.5));
    style
        .text_styles
        .insert(TextStyle::Monospace, font_mono(12.5));

    ctx.set_style(style);
}

// ---------------------------------------------------------------------------
// Crisp geometric vector icons (zero raw Unicode emoji chrome)
// ---------------------------------------------------------------------------

/// Geometric vector icons painted directly with [`egui::Painter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconKind {
    /// Cloud Nine split-arch monogram mark.
    Brand,
    /// Stacked profile cards icon.
    Profiles,
    /// Split keyboard grid icon.
    Layout,
    /// Radial sun / LED glow icon.
    Lighting,
    /// Concentric notched Smart Wheel dial icon.
    Wheel,
    /// Crosshair / matrix probe target icon.
    Probe,
    /// Precision gear / system icon.
    System,
    /// Padlock icon for firmware-locked keys.
    Lock,
    /// Checkmark icon.
    Check,
    /// Warning triangle icon.
    Warning,
    /// Error circle-X icon.
    Error,
    /// Clipboard copy overlapping rectangles icon.
    Copy,
    /// Curved undo arrow icon.
    Undo,
    /// Circular refresh arrow icon.
    Refresh,
    /// Lightning bolt flash / apply icon.
    Flash,
}

/// Paint a crisp geometric vector icon centered inside `rect`.
pub fn paint_icon(painter: &Painter, rect: Rect, icon: IconKind, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let stroke = Stroke::new((s * 0.095).clamp(1.3, 2.2), color);
    let thin = Stroke::new((s * 0.075).clamp(1.1, 1.8), color);

    match icon {
        IconKind::Brand
        | IconKind::Profiles
        | IconKind::Layout
        | IconKind::Lighting
        | IconKind::Wheel
        | IconKind::Probe
        | IconKind::System => paint_nav_icon(painter, c, s, icon, color, stroke, thin),
        IconKind::Lock | IconKind::Check | IconKind::Warning | IconKind::Error => {
            paint_status_icon(painter, c, s, icon, color, stroke);
        }
        IconKind::Copy | IconKind::Undo | IconKind::Refresh | IconKind::Flash => {
            paint_utility_icon(painter, c, s, icon, stroke, thin);
        }
    }
}

fn paint_spokes(painter: &Painter, c: Pos2, count: usize, r0: f32, r1: f32, stroke: Stroke) {
    for i in 0..count {
        let angle = (i as f32 / count as f32) * TAU;
        let dir = vec2(angle.cos(), angle.sin());
        painter.line_segment([c + dir * r0, c + dir * r1], stroke);
    }
}

fn paint_nav_icon(
    painter: &Painter,
    c: Pos2,
    s: f32,
    icon: IconKind,
    color: Color32,
    stroke: Stroke,
    thin: Stroke,
) {
    match icon {
        IconKind::Brand => {
            let sz = vec2(s * 0.38, s * 0.24);
            let left = Rect::from_center_size(pos2(c.x - s * 0.22, c.y), sz);
            let right = Rect::from_center_size(pos2(c.x + s * 0.22, c.y), sz);
            painter.rect(
                left,
                CornerRadius::same(3),
                with_alpha(ACCENT_CYAN, 40),
                Stroke::new(1.6_f32, ACCENT_CYAN),
                StrokeKind::Inside,
            );
            painter.rect(
                right,
                CornerRadius::same(3),
                with_alpha(ACCENT_MAGENTA, 40),
                Stroke::new(1.6_f32, ACCENT_MAGENTA),
                StrokeKind::Inside,
            );
        }
        IconKind::Profiles => {
            let sz = vec2(s * 0.56, s * 0.64);
            let front = Rect::from_center_size(pos2(c.x - s * 0.06, c.y + s * 0.06), sz);
            let back = Rect::from_center_size(pos2(c.x + s * 0.08, c.y - s * 0.08), sz);
            painter.rect_stroke(back, CornerRadius::same(3), thin, StrokeKind::Inside);
            painter.rect(
                front,
                CornerRadius::same(3),
                BG_PANEL,
                stroke,
                StrokeKind::Inside,
            );
            for (dy, rpad) in [(0.22, 0.12), (0.40, 0.20)] {
                painter.line_segment(
                    [
                        pos2(front.left() + s * 0.12, front.top() + s * dy),
                        pos2(front.right() - s * rpad, front.top() + s * dy),
                    ],
                    thin,
                );
            }
        }
        IconKind::Layout => {
            let body = Rect::from_center_size(c, vec2(s * 0.82, s * 0.54));
            painter.rect_stroke(body, CornerRadius::same(3), stroke, StrokeKind::Inside);
            let inner = body.shrink(s * 0.10);
            let (cw, rh) = (inner.width() / 4.0, inner.height() / 2.0);
            for r in 0..2 {
                for col in 0..4 {
                    let k = Rect::from_min_size(
                        pos2(
                            inner.left() + col as f32 * cw + 1.5,
                            inner.top() + r as f32 * rh + 1.5,
                        ),
                        vec2((cw - 3.0).max(2.0), (rh - 3.0).max(2.0)),
                    );
                    painter.rect_filled(k, CornerRadius::same(1), color);
                }
            }
        }
        IconKind::Lighting => {
            painter.circle_stroke(c, s * 0.20, stroke);
            paint_spokes(painter, c, 8, s * 0.30, s * 0.44, stroke);
        }
        IconKind::Wheel => {
            painter.circle_stroke(c, s * 0.38, stroke);
            painter.circle_stroke(c, s * 0.15, thin);
            for i in 0..4 {
                let angle = (i as f32 / 4.0) * TAU + TAU / 8.0;
                let dir = vec2(angle.cos(), angle.sin());
                painter.circle_filled(c + dir * (s * 0.38), (s * 0.08).max(1.8), color);
            }
        }
        IconKind::Probe => {
            painter.circle_stroke(c, s * 0.30, stroke);
            painter.circle_filled(c, (s * 0.07).max(1.5), color);
            paint_spokes(painter, c, 4, s * 0.18, s * 0.46, stroke);
        }
        IconKind::System => {
            painter.circle_stroke(c, s * 0.28, stroke);
            painter.circle_stroke(c, s * 0.11, thin);
            paint_spokes(painter, c, 6, s * 0.28, s * 0.42, stroke);
        }
        IconKind::Lock
        | IconKind::Check
        | IconKind::Warning
        | IconKind::Error
        | IconKind::Copy
        | IconKind::Undo
        | IconKind::Refresh
        | IconKind::Flash => {}
    }
}

fn paint_status_icon(
    painter: &Painter,
    c: Pos2,
    s: f32,
    icon: IconKind,
    color: Color32,
    stroke: Stroke,
) {
    match icon {
        IconKind::Lock => {
            let body = Rect::from_center_size(pos2(c.x, c.y + s * 0.14), vec2(s * 0.56, s * 0.42));
            painter.rect_stroke(body, CornerRadius::same(2), stroke, StrokeKind::Inside);
            let shackle_r = s * 0.16;
            let shackle_c = pos2(c.x, body.top());
            let pts: Vec<Pos2> = (0..=10)
                .map(|i| {
                    let a = std::f32::consts::PI + (i as f32 / 10.0) * std::f32::consts::PI;
                    pos2(
                        shackle_c.x + a.cos() * shackle_r,
                        shackle_c.y + a.sin() * shackle_r,
                    )
                })
                .collect();
            painter.add(egui::Shape::line(pts, stroke));
        }
        IconKind::Check => {
            let pts = vec![
                pos2(c.x - s * 0.34, c.y + s * 0.02),
                pos2(c.x - s * 0.08, c.y + s * 0.28),
                pos2(c.x + s * 0.36, c.y - s * 0.26),
            ];
            painter.add(egui::Shape::line(pts, stroke));
        }
        IconKind::Warning => {
            let top = pos2(c.x, c.y - s * 0.36);
            let bl = pos2(c.x - s * 0.38, c.y + s * 0.32);
            let br = pos2(c.x + s * 0.38, c.y + s * 0.32);
            painter.add(egui::Shape::closed_line(vec![top, br, bl], stroke));
            painter.line_segment(
                [pos2(c.x, c.y - s * 0.10), pos2(c.x, c.y + s * 0.10)],
                stroke,
            );
            painter.circle_filled(pos2(c.x, c.y + s * 0.21), (s * 0.05).max(1.2), color);
        }
        IconKind::Error => {
            painter.circle_stroke(c, s * 0.38, stroke);
            let d = s * 0.18;
            painter.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], stroke);
            painter.line_segment([pos2(c.x + d, c.y - d), pos2(c.x - d, c.y + d)], stroke);
        }
        IconKind::Brand
        | IconKind::Profiles
        | IconKind::Layout
        | IconKind::Lighting
        | IconKind::Wheel
        | IconKind::Probe
        | IconKind::System
        | IconKind::Copy
        | IconKind::Undo
        | IconKind::Refresh
        | IconKind::Flash => {}
    }
}

fn paint_utility_icon(
    painter: &Painter,
    c: Pos2,
    s: f32,
    icon: IconKind,
    stroke: Stroke,
    thin: Stroke,
) {
    match icon {
        IconKind::Copy => {
            let sz = vec2(s * 0.48, s * 0.56);
            let front = Rect::from_center_size(pos2(c.x - s * 0.08, c.y + s * 0.08), sz);
            let back = Rect::from_center_size(pos2(c.x + s * 0.10, c.y - s * 0.10), sz);
            painter.rect_stroke(back, CornerRadius::same(2), thin, StrokeKind::Inside);
            painter.rect(
                front,
                CornerRadius::same(2),
                BG_ELEVATED,
                stroke,
                StrokeKind::Inside,
            );
        }
        IconKind::Undo => {
            let r = s * 0.28;
            let pts: Vec<Pos2> = (0..=10)
                .map(|i| {
                    let a = -std::f32::consts::FRAC_PI_2
                        - (i as f32 / 10.0) * std::f32::consts::PI * 1.25;
                    pos2(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            painter.add(egui::Shape::line(pts, stroke));
            let tip = pos2(c.x - s * 0.02, c.y - r);
            painter.line_segment([tip, tip + vec2(s * 0.16, -s * 0.12)], stroke);
            painter.line_segment([tip, tip + vec2(s * 0.16, s * 0.14)], stroke);
        }
        IconKind::Refresh => {
            let r = s * 0.32;
            let pts: Vec<Pos2> = (0..=14)
                .map(|i| {
                    let a = -0.5 + (i as f32 / 14.0) * TAU * 0.78;
                    pos2(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            if let Some(&end) = pts.last() {
                painter.add(egui::Shape::line(pts, stroke));
                painter.line_segment([end, end + vec2(-s * 0.16, -s * 0.06)], stroke);
                painter.line_segment([end, end + vec2(-s * 0.04, -s * 0.18)], stroke);
            }
        }
        IconKind::Flash => {
            let pts = vec![
                pos2(c.x + s * 0.06, c.y - s * 0.40),
                pos2(c.x - s * 0.24, c.y + s * 0.04),
                pos2(c.x + s * 0.02, c.y + s * 0.04),
                pos2(c.x - s * 0.08, c.y + s * 0.40),
                pos2(c.x + s * 0.26, c.y - s * 0.06),
                pos2(c.x - s * 0.02, c.y - s * 0.06),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        IconKind::Brand
        | IconKind::Profiles
        | IconKind::Layout
        | IconKind::Lighting
        | IconKind::Wheel
        | IconKind::Probe
        | IconKind::System
        | IconKind::Lock
        | IconKind::Check
        | IconKind::Warning
        | IconKind::Error => {}
    }
}

/// Reserve an `icon_size × icon_size` rect and paint `icon` inside it.
pub fn inline_icon(ui: &mut egui::Ui, icon: IconKind, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    paint_icon(ui.painter(), rect, icon, color);
}
