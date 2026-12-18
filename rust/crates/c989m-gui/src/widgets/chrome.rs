//! Shared UI primitive kit composed by all views (`section_card`, `pill_button`,
//! `segmented_toggle`, `status_badge`, `step_bar`, `nav_rail_button`).

#![allow(dead_code)]

use egui::{
    Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::theme::{self, IconKind};

/// Render a structured section card with dark panel surface, subtle border, and title header.
pub fn section_card<R>(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let outer_avail = ui.available_width();
    Frame::NONE
        .fill(theme::BG_PANEL)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            let inner_w = if outer_avail.is_finite() {
                (outer_avail - 30.0).max(120.0)
            } else {
                ui.available_width().max(120.0)
            };
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(title)
                        .font(theme::font_semibold(14.5))
                        .color(theme::TEXT_PRIMARY),
                );
                if let Some(sub) = subtitle {
                    ui.label(
                        RichText::new(sub)
                            .font(theme::font_regular(12.0))
                            .color(theme::TEXT_MUTED),
                    );
                }
            });
            ui.add_space(6.0);
            add_contents(ui)
        })
        .inner
}

/// Render an elevated inner surface card without a header.
pub fn surface_card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::NONE
        .fill(theme::BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, add_contents)
        .inner
}

/// Visual tone for [`pill_button`] and [`pill_icon_button`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillStyle {
    /// Neutral elevated button.
    Secondary,
    /// Electric Cyan primary/selected CTA.
    PrimaryCyan,
    /// Cloud Nine Magenta primary Apply / mutation CTA.
    PrimaryMagenta,
    /// Crimson destructive action button.
    Danger,
    /// Low-emphasis ghost button.
    Ghost,
}

/// Render a rounded pill button following the hardware studio visual language.
pub fn pill_button(
    ui: &mut Ui,
    label: &str,
    style: PillStyle,
    selected: bool,
    enabled: bool,
) -> Response {
    let (bg, border, text_color) = pill_colors(style, selected, enabled);
    let button = egui::Button::new(
        RichText::new(label)
            .font(theme::font_semibold(12.5))
            .color(text_color),
    )
    .fill(bg)
    .stroke(Stroke::new(1.0_f32, border))
    .corner_radius(CornerRadius::same(14))
    .min_size(vec2(0.0, 28.0));

    ui.add_enabled(enabled, button)
}

/// Render a rounded pill button with a leading geometric vector icon.
pub fn pill_icon_button(
    ui: &mut Ui,
    icon: IconKind,
    label: &str,
    style: PillStyle,
    enabled: bool,
) -> Response {
    let (base_bg, border, text_color) = pill_colors(style, false, enabled);
    let font = theme::font_semibold(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, text_color);
    let icon_size = 14.0;
    let gap = 6.0;
    let pad_x = 12.0;
    let desired = vec2(pad_x * 2.0 + icon_size + gap + galley.size().x, 28.0);

    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        let fill = if enabled && response.hovered() {
            brighten(base_bg, 14)
        } else {
            base_bg
        };
        let stroke_color = if enabled && response.hovered() {
            brighten(border, 24)
        } else {
            border
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(14),
            fill,
            Stroke::new(1.0_f32, stroke_color),
            StrokeKind::Inside,
        );
        let icon_rect = egui::Rect::from_center_size(
            pos2(rect.left() + pad_x + icon_size * 0.5, rect.center().y),
            Vec2::splat(icon_size),
        );
        theme::paint_icon(ui.painter(), icon_rect, icon, text_color);
        ui.painter().galley(
            pos2(
                icon_rect.right() + gap,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            text_color,
        );
    }

    response
}

fn pill_colors(style: PillStyle, selected: bool, enabled: bool) -> (Color32, Color32, Color32) {
    if !enabled {
        return (theme::BG_PANEL, theme::BORDER_SUBTLE, theme::TEXT_MUTED);
    }
    match style {
        PillStyle::Secondary => {
            if selected {
                (
                    theme::with_alpha(theme::ACCENT_CYAN, 38),
                    theme::ACCENT_CYAN,
                    theme::TEXT_PRIMARY,
                )
            } else {
                (
                    theme::BG_ELEVATED,
                    theme::BORDER_SUBTLE,
                    theme::TEXT_PRIMARY,
                )
            }
        }
        PillStyle::PrimaryCyan => (theme::ACCENT_CYAN, theme::ACCENT_CYAN, theme::TEXT_DARK),
        PillStyle::PrimaryMagenta => (
            theme::ACCENT_MAGENTA,
            theme::ACCENT_MAGENTA,
            theme::TEXT_PRIMARY,
        ),
        PillStyle::Danger => (
            theme::with_alpha(theme::STATUS_ERR, 36),
            theme::STATUS_ERR,
            theme::STATUS_ERR,
        ),
        PillStyle::Ghost => {
            if selected {
                (
                    theme::BG_ELEVATED,
                    theme::BORDER_STRONG,
                    theme::TEXT_PRIMARY,
                )
            } else {
                (
                    Color32::TRANSPARENT,
                    theme::BORDER_SUBTLE,
                    theme::TEXT_SECONDARY,
                )
            }
        }
    }
}

fn brighten(c: Color32, delta: u8) -> Color32 {
    if c.a() == 0 {
        return theme::BG_ELEVATED;
    }
    Color32::from_rgba_unmultiplied(
        c.r().saturating_add(delta),
        c.g().saturating_add(delta),
        c.b().saturating_add(delta),
        c.a(),
    )
}

/// Render a segmented pill toggle (e.g., `Top Layer` vs `Fn Layer`).
/// Returns `Some(new_value)` when the user clicks a different option.
pub fn segmented_toggle<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: T,
    options: &[(T, &str, Color32)],
) -> Option<T> {
    let mut picked = None;
    Frame::NONE
        .fill(theme::BG_CANVAS)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for &(value, label, accent) in options {
                    let active = value == current;
                    let fill = if active {
                        theme::with_alpha(accent, 42)
                    } else {
                        Color32::TRANSPARENT
                    };
                    let stroke = if active {
                        Stroke::new(1.0_f32, accent)
                    } else {
                        Stroke::NONE
                    };
                    let fg = if active {
                        theme::TEXT_PRIMARY
                    } else {
                        theme::TEXT_SECONDARY
                    };
                    let resp = ui.add(
                        egui::Button::new(
                            RichText::new(label)
                                .font(theme::font_semibold(12.0))
                                .color(fg),
                        )
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(13))
                        .min_size(vec2(0.0, 24.0)),
                    );
                    if resp.clicked() && !active {
                        picked = Some(value);
                    }
                }
            });
        });
    picked
}

/// Semantic color tone for [`status_badge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    /// Muted neutral pill.
    Neutral,
    /// Healthy / connected / verified green.
    Ok,
    /// Setup warning amber.
    Warn,
    /// Error / disconnected red.
    Error,
    /// Electric Cyan info badge.
    Cyan,
    /// Cloud Nine Magenta pending-diff badge.
    Magenta,
}

/// Render a compact status pill with leading dot indicator.
pub fn status_badge(ui: &mut Ui, label: &str, tone: BadgeTone, clickable: bool) -> Response {
    let accent = match tone {
        BadgeTone::Neutral => theme::TEXT_SECONDARY,
        BadgeTone::Ok => theme::STATUS_OK,
        BadgeTone::Warn => theme::STATUS_WARN,
        BadgeTone::Error => theme::STATUS_ERR,
        BadgeTone::Cyan => theme::ACCENT_CYAN,
        BadgeTone::Magenta => theme::ACCENT_MAGENTA,
    };

    let font = theme::font_semibold(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, theme::TEXT_PRIMARY);
    let dot_r = 3.5;
    let pad_x = 10.0;
    let gap = 7.0;
    let desired = vec2(pad_x * 2.0 + dot_r * 2.0 + gap + galley.size().x, 26.0);
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        let alpha = if clickable && response.hovered() {
            46
        } else {
            28
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(13),
            theme::with_alpha(accent, alpha),
            Stroke::new(1.0_f32, theme::with_alpha(accent, 140)),
            StrokeKind::Inside,
        );
        let dot_center = pos2(rect.left() + pad_x + dot_r, rect.center().y);
        ui.painter().circle_filled(dot_center, dot_r, accent);
        ui.painter().galley(
            pos2(
                dot_center.x + dot_r + gap,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            theme::TEXT_PRIMARY,
        );
    }

    response
}

/// Render a discrete stepped control bar (used for Brightness `0..=6` and Speed `0..=9`).
/// Returns `Some(new_value)` when clicked or dragged to a different step.
pub fn step_bar(
    ui: &mut Ui,
    label: &str,
    value: u8,
    min: u8,
    max: u8,
    accent: Color32,
) -> Option<u8> {
    step_bar_enabled(ui, label, value, min, max, accent, true)
}

/// Render a discrete stepped control bar that can be visually and interactively disabled.
pub fn step_bar_enabled(
    ui: &mut Ui,
    label: &str,
    value: u8,
    min: u8,
    max: u8,
    accent: Color32,
    enabled: bool,
) -> Option<u8> {
    let mut changed = None;
    let steps = usize::from(max.saturating_sub(min)) + 1;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(label)
                    .font(theme::font_semibold(12.5))
                    .color(if enabled {
                        theme::TEXT_SECONDARY
                    } else {
                        theme::TEXT_MUTED
                    }),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let readout = if enabled {
                    format!("{value} / {max}")
                } else {
                    "N/A".to_owned()
                };
                ui.label(
                    RichText::new(readout)
                        .font(theme::font_mono(11.5))
                        .color(if enabled {
                            theme::TEXT_PRIMARY
                        } else {
                            theme::TEXT_MUTED
                        }),
                );
            });
        });

        let bar_height = 22.0;
        let width = ui.available_width().max(120.0);
        let sense = if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, bar_height), sense);

        if enabled
            && (response.clicked() || response.dragged())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let t = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 0.9999);
            let idx = (t * steps as f32).floor() as u8;
            let next = min.saturating_add(idx).min(max);
            if next != value {
                changed = Some(next);
            }
        }

        if ui.is_rect_visible(rect) {
            paint_step_bar_segments(ui.painter(), rect, steps, min, value, accent, enabled);
        }
    });

    changed
}

fn paint_step_bar_segments(
    painter: &egui::Painter,
    rect: egui::Rect,
    steps: usize,
    min: u8,
    value: u8,
    accent: Color32,
    enabled: bool,
) {
    let gap = 3.0;
    let seg_w = (rect.width() - gap * (steps.saturating_sub(1) as f32)) / steps as f32;
    for i in 0..steps {
        let step_val = min + i as u8;
        let seg_rect = egui::Rect::from_min_size(
            pos2(rect.left() + i as f32 * (seg_w + gap), rect.top()),
            vec2(seg_w.max(4.0), rect.height()),
        );
        let active = step_val <= value;
        let is_current = step_val == value;
        let (fill, stroke, fg) = if !enabled {
            (
                theme::BG_PANEL,
                Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                theme::TEXT_MUTED,
            )
        } else if is_current {
            (
                accent,
                Stroke::new(1.0_f32, theme::TEXT_PRIMARY),
                theme::contrast_text_for(accent),
            )
        } else if active {
            (
                theme::with_alpha(accent, 110),
                Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                theme::TEXT_PRIMARY,
            )
        } else {
            (
                theme::BG_ELEVATED_HOVER,
                Stroke::new(1.0_f32, theme::BORDER_STRONG),
                theme::TEXT_SECONDARY,
            )
        };
        painter.rect(
            seg_rect,
            CornerRadius::same(4),
            fill,
            stroke,
            StrokeKind::Inside,
        );
        painter.text(
            seg_rect.center(),
            Align2::CENTER_CENTER,
            step_val.to_string(),
            theme::font_mono(10.5),
            fg,
        );
    }
}

/// Render a 44×44 geometric vector-icon navigation rail button with active cyan bar.
pub fn nav_rail_button(ui: &mut Ui, icon: IconKind, tooltip: &str, active: bool) -> Response {
    let size = vec2(44.0, 44.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());

    if ui.is_rect_visible(rect) {
        let fill = if active {
            theme::with_alpha(theme::ACCENT_CYAN, 28)
        } else if response.hovered() {
            theme::BG_ELEVATED
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if active {
            Stroke::new(1.0_f32, theme::with_alpha(theme::ACCENT_CYAN, 110))
        } else {
            Stroke::NONE
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(10),
            fill,
            stroke,
            StrokeKind::Inside,
        );

        if active {
            let bar = egui::Rect::from_min_size(
                pos2(rect.left() - 5.0, rect.top() + 8.0),
                vec2(3.0, rect.height() - 16.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), theme::ACCENT_CYAN);
        }

        let icon_color = if active {
            theme::ACCENT_CYAN
        } else if response.hovered() {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };
        let icon_rect = egui::Rect::from_center_size(rect.center(), Vec2::splat(22.0));
        theme::paint_icon(ui.painter(), icon_rect, icon, icon_color);
    }

    response.on_hover_text(tooltip)
}

/// Render a clean key-value metadata row (used in System & Probe inspectors).
pub fn key_value_row(ui: &mut Ui, label: &str, value: &str, mono: bool) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .font(theme::font_regular(12.5))
                .color(theme::TEXT_SECONDARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let font = if mono {
                theme::font_mono(12.0)
            } else {
                theme::font_semibold(12.5)
            };
            ui.label(RichText::new(value).font(font).color(theme::TEXT_PRIMARY));
        });
    });
}
