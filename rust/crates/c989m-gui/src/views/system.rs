//! System view: device identity & live firmware version, offline `SR-7` firmware update &
//! `0c45:7040` BootROM recovery card, backup & strictly validated restore, staged layer
//! maintenance, read-only `settings_0x16.bin` hex inspector, and About / embedded License viewer.

use std::fmt::Write as _;
use std::path::Path;

use c989m_core::{FirmwareInspection, RestoreReport, RestoreStatus, TAIL_MAGIC, checksum16};
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, Frame, Id, Key, Layout, Margin, Order,
    RichText, ScrollArea, Sense, Stroke, Vec2, vec2,
};

use crate::state::{
    AppState, ConnectionMode, EMBEDDED_FONT_LICENSES, EMBEDDED_MIT_LICENSE, FirmwareInfo, KeyLayer,
    StagedFirmwarePackage, UiAction,
};
use crate::theme::{self, IconKind};
use crate::widgets::chrome::{
    BadgeTone, PillStyle, key_value_row, pill_button, pill_icon_button, section_card,
    segmented_toggle, status_badge, surface_card,
};

/// Render the System, Firmware Update/Recovery, Backup/Restore & Settings inspector view.
pub fn show(ui: &mut egui::Ui, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();

    ScrollArea::vertical()
        .id_salt("system_view_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = (ui.available_width() - 8.0).max(320.0);
            if avail >= 760.0 {
                let gap = 10.0;
                let left_w = ((avail - gap) * 0.49).floor();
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
                            show_firmware_update_card(ui, state, &mut actions);
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(right_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(right_w);
                            show_backup_restore_card(ui, state, &mut actions);
                            ui.add_space(8.0);
                            show_layer_maintenance_card(ui, state, &mut actions);
                            ui.add_space(8.0);
                            show_settings_hex_card(ui, state);
                            ui.add_space(8.0);
                            show_about_card(ui, state, &mut actions);
                        },
                    );
                });
            } else {
                show_device_card(ui, state, &mut actions);
                ui.add_space(8.0);
                show_firmware_update_card(ui, state, &mut actions);
                ui.add_space(8.0);
                show_backup_restore_card(ui, state, &mut actions);
                ui.add_space(8.0);
                show_layer_maintenance_card(ui, state, &mut actions);
                ui.add_space(8.0);
                show_settings_hex_card(ui, state);
                ui.add_space(8.0);
                show_about_card(ui, state, &mut actions);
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
            ui.spacing_mut().item_spacing.y = 4.5;
            ui.horizontal_wrapped(|ui| {
                let (label, tone) = match state.connection {
                    ConnectionMode::Live => ("Live Hardware", BadgeTone::Ok),
                    ConnectionMode::BootRomRecovery => {
                        ("BootROM Recovery (0c45:7040)", BadgeTone::Warn)
                    }
                    ConnectionMode::Demo => ("Offline Demo Mode", BadgeTone::Cyan),
                    ConnectionMode::Connecting => ("Connecting...", BadgeTone::Neutral),
                    ConnectionMode::Disconnected => ("Disconnected", BadgeTone::Error),
                };
                status_badge(ui, label, tone, false);
            });

            if state.connection == ConnectionMode::BootRomRecovery {
                show_bootrom_identity_banner(ui);
            }

            key_value_row(ui, "Keyboard", "Cloud Nine C989M (ErgoFS)", false);
            key_value_row(
                ui,
                "Controller MCU",
                "SONiX SN32F248B (64 KiB Internal NOR)",
                false,
            );

            let usb_identity = format_usb_identity(state.connection, state.firmware_info.as_ref());
            key_value_row(ui, "USB VID:PID", &usb_identity, true);

            let fw_version =
                format_live_firmware_version(state.connection, state.firmware_info.as_ref());
            let fw_mono = state.firmware_info.is_some()
                && state.connection != ConnectionMode::BootRomRecovery;
            key_value_row(ui, "Firmware Version", &fw_version, fw_mono);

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

            ui.add_space(4.0);
            show_device_connection_controls(ui, state, actions);
        },
    );
}

fn show_bootrom_identity_banner(ui: &mut egui::Ui) {
    Frame::NONE
        .fill(theme::with_alpha(theme::STATUS_WARN, 24))
        .stroke(Stroke::new(
            1.0_f32,
            theme::with_alpha(theme::STATUS_WARN, 150),
        ))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::inline_icon(ui, IconKind::Warning, 15.0, theme::STATUS_WARN);
                ui.label(
                    RichText::new("0c45:7040 (BootROM ISP Recovery)")
                        .font(theme::font_semibold(12.0))
                        .color(theme::STATUS_WARN),
                );
            });
            ui.label(
                RichText::new(
                    "SN32F248B Mask-ROM bootloader active. Select an official firmware package below to recover keyboard firmware over USB.",
                )
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_SECONDARY),
            );
        });
}

fn show_device_connection_controls(
    ui: &mut egui::Ui,
    state: &AppState,
    actions: &mut Vec<UiAction>,
) {
    let not_busy = !state.is_busy() && !state.is_firmware_running();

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

    ui.horizontal_wrapped(|ui| {
        let can_reread = not_busy && state.connection != ConnectionMode::BootRomRecovery;
        let reread_tip = if state.connection == ConnectionMode::BootRomRecovery {
            "Runtime tables are unavailable while in 0c45:7040 BootROM recovery mode"
        } else {
            "Re-read all 5 onboard tables from the active device"
        };
        if pill_icon_button(
            ui,
            IconKind::Refresh,
            "Re-read Device",
            PillStyle::Secondary,
            can_reread,
        )
        .on_hover_text(reread_tip)
        .on_disabled_hover_text(reread_tip)
        .clicked()
        {
            actions.push(UiAction::RefreshDevice);
        }

        if pill_icon_button(
            ui,
            IconKind::System,
            "Open Setup Checklist",
            PillStyle::Secondary,
            !state.is_firmware_running(),
        )
        .clicked()
        {
            actions.push(UiAction::OpenSetupModal);
        }
    });

    ui.separator();
    let mut confirm_before_flash = !state.skip_apply_confirm;
    if ui
        .add_enabled(
            not_busy,
            egui::Checkbox::new(
                &mut confirm_before_flash,
                "Confirm before flashing (Review & Apply modal)",
            ),
        )
        .on_hover_text(
            "Controls routine 5-table Apply Changes only. Full-chip firmware updates always open the confirmation dialog.",
        )
        .changed()
    {
        actions.push(UiAction::SetSkipApplyConfirm(!confirm_before_flash));
    }
}

fn show_firmware_update_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    section_card(
        ui,
        "Firmware Update & Recovery",
        Some("SN32F248B 64 KiB ISP · SR-7 pre-flight"),
        |ui| {
            ui.spacing_mut().item_spacing.y = 5.5;
            let not_locked = !state.is_busy() && !state.is_firmware_running();

            ui.horizontal_wrapped(|ui| {
                if pill_button(
                    ui,
                    "Select Firmware File...",
                    PillStyle::Secondary,
                    false,
                    not_locked,
                )
                .on_hover_text(
                    "Inspect an official C989_FW_Upgrade_V*.exe updater, Intel HEX (.hex), or 64 KiB (.bin) image offline",
                )
                .clicked()
                {
                    actions.push(UiAction::RequestSelectFirmwareFile);
                }

                if state.staged_firmware.is_some()
                    && pill_button(
                        ui,
                        "Clear",
                        PillStyle::Ghost,
                        false,
                        !state.is_firmware_running(),
                    )
                    .clicked()
                {
                    actions.push(UiAction::ClearStagedFirmware);
                }
            });

            if let Some(staged) = &state.staged_firmware {
                show_staged_firmware_summary(ui, state, staged);
            } else {
                ui.label(
                    RichText::new(
                        "Inspects .exe (PE32 RT_RCDATA/4011), .hex (0x00 gap-fill), or 64 KiB .bin containers purely in memory with zero USB traffic.",
                    )
                    .font(theme::font_regular(11.5))
                    .color(theme::TEXT_SECONDARY),
                );
            }

            show_firmware_preservation_controls(ui, state, not_locked, actions);

            let (cta_label, cta_style) = firmware_primary_cta(state.connection);
            let can_open_modal = can_open_firmware_modal(state);
            let cta_tip = if can_open_modal {
                "Open the non-skippable Firmware Flash Confirmation dialog"
            } else if state.staged_firmware.is_none() {
                "Select a verified C989M firmware package (.exe, .hex, or .bin) first"
            } else {
                "Firmware update is blocked until SR-7 validation passes and no transfer is busy"
            };

            ui.horizontal_wrapped(|ui| {
                if pill_icon_button(ui, IconKind::Flash, cta_label, cta_style, can_open_modal)
                    .on_hover_text(cta_tip)
                    .on_disabled_hover_text(cta_tip)
                    .clicked()
                {
                    actions.push(UiAction::OpenFirmwareModal);
                }
            });
        },
    );
}

fn show_staged_firmware_summary(
    ui: &mut egui::Ui,
    state: &AppState,
    staged: &StagedFirmwarePackage,
) {
    let insp = &staged.inspection;
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 3.5;

        ui.horizontal_wrapped(|ui| {
            if insp.valid {
                status_badge(ui, "Verified C989M Firmware", BadgeTone::Ok, false);
            } else {
                status_badge(ui, "Blocked · Invalid Image", BadgeTone::Error, false);
            }
            ui.label(
                RichText::new(file_display_name(&staged.path))
                    .font(theme::font_mono(11.5))
                    .color(theme::TEXT_SECONDARY),
            )
            .on_hover_text(staged.path.display().to_string());
        });

        key_value_row(ui, "Container", &format_container_source(insp), false);
        key_value_row(
            ui,
            "Target MCU",
            &format!("{} ({} B)", insp.chip_name, insp.image_size),
            true,
        );
        key_value_row(
            ui,
            "Embedded Version",
            &format_inspected_version(insp, state.firmware_info.as_ref()),
            true,
        );
        key_value_row(
            ui,
            "Halfword Checksum",
            &format!("0x{:04X} (16-bit LE)", insp.halfword_checksum16),
            true,
        );

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("SHA-256 (0x00 fill)")
                    .font(theme::font_regular(12.5))
                    .color(theme::TEXT_SECONDARY),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(short_sha256(&insp.sha256))
                        .font(theme::font_mono(12.0))
                        .color(theme::TEXT_PRIMARY),
                )
                .on_hover_text(&insp.sha256);
            });
        });

        for err in &insp.errors {
            ui.horizontal_top(|ui| {
                theme::inline_icon(ui, IconKind::Error, 14.0, theme::STATUS_ERR);
                ui.add(
                    egui::Label::new(
                        RichText::new(err)
                            .font(theme::font_regular(11.5))
                            .color(theme::STATUS_ERR),
                    )
                    .wrap(),
                );
            });
        }
        for warn in &insp.warnings {
            ui.horizontal_top(|ui| {
                theme::inline_icon(ui, IconKind::Warning, 14.0, theme::STATUS_WARN);
                ui.add(
                    egui::Label::new(
                        RichText::new(warn)
                            .font(theme::font_regular(11.5))
                            .color(theme::STATUS_WARN),
                    )
                    .wrap(),
                );
            });
        }
    });
}

fn show_firmware_preservation_controls(
    ui: &mut egui::Ui,
    state: &AppState,
    not_locked: bool,
    actions: &mut Vec<UiAction>,
) {
    if state.connection == ConnectionMode::BootRomRecovery {
        ui.label(
            RichText::new(
                "BootROM recovery (0c45:7040): runtime tables cannot be read from bootloader mode. Optionally select a pre-flash backup folder to restore after reboot:",
            )
            .font(theme::font_regular(11.5))
            .color(theme::TEXT_SECONDARY),
        );
        ui.horizontal_wrapped(|ui| {
            if pill_button(
                ui,
                "Restore Backup Folder After Recovery...",
                PillStyle::Secondary,
                false,
                not_locked,
            )
            .clicked()
            {
                actions.push(UiAction::RequestSelectFirmwareRestoreDir);
            }

            if state.firmware_restore_dir.is_some()
                && pill_button(
                    ui,
                    "Clear",
                    PillStyle::Ghost,
                    false,
                    !state.is_firmware_running(),
                )
                .clicked()
            {
                actions.push(UiAction::ClearFirmwareRestoreDir);
            }
        });

        match &state.firmware_restore_dir {
            Some(dir) => {
                ui.label(
                    RichText::new(format!("Post-recovery restore: {}", shorten_home_path(dir)))
                        .font(theme::font_mono(11.0))
                        .color(theme::ACCENT_CYAN),
                );
            }
            None => {
                ui.label(
                    RichText::new("Post-recovery restore: None selected (factory defaults)")
                        .font(theme::font_mono(11.0))
                        .color(theme::TEXT_MUTED),
                );
            }
        }
    } else {
        let mut preserve = state.firmware_preserve_config;
        if ui
            .add_enabled(
                !state.is_firmware_running(),
                egui::Checkbox::new(
                    &mut preserve,
                    "Preserve keymaps, lighting & Smart Wheel",
                ),
            )
            .on_hover_text(
                "Automatically writes an fsync 5-table backup to ~/.local/state/c989m/fw-backups/<timestamp>/ (SR-9) before ISP entry and restores all 5 tables after reboot.",
            )
            .changed()
        {
            actions.push(UiAction::SetFirmwarePreserveConfig(preserve));
        }
    }
}

fn show_backup_restore_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    section_card(
        ui,
        "Backup & Validated Restore",
        Some("100% byte-compatible with c989mctl"),
        |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.label(
                RichText::new(
                    "Save all 5 onboard flash tables (top_0x10.bin .. fn_0x26.bin) or restore from a backup directory/file after strict SR-3 validation.",
                )
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_SECONDARY),
            );

            let not_busy = !state.is_busy() && !state.is_firmware_running();
            let is_live = state.connection == ConnectionMode::Live;
            let backup_tooltip = if is_live {
                "Save all 5 onboard flash tables from your keyboard as .bin files"
            } else {
                "Connect Live Hardware (0c45:8006) to back up your keyboard"
            };
            ui.horizontal_wrapped(|ui| {
                if pill_button(
                    ui,
                    "Backup All 5 Tables...",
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

                let can_restore = not_busy && state.connection != ConnectionMode::BootRomRecovery;
                if pill_button(
                    ui,
                    "Restore from Backup...",
                    PillStyle::Secondary,
                    false,
                    can_restore,
                )
                .clicked()
                {
                    actions.push(UiAction::RequestRestoreBackup);
                }
            });

            if let Some(preview) = &state.pending_restore_preview {
                ui.add_space(4.0);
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
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Validated Restore Preview")
                    .font(theme::font_semibold(13.0))
                    .color(theme::ACCENT_CYAN),
            );
            status_badge(ui, "Pre-flight Valid", BadgeTone::Ok, false);
        });
        ui.label(
            RichText::new(report.source.display().to_string())
                .font(theme::font_mono(11.0))
                .color(theme::TEXT_MUTED),
        );
        ui.add_space(4.0);

        let planned_writes =
            show_restore_outcomes(ui, &report.outcomes, state.pending_restore_force_all);

        ui.add_space(4.0);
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

        ui.add_space(6.0);
        let can_confirm = !state.is_busy() && !state.is_firmware_running() && planned_writes > 0;
        ui.horizontal_wrapped(|ui| {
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

            if pill_button(
                ui,
                "Cancel",
                PillStyle::Ghost,
                false,
                !state.is_busy() && !state.is_firmware_running(),
            )
            .clicked()
            {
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
                    RichText::new(format!("  - {line}"))
                        .font(theme::font_mono(11.0))
                        .color(theme::TEXT_SECONDARY),
                );
            }
            if outcome.diff.details.len() > 4 {
                ui.label(
                    RichText::new(format!(
                        "  - ... and {} more change(s)",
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

fn show_layer_maintenance_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    section_card(
        ui,
        "Layer Maintenance",
        Some("Staged edits only — never auto-flashes"),
        |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.label(
                RichText::new(
                    "Resets stage changes in memory only (Top resets to firmware defaults; Fn restores factory media & blank layout).",
                )
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_SECONDARY),
            );
            let can_reset = !state.is_busy() && !state.is_firmware_running();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                if pill_button(
                    ui,
                    "Reset Top Layer to Defaults",
                    PillStyle::Secondary,
                    false,
                    can_reset,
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
                    can_reset,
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
            ui.horizontal_wrapped(|ui| {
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
                .inner_margin(Margin::symmetric(10, 6))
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
                    "Writing unverified firmware bytes (such as Fn Momentary/Toggle) is disabled to protect hardware.",
                )
                .font(theme::font_regular(11.0))
                .color(theme::TEXT_MUTED),
            );
        },
    );
}

fn show_about_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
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
            ui.label(
                RichText::new(
                    "Standalone native Linux configurator & SN32F248B firmware suite — 100% file-compatible with c989mctl.",
                )
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_MUTED),
            );
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                if pill_button(
                    ui,
                    "View MIT & Font Licenses",
                    PillStyle::Secondary,
                    false,
                    !state.is_firmware_running(),
                )
                .on_hover_text(
                    "View embedded project MIT License and Fira Sans / DejaVu Sans Mono notices (also via c989m-gui --licenses)",
                )
                .clicked()
                {
                    actions.push(UiAction::SetShowLicenseModal(true));
                }
            });
        },
    );
}

/// Render the embedded scrollable monospace MIT & Font License Viewer modal overlay.
pub fn show_license_modal(ctx: &Context, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    if !state.show_license_modal {
        return actions;
    }

    let screen = ctx.content_rect();
    let mut scrim_clicked = false;

    Area::new(Id::new("license_modal_scrim"))
        .order(Order::Middle)
        .fade_in(false)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            scrim_clicked = resp.clicked();
            ui.painter().rect_filled(
                rect,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(8, 10, 14, 198),
            );
        });

    let esc_close = !ctx.wants_keyboard_input()
        && !state.is_firmware_running()
        && ctx.input(|i| i.key_pressed(Key::Escape));

    let card_width = (screen.width() - 56.0).clamp(460.0, 740.0);
    let max_body_height = (screen.height() - 225.0).clamp(200.0, 480.0);
    let full_text = combined_license_text();

    let mut card_rect = egui::Rect::NOTHING;
    Area::new(Id::new("license_modal_card"))
        .order(Order::Foreground)
        .fade_in(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            let frame_resp = Frame::NONE
                .fill(theme::BG_PANEL)
                .stroke(Stroke::new(1.5_f32, theme::BORDER_STRONG))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(18))
                .show(ui, |ui| {
                    ui.set_width(card_width);
                    show_license_modal_header(ui);
                    ui.add_space(8.0);
                    show_license_modal_body(ui, &full_text, max_body_height);
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);
                    show_license_modal_footer(ui, &full_text, &mut actions);
                });
            card_rect = frame_resp.response.rect;
        });

    let pointer_pos = ctx.input(|i| i.pointer.interact_pos());
    let clicked_outside = scrim_clicked && pointer_pos.is_none_or(|pos| !card_rect.contains(pos));
    if (esc_close || clicked_outside) && !state.is_firmware_running() {
        actions.push(UiAction::SetShowLicenseModal(false));
    }

    actions
}

fn show_license_modal_header(ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        theme::inline_icon(ui, IconKind::Profiles, 19.0, theme::ACCENT_CYAN);
        ui.label(
            RichText::new("MIT & Bundled Font Licenses")
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            status_badge(ui, "Embedded · Offline", BadgeTone::Cyan, false);
        });
    });
    ui.add_space(3.0);
    ui.label(
        RichText::new(
            "Compile-time embedded MIT project license and SIL OFL-1.1 / Bitstream Vera font notices (also printable via c989m-gui --licenses).",
        )
        .font(theme::font_regular(12.0))
        .color(theme::TEXT_SECONDARY),
    );
}

fn show_license_modal_body(ui: &mut egui::Ui, full_text: &str, max_body_height: f32) {
    Frame::NONE
        .fill(theme::BG_CANVAS)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt("license_modal_scroll")
                .max_height(max_body_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(full_text)
                                .font(theme::font_mono(11.0))
                                .color(theme::TEXT_PRIMARY),
                        )
                        .wrap()
                        .selectable(true),
                    );
                });
        });
}

fn show_license_modal_footer(ui: &mut egui::Ui, full_text: &str, actions: &mut Vec<UiAction>) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Satisfies SIL OFL-1.1 Condition 2 for single-binary distribution.")
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_MUTED),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pill_button(ui, "Close", PillStyle::PrimaryCyan, false, true).clicked() {
                actions.push(UiAction::SetShowLicenseModal(false));
            }
            if pill_icon_button(ui, IconKind::Copy, "Copy All", PillStyle::Secondary, true)
                .on_hover_text("Copy full MIT and bundled font license notices to clipboard")
                .clicked()
            {
                actions.push(UiAction::CopyText(full_text.to_owned()));
            }
        });
    });
}

/// Build the combined project MIT + bundled font license text rendered in the License Viewer.
pub(crate) fn combined_license_text() -> String {
    format!(
        "=== Cloud Nine C989M Linux Configurator (MIT License) ===\n\n{}\n\n=== Bundled Font Licenses (Fira Sans & DejaVu Sans Mono) ===\n\n{}",
        EMBEDDED_MIT_LICENSE.trim(),
        EMBEDDED_FONT_LICENSES.trim()
    )
}

/// Format the USB VID:PID identity line for the current connection mode.
pub(crate) fn format_usb_identity(mode: ConnectionMode, info: Option<&FirmwareInfo>) -> String {
    match mode {
        ConnectionMode::BootRomRecovery => "0c45:7040 (BootROM ISP Recovery)".to_owned(),
        ConnectionMode::Live | ConnectionMode::Demo => info.map_or_else(
            || "0c45:8006 (if00)".to_owned(),
            |fw| format!("{:04x}:{:04x} (if00)", fw.vid, fw.pid),
        ),
        ConnectionMode::Connecting | ConnectionMode::Disconnected => "0c45:8006 (if00)".to_owned(),
    }
}

/// Format the live or Demo runtime firmware version display string.
pub(crate) fn format_live_firmware_version(
    mode: ConnectionMode,
    info: Option<&FirmwareInfo>,
) -> String {
    match mode {
        ConnectionMode::BootRomRecovery => "Unprogrammed / Mask-ROM Bootloader".to_owned(),
        ConnectionMode::Live | ConnectionMode::Demo => info.map_or_else(
            || "Unknown".to_owned(),
            |fw| match fw.usb_bcd {
                Some(usb) if usb != fw.bcd_version => format!(
                    "v{} (BCD 0x{:04X} · USB 0x{:04X})",
                    fw.bcd_version,
                    fw.bcd_version.raw(),
                    usb.raw()
                ),
                Some(_) | None => {
                    format!("v{} (BCD 0x{:04X})", fw.bcd_version, fw.bcd_version.raw())
                }
            },
        ),
        ConnectionMode::Connecting => "Querying...".to_owned(),
        ConnectionMode::Disconnected => info.map_or_else(
            || "Unavailable (disconnected)".to_owned(),
            |fw| {
                format!(
                    "v{} (BCD 0x{:04X} · cached)",
                    fw.bcd_version,
                    fw.bcd_version.raw()
                )
            },
        ),
    }
}

/// Primary firmware CTA button label and visual style for `mode`.
pub(crate) const fn firmware_primary_cta(mode: ConnectionMode) -> (&'static str, PillStyle) {
    match mode {
        ConnectionMode::BootRomRecovery => {
            ("Recover Keyboard Firmware...", PillStyle::PrimaryMagenta)
        }
        ConnectionMode::Demo => ("Simulate Firmware Update...", PillStyle::PrimaryCyan),
        ConnectionMode::Live | ConnectionMode::Connecting | ConnectionMode::Disconnected => {
            ("Update Firmware...", PillStyle::PrimaryMagenta)
        }
    }
}

/// Returns `true` iff a verified firmware image is staged and the worker is idle.
pub(crate) fn can_open_firmware_modal(state: &AppState) -> bool {
    !state.is_busy()
        && !state.is_firmware_running()
        && state
            .staged_firmware
            .as_ref()
            .is_some_and(|staged| staged.inspection.valid && staged.image.is_some())
}

pub(crate) fn format_container_source(insp: &FirmwareInspection) -> String {
    insp.source_member.as_ref().map_or_else(
        || insp.container_format.label().to_owned(),
        |member| {
            let short_member = member.rsplit(['/', '\\']).next().unwrap_or(member.as_str());
            format!("{} -> {short_member}", insp.container_format.label())
        },
    )
}

fn format_inspected_version(insp: &FirmwareInspection, live: Option<&FirmwareInfo>) -> String {
    insp.bcd_version.map_or_else(
        || "Unrecognized".to_owned(),
        |ver| {
            if live.is_some_and(|fw| fw.bcd_version == ver) {
                format!("v{ver} (BCD 0x{:04X} · matches onboard)", ver.raw())
            } else {
                format!("v{ver} (BCD 0x{:04X})", ver.raw())
            }
        },
    )
}

pub(crate) fn short_sha256(digest: &str) -> String {
    digest.get(..16).map_or_else(
        || digest.to_owned(),
        |prefix| {
            if digest.len() > 16 {
                format!("{prefix}...")
            } else {
                prefix.to_owned()
            }
        },
    )
}

pub(crate) fn file_display_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .map_or_else(|| path.display().to_string(), str::to_owned)
}

pub(crate) fn shorten_home_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
        && let Ok(rel) = path.strip_prefix(Path::new(&home))
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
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
    use std::path::PathBuf;
    use std::sync::Arc;

    use c989m_core::{BcdVersion, FIRMWARE_IMAGE_SIZE, FirmwareContainerFormat};

    use super::*;
    use crate::state::BusyProgress;

    fn heap_zero_firmware_image() -> Arc<[u8; FIRMWARE_IMAGE_SIZE]> {
        let boxed: Box<[u8; FIRMWARE_IMAGE_SIZE]> = vec![0u8; FIRMWARE_IMAGE_SIZE]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        Arc::from(boxed)
    }

    fn sample_inspection(valid: bool) -> FirmwareInspection {
        FirmwareInspection {
            valid,
            container_format: FirmwareContainerFormat::Pe32Exe,
            source_member: Some("Settings\\FWFiles\\SN32F240B_32.hex".to_owned()),
            chip_name: "SN32F248B".to_owned(),
            image_size: FIRMWARE_IMAGE_SIZE,
            usb_vid: Some(0x0C45),
            usb_pid: Some(0x8006),
            bcd_version: Some(BcdVersion::V1_82),
            sha256: "f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d".to_owned(),
            halfword_checksum16: 0x7855,
            initial_sp: 0x2000_1658,
            reset_handler: 0x0000_5B41,
            start_linear_address: Some(0x0000_00C1),
            vectors_ok: valid,
            descriptor_ok: valid,
            enter_isp_magic_ok: valid,
            factory_tails_ok: valid,
            cs1_footer_ok: valid,
            errors: if valid {
                Vec::new()
            } else {
                vec!["SR-7.6: missing SONiX CS1 footer 55 55 AA AA at 0xFFFC".to_owned()]
            },
            warnings: Vec::new(),
        }
    }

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

    #[test]
    fn live_firmware_version_and_usb_identity_reflect_connection_modes() {
        let info = FirmwareInfo::demo_v1_82();
        assert_eq!(
            format_live_firmware_version(ConnectionMode::Live, Some(&info)),
            "v1.82 (BCD 0x0182)"
        );
        assert_eq!(
            format_live_firmware_version(ConnectionMode::Demo, Some(&info)),
            "v1.82 (BCD 0x0182)"
        );
        assert_eq!(
            format_live_firmware_version(ConnectionMode::BootRomRecovery, None),
            "Unprogrammed / Mask-ROM Bootloader"
        );
        assert_eq!(
            format_usb_identity(ConnectionMode::Live, Some(&info)),
            "0c45:8006 (if00)"
        );
        assert_eq!(
            format_usb_identity(ConnectionMode::BootRomRecovery, None),
            "0c45:7040 (BootROM ISP Recovery)"
        );
    }

    #[test]
    fn firmware_primary_cta_and_gating_follow_mode_and_sr7_validity() {
        assert_eq!(
            firmware_primary_cta(ConnectionMode::Live),
            ("Update Firmware...", PillStyle::PrimaryMagenta)
        );
        assert_eq!(
            firmware_primary_cta(ConnectionMode::BootRomRecovery),
            ("Recover Keyboard Firmware...", PillStyle::PrimaryMagenta)
        );
        assert_eq!(
            firmware_primary_cta(ConnectionMode::Demo),
            ("Simulate Firmware Update...", PillStyle::PrimaryCyan)
        );

        let mut state = AppState::new_demo();
        assert!(!can_open_firmware_modal(&state));

        state.staged_firmware = Some(StagedFirmwarePackage {
            path: PathBuf::from("/tmp/bad.bin"),
            inspection: sample_inspection(false),
            image: None,
        });
        assert!(!can_open_firmware_modal(&state));

        state.staged_firmware = Some(StagedFirmwarePackage {
            path: PathBuf::from("/tmp/C989_FW_Upgrade_V1.82.exe"),
            inspection: sample_inspection(true),
            image: Some(heap_zero_firmware_image()),
        });
        assert!(can_open_firmware_modal(&state));

        state.busy = Some(BusyProgress {
            label: "Busy...".to_owned(),
            step: 1,
            total: 2,
        });
        assert!(!can_open_firmware_modal(&state));
    }

    #[test]
    fn combined_license_text_embeds_mit_and_font_notices() {
        let text = combined_license_text();
        assert!(text.contains("MIT License"));
        assert!(text.contains("SIL OPEN FONT LICENSE") || text.contains("Fira Sans"));
        assert!(text.contains("DejaVu"));
    }

    #[test]
    fn system_view_and_license_modal_render_headlessly_across_modes() {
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
        state.staged_firmware = Some(StagedFirmwarePackage {
            path: PathBuf::from("/tmp/C989_FW_Upgrade_V1.82.exe"),
            inspection: sample_inspection(true),
            image: Some(heap_zero_firmware_image()),
        });
        state.show_license_modal = true;

        for mode in [
            ConnectionMode::Demo,
            ConnectionMode::Live,
            ConnectionMode::BootRomRecovery,
            ConnectionMode::Disconnected,
        ] {
            state.connection = mode;
            if mode == ConnectionMode::BootRomRecovery {
                state.firmware_info = None;
                state.firmware_restore_dir = Some(PathBuf::from("/tmp/fw-backups/20261220-113000"));
            } else {
                state.firmware_info = Some(FirmwareInfo::demo_v1_82());
            }
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let actions = show(ui, &state);
                    assert_eq!(actions.len(), 0);
                });
                let modal_actions = show_license_modal(ctx, &state);
                assert_eq!(modal_actions.len(), 0);
            });
        }
    }
}
