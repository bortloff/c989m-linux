//! Native Linux Setup Checklist modal: live USB `0c45:8006`, `udev` `hidraw`, and
//! `F13`–`F24` `udev-hid-bpf` diagnostics with copyable shell commands and one-click Re-check.

use c989m_core::{CheckStatus, DiagnosticCheck, HostDiagnostics};
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, Frame, Id, Layout, Margin, Order,
    RichText, ScrollArea, Sense, Stroke, Vec2,
};

use crate::state::{AppState, ConnectionMode, UiAction};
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
    ui.horizontal(|ui| {
        theme::inline_icon(ui, IconKind::System, 20.0, theme::ACCENT_CYAN);
        ui.label(
            RichText::new("Linux Hardware Setup Checklist")
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match &state.diagnostics {
                Some(diag) if diag.is_ready() => {
                    status_badge(ui, "Ready", BadgeTone::Ok, false);
                }
                Some(_) => {
                    status_badge(ui, "Setup Needed", BadgeTone::Warn, false);
                }
                None => {
                    status_badge(ui, "Checking...", BadgeTone::Neutral, false);
                }
            }
        });
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "Live read-only host environment checks for Cloud Nine C989M (0c45:8006). Commands are copy-only and never executed automatically.",
        )
        .font(theme::font_regular(12.0))
        .color(theme::TEXT_SECONDARY),
    );
}

fn show_diagnostics_body(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let Some(diag) = &state.diagnostics else {
        surface_card(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("Inspecting USB HID, /dev/hidraw*, and HID-BPF descriptor status...")
                    .font(theme::font_regular(13.0))
                    .color(theme::TEXT_SECONDARY),
            );
        });
        return;
    };

    if diag.is_ready() && state.connection != ConnectionMode::Live {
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
        ui.add_space(8.0);
    }

    for check in &diag.checks {
        show_check_card(ui, check, actions);
        ui.add_space(8.0);
    }

    if let Some(hidraw) = &diag.hidraw_path {
        ui.label(
            RichText::new(format!(
                "Detected configuration interface if00 node: {hidraw}"
            ))
            .font(theme::font_mono(11.0))
            .color(theme::TEXT_MUTED),
        );
    }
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
            ui.horizontal(|ui| {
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
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill_icon_button(ui, IconKind::Copy, "Copy", PillStyle::Secondary, true)
                        .on_hover_text("Copy shell command to clipboard")
                        .clicked()
                    {
                        actions.push(UiAction::CopyText(command.to_owned()));
                    }

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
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
                });
            });
        });
}

fn show_footer(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let can_connect_live = state
        .diagnostics
        .as_ref()
        .is_some_and(HostDiagnostics::is_ready)
        && state.connection != ConnectionMode::Live;

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Zero privilege escalation: never invokes sudo or modifies /etc.")
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_MUTED),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if can_connect_live
                && pill_icon_button(
                    ui,
                    IconKind::Flash,
                    "Connect to Keyboard",
                    PillStyle::PrimaryCyan,
                    !state.is_busy(),
                )
                .on_hover_text("Switch from Demo Mode to Live Hardware and read onboard tables")
                .clicked()
            {
                actions.push(UiAction::ConnectLive);
                actions.push(UiAction::CloseSetupModal);
            }

            if pill_button(ui, "Close", PillStyle::Secondary, false, true).clicked() {
                actions.push(UiAction::CloseSetupModal);
            }

            let recheck_style = if can_connect_live {
                PillStyle::Secondary
            } else {
                PillStyle::PrimaryCyan
            };
            if pill_icon_button(
                ui,
                IconKind::Refresh,
                "Re-check",
                recheck_style,
                !state.is_busy(),
            )
            .clicked()
            {
                actions.push(UiAction::RunDiagnostics);
            }
        });
    });
}
