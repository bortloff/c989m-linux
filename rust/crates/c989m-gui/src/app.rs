//! `eframe::App` shell: 52 px top header bar, 56 px geometric vector nav rail,
//! animated busy progress strip, floating toast stack, keyboard shortcuts,
//! action/effect dispatcher, and deterministic `--screenshot-dir` capture driver.

#[cfg(feature = "screenshot-driver")]
use std::fs::{self, File};
#[cfg(feature = "screenshot-driver")]
use std::io::BufWriter;
#[cfg(feature = "screenshot-driver")]
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use c989m_core::HostDiagnostics;
#[cfg(feature = "screenshot-driver")]
use c989m_core::{KeySlot, ProbeGroup, WheelSlotIndex};
use egui::{
    Align, Align2, Color32, CornerRadius, Frame, Key, Layout, Margin, Order, RichText, Sense,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

#[cfg(feature = "screenshot-driver")]
use crate::state::FirmwareFlashState;
use crate::state::{
    self, AppEffect, AppState, BusyProgress, ConnectionMode, FirmwareInfo, KeyLayer, NavTab, Toast,
    ToastTone, UiAction,
};
use crate::theme::{self, IconKind};
use crate::views;
use crate::widgets::chrome::{self, BadgeTone, PillStyle};
use crate::worker::{HidWorker, WorkerCmd};

/// Launch configuration parsed from CLI flags in `main.rs`.
#[derive(Debug, Clone, Default)]
pub struct AppLaunchConfig {
    /// Skip live USB probe and start directly in offline Demo Mode.
    pub demo_mode: bool,
    /// Deterministic headless/demo screenshot output directory (implies Demo Mode).
    #[cfg(feature = "screenshot-driver")]
    pub screenshot_dir: Option<PathBuf>,
}

/// Top-level native `eframe` application shell for Cloud Nine C989M.
pub struct C989mApp {
    state: AppState,
    worker: HidWorker,
    #[cfg(feature = "screenshot-driver")]
    screenshot: Option<ScreenshotDriver>,
}

impl C989mApp {
    /// Initialize theme, state, background HID worker, and optional screenshot driver.
    pub fn new(cc: &eframe::CreationContext<'_>, config: &AppLaunchConfig) -> Self {
        theme::apply_theme(&cc.egui_ctx);

        let worker = HidWorker::spawn(cc.egui_ctx.clone());
        #[cfg(feature = "screenshot-driver")]
        let is_screenshot = config.screenshot_dir.is_some();
        #[cfg(not(feature = "screenshot-driver"))]
        let is_screenshot = false;
        let start_demo = config.demo_mode || is_screenshot;

        let mut state = if start_demo {
            AppState::new_demo()
        } else {
            AppState::new_connecting()
        };

        // Load persisted GUI preferences unless running in deterministic screenshot capture mode.
        if !is_screenshot && let Some(prefs_path) = state::default_prefs_path() {
            state.load_prefs_from(prefs_path);
        }

        // Load saved local profiles from ~/.config/c989m/profiles/ on startup.
        let _ = state.reduce(UiAction::RefreshProfiles);

        // Always run read-only Linux diagnostics off the UI thread.
        worker.send(WorkerCmd::RunDiagnostics);

        if is_screenshot {
            state.active_tab = NavTab::Profiles;
        } else if start_demo {
            worker.send(WorkerCmd::SwitchToDemo);
        } else {
            worker.send(WorkerCmd::ConnectLive {
                fallback_to_demo: true,
            });
        }

        #[cfg(feature = "screenshot-driver")]
        let screenshot = config.screenshot_dir.clone().map(ScreenshotDriver::new);

        Self {
            state,
            worker,
            #[cfg(feature = "screenshot-driver")]
            screenshot,
        }
    }

    fn execute_effects(&self, ctx: &egui::Context, effects: Vec<AppEffect>) {
        for effect in effects {
            match effect {
                AppEffect::Worker(cmd) => self.worker.send(cmd),
                AppEffect::OpenImportProfileDialog => self.worker.spawn_import_profile_dialog(),
                AppEffect::OpenExportProfileDialog {
                    format,
                    default_name,
                } => self
                    .worker
                    .spawn_export_profile_dialog(format, default_name),
                AppEffect::OpenBackupDirDialog => self.worker.spawn_backup_dir_dialog(),
                AppEffect::OpenRestoreSourceDialog => self.worker.spawn_restore_source_dialog(),
                AppEffect::OpenFirmwareFileDialog => self.worker.spawn_firmware_file_dialog(),
                AppEffect::OpenFirmwareRestoreDirDialog => {
                    self.worker.spawn_firmware_restore_dir_dialog();
                }
                AppEffect::CopyToClipboard(text) => ctx.copy_text(text),
            }
        }
    }

    fn dispatch_actions(&mut self, ctx: &egui::Context, actions: Vec<UiAction>) {
        for action in actions {
            let effects = self.state.reduce(action);
            self.execute_effects(ctx, effects);
        }
    }

    fn drain_worker_events(&mut self, ctx: &egui::Context) {
        let events = self.worker.drain_events();
        for ev in events {
            let effects = self.state.apply_worker_event(ev);
            self.execute_effects(ctx, effects);
        }
    }

    fn handle_shortcuts(&self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        // SR-11: Ignore Ctrl+Z and Esc completely while firmware programming is running.
        if self.state.firmware_flash.is_running() {
            return;
        }

        let wants_kb = ctx.wants_keyboard_input();
        let modal_open = self.state.show_apply_modal
            || self.state.show_setup_modal
            || self.state.firmware_flash.is_modal_open()
            || self.state.show_license_modal;

        let (pressed_undo, pressed_esc) = ctx.input(|i| {
            let undo = !wants_kb
                && !modal_open
                && i.modifiers.command
                && !i.modifiers.shift
                && i.key_pressed(Key::Z);
            let esc = i.key_pressed(Key::Escape);
            (undo, esc)
        });

        if pressed_undo && self.state.can_undo() && !self.state.is_busy() {
            actions.push(UiAction::Undo);
        }

        if pressed_esc {
            if self.state.firmware_flash.is_modal_open() {
                actions.push(UiAction::CloseFirmwareModal);
            } else if self.state.show_license_modal {
                actions.push(UiAction::SetShowLicenseModal(false));
            } else if self.state.show_apply_modal {
                if !self.state.is_busy() {
                    actions.push(UiAction::CloseApplyModal);
                }
            } else if self.state.show_setup_modal {
                actions.push(UiAction::CloseSetupModal);
            } else if self.state.active_tab == NavTab::System
                && self.state.pending_restore_preview.is_some()
            {
                actions.push(UiAction::CancelRestorePreview);
            }
        }
    }

    fn show_top_header(&self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        let frame = Frame::NONE
            .fill(theme::BG_PANEL)
            .inner_margin(Margin::symmetric(14, 0));

        egui::TopBottomPanel::top("top_header_bar")
            .exact_height(52.0)
            .frame(frame)
            .show_separator_line(false)
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                let header_w = panel_rect.width();
                let compact = header_w < 1080.0;
                let ultra_compact = header_w < 880.0;

                ui.painter().line_segment(
                    [panel_rect.left_bottom(), panel_rect.right_bottom()],
                    Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                );

                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = if compact { 6.0 } else { 10.0 };

                    // Brand mark + application title
                    theme::inline_icon(ui, IconKind::Brand, 26.0, theme::ACCENT_CYAN);
                    let title = if ultra_compact {
                        "C989M"
                    } else {
                        "Cloud Nine C989M"
                    };
                    ui.label(
                        RichText::new(title)
                            .font(theme::font_semibold(15.5))
                            .color(theme::TEXT_PRIMARY),
                    );

                    // Top / Fn segmented toggle on Profiles & Layout tabs
                    let fw_running = self.state.firmware_flash.is_running();
                    if matches!(self.state.active_tab, NavTab::Profiles | NavTab::Layout) {
                        ui.add_space(if compact { 2.0 } else { 6.0 });
                        let top_label = if compact {
                            "Top"
                        } else {
                            KeyLayer::Top.label()
                        };
                        let fn_label = if compact { "Fn" } else { KeyLayer::Fn.label() };
                        ui.add_enabled_ui(!fw_running, |ui| {
                            if let Some(layer) = chrome::segmented_toggle(
                                ui,
                                self.state.active_layer,
                                &[
                                    (KeyLayer::Top, top_label, theme::ACCENT_CYAN),
                                    (KeyLayer::Fn, fn_label, theme::ACCENT_MAGENTA),
                                ],
                            ) && !fw_running
                            {
                                actions.push(UiAction::SelectLayer(layer));
                            }
                        });
                    }

                    // Right-aligned hardware status & mutation actions
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.show_top_header_actions(ui, compact, ultra_compact, actions);
                    });
                });
            });
    }

    fn show_top_header_actions(
        &self,
        ui: &mut Ui,
        compact: bool,
        ultra_compact: bool,
        actions: &mut Vec<UiAction>,
    ) {
        ui.spacing_mut().item_spacing.x = if compact { 6.0 } else { 8.0 };

        let has_changes = self.state.cached_diff.has_changes();
        let fw_running = self.state.firmware_flash.is_running();
        let is_busy = self.state.is_busy() || fw_running;
        let can_apply = has_changes && !is_busy && self.state.is_connected();

        // Primary Apply / Review & Apply CTA
        let apply_label = primary_apply_label(&self.state, compact);
        let apply_tooltip = if fw_running {
            "Locked while firmware programming is running"
        } else if self.state.connection == ConnectionMode::BootRomRecovery {
            "Recover keyboard firmware in System before flashing runtime tables"
        } else if !self.state.is_connected() {
            "Connect to live hardware or switch to Demo Mode before flashing"
        } else if self.state.connection == ConnectionMode::Demo {
            "Simulate applying changed tables in Demo Mode (nothing is written to hardware)"
        } else if self.state.skip_apply_confirm {
            "Flash only changed tables directly (Review & Apply dialog skipped; re-enable in System)"
        } else {
            "Review per-table diffs and flash only changed tables"
        };
        if chrome::pill_icon_button(
            ui,
            IconKind::Flash,
            apply_label,
            PillStyle::PrimaryMagenta,
            can_apply,
        )
        .on_hover_text(apply_tooltip)
        .clicked()
        {
            actions.push(primary_apply_action(&self.state));
        }

        // Discard staged edits
        if chrome::pill_button(
            ui,
            "Discard",
            PillStyle::Ghost,
            false,
            has_changes && !is_busy,
        )
        .on_hover_text("Revert all staged edits back to device state")
        .clicked()
        {
            actions.push(UiAction::DiscardChanges);
        }

        // Undo (Ctrl+Z)
        if chrome::pill_icon_button(
            ui,
            IconKind::Undo,
            "Undo",
            PillStyle::Secondary,
            self.state.can_undo() && !is_busy,
        )
        .on_hover_text("Undo last edit (Ctrl+Z)")
        .clicked()
        {
            actions.push(UiAction::Undo);
        }

        // Pending diff magenta badge
        if has_changes {
            let count = self.state.cached_diff.changed_count();
            let label = if compact {
                format!("Pending: {count}")
            } else {
                let suffix = if count == 1 { "" } else { "s" };
                format!("Pending: {count} table{suffix}")
            };
            if chrome::status_badge(ui, &label, BadgeTone::Magenta, !fw_running)
                .on_hover_text("Click to review staged changes")
                .clicked()
                && !fw_running
            {
                actions.push(UiAction::OpenApplyModal);
            }
        }

        // Clickable Hardware Status Pill -> opens Setup Modal
        let (status_label, status_tone) = hardware_status_pill(
            self.state.connection,
            self.state.firmware_info.as_ref(),
            self.state.diagnostics.as_ref(),
            self.state.live_fallback_error,
            ultra_compact,
        );
        let tooltip = self.state.connection_detail.as_deref().map_or_else(
            || "Click to open Linux Setup Checklist".to_owned(),
            |detail| format!("{detail}\nClick to open Linux Setup Checklist"),
        );
        if chrome::status_badge(ui, &status_label, status_tone, !fw_running)
            .on_hover_text(tooltip)
            .clicked()
            && !fw_running
        {
            actions.push(UiAction::OpenSetupModal);
        }
    }

    fn show_busy_strip(&self, ctx: &egui::Context) {
        let Some(busy) = &self.state.busy else {
            return;
        };

        ctx.request_repaint();

        let frame = Frame::NONE
            .fill(theme::BG_CANVAS)
            .inner_margin(Margin::symmetric(14, 0));

        egui::TopBottomPanel::top("busy_progress_strip")
            .exact_height(24.0)
            .frame(frame)
            .show_separator_line(false)
            .show(ctx, |ui| {
                show_busy_progress_bar(ui, ctx.input(|i| i.time), busy);
            });
    }

    fn show_nav_rail(&self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        let fw_running = self.state.firmware_flash.is_running();
        let frame = Frame::NONE
            .fill(theme::BG_PANEL)
            .inner_margin(Margin::symmetric(6, 10));

        egui::SidePanel::left("nav_rail")
            .exact_width(56.0)
            .resizable(false)
            .frame(frame)
            .show_separator_line(false)
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().line_segment(
                    [panel_rect.right_top(), panel_rect.right_bottom()],
                    Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                );

                // SR-11: Lock nav rail tab switching while firmware programming is active.
                if fw_running {
                    ui.disable();
                }

                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;

                    for tab in NavTab::ALL {
                        if tab == NavTab::System {
                            continue;
                        }
                        if chrome::nav_rail_button(
                            ui,
                            nav_tab_icon(tab),
                            tab.label(),
                            self.state.active_tab == tab,
                        )
                        .clicked()
                            && !fw_running
                        {
                            actions.push(UiAction::SelectTab(tab));
                        }
                    }
                });

                // Anchor System tab cleanly at bottom of the rail
                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    if chrome::nav_rail_button(
                        ui,
                        nav_tab_icon(NavTab::System),
                        NavTab::System.label(),
                        self.state.active_tab == NavTab::System,
                    )
                    .clicked()
                        && !fw_running
                    {
                        actions.push(UiAction::SelectTab(NavTab::System));
                    }

                    let (div_rect, _) = ui.allocate_exact_size(vec2(32.0, 6.0), Sense::hover());
                    ui.painter().line_segment(
                        [
                            pos2(div_rect.left(), div_rect.center().y),
                            pos2(div_rect.right(), div_rect.center().y),
                        ],
                        Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                    );
                });
            });
    }

    fn show_toasts(&self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        if self.state.toasts.is_empty() {
            return;
        }

        egui::Area::new(egui::Id::new("floating_toast_stack"))
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_TOP, vec2(-16.0, 64.0))
            .show(ctx, |ui| {
                ui.set_max_width(340.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for (idx, toast) in self.state.toasts.iter().enumerate() {
                        if show_toast_card(ui, toast) {
                            actions.push(UiAction::DismissToast(idx));
                        }
                    }
                });
            });
    }
}

impl eframe::App for C989mApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_worker_events(ctx);

        // SR-11: Intercept window close while firmware programming is running.
        if ctx.input(|i| i.viewport().close_requested()) && self.state.handle_close_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }

        #[cfg(feature = "screenshot-driver")]
        if let Some(driver) = &mut self.screenshot {
            driver.before_frame(ctx, &mut self.state);
        }

        if self.state.prune_expired_toasts(Instant::now()) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        let mut actions = Vec::new();
        self.handle_shortcuts(ctx, &mut actions);
        self.show_top_header(ctx, &mut actions);
        self.show_busy_strip(ctx);
        self.show_nav_rail(ctx, &mut actions);

        let central_frame = Frame::NONE
            .fill(theme::BG_CANVAS)
            .inner_margin(Margin::same(14));

        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ctx, |ui| {
                actions.extend(views::show_active_view(ui, &self.state));
            });

        actions.extend(views::show_modals(ctx, &self.state));
        self.show_toasts(ctx, &mut actions);

        self.dispatch_actions(ctx, actions);

        #[cfg(feature = "screenshot-driver")]
        if let Some(driver) = &mut self.screenshot {
            driver.after_frame(ctx);
        }
    }
}

/// Primary top-bar CTA label reflecting Demo Mode, `skip_apply_confirm`, and compact header width.
pub(crate) const fn primary_apply_label(state: &AppState, compact: bool) -> &'static str {
    if matches!(state.connection, ConnectionMode::Demo) {
        if compact {
            "Simulate (Demo)"
        } else {
            "Simulate Apply"
        }
    } else if compact {
        "Apply"
    } else if state.skip_apply_confirm {
        "Apply Changes"
    } else {
        "Review & Apply"
    }
}

/// Primary top-bar CTA action: either open Review & Apply modal or flash directly when `skip_apply_confirm` is enabled.
pub(crate) const fn primary_apply_action(state: &AppState) -> UiAction {
    if state.skip_apply_confirm {
        UiAction::ApplyStagedChanges {
            verify_readback: state.verify_readback,
        }
    } else {
        UiAction::OpenApplyModal
    }
}

const fn nav_tab_icon(tab: NavTab) -> IconKind {
    match tab {
        NavTab::Profiles => IconKind::Profiles,
        NavTab::Layout => IconKind::Layout,
        NavTab::Lighting => IconKind::Lighting,
        NavTab::Wheel => IconKind::Wheel,
        NavTab::Probe => IconKind::Probe,
        NavTab::System => IconKind::System,
    }
}

fn hardware_status_pill(
    mode: ConnectionMode,
    firmware_info: Option<&FirmwareInfo>,
    diagnostics: Option<&HostDiagnostics>,
    live_fallback_error: bool,
    compact: bool,
) -> (String, BadgeTone) {
    match mode {
        ConnectionMode::Connecting => (
            if compact {
                "Sync...".to_owned()
            } else {
                "Connecting...".to_owned()
            },
            BadgeTone::Cyan,
        ),
        ConnectionMode::BootRomRecovery => (
            if compact {
                "BootROM".to_owned()
            } else {
                "BootROM Recovery · 0c45:7040".to_owned()
            },
            BadgeTone::Warn,
        ),
        ConnectionMode::Live => {
            if diagnostics.is_some_and(HostDiagnostics::needs_setup) {
                (
                    if compact {
                        "Attention".to_owned()
                    } else {
                        "Live · Attention".to_owned()
                    },
                    BadgeTone::Warn,
                )
            } else if let Some(fw) = firmware_info {
                (
                    if compact {
                        format!("v{}", fw.bcd_version)
                    } else {
                        format!("Connected · v{}", fw.bcd_version)
                    },
                    BadgeTone::Ok,
                )
            } else {
                (
                    if compact {
                        "Live".to_owned()
                    } else {
                        "Live · Ready".to_owned()
                    },
                    BadgeTone::Ok,
                )
            }
        }
        ConnectionMode::Demo => {
            let needs_attention = live_fallback_error || diagnostics.is_some_and(|d| !d.is_ready());
            if needs_attention {
                (
                    if compact {
                        "Attention".to_owned()
                    } else {
                        "Demo · Attention".to_owned()
                    },
                    BadgeTone::Warn,
                )
            } else {
                (
                    if compact {
                        "Demo".to_owned()
                    } else {
                        "Demo Mode".to_owned()
                    },
                    BadgeTone::Cyan,
                )
            }
        }
        ConnectionMode::Disconnected => (
            if compact {
                "Offline".to_owned()
            } else {
                "Disconnected".to_owned()
            },
            BadgeTone::Error,
        ),
    }
}

fn show_busy_progress_bar(ui: &mut Ui, time_secs: f64, busy: &BusyProgress) {
    let rect = ui.max_rect();
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
    );

    let frac = if busy.total == 0 {
        0.0_f32
    } else {
        (busy.step as f32 / busy.total as f32).clamp(0.0, 1.0)
    };

    // Thin animated progress track along the bottom edge of the strip
    let track_h = 3.0_f32;
    let track = egui::Rect::from_min_max(
        pos2(rect.left(), rect.bottom() - track_h),
        pos2(rect.right(), rect.bottom()),
    );
    ui.painter()
        .rect_filled(track, CornerRadius::ZERO, theme::BG_ELEVATED);

    if busy.step > 0 && busy.total > 0 {
        let fill_w = track.width() * frac;
        let fill_rect = egui::Rect::from_min_size(track.min, vec2(fill_w, track_h));
        ui.painter()
            .rect_filled(fill_rect, CornerRadius::ZERO, theme::ACCENT_CYAN);
    } else {
        // Indeterminate animated sweep bar
        let sweep_w = (track.width() * 0.24).max(60.0);
        let phase = ((time_secs * 0.85) % 1.0) as f32;
        let start_x = track.left() + phase * (track.width() + sweep_w) - sweep_w;
        let clamped_min = start_x.max(track.left());
        let clamped_max = (start_x + sweep_w).min(track.right());
        if clamped_max > clamped_min {
            let sweep_rect = egui::Rect::from_min_max(
                pos2(clamped_min, track.top()),
                pos2(clamped_max, track.bottom()),
            );
            ui.painter()
                .rect_filled(sweep_rect, CornerRadius::ZERO, theme::ACCENT_MAGENTA);
        }
    }

    ui.horizontal_centered(|ui| {
        ui.label(
            RichText::new(&busy.label)
                .font(theme::font_semibold(11.5))
                .color(theme::ACCENT_CYAN),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let counter = if busy.total > 0 {
                format!("{} / {}", busy.step, busy.total)
            } else {
                "Working...".to_owned()
            };
            ui.label(
                RichText::new(counter)
                    .font(theme::font_mono(11.0))
                    .color(theme::TEXT_SECONDARY),
            );
        });
    });
}

fn show_toast_card(ui: &mut Ui, toast: &Toast) -> bool {
    let (accent, icon) = match toast.tone {
        ToastTone::Info => (theme::ACCENT_CYAN, IconKind::Flash),
        ToastTone::Success => (theme::STATUS_OK, IconKind::Check),
        ToastTone::Warning => (theme::STATUS_WARN, IconKind::Warning),
        ToastTone::Error => (theme::STATUS_ERR, IconKind::Error),
    };

    let mut dismissed = false;
    let resp = Frame::NONE
        .fill(theme::BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, theme::with_alpha(accent, 150)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin {
            left: 14,
            right: 10,
            top: 8,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_min_width(260.0);
            ui.set_max_width(330.0);

            ui.horizontal(|ui| {
                theme::inline_icon(ui, icon, 16.0, accent);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new(&toast.title)
                            .font(theme::font_semibold(12.5))
                            .color(theme::TEXT_PRIMARY),
                    );
                    if let Some(detail) = &toast.detail {
                        ui.label(
                            RichText::new(detail)
                                .font(theme::font_regular(11.5))
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let close = ui.add(
                        egui::Button::new(
                            RichText::new("x")
                                .font(theme::font_mono(11.0))
                                .color(theme::TEXT_MUTED),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE)
                        .min_size(Vec2::splat(20.0)),
                    );
                    if close.clicked() {
                        dismissed = true;
                    }
                });
            });
        });

    // Paint crisp 3 px semantic left bar inside the toast card
    let card_rect = resp.response.rect;
    let bar = egui::Rect::from_min_max(
        pos2(card_rect.left() + 1.0, card_rect.top() + 3.0),
        pos2(card_rect.left() + 4.0, card_rect.bottom() - 3.0),
    );
    ui.painter().rect(
        bar,
        CornerRadius::same(2),
        accent,
        Stroke::NONE,
        StrokeKind::Inside,
    );

    dismissed
}

// ---------------------------------------------------------------------------
// Deterministic `--screenshot-dir` Capture Driver (9 PNG states)
// ---------------------------------------------------------------------------

#[cfg(feature = "screenshot-driver")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenshotStep {
    Profiles,
    Layout,
    Lighting,
    Wheel,
    Probe,
    System,
    ApplyModal,
    FirmwareModal,
    SetupModal,
}

#[cfg(feature = "screenshot-driver")]
impl ScreenshotStep {
    const ALL: [Self; 9] = [
        Self::Profiles,
        Self::Layout,
        Self::Lighting,
        Self::Wheel,
        Self::Probe,
        Self::System,
        Self::ApplyModal,
        Self::FirmwareModal,
        Self::SetupModal,
    ];

    const fn slug(self) -> &'static str {
        match self {
            Self::Profiles => NavTab::Profiles.slug(),
            Self::Layout => NavTab::Layout.slug(),
            Self::Lighting => NavTab::Lighting.slug(),
            Self::Wheel => NavTab::Wheel.slug(),
            Self::Probe => NavTab::Probe.slug(),
            Self::System => NavTab::System.slug(),
            Self::ApplyModal => "apply_modal",
            Self::FirmwareModal => "firmware_modal",
            Self::SetupModal => "setup_modal",
        }
    }

    fn apply_state(self, state: &mut AppState) {
        state.toasts.clear();
        state.busy = None;
        state.pending_restore_preview = None;
        state.skip_apply_confirm = false;
        state.show_apply_modal = false;
        state.show_setup_modal = false;
        state.show_license_modal = false;
        state.staged_firmware = None;
        state.firmware_preserve_config = true;
        state.firmware_restore_dir = None;
        state.firmware_flash = FirmwareFlashState::Idle;
        state.connection = ConnectionMode::Demo;
        state.connection_detail = Some("Offline Demo Mode".to_owned());
        state.firmware_info = Some(FirmwareInfo::demo_v1_82());

        match self {
            Self::Profiles => {
                state.reset_to_clean_demo();
                state.active_tab = NavTab::Profiles;
                state.active_layer = KeyLayer::Top;
            }
            Self::Layout => {
                state.reset_to_clean_demo();
                state.active_tab = NavTab::Layout;
                state.active_layer = KeyLayer::Top;
                state.selected_key_slot = KeySlot::new(17).ok();
            }
            Self::Lighting => {
                state.stage_screenshot_lighting();
                state.active_tab = NavTab::Lighting;
            }
            Self::Wheel => {
                state.reset_to_clean_demo();
                state.active_tab = NavTab::Wheel;
                state.selected_wheel_slot = WheelSlotIndex::default();
            }
            Self::Probe => {
                state.reset_to_clean_demo();
                state.active_tab = NavTab::Probe;
                state.probe_group = ProbeGroup::Numpad;
                state.probe_batch_index = 0;
            }
            Self::System => {
                state.reset_to_clean_demo();
                state.active_tab = NavTab::System;
            }
            Self::ApplyModal => {
                state.stage_screenshot_apply_modal();
                state.active_tab = NavTab::Layout;
                state.active_layer = KeyLayer::Top;
                state.show_apply_modal = true;
            }
            Self::FirmwareModal => {
                state.stage_screenshot_firmware_modal();
            }
            Self::SetupModal => {
                state.reset_to_clean_demo();
                state.active_tab = NavTab::Layout;
                state.show_setup_modal = true;
            }
        }
    }
}

#[cfg(feature = "screenshot-driver")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenshotPhase {
    Prepare,
    Settle(u8),
    WaitingForImage,
    Done,
}

#[cfg(feature = "screenshot-driver")]
struct ScreenshotDriver {
    dir: PathBuf,
    step_index: usize,
    phase: ScreenshotPhase,
}

#[cfg(feature = "screenshot-driver")]
impl ScreenshotDriver {
    const SETTLE_FRAMES: u8 = 3;

    const fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            step_index: 0,
            phase: ScreenshotPhase::Prepare,
        }
    }

    fn before_frame(&mut self, ctx: &egui::Context, state: &mut AppState) {
        match self.phase {
            ScreenshotPhase::Prepare => {
                if let Some(&step) = ScreenshotStep::ALL.get(self.step_index) {
                    step.apply_state(state);
                    self.phase = ScreenshotPhase::Settle(Self::SETTLE_FRAMES);
                    ctx.request_repaint();
                } else {
                    self.phase = ScreenshotPhase::Done;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            ScreenshotPhase::Settle(_) => {
                ctx.request_repaint();
            }
            ScreenshotPhase::WaitingForImage => {
                let captured = ctx.input(|i| {
                    i.events.iter().find_map(|ev| {
                        if let egui::Event::Screenshot { image, .. } = ev {
                            Some(std::sync::Arc::clone(image))
                        } else {
                            None
                        }
                    })
                });
                if let Some(image) = captured {
                    if let Some(&step) = ScreenshotStep::ALL.get(self.step_index) {
                        let out_path = self.dir.join(format!("{}.png", step.slug()));
                        if let Err(err) = save_color_image_png(&out_path, &image) {
                            eprintln!("screenshot save failed ({}): {err}", out_path.display());
                        }
                    }
                    self.step_index += 1;
                    if self.step_index < ScreenshotStep::ALL.len() {
                        self.phase = ScreenshotPhase::Prepare;
                    } else {
                        self.phase = ScreenshotPhase::Done;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                ctx.request_repaint();
            }
            ScreenshotPhase::Done => {}
        }
    }

    fn after_frame(&mut self, ctx: &egui::Context) {
        if let ScreenshotPhase::Settle(rem) = self.phase {
            if rem <= 1 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                self.phase = ScreenshotPhase::WaitingForImage;
            } else {
                self.phase = ScreenshotPhase::Settle(rem - 1);
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(feature = "screenshot-driver")]
fn save_color_image_png(path: &Path, image: &egui::ColorImage) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }

    let width = u32::try_from(image.size[0]).map_err(|err| err.to_string())?;
    let height = u32::try_from(image.size[1]).map_err(|err| err.to_string())?;

    let file = File::create(path).map_err(|err| err.to_string())?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);

    let mut png_writer = encoder.write_header().map_err(|err| err.to_string())?;
    let mut rgba = Vec::with_capacity(image.pixels.len() * 4);
    for px in &image.pixels {
        rgba.extend_from_slice(&px.to_srgba_unmultiplied());
    }
    png_writer
        .write_image_data(&rgba)
        .map_err(|err| err.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use c989m_core::{KeyBinding, KeySlot};

    use super::*;
    use crate::state::KeyLayer;

    #[test]
    fn primary_apply_cta_respects_demo_mode_and_skip_apply_confirm_setting() {
        let mut state = AppState::new_demo();
        assert!(!state.skip_apply_confirm);
        assert!(state.verify_readback);

        // Demo Mode uses honest Simulate labels
        assert_eq!(primary_apply_label(&state, false), "Simulate Apply");
        assert_eq!(primary_apply_label(&state, true), "Simulate (Demo)");
        assert!(matches!(
            primary_apply_action(&state),
            UiAction::OpenApplyModal
        ));

        // Live Mode uses Review & Apply / Apply Changes / Apply
        state.connection = ConnectionMode::Live;
        assert_eq!(primary_apply_label(&state, false), "Review & Apply");
        assert_eq!(primary_apply_label(&state, true), "Apply");

        // Stage a keymap edit so direct apply has real diff work
        let m1 = KeySlot::new(17).unwrap();
        let _ = state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: KeyBinding::Blank,
        });
        assert!(state.cached_diff.has_changes());

        // Enable skip_apply_confirm and flip verify_readback to ensure it propagates
        let _ = state.reduce(UiAction::SetSkipApplyConfirm(true));
        let _ = state.reduce(UiAction::SetVerifyReadback(false));
        assert_eq!(primary_apply_label(&state, false), "Apply Changes");
        assert_eq!(primary_apply_label(&state, true), "Apply");

        let action = primary_apply_action(&state);
        assert!(matches!(
            action,
            UiAction::ApplyStagedChanges {
                verify_readback: false
            }
        ));

        let effects = state.reduce(action);
        assert!(!state.show_apply_modal);
        assert!(state.is_busy());
        assert_eq!(effects.len(), 1);
        assert!(matches!(
            effects[0],
            AppEffect::Worker(WorkerCmd::ApplyDiff {
                verify_readback: false,
                ..
            })
        ));
    }

    #[test]
    fn demo_status_pill_goes_amber_on_unready_diagnostics_or_fallback_error() {
        use c989m_core::CheckStatus;

        let ready = HostDiagnostics {
            usb_mode: c989m_core::UsbPresence::Runtime8006,
            usb_present: CheckStatus::Ok,
            hidraw_access: CheckStatus::Ok,
            hid_bpf_patch: CheckStatus::Ok,
            hidraw_path: Some("/dev/hidraw0".to_owned()),
            checks: Vec::new(),
        };
        let bpf_warn = HostDiagnostics {
            hid_bpf_patch: CheckStatus::Warning,
            ..ready.clone()
        };

        let fw = FirmwareInfo::demo_v1_82();

        // Live runtime with firmware_info -> green Connected · v1.82
        assert_eq!(
            hardware_status_pill(ConnectionMode::Live, Some(&fw), Some(&ready), false, false),
            ("Connected · v1.82".to_owned(), BadgeTone::Ok)
        );
        // BootROM Recovery -> amber BootROM Recovery · 0c45:7040
        assert_eq!(
            hardware_status_pill(ConnectionMode::BootRomRecovery, None, None, false, false),
            ("BootROM Recovery · 0c45:7040".to_owned(), BadgeTone::Warn)
        );

        // Clean explicit Demo Mode with ready diagnostics -> cyan Demo Mode
        assert_eq!(
            hardware_status_pill(ConnectionMode::Demo, Some(&fw), Some(&ready), false, false),
            ("Demo Mode".to_owned(), BadgeTone::Cyan)
        );
        // Demo Mode with non-ready diagnostics -> amber Demo · Attention
        assert_eq!(
            hardware_status_pill(
                ConnectionMode::Demo,
                Some(&fw),
                Some(&bpf_warn),
                false,
                false
            ),
            ("Demo · Attention".to_owned(), BadgeTone::Warn)
        );
        // Demo Mode after a live-connect fallback error -> amber Demo · Attention even if diagnostics ready
        assert_eq!(
            hardware_status_pill(ConnectionMode::Demo, Some(&fw), Some(&ready), true, false),
            ("Demo · Attention".to_owned(), BadgeTone::Warn)
        );
    }

    #[cfg(feature = "screenshot-driver")]
    #[test]
    fn screenshot_step_always_forces_skip_apply_confirm_false_and_covers_all_9_frames() {
        assert_eq!(ScreenshotStep::ALL.len(), 9);
        let slugs: Vec<&str> = ScreenshotStep::ALL.iter().map(|s| s.slug()).collect();
        assert_eq!(
            slugs,
            vec![
                "profiles",
                "layout",
                "lighting",
                "wheel",
                "probe",
                "system",
                "apply_modal",
                "firmware_modal",
                "setup_modal",
            ]
        );

        let mut state = AppState::new_demo();
        state.skip_apply_confirm = true;
        ScreenshotStep::ApplyModal.apply_state(&mut state);
        assert!(!state.skip_apply_confirm);
        assert!(state.show_apply_modal);

        ScreenshotStep::FirmwareModal.apply_state(&mut state);
        assert!(!state.show_apply_modal);
        assert_eq!(state.active_tab, NavTab::System);
        assert!(matches!(
            state.firmware_flash,
            FirmwareFlashState::Confirming
        ));
        let staged = state.staged_firmware.as_ref().expect("staged firmware");
        assert!(staged.inspection.valid);
        assert_eq!(
            staged.inspection.bcd_version,
            Some(c989m_core::BcdVersion::V1_82)
        );
        assert_eq!(staged.inspection.halfword_checksum16, 0x7855);
        assert_eq!(
            staged.inspection.sha256,
            "f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d"
        );

        // Next frame (SetupModal) must cleanly clear FirmwareModal so modals never stack
        ScreenshotStep::SetupModal.apply_state(&mut state);
        assert!(!state.firmware_flash.is_modal_open());
        assert!(state.show_setup_modal);
    }
}
