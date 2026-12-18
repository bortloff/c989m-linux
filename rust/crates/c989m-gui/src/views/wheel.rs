//! Smart Wheel view: pairs the interactive metallic 4-slot radial dial with the HSV color picker.

use c989m_core::{Rgb, WheelFunc, WheelSlot, WheelSlotIndex, codec};
use egui::{Align, CornerRadius, Layout, RichText, ScrollArea, Stroke, vec2};

use crate::state::{AppState, UiAction};
use crate::theme;
use crate::widgets::chrome::{PillStyle, key_value_row, pill_button, section_card, surface_card};
use crate::widgets::color_picker::show_color_picker;
use crate::widgets::keyboard_canvas::{CanvasMode, show_keyboard_canvas};
use crate::widgets::smart_wheel::show_smart_wheel;

/// Render the Smart Wheel 4-slot dial configurator view.
pub fn show(ui: &mut egui::Ui, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();

    actions.extend(show_keyboard_canvas(ui, state, CanvasMode::Overview));
    ui.add_space(10.0);

    ScrollArea::vertical()
        .id_salt("wheel_view_bottom_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = ui.available_width();
            if avail >= 720.0 {
                let gap = 10.0;
                let left_w = ((avail - gap) * 0.60).floor();
                let right_w = (avail - gap - left_w).max(240.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.allocate_ui_with_layout(
                        vec2(left_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(left_w);
                            show_dial_card(ui, state, &mut actions);
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(right_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(right_w);
                            show_slot_color_card(ui, state, &mut actions);
                        },
                    );
                });
            } else {
                show_dial_card(ui, state, &mut actions);
                ui.add_space(10.0);
                show_slot_color_card(ui, state, &mut actions);
            }
        });

    actions
}

fn show_dial_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    section_card(ui, "Smart Wheel Dial", Some("Select slot 1–4"), |ui| {
        actions.extend(show_smart_wheel(ui, state, true));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for slot_idx in WheelSlotIndex::ALL {
                let selected = slot_idx == state.selected_wheel_slot;
                let label = format!("Slot {}", slot_idx.one_based());
                if pill_button(ui, &label, PillStyle::Secondary, selected, true).clicked()
                    && !selected
                {
                    actions.push(UiAction::SelectWheelSlot(slot_idx));
                }
            }
        });
    });
}

fn show_slot_color_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let slot_idx = state.selected_wheel_slot;
    let decoded = codec::read_wheel_slot(state.working.wheel(), slot_idx).unwrap_or(WheelSlot {
        func: WheelFunc::Volume,
        color: Rgb::WHITE,
    });
    let subtitle = format!(
        "Slot {} · {}",
        slot_idx.one_based(),
        decoded.func.display_name()
    );

    section_card(ui, "Slot Ring Color", Some(&subtitle), |ui| {
        surface_card(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                ui.painter().rect(
                    rect,
                    CornerRadius::same(8),
                    theme::rgb_to_color32(decoded.color),
                    Stroke::new(1.0_f32, theme::BORDER_STRONG),
                    egui::StrokeKind::Inside,
                );
                ui.label(
                    RichText::new(format!(
                        "Slot {} — {}",
                        slot_idx.one_based(),
                        decoded.func.display_name()
                    ))
                    .font(theme::font_semibold(13.0))
                    .color(theme::TEXT_PRIMARY),
                );
            });
            ui.add_space(4.0);
            key_value_row(
                ui,
                "Indicator Hex",
                &decoded.color.to_hex().to_ascii_uppercase(),
                true,
            );
        });

        ui.add_space(8.0);
        let output = show_color_picker(ui, decoded.color, false, false);
        if let Some(color) = output.color_changed {
            actions.push(UiAction::SetWheelColor {
                slot: slot_idx,
                color,
            });
        }
    });
}
