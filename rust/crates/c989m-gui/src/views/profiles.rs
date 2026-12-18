//! Profiles view: local profile library sidebar and read-at-a-glance hardware overview.

use std::path::PathBuf;

use c989m_core::{
    KEYMAP_SLOTS, KeyBinding, KeySlot, LED_SLOTS, LedSlot, LightMode, ProfileEntry, ProfileFormat,
    Rgb, codec,
};
use egui::{Align, CornerRadius, Frame, Id, Layout, Margin, RichText, ScrollArea, Stroke, vec2};

use crate::state::{AppState, NavTab, UiAction};
use crate::theme::{self, IconKind};
use crate::widgets::chrome::{
    self, BadgeTone, PillStyle, key_value_row, pill_button, pill_icon_button, section_card,
    status_badge, surface_card,
};
use crate::widgets::keyboard_canvas::{CanvasMode, show_keyboard_canvas};
use crate::widgets::smart_wheel::show_smart_wheel;

const DIALOG_STATE_ID: &str = "profiles_inline_dialog_state";

#[derive(Debug, Clone, Default)]
enum ProfileDialog {
    #[default]
    None,
    New {
        name: String,
        description: String,
        needs_focus: bool,
    },
    Duplicate {
        source: PathBuf,
        source_name: String,
        new_name: String,
        needs_focus: bool,
    },
    Rename {
        source: PathBuf,
        source_name: String,
        new_name: String,
        needs_focus: bool,
    },
    ConfirmDelete {
        path: PathBuf,
        name: String,
    },
}

/// Render the Profiles library & overview workspace.
pub fn show(ui: &mut egui::Ui, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let total_w = ui.available_width().max(560.0);
    let total_h = ui.available_height().max(320.0);
    let sidebar_w = 272.0_f32.min(total_w * 0.30);
    let gap = 12.0;
    let stage_w = (total_w - sidebar_w - gap).max(320.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            vec2(sidebar_w, total_h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(sidebar_w);
                ui.set_max_width(sidebar_w);
                Frame::NONE
                    .fill(theme::BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        let inner_w = (sidebar_w - 26.0).max(160.0);
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);
                        ui.set_min_height((total_h - 26.0).max(200.0));
                        show_library_sidebar(ui, state, &mut actions);
                    });
            },
        );

        ui.allocate_ui_with_layout(vec2(stage_w, total_h), Layout::top_down(Align::Min), |ui| {
            ui.set_width(stage_w);
            ui.set_max_width(stage_w);
            show_overview_stage(ui, state, &mut actions);
        });
    });

    actions
}

fn show_library_sidebar(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let dialog_id = Id::new(DIALOG_STATE_ID);
    let mut dialog = ui
        .ctx()
        .data_mut(|d| d.get_temp::<ProfileDialog>(dialog_id))
        .unwrap_or_default();

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Profile Library")
                .font(theme::font_semibold(15.0))
                .color(theme::TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pill_icon_button(ui, IconKind::Refresh, "Refresh", PillStyle::Ghost, true).clicked()
            {
                actions.push(UiAction::RefreshProfiles);
            }
        });
    });

    ui.label(
        RichText::new("~/.config/c989m/profiles/")
            .font(theme::font_mono(11.0))
            .color(theme::TEXT_MUTED),
    );
    ui.add_space(6.0);

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if pill_button(ui, "+ New", PillStyle::PrimaryCyan, false, true).clicked() {
            dialog = ProfileDialog::New {
                name: String::new(),
                description: String::new(),
                needs_focus: true,
            };
        }
        if pill_button(ui, "Import...", PillStyle::Secondary, false, true).clicked() {
            actions.push(UiAction::RequestImportProfile);
        }
        if pill_button(ui, "Export TOML", PillStyle::Ghost, false, true).clicked() {
            actions.push(UiAction::RequestExportProfile(ProfileFormat::Toml));
        }
        if pill_button(ui, "Export JSON", PillStyle::Ghost, false, true).clicked() {
            actions.push(UiAction::RequestExportProfile(ProfileFormat::Json));
        }
    });

    ui.add_space(8.0);
    show_inline_dialog(ui, &mut dialog, actions);
    ui.add_space(4.0);

    ScrollArea::vertical()
        .id_salt("profiles_library_list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if state.profiles.is_empty() {
                surface_card(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new("No saved profiles yet")
                            .font(theme::font_semibold(13.0))
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Click + New to save the current workspace, or Import an existing c989mctl .toml / .json profile.",
                        )
                        .font(theme::font_regular(12.0))
                        .color(theme::TEXT_SECONDARY),
                    );
                });
                return;
            }

            for entry in &state.profiles {
                let is_active = state.active_profile_path.as_deref() == Some(entry.path.as_path());
                show_profile_row(ui, entry, is_active, &mut dialog, actions);
                ui.add_space(6.0);
            }
        });

    ui.ctx().data_mut(|d| d.insert_temp(dialog_id, dialog));
}

fn show_inline_dialog(ui: &mut egui::Ui, dialog: &mut ProfileDialog, actions: &mut Vec<UiAction>) {
    let clear_dialog = match dialog {
        ProfileDialog::None => false,
        ProfileDialog::New {
            name,
            description,
            needs_focus,
        } => show_new_profile_dialog(ui, name, description, needs_focus, actions),
        ProfileDialog::Duplicate {
            source,
            source_name,
            new_name,
            needs_focus,
        } => show_name_prompt_dialog(
            ui,
            &format!("Duplicate '{source_name}'"),
            "Duplicate",
            new_name,
            needs_focus,
            |trimmed| {
                actions.push(UiAction::DuplicateProfile {
                    source: source.clone(),
                    new_name: trimmed,
                });
            },
        ),
        ProfileDialog::Rename {
            source,
            source_name,
            new_name,
            needs_focus,
        } => show_name_prompt_dialog(
            ui,
            &format!("Rename '{source_name}'"),
            "Rename",
            new_name,
            needs_focus,
            |trimmed| {
                actions.push(UiAction::RenameProfile {
                    source: source.clone(),
                    new_name: trimmed,
                });
            },
        ),
        ProfileDialog::ConfirmDelete { path, name } => {
            show_delete_confirm_dialog(ui, path, name, actions)
        }
    };

    if clear_dialog {
        *dialog = ProfileDialog::None;
    }
}

fn show_new_profile_dialog(
    ui: &mut egui::Ui,
    name: &mut String,
    description: &mut String,
    needs_focus: &mut bool,
    actions: &mut Vec<UiAction>,
) -> bool {
    let mut done = false;
    let esc_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));

    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new("Save Workspace as Profile")
                .font(theme::font_semibold(12.5))
                .color(theme::ACCENT_CYAN),
        );
        ui.add_space(4.0);
        let name_resp = ui.add(
            egui::TextEdit::singleline(name)
                .hint_text("Profile name (e.g. Hyprland)")
                .desired_width(f32::INFINITY),
        );
        if *needs_focus {
            name_resp.request_focus();
            *needs_focus = false;
        }
        ui.add_space(4.0);
        let desc_resp = ui.add(
            egui::TextEdit::singleline(description)
                .hint_text("Optional description")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(6.0);
        let can_save = !name.trim().is_empty();
        let submitted_via_enter =
            enter_pressed && can_save && (name_resp.lost_focus() || desc_resp.lost_focus());
        ui.horizontal(|ui| {
            if pill_button(ui, "Save", PillStyle::PrimaryCyan, false, can_save).clicked()
                || submitted_via_enter
            {
                actions.push(UiAction::NewProfile {
                    name: name.trim().to_owned(),
                    description: description.trim().to_owned(),
                });
                done = true;
            }
            if pill_button(ui, "Cancel", PillStyle::Ghost, false, true).clicked() || esc_pressed {
                done = true;
            }
        });
    });
    done
}

fn show_name_prompt_dialog(
    ui: &mut egui::Ui,
    heading: &str,
    confirm_label: &str,
    new_name: &mut String,
    needs_focus: &mut bool,
    on_confirm: impl FnOnce(String),
) -> bool {
    let mut done = false;
    let mut submit_name = None;
    let esc_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));

    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new(heading)
                .font(theme::font_semibold(12.5))
                .color(theme::ACCENT_CYAN),
        );
        ui.add_space(4.0);
        let edit_resp = ui.add(
            egui::TextEdit::singleline(new_name)
                .hint_text("New profile name")
                .desired_width(f32::INFINITY),
        );
        if *needs_focus {
            edit_resp.request_focus();
            *needs_focus = false;
        }
        ui.add_space(6.0);
        let can_submit = !new_name.trim().is_empty();
        let submitted_via_enter = enter_pressed && can_submit && edit_resp.lost_focus();
        ui.horizontal(|ui| {
            if pill_button(ui, confirm_label, PillStyle::PrimaryCyan, false, can_submit).clicked()
                || submitted_via_enter
            {
                submit_name = Some(new_name.trim().to_owned());
                done = true;
            }
            if pill_button(ui, "Cancel", PillStyle::Ghost, false, true).clicked() || esc_pressed {
                done = true;
            }
        });
    });
    if let Some(trimmed) = submit_name {
        on_confirm(trimmed);
    }
    done
}

fn show_delete_confirm_dialog(
    ui: &mut egui::Ui,
    path: &std::path::Path,
    name: &str,
    actions: &mut Vec<UiAction>,
) -> bool {
    let mut done = false;
    let esc_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new(format!("Delete profile '{name}'?"))
                .font(theme::font_semibold(12.5))
                .color(theme::STATUS_ERR),
        );
        ui.label(
            RichText::new("This removes the local file from ~/.config/c989m/profiles/.")
                .font(theme::font_regular(11.5))
                .color(theme::TEXT_SECONDARY),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if pill_button(ui, "Delete", PillStyle::Danger, false, true).clicked() {
                actions.push(UiAction::DeleteProfile(path.to_path_buf()));
                done = true;
            }
            if pill_button(ui, "Cancel", PillStyle::Ghost, false, true).clicked() || esc_pressed {
                done = true;
            }
        });
    });
    done
}

fn show_profile_row(
    ui: &mut egui::Ui,
    entry: &ProfileEntry,
    is_active: bool,
    dialog: &mut ProfileDialog,
    actions: &mut Vec<UiAction>,
) {
    let border = if is_active {
        theme::ACCENT_CYAN
    } else {
        theme::BORDER_SUBTLE
    };
    let fill = if is_active {
        theme::with_alpha(theme::ACCENT_CYAN, 20)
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
                    RichText::new(&entry.name)
                        .font(theme::font_semibold(13.0))
                        .color(theme::TEXT_PRIMARY),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ext_tag = match entry.format {
                        ProfileFormat::Toml => "TOML",
                        ProfileFormat::Json => "JSON",
                    };
                    ui.label(
                        RichText::new(ext_tag)
                            .font(theme::font_mono(10.5))
                            .color(theme::TEXT_MUTED),
                    );
                });
            });

            if let Some(desc) = entry
                .description
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                ui.label(
                    RichText::new(desc)
                        .font(theme::font_regular(11.5))
                        .color(theme::TEXT_SECONDARY),
                );
            }

            ui.add_space(6.0);
            show_profile_row_actions(ui, entry, is_active, dialog, actions);
        });
}

fn show_profile_row_actions(
    ui: &mut egui::Ui,
    entry: &ProfileEntry,
    is_active: bool,
    dialog: &mut ProfileDialog,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
        let load_style = if is_active {
            PillStyle::Secondary
        } else {
            PillStyle::PrimaryCyan
        };
        if pill_button(ui, "Load", load_style, is_active, true)
            .on_hover_text("Stage this profile into your working copy (does not auto-flash)")
            .clicked()
        {
            actions.push(UiAction::LoadProfileFile(entry.path.clone()));
        }
        if pill_button(ui, "Update", PillStyle::Secondary, false, true)
            .on_hover_text("Overwrite this saved profile with the current staged workspace")
            .clicked()
        {
            actions.push(UiAction::UpdateProfile(entry.path.clone()));
        }
        if pill_button(ui, "Dup", PillStyle::Ghost, false, true)
            .on_hover_text("Duplicate profile")
            .clicked()
        {
            *dialog = ProfileDialog::Duplicate {
                source: entry.path.clone(),
                source_name: entry.name.clone(),
                new_name: format!("{} Copy", entry.name),
                needs_focus: true,
            };
        }
        if pill_button(ui, "Ren", PillStyle::Ghost, false, true)
            .on_hover_text("Rename profile")
            .clicked()
        {
            *dialog = ProfileDialog::Rename {
                source: entry.path.clone(),
                source_name: entry.name.clone(),
                new_name: entry.name.clone(),
                needs_focus: true,
            };
        }
        if pill_button(ui, "Del", PillStyle::Danger, false, true)
            .on_hover_text("Delete profile file")
            .clicked()
        {
            *dialog = ProfileDialog::ConfirmDelete {
                path: entry.path.clone(),
                name: entry.name.clone(),
            };
        }
    });
}

fn show_overview_stage(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    actions.extend(show_keyboard_canvas(ui, state, CanvasMode::Overview));
    ui.add_space(10.0);

    ScrollArea::vertical()
        .id_salt("profiles_overview_bottom")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = (ui.available_width() - 8.0).max(320.0);
            if avail >= 720.0 {
                let gap = 10.0;
                let left_w = ((avail - gap) * 0.42).floor();
                let right_w = (avail - gap - left_w).max(240.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.allocate_ui_with_layout(
                        vec2(left_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(left_w);
                            show_workspace_summary_card(ui, state, actions);
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(right_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(right_w);
                            show_mini_wheel_card(ui, state, actions);
                        },
                    );
                });
            } else {
                show_workspace_summary_card(ui, state, actions);
                ui.add_space(10.0);
                show_mini_wheel_card(ui, state, actions);
            }
        });
}

fn show_workspace_summary_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let rec = state.active_light_record();
    let top_overrides = count_overridden_slots(state.working.top());
    let fn_active = count_active_fn_slots(state.working.fn_layer());
    let lit_leds = count_lit_leds(state.working.lighting());

    section_card(
        ui,
        "Workspace Overview",
        Some("Staged configuration snapshot"),
        |ui| {
            ui.horizontal(|ui| {
                let swatch_color = theme::rgb_to_color32(rec.color);
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                ui.painter().rect(
                    rect,
                    CornerRadius::same(4),
                    swatch_color,
                    Stroke::new(1.0_f32, theme::BORDER_STRONG),
                    egui::StrokeKind::Inside,
                );
                let badge_tone = if rec.mode == LightMode::UserDefine {
                    BadgeTone::Magenta
                } else {
                    BadgeTone::Cyan
                };
                status_badge(ui, rec.mode.display_name(), badge_tone, false);
                if rec.rainbow {
                    status_badge(ui, "Full Spectrum", BadgeTone::Warn, false);
                }
            });

            ui.add_space(6.0);
            key_value_row(ui, "Active Color", &rec.color.to_hex(), true);
            key_value_row(
                ui,
                "Brightness / Speed",
                &format!("{} / 6  ·  {} / 9", rec.brightness.get(), rec.speed.get()),
                true,
            );
            key_value_row(
                ui,
                "Per-Key Lit LEDs",
                &format!("{lit_leds} / {LED_SLOTS}"),
                true,
            );
            key_value_row(
                ui,
                "Custom Key Bindings",
                &format!("Top: {top_overrides}  ·  Fn: {fn_active}"),
                true,
            );

            if let Some(active_path) = &state.active_profile_path {
                let display_name = active_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("profile");
                key_value_row(ui, "Loaded Profile", display_name, true);
            }

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if chrome::pill_icon_button(
                    ui,
                    IconKind::Layout,
                    "Edit Keymap",
                    PillStyle::Secondary,
                    true,
                )
                .clicked()
                {
                    actions.push(UiAction::SelectTab(NavTab::Layout));
                }
                if chrome::pill_icon_button(
                    ui,
                    IconKind::Lighting,
                    "Edit Lighting",
                    PillStyle::Secondary,
                    true,
                )
                .clicked()
                {
                    actions.push(UiAction::SelectTab(NavTab::Lighting));
                }
            });
        },
    );
}

fn show_mini_wheel_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    section_card(ui, "Smart Wheel", Some("4 rotary modes"), |ui| {
        actions.extend(show_smart_wheel(ui, state, false));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if chrome::pill_icon_button(
                ui,
                IconKind::Wheel,
                "Configure Smart Wheel",
                PillStyle::Secondary,
                true,
            )
            .clicked()
            {
                actions.push(UiAction::SelectTab(NavTab::Wheel));
            }
        });
    });
}

fn count_overridden_slots(table: &[u8; 640]) -> usize {
    (0..KEYMAP_SLOTS)
        .filter_map(|idx| u8::try_from(idx).ok().and_then(|s| KeySlot::new(s).ok()))
        .filter(|&slot| codec::read_key_binding(table, slot) != KeyBinding::Default)
        .count()
}

fn count_active_fn_slots(table: &[u8; 640]) -> usize {
    (0..KEYMAP_SLOTS)
        .filter_map(|idx| u8::try_from(idx).ok().and_then(|s| KeySlot::new(s).ok()))
        .filter(|&slot| {
            !matches!(
                codec::read_key_binding(table, slot),
                KeyBinding::Default | KeyBinding::Blank
            )
        })
        .count()
}

fn count_lit_leds(table: &[u8; 1152]) -> usize {
    (0..LED_SLOTS)
        .filter_map(|idx| u8::try_from(idx).ok().and_then(|s| LedSlot::new(s).ok()))
        .filter(|&slot| codec::read_per_key_led(table, slot) != Rgb::OFF)
        .count()
}

#[cfg(test)]
mod tests {
    use c989m_core::DeviceTables;

    use super::*;

    #[test]
    fn stock_fn_layer_reports_seven_active_non_blank_bindings() {
        let base = DeviceTables::demo_baseline();
        assert_eq!(count_overridden_slots(base.top()), 8);
        assert_eq!(count_active_fn_slots(base.fn_layer()), 7);
    }
}
