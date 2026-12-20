//! Layout view: Top & Fn layer keymap editor with organized key palette, modifier chords,
//! mouse/consumer assignments, and inline Linux F13-F24 HID-BPF warning banner.

use c989m_core::{CheckStatus, KEYMAP_SLOTS, KeyBinding, KeySlot, codec, keymap, layout};
use egui::{Align, CornerRadius, Frame, Id, Layout, Margin, RichText, ScrollArea, Stroke, vec2};

use crate::state::{AppState, KeyLayer, KeyPaletteTab, UiAction};
use crate::theme::{self, IconKind};
use crate::widgets::chrome::{
    BadgeTone, PillStyle, pill_button, section_card, segmented_toggle, status_badge, surface_card,
};
use crate::widgets::keyboard_canvas::{CanvasMode, show_keyboard_canvas};

const CONSUMER_HEX_INPUT_ID: &str = "layout_consumer_hex_input";

const CHORD_MODIFIERS: [(u8, &str); 5] = [
    (0x01, "Ctrl"),
    (0x02, "Shift"),
    (0x04, "Alt"),
    (0x08, "Super"),
    (0x40, "RAlt"),
];

const ALL_CHORD_MOD_LABELS: [(u8, &str); 8] = [
    (0x01, "Ctrl"),
    (0x02, "Shift"),
    (0x04, "Alt"),
    (0x08, "Super"),
    (0x10, "RCtrl"),
    (0x20, "RShift"),
    (0x40, "RAlt"),
    (0x80, "RSuper"),
];

const ALPHA_KEYS: [(&str, u8); 26] = [
    ("A", 0x04),
    ("B", 0x05),
    ("C", 0x06),
    ("D", 0x07),
    ("E", 0x08),
    ("F", 0x09),
    ("G", 0x0A),
    ("H", 0x0B),
    ("I", 0x0C),
    ("J", 0x0D),
    ("K", 0x0E),
    ("L", 0x0F),
    ("M", 0x10),
    ("N", 0x11),
    ("O", 0x12),
    ("P", 0x13),
    ("Q", 0x14),
    ("R", 0x15),
    ("S", 0x16),
    ("T", 0x17),
    ("U", 0x18),
    ("V", 0x19),
    ("W", 0x1A),
    ("X", 0x1B),
    ("Y", 0x1C),
    ("Z", 0x1D),
];

const NUMBER_PUNCT_KEYS: [(&str, u8); 21] = [
    ("1", 0x1E),
    ("2", 0x1F),
    ("3", 0x20),
    ("4", 0x21),
    ("5", 0x22),
    ("6", 0x23),
    ("7", 0x24),
    ("8", 0x25),
    ("9", 0x26),
    ("0", 0x27),
    ("`", 0x35),
    ("-", 0x2D),
    ("=", 0x2E),
    ("[", 0x2F),
    ("]", 0x30),
    ("\\", 0x31),
    (";", 0x33),
    ("'", 0x34),
    (",", 0x36),
    (".", 0x37),
    ("/", 0x38),
];

const FN_STD_KEYS: [(&str, u8); 12] = [
    ("F1", 0x3A),
    ("F2", 0x3B),
    ("F3", 0x3C),
    ("F4", 0x3D),
    ("F5", 0x3E),
    ("F6", 0x3F),
    ("F7", 0x40),
    ("F8", 0x41),
    ("F9", 0x42),
    ("F10", 0x43),
    ("F11", 0x44),
    ("F12", 0x45),
];

const FN_EXT_KEYS: [(&str, u8); 12] = [
    ("F13", 0x68),
    ("F14", 0x69),
    ("F15", 0x6A),
    ("F16", 0x6B),
    ("F17", 0x6C),
    ("F18", 0x6D),
    ("F19", 0x6E),
    ("F20", 0x6F),
    ("F21", 0x70),
    ("F22", 0x71),
    ("F23", 0x72),
    ("F24", 0x73),
];

const NAV_ARROW_KEYS: [(&str, u8); 20] = [
    ("Esc", 0x29),
    ("Tab", 0x2B),
    ("Caps", 0x39),
    ("Enter", 0x28),
    ("Bksp", 0x2A),
    ("Space", 0x2C),
    ("PrtSc", 0x46),
    ("ScrLk", 0x47),
    ("Pause", 0x48),
    ("Ins", 0x49),
    ("Home", 0x4A),
    ("PgUp", 0x4B),
    ("Del", 0x4C),
    ("End", 0x4D),
    ("PgDn", 0x4E),
    ("Up", 0x52),
    ("Left", 0x50),
    ("Down", 0x51),
    ("Right", 0x4F),
    ("Menu", 0x65),
];

const MODIFIER_KEYS: [(&str, u8); 8] = [
    ("LCtrl", 0xE0),
    ("LShift", 0xE1),
    ("LAlt", 0xE2),
    ("LSuper", 0xE3),
    ("RCtrl", 0xE4),
    ("RShift", 0xE5),
    ("RAlt", 0xE6),
    ("RSuper", 0xE7),
];

const NUMPAD_KEYS: [(&str, u8); 17] = [
    ("NumLk", 0x53),
    ("KP /", 0x54),
    ("KP *", 0x55),
    ("KP -", 0x56),
    ("KP +", 0x57),
    ("KP Ent", 0x58),
    ("KP 7", 0x5F),
    ("KP 8", 0x60),
    ("KP 9", 0x61),
    ("KP 4", 0x5C),
    ("KP 5", 0x5D),
    ("KP 6", 0x5E),
    ("KP 1", 0x59),
    ("KP 2", 0x5A),
    ("KP 3", 0x5B),
    ("KP 0", 0x62),
    ("KP .", 0x63),
];

const MOUSE_BUTTONS: [(&str, &str, u8); 5] = [
    ("Left Click", "mouse:left (0x01)", 0x01),
    ("Right Click", "mouse:right (0x02)", 0x02),
    ("Middle Click", "mouse:middle (0x04)", 0x04),
    ("Mouse Back", "mouse:back (0x08)", 0x08),
    ("Mouse Forward", "mouse:forward (0x10)", 0x10),
];

const MEDIA_PRESETS: [(&str, u16); 9] = [
    ("Play / Pause", 0x00CD),
    ("Next Track", 0x00B5),
    ("Previous Track", 0x00B6),
    ("Stop", 0x00B7),
    ("Mute", 0x00E2),
    ("Volume +", 0x00E9),
    ("Volume -", 0x00EA),
    ("Media Player", 0x0183),
    ("Calculator", 0x0192),
];

/// Render the Top / Fn keymap inspector view.
pub fn show(ui: &mut egui::Ui, state: &AppState) -> Vec<UiAction> {
    let mut actions = Vec::new();

    actions.extend(show_keyboard_canvas(ui, state, CanvasMode::Layout));
    ui.add_space(8.0);

    if should_show_f13_bpf_warning(state) {
        show_f13_bpf_warning_banner(ui, &mut actions);
        ui.add_space(8.0);
    }

    ScrollArea::vertical()
        .id_salt("layout_inspector_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let usable_w = (ui.available_width() - 8.0).max(280.0);
            ui.set_max_width(usable_w);
            show_key_inspector_card(ui, state, &mut actions);
        });

    actions
}

/// Returns `true` when any staged Top/Fn binding uses `F13`–`F24` and Linux HID-BPF is not `Ok`.
pub(crate) fn should_show_f13_bpf_warning(state: &AppState) -> bool {
    let bpf_ok = state
        .diagnostics
        .as_ref()
        .is_some_and(|diag| diag.hid_bpf_patch == CheckStatus::Ok);
    if bpf_ok {
        return false;
    }
    has_extended_fn_binding(state.working.top())
        || has_extended_fn_binding(state.working.fn_layer())
}

fn has_extended_fn_binding(table: &[u8; 640]) -> bool {
    (0..KEYMAP_SLOTS)
        .filter_map(|i| u8::try_from(i).ok().and_then(|s| KeySlot::new(s).ok()))
        .any(|slot| codec::read_key_binding(table, slot).is_extended_fn())
}

fn is_locked_slot(slot: KeySlot) -> bool {
    layout::physical_keys()
        .iter()
        .any(|pk| pk.slot == Some(slot.get()) && pk.locked)
}

fn show_f13_bpf_warning_banner(ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
    Frame::NONE
        .fill(theme::with_alpha(theme::STATUS_WARN, 24))
        .stroke(Stroke::new(1.0_f32, theme::STATUS_WARN))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::inline_icon(ui, IconKind::Warning, 16.0, theme::STATUS_WARN);
                ui.label(
                    RichText::new(
                        "F13–F24 bindings detected: Linux requires the udev-hid-bpf descriptor patch so hid-input does not drop extended function keys.",
                    )
                    .font(theme::font_regular(12.5))
                    .color(theme::TEXT_PRIMARY),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill_button(ui, "Open Setup Guide", PillStyle::Secondary, false, true)
                        .clicked()
                    {
                        actions.push(UiAction::OpenSetupModal);
                    }
                });
            });
        });
}

fn show_key_inspector_card(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<UiAction>) {
    let layer_subtitle = match state.active_layer {
        KeyLayer::Top => "Top Layer (0x10 / 0x11)",
        KeyLayer::Fn => "Fn Layer (0x26 / 0x27)",
    };

    section_card(ui, "Key Assignment Inspector", Some(layer_subtitle), |ui| {
        let selected_slot = state.selected_key_slot;
        let locked = selected_slot.is_some_and(is_locked_slot);
        let current_binding =
            selected_slot.map(|slot| codec::read_key_binding(state.active_layer_table(), slot));

        show_selected_key_header(ui, state, selected_slot, locked, current_binding, actions);
        ui.add_space(8.0);

        if locked {
            surface_card(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::inline_icon(ui, IconKind::Lock, 15.0, theme::KEYCAP_LOCKED_BORDER);
                    ui.label(
                        RichText::new(
                            "This key is firmware-locked (LFn / Backlight / RFn) and cannot be remapped.",
                        )
                        .font(theme::font_regular(12.5))
                        .color(theme::TEXT_SECONDARY),
                    );
                });
            });
            return;
        }

        // Palette tabs + modifier chord toggles
        ui.horizontal_wrapped(|ui| {
            let tab_options = [
                (KeyPaletteTab::Standard, "Standard Keys", theme::ACCENT_CYAN),
                (KeyPaletteTab::Mouse, "Mouse", theme::ACCENT_CYAN),
                (KeyPaletteTab::Media, "Media / Consumer", theme::ACCENT_CYAN),
            ];
            if let Some(next_tab) = segmented_toggle(ui, state.key_palette_tab, &tab_options) {
                actions.push(UiAction::SelectKeyPaletteTab(next_tab));
            }

            if state.key_palette_tab == KeyPaletteTab::Standard {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Chord:")
                        .font(theme::font_semibold(12.0))
                        .color(theme::TEXT_SECONDARY),
                );
                for (bit, label) in CHORD_MODIFIERS {
                    let active = (state.chord_mods & bit) != 0;
                    if pill_button(ui, label, PillStyle::Secondary, active, true).clicked() {
                        actions.push(UiAction::SetChordMods(state.chord_mods ^ bit));
                    }
                }
                if state.chord_mods != 0
                    && pill_button(ui, "Clear Mods", PillStyle::Ghost, false, true).clicked()
                {
                    actions.push(UiAction::SetChordMods(0));
                }
            }
        });

        if state.key_palette_tab == KeyPaletteTab::Standard && state.chord_mods != 0 {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Next click assigns: {} + …",
                    format_chord_mods(state.chord_mods)
                ))
                .font(theme::font_mono(11.5))
                .color(theme::ACCENT_CYAN),
            );
        }

        ui.add_space(8.0);

        let assignable_slot = selected_slot.filter(|&s| !is_locked_slot(s));
        match state.key_palette_tab {
            KeyPaletteTab::Standard => {
                show_standard_palette(ui, state, assignable_slot, current_binding, actions);
            }
            KeyPaletteTab::Mouse => {
                show_mouse_palette(ui, state, assignable_slot, current_binding, actions);
            }
            KeyPaletteTab::Media => {
                show_media_palette(ui, state, assignable_slot, current_binding, actions);
            }
        }
    });
}

fn show_selected_key_header(
    ui: &mut egui::Ui,
    state: &AppState,
    selected_slot: Option<KeySlot>,
    locked: bool,
    current_binding: Option<KeyBinding>,
    actions: &mut Vec<UiAction>,
) {
    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());

        // Row 1: key identity, matrix coordinates, layer & verification badges, current binding
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            if let Some(slot) = selected_slot {
                let info = keymap::key_slot_info(slot);
                let name = info.map_or_else(|| keymap::key_slot_label(slot), |i| i.name.to_owned());
                let (row, col) =
                    info.map_or_else(|| (slot.get() / 18, slot.get() % 18), |i| (i.row, i.col));

                ui.label(
                    RichText::new(name)
                        .font(theme::font_semibold(15.0))
                        .color(theme::TEXT_PRIMARY),
                );
                ui.label(
                    RichText::new(format!("slot {} · r{row},c{col}", slot.get()))
                        .font(theme::font_mono(11.5))
                        .color(theme::TEXT_MUTED),
                );

                let layer_tone = match state.active_layer {
                    KeyLayer::Top => BadgeTone::Cyan,
                    KeyLayer::Fn => BadgeTone::Magenta,
                };
                status_badge(ui, state.active_layer.label(), layer_tone, false);

                if let Some(binding) = current_binding {
                    ui.label(
                        RichText::new(format!("Binding: {}", binding.format_spec()))
                            .font(theme::font_mono(12.0))
                            .color(theme::ACCENT_CYAN),
                    );
                }
            } else {
                ui.label(
                    RichText::new("Select a key on the keyboard above to edit its binding.")
                        .font(theme::font_regular(13.0))
                        .color(theme::TEXT_SECONDARY),
                );
            }
        });

        ui.add_space(6.0);

        // Row 2: key & layer quick actions (dedicated row prevents overlap with Binding text)
        show_selected_key_actions(ui, state, selected_slot, locked, current_binding, actions);
    });
}

fn show_selected_key_actions(
    ui: &mut egui::Ui,
    state: &AppState,
    selected_slot: Option<KeySlot>,
    locked: bool,
    current_binding: Option<KeyBinding>,
    actions: &mut Vec<UiAction>,
) {
    let default_binding = selected_slot.map(|slot| match state.active_layer {
        KeyLayer::Top => KeyBinding::Default,
        KeyLayer::Fn => AppState::factory_fn_binding(slot),
    });

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        let can_default = selected_slot.is_some()
            && !locked
            && default_binding.is_some()
            && current_binding != default_binding;
        let reset_tooltip = match state.active_layer {
            KeyLayer::Top => "Restore this key to its firmware default on Top Layer",
            KeyLayer::Fn => "Restore this key to its factory Fn Layer binding",
        };
        if pill_button(
            ui,
            "Reset to Default",
            PillStyle::Secondary,
            false,
            can_default,
        )
        .on_hover_text(reset_tooltip)
        .clicked()
            && let (Some(slot), Some(binding)) = (selected_slot, default_binding)
        {
            actions.push(UiAction::SetKeyBinding {
                layer: state.active_layer,
                slot,
                binding,
            });
        }

        let can_blank =
            selected_slot.is_some() && !locked && current_binding != Some(KeyBinding::Blank);
        if pill_button(ui, "Set Blank", PillStyle::Secondary, false, can_blank)
            .on_hover_text("Disable this key on the active layer (writes Blank 05 03 00 00)")
            .clicked()
            && let Some(slot) = selected_slot
        {
            actions.push(UiAction::SetKeyBinding {
                layer: state.active_layer,
                slot,
                binding: KeyBinding::Blank,
            });
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (clear_label, clear_tooltip) = match state.active_layer {
                KeyLayer::Top => (
                    "Clear Top Layer",
                    "Stage firmware defaults (00000000) across all 159 slots in Top Layer (review before flashing)",
                ),
                KeyLayer::Fn => (
                    "Clear Fn Layer",
                    "Restore factory Fn defaults (F1–F5 media, PrtSc/Pause, and Blank guards) across all 159 slots (review before flashing)",
                ),
            };
            if pill_button(ui, clear_label, PillStyle::Danger, false, true)
                .on_hover_text(clear_tooltip)
                .clicked()
            {
                actions.push(UiAction::ResetLayerToDefaults(state.active_layer));
            }
        });
    });
}

fn format_chord_mods(mods: u8) -> String {
    let parts: Vec<&str> = ALL_CHORD_MOD_LABELS
        .iter()
        .filter_map(|&(bit, label)| ((mods & bit) != 0).then_some(label))
        .collect();
    parts.join("+")
}

fn show_standard_palette(
    ui: &mut egui::Ui,
    state: &AppState,
    slot: Option<KeySlot>,
    current_binding: Option<KeyBinding>,
    actions: &mut Vec<UiAction>,
) {
    show_key_group(
        ui,
        "Letters (A–Z)",
        &ALPHA_KEYS,
        state,
        slot,
        current_binding,
        false,
        actions,
    );
    show_key_group(
        ui,
        "Numbers & Symbols",
        &NUMBER_PUNCT_KEYS,
        state,
        slot,
        current_binding,
        false,
        actions,
    );
    show_key_group(
        ui,
        "Function (F1–F12)",
        &FN_STD_KEYS,
        state,
        slot,
        current_binding,
        false,
        actions,
    );
    show_key_group(
        ui,
        "Extended Function (F13–F24 · Linux Macro Keys)",
        &FN_EXT_KEYS,
        state,
        slot,
        current_binding,
        true,
        actions,
    );
    show_key_group(
        ui,
        "Navigation & Arrows",
        &NAV_ARROW_KEYS,
        state,
        slot,
        current_binding,
        false,
        actions,
    );
    show_key_group(
        ui,
        "Modifiers",
        &MODIFIER_KEYS,
        state,
        slot,
        current_binding,
        false,
        actions,
    );
    show_key_group(
        ui,
        "Numpad",
        &NUMPAD_KEYS,
        state,
        slot,
        current_binding,
        false,
        actions,
    );
}

#[allow(clippy::too_many_arguments)]
fn show_key_group(
    ui: &mut egui::Ui,
    title: &str,
    keys: &[(&str, u8)],
    state: &AppState,
    slot: Option<KeySlot>,
    current_binding: Option<KeyBinding>,
    accent_extended: bool,
    actions: &mut Vec<UiAction>,
) {
    let title_color = if accent_extended {
        theme::ACCENT_CYAN
    } else {
        theme::TEXT_SECONDARY
    };
    ui.label(
        RichText::new(title)
            .font(theme::font_semibold(11.5))
            .color(title_color),
    );
    ui.add_space(3.0);

    let enabled = slot.is_some();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for &(label, usage) in keys {
            let candidate = KeyBinding::Key {
                mods: state.chord_mods,
                usage,
            };
            let selected = current_binding == Some(candidate);
            let fill = if selected {
                theme::with_alpha(theme::ACCENT_CYAN, 48)
            } else if accent_extended {
                theme::with_alpha(theme::ACCENT_MAGENTA, 22)
            } else {
                theme::BG_ELEVATED
            };
            let border = if selected {
                theme::ACCENT_CYAN
            } else if accent_extended {
                theme::with_alpha(theme::ACCENT_MAGENTA, 110)
            } else {
                theme::BORDER_SUBTLE
            };
            let fg = if enabled {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_MUTED
            };

            let min_w = if label.len() <= 2 { 30.0 } else { 40.0 };
            let resp = ui.add_enabled(
                enabled,
                egui::Button::new(
                    RichText::new(label)
                        .font(theme::font_semibold(11.5))
                        .color(fg),
                )
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, border))
                .corner_radius(CornerRadius::same(6))
                .min_size(vec2(min_w, 24.0)),
            );
            if resp.clicked()
                && let Some(target_slot) = slot
            {
                actions.push(UiAction::SetKeyBinding {
                    layer: state.active_layer,
                    slot: target_slot,
                    binding: candidate,
                });
            }
        }
    });
    ui.add_space(4.0);
}

fn show_mouse_palette(
    ui: &mut egui::Ui,
    state: &AppState,
    slot: Option<KeySlot>,
    current_binding: Option<KeyBinding>,
    actions: &mut Vec<UiAction>,
) {
    ui.label(
        RichText::new("Mouse Button Emulation")
            .font(theme::font_semibold(12.0))
            .color(theme::TEXT_SECONDARY),
    );
    ui.add_space(6.0);

    let enabled = slot.is_some();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for (label, hint, mask) in MOUSE_BUTTONS {
            let candidate = KeyBinding::Mouse(mask);
            let selected = current_binding == Some(candidate);
            let resp =
                pill_button(ui, label, PillStyle::Secondary, selected, enabled).on_hover_text(hint);
            if resp.clicked()
                && let Some(target_slot) = slot
            {
                actions.push(UiAction::SetKeyBinding {
                    layer: state.active_layer,
                    slot: target_slot,
                    binding: candidate,
                });
            }
        }
    });
}

fn show_media_palette(
    ui: &mut egui::Ui,
    state: &AppState,
    slot: Option<KeySlot>,
    current_binding: Option<KeyBinding>,
    actions: &mut Vec<UiAction>,
) {
    ui.label(
        RichText::new("Consumer Control / Media Presets (HID Usage Page 0x0C)")
            .font(theme::font_semibold(12.0))
            .color(theme::TEXT_SECONDARY),
    );
    ui.add_space(6.0);

    let enabled = slot.is_some();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (label, code) in MEDIA_PRESETS {
            let candidate = KeyBinding::Consumer(code);
            let selected = current_binding == Some(candidate);
            let text = format!("{label} (0x{code:04X})");
            if pill_button(ui, &text, PillStyle::Secondary, selected, enabled).clicked()
                && let Some(target_slot) = slot
            {
                actions.push(UiAction::SetKeyBinding {
                    layer: state.active_layer,
                    slot: target_slot,
                    binding: candidate,
                });
            }
        }
    });

    ui.add_space(10.0);

    let input_id = Id::new(CONSUMER_HEX_INPUT_ID);
    let mut hex_buf = ui
        .ctx()
        .data_mut(|d| d.get_temp::<String>(input_id))
        .unwrap_or_else(|| "0x0183".to_owned());

    surface_card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Custom Consumer Hex:")
                    .font(theme::font_semibold(12.0))
                    .color(theme::TEXT_SECONDARY),
            );
            let edit_resp = ui.add(
                egui::TextEdit::singleline(&mut hex_buf)
                    .font(theme::font_mono(12.5))
                    .desired_width(110.0)
                    .hint_text("0x0183"),
            );
            let parsed = parse_consumer_hex(&hex_buf);
            let can_assign = enabled && parsed.is_some();
            let pressed_enter =
                edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked_assign = pill_button(
                ui,
                "Assign Consumer Code",
                PillStyle::PrimaryCyan,
                false,
                can_assign,
            )
            .clicked();
            if (clicked_assign || (pressed_enter && can_assign))
                && let (Some(target_slot), Some(code)) = (slot, parsed)
            {
                actions.push(UiAction::SetKeyBinding {
                    layer: state.active_layer,
                    slot: target_slot,
                    binding: KeyBinding::Consumer(code),
                });
            }

            if let Some(code) = parsed {
                ui.label(
                    RichText::new(format!("consumer:0x{code:04x}"))
                        .font(theme::font_mono(11.5))
                        .color(theme::STATUS_OK),
                );
            } else {
                ui.label(
                    RichText::new("Enter 16-bit hex (0x0000..0xFFFF)")
                        .font(theme::font_regular(11.5))
                        .color(theme::STATUS_WARN),
                );
            }
        });
    });

    ui.ctx().data_mut(|d| d.insert_temp(input_id, hex_buf));
}

/// Parse a 16-bit hexadecimal Consumer Control usage code (with or without `0x` prefix).
pub(crate) fn parse_consumer_hex(raw: &str) -> Option<u16> {
    let trimmed = raw.trim();
    let digits = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(digits, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_consumer_hex_accepts_valid_and_rejects_invalid() {
        assert_eq!(parse_consumer_hex("0x0183"), Some(0x0183));
        assert_eq!(parse_consumer_hex("0X00CD"), Some(0x00CD));
        assert_eq!(parse_consumer_hex("00e9"), Some(0x00E9));
        assert_eq!(parse_consumer_hex("FFFF"), Some(0xFFFF));
        assert_eq!(parse_consumer_hex("0"), Some(0));
        assert_eq!(parse_consumer_hex(""), None);
        assert_eq!(parse_consumer_hex("0x10000"), None);
        assert_eq!(parse_consumer_hex("0xZZZZ"), None);
    }

    #[test]
    fn f13_warning_triggers_when_extended_fn_present_and_bpf_not_ok() {
        let mut state = AppState::new_demo();
        // Demo baseline has M1=F13..SELECT_ALL=F20 and diagnostics=None -> warning active
        assert!(should_show_f13_bpf_warning(&state));

        state.diagnostics = Some(c989m_core::HostDiagnostics {
            usb_mode: c989m_core::UsbPresence::Runtime8006,
            usb_present: CheckStatus::Ok,
            hidraw_access: CheckStatus::Ok,
            hid_bpf_patch: CheckStatus::Ok,
            hidraw_path: Some("/dev/hidraw0".to_owned()),
            checks: Vec::new(),
        });
        assert!(!should_show_f13_bpf_warning(&state));

        state.diagnostics = Some(c989m_core::HostDiagnostics {
            usb_mode: c989m_core::UsbPresence::Runtime8006,
            usb_present: CheckStatus::Ok,
            hidraw_access: CheckStatus::Ok,
            hid_bpf_patch: CheckStatus::Warning,
            hidraw_path: Some("/dev/hidraw0".to_owned()),
            checks: Vec::new(),
        });
        assert!(should_show_f13_bpf_warning(&state));
    }
}
