//! Cached HSV color wheel, value gradient bar, curated swatches, and synced Hex/RGB editor.

use std::f32::consts::PI;

use c989m_core::Rgb;
use egui::{
    Color32, ColorImage, CornerRadius, DragValue, Id, Mesh, Rect, RichText, Sense, Shape, Stroke,
    StrokeKind, TextEdit, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};

use crate::theme;

/// Resolution (width and height in pixels) of the cached anti-aliased HSV wheel texture.
const HSV_DISC_SIZE: usize = 256;

/// Outer radius inside the 256×256 texture (leaves a 4px anti-aliasing margin).
const HSV_DISC_RADIUS_PX: f32 = 124.0;

/// 8 curated hardware studio swatches (White, Cyan, Magenta, Red, Orange, Yellow, Green, Blue).
pub(crate) const CURATED_SWATCHES: [(&str, Rgb); 8] = [
    ("White", Rgb::new(0xFF, 0xFF, 0xFF)),
    ("Cyan", Rgb::new(0x22, 0xD3, 0xEE)),
    ("Magenta", Rgb::new(0xE0, 0x40, 0xFB)),
    ("Red", Rgb::new(0xFF, 0x2A, 0x4B)),
    ("Orange", Rgb::new(0xFF, 0x8A, 0x00)),
    ("Yellow", Rgb::new(0xFF, 0xD6, 0x00)),
    ("Green", Rgb::new(0x22, 0xE5, 0x68)),
    ("Blue", Rgb::new(0x29, 0x79, 0xFF)),
];

/// Output events produced by [`show_color_picker`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ColorPickerOutput {
    /// Emitted when the user picks or edits a new RGB color.
    pub color_changed: Option<Rgb>,
    /// Emitted when the optional `Full spectrum` toggle changes.
    pub rainbow_changed: Option<bool>,
}

/// Persistent per-widget HSV cache so dragging Value to 0 or choosing grayscale
/// preserves the user's hue and saturation reticle smoothly.
#[derive(Debug, Clone, Copy)]
struct HsvCache {
    h: f32,
    s: f32,
    v: f32,
    last_rgb: Rgb,
}

/// Persistent per-widget hex input text buffer.
#[derive(Debug, Clone)]
struct HexEditState {
    text: String,
    last_rgb: Rgb,
}

/// Convert 24-bit [`Rgb`] to `(hue_deg, saturation, value)` with `h ∈ [0, 360)`, `s, v ∈ [0, 1]`.
pub(crate) fn rgb_to_hsv(rgb: Rgb) -> (f32, f32, f32) {
    let red = f32::from(rgb.r) / 255.0;
    let green = f32::from(rgb.g) / 255.0;
    let blue = f32::from(rgb.b) / 255.0;

    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let delta = max - min;

    let val = max;
    let sat = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };

    let hue = if delta <= f32::EPSILON {
        0.0
    } else if (max - red).abs() <= f32::EPSILON {
        60.0 * (((green - blue) / delta).rem_euclid(6.0))
    } else if (max - green).abs() <= f32::EPSILON {
        60.0 * (((blue - red) / delta) + 2.0)
    } else {
        60.0 * (((red - green) / delta) + 4.0)
    };

    (
        hue.rem_euclid(360.0),
        sat.clamp(0.0, 1.0),
        val.clamp(0.0, 1.0),
    )
}

/// Convert `(hue_deg, saturation, value)` to 24-bit [`Rgb`].
pub(crate) fn hsv_to_rgb(hue_deg: f32, sat: f32, val: f32) -> Rgb {
    let hue = hue_deg.rem_euclid(360.0);
    let sat = sat.clamp(0.0, 1.0);
    let val = val.clamp(0.0, 1.0);

    let chroma = val * sat;
    let h_prime = hue / 60.0;
    let mid = chroma * (1.0 - ((h_prime % 2.0) - 1.0).abs());
    let match_val = val - chroma;

    let (r1, g1, b1) = if h_prime < 1.0 {
        (chroma, mid, 0.0)
    } else if h_prime < 2.0 {
        (mid, chroma, 0.0)
    } else if h_prime < 3.0 {
        (0.0, chroma, mid)
    } else if h_prime < 4.0 {
        (0.0, mid, chroma)
    } else if h_prime < 5.0 {
        (mid, 0.0, chroma)
    } else {
        (chroma, 0.0, mid)
    };

    let to_u8 =
        |channel: f32| -> u8 { ((channel + match_val).clamp(0.0, 1.0) * 255.0).round() as u8 };
    Rgb::new(to_u8(r1), to_u8(g1), to_u8(b1))
}

/// Generate the `256 × 256` anti-aliased RGBA HSV hue-saturation disc image once.
pub(crate) fn build_hsv_disc_image() -> ColorImage {
    let mut rgba = vec![0u8; HSV_DISC_SIZE * HSV_DISC_SIZE * 4];
    let center = HSV_DISC_SIZE as f32 * 0.5;
    let aa_width = 1.4 / HSV_DISC_RADIUS_PX;

    for py in 0..HSV_DISC_SIZE {
        let ny = (py as f32 + 0.5 - center) / HSV_DISC_RADIUS_PX;
        for px in 0..HSV_DISC_SIZE {
            let nx = (px as f32 + 0.5 - center) / HSV_DISC_RADIUS_PX;
            let r = nx.hypot(ny);
            if r >= 1.0 + aa_width {
                continue;
            }

            let alpha_f = if r <= 1.0 - aa_width {
                1.0
            } else {
                let t = ((1.0 + aa_width - r) / (2.0 * aa_width)).clamp(0.0, 1.0);
                // Smoothstep falloff for crisp circular rim anti-aliasing.
                t * t * (3.0 - 2.0 * t)
            };

            let hue = ny.atan2(nx).to_degrees().rem_euclid(360.0);
            let sat = r.min(1.0);
            let rgb = hsv_to_rgb(hue, sat, 1.0);

            let idx = (py * HSV_DISC_SIZE + px) * 4;
            rgba[idx] = rgb.r;
            rgba[idx + 1] = rgb.g;
            rgba[idx + 2] = rgb.b;
            rgba[idx + 3] = (alpha_f * 255.0).round() as u8;
        }
    }

    ColorImage::from_rgba_unmultiplied([HSV_DISC_SIZE, HSV_DISC_SIZE], &rgba)
}

/// Fetch or create the cached 256×256 HSV disc [`TextureHandle`] in `ctx` memory.
fn get_or_create_hsv_texture(ctx: &egui::Context) -> TextureHandle {
    let tex_id = Id::new("c989m_hsv_disc_texture_v1");
    if let Some(handle) = ctx.data_mut(|d| d.get_temp::<TextureHandle>(tex_id)) {
        return handle;
    }

    let image = build_hsv_disc_image();
    let handle = ctx.load_texture("c989m_hsv_disc", image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(tex_id, handle.clone()));
    handle
}

/// Render the cached HSV color wheel, value bar, 8 curated swatches, synced `#RRGGBB` + `R`/`G`/`B`
/// inputs, and optional `Full spectrum` toggle.
pub fn show_color_picker(
    ui: &mut Ui,
    current: Rgb,
    show_rainbow_toggle: bool,
    rainbow: bool,
) -> ColorPickerOutput {
    let mut output = ColorPickerOutput::default();
    let widget_id = ui.id().with("c989m_color_picker");

    // Synchronize persistent HSV state with external color changes while preserving hue on grays.
    let mut hsv = ui.ctx().data_mut(|d| d.get_temp::<HsvCache>(widget_id));
    let (mut h, mut s, mut v) = match hsv {
        Some(cache) if cache.last_rgb == current => (cache.h, cache.s, cache.v),
        Some(cache) => {
            let (nh, ns, nv) = rgb_to_hsv(current);
            let kept_h = if ns <= 1e-4 { cache.h } else { nh };
            let kept_s = if nv <= 1e-4 { cache.s } else { ns };
            (kept_h, kept_s, nv)
        }
        None => rgb_to_hsv(current),
    };

    let mut active_rgb = current;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);

        // Top row: HSV disc + vertical Value/Brightness bar.
        let avail_w = ui.available_width().max(180.0);
        let wheel_size = (avail_w - 38.0).clamp(112.0, 142.0);
        let val_bar_w = 22.0;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;

            if paint_hsv_wheel(ui, wheel_size, &mut h, &mut s, &mut v, active_rgb) {
                active_rgb = hsv_to_rgb(h, s, v);
                output.color_changed = Some(active_rgb);
            }

            if paint_value_bar(ui, vec2(val_bar_w, wheel_size), h, s, &mut v) {
                active_rgb = hsv_to_rgb(h, s, v);
                output.color_changed = Some(active_rgb);
            }
        });

        // 8 Curated Swatches row.
        if let Some(swatched) = show_swatches(ui, active_rgb) {
            active_rgb = swatched;
            let (nh, ns, nv) = rgb_to_hsv(swatched);
            if ns > 1e-4 {
                h = nh;
            }
            s = ns;
            v = nv;
            output.color_changed = Some(active_rgb);
        }

        // Synced color preview chip + #RRGGBB monospace input.
        if let Some(parsed) = show_hex_row(ui, widget_id.with("hex"), active_rgb) {
            active_rgb = parsed;
            let (nh, ns, nv) = rgb_to_hsv(parsed);
            if ns > 1e-4 {
                h = nh;
            }
            s = ns;
            v = nv;
            output.color_changed = Some(active_rgb);
        }

        // R / G / B drag fields.
        if let Some(edited_rgb) = show_rgb_channels(ui, active_rgb) {
            active_rgb = edited_rgb;
            let (nh, ns, nv) = rgb_to_hsv(edited_rgb);
            if ns > 1e-4 {
                h = nh;
            }
            s = ns;
            v = nv;
            output.color_changed = Some(active_rgb);
        }

        // Optional Full spectrum (rainbow) toggle.
        if show_rainbow_toggle {
            ui.add_space(2.0);
            if let Some(next_rainbow) = show_rainbow_row(ui, rainbow) {
                output.rainbow_changed = Some(next_rainbow);
            }
        }
    });

    hsv = Some(HsvCache {
        h,
        s,
        v,
        last_rgb: active_rgb,
    });
    if let Some(cache) = hsv {
        ui.ctx().data_mut(|d| d.insert_temp(widget_id, cache));
    }

    output
}

fn paint_hsv_wheel(
    ui: &mut Ui,
    size: f32,
    h: &mut f32,
    s: &mut f32,
    v: &mut f32,
    active_rgb: Rgb,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let center = rect.center();
    let radius = size * 0.5 * (HSV_DISC_RADIUS_PX / (HSV_DISC_SIZE as f32 * 0.5));
    let mut changed = false;

    if (response.clicked() || response.dragged())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let delta = pos - center;
        let dist = delta.length();
        let next_s = (dist / radius.max(1.0)).clamp(0.0, 1.0);
        let next_h = delta.y.atan2(delta.x).to_degrees().rem_euclid(360.0);
        // If user starts from pure black (#000000) and clicks the hue wheel, lift brightness so the color appears.
        let next_v = if *v <= 0.01 { 1.0 } else { *v };
        if (next_h - *h).abs() > 0.01 || (next_s - *s).abs() > 0.001 || (next_v - *v).abs() > 0.001
        {
            *h = next_h;
            *s = next_s;
            *v = next_v;
            changed = true;
        }
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();

        // Recessed housing ring behind the HSV disc.
        painter.circle_filled(center, radius + 3.0, theme::BG_CANVAS);

        // Cached 256×256 HSV disc texture (zero per-frame rebuilds).
        let tex = get_or_create_hsv_texture(ui.ctx());
        let tint_gray = (*v * 255.0).round().clamp(44.0, 255.0) as u8;
        let tint = Color32::from_rgb(tint_gray, tint_gray, tint_gray);
        painter.image(
            tex.id(),
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            tint,
        );

        // Crisp metallic rim around the disc.
        painter.circle_stroke(
            center,
            radius + 0.5,
            Stroke::new(1.5_f32, theme::BORDER_STRONG),
        );

        // Reticle at (h, s).
        let angle_rad = *h * (PI / 180.0);
        let reticle_pos = center + vec2(angle_rad.cos(), angle_rad.sin()) * (*s * radius);
        let preview_col = theme::rgb_to_color32(active_rgb);
        painter.circle_filled(reticle_pos, 6.5, Color32::from_black_alpha(180));
        painter.circle_filled(reticle_pos, 4.5, preview_col);
        painter.circle_stroke(reticle_pos, 5.5, Stroke::new(1.8_f32, theme::TEXT_PRIMARY));
    }

    changed
}

fn paint_value_bar(ui: &mut Ui, size: Vec2, h: f32, s: f32, v: &mut f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let mut changed = false;

    if (response.clicked() || response.dragged())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let next_v = (1.0 - (pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        if (next_v - *v).abs() > 0.002 {
            *v = next_v;
            changed = true;
        }
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let inner = rect.shrink(1.5);
        let top_color = theme::rgb_to_color32(hsv_to_rgb(h, s, 1.0));
        let bottom_color = Color32::from_rgb(0x06, 0x08, 0x0C);

        // Smooth GPU vertex-colored gradient quad.
        let mut mesh = Mesh::default();
        mesh.colored_vertex(inner.left_top(), top_color);
        mesh.colored_vertex(inner.right_top(), top_color);
        mesh.colored_vertex(inner.right_bottom(), bottom_color);
        mesh.colored_vertex(inner.left_bottom(), bottom_color);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(Shape::mesh(mesh));

        painter.rect_stroke(
            rect,
            CornerRadius::same(5),
            Stroke::new(1.2_f32, theme::BORDER_STRONG),
            StrokeKind::Inside,
        );

        // Horizontal handle marker at current value.
        let y = inner.top() + (1.0 - *v) * inner.height();
        let handle = Rect::from_center_size(
            pos2(
                rect.center().x,
                y.clamp(inner.top() + 3.0, inner.bottom() - 3.0),
            ),
            vec2(rect.width() + 4.0, 6.0),
        );
        painter.rect(
            handle,
            CornerRadius::same(3),
            theme::BG_CANVAS,
            Stroke::new(1.6_f32, theme::TEXT_PRIMARY),
            StrokeKind::Inside,
        );
    }

    changed
}

fn show_swatches(ui: &mut Ui, current: Rgb) -> Option<Rgb> {
    let mut picked = None;
    let avail = ui.available_width().max(176.0);
    let gap = 5.0;
    let swatch_w = ((avail - gap * 7.0) / 8.0).clamp(18.0, 28.0);
    let swatch_h = 20.0;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (name, rgb) in CURATED_SWATCHES {
            let (rect, response) = ui.allocate_exact_size(vec2(swatch_w, swatch_h), Sense::click());
            let selected = rgb == current;
            if ui.is_rect_visible(rect) {
                let col = theme::rgb_to_color32(rgb);
                let stroke = if selected {
                    Stroke::new(2.0_f32, theme::ACCENT_CYAN)
                } else if response.hovered() {
                    Stroke::new(1.5_f32, theme::TEXT_PRIMARY)
                } else {
                    Stroke::new(1.0_f32, theme::BORDER_SUBTLE)
                };
                ui.painter()
                    .rect(rect, CornerRadius::same(5), col, stroke, StrokeKind::Inside);
                if selected {
                    ui.painter().rect_stroke(
                        rect.shrink(2.0),
                        CornerRadius::same(3),
                        Stroke::new(1.0_f32, theme::contrast_text_for(col)),
                        StrokeKind::Inside,
                    );
                }
            }
            if response
                .on_hover_text(format!("{name} ({})", rgb.to_hex().to_ascii_uppercase()))
                .clicked()
            {
                picked = Some(rgb);
            }
        }
    });

    picked
}

fn show_hex_row(ui: &mut Ui, state_id: Id, current: Rgb) -> Option<Rgb> {
    let mut edit = ui
        .ctx()
        .data_mut(|d| d.get_temp::<HexEditState>(state_id))
        .unwrap_or_else(|| HexEditState {
            text: current.to_hex().to_ascii_uppercase(),
            last_rgb: current,
        });

    let text_id = state_id.with("input");
    let has_focus = ui.ctx().memory(|m| m.has_focus(text_id));
    if !has_focus && edit.last_rgb != current {
        edit.text = current.to_hex().to_ascii_uppercase();
        edit.last_rgb = current;
    }

    let mut parsed_out = None;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;

        // Active color preview badge.
        let (preview_rect, _) = ui.allocate_exact_size(vec2(28.0, 24.0), Sense::hover());
        if ui.is_rect_visible(preview_rect) {
            ui.painter().rect(
                preview_rect,
                CornerRadius::same(5),
                theme::rgb_to_color32(current),
                Stroke::new(1.2_f32, theme::BORDER_STRONG),
                StrokeKind::Inside,
            );
        }

        ui.label(
            RichText::new("Hex")
                .font(theme::font_semibold(11.5))
                .color(theme::TEXT_SECONDARY),
        );

        let resp = ui.add(
            TextEdit::singleline(&mut edit.text)
                .id(text_id)
                .font(theme::font_mono(12.5))
                .desired_width(84.0)
                .char_limit(7),
        );

        if resp.changed()
            && let Ok(rgb) = Rgb::parse_hex(&edit.text)
        {
            edit.last_rgb = rgb;
            parsed_out = Some(rgb);
        }
        if resp.lost_focus() {
            edit.text = edit.last_rgb.to_hex().to_ascii_uppercase();
        }

        // Compact "Off" (#000000) button for turning LED / wheel ring off cleanly.
        let is_off = current == Rgb::OFF;
        let off_fill = if is_off {
            theme::with_alpha(theme::ACCENT_CYAN, 38)
        } else {
            theme::BG_ELEVATED
        };
        let off_border = if is_off {
            theme::ACCENT_CYAN
        } else {
            theme::BORDER_SUBTLE
        };
        if ui
            .add(
                egui::Button::new(RichText::new("Off").font(theme::font_semibold(11.5)).color(
                    if is_off {
                        theme::TEXT_PRIMARY
                    } else {
                        theme::TEXT_SECONDARY
                    },
                ))
                .fill(off_fill)
                .stroke(Stroke::new(1.0_f32, off_border))
                .corner_radius(CornerRadius::same(11))
                .min_size(vec2(38.0, 22.0)),
            )
            .on_hover_text("Turn LED off (#000000)")
            .clicked()
            && !is_off
        {
            "#000000".clone_into(&mut edit.text);
            edit.last_rgb = Rgb::OFF;
            parsed_out = Some(Rgb::OFF);
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, edit));
    parsed_out
}

fn show_rgb_channels(ui: &mut Ui, current: Rgb) -> Option<Rgb> {
    let mut r = current.r;
    let mut g = current.g;
    let mut b = current.b;
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;

        ui.label(
            RichText::new("R")
                .font(theme::font_semibold(11.5))
                .color(Color32::from_rgb(0xF8, 0x71, 0x71)),
        );
        if ui
            .add(DragValue::new(&mut r).range(0..=255).speed(1.0))
            .changed()
        {
            changed = true;
        }

        ui.label(
            RichText::new("G")
                .font(theme::font_semibold(11.5))
                .color(Color32::from_rgb(0x34, 0xD3, 0x99)),
        );
        if ui
            .add(DragValue::new(&mut g).range(0..=255).speed(1.0))
            .changed()
        {
            changed = true;
        }

        ui.label(
            RichText::new("B")
                .font(theme::font_semibold(11.5))
                .color(Color32::from_rgb(0x60, 0xA5, 0xFA)),
        );
        if ui
            .add(DragValue::new(&mut b).range(0..=255).speed(1.0))
            .changed()
        {
            changed = true;
        }
    });

    if changed {
        Some(Rgb::new(r, g, b))
    } else {
        None
    }
}

fn show_rainbow_row(ui: &mut Ui, rainbow: bool) -> Option<bool> {
    let mut flag = rainbow;
    let mut changed = None;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if ui
            .checkbox(
                &mut flag,
                RichText::new("Full spectrum")
                    .font(theme::font_semibold(12.5))
                    .color(if rainbow {
                        theme::TEXT_PRIMARY
                    } else {
                        theme::TEXT_SECONDARY
                    }),
            )
            .changed()
        {
            changed = Some(flag);
        }

        // Geometric painted spectrum ribbon (zero raw emojis).
        let (strip_rect, _) = ui.allocate_exact_size(vec2(54.0, 10.0), Sense::hover());
        if ui.is_rect_visible(strip_rect) {
            paint_spectrum_ribbon(ui.painter(), strip_rect, rainbow);
        }
    });

    changed
}

fn paint_spectrum_ribbon(painter: &egui::Painter, rect: Rect, active: bool) {
    let stops = [
        Color32::from_rgb(0xFF, 0x2A, 0x4B),
        Color32::from_rgb(0xFF, 0xB8, 0x00),
        Color32::from_rgb(0x22, 0xE5, 0x68),
        Color32::from_rgb(0x22, 0xD3, 0xEE),
        Color32::from_rgb(0xE0, 0x40, 0xFB),
    ];
    let alpha = if active { 255 } else { 110 };
    let inner = rect.shrink(1.0);
    let segs = stops.len() - 1;
    let mut mesh = Mesh::default();

    for i in 0..segs {
        let t0 = i as f32 / segs as f32;
        let t1 = (i + 1) as f32 / segs as f32;
        let x0 = inner.left() + inner.width() * t0;
        let x1 = inner.left() + inner.width() * t1;
        let c0 = theme::with_alpha(stops[i], alpha);
        let c1 = theme::with_alpha(stops[i + 1], alpha);
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(pos2(x0, inner.top()), c0);
        mesh.colored_vertex(pos2(x1, inner.top()), c1);
        mesh.colored_vertex(pos2(x1, inner.bottom()), c1);
        mesh.colored_vertex(pos2(x0, inner.bottom()), c0);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }

    painter.add(Shape::mesh(mesh));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(
            1.0_f32,
            if active {
                theme::ACCENT_CYAN
            } else {
                theme::BORDER_SUBTLE
            },
        ),
        StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_rgb_exact_primaries_and_roundtrips() {
        let samples = [
            Rgb::OFF,
            Rgb::WHITE,
            Rgb::new(0xFF, 0x00, 0x00),
            Rgb::new(0x00, 0xFF, 0x00),
            Rgb::new(0x00, 0x00, 0xFF),
            Rgb::new(0x00, 0xFF, 0xFF),
            Rgb::new(0xFF, 0x00, 0xFF),
            Rgb::new(0xFF, 0xFF, 0x00),
            Rgb::new(0x22, 0xD3, 0xEE),
            Rgb::new(0xE0, 0x40, 0xFB),
            Rgb::new(0x7F, 0x7F, 0x7F),
            Rgb::new(0x12, 0x34, 0x56),
            Rgb::new(0xFA, 0x80, 0x72),
            Rgb::new(0x3B, 0x82, 0xF6),
        ];

        for rgb in samples {
            let (h, s, v) = rgb_to_hsv(rgb);
            assert!(
                (0.0..360.0).contains(&h),
                "hue {h} out of range for {rgb:?}"
            );
            assert!((0.0..=1.0).contains(&s), "sat {s} out of range for {rgb:?}");
            assert!((0.0..=1.0).contains(&v), "val {v} out of range for {rgb:?}");
            let back = hsv_to_rgb(h, s, v);
            assert!(
                rgb.r.abs_diff(back.r) <= 1
                    && rgb.g.abs_diff(back.g) <= 1
                    && rgb.b.abs_diff(back.b) <= 1,
                "round-trip drift: {rgb:?} -> ({h}, {s}, {v}) -> {back:?}"
            );
        }

        // Hue wrapping equivalence
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), hsv_to_rgb(360.0, 1.0, 1.0));
        assert_eq!(hsv_to_rgb(-60.0, 1.0, 1.0), hsv_to_rgb(300.0, 1.0, 1.0));
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), Rgb::new(0, 255, 0));
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), Rgb::new(0, 0, 255));
    }

    #[test]
    fn hsv_disc_image_has_expected_dimensions_center_and_edges() {
        let img = build_hsv_disc_image();
        assert_eq!(img.size, [HSV_DISC_SIZE, HSV_DISC_SIZE]);
        // Center pixel is white (s ≈ 0, v = 1, alpha = 255)
        let center = img[(HSV_DISC_SIZE / 2, HSV_DISC_SIZE / 2)];
        assert_eq!(center.a(), 255);
        assert!(center.r() >= 250 && center.g() >= 250 && center.b() >= 250);
        // Corner pixel is fully transparent
        let corner = img[(0, 0)];
        assert_eq!(corner.a(), 0);
    }
}
