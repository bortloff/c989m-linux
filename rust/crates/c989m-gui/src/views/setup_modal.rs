//! Native Linux Setup Checklist modal: live dual-PID USB (`0c45:8006` runtime + `0c45:7040`
//! SONiX Mask-ROM ISP recovery), `udev` `hidraw` `if00` non-root access, and `F13`–`F24`
//! `udev-hid-bpf` diagnostics with copyable shell commands and one-click Re-check.

use c989m_core::{CheckStatus, DiagnosticCheck, HostDiagnostics, UsbPresence};
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, Frame, Id, Layout, Margin, Order,
    RichText, ScrollArea, Sense, Stroke, Vec2, vec2,
};

use crate::state::{AppState, ConnectionMode, NavTab, UiAction};
use crate::theme::{self, IconKind};
use crate::widgets::chrome::{
    BadgeTone, PillStyle, pill_button, pill_icon_button, status_badge, surface_card,
};

/// Render the Native Linux Setup Checklist modal overlay.
pub fn show(ctx: &Context, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let screen = ctx.content_rect();

    Area::new(Id::new("setup_modal_scrim"))
        .order(Order::Middle)
        .fade_in(false)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(
                rect,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(8, 10, 14, 195),
            );
        });

    let card_width = (screen.width() - 48.0).clamp(460.0, 680.0);
    let max_body_height = (screen.height() - 240.0).clamp(200.0, 440.0);

    Area::new(Id::new("setup_modal_card"))
        .order(Order::Foreground)
        .fade_in(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(theme::BG_PANEL)
                .stroke(Stroke::new(1.5_f32, theme::BORDER_STRONG))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(18))
                .show(ui, |ui| {
                    ui.set_width(card_width);
                    show_header(ui, state);
                    ui.add_space(10.0);

                    ScrollArea::vertical()
                        .id_salt("setup_modal_checks_scroll")
                        .max_height(max_body_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            show_diagnostics_body(ui, state, &mut actions);
                        });

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);
                    show_footer(ui, state, &mut actions);
                });
        });

    actions
}

fn show_header(ui: &mut egui::Ui, state: &AppState) {
    ui.horizontal_wrapped(|ui| {
        theme::inline_icon(ui, IconKind::System, 20.0, theme::ACCENT_CYAN);
        ui.label(
            RichText::new("Linux Hardware Setup Checklist")
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (badge_label, badge_tone) = header_status_badge(state.diagnostics.as_ref());
            status_badge(ui, badge_label, badge_tone, false);
        });
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "Live read-only host checks for Cloud Nine C989M runtime (0c45:8006) and SONiX Mask-ROM ISP recovery (0c45:7040). Dual-PID udev rules grant non-root if00 access; commands are copy-only and never run automatically.",
        )
        .font(theme::font_regular(12.0))
        .color(theme::TEXT_SECONDARY),
    );
}

pub(crate) fn header_status_badge(diag: Option<&HostDiagnostics>) -> (&'static str, BadgeTone) {
    let Some(diag) = diag else {
        return ("Checking...", BadgeTone::Neutral);
    };
    match diag.usb_mode {
        UsbPresence::BootRom7040 => {
            if is_bootrom_recovery_ready(diag) {
                ("BootROM Ready (0c45:7040)", BadgeTone::Warn)
            } else {
                ("BootROM · udev Needed", BadgeTone::Error)
            }
        }
        UsbPresence::Runtime8006 | UsbPresence::Missing => {
            if diag.is_ready() {
                ("Ready", BadgeTone::Ok)
            } else {
                ("Setup Needed", BadgeTone::Warn)
            }
        }
    }
}

/// Returns `true` when `0c45:7040` Mask-ROM ISP recovery is enumerated and non-root `if00` access is ready.
pub(crate) fn is_bootrom_recovery_ready(diag: &HostDiagnostics) -> bool {
    diag.usb_mode == UsbPresence::BootRom7040
        && matches!(
            diag.hidraw_access,
            CheckStatus::Ok | CheckStatus::NotApplicable
        )
}

fn show_diagnostics_body(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let Some(diag) = &state.diagnostics else {
        surface_card(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(
                    "Inspecting USB HID (0c45:8006 / 0c45:7040), /dev/hidraw*, and HID-BPF descriptor status...",
                )
                .font(theme::font_regular(13.0))
                .color(theme::TEXT_SECONDARY),
            );
        });
        return;
    };

    match diag.usb_mode {
        UsbPresence::Runtime8006 => {
            if diag.is_ready() && state.connection != ConnectionMode::Live {
                show_runtime_ready_banner(ui);
                ui.add_space(8.0);
            }
        }
        UsbPresence::BootRom7040 => {
            show_bootrom_guidance_banner(ui, is_bootrom_recovery_ready(diag));
            ui.add_space(8.0);
        }
        UsbPresence::Missing => {}
    }

    for check in &diag.checks {
        show_check_card(ui, check, actions);
        ui.add_space(8.0);
    }

    if let Some(hidraw) = &diag.hidraw_path {
        let prefix = match diag.usb_mode {
            UsbPresence::BootRom7040 => "Detected Mask-ROM ISP recovery interface if00 node",
            UsbPresence::Runtime8006 | UsbPresence::Missing => {
                "Detected configuration interface if00 node"
            }
        };
        ui.label(
            RichText::new(format!("{prefix}: {hidraw}"))
                .font(theme::font_mono(11.0))
                .color(theme::TEXT_MUTED),
        );
    }
}

fn show_runtime_ready_banner(ui: &mut egui::Ui) {
    Frame::NONE
        .fill(theme::with_alpha(theme::ACCENT_CYAN, 20))
        .stroke(Stroke::new(
            1.0_f32,
            theme::with_alpha(theme::ACCENT_CYAN, 130),
        ))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(
                    "Hardware checks passed — click Connect to Keyboard below to switch to Live Hardware.",
                )
                .font(theme::font_semibold(12.0))
                .color(theme::ACCENT_CYAN),
            );
        });
}

fn show_bootrom_guidance_banner(ui: &mut egui::Ui, hidraw_ready: bool) {
    Frame::NONE
        .fill(theme::with_alpha(theme::STATUS_WARN, 24))
        .stroke(Stroke::new(
            1.0_f32,
            theme::with_alpha(theme::STATUS_WARN, 155),
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(11, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::inline_icon(ui, IconKind::Warning, 16.0, theme::STATUS_WARN);
                ui.label(
                    RichText::new("SONiX Mask-ROM ISP Recovery Mode Detected (0c45:7040)")
                        .font(theme::font_semibold(12.5))
                        .color(theme::STATUS_WARN),
                );
            });
            ui.add_space(2.0);
            let msg = if hidraw_ready {
                "Non-root if00 HID access is ready for 0c45:7040. Click Open System Recovery below to jump directly to System -> Firmware Update & Recovery and flash an official firmware package."
            } else {
                "Install or reload the dual-PID udev rule (0c45:8006 + 0c45:7040 on if00) below, then click Re-check so c989m-gui can recover firmware without root."
            };
            ui.label(
                RichText::new(msg)
                    .font(theme::font_regular(11.5))
                    .color(theme::TEXT_SECONDARY),
            );
        });
}

fn show_check_card(ui: &mut egui::Ui, check: &DiagnosticCheck, actions: &mut Vec<UiAction>) {
    let (icon, icon_color, badge_label, badge_tone, border_color) = match check.status {
        CheckStatus::Ok => (
            IconKind::Check,
            theme::STATUS_OK,
            "OK",
            BadgeTone::Ok,
            theme::with_alpha(theme::STATUS_OK, 110),
        ),
        CheckStatus::Warning => (
            IconKind::Warning,
            theme::STATUS_WARN,
            "Warning",
            BadgeTone::Warn,
            theme::with_alpha(theme::STATUS_WARN, 130),
        ),
        CheckStatus::Error => (
            IconKind::Error,
            theme::STATUS_ERR,
            "Action Required",
            BadgeTone::Error,
            theme::with_alpha(theme::STATUS_ERR, 130),
        ),
        CheckStatus::NotApplicable => (
            IconKind::System,
            theme::TEXT_MUTED,
            "N/A",
            BadgeTone::Neutral,
            theme::BORDER_SUBTLE,
        ),
    };

    Frame::NONE
        .fill(theme::BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, border_color))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::inline_icon(ui, icon, 16.0, icon_color);
                ui.label(
                    RichText::new(&check.title)
                        .font(theme::font_semibold(13.5))
                        .color(theme::TEXT_PRIMARY),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    status_badge(ui, badge_label, badge_tone, false);
                });
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(&check.summary)
                    .font(theme::font_regular(12.5))
                    .color(theme::TEXT_PRIMARY),
            );

            if let Some(detail) = &check.detail {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(detail)
                        .font(theme::font_regular(11.5))
                        .color(theme::TEXT_SECONDARY),
                );
            }

            if check.id == "hidraw" {
                ui.add_space(3.0);
                ui.label(
                    RichText::new(
                        "Dual-PID udev rule (udev/70-c989m.rules): grants non-root TAG+=\"uaccess\" on bInterfaceNumber==\"00\" for both 0c45:8006 (runtime) and 0c45:7040 (BootROM ISP recovery).",
                    )
                    .font(theme::font_regular(11.0))
                    .color(theme::TEXT_MUTED),
                );
            }

            if let Some(cmd) = &check.fix_command {
                ui.add_space(8.0);
                show_copyable_command_box(ui, cmd, actions);
            }
        });
}

fn show_copyable_command_box(ui: &mut egui::Ui, command: &str, actions: &mut Vec<UiAction>) {
    Frame::NONE
        .fill(theme::BG_CANVAS)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            let total_w = ui.available_width();
            let copy_col_w = 82.0;
            let cmd_w = (total_w - copy_col_w - 10.0).max(160.0);
            ui.set_min_width(total_w);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(cmd_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(cmd_w);
                    ui.add(
                        egui::Label::new(
                            RichText::new(command)
                                .font(theme::font_mono(11.0))
                                .color(theme::ACCENT_CYAN),
                        )
                        .wrap()
                        .selectable(true),
                    );
                });

                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if pill_icon_button(ui, IconKind::Copy, "Copy", PillStyle::Secondary, true)
                        .on_hover_text("Copy shell command to clipboard")
                        .clicked()
                    {
                        actions.push(UiAction::CopyText(command.to_owned()));
                    }
                });
            });
        });
}

fn show_footer(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let not_busy = !state.is_busy() && !state.is_firmware_running();
    let can_open_bootrom = state
        .diagnostics
        .as_ref()
        .is_some_and(is_bootrom_recovery_ready);
    let can_connect_live = !can_open_bootrom
        && state.diagnostics.as_ref().is_some_and(|d| {
            d.usb_mode == UsbPresence::Runtime8006 && HostDiagnostics::is_ready(d)
        })
        && state.connection != ConnectionMode::Live;

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Zero privilege escalation: never invokes sudo or modifies /etc.")
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_MUTED),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if can_open_bootrom
                && pill_icon_button(
                    ui,
                    IconKind::System,
                    "Open System Recovery",
                    PillStyle::PrimaryMagenta,
                    not_busy,
                )
                .on_hover_text(
                    "Open System -> Firmware Update & Recovery to flash official firmware to 0c45:7040",
                )
                .clicked()
            {
                if state.connection != ConnectionMode::BootRomRecovery {
                    actions.push(UiAction::ConnectLive);
                }
                actions.push(UiAction::SelectTab(NavTab::System));
                actions.push(UiAction::CloseSetupModal);
            } else if can_connect_live
                && pill_icon_button(
                    ui,
                    IconKind::Flash,
                    "Connect to Keyboard",
                    PillStyle::PrimaryCyan,
                    not_busy,
                )
                .on_hover_text("Switch from Demo Mode to Live Hardware and read onboard tables")
                .clicked()
            {
                actions.push(UiAction::ConnectLive);
                actions.push(UiAction::CloseSetupModal);
            }

            if pill_button(
                ui,
                "Close",
                PillStyle::Secondary,
                false,
                !state.is_firmware_running(),
            )
            .clicked()
            {
                actions.push(UiAction::CloseSetupModal);
            }

            let recheck_style = if can_connect_live || can_open_bootrom {
                PillStyle::Secondary
            } else {
                PillStyle::PrimaryCyan
            };
            if pill_icon_button(ui, IconKind::Refresh, "Re-check", recheck_style, not_busy)
                .clicked()
            {
                actions.push(UiAction::RunDiagnostics);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use c989m_core::diagnostics::UDEV_FIX_CMD;

    use super::*;

    fn sample_bootrom_diagnostics(hidraw_status: CheckStatus) -> HostDiagnostics {
        HostDiagnostics {
            usb_mode: UsbPresence::BootRom7040,
            usb_present: CheckStatus::Warning,
            hidraw_access: hidraw_status,
            hid_bpf_patch: CheckStatus::NotApplicable,
            hidraw_path: Some("/dev/hidraw2".to_owned()),
            checks: vec![
                DiagnosticCheck {
                    id: "usb",
                    title: "USB Device (0c45:8006 / 0c45:7040)".to_owned(),
                    status: CheckStatus::Warning,
                    summary: "Keyboard detected in SONiX Mask-ROM ISP Recovery Mode (0c45:7040)"
                        .to_owned(),
                    detail: Some("Open System -> Firmware Update & Recovery.".to_owned()),
                    fix_command: None,
                },
                DiagnosticCheck {
                    id: "hidraw",
                    title: "Non-Root HID Access (udev)".to_owned(),
                    status: hidraw_status,
                    summary: if hidraw_status == CheckStatus::Ok {
                        "Dual-PID uaccess active".to_owned()
                    } else {
                        "0c45:7040 missing from 70-c989m.rules".to_owned()
                    },
                    detail: None,
                    fix_command: (hidraw_status != CheckStatus::Ok)
                        .then(|| UDEV_FIX_CMD.to_owned()),
                },
                DiagnosticCheck {
                    id: "hid_bpf",
                    title: "F13-F24 Descriptor Patch (HID-BPF)".to_owned(),
                    status: CheckStatus::NotApplicable,
                    summary: "Not applicable in BootROM recovery mode".to_owned(),
                    detail: None,
                    fix_command: None,
                },
            ],
        }
    }

    #[test]
    fn bootrom_readiness_and_header_badges_reflect_7040_permissions() {
        assert_eq!(
            header_status_badge(None),
            ("Checking...", BadgeTone::Neutral)
        );

        let ready_7040 = sample_bootrom_diagnostics(CheckStatus::Ok);
        assert!(is_bootrom_recovery_ready(&ready_7040));
        assert_eq!(
            header_status_badge(Some(&ready_7040)),
            ("BootROM Ready (0c45:7040)", BadgeTone::Warn)
        );

        let blocked_7040 = sample_bootrom_diagnostics(CheckStatus::Error);
        assert!(!is_bootrom_recovery_ready(&blocked_7040));
        assert_eq!(
            header_status_badge(Some(&blocked_7040)),
            ("BootROM · udev Needed", BadgeTone::Error)
        );
    }

    #[test]
    fn setup_modal_renders_bootrom_7040_and_dual_pid_udev_headlessly() {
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
        state.show_setup_modal = true;

        for hidraw_status in [CheckStatus::Ok, CheckStatus::Warning, CheckStatus::Error] {
            state.diagnostics = Some(sample_bootrom_diagnostics(hidraw_status));
            let _ = ctx.run(input.clone(), |ctx| {
                let actions = show(ctx, &state);
                assert_eq!(actions.len(), 0);
            });
        }
    }
}
