//! Interactive 1u-scaled Cloud Nine C989M split ergonomic keyboard canvas.
//!
//! Renders all 115 physical switches (114 matrix-mapped switches + locked hardware Backlight key)
//! across 4 visual modes (`Overview`, `Layout`, `Lighting`, `Probe`) with layered 3D keycaps,
//! ambient LED bloom, auto-contrasting legends, click/drag painting, and rich hover tooltips.

use std::borrow::Cow;

use c989m_core::{
    KeyBinding, KeySlot, LED_SLOTS, LedSlot, LightMode, LightRecord, PhysicalKey, ProbeBatch,
    ProbeEntry, Rgb, codec, keymap, layout,
};
use egui::{
    Align2, Color32, CornerRadius, Frame, Id, Margin, Painter, Pos2, Rect, RichText, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::state::{AppState, KeyLayer, UiAction};
use crate::theme::{self, IconKind};
use crate::widgets::color_picker::hsv_to_rgb;

/// Visual and interaction mode for [`show_keyboard_canvas`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasMode {
    /// Profiles overview: live legends with subtle lighting accent; click selects key.
    Overview,
    /// Keymap editor: cyan selection ring, magenta staged-change dots, locked key styling.
    Layout,
    /// Lighting & per-key RGB painter: ambient bloom, auto-contrast legends, drag-paint/erase.
    Lighting,
    /// Matrix Probe preview: 6-color `PROBE_PALETTE` glow with `1..=6` badges and dimmed non-batch keys.
    Probe,
}

/// Pure linear projection mapping logical `1u` coordinates to screen pixels inside a stage rect.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CanvasProjection {
    /// Top-left screen origin of `(0.0u, 0.0u)`.
    pub origin: Pos2,
    /// Pixel size of one `1u` keycap pitch.
    pub unit: f32,
    /// Total pixel gap subtracted from each keycap's outer rect.
    pub key_gap: f32,
    /// Bounding rectangle enclosing the entire keyboard footprint.
    pub board_rect: Rect,
}

impl CanvasProjection {
    /// Compute a centered, aspect-preserving `1u` projection fitting `layout::layout_bounds()`
    /// inside `stage_rect` with comfortable desk-mat padding.
    pub(crate) fn fit(stage_rect: Rect) -> Self {
        let (bw, bh) = layout::layout_bounds();
        let pad_x = (stage_rect.width() * 0.025).clamp(6.0, 18.0);
        let pad_y = (stage_rect.height() * 0.05).clamp(6.0, 14.0);
        let avail_w = (stage_rect.width() - pad_x * 2.0).max(bw * 4.0);
        let avail_h = (stage_rect.height() - pad_y * 2.0).max(bh * 4.0);

        let unit = (avail_w / bw).min(avail_h / bh).max(4.0);
        let board_w = bw * unit;
        let board_h = bh * unit;
        let origin = pos2(
            stage_rect.center().x - board_w * 0.5,
            stage_rect.center().y - board_h * 0.5,
        );
        let key_gap = (unit * 0.08).clamp(1.2, 3.4);
        let board_rect = Rect::from_min_size(origin, vec2(board_w, board_h));

        Self {
            origin,
            unit,
            key_gap,
            board_rect,
        }
    }

    /// Project a logical `(x, y)` `1u` coordinate to screen space.
    pub(crate) fn point(&self, ux: f32, uy: f32) -> Pos2 {
        pos2(
            self.origin.x + ux * self.unit,
            self.origin.y + uy * self.unit,
        )
    }

    /// Project a [`PhysicalKey`] to its outer keycap pixel rectangle.
    pub(crate) fn key_rect(&self, key: &PhysicalKey) -> Rect {
        let half_gap = self.key_gap * 0.5;
        let min = pos2(
            self.origin.x + key.x * self.unit + half_gap,
            self.origin.y + key.y * self.unit + half_gap,
        );
        let size = vec2(
            (key.w * self.unit - self.key_gap).max(2.0),
            (key.h * self.unit - self.key_gap).max(2.0),
        );
        Rect::from_min_size(min, size)
    }
}

/// Persistent drag-painting state stored in `egui` context memory.
#[derive(Debug, Default, Clone, Copy)]
struct PaintStrokeState {
    active: bool,
    erasing: bool,
    undo_pushed: bool,
    last_slot: Option<u8>,
}

/// Precomputed active probe batch lookup mapping LED slot `0..144` -> `(1-based badge, color, color_name)`.
pub(crate) struct ProbeHighlightMap {
    slots: [Option<(u8, Rgb, &'static str)>; LED_SLOTS],
}

impl ProbeHighlightMap {
    /// Build an empty highlight map.
    pub(crate) const fn empty() -> Self {
        Self {
            slots: [None; LED_SLOTS],
        }
    }

    /// Build a lookup map from an active [`ProbeBatch`].
    pub(crate) fn from_batch(batch: &ProbeBatch) -> Self {
        let mut map = Self::empty();
        for (idx, entry) in batch.entries.iter().enumerate() {
            let slot_idx = entry.slot.as_usize();
            if slot_idx < LED_SLOTS {
                map.slots[slot_idx] = Some(((idx + 1) as u8, entry.color, entry.color_name));
            }
        }
        map
    }

    /// Look up the `(1..=6 badge, rgb, color_name)` for a physical slot if active in the batch.
    pub(crate) fn get(&self, slot: u8) -> Option<(u8, Rgb, &'static str)> {
        self.slots.get(usize::from(slot)).copied().flatten()
    }
}

/// Resolve the currently selected [`ProbeBatch`] for `state` without per-frame batch rebuilds.
pub(crate) fn active_probe_batch(state: &AppState) -> Option<ProbeBatch> {
    let batches = state.probe_batches();
    batches
        .get(state.probe_batch_index)
        .or_else(|| batches.first())
        .cloned()
}

/// Style for the staged-diff indicator dot in a keycap's top-right corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StagedDot {
    None,
    /// Prominent magenta dot + subtle halo (Layout / Overview keymap edits).
    Full,
    /// Subtle 2px magenta dot without outer halo (Lighting bulk per-key paints).
    Subtle,
}

/// Visual parameters computed per keycap before painting.
struct KeyVisual {
    bloom: Option<(Color32, u8)>,
    skirt_fill: Color32,
    face_fill: Color32,
    border: Stroke,
    legend_color: Color32,
    sub_color: Color32,
    primary_text: Option<std::borrow::Cow<'static, str>>,
    secondary_text: Option<std::borrow::Cow<'static, str>>,
    use_sun_icon: bool,
    selected_ring: bool,
    staged_dot: StagedDot,
    remapped_bar: Option<Color32>,
    locked_badge: bool,
    probe_badge: Option<(u8, Color32)>,
}

/// Render the interactive split ergonomic Cloud Nine C989M keyboard canvas.
pub fn show_keyboard_canvas(ui: &mut Ui, state: &AppState, mode: CanvasMode) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let (bw, bh) = layout::layout_bounds();
    let avail_w = ui.available_width().max(320.0);
    let inner_w = (avail_w - 18.0).max(304.0);
    let target_unit = ((inner_w - 28.0) / bw).clamp(16.0, 44.0);
    let stage_h = (target_unit * bh + 28.0).clamp(140.0, 308.0);

    let active_rec = state.active_light_record();
    let probe_batch = if mode == CanvasMode::Probe {
        active_probe_batch(state)
    } else {
        None
    };
    let probe_map = probe_batch
        .as_ref()
        .map_or_else(ProbeHighlightMap::empty, ProbeHighlightMap::from_batch);

    Frame::NONE
        .fill(Color32::from_rgb(0x0E, 0x11, 0x17))
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            let (stage_rect, stage_resp) =
                ui.allocate_exact_size(vec2(inner_w, stage_h), Sense::click_and_drag());
            let proj = CanvasProjection::fit(stage_rect);

            // Handle hover hit-testing and click / drag-paint interactions (layer-aware).
            let hover_pos = ui.input(|i| i.pointer.hover_pos());
            let hovered_key = if ui.rect_contains_pointer(stage_rect)
                && !state.show_apply_modal
                && !state.show_setup_modal
            {
                hover_pos.and_then(|p| hit_test_key(&proj, p))
            } else {
                None
            };

            handle_canvas_interaction(
                ui,
                stage_rect,
                &stage_resp,
                &proj,
                state,
                mode,
                active_rec,
                &mut actions,
            );

            if ui.is_rect_visible(stage_rect) {
                let painter = ui.painter();
                paint_chassis_backdrop(painter, &proj, state, mode, active_rec);

                for key in layout::physical_keys() {
                    let key_rect = proj.key_rect(key);
                    let is_hovered = hovered_key.is_some_and(|hk| hk.id == key.id);
                    let vis =
                        compute_key_visual(key, state, mode, active_rec, &probe_map, is_hovered);
                    paint_keycap(painter, key_rect, proj.unit, &vis);
                }
            }

            // Rich contextual tooltip on hovered key.
            if let Some(key) = hovered_key {
                let probe_entry = probe_batch.as_ref().and_then(|b| {
                    key.slot
                        .and_then(|s| b.entries.iter().find(|e| e.slot.get() == s))
                });
                let _ = stage_resp.on_hover_ui_at_pointer(|ui| {
                    render_key_tooltip(ui, key, state, mode, active_rec, probe_entry);
                });
            }
        });

    actions
}

fn hit_test_key(proj: &CanvasProjection, pos: Pos2) -> Option<&'static PhysicalKey> {
    layout::physical_keys()
        .iter()
        .find(|key| proj.key_rect(key).contains(pos))
}

#[allow(clippy::too_many_arguments)]
fn handle_canvas_interaction(
    ui: &Ui,
    stage_rect: Rect,
    stage_resp: &egui::Response,
    proj: &CanvasProjection,
    state: &AppState,
    mode: CanvasMode,
    active_rec: LightRecord,
    actions: &mut Vec<UiAction>,
) {
    let stroke_id = Id::new("c989m_keyboard_paint_stroke_v1");

    match mode {
        CanvasMode::Overview | CanvasMode::Layout => {
            // Clear any leftover lighting paint stroke when switching modes.
            ui.ctx()
                .data_mut(|d| d.insert_temp(stroke_id, PaintStrokeState::default()));

            if stage_resp.clicked()
                && let Some(pos) = stage_resp.interact_pointer_pos()
                && let Some(key) = hit_test_key(proj, pos)
            {
                if let Some(slot_raw) = key.slot
                    && let Ok(slot) = KeySlot::new(slot_raw)
                {
                    actions.push(UiAction::SelectKeySlot(Some(slot)));
                } else {
                    // Hardware-only key (e.g. Backlight): clear selection so previous key cannot be overwritten.
                    actions.push(UiAction::SelectKeySlot(None));
                }
            }
        }
        CanvasMode::Lighting => handle_lighting_canvas_interaction(
            ui, stroke_id, stage_rect, stage_resp, proj, state, active_rec, actions,
        ),
        CanvasMode::Probe => {
            ui.ctx()
                .data_mut(|d| d.insert_temp(stroke_id, PaintStrokeState::default()));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_lighting_canvas_interaction(
    ui: &Ui,
    stroke_id: Id,
    stage_rect: Rect,
    stage_resp: &egui::Response,
    proj: &CanvasProjection,
    state: &AppState,
    active_rec: LightRecord,
    actions: &mut Vec<UiAction>,
) {
    if active_rec.mode != LightMode::UserDefine
        || state.is_busy()
        || state.show_apply_modal
        || state.show_setup_modal
    {
        ui.ctx()
            .data_mut(|d| d.insert_temp(stroke_id, PaintStrokeState::default()));
        return;
    }

    let pointer_over_stage = ui.rect_contains_pointer(stage_rect);
    let stage_interacted = stage_resp.is_pointer_button_down_on() || stage_resp.dragged();

    let (
        primary_pressed,
        secondary_pressed,
        middle_pressed,
        alt_down,
        primary_down,
        secondary_down,
        pointer_pos,
    ) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.secondary_pressed(),
            i.pointer.button_pressed(egui::PointerButton::Middle),
            i.modifiers.alt,
            i.pointer.primary_down(),
            i.pointer.secondary_down(),
            i.pointer.interact_pos(),
        )
    });

    // Alt+Click or Middle-Click eyedropper: sample key's current LED RGB into brush_rgb.
    let eyedropper_triggered =
        (middle_pressed || (alt_down && primary_pressed)) && pointer_over_stage;
    if eyedropper_triggered
        && let Some(pos) = pointer_pos
        && stage_rect.contains(pos)
        && let Some(key) = hit_test_key(proj, pos)
        && let Some(slot_raw) = key.slot
        && let Ok(led_slot) = LedSlot::new(slot_raw)
    {
        let sampled = codec::read_per_key_led(state.working.lighting(), led_slot);
        actions.push(UiAction::SetBrushColor(sampled));
        ui.ctx()
            .data_mut(|d| d.insert_temp(stroke_id, PaintStrokeState::default()));
        return;
    }

    let mut stroke = if ((primary_pressed && !alt_down) || secondary_pressed)
        && pointer_over_stage
        && stage_interacted
        && pointer_pos.is_some_and(|p| stage_rect.contains(p))
    {
        PaintStrokeState {
            active: true,
            erasing: secondary_pressed && !primary_pressed,
            undo_pushed: false,
            last_slot: None,
        }
    } else {
        ui.ctx()
            .data_mut(|d| d.get_temp::<PaintStrokeState>(stroke_id))
            .unwrap_or_default()
    };

    let button_still_held = (primary_down && !stroke.erasing)
        || (secondary_down && stroke.erasing)
        || primary_pressed
        || secondary_pressed;

    if stroke.active
        && button_still_held
        && pointer_over_stage
        && stage_interacted
        && let Some(pos) = pointer_pos
        && let Some(key) = hit_test_key(proj, pos)
        && let Some(slot_raw) = key.slot
        && let Ok(led_slot) = LedSlot::new(slot_raw)
        && stroke.last_slot != Some(slot_raw)
    {
        if !stroke.undo_pushed {
            actions.push(UiAction::BeginPaintStroke);
            stroke.undo_pushed = true;
        }
        let color = if stroke.erasing {
            Rgb::OFF
        } else {
            state.brush_rgb
        };
        actions.push(UiAction::PaintKeyLed {
            slot: led_slot,
            color,
        });
        stroke.last_slot = Some(slot_raw);
    }

    if !primary_down && !secondary_down {
        stroke = PaintStrokeState::default();
    }

    ui.ctx().data_mut(|d| d.insert_temp(stroke_id, stroke));
}

fn paint_chassis_backdrop(
    painter: &Painter,
    proj: &CanvasProjection,
    state: &AppState,
    mode: CanvasMode,
    active_rec: LightRecord,
) {
    let chassis = proj.board_rect.expand2(vec2(10.0, 8.0));

    // Recessed matte keyboard housing plate.
    painter.rect(
        chassis,
        CornerRadius::same(10),
        Color32::from_rgb(0x14, 0x18, 0x21),
        Stroke::new(1.0_f32, Color32::from_rgb(0x24, 0x2C, 0x3C)),
        StrokeKind::Inside,
    );

    // Subtle accent hairline across the top chassis lip indicating active context.
    let accent = match mode {
        CanvasMode::Layout => match state.active_layer {
            KeyLayer::Top => theme::ACCENT_CYAN,
            KeyLayer::Fn => theme::ACCENT_MAGENTA,
        },
        CanvasMode::Lighting => {
            if active_rec.mode == LightMode::UserDefine {
                theme::rgb_to_color32(state.brush_rgb)
            } else {
                theme::rgb_to_color32(active_rec.color)
            }
        }
        CanvasMode::Probe | CanvasMode::Overview => theme::ACCENT_CYAN,
    };
    let hairline = Rect::from_min_size(
        pos2(chassis.left() + 18.0, chassis.top() + 1.0),
        vec2((chassis.width() - 36.0).max(20.0), 1.5),
    );
    painter.rect_filled(
        hairline,
        CornerRadius::same(1),
        theme::with_alpha(accent, 110),
    );

    // Subtle recessed 1.0u ergonomic central split seam between MainLeft and MainRight.
    let split_pts = [
        proj.point(10.1, 0.05),
        proj.point(10.1, 1.75),
        proj.point(9.6, 2.75),
        proj.point(9.85, 3.75),
        proj.point(10.35, 4.75),
        proj.point(10.1, 5.75),
        proj.point(10.1, 6.20),
    ];
    painter.add(Shape::line(
        split_pts.to_vec(),
        Stroke::new(5.0_f32, Color32::from_rgb(0x0D, 0x10, 0x16)),
    ));
    painter.add(Shape::line(
        split_pts.to_vec(),
        Stroke::new(1.2_f32, theme::with_alpha(theme::BORDER_STRONG, 140)),
    ));

    // Subtle engraved hardware plate badge in the open top-left corner above LeftMacro (0..2u, 0..1u).
    let badge_rect = Rect::from_min_max(proj.point(0.08, 0.12), proj.point(1.94, 0.92));
    if badge_rect.width() >= 34.0 && badge_rect.height() >= 18.0 {
        painter.rect(
            badge_rect,
            CornerRadius::same(5),
            Color32::from_rgb(0x10, 0x14, 0x1C),
            Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
            StrokeKind::Inside,
        );
        let brand_size = (proj.unit * 0.25).clamp(7.5, 10.5);
        painter.text(
            pos2(
                badge_rect.center().x,
                badge_rect.center().y - brand_size * 0.45,
            ),
            Align2::CENTER_CENTER,
            "C989M",
            theme::font_semibold(brand_size),
            theme::TEXT_SECONDARY,
        );
        let sub_tag = match mode {
            CanvasMode::Layout => match state.active_layer {
                KeyLayer::Top => "TOP",
                KeyLayer::Fn => "FN",
            },
            CanvasMode::Lighting => {
                if active_rec.mode == LightMode::UserDefine {
                    "RGB"
                } else {
                    "FX"
                }
            }
            CanvasMode::Probe => "TEST",
            CanvasMode::Overview => "ERGO",
        };
        painter.text(
            pos2(
                badge_rect.center().x,
                badge_rect.center().y + brand_size * 0.62,
            ),
            Align2::CENTER_CENTER,
            sub_tag,
            theme::font_mono((brand_size * 0.78).clamp(6.5, 8.5)),
            accent,
        );
    }
}

/// Linearly interpolate two opaque colors (`t ∈ [0.0, 1.0]`).
pub(crate) fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |ca: u8, cb: u8| -> u8 {
        (f32::from(ca) + (f32::from(cb) - f32::from(ca)) * t).round() as u8
    };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Compute the preview RGB color for a key in global (non-`UserDefine`) lighting modes.
fn global_mode_preview_rgb(key: &PhysicalKey, rec: LightRecord) -> Rgb {
    let bri = f32::from(rec.brightness.get()) / 6.0;
    if bri <= 0.01 {
        return Rgb::OFF;
    }

    let (bw, bh) = layout::layout_bounds();
    let nx = ((key.x + key.w * 0.5) / bw).clamp(0.0, 1.0);
    let ny = ((key.y + key.h * 0.5) / bh).clamp(0.0, 1.0);

    let is_spectrum = rec.rainbow || matches!(rec.mode, LightMode::Colorful | LightMode::Spectrum);
    let base_rgb = if is_spectrum {
        let hue = (nx * 320.0 + ny * 40.0).rem_euclid(360.0);
        hsv_to_rgb(hue, 0.92, 1.0)
    } else {
        rec.color
    };

    // Subtle spatial shading for animated modes so they feel distinct from flat Static.
    let wave = match rec.mode {
        LightMode::Static | LightMode::UserDefine => 1.0,
        LightMode::Breath | LightMode::Sine => {
            0.72 + 0.28 * (nx * std::f32::consts::TAU).cos().abs()
        }
        LightMode::Volcano | LightMode::Explode | LightMode::Ripples => {
            let dist = ((nx - 0.5).hypot(ny - 0.5) * 1.4).min(1.0);
            1.0 - dist * 0.35
        }
        LightMode::Colorful
        | LightMode::Falling
        | LightMode::Glittering
        | LightMode::Spectrum
        | LightMode::Scrolling
        | LightMode::Rolling
        | LightMode::Pinwheel
        | LightMode::Launch
        | LightMode::Flowing
        | LightMode::Tilt
        | LightMode::Shuttle
        | LightMode::SingleOn
        | LightMode::SingleOff => 0.78 + 0.22 * (1.0 - (nx - 0.5).abs()),
    };

    let scale = (0.32 + 0.68 * bri) * wave;
    Rgb::new(
        (f32::from(base_rgb.r) * scale).round().min(255.0) as u8,
        (f32::from(base_rgb.g) * scale).round().min(255.0) as u8,
        (f32::from(base_rgb.b) * scale).round().min(255.0) as u8,
    )
}

/// Format physical key primary + optional secondary legend without heap allocation.
fn physical_legend(key: &PhysicalKey) -> (Option<&'static str>, Option<&'static str>, bool) {
    if key.id == "BACKLIGHT" {
        return (None, None, true);
    }
    match key.id {
        "LSPACE" => (Some("L Space"), None, false),
        "RSPACE" => (Some("R Space"), None, false),
        "LFN" => (Some("LFn"), None, false),
        "RFN" => (Some("RFn"), None, false),
        "SELECT_ALL" => (Some("Sel"), Some("All"), false),
        _ => {
            let shifted_sub = key.sublabel.filter(|sub| sub.len() == 1);
            (Some(key.label), shifted_sub, false)
        }
    }
}

fn key_led_rgb(table: &[u8; 1152], key: &PhysicalKey) -> Option<Rgb> {
    let slot = key.slot.and_then(|s| LedSlot::new(s).ok())?;
    Some(codec::read_per_key_led(table, slot))
}

fn key_keymap_binding(table: &[u8; 640], key: &PhysicalKey) -> Option<KeyBinding> {
    let slot = key.slot.and_then(|s| KeySlot::new(s).ok())?;
    Some(codec::read_key_binding(table, slot))
}

fn compute_key_visual(
    key: &PhysicalKey,
    state: &AppState,
    mode: CanvasMode,
    active_rec: LightRecord,
    probe_map: &ProbeHighlightMap,
    is_hovered: bool,
) -> KeyVisual {
    let (phys_primary, phys_sub, use_sun_icon) = physical_legend(key);

    match mode {
        CanvasMode::Overview => compute_overview_visual(
            key,
            state,
            active_rec,
            is_hovered,
            phys_primary,
            phys_sub,
            use_sun_icon,
        ),
        CanvasMode::Layout => {
            compute_layout_visual(key, state, is_hovered, phys_primary, phys_sub, use_sun_icon)
        }
        CanvasMode::Lighting => compute_lighting_visual(
            key,
            state,
            active_rec,
            is_hovered,
            phys_primary,
            phys_sub,
            use_sun_icon,
        ),
        CanvasMode::Probe => compute_probe_visual(
            key,
            probe_map,
            is_hovered,
            phys_primary,
            phys_sub,
            use_sun_icon,
        ),
    }
}

fn compute_overview_visual(
    key: &PhysicalKey,
    state: &AppState,
    active_rec: LightRecord,
    is_hovered: bool,
    phys_primary: Option<&'static str>,
    phys_sub: Option<&'static str>,
    use_sun_icon: bool,
) -> KeyVisual {
    let working_binding = key_keymap_binding(state.active_layer_table(), key);
    let snapshot_binding = key_keymap_binding(state.snapshot_layer_table(), key);
    let working_led = key_led_rgb(state.working.lighting(), key);
    let snapshot_led = key_led_rgb(state.snapshot.lighting(), key);

    let staged_diff = working_binding != snapshot_binding
        || (active_rec.mode == LightMode::UserDefine && working_led != snapshot_led);

    let preview_rgb = if active_rec.mode == LightMode::UserDefine {
        working_led.unwrap_or(Rgb::OFF)
    } else {
        global_mode_preview_rgb(key, active_rec)
    };

    let (bloom, face_fill, skirt_fill) = if preview_rgb == Rgb::OFF {
        (None, theme::KEYCAP_FACE, theme::KEYCAP_BASE)
    } else {
        let led_col = theme::rgb_to_color32(preview_rgb);
        (
            None,
            lerp_color(theme::KEYCAP_FACE, led_col, 0.08),
            lerp_color(theme::KEYCAP_BASE, led_col, 0.10),
        )
    };

    let layer_accent = match state.active_layer {
        KeyLayer::Top => theme::ACCENT_CYAN,
        KeyLayer::Fn => theme::ACCENT_MAGENTA,
    };

    let phys_primary = phys_primary.map(std::borrow::Cow::Borrowed);
    let phys_sub = phys_sub.map(std::borrow::Cow::Borrowed);
    let (primary_text, secondary_text, legend_color, remapped_bar) = if key.locked {
        (phys_primary, phys_sub, theme::TEXT_PRIMARY, None)
    } else {
        match working_binding {
            None | Some(KeyBinding::Default) => (phys_primary, phys_sub, theme::TEXT_PRIMARY, None),
            Some(KeyBinding::Blank) => (
                phys_primary,
                Some(std::borrow::Cow::Borrowed("—")),
                theme::TEXT_MUTED,
                None,
            ),
            Some(
                binding @ (KeyBinding::Key { .. }
                | KeyBinding::Mouse(_)
                | KeyBinding::Consumer(_)
                | KeyBinding::HostTrigger(_)
                | KeyBinding::Raw(_)),
            ) => (
                Some(std::borrow::Cow::Owned(binding.short_label())),
                Some(std::borrow::Cow::Borrowed(key.label)),
                layer_accent,
                Some(layer_accent),
            ),
        }
    };

    let border_col = if is_hovered && !key.locked {
        theme::BORDER_STRONG
    } else {
        theme::BORDER_SUBTLE
    };

    KeyVisual {
        bloom,
        skirt_fill,
        face_fill: if is_hovered && !key.locked {
            lerp_color(face_fill, Color32::WHITE, 0.08)
        } else {
            face_fill
        },
        border: Stroke::new(1.0_f32, border_col),
        legend_color,
        sub_color: theme::TEXT_MUTED,
        primary_text,
        secondary_text,
        use_sun_icon,
        selected_ring: false,
        staged_dot: if staged_diff {
            StagedDot::Full
        } else {
            StagedDot::None
        },
        remapped_bar,
        locked_badge: key.locked,
        probe_badge: None,
    }
}

fn compute_layout_visual(
    key: &PhysicalKey,
    state: &AppState,
    is_hovered: bool,
    phys_primary: Option<&'static str>,
    phys_sub: Option<&'static str>,
    use_sun_icon: bool,
) -> KeyVisual {
    let (phys_primary, phys_sub) = (phys_primary.map(Cow::Borrowed), phys_sub.map(Cow::Borrowed));
    let working_binding = key_keymap_binding(state.active_layer_table(), key);
    let snapshot_binding = key_keymap_binding(state.snapshot_layer_table(), key);
    let staged_diff = !key.locked && working_binding != snapshot_binding;
    let selected = key
        .slot
        .is_some_and(|s| state.selected_key_slot.is_some_and(|sel| sel.get() == s));

    if key.locked {
        let face_fill = if is_hovered || selected {
            Color32::from_rgb(0x46, 0x2A, 0x33)
        } else {
            theme::KEYCAP_LOCKED
        };
        let border_w = if selected { 1.6_f32 } else { 1.2_f32 };
        return KeyVisual {
            bloom: None,
            skirt_fill: Color32::from_rgb(0x2B, 0x19, 0x20),
            face_fill,
            border: Stroke::new(border_w, theme::KEYCAP_LOCKED_BORDER),
            legend_color: Color32::from_rgb(0xFD, 0xA4, 0xAF),
            sub_color: Color32::from_rgb(0xFB, 0x71, 0x85),
            primary_text: phys_primary,
            secondary_text: phys_sub,
            use_sun_icon,
            selected_ring: selected,
            staged_dot: StagedDot::None,
            remapped_bar: None,
            locked_badge: true,
            probe_badge: None,
        };
    }

    let layer_accent = match state.active_layer {
        KeyLayer::Top => theme::ACCENT_CYAN,
        KeyLayer::Fn => theme::ACCENT_MAGENTA,
    };

    let (primary_text, secondary_text, legend_color, base_face, remapped_bar) =
        match working_binding {
            None | Some(KeyBinding::Default) => (
                phys_primary,
                phys_sub,
                theme::TEXT_PRIMARY,
                theme::KEYCAP_FACE,
                None,
            ),
            Some(KeyBinding::Blank) => (
                phys_primary,
                Some(std::borrow::Cow::Borrowed("OFF")),
                theme::TEXT_MUTED,
                Color32::from_rgb(0x23, 0x29, 0x36),
                None,
            ),
            Some(
                binding @ (KeyBinding::Key { .. }
                | KeyBinding::Mouse(_)
                | KeyBinding::Consumer(_)
                | KeyBinding::HostTrigger(_)
                | KeyBinding::Raw(_)),
            ) => (
                Some(std::borrow::Cow::Owned(binding.short_label())),
                Some(std::borrow::Cow::Borrowed(key.label)),
                layer_accent,
                lerp_color(theme::KEYCAP_FACE, layer_accent, 0.14),
                Some(layer_accent),
            ),
        };

    let face_fill = if selected {
        lerp_color(base_face, theme::ACCENT_CYAN, 0.16)
    } else if is_hovered {
        lerp_color(base_face, Color32::WHITE, 0.08)
    } else {
        base_face
    };

    let border = if selected {
        Stroke::new(1.5_f32, theme::ACCENT_CYAN)
    } else if is_hovered {
        Stroke::new(1.2_f32, theme::BORDER_STRONG)
    } else {
        Stroke::new(1.0_f32, theme::BORDER_SUBTLE)
    };

    KeyVisual {
        bloom: None,
        skirt_fill: theme::KEYCAP_BASE,
        face_fill,
        border,
        legend_color,
        sub_color: theme::TEXT_MUTED,
        primary_text,
        secondary_text,
        use_sun_icon,
        selected_ring: selected,
        staged_dot: if staged_diff {
            StagedDot::Full
        } else {
            StagedDot::None
        },
        remapped_bar,
        locked_badge: false,
        probe_badge: None,
    }
}

fn compute_lighting_visual(
    key: &PhysicalKey,
    state: &AppState,
    active_rec: LightRecord,
    is_hovered: bool,
    phys_primary: Option<&'static str>,
    phys_sub: Option<&'static str>,
    use_sun_icon: bool,
) -> KeyVisual {
    let phys_primary = phys_primary.map(std::borrow::Cow::Borrowed);
    let phys_sub = phys_sub.map(std::borrow::Cow::Borrowed);
    let is_user_define = active_rec.mode == LightMode::UserDefine;
    let working_led = key_led_rgb(state.working.lighting(), key);
    let snapshot_led = key_led_rgb(state.snapshot.lighting(), key);
    let staged_diff = is_user_define && working_led != snapshot_led;

    let display_rgb = if is_user_define {
        let raw = working_led.unwrap_or(Rgb::OFF);
        if active_rec.brightness.get() == 0 {
            Rgb::OFF
        } else {
            raw
        }
    } else {
        global_mode_preview_rgb(key, active_rec)
    };

    let is_lit = display_rgb != Rgb::OFF;
    let led_col = theme::rgb_to_color32(display_rgb);

    let (bloom, skirt_fill, face_fill, legend_color, sub_color) = if is_lit {
        let bri_factor =
            (0.55 + 0.45 * (f32::from(active_rec.brightness.get()) / 6.0)).clamp(0.45, 1.0);
        let face = lerp_color(theme::KEYCAP_FACE, led_col, 0.80 * bri_factor);
        let skirt = lerp_color(theme::KEYCAP_BASE, led_col, 0.42 * bri_factor);
        let fg = theme::contrast_text_for(face);
        let sub_fg = theme::with_alpha(fg, 175);
        (Some((led_col, 72)), skirt, face, fg, sub_fg)
    } else {
        let unlit_face = Color32::from_rgb(0x1E, 0x24, 0x30);
        let unlit_skirt = Color32::from_rgb(0x16, 0x1B, 0x24);
        (
            None,
            unlit_skirt,
            unlit_face,
            theme::TEXT_MUTED,
            theme::with_alpha(theme::TEXT_MUTED, 140),
        )
    };

    let final_face = if is_hovered && is_user_define && key.slot.is_some() {
        lerp_color(face_fill, theme::rgb_to_color32(state.brush_rgb), 0.25)
    } else if is_hovered {
        lerp_color(face_fill, Color32::WHITE, 0.08)
    } else {
        face_fill
    };

    let border = if is_hovered && is_user_define && key.slot.is_some() {
        Stroke::new(1.5_f32, theme::ACCENT_CYAN)
    } else if is_lit {
        Stroke::new(1.0_f32, theme::with_alpha(led_col, 165))
    } else {
        Stroke::new(1.0_f32, theme::BORDER_SUBTLE)
    };

    KeyVisual {
        bloom,
        skirt_fill,
        face_fill: final_face,
        border,
        legend_color: if is_lit {
            theme::contrast_text_for(final_face)
        } else {
            legend_color
        },
        sub_color,
        primary_text: phys_primary,
        secondary_text: phys_sub,
        use_sun_icon,
        selected_ring: false,
        staged_dot: if staged_diff {
            StagedDot::Subtle
        } else {
            StagedDot::None
        },
        remapped_bar: None,
        locked_badge: false,
        probe_badge: None,
    }
}

fn compute_probe_visual(
    key: &PhysicalKey,
    probe_map: &ProbeHighlightMap,
    is_hovered: bool,
    phys_primary: Option<&'static str>,
    phys_sub: Option<&'static str>,
    use_sun_icon: bool,
) -> KeyVisual {
    let phys_primary = phys_primary.map(std::borrow::Cow::Borrowed);
    let phys_sub = phys_sub.map(std::borrow::Cow::Borrowed);
    if let Some((badge_num, rgb, _)) = key.slot.and_then(|s| probe_map.get(s)) {
        let led_col = theme::rgb_to_color32(rgb);
        let face_fill = lerp_color(theme::KEYCAP_FACE, led_col, 0.86);
        let skirt_fill = lerp_color(theme::KEYCAP_BASE, led_col, 0.50);
        let fg = theme::contrast_text_for(face_fill);

        return KeyVisual {
            bloom: Some((led_col, 105)),
            skirt_fill,
            face_fill,
            border: Stroke::new(1.6_f32, led_col),
            legend_color: fg,
            sub_color: theme::with_alpha(fg, 175),
            primary_text: phys_primary,
            secondary_text: phys_sub,
            use_sun_icon,
            selected_ring: false,
            staged_dot: StagedDot::None,
            remapped_bar: None,
            locked_badge: false,
            probe_badge: Some((badge_num, led_col)),
        };
    }

    // Dim non-batch keys so the 6 active probe targets stand out unmistakably.
    let face_fill = if is_hovered {
        Color32::from_rgb(0x24, 0x2B, 0x38)
    } else {
        Color32::from_rgb(0x1B, 0x20, 0x2B)
    };
    KeyVisual {
        bloom: None,
        skirt_fill: Color32::from_rgb(0x14, 0x18, 0x20),
        face_fill,
        border: Stroke::new(
            1.0_f32,
            if is_hovered {
                theme::BORDER_STRONG
            } else {
                Color32::from_rgb(0x23, 0x2A, 0x36)
            },
        ),
        legend_color: theme::with_alpha(theme::TEXT_MUTED, 155),
        sub_color: theme::with_alpha(theme::TEXT_MUTED, 100),
        primary_text: phys_primary,
        secondary_text: phys_sub,
        use_sun_icon,
        selected_ring: false,
        staged_dot: StagedDot::None,
        remapped_bar: None,
        locked_badge: false,
        probe_badge: None,
    }
}

fn paint_keycap(painter: &Painter, rect: Rect, unit: f32, vis: &KeyVisual) {
    let outer_r = (unit * 0.14).clamp(3.0, 6.0) as u8;
    let face_r = outer_r.saturating_sub(1).max(2);

    // Layer 0: Ambient outer LED bloom halo.
    if let Some((glow_col, alpha)) = vis.bloom {
        painter.rect_filled(
            rect.expand(3.5),
            CornerRadius::same(outer_r.saturating_add(3)),
            theme::with_alpha(glow_col, alpha / 2),
        );
        painter.rect_filled(
            rect.expand(1.5),
            CornerRadius::same(outer_r.saturating_add(1)),
            theme::with_alpha(glow_col, alpha),
        );
    }

    // Layer 1: Subtle dark drop shadow (+1.5px Y).
    painter.rect_filled(
        rect.translate(vec2(0.0, 1.5)),
        CornerRadius::same(outer_r),
        Color32::from_black_alpha(120),
    );

    // Layer 2: Keycap lower bevel / skirt.
    painter.rect(
        rect,
        CornerRadius::same(outer_r),
        vis.skirt_fill,
        vis.border,
        StrokeKind::Inside,
    );

    // Layer 3: Tactile inset top face (2.5px X, 2px top / 4px bottom scaled with unit).
    let scale = (unit / 38.0).clamp(0.65, 1.15);
    let dx = 2.5 * scale;
    let dt = 2.0 * scale;
    let db = 4.0 * scale;
    let face_rect = Rect::from_min_max(
        pos2(rect.left() + dx, rect.top() + dt),
        pos2(rect.right() - dx, rect.bottom() - db),
    );

    if face_rect.width() > 2.0 && face_rect.height() > 2.0 {
        painter.rect_filled(face_rect, CornerRadius::same(face_r), vis.face_fill);

        // Subtle sculpted top-edge specular sheen.
        painter.line_segment(
            [
                pos2(face_rect.left() + 3.0, face_rect.top() + 0.5),
                pos2(face_rect.right() - 3.0, face_rect.top() + 0.5),
            ],
            Stroke::new(1.0_f32, Color32::from_white_alpha(20)),
        );

        // Custom remap bottom accent bar.
        if let Some(bar_col) = vis.remapped_bar {
            let bar = Rect::from_min_size(
                pos2(face_rect.left() + 4.0, face_rect.bottom() - 2.2),
                vec2((face_rect.width() - 8.0).max(4.0), 1.8),
            );
            painter.rect_filled(bar, CornerRadius::same(1), theme::with_alpha(bar_col, 210));
        }

        // Layer 4: Legend or geometric sun icon.
        if vis.use_sun_icon {
            let icon_s = (face_rect.width().min(face_rect.height()) * 0.58).clamp(9.0, 18.0);
            let icon_rect = Rect::from_center_size(face_rect.center(), Vec2::splat(icon_s));
            theme::paint_icon(painter, icon_rect, IconKind::Lighting, vis.legend_color);
        } else if let Some(ref text) = vis.primary_text {
            paint_key_legend(
                painter,
                face_rect,
                unit,
                text,
                vis.secondary_text.as_deref(),
                vis.legend_color,
                vis.sub_color,
                vis.probe_badge.is_some(),
            );
        }
    }

    paint_keycap_overlays(painter, rect, unit, outer_r, vis);
}

fn paint_keycap_overlays(painter: &Painter, rect: Rect, unit: f32, outer_r: u8, vis: &KeyVisual) {
    // Layer 5: Cyan selection ring (Layout mode).
    if vis.selected_ring {
        painter.rect_stroke(
            rect.expand(2.5),
            CornerRadius::same(outer_r.saturating_add(2)),
            Stroke::new(2.0_f32, theme::with_alpha(theme::ACCENT_CYAN, 75)),
            StrokeKind::Outside,
        );
        painter.rect_stroke(
            rect.expand(1.0),
            CornerRadius::same(outer_r.saturating_add(1)),
            Stroke::new(2.0_f32, theme::ACCENT_CYAN),
            StrokeKind::Outside,
        );
    }

    // Staged-edit magenta corner dot (subtle 2px in Lighting mode, fuller with halo in Layout/Overview).
    match vis.staged_dot {
        StagedDot::None => {}
        StagedDot::Full => {
            let dot_pos = pos2(rect.right() - 4.5, rect.top() + 4.5);
            painter.circle_filled(dot_pos, 4.2, theme::with_alpha(theme::ACCENT_MAGENTA, 85));
            painter.circle_filled(dot_pos, 2.8, theme::ACCENT_MAGENTA);
        }
        StagedDot::Subtle => {
            let dot_pos = pos2(rect.right() - 4.0, rect.top() + 4.0);
            painter.circle_filled(dot_pos, 2.0, theme::ACCENT_MAGENTA);
        }
    }

    // Subtle geometric padlock on locked keys in Layout mode.
    if vis.locked_badge && unit >= 26.0 {
        let lock_s = (unit * 0.22).clamp(7.0, 9.5);
        let lock_rect = Rect::from_center_size(
            pos2(rect.right() - lock_s * 0.65, rect.top() + lock_s * 0.65),
            Vec2::splat(lock_s),
        );
        theme::paint_icon(
            painter,
            lock_rect,
            IconKind::Lock,
            theme::KEYCAP_LOCKED_BORDER,
        );
    }

    // Numbered probe badge (`1`..`6`) tucked neatly into top-right corner in Probe mode.
    if let Some((num, badge_accent)) = vis.probe_badge {
        let br = (unit * 0.17).clamp(5.5, 7.5);
        let bc = pos2(rect.right() - br * 0.45, rect.top() + br * 0.45);
        painter.circle_filled(bc, br, theme::BG_CANVAS);
        painter.circle_stroke(bc, br, Stroke::new(1.4_f32, badge_accent));
        let badge_label = match num {
            1 => "1",
            2 => "2",
            3 => "3",
            4 => "4",
            5 => "5",
            6 => "6",
            _ => "?",
        };
        painter.text(
            bc,
            Align2::CENTER_CENTER,
            badge_label,
            theme::font_mono((br * 1.25).clamp(7.0, 9.5)),
            theme::TEXT_PRIMARY,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_key_legend(
    painter: &Painter,
    face_rect: Rect,
    unit: f32,
    primary: &str,
    secondary: Option<&str>,
    fg: Color32,
    sub_fg: Color32,
    probe_nudge_y: bool,
) {
    // Special 2-line stacked legend for "Sel / All" so it sits crisply centered on 1u.
    if primary == "Sel" && secondary == Some("All") {
        let sz = (unit * 0.24).clamp(6.0, 10.0);
        let font = theme::font_semibold(sz);
        painter.text(
            pos2(face_rect.center().x, face_rect.center().y - sz * 0.55),
            Align2::CENTER_CENTER,
            "Sel",
            font.clone(),
            fg,
        );
        painter.text(
            pos2(face_rect.center().x, face_rect.center().y + sz * 0.55),
            Align2::CENTER_CENTER,
            "All",
            font,
            fg,
        );
        return;
    }

    // Compute smart font size based on legend length & available keycap face width.
    let char_count = primary.chars().count();
    let base_ratio = match char_count {
        0..=1 => 0.34,
        2 => 0.30,
        3 => 0.27,
        4..=5 => 0.24,
        _ => 0.21,
    };
    let mut font_size = (unit * base_ratio).clamp(5.5, 13.5);
    let max_w = (face_rect.width() - 4.0).max(6.0);
    let make_font = |sz: f32| {
        if char_count <= 4 {
            theme::font_semibold(sz)
        } else {
            theme::font_regular(sz)
        }
    };

    let mut galley = painter.layout_no_wrap(primary.to_owned(), make_font(font_size), fg);
    if galley.size().x > max_w {
        let shrink = (max_w / galley.size().x.max(1.0)).clamp(0.45, 1.0);
        font_size = (font_size * shrink).max(5.5);
        galley = painter.layout_no_wrap(primary.to_owned(), make_font(font_size), fg);
    }

    // Optional small corner sublabel (shifted symbol or original physical label on remapped key).
    let show_sub =
        !probe_nudge_y && secondary.is_some() && unit >= 30.0 && face_rect.height() >= 22.0;
    let center_y = if probe_nudge_y {
        face_rect.center().y + 3.0
    } else if show_sub {
        face_rect.center().y + face_rect.height() * 0.10
    } else {
        face_rect.center().y
    };

    painter.galley(
        pos2(
            face_rect.center().x - galley.size().x * 0.5,
            center_y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );

    if show_sub && let Some(sub) = secondary {
        let sub_sz = (unit * 0.19).clamp(6.0, 8.5);
        painter.text(
            pos2(face_rect.left() + 3.0, face_rect.top() + 2.0),
            Align2::LEFT_TOP,
            sub,
            theme::font_regular(sub_sz),
            sub_fg,
        );
    }
}

fn render_key_tooltip(
    ui: &mut Ui,
    key: &PhysicalKey,
    state: &AppState,
    mode: CanvasMode,
    active_rec: LightRecord,
    probe_entry: Option<&ProbeEntry>,
) {
    ui.set_min_width(190.0);
    ui.spacing_mut().item_spacing.y = 4.0;

    let slot_info = key
        .slot
        .and_then(|s| KeySlot::new(s).ok())
        .and_then(keymap::key_slot_info);

    // Header: canonical name + optional lock status badge.
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(key.id)
                .font(theme::font_semibold(13.0))
                .color(theme::TEXT_PRIMARY),
        );

        if key.locked {
            ui.label(
                RichText::new("Locked")
                    .font(theme::font_semibold(11.0))
                    .color(theme::KEYCAP_LOCKED_BORDER),
            );
        }
    });

    // Slot index and matrix coordinates.
    if let Some(info) = slot_info {
        ui.label(
            RichText::new(format!(
                "slot {} · row {}, col {} · {}",
                info.slot, info.row, info.col, info.section
            ))
            .font(theme::font_mono(11.0))
            .color(theme::TEXT_SECONDARY),
        );
    } else {
        ui.label(
            RichText::new("Hardware-only switch (no matrix slot)")
                .font(theme::font_mono(11.0))
                .color(theme::TEXT_MUTED),
        );
    }

    // Mode-specific details.
    match mode {
        CanvasMode::Overview | CanvasMode::Layout => render_tooltip_keymap(ui, key, state),
        CanvasMode::Lighting => render_tooltip_lighting(ui, key, state, active_rec),
        CanvasMode::Probe => render_tooltip_probe(ui, probe_entry),
    }
}

fn render_tooltip_keymap(ui: &mut Ui, key: &PhysicalKey, state: &AppState) {
    if key.locked {
        ui.label(
            RichText::new("Firmware-locked key — cannot be remapped")
                .font(theme::font_regular(11.5))
                .color(theme::STATUS_ERR),
        );
    } else if let Some(binding) = key_keymap_binding(state.active_layer_table(), key) {
        ui.label(
            RichText::new(format!(
                "{}: {}",
                state.active_layer.label(),
                binding.format_spec()
            ))
            .font(theme::font_mono(11.5))
            .color(theme::ACCENT_CYAN),
        );
        if let Some(orig) = key_keymap_binding(state.snapshot_layer_table(), key)
            && orig != binding
        {
            ui.label(
                RichText::new(format!(
                    "Staged: {} -> {}",
                    orig.format_spec(),
                    binding.format_spec()
                ))
                .font(theme::font_mono(11.0))
                .color(theme::ACCENT_MAGENTA),
            );
        }
    }
}

fn render_tooltip_lighting(
    ui: &mut Ui,
    key: &PhysicalKey,
    state: &AppState,
    active_rec: LightRecord,
) {
    if active_rec.mode == LightMode::UserDefine {
        if let Some(rgb) = key_led_rgb(state.working.lighting(), key) {
            ui.horizontal(|ui| {
                let (swatch, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter().rect(
                    swatch,
                    CornerRadius::same(3),
                    theme::rgb_to_color32(rgb),
                    Stroke::new(1.0_f32, theme::BORDER_STRONG),
                    StrokeKind::Inside,
                );
                let hex_label = if rgb == Rgb::OFF {
                    "Off (#000000)".to_owned()
                } else {
                    rgb.to_hex().to_ascii_uppercase()
                };
                ui.label(
                    RichText::new(format!("LED: {hex_label}"))
                        .font(theme::font_mono(11.5))
                        .color(theme::TEXT_PRIMARY),
                );
            });
            ui.label(
                RichText::new(
                    "Click/drag to paint · Right-click to erase · Alt/Mid-click to sample",
                )
                .font(theme::font_regular(10.5))
                .color(theme::TEXT_MUTED),
            );
        }
    } else {
        ui.label(
            RichText::new(format!(
                "Effect: {} · Switch to User Define to paint",
                active_rec.mode.display_name()
            ))
            .font(theme::font_regular(11.0))
            .color(theme::TEXT_SECONDARY),
        );
    }
}

fn render_tooltip_probe(ui: &mut Ui, probe_entry: Option<&ProbeEntry>) {
    if let Some(entry) = probe_entry {
        ui.horizontal(|ui| {
            let (swatch, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter().rect(
                swatch,
                CornerRadius::same(3),
                theme::rgb_to_color32(entry.color),
                Stroke::new(1.0_f32, theme::TEXT_PRIMARY),
                StrokeKind::Inside,
            );
            ui.label(
                RichText::new(format!(
                    "Active Test · {} ({})",
                    entry.color_name,
                    entry.color.to_hex().to_ascii_uppercase()
                ))
                .font(theme::font_mono(11.5))
                .color(theme::TEXT_PRIMARY),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use c989m_core::{PROBE_PALETTE, ProbeGroup};

    #[test]
    fn layout_projection_fits_all_115_keys_inside_canvas_with_positive_rects() {
        let stages = [
            Rect::from_min_size(pos2(0.0, 0.0), vec2(1140.0, 290.0)),
            Rect::from_min_size(pos2(24.0, 48.0), vec2(840.0, 220.0)),
            Rect::from_min_size(pos2(10.0, 10.0), vec2(520.0, 176.0)),
        ];

        let keys = layout::physical_keys();
        assert_eq!(keys.len(), 115);

        for stage in stages {
            let proj = CanvasProjection::fit(stage);
            assert!(proj.unit > 0.0);
            assert!(
                stage.contains_rect(proj.board_rect),
                "board_rect {:?} exceeds stage {:?}",
                proj.board_rect,
                stage
            );

            for key in keys {
                let r = proj.key_rect(key);
                assert!(
                    r.width() > 0.0 && r.height() > 0.0 && r.is_positive(),
                    "non-positive rect for {}: {r:?}",
                    key.id
                );
                assert!(
                    stage.contains_rect(r),
                    "key {} rect {r:?} outside stage {stage:?}",
                    key.id
                );
            }
        }
    }

    #[test]
    fn auto_contrast_selects_dark_on_bright_and_light_on_dark_leds() {
        assert_eq!(
            theme::contrast_text_for(theme::rgb_to_color32(Rgb::WHITE)),
            theme::TEXT_DARK
        );
        assert_eq!(
            theme::contrast_text_for(theme::rgb_to_color32(Rgb::new(0xFF, 0xFF, 0x00))),
            theme::TEXT_DARK
        );
        assert_eq!(
            theme::contrast_text_for(theme::rgb_to_color32(Rgb::new(0x22, 0xD3, 0xEE))),
            theme::TEXT_DARK
        );
        assert_eq!(
            theme::contrast_text_for(theme::rgb_to_color32(Rgb::OFF)),
            theme::TEXT_PRIMARY
        );
        assert_eq!(
            theme::contrast_text_for(theme::rgb_to_color32(Rgb::new(0x00, 0x44, 0xFF))),
            theme::TEXT_PRIMARY
        );
        assert_eq!(
            theme::contrast_text_for(theme::rgb_to_color32(Rgb::new(0x80, 0x00, 0x20))),
            theme::TEXT_PRIMARY
        );
    }

    #[test]
    fn probe_batch_highlight_mapping_matches_exact_palette_and_badges() {
        let mut state = AppState::new_demo();
        assert_eq!(state.probe_group, ProbeGroup::Numpad);
        state.probe_batch_index = 0;

        let batch = active_probe_batch(&state).expect("numpad group has a batch");
        assert_eq!(batch.entries.len(), 6);

        let map = ProbeHighlightMap::from_batch(&batch);
        let mut mapped_count = 0usize;
        for (i, entry) in batch.entries.iter().enumerate() {
            let (badge, rgb, name) = map
                .get(entry.slot.get())
                .expect("batch slot must be present in highlight map");
            assert_eq!(badge, (i + 1) as u8);
            assert_eq!(rgb, PROBE_PALETTE[i].1);
            assert_eq!(name, PROBE_PALETTE[i].0);
            mapped_count += 1;
        }
        assert_eq!(mapped_count, 6);

        // Non-batch slot (e.g. W = slot 39) must not be highlighted.
        assert!(map.get(39).is_none());
        assert_eq!(ProbeGroup::ALL.len(), 12);
    }
}
