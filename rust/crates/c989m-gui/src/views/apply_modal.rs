//! Native Review & Apply modal: shows per-table `Will flash` / `Unchanged` badges,
//! semantic diff lines, Demo Mode simulation clarity, read-back verification toggle, and live chunk progress.

use c989m_core::TableId;
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, Frame, Id, Key, Layout, Margin, Order,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2, vec2,
};

use crate::state::{AppState, BusyProgress, ConnectionMode, UiAction};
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

    let card_width = (screen.width() - 48.0).clamp(440.0, 680.0);
    let max_body_height = (screen.height() - 205.0).clamp(200.0, 500.0);

    // Allow Enter to confirm apply when modal is open and no text input has focus.
    let enter_confirm = !ctx.wants_keyboard_input()
        && !state.is_busy()
        && state.is_connected()
        && state.cached_diff.has_changes()
        && ctx.input(|i| i.key_pressed(Key::Enter));
    if enter_confirm {
        actions.push(UiAction::ApplyStagedChanges {
            verify_readback: state.verify_readback,
        });
    }

    Area::new(Id::new("apply_modal_card"))
        .order(Order::Foreground)
        .fade_in(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(theme::BG_PANEL)
                .stroke(Stroke::new(1.5_f32, theme::BORDER_STRONG))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(card_width);
                    show_header(ui, state);
                    ui.add_space(8.0);

                    ScrollArea::vertical()
                        .id_salt("apply_modal_table_diffs")
                        .max_height(max_body_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            show_table_diff_list(ui, state);
                        });

                    if let Some(progress) = &state.busy {
                        ui.add_space(8.0);
                        show_busy_progress(ui, progress);
                    }

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    show_footer(ui, state, &mut actions);
                });
        });

    actions
}

fn show_header(ui: &mut egui::Ui, state: &AppState) {
    let changed_tables = state.cached_diff.changed_count();
    let changed_bytes = state.cached_diff.total_changed_bytes();
    let is_demo = state.connection == ConnectionMode::Demo;

    ui.horizontal(|ui| {
        let icon_color = if is_demo {
            theme::ACCENT_CYAN
        } else {
            theme::ACCENT_MAGENTA
        };
        theme::inline_icon(ui, IconKind::Flash, 20.0, icon_color);
        let heading = if is_demo {
            "Review & Simulate Changes"
        } else {
            "Review & Apply Changes"
        };
        ui.label(
            RichText::new(heading)
                .font(theme::font_semibold(17.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if changed_tables > 0 {
                let bytes_word = if changed_bytes == 1 { "byte" } else { "bytes" };
                let (verb, tone) = if is_demo {
                    ("Will simulate", BadgeTone::Cyan)
                } else {
                    ("Will flash", BadgeTone::Magenta)
                };
                status_badge(
                    ui,
                    &format!(
                        "{verb} {changed_tables} of 5 tables ({changed_bytes} {bytes_word} changed)"
                    ),
                    tone,
                    false,
                );
            } else {
                status_badge(ui, "No staged changes", BadgeTone::Neutral, false);
            }
        });
    });

    if is_demo {
        ui.add_space(6.0);
        Frame::NONE
            .fill(theme::with_alpha(theme::ACCENT_CYAN, 22))
            .stroke(Stroke::new(
                1.0_f32,
                theme::with_alpha(theme::ACCENT_CYAN, 140),
            ))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new("Demo Mode — simulated only, nothing is written to hardware")
                        .font(theme::font_semibold(12.0))
                        .color(theme::ACCENT_CYAN),
                );
            });
    } else {
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Only modified tables are written to onboard SPI flash. Unchanged tables are skipped automatically.",
            )
            .font(theme::font_regular(12.0))
            .color(theme::TEXT_SECONDARY),
        );
    }
}

fn show_table_diff_list(ui: &mut egui::Ui, state: &AppState) {
    // Sort changed tables above unchanged tables so every pending flash is visible immediately.
    let mut ordered: Vec<TableId> = TableId::ALL.into_iter().collect();
    ordered.sort_by_key(|&id| !state.cached_diff.table(id).is_some_and(|d| d.changed));

    let row_w = (ui.available_width() - 8.0).max(200.0);
    for id in ordered {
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
        let margin = if changed {
            Margin::symmetric(10, 8)
        } else {
            Margin::symmetric(10, 5)
        };

        Frame::NONE
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(margin)
            .show(ui, |ui| {
                ui.set_width((row_w - 22.0).max(160.0));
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
                            status_badge(ui, "Will flash", BadgeTone::Magenta, false);
                        } else {
                            status_badge(ui, "Unchanged", BadgeTone::Neutral, false);
                        }
                    });
                });

                if changed {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{changed_bytes} bytes changed from device snapshot"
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
        ui.add_space(4.0);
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
    let can_flash = not_busy && state.is_connected() && state.cached_diff.has_changes();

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

        let is_demo = state.connection == ConnectionMode::Demo;
        let (cta_label, cta_style) = if is_demo {
            ("Simulate Apply (Demo)", PillStyle::PrimaryCyan)
        } else {
            ("Flash Changed Tables", PillStyle::PrimaryMagenta)
        };

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pill_icon_button(ui, IconKind::Flash, cta_label, cta_style, can_flash).clicked() {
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
