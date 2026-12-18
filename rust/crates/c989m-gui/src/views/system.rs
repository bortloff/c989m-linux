//! System view: device identity & connection controls, backup & strictly validated restore,
//! staged layer maintenance, read-only `settings_0x16.bin` hex inspector, and About/MIT info.

use std::fmt::Write as _;

use c989m_core::{RestoreReport, RestoreStatus, TAIL_MAGIC, checksum16};
use egui::{Align, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke, vec2};

use crate::state::{AppState, ConnectionMode, KeyLayer, UiAction};
use crate::theme::{self, IconKind};
use crate::widgets::chrome::{
    BadgeTone, PillStyle, key_value_row, pill_button, pill_icon_button, section_card,
    segmented_toggle, status_badge, surface_card,
};

/// Render the System, Backup/Restore & Settings inspector view.
pub fn show(ui: &mut egui::Ui, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();

    ScrollArea::vertical()
        .id_salt("system_view_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = (ui.available_width() - 8.0).max(320.0);
            if avail >= 760.0 {
                let gap = 10.0;
                let left_w = ((avail - gap) * 0.48).floor();
                let right_w = (avail - gap - left_w).max(320.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.allocate_ui_with_layout(
                        vec2(left_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(left_w);
                            show_device_card(ui, state, &mut actions);
                            ui.add_space(8.0);
                            show_backup_restore_card(ui, state, &mut actions);
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(right_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(right_w);
                            show_layer_maintenance_card(ui, state, &mut actions);
                            ui.add_space(8.0);
                            show_settings_hex_card(ui, state);
                            ui.add_space(8.0);
                            show_about_card(ui);
                        },
                    );
                });
            } else {
                show_device_card(ui, state, &mut actions);
                ui.add_space(8.0);
                show_backup_restore_card(ui, state, &mut actions);
                ui.add_space(8.0);
                show_layer_maintenance_card(ui, state, &mut actions);
                ui.add_space(8.0);
                show_settings_hex_card(ui, state);
                ui.add_space(8.0);
                show_about_card(ui);
            }
        });

    actions
}

fn show_device_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    section_card(
        ui,
        "Device Identity & Connection",
        Some("USB HID Feature Report transport"),
        |ui| {
            ui.horizontal(|ui| {
                let (label, tone) = match state.connection {
                    ConnectionMode::Live => ("Live Hardware", BadgeTone::Ok),
                    ConnectionMode::Demo => ("Offline Demo Mode", BadgeTone::Cyan),
                    ConnectionMode::Connecting => ("Connecting...", BadgeTone::Neutral),
                    ConnectionMode::Disconnected => ("Disconnected", BadgeTone::Error),
                };
                status_badge(ui, label, tone, false);
            });

            ui.add_space(6.0);
            key_value_row(ui, "Keyboard", "Cloud Nine C989M (ErgoFS)", false);
            key_value_row(ui, "USB VID:PID", "0c45:8006 (if00)", true);

            if let Some(detail) = &state.connection_detail {
                key_value_row(ui, "Transport Status", detail, false);
            }
            if let Some(hidraw) = state
                .diagnostics
                .as_ref()
                .and_then(|d| d.hidraw_path.as_deref())
            {
                let node_text = if state.connection == ConnectionMode::Demo {
                    format!("{hidraw} (detected — inactive in Demo)")
                } else {
                    hidraw.to_owned()
                };
                key_value_row(ui, "HIDRAW Node", &node_text, true);
            }

            ui.add_space(10.0);
            let not_busy = !state.is_busy();

            // Live / Demo mode toggle
            ui.horizontal_wrapped(|ui| {
                let is_demo = state.connection == ConnectionMode::Demo;
                let mode_options = [
                    (false, "Live Hardware", theme::STATUS_OK),
                    (true, "Offline Demo", theme::ACCENT_CYAN),
                ];
                if not_busy && let Some(want_demo) = segmented_toggle(ui, is_demo, &mode_options) {
                    if want_demo {
                        actions.push(UiAction::SwitchToDemo);
                    } else {
                        actions.push(UiAction::ConnectLive);
                    }
                } else if !not_busy {
                    let _ = segmented_toggle(ui, is_demo, &mode_options);
                }
            });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if pill_icon_button(
                    ui,
                    IconKind::Refresh,
                    "Re-read Device",
                    PillStyle::Secondary,
                    not_busy,
                )
                .on_hover_text("Re-read all 5 onboard tables from the active device")
                .clicked()
                {
                    actions.push(UiAction::RefreshDevice);
                }

                if pill_icon_button(
                    ui,
                    IconKind::System,
                    "Open Setup Checklist",
                    PillStyle::Secondary,
                    true,
                )
                .clicked()
                {
                    actions.push(UiAction::OpenSetupModal);
                }
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            let mut confirm_before_flash = !state.skip_apply_confirm;
            if ui
                .checkbox(
                    &mut confirm_before_flash,
                    "Confirm before flashing (Review & Apply modal)",
                )
                .on_hover_text(
                    "When unchecked, clicking Apply Changes in the top bar flashes changed tables directly without opening the review dialog.",
                )
                .changed()
            {
                actions.push(UiAction::SetSkipApplyConfirm(!confirm_before_flash));
            }
        },
    );
}

fn show_backup_restore_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    section_card(
        ui,
        "Backup & Validated Restore",
        Some("100% byte-compatible with c989mctl"),
        |ui| {
            ui.label(
                RichText::new(
                    "Save all 5 onboard flash tables (top_0x10.bin .. fn_0x26.bin) or restore from a previous backup directory/file. Every selected file is strictly validated before any write occurs.",
                )
                .font(theme::font_regular(12.0))
                .color(theme::TEXT_SECONDARY),
            );
            ui.add_space(8.0);

            let not_busy = !state.is_busy();
            let is_live = state.connection == ConnectionMode::Live;
            let backup_tooltip = if is_live {
                "Save all 5 onboard flash tables from your keyboard as .bin files"
            } else {
                "Connect Live Hardware to back up your keyboard"
            };
            ui.horizontal_wrapped(|ui| {
                if pill_button(
                    ui,
                    "Backup All 5 Tables…",
                    PillStyle::Secondary,
                    false,
                    not_busy && is_live,
                )
                .on_hover_text(backup_tooltip)
                .on_disabled_hover_text(backup_tooltip)
                .clicked()
                {
                    actions.push(UiAction::RequestBackupAll);
                }

                if pill_button(
                    ui,
                    "Restore from Backup…",
                    PillStyle::Secondary,
                    false,
                    not_busy,
                )
                .clicked()
                {
                    actions.push(UiAction::RequestRestoreBackup);
                }
            });

            if let Some(preview) = &state.pending_restore_preview {
                ui.add_space(10.0);
                show_restore_preview(ui, state, preview, actions);
            }
        },
    );
}

fn show_restore_preview(
    ui: &mut egui::Ui,
    state: &AppState,
    report: &RestoreReport,
    actions: &mut Vec<UiAction>,
) {
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Validated Restore Preview")
                    .font(theme::font_semibold(13.0))
                    .color(theme::ACCENT_CYAN),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                status_badge(ui, "Pre-flight Valid", BadgeTone::Ok, false);
            });
        });
        ui.label(
            RichText::new(report.source.display().to_string())
                .font(theme::font_mono(11.0))
                .color(theme::TEXT_MUTED),
        );
        ui.add_space(6.0);

        let planned_writes =
            show_restore_outcomes(ui, &report.outcomes, state.pending_restore_force_all);

        ui.add_space(6.0);
        let mut force_all = state.pending_restore_force_all;
        if ui
            .checkbox(&mut force_all, "Force write unchanged tables")
            .changed()
        {
            actions.push(UiAction::SetRestoreForceAll(force_all));
        }

        let mut verify = state.verify_readback;
        if ui
            .checkbox(&mut verify, "Verify read-back after restore")
            .changed()
        {
            actions.push(UiAction::SetVerifyReadback(verify));
        }

        ui.add_space(8.0);
        let can_confirm = !state.is_busy() && planned_writes > 0;
        ui.horizontal(|ui| {
            if pill_icon_button(
                ui,
                IconKind::Flash,
                &format!("Confirm Restore ({planned_writes})"),
                PillStyle::PrimaryMagenta,
                can_confirm,
            )
            .clicked()
            {
                actions.push(UiAction::ConfirmRestoreBackup {
                    source: report.source.clone(),
                    force_all: state.pending_restore_force_all,
                    verify_readback: state.verify_readback,
                });
            }

            if pill_button(ui, "Cancel", PillStyle::Ghost, false, !state.is_busy()).clicked() {
                actions.push(UiAction::CancelRestorePreview);
            }
        });
    });
}

fn show_restore_outcomes(
    ui: &mut egui::Ui,
    outcomes: &[c989m_core::TableRestoreOutcome],
    force_all: bool,
) -> usize {
    let mut planned_writes = 0usize;
    for outcome in outcomes {
        let will_flash = force_all
            || outcome.diff.changed
            || matches!(
                outcome.status,
                RestoreStatus::WouldWrite | RestoreStatus::Restored
            );
        if will_flash {
            planned_writes += 1;
        }

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} ({})",
                    outcome.table.name(),
                    outcome.table.filename()
                ))
                .font(theme::font_semibold(12.0))
                .color(theme::TEXT_PRIMARY),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if will_flash {
                    status_badge(ui, "Will flash", BadgeTone::Magenta, false);
                } else {
                    status_badge(ui, "Unchanged", BadgeTone::Neutral, false);
                }
            });
        });

        if outcome.diff.changed {
            for line in outcome.diff.details.iter().take(4) {
                ui.label(
                    RichText::new(format!("  • {line}"))
                        .font(theme::font_mono(11.0))
                        .color(theme::TEXT_SECONDARY),
                );
            }
            if outcome.diff.details.len() > 4 {
                ui.label(
                    RichText::new(format!(
                        "  • ... and {} more change(s)",
                        outcome.diff.details.len() - 4
                    ))
                    .font(theme::font_mono(10.5))
                    .color(theme::TEXT_MUTED),
                );
            }
        }
    }
    planned_writes
}

fn show_layer_maintenance_card(ui: &mut egui::Ui, _state: &AppState, actions: &mut Vec<UiAction>) {
    section_card(
        ui,
        "Layer Maintenance",
        Some("Staged edits only — never auto-flashes"),
        |ui| {
            ui.label(
                RichText::new(
                    "Resets stage changes in memory only (Top resets to firmware defaults; Fn restores factory media & blank layout).",
                )
                .font(theme::font_regular(12.0))
                .color(theme::TEXT_SECONDARY),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                if pill_button(
                    ui,
                    "Reset Top Layer to Defaults",
                    PillStyle::Secondary,
                    false,
                    true,
                )
                .clicked()
                {
                    actions.push(UiAction::ResetLayerToDefaults(KeyLayer::Top));
                }
                if pill_button(
                    ui,
                    "Reset Fn Layer to Defaults",
                    PillStyle::Secondary,
                    false,
                    true,
                )
                .clicked()
                {
                    actions.push(UiAction::ResetLayerToDefaults(KeyLayer::Fn));
                }
            });
        },
    );
}

fn show_settings_hex_card(ui: &mut egui::Ui, state: &AppState) {
    let settings = state.working.settings();
    let csum = checksum16(settings);
    let tail_ok = settings[62..64] == TAIL_MAGIC;

    section_card(
        ui,
        "Settings Table (settings_0x16.bin)",
        Some("Read-Only in v1"),
        |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                status_badge(ui, "Read-Only in v1", BadgeTone::Neutral, false);
                if tail_ok {
                    status_badge(ui, "Tail AA 55 OK", BadgeTone::Ok, false);
                } else {
                    status_badge(ui, "Tail Invalid", BadgeTone::Error, false);
                }
            });
            key_value_row(
                ui,
                "Size / Checksum16",
                &format!("64 B · 1 chunk (0x16) · 0x{csum:04X}"),
                true,
            );

            let dump = format_settings_hex(settings);
            Frame::NONE
                .fill(theme::BG_CANVAS)
                .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ScrollArea::horizontal()
                        .id_salt("settings_0x16_hex_scroll")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(dump)
                                        .font(theme::font_mono(10.5))
                                        .color(theme::TEXT_SECONDARY),
                                )
                                .extend(),
                            );
                        });
                });

            ui.label(
                RichText::new(
                    "Writing unverified firmware bytes (such as Fn Momentary/Toggle) is disabled in v1 to protect hardware.",
                )
                .font(theme::font_regular(11.0))
                .color(theme::TEXT_MUTED),
            );
        },
    );
}

fn show_about_card(ui: &mut egui::Ui) {
    section_card(
        ui,
        "About",
        Some("Cloud Nine C989M Linux Configurator"),
        |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            key_value_row(
                ui,
                "Version & License",
                &format!("v{} · MIT License", env!("CARGO_PKG_VERSION")),
                true,
            );
            key_value_row(
                ui,
                "Bundled Fonts",
                "Fira Sans (OFL-1.1), DejaVu Sans Mono",
                false,
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "Native Linux configurator (zero background daemon) — 100% file-compatible with c989mctl TOML/JSON profiles and 5-table flash backups.",
                )
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_MUTED),
            );
        },
    );
}

/// Format the 64-byte `settings_0x16.bin` buffer as a clean 4-row × 16-byte hex dump.
pub(crate) fn format_settings_hex(bytes: &[u8; 64]) -> String {
    let mut out = String::with_capacity(256);
    for (row_idx, chunk) in bytes.as_chunks::<16>().0.iter().enumerate() {
        if row_idx > 0 {
            out.push('\n');
        }
        let _ = write!(out, "{:02X}: ", row_idx * 16);
        for (i, &b) in chunk.iter().enumerate() {
            if i == 8 {
                out.push(' ');
            }
            if i > 0 {
                out.push(' ');
            }
            let _ = write!(out, "{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_hex_dump_formats_four_rows_with_aa55_tail() {
        let mut buf = [0u8; 64];
        buf[62] = 0xAA;
        buf[63] = 0x55;
        let dump = format_settings_hex(&buf);
        let lines: Vec<&str> = dump.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("00: 00 00"));
        assert!(lines[3].starts_with("30: "));
        assert!(lines[3].ends_with("AA 55"));
    }
}
