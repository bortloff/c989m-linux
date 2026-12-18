//! Native Review & Apply modal: shows per-table `[FLASH]` / `[SKIP]` badges,
//! semantic diff lines, read-back verification toggle, and live chunk progress.

use c989m_core::TableId;
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, Frame, Id, Layout, Margin, Order,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2, vec2,
};

use crate::state::{AppState, BusyProgress, UiAction};
use crate::theme::{self, IconKind};
use crate::widgets::chrome::{
    BadgeTone, PillStyle, pill_button, pill_icon_button, status_badge, surface_card,
};

/// Render the Review & Apply diff modal overlay.
pub fn show(ctx: &Context, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let screen = ctx.content_rect();

    // Dimmed full-screen scrim on Middle layer so modal card on Foreground always stays above
    Area::new(Id::new("apply_modal_scrim"))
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

    let card_width = (screen.width() - 48.0).clamp(440.0, 660.0);
    let max_body_height = (screen.height() - 275.0).clamp(180.0, 420.0);

    Area::new(Id::new("apply_modal_card"))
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
                        .id_salt("apply_modal_table_diffs")
                        .max_height(max_body_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            show_table_diff_list(ui, state);
                        });

                    if let Some(progress) = &state.busy {
                        ui.add_space(10.0);
                        show_busy_progress(ui, progress);
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);
                    show_footer(ui, state, &mut actions);
                });
        });

    actions
}

fn show_header(ui: &mut egui::Ui, state: &AppState) {
    let changed_tables = state.cached_diff.changed_count();
    let changed_bytes = state.cached_diff.total_changed_bytes();

    ui.horizontal(|ui| {
        theme::inline_icon(ui, IconKind::Flash, 20.0, theme::ACCENT_MAGENTA);
        ui.label(
            RichText::new("Review & Apply Changes")
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if changed_tables > 0 {
                status_badge(
                    ui,
                    &format!("Will flash {changed_tables} of 5 tables ({changed_bytes} B)"),
                    BadgeTone::Magenta,
                    false,
                );
            } else {
                status_badge(ui, "No staged changes", BadgeTone::Neutral, false);
            }
        });
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "Only modified tables are written to onboard SPI flash. Unchanged tables are skipped automatically.",
        )
        .font(theme::font_regular(12.0))
        .color(theme::TEXT_SECONDARY),
    );
}

fn show_table_diff_list(ui: &mut egui::Ui, state: &AppState) {
    for id in TableId::ALL {
        let td = state.cached_diff.table(id);
        let changed = td.is_some_and(|d| d.changed);
        let changed_bytes = td.map_or(0, |d| d.changed_bytes);
        let spec = id.spec();

        let border = if changed {
            theme::with_alpha(theme::ACCENT_MAGENTA, 150)
        } else {
            theme::BORDER_SUBTLE
        };
        let fill = if changed {
            Color32::from_rgb(0x2B, 0x1E, 0x33)
        } else {
            theme::BG_ELEVATED
        };

        Frame::NONE
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(table_display_title(id))
                            .font(theme::font_semibold(13.0))
                            .color(if changed {
                                theme::TEXT_PRIMARY
                            } else {
                                theme::TEXT_SECONDARY
                            }),
                    );
                    let chunk_word = if spec.chunks == 1 { "chunk" } else { "chunks" };
                    ui.label(
                        RichText::new(format!(
                            "0x{:02X} · {} {chunk_word} · {} B",
                            spec.read_op,
                            spec.chunks,
                            spec.size()
                        ))
                        .font(theme::font_mono(11.0))
                        .color(theme::TEXT_MUTED),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if changed {
                            status_badge(ui, "[FLASH]", BadgeTone::Magenta, false);
                        } else {
                            status_badge(ui, "[SKIP]", BadgeTone::Neutral, false);
                        }
                    });
                });

                if changed {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{changed_bytes} byte(s) differ from device snapshot"
                        ))
                        .font(theme::font_regular(11.5))
                        .color(theme::TEXT_SECONDARY),
                    );
                    if let Some(diff) = td {
                        for detail in &diff.details {
                            ui.label(
                                RichText::new(format!("  • {detail}"))
                                    .font(theme::font_mono(11.5))
                                    .color(theme::TEXT_PRIMARY),
                            );
                        }
                    }
                }
            });
        ui.add_space(6.0);
    }
}

fn show_busy_progress(ui: &mut egui::Ui, progress: &BusyProgress) {
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        let frac = if progress.total == 0 {
            0.0_f32
        } else {
            (progress.step as f32 / progress.total as f32).clamp(0.0, 1.0)
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&progress.label)
                    .font(theme::font_semibold(12.5))
                    .color(theme::ACCENT_CYAN),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{} / {}", progress.step, progress.total))
                        .font(theme::font_mono(11.5))
                        .color(theme::TEXT_PRIMARY),
                );
            });
        });
        ui.add_space(5.0);
        let w = ui.available_width().max(120.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w, 10.0), Sense::hover());
        if ui.is_rect_visible(rect) {
            ui.painter().rect(
                rect,
                CornerRadius::same(5),
                theme::BG_CANVAS,
                Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                StrokeKind::Inside,
            );
            let fill_w = (rect.width() * frac).max(if progress.step > 0 { 6.0 } else { 0.0 });
            if fill_w > 0.0 {
                let fill_rect = egui::Rect::from_min_size(
                    rect.min,
                    vec2(fill_w.min(rect.width()), rect.height()),
                );
                ui.painter()
                    .rect_filled(fill_rect, CornerRadius::same(5), theme::ACCENT_MAGENTA);
            }
        }
    });
}

fn show_footer(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let not_busy = !state.is_busy();
    let can_flash = not_busy && state.cached_diff.has_changes();

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let mut verify = state.verify_readback;
            if ui
                .add_enabled(
                    not_busy,
                    egui::Checkbox::new(&mut verify, "Verify read-back after commit"),
                )
                .changed()
            {
                actions.push(UiAction::SetVerifyReadback(verify));
            }

            let mut skip_confirm = state.skip_apply_confirm;
            if ui
                .add_enabled(
                    not_busy,
                    egui::Checkbox::new(
                        &mut skip_confirm,
                        "Skip this dialog next time (apply directly)",
                    ),
                )
                .on_hover_text(
                    "Clicking Apply Changes in the top bar will flash directly without opening this modal. You can re-enable it anytime in System.",
                )
                .changed()
            {
                actions.push(UiAction::SetSkipApplyConfirm(skip_confirm));
            }
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pill_icon_button(
                ui,
                IconKind::Flash,
                "Flash Changed Tables",
                PillStyle::PrimaryMagenta,
                can_flash,
            )
            .clicked()
            {
                actions.push(UiAction::ApplyStagedChanges {
                    verify_readback: state.verify_readback,
                });
            }

            if pill_button(ui, "Cancel", PillStyle::Secondary, false, not_busy).clicked() {
                actions.push(UiAction::CloseApplyModal);
            }
        });
    });
}

const fn table_display_title(id: TableId) -> &'static str {
    match id {
        TableId::Top => "Top Layer Keymap",
        TableId::Lighting => "Lighting & Per-Key RGB",
        TableId::Settings => "System Settings",
        TableId::Wheel => "Smart Wheel",
        TableId::Fn => "Fn Layer Keymap",
    }
}
