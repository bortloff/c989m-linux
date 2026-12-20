//! Dedicated non-skippable Firmware Flash Confirmation & Locked 1,024-Page Progress Modal.
//!
//! Renders all active [`FirmwareFlashState`] lifecycle states (`Confirming`, `Running`,
//! `HeldInBootRom`, and `Completed`) using a pure `&AppState -> Vec<UiAction>` contract.
//! Never bypassed by `GuiPrefs::skip_apply_confirm`.

use std::cmp::Ordering;
use std::path::Path;
use std::time::{Duration, Instant};

use c989m_core::{DeviceMode, FIRMWARE_TOTAL_PAGES, FirmwarePhase, FirmwareUpdateReport, backup};
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, Frame, Id, Layout, Margin, Order,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2, vec2,
};

use crate::state::{AppState, ConnectionMode, FirmwareFlashState, StagedFirmwarePackage, UiAction};
use crate::theme::{self, IconKind};
use crate::views::system::{
    file_display_name, format_container_source, format_live_firmware_version, short_sha256,
    shorten_home_path,
};
use crate::widgets::chrome::{
    BadgeTone, PillStyle, key_value_row, pill_button, pill_icon_button, status_badge, surface_card,
};

/// Render the Firmware Flash Confirmation, Locked 1,024-Page Progress, `SR-10` BootROM Hold,
/// or Completion Summary modal overlay.
pub fn show(ctx: &Context, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    if matches!(state.firmware_flash, FirmwareFlashState::Idle) {
        return actions;
    }

    if state.firmware_flash.is_running() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    let screen = ctx.content_rect();
    Area::new(Id::new("firmware_modal_scrim"))
        .order(Order::Middle)
        .fade_in(false)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(
                rect,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(8, 10, 14, 208),
            );
        });

    let card_width = (screen.width() - 48.0).clamp(460.0, 680.0);
    let max_body_height = (screen.height() - 220.0).clamp(220.0, 480.0);
    let border_color = modal_border_color(&state.firmware_flash);

    Area::new(Id::new("firmware_modal_card"))
        .order(Order::Foreground)
        .fade_in(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(theme::BG_PANEL)
                .stroke(Stroke::new(1.5_f32, border_color))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(18))
                .show(ui, |ui| {
                    ui.set_width(card_width);
                    show_modal_contents(ui, state, max_body_height, &mut actions);
                });
        });

    actions
}

fn modal_border_color(flash_state: &FirmwareFlashState) -> Color32 {
    match flash_state {
        FirmwareFlashState::Idle | FirmwareFlashState::Confirming => theme::BORDER_STRONG,
        FirmwareFlashState::Running { .. } => theme::with_alpha(theme::ACCENT_CYAN, 175),
        FirmwareFlashState::HeldInBootRom { .. } => theme::with_alpha(theme::STATUS_WARN, 190),
        FirmwareFlashState::Completed(_) => theme::with_alpha(theme::STATUS_OK, 175),
    }
}

fn show_modal_contents(
    ui: &mut egui::Ui,
    state: &AppState,
    max_body_height: f32,
    actions: &mut Vec<UiAction>,
) {
    match &state.firmware_flash {
        FirmwareFlashState::Idle => {}
        FirmwareFlashState::Confirming => {
            show_confirming_state(ui, state, max_body_height, actions);
        }
        FirmwareFlashState::Running {
            phase,
            page,
            total_pages,
            backup_dir,
            started_at,
        } => {
            show_running_state(
                ui,
                state,
                *phase,
                *page,
                *total_pages,
                backup_dir.as_deref(),
                *started_at,
                max_body_height,
            );
        }
        FirmwareFlashState::HeldInBootRom {
            expected_checksum,
            actual_checksum,
            detail,
            backup_dir,
        } => {
            show_held_in_bootrom_state(
                ui,
                state,
                *expected_checksum,
                *actual_checksum,
                detail,
                backup_dir.as_deref(),
                max_body_height,
                actions,
            );
        }
        FirmwareFlashState::Completed(report) => {
            show_completed_state(ui, report, max_body_height, actions);
        }
    }
}

fn show_confirming_state(
    ui: &mut egui::Ui,
    state: &AppState,
    max_body_height: f32,
    actions: &mut Vec<UiAction>,
) {
    let is_demo = state.connection == ConnectionMode::Demo;
    let (heading, icon_color, badge_text, badge_tone) = match state.connection {
        ConnectionMode::Demo => (
            "Simulate Firmware Update",
            theme::ACCENT_CYAN,
            "Demo Simulation",
            BadgeTone::Cyan,
        ),
        ConnectionMode::BootRomRecovery => (
            "Confirm BootROM Firmware Recovery",
            theme::STATUS_WARN,
            "0c45:7040 ISP Recovery",
            BadgeTone::Warn,
        ),
        ConnectionMode::Live => (
            "Confirm Firmware Update",
            theme::ACCENT_MAGENTA,
            "64 KiB Full-Chip ISP",
            BadgeTone::Magenta,
        ),
        ConnectionMode::Connecting | ConnectionMode::Disconnected => (
            "Confirm Firmware Update",
            theme::STATUS_ERR,
            "Device Offline",
            BadgeTone::Error,
        ),
    };

    ui.horizontal_wrapped(|ui| {
        theme::inline_icon(ui, IconKind::Flash, 20.0, icon_color);
        ui.label(
            RichText::new(heading)
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            status_badge(ui, badge_text, badge_tone, false);
        });
    });

    ui.add_space(6.0);
    show_confirm_safety_banner(ui, is_demo);
    ui.add_space(8.0);

    ScrollArea::vertical()
        .id_salt("firmware_modal_confirm_scroll")
        .max_height(max_body_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            show_confirm_target_card(ui, state);
            ui.add_space(8.0);
            show_confirm_backup_plan_card(ui, state);
        });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);
    show_confirm_footer(ui, state, actions);
}

fn show_confirm_safety_banner(ui: &mut egui::Ui, is_demo: bool) {
    let (accent, icon, title, subtitle) = if is_demo {
        (
            theme::ACCENT_CYAN,
            IconKind::System,
            "Demo Simulation — Zero Hardware I/O",
            "Steps through the 10-stage SN32F248B Mask-ROM ISP state machine in memory against MockIspTransport. Nothing is written to physical USB hardware.",
        )
    } else {
        (
            theme::STATUS_WARN,
            IconKind::Warning,
            "Do not unplug the keyboard during firmware programming (~10s)",
            "Programming erases and rewrites all 1,024 internal NOR pages (64 KiB). If interrupted, SN32F248B cold-boots safely as 0c45:7040 for USB recovery.",
        )
    };

    Frame::NONE
        .fill(theme::with_alpha(accent, 24))
        .stroke(Stroke::new(1.0_f32, theme::with_alpha(accent, 150)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(11, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::inline_icon(ui, icon, 16.0, accent);
                ui.label(
                    RichText::new(title)
                        .font(theme::font_semibold(12.5))
                        .color(accent),
                );
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(subtitle)
                    .font(theme::font_regular(11.5))
                    .color(theme::TEXT_SECONDARY),
            );
        });
}

fn show_confirm_target_card(ui: &mut egui::Ui, state: &AppState) {
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Device & Verified Target Firmware")
                    .font(theme::font_semibold(13.0))
                    .color(theme::TEXT_PRIMARY),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if state
                    .staged_firmware
                    .as_ref()
                    .is_some_and(|s| s.inspection.valid)
                {
                    status_badge(ui, "SR-7 Verified", BadgeTone::Ok, false);
                } else {
                    status_badge(ui, "Invalid Package", BadgeTone::Error, false);
                }
            });
        });

        key_value_row(
            ui,
            "Current Device",
            &format_current_device_summary(state),
            true,
        );

        if let Some(pkg) = &state.staged_firmware {
            show_confirm_package_rows(ui, pkg);
        } else {
            key_value_row(ui, "Staged Package", "No firmware file selected", false);
        }
    });
}

fn show_confirm_package_rows(ui: &mut egui::Ui, pkg: &StagedFirmwarePackage) {
    let insp = &pkg.inspection;
    let file_name = file_display_name(&pkg.path);
    let source = format_container_source(insp);
    key_value_row(
        ui,
        "Package Source",
        &format!("{file_name} ({source})"),
        false,
    );

    let target_ver = insp.bcd_version.map_or_else(
        || "Unknown".to_owned(),
        |v| format!("v{v} (BCD 0x{:04X})", v.raw()),
    );
    key_value_row(
        ui,
        "Target MCU & Version",
        &format!("{} · {target_ver}", insp.chip_name),
        true,
    );
    key_value_row(
        ui,
        "Halfword Checksum",
        &format!(
            "0x{:04X} (16-bit LE · 1,024 x 64 B pages)",
            insp.halfword_checksum16
        ),
        true,
    );
    key_value_row(ui, "SHA-256 (0x00 fill)", &insp.sha256, true);
}

fn show_confirm_backup_plan_card(ui: &mut egui::Ui, state: &AppState) {
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;

        ui.label(
            RichText::new("Backup & Configuration Preservation Plan")
                .font(theme::font_semibold(13.0))
                .color(theme::TEXT_PRIMARY),
        );

        let backup_dest = match state.connection {
            ConnectionMode::BootRomRecovery => {
                "Skipped (runtime tables unreadable in 0c45:7040 BootROM)".to_owned()
            }
            ConnectionMode::Demo => {
                format!("{} (simulated)", default_fw_backup_template_display())
            }
            ConnectionMode::Live | ConnectionMode::Connecting | ConnectionMode::Disconnected => {
                default_fw_backup_template_display()
            }
        };
        key_value_row(ui, "Pre-Flash Backup (SR-9)", &backup_dest, true);

        let preservation = format_preservation_summary(state);
        key_value_row(ui, "Post-Reboot Config", &preservation, false);
        key_value_row(
            ui,
            "ISP Safety Gates",
            "SR-8 Chip ID 0x0320 · SR-10 Pre-0x07 Hold · SR-11 Lock",
            true,
        );
    });
}

fn show_confirm_footer(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let not_busy = !state.is_busy();
    let device_ready = matches!(
        state.connection,
        ConnectionMode::Live | ConnectionMode::BootRomRecovery | ConnectionMode::Demo
    );
    let pkg_ready = state
        .staged_firmware
        .as_ref()
        .is_some_and(|s| s.inspection.valid && s.image.is_some());
    let can_confirm = not_busy && device_ready && pkg_ready;
    let (cta_label, cta_style) = confirm_cta_label_and_style(state.connection);

    ui.horizontal_wrapped(|ui| {
        let note = if device_ready {
            "Dedicated full-chip confirmation (never skipped by routine Apply preference)."
        } else {
            "Connect keyboard (0c45:8006 / 0c45:7040) or switch to Demo Mode first."
        };
        ui.label(
            RichText::new(note)
                .font(theme::font_regular(11.5))
                .color(if device_ready {
                    theme::TEXT_MUTED
                } else {
                    theme::STATUS_WARN
                }),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pill_icon_button(ui, IconKind::Flash, cta_label, cta_style, can_confirm).clicked() {
                actions.push(UiAction::ConfirmStartFirmwareUpdate);
            }
            if pill_button(ui, "Cancel", PillStyle::Secondary, false, not_busy).clicked() {
                actions.push(UiAction::CloseFirmwareModal);
            }
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn show_running_state(
    ui: &mut egui::Ui,
    state: &AppState,
    phase: FirmwarePhase,
    page: usize,
    total_pages: usize,
    backup_dir: Option<&Path>,
    started_at: Instant,
    max_body_height: f32,
) {
    let is_demo = state.connection == ConnectionMode::Demo;
    let accent = if is_demo {
        theme::ACCENT_CYAN
    } else {
        theme::ACCENT_MAGENTA
    };
    let heading = match state.connection {
        ConnectionMode::Demo => "Simulating Firmware Update...",
        ConnectionMode::BootRomRecovery => "Recovering Keyboard Firmware...",
        ConnectionMode::Live | ConnectionMode::Connecting | ConnectionMode::Disconnected => {
            "Programming Keyboard Firmware..."
        }
    };
    let elapsed_secs = started_at.elapsed().as_secs_f32();

    ui.horizontal_wrapped(|ui| {
        theme::inline_icon(ui, IconKind::Lock, 20.0, accent);
        ui.label(
            RichText::new(heading)
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let tone = if is_demo {
                BadgeTone::Cyan
            } else {
                BadgeTone::Warn
            };
            status_badge(ui, &format!("Elapsed {elapsed_secs:.1}s"), tone, false);
        });
    });

    ui.add_space(6.0);
    show_confirm_safety_banner(ui, is_demo);
    ui.add_space(8.0);

    ScrollArea::vertical()
        .id_salt("firmware_modal_running_scroll")
        .max_height(max_body_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            show_milestone_checklist(ui, phase, is_demo);
            ui.add_space(8.0);
            show_page_progress_card(ui, phase, page, total_pages, backup_dir, accent);
        });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        theme::inline_icon(ui, IconKind::Lock, 14.0, theme::TEXT_MUTED);
        ui.label(
            RichText::new(
                "SR-11 transaction lock active — window close, tab switching, and Escape dismissal are disabled until verification finishes.",
            )
            .font(theme::font_regular(11.5))
            .color(theme::TEXT_MUTED),
        );
    });
}

fn show_milestone_checklist(ui: &mut egui::Ui, active_phase: FirmwarePhase, is_demo: bool) {
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;

        ui.label(
            RichText::new("6-Step ISP Programming Milestones")
                .font(theme::font_semibold(13.0))
                .color(theme::TEXT_PRIMARY),
        );

        let active_step = active_phase.step_number();
        let active_tone = if is_demo {
            BadgeTone::Cyan
        } else {
            BadgeTone::Magenta
        };
        let active_color = if is_demo {
            theme::ACCENT_CYAN
        } else {
            theme::ACCENT_MAGENTA
        };

        for milestone in FirmwarePhase::ALL {
            let num = milestone.step_number();
            let cmp = num.cmp(&active_step);
            ui.horizontal(|ui| match cmp {
                Ordering::Less => {
                    theme::inline_icon(ui, IconKind::Check, 15.0, theme::STATUS_OK);
                    ui.label(
                        RichText::new(format!("{num}. {}", milestone.label()))
                            .font(theme::font_regular(12.0))
                            .color(theme::TEXT_SECONDARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        status_badge(ui, "Done", BadgeTone::Ok, false);
                    });
                }
                Ordering::Equal => {
                    theme::inline_icon(ui, IconKind::Flash, 15.0, active_color);
                    ui.label(
                        RichText::new(format!("{num}. {}", milestone.label()))
                            .font(theme::font_semibold(12.5))
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        status_badge(ui, "Active", active_tone, false);
                    });
                }
                Ordering::Greater => {
                    ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover());
                    ui.label(
                        RichText::new(format!("{num}. {}", milestone.label()))
                            .font(theme::font_regular(12.0))
                            .color(theme::TEXT_MUTED),
                    );
                }
            });
        }
    });
}

fn show_page_progress_card(
    ui: &mut egui::Ui,
    phase: FirmwarePhase,
    page: usize,
    total_pages: usize,
    backup_dir: Option<&Path>,
    accent: Color32,
) {
    let denom = if total_pages == 0 {
        FIRMWARE_TOTAL_PAGES
    } else {
        total_pages
    };
    let clamped_page = page.min(denom);
    let frac = compute_progress_fraction(phase, clamped_page, denom);
    let pct = (frac * 100.0).clamp(0.0, 100.0);

    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("Step {} · {}", phase.step_number(), phase.label()))
                    .font(theme::font_semibold(12.5))
                    .color(accent),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{clamped_page} / {denom} pages ({pct:.0}%)"))
                        .font(theme::font_mono(11.5))
                        .color(theme::TEXT_PRIMARY),
                );
            });
        });

        ui.add_space(5.0);
        let w = ui.available_width().max(120.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w, 12.0), Sense::hover());
        if ui.is_rect_visible(rect) {
            ui.painter().rect(
                rect,
                CornerRadius::same(6),
                theme::BG_CANVAS,
                Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                StrokeKind::Inside,
            );
            let fill_w = (rect.width() * frac).max(6.0).min(rect.width());
            let fill_rect = egui::Rect::from_min_size(rect.min, vec2(fill_w, rect.height()));
            ui.painter()
                .rect_filled(fill_rect, CornerRadius::same(6), accent);
        }

        if let Some(dir) = backup_dir {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("Backup directory: {}", shorten_home_path(dir)))
                    .font(theme::font_mono(11.0))
                    .color(theme::TEXT_SECONDARY),
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn show_held_in_bootrom_state(
    ui: &mut egui::Ui,
    state: &AppState,
    expected_checksum: u16,
    actual_checksum: Option<u16>,
    detail: &str,
    backup_dir: Option<&Path>,
    max_body_height: f32,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal_wrapped(|ui| {
        theme::inline_icon(ui, IconKind::Warning, 20.0, theme::STATUS_WARN);
        ui.label(
            RichText::new("Held in Mask-ROM Bootloader (SR-10 Safety Hold)")
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            status_badge(ui, "0x07 Reboot Withheld", BadgeTone::Warn, false);
        });
    });

    ui.add_space(8.0);
    ScrollArea::vertical()
        .id_salt("firmware_modal_held_scroll")
        .max_height(max_body_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            show_held_in_bootrom_body(ui, expected_checksum, actual_checksum, detail, backup_dir);
        });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);
    show_held_in_bootrom_footer(ui, state, actions);
}

fn show_held_in_bootrom_body(
    ui: &mut egui::Ui,
    expected_checksum: u16,
    actual_checksum: Option<u16>,
    detail: &str,
    backup_dir: Option<&Path>,
) {
    Frame::NONE
        .fill(theme::with_alpha(theme::STATUS_ERR, 22))
        .stroke(Stroke::new(
            1.0_f32,
            theme::with_alpha(theme::STATUS_ERR, 150),
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(11, 9))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(
                    "SR-10 Protection Active: ISP 0x07 reboot was deliberately withheld after a checksum mismatch or transfer interruption so the SN32F248B stays live in Mask-ROM ISP mode instead of resetting into incomplete flash.",
                )
                .font(theme::font_semibold(12.0))
                .color(theme::TEXT_PRIMARY),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(detail)
                        .font(theme::font_mono(11.0))
                        .color(theme::STATUS_ERR),
                )
                .wrap(),
            );
        });

    ui.add_space(8.0);
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        key_value_row(
            ui,
            "Expected Halfword Checksum",
            &format!("0x{expected_checksum:04X}"),
            true,
        );
        let actual_label = actual_checksum.map_or_else(
            || "Unreadable / transfer interrupted".to_owned(),
            |csum| format!("0x{csum:04X}"),
        );
        key_value_row(ui, "Actual Mask-ROM Checksum", &actual_label, true);
        key_value_row(
            ui,
            "BootROM ISP Session",
            "Live in SN32F248B Mask-ROM — ready for immediate retry",
            false,
        );
        let backup_label = backup_dir.map_or_else(
            || "None (started from cold 0c45:7040 BootROM)".to_owned(),
            shorten_home_path,
        );
        key_value_row(ui, "Preserved 5-Table Backup", &backup_label, true);
    });
}

fn show_held_in_bootrom_footer(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let can_retry = !state.is_busy()
        && state
            .staged_firmware
            .as_ref()
            .is_some_and(|s| s.inspection.valid && s.image.is_some());
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(
                "Keep USB connected and click Retry Flash in BootROM to re-erase and reprogram.",
            )
            .font(theme::font_regular(11.5))
            .color(theme::TEXT_SECONDARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pill_icon_button(
                ui,
                IconKind::Refresh,
                "Retry Flash in BootROM",
                PillStyle::PrimaryMagenta,
                can_retry,
            )
            .clicked()
            {
                actions.push(UiAction::RetryFirmwareInBootRom);
            }
            if pill_button(ui, "Close", PillStyle::Secondary, false, !state.is_busy()).clicked() {
                actions.push(UiAction::CloseFirmwareModal);
            }
        });
    });
}

fn show_completed_state(
    ui: &mut egui::Ui,
    report: &FirmwareUpdateReport,
    max_body_height: f32,
    actions: &mut Vec<UiAction>,
) {
    let heading = if report.simulated {
        "Firmware Simulation Complete"
    } else if report.initial_mode == DeviceMode::BootRomRecovery {
        "Keyboard Firmware Recovered"
    } else {
        "Firmware Update Complete"
    };
    let (badge_label, badge_tone) = if report.simulated {
        ("Simulated · Zero USB I/O", BadgeTone::Cyan)
    } else {
        ("Verified & Active", BadgeTone::Ok)
    };

    ui.horizontal_wrapped(|ui| {
        theme::inline_icon(ui, IconKind::Check, 20.0, theme::STATUS_OK);
        ui.label(
            RichText::new(heading)
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            status_badge(ui, badge_label, badge_tone, false);
        });
    });

    ui.add_space(8.0);
    ScrollArea::vertical()
        .id_salt("firmware_modal_completed_scroll")
        .max_height(max_body_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            surface_card(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.5;

                let verified_ver = report
                    .verified_version
                    .or(report.target_version)
                    .map_or_else(
                        || "Verified".to_owned(),
                        |v| format!("v{v} (BCD 0x{:04X})", v.raw()),
                    );
                key_value_row(ui, "Verified Firmware", &verified_ver, true);
                key_value_row(
                    ui,
                    "Pages Programmed",
                    &format!("{} x 64 B (64 KiB)", report.pages_written),
                    true,
                );
                key_value_row(
                    ui,
                    "Confirmed Checksum",
                    &format!("0x{:04X} (16-bit LE halfword)", report.halfword_checksum16),
                    true,
                );
                key_value_row(
                    ui,
                    "SHA-256 (0x00 fill)",
                    &short_sha256(&report.sha256),
                    true,
                );

                let restored_summary = if report.restored_tables.is_empty() {
                    "Factory defaults active (0 user tables restored)".to_owned()
                } else {
                    let names: Vec<&str> =
                        report.restored_tables.iter().map(|t| t.name()).collect();
                    format!(
                        "{} table(s) ({})",
                        report.restored_tables.len(),
                        names.join(", ")
                    )
                };
                key_value_row(ui, "Restored Tables", &restored_summary, false);

                let backup_summary = report
                    .backup_dir
                    .as_deref()
                    .map_or_else(|| "None".to_owned(), shorten_home_path);
                key_value_row(ui, "Backup Path", &backup_summary, true);
            });
        });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        if let Some(dir) = &report.backup_dir
            && pill_icon_button(
                ui,
                IconKind::Copy,
                "Copy Backup Path",
                PillStyle::Secondary,
                true,
            )
            .clicked()
        {
            actions.push(UiAction::CopyText(dir.display().to_string()));
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pill_icon_button(ui, IconKind::Check, "Done", PillStyle::PrimaryCyan, true).clicked()
            {
                actions.push(UiAction::CloseFirmwareModal);
            }
        });
    });
}

pub(crate) const fn confirm_cta_label_and_style(mode: ConnectionMode) -> (&'static str, PillStyle) {
    match mode {
        ConnectionMode::Demo => ("Simulate Firmware Flash", PillStyle::PrimaryCyan),
        ConnectionMode::Live
        | ConnectionMode::BootRomRecovery
        | ConnectionMode::Connecting
        | ConnectionMode::Disconnected => ("Confirm & Flash Firmware", PillStyle::PrimaryMagenta),
    }
}

pub(crate) fn compute_progress_fraction(
    phase: FirmwarePhase,
    page: usize,
    total_pages: usize,
) -> f32 {
    let denom = total_pages.max(1) as f32;
    match phase {
        FirmwarePhase::BackingUpTables => 0.04,
        FirmwarePhase::EnteringIsp => 0.08,
        FirmwarePhase::HandshakingAndErasing => 0.12,
        FirmwarePhase::Programming => 0.12 + 0.78 * (page as f32 / denom).clamp(0.0, 1.0),
        FirmwarePhase::VerifyingChecksum => 0.94,
        FirmwarePhase::RebootingAndRestoring => 0.98,
    }
}

fn format_current_device_summary(state: &AppState) -> String {
    let ver = format_live_firmware_version(state.connection, state.firmware_info.as_ref());
    match state.connection {
        ConnectionMode::Live => format!("0c45:8006 (Runtime) · {ver}"),
        ConnectionMode::BootRomRecovery => "0c45:7040 (Mask-ROM ISP Recovery)".to_owned(),
        ConnectionMode::Demo => format!("0c45:8006 (Offline Demo) · {ver}"),
        ConnectionMode::Connecting => "Connecting...".to_owned(),
        ConnectionMode::Disconnected => "Disconnected".to_owned(),
    }
}

fn format_preservation_summary(state: &AppState) -> String {
    if state.connection == ConnectionMode::BootRomRecovery {
        state.firmware_restore_dir.as_deref().map_or_else(
            || "Leave factory default tables active (no backup folder selected)".to_owned(),
            |dir| format!("Restore 5 tables from {}", shorten_home_path(dir)),
        )
    } else if state.firmware_preserve_config {
        "Preserve & restore all 5 user tables (Top, Fn, Lighting, Wheel, Settings)".to_owned()
    } else {
        "Factory defaults active after reboot (pre-flash disk backup still written per SR-9)"
            .to_owned()
    }
}

pub(crate) fn default_fw_backup_template_display() -> String {
    backup::default_fw_backups_root().map_or_else(
        || "~/.local/state/c989m/fw-backups/<timestamp>/".to_owned(),
        |root| format!("{}/<timestamp>/", shorten_home_path(&root)),
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use c989m_core::{
        BcdVersion, FIRMWARE_IMAGE_SIZE, FirmwareContainerFormat, FirmwareInspection, TableId,
    };

    use super::*;

    fn sample_staged_package() -> StagedFirmwarePackage {
        StagedFirmwarePackage {
            path: PathBuf::from("/tmp/C989_FW_Upgrade_V1.82.exe"),
            inspection: FirmwareInspection {
                valid: true,
                container_format: FirmwareContainerFormat::Pe32Exe,
                source_member: Some("Settings\\FWFiles\\SN32F240B_32.hex".to_owned()),
                chip_name: "SN32F248B".to_owned(),
                image_size: FIRMWARE_IMAGE_SIZE,
                usb_vid: Some(0x0C45),
                usb_pid: Some(0x8006),
                bcd_version: Some(BcdVersion::V1_82),
                sha256: "f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d"
                    .to_owned(),
                halfword_checksum16: 0x7855,
                initial_sp: 0x2000_1658,
                reset_handler: 0x0000_5B41,
                start_linear_address: Some(0x0000_00C1),
                vectors_ok: true,
                descriptor_ok: true,
                enter_isp_magic_ok: true,
                factory_tails_ok: true,
                cs1_footer_ok: true,
                errors: Vec::new(),
                warnings: Vec::new(),
            },
            image: Some({
                let boxed: Box<[u8; FIRMWARE_IMAGE_SIZE]> = vec![0u8; FIRMWARE_IMAGE_SIZE]
                    .into_boxed_slice()
                    .try_into()
                    .unwrap();
                Arc::from(boxed)
            }),
        }
    }

    #[test]
    fn confirm_cta_and_progress_fractions_are_monotonic() {
        assert_eq!(
            confirm_cta_label_and_style(ConnectionMode::Demo),
            ("Simulate Firmware Flash", PillStyle::PrimaryCyan)
        );
        assert_eq!(
            confirm_cta_label_and_style(ConnectionMode::Live),
            ("Confirm & Flash Firmware", PillStyle::PrimaryMagenta)
        );
        assert_eq!(
            confirm_cta_label_and_style(ConnectionMode::BootRomRecovery),
            ("Confirm & Flash Firmware", PillStyle::PrimaryMagenta)
        );

        let f1 = compute_progress_fraction(FirmwarePhase::BackingUpTables, 0, 1024);
        let f2 = compute_progress_fraction(FirmwarePhase::EnteringIsp, 0, 1024);
        let f3 = compute_progress_fraction(FirmwarePhase::HandshakingAndErasing, 0, 1024);
        let f4a = compute_progress_fraction(FirmwarePhase::Programming, 256, 1024);
        let f4b = compute_progress_fraction(FirmwarePhase::Programming, 1024, 1024);
        let f5 = compute_progress_fraction(FirmwarePhase::VerifyingChecksum, 1024, 1024);
        let f6 = compute_progress_fraction(FirmwarePhase::RebootingAndRestoring, 1024, 1024);
        assert!(f1 < f2 && f2 < f3 && f3 < f4a && f4a < f4b && f4b < f5 && f5 < f6);
        assert!(default_fw_backup_template_display().ends_with("fw-backups/<timestamp>/"));
    }

    #[test]
    fn all_firmware_modal_states_render_headlessly_without_panics() {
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
        state.staged_firmware = Some(sample_staged_package());

        // Idle -> zero UI, zero actions
        state.firmware_flash = FirmwareFlashState::Idle;
        let _ = ctx.run(input.clone(), |ctx| {
            assert_eq!(show(ctx, &state).len(), 0);
        });

        // Confirming across Demo, Live, BootRomRecovery
        state.firmware_flash = FirmwareFlashState::Confirming;
        for mode in [
            ConnectionMode::Demo,
            ConnectionMode::Live,
            ConnectionMode::BootRomRecovery,
        ] {
            state.connection = mode;
            let _ = ctx.run(input.clone(), |ctx| {
                assert_eq!(show(ctx, &state).len(), 0);
            });
        }

        // Running across all 6 phases
        for (idx, phase) in FirmwarePhase::ALL.into_iter().enumerate() {
            state.firmware_flash = FirmwareFlashState::Running {
                phase,
                page: idx * 200,
                total_pages: FIRMWARE_TOTAL_PAGES,
                backup_dir: Some(PathBuf::from("/tmp/fw-backups/20261220-114000")),
                started_at: Instant::now(),
            };
            let _ = ctx.run(input.clone(), |ctx| {
                assert_eq!(show(ctx, &state).len(), 0);
            });
        }

        // HeldInBootRom (SR-10)
        state.firmware_flash = FirmwareFlashState::HeldInBootRom {
            expected_checksum: 0x7855,
            actual_checksum: Some(0x6B87),
            detail:
                "Mask-ROM halfword checksum mismatch (expected 0x7855, got 0x6B87); 0x07 withheld."
                    .to_owned(),
            backup_dir: Some(PathBuf::from("/tmp/fw-backups/20261220-114000")),
        };
        let _ = ctx.run(input.clone(), |ctx| {
            assert_eq!(show(ctx, &state).len(), 0);
        });

        // Completed
        state.firmware_flash = FirmwareFlashState::Completed(FirmwareUpdateReport {
            initial_mode: DeviceMode::Runtime,
            target_version: Some(BcdVersion::V1_82),
            verified_version: Some(BcdVersion::V1_82),
            halfword_checksum16: 0x7855,
            sha256: "f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d".to_owned(),
            pages_written: FIRMWARE_TOTAL_PAGES,
            backup_dir: Some(PathBuf::from("/tmp/fw-backups/20261220-114000")),
            restored_tables: TableId::ALL.to_vec(),
            simulated: true,
        });
        let _ = ctx.run(input, |ctx| {
            assert_eq!(show(ctx, &state).len(), 0);
        });
    }
}
