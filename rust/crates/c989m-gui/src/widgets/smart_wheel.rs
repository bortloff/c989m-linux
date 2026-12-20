//! Custom-painted metallic radial Smart Wheel dial with 4 glowing selectable color orbs
//! and bent elbow leader lines to each slot's function selector card.

use std::f32::consts::{FRAC_PI_4, PI, TAU};

use c989m_core::{Rgb, WheelFunc, WheelSlot, WheelSlotIndex, codec};
use egui::{
    Align2, Color32, ComboBox, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::state::{AppState, UiAction};
use crate::theme;

/// Number of machined radial knurling ticks around the Smart Wheel bezel.
const DIAL_TICK_COUNT: usize = 24;

/// Computed non-overlapping layout geometry for the Smart Wheel stage.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WheelLayout {
    pub center: Pos2,
    pub r_outer: f32,
    pub r_inner: f32,
    pub r_orb: f32,
    pub orb_centers: [Pos2; 4],
    pub card_rects: [Rect; 4],
    /// `true` for left-side slots (1 & 2), `false` for right-side slots (3 & 4).
    pub is_left: [bool; 4],
}

/// Compute symmetric, non-overlapping dial, orb, and card positions within `stage`.
pub(crate) fn compute_wheel_layout(stage: Rect, interactive: bool) -> WheelLayout {
    let center = stage.center();
    let pad = 6.0;
    let half_w = (stage.width() * 0.5 - pad).max(96.0);
    let half_h = (stage.height() * 0.5 - pad).max(58.0);

    let target_r: f32 = if interactive { 54.0 } else { 40.0 };
    let r_outer = target_r
        .min(half_h * 0.60)
        .min((half_w * 0.22).max(20.0))
        .max(20.0);
    let r_inner = r_outer * 0.69;
    let r_orb = (r_outer * 0.23).clamp(7.0, if interactive { 12.0 } else { 9.5 });
    let r_orbit = r_outer + (r_outer * 0.38).clamp(10.0, if interactive { 22.0 } else { 17.0 });

    // 4 diagonal quadrants: TL (slot 1), BL (slot 2), TR (slot 3), BR (slot 4).
    let angles = [
        -PI + FRAC_PI_4, // -135 deg: Top-Left
        PI - FRAC_PI_4,  // +135 deg: Bottom-Left
        -FRAC_PI_4,      //  -45 deg: Top-Right
        FRAC_PI_4,       //  +45 deg: Bottom-Right
    ];
    let is_left = [true, true, false, false];

    let orb_centers = angles.map(|a| center + vec2(a.cos(), a.sin()) * r_orbit);

    let orb_reach_x = r_orbit * FRAC_PI_4.cos() + r_orb;
    let leader_gap = (half_w * 0.08).clamp(8.0, 28.0);
    let card_inner_dx = orb_reach_x + leader_gap;
    let avail_card_w = (half_w - card_inner_dx).max(56.0);
    let card_w = avail_card_w.min(if interactive { 192.0 } else { 160.0 });

    let card_h = if interactive {
        76.0_f32.min(half_h - 8.0)
    } else {
        54.0_f32.min(half_h - 6.0)
    };
    let card_cy_offset =
        (card_h * 0.5 + if interactive { 9.0 } else { 7.0 }).min(half_h - card_h * 0.5);

    let card_rects = [
        // Slot 1: Top-Left
        Rect::from_min_size(
            pos2(
                center.x - card_inner_dx - card_w,
                center.y - card_cy_offset - card_h * 0.5,
            ),
            vec2(card_w, card_h),
        ),
        // Slot 2: Bottom-Left
        Rect::from_min_size(
            pos2(
                center.x - card_inner_dx - card_w,
                center.y + card_cy_offset - card_h * 0.5,
            ),
            vec2(card_w, card_h),
        ),
        // Slot 3: Top-Right
        Rect::from_min_size(
            pos2(
                center.x + card_inner_dx,
                center.y - card_cy_offset - card_h * 0.5,
            ),
            vec2(card_w, card_h),
        ),
        // Slot 4: Bottom-Right
        Rect::from_min_size(
            pos2(
                center.x + card_inner_dx,
                center.y + card_cy_offset - card_h * 0.5,
            ),
            vec2(card_w, card_h),
        ),
    ];

    WheelLayout {
        center,
        r_outer,
        r_inner,
        r_orb,
        orb_centers,
        card_rects,
        is_left,
    }
}

/// Decode all 4 Smart Wheel slots from a 64-byte wheel table with safe fallbacks.
fn read_all_slots(table: &[u8; 64]) -> [WheelSlot; 4] {
    let defaults = [
        WheelSlot {
            func: WheelFunc::Volume,
            color: Rgb::new(0x22, 0xD3, 0xEE),
        },
        WheelSlot {
            func: WheelFunc::TaskSwitcher,
            color: Rgb::new(0xE0, 0x40, 0xFB),
        },
        WheelSlot {
            func: WheelFunc::VerticalScroll,
            color: Rgb::new(0x34, 0xD3, 0x99),
        },
        WheelSlot {
            func: WheelFunc::Brightness,
            color: Rgb::new(0xFB, 0xBF, 0x24),
        },
    ];

    let mut out = defaults;
    for idx in WheelSlotIndex::ALL {
        let i = idx.zero_based();
        if let Ok(slot) = codec::read_wheel_slot(table, idx) {
            out[i] = slot;
        }
    }
    out
}

/// Render the machined metallic Smart Wheel dial with 4 glowing selectable color orbs and
/// angled elbow leader lines to each slot's card (interactive `ComboBox` when `interactive` is `true`).
pub fn show_smart_wheel(ui: &mut Ui, state: &AppState, interactive: bool) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let working_slots = read_all_slots(state.working.wheel());
    let snapshot_slots = read_all_slots(state.snapshot.wheel());
    let selected_idx = state.selected_wheel_slot;

    let stage_h = if interactive { 224.0 } else { 156.0 };
    let avail_w = ui.available_width().max(240.0);

    Frame::NONE
        .fill(theme::BG_CANVAS)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            let inner_w = (avail_w - 14.0).max(226.0);
            let (stage_rect, _) = ui.allocate_exact_size(vec2(inner_w, stage_h), Sense::hover());

            if !ui.is_rect_visible(stage_rect) {
                return;
            }

            let layout = compute_wheel_layout(stage_rect, interactive);
            let active_slot = working_slots[selected_idx.zero_based()];

            // 1. Paint leader lines first (underneath orbs and cards).
            paint_leader_lines(ui.painter(), &layout, &working_slots, selected_idx);

            // 2. Paint central metallic notched dial.
            paint_machined_dial(
                ui.painter(),
                &layout,
                active_slot.color,
                selected_idx,
                interactive,
            );

            // 3. Paint & interact with the 4 glowing color orbs.
            for idx in WheelSlotIndex::ALL {
                let i = idx.zero_based();
                let slot = working_slots[i];
                let is_selected = idx == selected_idx;
                let orb_center = layout.orb_centers[i];
                let orb_rect =
                    Rect::from_center_size(orb_center, Vec2::splat(layout.r_orb * 2.0 + 6.0));
                let orb_resp =
                    ui.interact(orb_rect, ui.id().with(("wheel_orb", i)), Sense::click());

                paint_color_orb(
                    ui.painter(),
                    orb_center,
                    layout.r_orb,
                    idx.one_based(),
                    slot.color,
                    is_selected,
                    orb_resp.hovered(),
                );

                let hover_text = format!(
                    "Smart Wheel Slot {}\nFunction: {}\nRing LED: {}",
                    idx.one_based(),
                    slot.func.display_name(),
                    slot.color.to_hex().to_ascii_uppercase()
                );
                if orb_resp.on_hover_text(hover_text).clicked() {
                    actions.push(UiAction::SelectWheelSlot(idx));
                }
            }

            // 4. Render the 4 side cards (compact labels or interactive ComboBoxes).
            for idx in WheelSlotIndex::ALL {
                let i = idx.zero_based();
                let slot = working_slots[i];
                let modified = working_slots[i] != snapshot_slots[i];
                let is_selected = idx == selected_idx;
                let card_rect = layout.card_rects[i];

                paint_slot_card(
                    ui,
                    card_rect,
                    idx,
                    slot,
                    is_selected,
                    modified,
                    interactive,
                    &mut actions,
                );
            }
        });

    actions
}

fn paint_machined_dial(
    painter: &egui::Painter,
    layout: &WheelLayout,
    active_rgb: Rgb,
    selected_idx: WheelSlotIndex,
    interactive: bool,
) {
    let c = layout.center;
    let r_out = layout.r_outer;
    let r_in = layout.r_inner;

    // Soft ambient glow ring reflecting the active slot's LED color.
    let active_col = if active_rgb == Rgb::OFF {
        theme::ACCENT_CYAN
    } else {
        theme::rgb_to_color32(active_rgb)
    };
    painter.circle_filled(c, r_out + 8.0, theme::with_alpha(active_col, 24));
    painter.circle_filled(c, r_out + 3.5, theme::with_alpha(active_col, 42));

    // Drop shadow beneath the physical wheel bezel.
    painter.circle_filled(
        c + vec2(0.0, 2.5),
        r_out + 1.0,
        Color32::from_black_alpha(130),
    );

    // Outer metallic anodized bezel.
    painter.circle_filled(c, r_out, Color32::from_rgb(0x28, 0x30, 0x40));
    painter.circle_stroke(
        c,
        r_out,
        Stroke::new(1.6_f32, Color32::from_rgb(0x4C, 0x5A, 0x74)),
    );
    painter.circle_stroke(
        c,
        r_out - 2.0,
        Stroke::new(1.0_f32, Color32::from_rgb(0x18, 0x1D, 0x28)),
    );

    // 24 machined radial knurling ticks between inner recess and outer rim.
    let tick_r0 = r_in + 3.0;
    let tick_r1 = r_out - 3.5;
    for t in 0..DIAL_TICK_COUNT {
        let angle = (t as f32 / DIAL_TICK_COUNT as f32) * TAU;
        let dir = vec2(angle.cos(), angle.sin());
        let major = t % 6 == 0;
        let tick_col = if major {
            Color32::from_rgb(0x7B, 0x8B, 0xA6)
        } else {
            Color32::from_rgb(0x47, 0x54, 0x6B)
        };
        let tick_w = if major { 1.6_f32 } else { 1.1_f32 };
        painter.line_segment(
            [c + dir * tick_r0, c + dir * tick_r1],
            Stroke::new(tick_w, tick_col),
        );
    }

    // Inner recessed LED groove & matte center cap.
    painter.circle_filled(c, r_in + 1.5, Color32::from_rgb(0x14, 0x18, 0x22));
    painter.circle_stroke(
        c,
        r_in + 1.0,
        Stroke::new(1.5_f32, theme::with_alpha(active_col, 155)),
    );
    painter.circle_filled(c, r_in - 1.5, Color32::from_rgb(0x1C, 0x22, 0x2E));
    painter.circle_stroke(c, r_in - 1.5, Stroke::new(1.0_f32, theme::BORDER_SUBTLE));

    // Centered label inside the recessed disc (scaled cleanly for compact widths).
    let scale = (r_out / 54.0).clamp(0.62, 1.0);
    let title_size = (12.0 * scale).clamp(7.5, 12.0);
    let line_gap = (7.5 * scale).clamp(4.8, 7.5);
    painter.text(
        pos2(c.x, c.y - line_gap),
        Align2::CENTER_CENTER,
        "Smart",
        theme::font_semibold(title_size),
        theme::TEXT_PRIMARY,
    );
    painter.text(
        pos2(c.x, c.y + line_gap * 0.45),
        Align2::CENTER_CENTER,
        "Wheel",
        theme::font_semibold(title_size),
        theme::TEXT_PRIMARY,
    );
    if interactive && r_out >= 34.0 {
        painter.text(
            pos2(c.x, c.y + line_gap * 2.15),
            Align2::CENTER_CENTER,
            format!("Slot {}", selected_idx.one_based()),
            theme::font_mono((9.5 * scale).clamp(7.0, 9.5)),
            theme::ACCENT_CYAN,
        );
    }
}

fn paint_leader_lines(
    painter: &egui::Painter,
    layout: &WheelLayout,
    slots: &[WheelSlot; 4],
    selected_idx: WheelSlotIndex,
) {
    for idx in WheelSlotIndex::ALL {
        let i = idx.zero_based();
        let is_selected = idx == selected_idx;
        let orb = layout.orb_centers[i];
        let card = layout.card_rects[i];
        let left_side = layout.is_left[i];

        let dir_x = if left_side { -1.0 } else { 1.0 };
        let card_anchor_x = if left_side { card.right() } else { card.left() };
        let card_anchor_y = card.center().y;

        // Elbow bends cleanly from orb outward to the card's vertical center, then straight in.
        let p0 = pos2(orb.x + dir_x * (layout.r_orb * 0.75), orb.y);
        let knee_offset = (card_anchor_x - orb.x).abs().min(layout.r_orb + 11.0);
        let knee_x = orb.x + dir_x * (knee_offset * 0.72).max(layout.r_orb + 3.0);
        let p1 = pos2(knee_x, card_anchor_y);
        let p2 = pos2(card_anchor_x, card_anchor_y);

        let slot_col = if slots[i].color == Rgb::OFF {
            theme::BORDER_STRONG
        } else {
            theme::rgb_to_color32(slots[i].color)
        };
        let line_color = if is_selected {
            theme::with_alpha(slot_col, 220)
        } else {
            theme::BORDER_STRONG
        };
        let stroke = Stroke::new(if is_selected { 1.8_f32 } else { 1.2_f32 }, line_color);

        painter.add(Shape::line(vec![p0, p1, p2], stroke));
        painter.circle_filled(p2, if is_selected { 3.0 } else { 2.2 }, line_color);
    }
}

fn paint_color_orb(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    slot_num: u8,
    rgb: Rgb,
    selected: bool,
    hovered: bool,
) {
    let is_off = rgb == Rgb::OFF;
    let fill = if is_off {
        Color32::from_rgb(0x1E, 0x24, 0x30)
    } else {
        theme::rgb_to_color32(rgb)
    };

    // Ambient LED bloom around lit orb.
    if !is_off {
        let outer_alpha = if selected { 72 } else { 38 };
        let inner_alpha = if selected { 125 } else { 70 };
        painter.circle_filled(center, radius + 6.5, theme::with_alpha(fill, outer_alpha));
        painter.circle_filled(center, radius + 3.0, theme::with_alpha(fill, inner_alpha));
    }

    // Dark recessed rim + orb body.
    painter.circle_filled(center, radius + 1.0, theme::BG_CANVAS);
    painter.circle_filled(center, radius, fill);

    // Selection or hover halo ring.
    if selected {
        painter.circle_stroke(
            center,
            radius + 2.0,
            Stroke::new(2.0_f32, theme::ACCENT_CYAN),
        );
    } else if hovered {
        painter.circle_stroke(
            center,
            radius + 1.5,
            Stroke::new(1.5_f32, theme::TEXT_PRIMARY),
        );
    } else {
        painter.circle_stroke(
            center,
            radius,
            Stroke::new(
                1.0_f32,
                if is_off {
                    theme::BORDER_STRONG
                } else {
                    Color32::from_white_alpha(70)
                },
            ),
        );
    }

    // Auto-contrasting slot digit ("1".."4").
    let fg = if is_off {
        theme::TEXT_SECONDARY
    } else {
        theme::contrast_text_for(fill)
    };
    let slot_label = match slot_num {
        1 => "1",
        2 => "2",
        3 => "3",
        4 => "4",
        _ => "?",
    };
    painter.text(
        center,
        Align2::CENTER_CENTER,
        slot_label,
        theme::font_semibold((radius * 1.05).clamp(9.5, 13.0)),
        fg,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_slot_card(
    ui: &mut Ui,
    rect: Rect,
    idx: WheelSlotIndex,
    slot: WheelSlot,
    selected: bool,
    modified: bool,
    interactive: bool,
    actions: &mut Vec<UiAction>,
) {
    let i = idx.zero_based();
    let card_resp = ui.interact(rect, ui.id().with(("wheel_card", i)), Sense::click());
    if card_resp.clicked() {
        actions.push(UiAction::SelectWheelSlot(idx));
    }

    let bg = if selected {
        theme::BG_ELEVATED_HOVER
    } else if card_resp.hovered() {
        Color32::from_rgb(0x27, 0x2F, 0x3D)
    } else {
        theme::BG_ELEVATED
    };
    let border = if selected {
        Stroke::new(1.5_f32, theme::ACCENT_CYAN)
    } else {
        Stroke::new(1.0_f32, theme::BORDER_SUBTLE)
    };

    ui.painter()
        .rect(rect, CornerRadius::same(8), bg, border, StrokeKind::Inside);

    // Subtle color strip along the top edge of the card.
    let strip_col = if slot.color == Rgb::OFF {
        theme::BORDER_STRONG
    } else {
        theme::rgb_to_color32(slot.color)
    };
    let strip_rect = Rect::from_min_size(
        pos2(rect.left() + 8.0, rect.top() + 1.0),
        vec2((rect.width() - 16.0).max(12.0), 2.5),
    );
    ui.painter()
        .rect_filled(strip_rect, CornerRadius::same(2), strip_col);

    // Staged-edit magenta indicator dot in the top-right corner.
    if modified {
        let dot = pos2(rect.right() - 8.0, rect.top() + 9.0);
        ui.painter().circle_filled(dot, 3.0, theme::ACCENT_MAGENTA);
    }

    let inner_rect = rect.shrink2(vec2(7.0, 6.0));
    let show_hex = inner_rect.width() >= 96.0;
    ui.scope_builder(UiBuilder::new().max_rect(inner_rect), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(
                    RichText::new(format!("Slot {}", idx.one_based()))
                        .font(theme::font_semibold(if interactive { 11.5 } else { 10.5 }))
                        .color(if selected {
                            theme::ACCENT_CYAN
                        } else {
                            theme::TEXT_PRIMARY
                        }),
                );

                // Compact color hex readout when card has room.
                if show_hex {
                    ui.label(
                        RichText::new(slot.color.to_hex().to_ascii_uppercase())
                            .font(theme::font_mono(9.5))
                            .color(theme::TEXT_MUTED),
                    );
                }
            });

            if interactive {
                let combo_w = (inner_rect.width() - 2.0).max(52.0);
                let mut current_func = slot.func;
                ComboBox::from_id_salt(("wheel_slot_func", i))
                    .width(combo_w)
                    .selected_text(
                        RichText::new(current_func.display_name())
                            .font(theme::font_semibold(11.5))
                            .color(theme::TEXT_PRIMARY),
                    )
                    .show_ui(ui, |ui| {
                        for func in WheelFunc::ALL {
                            if ui
                                .selectable_value(&mut current_func, func, func.display_name())
                                .on_hover_text(wheel_func_tooltip(func))
                                .clicked()
                            {
                                actions.push(UiAction::SelectWheelSlot(idx));
                                if func != slot.func {
                                    actions.push(UiAction::SetWheelFunc { slot: idx, func });
                                }
                            }
                        }
                    });
            } else {
                ui.label(
                    RichText::new(slot.func.display_name())
                        .font(theme::font_regular(11.0))
                        .color(theme::TEXT_SECONDARY),
                );
            }
        });
    });
}

const fn wheel_func_tooltip(func: WheelFunc) -> &'static str {
    match func {
        WheelFunc::Volume => "System audio volume control",
        WheelFunc::TaskSwitcher => {
            "Emits Alt+Tab (on Hyprland/Sway, bind Alt+Tab to your window switcher)"
        }
        WheelFunc::VerticalScroll => "Vertical mouse wheel scroll",
        WheelFunc::Brightness => "Monitor / laptop display brightness",
        WheelFunc::HorizontalScroll => "Horizontal scroll (HID AC Pan)",
        WheelFunc::KeyboardBacklight => "Cloud Nine C989M keyboard LED brightness",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_layout_has_zero_overlap_and_fits_stage() {
        for (stage, interactive) in [
            (
                Rect::from_min_size(pos2(0.0, 0.0), vec2(560.0, 224.0)),
                true,
            ),
            (
                Rect::from_min_size(pos2(0.0, 0.0), vec2(340.0, 224.0)),
                true,
            ),
            (
                Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 156.0)),
                false,
            ),
            (
                Rect::from_min_size(pos2(0.0, 0.0), vec2(260.0, 156.0)),
                false,
            ),
        ] {
            let layout = compute_wheel_layout(stage, interactive);
            assert!(layout.r_outer > layout.r_inner && layout.r_inner > 0.0);

            for (i, card) in layout.card_rects.iter().enumerate() {
                assert!(card.width() >= 56.0 && card.height() > 28.0);
                assert!(
                    stage.contains_rect(*card),
                    "card {i} ({card:?}) outside stage ({stage:?})"
                );
                // Card must never intersect the central dial circle bounding box.
                let dial_box =
                    Rect::from_center_size(layout.center, Vec2::splat(layout.r_outer * 2.0));
                assert!(
                    !card.intersects(dial_box),
                    "card {i} ({card:?}) intersects dial ({dial_box:?})"
                );
                for (j, other) in layout.card_rects.iter().enumerate().skip(i + 1) {
                    assert!(!card.intersects(*other), "card {i} overlaps card {j}");
                }
            }
        }
    }

    #[test]
    fn wheel_dropdown_lists_all_six_hardware_functions() {
        let labels: Vec<&str> = WheelFunc::ALL
            .into_iter()
            .map(WheelFunc::display_name)
            .collect();
        assert_eq!(
            labels,
            vec![
                "Volume",
                "Task Switcher",
                "Vertical Scroll",
                "Display Brightness",
                "Horizontal Scroll",
                "Keyboard Backlight",
            ]
        );
    }
}
