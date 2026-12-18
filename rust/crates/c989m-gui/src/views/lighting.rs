//! Lighting view: 20 onboard effects grid, HSV color picker, brightness/speed step bars,
//! and `User define` per-key RGB zone quick-paint controls.

use c989m_core::{Brightness, LightMode, LightingZone, Speed};
use egui::{Align, CornerRadius, Layout, RichText, ScrollArea, Stroke, vec2};

use crate::state::{AppState, UiAction};
use crate::theme;
use crate::widgets::chrome::{
    PillStyle, pill_button, section_card, step_bar, step_bar_enabled, surface_card,
};
use crate::widgets::color_picker::show_color_picker;
use crate::widgets::keyboard_canvas::{CanvasMode, show_keyboard_canvas};

/// Render the Lighting & Per-Key RGB studio view.
pub fn show(ui: &mut egui::Ui, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();

    actions.extend(show_keyboard_canvas(ui, state, CanvasMode::Lighting));
    ui.add_space(10.0);

    ScrollArea::vertical()
        .id_salt("lighting_studio_deck_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = (ui.available_width() - 8.0).max(320.0);
            if avail >= 760.0 {
                let gap = 10.0;
                let col1_w = ((avail - gap * 2.0) * 0.34).floor();
                let col2_w = ((avail - gap * 2.0) * 0.33).floor();
                let col3_w = (avail - gap * 2.0 - col1_w - col2_w).max(200.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.allocate_ui_with_layout(
                        vec2(col1_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(col1_w);
                            show_effects_grid_card(ui, state, &mut actions);
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(col2_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(col2_w);
                            show_color_picker_card(ui, state, &mut actions);
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(col3_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(col3_w);
                            show_controls_and_zones_card(ui, state, &mut actions);
                        },
                    );
                });
            } else {
                show_effects_grid_card(ui, state, &mut actions);
                ui.add_space(10.0);
                show_color_picker_card(ui, state, &mut actions);
                ui.add_space(10.0);
                show_controls_and_zones_card(ui, state, &mut actions);
            }
        });

    actions
}

fn show_effects_grid_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let active_mode = state.active_light_record().mode;

    section_card(ui, "Lighting Effects", Some("20 onboard modes"), |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let gap = 5.0;
        let col_w = ((ui.available_width() - gap) * 0.5).max(80.0);

        for row in LightMode::ALL.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &mode in row {
                    let selected = mode == active_mode;
                    let is_user_define = mode == LightMode::UserDefine;
                    let fill = if selected {
                        theme::with_alpha(theme::ACCENT_CYAN, 42)
                    } else if is_user_define {
                        theme::with_alpha(theme::ACCENT_MAGENTA, 18)
                    } else {
                        theme::BG_ELEVATED
                    };
                    let border = if selected {
                        theme::ACCENT_CYAN
                    } else if is_user_define {
                        theme::with_alpha(theme::ACCENT_MAGENTA, 110)
                    } else {
                        theme::BORDER_SUBTLE
                    };
                    let fg = if selected || is_user_define {
                        theme::TEXT_PRIMARY
                    } else {
                        theme::TEXT_SECONDARY
                    };

                    let btn = egui::Button::new(
                        RichText::new(mode.display_name())
                            .font(theme::font_semibold(11.5))
                            .color(fg),
                    )
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(7))
                    .min_size(vec2(col_w, 23.0));

                    if ui.add(btn).clicked() && !selected {
                        actions.push(UiAction::SelectLightMode(mode));
                    }
                }
            });
        }
    });
}

fn show_color_picker_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let rec = state.active_light_record();
    let active_color = if rec.mode == LightMode::UserDefine {
        state.brush_rgb
    } else {
        rec.color
    };
    let subtitle = if rec.mode == LightMode::UserDefine {
        "Active Per-Key Brush"
    } else {
        "Effect Primary Color"
    };

    section_card(ui, "Color Picker", Some(subtitle), |ui| {
        let show_rainbow = rec.mode != LightMode::UserDefine;
        let output = show_color_picker(ui, active_color, show_rainbow, rec.rainbow);
        if let Some(rgb) = output.color_changed {
            actions.push(UiAction::SetBrushColor(rgb));
            if rec.mode != LightMode::UserDefine {
                actions.push(UiAction::SetLightingColor(rgb));
            }
        }
        if let Some(rainbow) = output.rainbow_changed {
            actions.push(UiAction::SetLightingRainbow(rainbow));
        }
    });
}

fn show_controls_and_zones_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let rec = state.active_light_record();
    let user_mode = rec.mode == LightMode::UserDefine;

    section_card(ui, "Intensity & Zones", Some("Hardware steps"), |ui| {
        if let Some(bri) = step_bar(
            ui,
            "Brightness",
            rec.brightness.get(),
            Brightness::MIN,
            Brightness::MAX,
            theme::ACCENT_CYAN,
        ) {
            actions.push(UiAction::SetLightingBrightness(Brightness::clamped(bri)));
        }

        ui.add_space(6.0);

        let speed_enabled = !matches!(rec.mode, LightMode::Static | LightMode::UserDefine);
        if let Some(spd) = step_bar_enabled(
            ui,
            "Animation Speed",
            rec.speed.get(),
            Speed::MIN,
            Speed::MAX,
            theme::ACCENT_CYAN,
            speed_enabled,
        ) {
            actions.push(UiAction::SetLightingSpeed(Speed::clamped(spd)));
        }
        if !speed_enabled {
            ui.label(
                RichText::new("Speed is not used in Static or User Define modes.")
                    .font(theme::font_regular(10.5))
                    .color(theme::TEXT_MUTED),
            );
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Lighting Zones")
                    .font(theme::font_semibold(12.5))
                    .color(theme::TEXT_PRIMARY),
            );
            ui.label(
                RichText::new("(User Define)")
                    .font(theme::font_regular(11.0))
                    .color(theme::TEXT_MUTED),
            );
        });
        ui.add_space(2.0);

        if user_mode {
            ui.label(
                RichText::new(
                    "Click/drag to paint · Right-click to erase · Alt/Mid-click to sample.",
                )
                .font(theme::font_regular(11.0))
                .color(theme::TEXT_SECONDARY),
            );
        } else {
            surface_card(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new("Switch to User Define to paint per-key LEDs and apply zones.")
                        .font(theme::font_regular(11.0))
                        .color(theme::TEXT_SECONDARY),
                );
                ui.add_space(4.0);
                if pill_button(
                    ui,
                    "Switch to User Define",
                    PillStyle::PrimaryCyan,
                    false,
                    true,
                )
                .clicked()
                {
                    actions.push(UiAction::SelectLightMode(LightMode::UserDefine));
                }
            });
        }

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            for zone in LightingZone::ALL {
                if pill_button(ui, zone.label(), PillStyle::Secondary, false, user_mode).clicked() {
                    actions.push(UiAction::PaintLightingZone {
                        zone,
                        color: state.brush_rgb,
                    });
                }
            }
            if pill_button(ui, "Invert", PillStyle::Secondary, false, user_mode).clicked() {
                actions.push(UiAction::InvertLightingZone);
            }
            if pill_button(ui, "Clear", PillStyle::Danger, false, user_mode).clicked() {
                actions.push(UiAction::ClearAllPerKeyLeds);
            }
        });
    });
}
