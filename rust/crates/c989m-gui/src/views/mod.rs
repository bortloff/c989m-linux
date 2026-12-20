//! Contextual inspector views and native overlay modals for the Cloud Nine C989M GUI.
//!
//! Every view follows a pure unidirectional pattern (`&AppState -> Vec<UiAction>`):
//! zero direct HID calls, zero blocking I/O, and shared composition from `widgets::chrome`.

pub mod apply_modal;
pub mod firmware_modal;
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

/// Render any open native overlay modals (`Review & Apply`, `Linux Setup Checklist`,
/// `MIT & Font Licenses`, and `Firmware Flash Confirmation & Progress`).
pub fn show_modals(ctx: &egui::Context, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    if state.show_apply_modal {
        actions.extend(apply_modal::show(ctx, state));
    }
    if state.show_setup_modal {
        actions.extend(setup_modal::show(ctx, state));
    }
    if state.show_license_modal {
        actions.extend(system::show_license_modal(ctx, state));
    }
    if state.firmware_flash.is_modal_open() {
        actions.extend(firmware_modal::show(ctx, state));
    }
    actions
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use c989m_core::{
        BcdVersion, CheckStatus, DiagnosticCheck, FIRMWARE_IMAGE_SIZE, FirmwareContainerFormat,
        FirmwareInspection, HostDiagnostics, KeyBinding, KeySlot, LightMode, ProfileEntry,
        ProfileFormat, Rgb, UsbPresence, codec,
    };

    use super::*;
    use crate::state::{BusyProgress, FirmwareFlashState, KeyPaletteTab, StagedFirmwarePackage};

    fn viewport_input() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..egui::RawInput::default()
        }
    }

    #[test]
    fn all_six_views_render_headlessly() {
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx);

        let mut state = AppState::new_demo();
        state.profiles.push(ProfileEntry {
            name: "Hyprland".to_owned(),
            path: PathBuf::from("/tmp/hyprland.toml"),
            format: ProfileFormat::Toml,
            description: Some("F13-F20 macro profile".to_owned()),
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

        let input = viewport_input();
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
    }

    #[test]
    fn all_four_modals_render_headlessly() {
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx);

        let mut state = AppState::new_demo();
        state.diagnostics = Some(HostDiagnostics {
            usb_mode: UsbPresence::Runtime8006,
            usb_present: CheckStatus::Ok,
            hidraw_access: CheckStatus::Error,
            hid_bpf_patch: CheckStatus::Warning,
            hidraw_path: Some("/dev/hidraw0".to_owned()),
            checks: vec![
                DiagnosticCheck {
                    id: "usb",
                    title: "USB Device (0c45:8006 / 0c45:7040)".to_owned(),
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
                    detail: Some("Install dual-PID udev rule".to_owned()),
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

        let input = viewport_input();
        state.show_apply_modal = true;
        state.busy = Some(BusyProgress {
            label: "Flashing top...".to_owned(),
            step: 4,
            total: 10,
        });
        let _ = ctx.run(input.clone(), |ctx| {
            assert_eq!(show_modals(ctx, &state).len(), 0);
        });

        state.show_apply_modal = false;
        state.busy = None;
        state.show_setup_modal = true;
        let _ = ctx.run(input.clone(), |ctx| {
            assert_eq!(show_modals(ctx, &state).len(), 0);
        });

        state.show_setup_modal = false;
        state.show_license_modal = true;
        let _ = ctx.run(input.clone(), |ctx| {
            assert_eq!(show_modals(ctx, &state).len(), 0);
        });

        state.show_license_modal = false;
        state.staged_firmware = Some(StagedFirmwarePackage {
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
        });
        state.firmware_flash = FirmwareFlashState::Confirming;
        let _ = ctx.run(input, |ctx| {
            assert_eq!(show_modals(ctx, &state).len(), 0);
        });
    }
}
