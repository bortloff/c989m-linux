//! Contextual inspector views and native overlay modals for the Cloud Nine C989M GUI.
//!
//! Every view follows a pure unidirectional pattern (`&AppState -> Vec<UiAction>`):
//! zero direct HID calls, zero blocking I/O, and shared composition from `widgets::chrome`.

pub mod apply_modal;
pub mod layout;
pub mod lighting;
pub mod probe;
pub mod profiles;
pub mod setup_modal;
pub mod system;
pub mod wheel;

use crate::state::{AppState, NavTab, UiAction};

/// Render the currently active navigation tab and return emitted [`UiAction`]s.
pub fn show_active_view(ui: &mut egui::Ui, state: &AppState) -> Vec<UiAction> {
    match state.active_tab {
        NavTab::Profiles => profiles::show(ui, state),
        NavTab::Layout => layout::show(ui, state),
        NavTab::Lighting => lighting::show(ui, state),
        NavTab::Wheel => wheel::show(ui, state),
        NavTab::Probe => probe::show(ui, state),
        NavTab::System => system::show(ui, state),
    }
}

/// Render any open native overlay modals (`Review & Apply`, `Linux Setup Checklist`).
pub fn show_modals(ctx: &egui::Context, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    if state.show_apply_modal {
        actions.extend(apply_modal::show(ctx, state));
    }
    if state.show_setup_modal {
        actions.extend(setup_modal::show(ctx, state));
    }
    actions
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use c989m_core::{
        CheckStatus, DiagnosticCheck, HostDiagnostics, KeyBinding, KeySlot, LightMode,
        ProfileEntry, ProfileFormat, Rgb, codec,
    };

    use super::*;
    use crate::state::{BusyProgress, KeyPaletteTab};

    #[test]
    fn all_six_views_and_both_modals_render_headlessly() {
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx);

        let mut state = AppState::new_demo();
        state.profiles.push(ProfileEntry {
            name: "Hyprland".to_owned(),
            path: PathBuf::from("/tmp/hyprland.toml"),
            format: ProfileFormat::Toml,
            description: Some("F13-F20 macro profile".to_owned()),
        });
        state.diagnostics = Some(HostDiagnostics {
            usb_present: CheckStatus::Ok,
            hidraw_access: CheckStatus::Error,
            hid_bpf_patch: CheckStatus::Warning,
            hidraw_path: Some("/dev/hidraw0".to_owned()),
            checks: vec![
                DiagnosticCheck {
                    id: "usb",
                    title: "USB Device (0c45:8006)".to_owned(),
                    status: CheckStatus::Ok,
                    summary: "Detected".to_owned(),
                    detail: None,
                    fix_command: None,
                },
                DiagnosticCheck {
                    id: "hidraw",
                    title: "Non-Root HID Access (udev)".to_owned(),
                    status: CheckStatus::Error,
                    summary: "Permission denied".to_owned(),
                    detail: Some("Install udev rule".to_owned()),
                    fix_command: Some(
                        "sudo install -Dm644 udev/70-c989m.rules /etc/udev/rules.d/70-c989m.rules"
                            .to_owned(),
                    ),
                },
                DiagnosticCheck {
                    id: "hid_bpf",
                    title: "F13-F24 Descriptor Patch (HID-BPF)".to_owned(),
                    status: CheckStatus::Warning,
                    summary: "Stock descriptor".to_owned(),
                    detail: None,
                    fix_command: Some(
                        "sudo udev-hid-bpf install /tmp/0010-CloudNine__C989M.bpf.o".to_owned(),
                    ),
                },
            ],
        });

        codec::write_key_binding(
            state.working.top_mut(),
            KeySlot::new(17).unwrap(),
            KeyBinding::parse("ctrl+shift+t").unwrap(),
        );
        let mut rec = state.active_light_record();
        rec.mode = LightMode::UserDefine;
        rec.color = Rgb::new(0x22, 0xD3, 0xEE);
        codec::write_lighting_record(state.working.lighting_mut(), rec, true);
        state.recompute_diff();

        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..egui::RawInput::default()
        };

        for tab in NavTab::ALL {
            state.active_tab = tab;
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let actions = show_active_view(ui, &state);
                    assert_eq!(actions.len(), 0);
                });
            });
        }

        state.active_tab = NavTab::Layout;
        for palette_tab in [KeyPaletteTab::Mouse, KeyPaletteTab::Media] {
            state.key_palette_tab = palette_tab;
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = show_active_view(ui, &state);
                });
            });
        }

        state.show_apply_modal = true;
        state.busy = Some(BusyProgress {
            label: "Flashing top...".to_owned(),
            step: 4,
            total: 10,
        });
        let _ = ctx.run(input.clone(), |ctx| {
            let actions = show_modals(ctx, &state);
            assert_eq!(actions.len(), 0);
        });

        state.show_apply_modal = false;
        state.busy = None;
        state.show_setup_modal = true;
        let _ = ctx.run(input, |ctx| {
            let actions = show_modals(ctx, &state);
            assert_eq!(actions.len(), 0);
        });
    }
}
