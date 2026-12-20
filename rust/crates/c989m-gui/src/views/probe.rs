//! LED Tester view: 12-group, 6-color per-key RGB hardware tester with automatic `0x12` recovery backup.

use std::path::Path;

use c989m_core::{Brightness, ProbeBatch, ProbeGroup, probe};
use egui::{
    Align, Align2, CornerRadius, Grid, Layout, RichText, ScrollArea, Sense, Stroke, StrokeKind,
    pos2, vec2,
};

use crate::state::{AppState, ConnectionMode, UiAction};
use crate::theme::{self, IconKind};
use crate::widgets::chrome::{
    BadgeTone, PillStyle, pill_button, pill_icon_button, section_card, status_badge, step_bar,
    surface_card,
};
use crate::widgets::keyboard_canvas::{CanvasMode, show_keyboard_canvas};

/// All 12 physical key groups offered in the 6-Color LED Hardware Tester selector.
const TEST_GROUPS: [ProbeGroup; 12] = ProbeGroup::ALL;

/// Render the 6-color LED Hardware Tester view.
pub fn show(ui: &mut egui::Ui, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();

    actions.extend(show_keyboard_canvas(ui, state, CanvasMode::Probe));
    ui.add_space(10.0);

    let batches = probe::build_probe_batches(state.probe_group, 6).unwrap_or_default();
    let total_group_leds: usize = batches.iter().map(|b| b.entries.len()).sum();
    let clamped_idx = if batches.is_empty() {
        0
    } else {
        state.probe_batch_index.min(batches.len() - 1)
    };
    let active_batch = batches.get(clamped_idx);

    ScrollArea::vertical()
        .id_salt("probe_control_deck_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = (ui.available_width() - 8.0).max(320.0);
            if avail >= 760.0 {
                let gap = 10.0;
                let left_w = ((avail - gap) * 0.48).floor();
                let right_w = (avail - gap - left_w).max(280.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.allocate_ui_with_layout(
                        vec2(left_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(left_w);
                            show_tester_controls_card(
                                ui,
                                state,
                                clamped_idx,
                                batches.len(),
                                total_group_leds,
                                active_batch.is_some(),
                                &mut actions,
                            );
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(right_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(right_w);
                            show_batch_legend_card(ui, active_batch);
                        },
                    );
                });
            } else {
                show_tester_controls_card(
                    ui,
                    state,
                    clamped_idx,
                    batches.len(),
                    total_group_leds,
                    active_batch.is_some(),
                    &mut actions,
                );
                ui.add_space(10.0);
                show_batch_legend_card(ui, active_batch);
            }
        });

    actions
}

#[allow(clippy::too_many_arguments)]
fn show_tester_controls_card(
    ui: &mut egui::Ui,
    state: &AppState,
    batch_idx: usize,
    total_batches: usize,
    total_group_leds: usize,
    has_batch: bool,
    actions: &mut Vec<UiAction>,
) {
    section_card(
        ui,
        "6-Color LED Hardware Tester",
        Some("12 physical key groups · auto-backup"),
        |ui| {
            show_group_and_pager_controls(
                ui,
                state,
                batch_idx,
                total_batches,
                total_group_leds,
                actions,
            );
            ui.add_space(4.0);
            if let Some(bri) = step_bar(
                ui,
                "Test Brightness",
                state.probe_brightness.get().max(1),
                1,
                Brightness::MAX,
                theme::ACCENT_CYAN,
            ) {
                actions.push(UiAction::SetProbeBrightness(Brightness::clamped(
                    bri.max(1),
                )));
            }
            ui.add_space(4.0);
            show_probe_action_buttons(ui, state, has_batch, actions);
            show_connection_mode_note(ui, state.connection);
            ui.add_space(4.0);
            show_recovery_backup_status(ui, state);
        },
    );
}

fn show_connection_mode_note(ui: &mut egui::Ui, mode: ConnectionMode) {
    let note = match mode {
        ConnectionMode::Demo => Some((
            "Demo simulation only — connect Live Hardware to light physical LEDs",
            theme::ACCENT_CYAN,
        )),
        ConnectionMode::BootRomRecovery => Some((
            "BootROM recovery mode (0c45:7040) active — recover firmware in System before testing LEDs",
            theme::STATUS_WARN,
        )),
        ConnectionMode::Disconnected => Some((
            "Keyboard disconnected — reconnect hardware or switch to Demo Mode to preview batches",
            theme::TEXT_MUTED,
        )),
        ConnectionMode::Live | ConnectionMode::Connecting => None,
    };
    if let Some((text, color)) = note {
        ui.add_space(2.0);
        ui.label(
            RichText::new(text)
                .font(theme::font_regular(11.0))
                .color(color),
        );
    }
}

fn show_group_and_pager_controls(
    ui: &mut egui::Ui,
    state: &AppState,
    batch_idx: usize,
    total_batches: usize,
    total_group_leds: usize,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Key Group:")
                .font(theme::font_semibold(12.5))
                .color(theme::TEXT_SECONDARY),
        );
        egui::ComboBox::from_id_salt("probe_group_selector")
            .selected_text(state.probe_group.display_name())
            .width(190.0)
            .show_ui(ui, |ui| {
                for &group in &TEST_GROUPS {
                    let selected = group == state.probe_group;
                    if ui
                        .selectable_label(selected, group.display_name())
                        .on_hover_text(group.description())
                        .clicked()
                        && !selected
                    {
                        actions.push(UiAction::SelectProbeGroup(group));
                    }
                }
            });
        status_badge(
            ui,
            &format!("{total_group_leds} LEDs"),
            BadgeTone::Neutral,
            false,
        );
    });

    ui.label(
        RichText::new(state.probe_group.description())
            .font(theme::font_regular(11.5))
            .color(theme::TEXT_MUTED),
    );
    ui.add_space(4.0);

    ui.horizontal_wrapped(|ui| {
        let can_step = !state.is_firmware_running();
        let can_prev = can_step && total_batches > 1 && batch_idx > 0;
        let can_next = can_step && total_batches > 1 && batch_idx + 1 < total_batches;
        if pill_button(ui, "Prev", PillStyle::Secondary, false, can_prev).clicked() {
            actions.push(UiAction::SelectProbeBatch(batch_idx.saturating_sub(1)));
        }

        let batch_text = if total_batches == 0 {
            "Batch 0 / 0".to_owned()
        } else {
            format!("Batch {} / {total_batches}", batch_idx + 1)
        };
        ui.label(
            RichText::new(batch_text)
                .font(theme::font_mono(12.0))
                .color(theme::TEXT_PRIMARY),
        );

        if pill_button(ui, "Next", PillStyle::Secondary, false, can_next).clicked() {
            actions.push(UiAction::SelectProbeBatch(batch_idx + 1));
        }
    });
}

fn show_probe_action_buttons(
    ui: &mut egui::Ui,
    state: &AppState,
    has_batch: bool,
    actions: &mut Vec<UiAction>,
) {
    let can_operate = !state.is_busy() && !state.is_firmware_running() && state.is_connected();
    let has_matching_backup =
        state.probe_active_backup.is_some() && state.probe_backup_mode == Some(state.connection);
    ui.horizontal_wrapped(|ui| {
        if pill_icon_button(
            ui,
            IconKind::Flash,
            "Light Batch",
            PillStyle::PrimaryMagenta,
            can_operate && has_batch,
        )
        .on_hover_text(
            "Backs up current 0x12 lighting first, then lights these LEDs in User Define mode",
        )
        .clicked()
        {
            actions.push(UiAction::LightProbeBatch);
        }

        let restore_tooltip = if has_matching_backup {
            "Restore original 0x12 lighting from the saved recovery backup"
        } else {
            "No active recovery backup yet — click Light Batch first"
        };
        if pill_icon_button(
            ui,
            IconKind::Undo,
            "Restore Original Lighting",
            PillStyle::PrimaryCyan,
            can_operate && has_matching_backup,
        )
        .on_hover_text(restore_tooltip)
        .on_disabled_hover_text(restore_tooltip)
        .clicked()
        {
            actions.push(UiAction::RestoreProbeLighting);
        }
    });
}

fn show_recovery_backup_status(ui: &mut egui::Ui, state: &AppState) {
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        if let Some(backup) = &state.probe_active_backup
            && state.probe_backup_mode == Some(state.connection)
        {
            ui.horizontal_wrapped(|ui| {
                status_badge(ui, "Recovery Backup Active", BadgeTone::Ok, false);
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(shorten_home_path(backup))
                    .font(theme::font_mono(11.0))
                    .color(theme::TEXT_SECONDARY),
            );
        } else {
            let default_path = AppState::probe_backup_path_for(state.connection)
                .unwrap_or_else(probe::default_backup_path);
            ui.horizontal_wrapped(|ui| {
                status_badge(ui, "Auto-Backup Armed", BadgeTone::Cyan, false);
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Original 0x12 lighting is preserved at {} before any test flash.",
                    shorten_home_path(&default_path)
                ))
                .font(theme::font_mono(10.5))
                .color(theme::TEXT_MUTED),
            );
        }
    });
}

fn shorten_home_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
        && let Ok(rel) = path.strip_prefix(Path::new(&home))
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn show_batch_legend_card(ui: &mut egui::Ui, batch: Option<&ProbeBatch>) {
    let subtitle = batch.map_or_else(
        || "No slots in current selection".to_owned(),
        |b| {
            format!(
                "Batch {} of {} · {} LED(s)",
                b.index,
                b.total_batches,
                b.entries.len()
            )
        },
    );

    section_card(ui, "6-Color Batch Legend", Some(&subtitle), |ui| {
        let Some(batch) = batch else {
            surface_card(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new("No LED slots in this group.")
                        .font(theme::font_semibold(13.0))
                        .color(theme::TEXT_PRIMARY),
                );
                ui.label(
                    RichText::new(
                        "Choose a physical key group (e.g., Numpad, Macros & Edit, Nav & Arrows) to run a 6-color LED hardware test.",
                    )
                    .font(theme::font_regular(12.0))
                    .color(theme::TEXT_SECONDARY),
                );
            });
            return;
        };

        Grid::new("probe_batch_legend_table")
            .num_columns(5)
            .spacing([12.0, 6.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["#", "Color", "LED Slot", "Key", "Matrix"] {
                    ui.label(
                        RichText::new(heading)
                            .font(theme::font_semibold(11.0))
                            .color(theme::TEXT_SECONDARY),
                    );
                }
                ui.end_row();

                for (idx, entry) in batch.entries.iter().enumerate() {
                    show_batch_legend_row(ui, idx, entry);
                    ui.end_row();
                }
            });

        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Compare physical switch LEDs against the 6-color palette above to check red, green, and blue channels across all 114 keys.",
            )
            .font(theme::font_regular(11.0))
            .color(theme::TEXT_MUTED),
        );
    });
}

fn show_batch_legend_row(ui: &mut egui::Ui, idx: usize, entry: &c989m_core::ProbeEntry) {
    let swatch_color = theme::rgb_to_color32(entry.color);
    let hex_code = format!(
        "#{:02X}{:02X}{:02X}",
        entry.color.r, entry.color.g, entry.color.b
    );
    let (badge_rect, badge_resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
    ui.painter().rect(
        badge_rect,
        CornerRadius::same(10),
        swatch_color,
        Stroke::new(1.0_f32, theme::BORDER_STRONG),
        StrokeKind::Inside,
    );
    ui.painter().text(
        pos2(badge_rect.center().x, badge_rect.center().y),
        Align2::CENTER_CENTER,
        format!("{}", idx + 1),
        theme::font_semibold(11.0),
        theme::contrast_text_for(swatch_color),
    );
    let _ = badge_resp.on_hover_text(&hex_code);

    ui.label(
        RichText::new(entry.color_name)
            .font(theme::font_semibold(11.5))
            .color(theme::TEXT_PRIMARY),
    )
    .on_hover_text(&hex_code);

    ui.label(
        RichText::new(format!("{}", entry.slot.get()))
            .font(theme::font_mono(11.5))
            .color(theme::TEXT_SECONDARY),
    )
    .on_hover_text(format!(
        "LED slot {} (row {}, col {})",
        entry.slot.get(),
        entry.row,
        entry.col
    ));

    ui.label(
        RichText::new(&entry.label)
            .font(theme::font_semibold(12.0))
            .color(theme::TEXT_PRIMARY),
    );

    ui.label(
        RichText::new(format!("r{},c{}", entry.row, entry.col))
            .font(theme::font_mono(11.0))
            .color(theme::TEXT_MUTED),
    );
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn test_groups_cover_all_twelve_physical_clusters() {
        assert_eq!(TEST_GROUPS, ProbeGroup::ALL);
        assert_eq!(TEST_GROUPS.len(), 12);
        assert!(TEST_GROUPS.contains(&ProbeGroup::Macros));
        assert!(TEST_GROUPS.contains(&ProbeGroup::Nav));
        assert!(TEST_GROUPS.contains(&ProbeGroup::Numpad));
        assert!(TEST_GROUPS.contains(&ProbeGroup::Bottom));
        assert!(TEST_GROUPS.contains(&ProbeGroup::All));

        for group in TEST_GROUPS {
            let batches = probe::build_probe_batches(group, 6).unwrap();
            assert!(
                !batches.is_empty(),
                "LED tester group {group:?} must have at least 1 batch"
            );
            for batch in &batches {
                assert!((1..=6).contains(&batch.entries.len()));
            }
        }
    }

    #[test]
    fn shorten_home_path_replaces_home_prefix() {
        if let Some(home) = std::env::var_os("HOME") {
            let p = Path::new(&home).join(".cache/c989m/probe-restore-0x12.bin");
            assert_eq!(
                shorten_home_path(&p),
                "~/.cache/c989m/probe-restore-0x12.bin"
            );
        }
        assert_eq!(
            shorten_home_path(Path::new("/tmp/probe-restore.bin")),
            "/tmp/probe-restore.bin"
        );
    }

    #[test]
    fn probe_view_renders_headlessly_across_all_twelve_groups_and_modes() {
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..egui::RawInput::default()
        };

        let mut state = AppState::new_demo();
        for group in TEST_GROUPS {
            state.probe_group = group;
            state.probe_batch_index = usize::MAX; // exercises clamping
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let actions = show(ui, &state);
                    assert_eq!(actions.len(), 0);
                });
            });
        }

        state.probe_group = ProbeGroup::Numpad;
        state.probe_batch_index = 0;
        state.probe_active_backup = Some(PathBuf::from("/tmp/probe-restore-0x12.bin"));
        state.probe_backup_mode = Some(ConnectionMode::Live);
        for mode in [
            ConnectionMode::Live,
            ConnectionMode::BootRomRecovery,
            ConnectionMode::Disconnected,
        ] {
            state.connection = mode;
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let actions = show(ui, &state);
                    assert_eq!(actions.len(), 0);
                });
            });
        }
    }
}
