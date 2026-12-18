//! Byte-level and human-readable semantic diffing across all 5 C989M flash tables.

use std::fmt::Write as _;

use crate::codec::{KeyBinding, KeySlot, LedSlot, LightMode, Rgb, WheelFunc};
use crate::keymap::{KEYMAP_SLOTS, LED_SLOTS, key_slot_label, led_slot_label};
use crate::protocol::{DeviceTables, ProtocolError, TableId};

/// Byte-level and semantic difference for a single flash table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDiff {
    /// Table compared.
    pub table: TableId,
    /// `true` if at least one byte differs.
    pub changed: bool,
    /// Number of differing bytes.
    pub changed_bytes: usize,
    /// Human-readable semantic change descriptions.
    pub details: Vec<String>,
}

/// Aggregated diff across all 5 onboard tables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceDiff {
    /// Per-table diffs in canonical [`TableId::ALL`] order.
    pub tables: Vec<TableDiff>,
}

impl DeviceDiff {
    /// Returns `true` if any table has staged changes.
    pub fn has_changes(&self) -> bool {
        self.tables.iter().any(|t| t.changed)
    }

    /// Return the list of tables whose bytes differ.
    pub fn changed_tables(&self) -> Vec<TableId> {
        self.tables
            .iter()
            .filter(|t| t.changed)
            .map(|t| t.table)
            .collect()
    }

    /// Count of tables with changes.
    pub fn changed_count(&self) -> usize {
        self.tables.iter().filter(|t| t.changed).count()
    }

    /// Sum of differing bytes across all tables.
    pub fn total_changed_bytes(&self) -> usize {
        self.tables.iter().map(|t| t.changed_bytes).sum()
    }

    /// Look up the diff entry for a specific table.
    pub fn table(&self, id: TableId) -> Option<&TableDiff> {
        self.tables.iter().find(|t| t.table == id)
    }
}

/// Format a raw lighting mode ID wire byte (`0x01..=0x13` or `0x80`) as a canonical name or hex fallback.
fn format_wire_mode_name(mode_id: u8) -> String {
    LightMode::from_wire_id(mode_id)
        .map_or_else(|_| format!("0x{mode_id:02x}"), |m| m.name().to_owned())
}

/// Format a 16-byte lighting record matching `c989m/restore.py::_format_lighting_rec`.
fn format_lighting_rec(rec: &[u8]) -> String {
    if rec.len() < 11 {
        return hex_bytes(rec);
    }
    let mode_name = format_wire_mode_name(rec[0]);
    let color = Rgb::new(rec[1], rec[2], rec[3]).to_hex();
    format!(
        "mode={mode_name} color={color} rainbow={} bri={} spd={}",
        rec[8], rec[9], rec[10]
    )
}

/// Format a byte slice as lowercase hex.
fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Append human-readable keymap (`0x10` Top / `0x26` Fn) diff entries.
fn diff_keymap_details(current: &[u8], target: &[u8], details: &mut Vec<String>) {
    for slot in 0..KEYMAP_SLOTS {
        let off = slot * 4;
        let (Some(c_slice), Some(t_slice)) = (current.get(off..off + 4), target.get(off..off + 4))
        else {
            continue;
        };
        if c_slice == t_slice {
            continue;
        }
        let c_entry = [c_slice[0], c_slice[1], c_slice[2], c_slice[3]];
        let t_entry = [t_slice[0], t_slice[1], t_slice[2], t_slice[3]];
        let slot_desc = u8::try_from(slot)
            .ok()
            .and_then(|idx| KeySlot::new(idx).ok())
            .map_or_else(
                || format!("slot {slot}"),
                |ks| {
                    let label = key_slot_label(ks);
                    if label == format!("slot{slot}") {
                        format!("slot {slot}")
                    } else {
                        format!("{label} (slot {slot})")
                    }
                },
            );
        details.push(format!(
            "{slot_desc}: {} -> {}",
            KeyBinding::decode(c_entry).format_spec(),
            KeyBinding::decode(t_entry).format_spec(),
        ));
    }

    if let (Some(c_tail), Some(t_tail)) = (current.get(636..640), target.get(636..640))
        && c_tail != t_tail
    {
        details.push(format!(
            "tail/reserved 636..639: {} -> {}",
            hex_bytes(c_tail),
            hex_bytes(t_tail),
        ));
    }
}

/// Append human-readable Smart Wheel (`0x24`) diff entries.
fn diff_wheel_details(current: &[u8], target: &[u8], details: &mut Vec<String>) {
    for slot in 0..4usize {
        let off = slot * 4;
        let (Some(c_rec), Some(t_rec)) = (current.get(off..off + 4), target.get(off..off + 4))
        else {
            continue;
        };
        if c_rec == t_rec {
            continue;
        }
        let c_fn = WheelFunc::from_id(c_rec[0])
            .map_or_else(|_| c_rec[0].to_string(), |f| f.name().to_owned());
        let t_fn = WheelFunc::from_id(t_rec[0])
            .map_or_else(|_| t_rec[0].to_string(), |f| f.name().to_owned());
        let c_rgb = Rgb::new(c_rec[1], c_rec[2], c_rec[3]).to_hex();
        let t_rgb = Rgb::new(t_rec[1], t_rec[2], t_rec[3]).to_hex();
        details.push(format!(
            "slot {}: {c_fn} ({c_rgb}) -> {t_fn} ({t_rgb})",
            slot + 1
        ));
    }

    if let (Some(c_extra), Some(t_extra)) = (current.get(16..64), target.get(16..64)) {
        let extra_diff = c_extra
            .iter()
            .zip(t_extra.iter())
            .filter(|(a, b)| a != b)
            .count();
        if extra_diff > 0 {
            details.push(format!(
                "reserved/tail bytes 16..63: {extra_diff} byte(s) changed"
            ));
        }
    }
}

/// Append human-readable Settings (`0x16`) diff entries.
fn diff_settings_details(current: &[u8], target: &[u8], details: &mut Vec<String>) {
    let offsets: Vec<usize> = current
        .iter()
        .zip(target.iter())
        .enumerate()
        .filter_map(|(idx, (a, b))| (a != b).then_some(idx))
        .collect();

    for &idx in offsets.iter().take(12) {
        if let (Some(&c_byte), Some(&t_byte)) = (current.get(idx), target.get(idx)) {
            details.push(format!(
                "offset 0x{idx:02x}: 0x{c_byte:02x} -> 0x{t_byte:02x}"
            ));
        }
    }
    if offsets.len() > 12 {
        details.push(format!("... and {} more byte(s)", offsets.len() - 12));
    }
}

/// Append human-readable Lighting (`0x12`) diff entries.
fn diff_lighting_details(current: &[u8], target: &[u8], details: &mut Vec<String>) {
    if let (Some(c_act), Some(t_act)) = (current.get(1088..1104), target.get(1088..1104))
        && c_act != t_act
    {
        details.push(format!(
            "active: {} -> {}",
            format_lighting_rec(c_act),
            format_lighting_rec(t_act),
        ));
    }

    let mut changed_presets = Vec::new();
    for idx in 0..20usize {
        let off = idx * 16;
        let (Some(c_rec), Some(t_rec)) = (current.get(off..off + 16), target.get(off..off + 16))
        else {
            continue;
        };
        if c_rec != t_rec {
            let name = format_wire_mode_name(t_rec[0]);
            changed_presets.push(format!(
                "preset '{name}': {} -> {}",
                format_lighting_rec(c_rec),
                format_lighting_rec(t_rec),
            ));
        }
    }
    if changed_presets.len() <= 4 {
        details.extend(changed_presets);
    } else {
        details.push(format!(
            "presets: {}/20 mode records changed",
            changed_presets.len()
        ));
    }

    let mut changed_leds = Vec::new();
    for slot in 0..LED_SLOTS {
        let off = 512 + slot * 4;
        if let (Some(c_led), Some(t_led)) = (current.get(off..off + 4), target.get(off..off + 4))
            && c_led != t_led
        {
            changed_leds.push(slot);
        }
    }
    if !changed_leds.is_empty() {
        if changed_leds.len() <= 6 {
            let mut parts = Vec::with_capacity(changed_leds.len());
            for &slot in &changed_leds {
                let off = 512 + slot * 4;
                if let (Some(c_led), Some(t_led)) =
                    (current.get(off..off + 4), target.get(off..off + 4))
                {
                    let c_rgb = Rgb::new(c_led[1], c_led[2], c_led[3]).to_hex();
                    let t_rgb = Rgb::new(t_led[1], t_led[2], t_led[3]).to_hex();
                    let label = u8::try_from(slot)
                        .ok()
                        .and_then(|idx| LedSlot::new(idx).ok())
                        .map_or_else(|| format!("slot{slot}"), led_slot_label);
                    parts.push(format!("{label} {c_rgb}->{t_rgb}"));
                }
            }
            details.push(format!(
                "per-key LEDs: {} changed ({})",
                changed_leds.len(),
                parts.join(", "),
            ));
        } else {
            details.push(format!(
                "per-key LEDs: {}/144 slots changed",
                changed_leds.len()
            ));
        }
    }

    let pad_mid = current
        .get(320..512)
        .zip(target.get(320..512))
        .map_or(0, |(c, t)| {
            c.iter().zip(t.iter()).filter(|(a, b)| a != b).count()
        });
    let pad_end = current
        .get(1104..1152)
        .zip(target.get(1104..1152))
        .map_or(0, |(c, t)| {
            c.iter().zip(t.iter()).filter(|(a, b)| a != b).count()
        });
    let pad_diff = pad_mid + pad_end;
    if pad_diff > 0 {
        details.push(format!("padding bytes changed: {pad_diff}"));
    }
}

/// Compute byte-level and semantic diff between two raw images for a single table.
pub fn diff_table(
    table: TableId,
    current: &[u8],
    target: &[u8],
) -> Result<TableDiff, ProtocolError> {
    let expected = table.size();
    if current.len() != expected {
        return Err(ProtocolError::InvalidPayloadSize {
            table,
            expected,
            actual: current.len(),
        });
    }
    if target.len() != expected {
        return Err(ProtocolError::InvalidPayloadSize {
            table,
            expected,
            actual: target.len(),
        });
    }

    let changed_bytes = current
        .iter()
        .zip(target.iter())
        .filter(|(a, b)| a != b)
        .count();
    if changed_bytes == 0 {
        return Ok(TableDiff {
            table,
            changed: false,
            changed_bytes: 0,
            details: Vec::new(),
        });
    }

    let mut details = Vec::new();
    match table {
        TableId::Top | TableId::Fn => diff_keymap_details(current, target, &mut details),
        TableId::Lighting => diff_lighting_details(current, target, &mut details),
        TableId::Settings => diff_settings_details(current, target, &mut details),
        TableId::Wheel => diff_wheel_details(current, target, &mut details),
    }

    Ok(TableDiff {
        table,
        changed: true,
        changed_bytes,
        details,
    })
}

/// Compute a full [`DeviceDiff`] between a live snapshot and a working buffer.
pub fn diff_device(current: &DeviceTables, target: &DeviceTables) -> DeviceDiff {
    let tables = TableId::ALL
        .into_iter()
        .map(|id| {
            let cur = current.table(id);
            let tgt = target.table(id);
            diff_table(id, cur, tgt).unwrap_or_else(|_| TableDiff {
                table: id,
                changed: cur != tgt,
                changed_bytes: cur.iter().zip(tgt.iter()).filter(|(a, b)| a != b).count(),
                details: Vec::new(),
            })
        })
        .collect();
    DeviceDiff { tables }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{
        Brightness, LightRecord, Speed, WheelSlot, WheelSlotIndex, write_key_binding,
        write_lighting_record, write_per_key_led, write_wheel_slot,
    };

    #[test]
    fn identical_device_tables_produce_zero_diff() {
        let base = DeviceTables::demo_baseline();
        let diff = diff_device(&base, &base);
        assert!(!diff.has_changes());
        assert_eq!(diff.changed_count(), 0);
        assert_eq!(diff.total_changed_bytes(), 0);
        assert_eq!(diff.changed_tables(), [] as [TableId; 0]);
        assert_eq!(diff.tables.len(), 5);
    }

    #[test]
    fn size_mismatch_returns_error() {
        let err = diff_table(TableId::Wheel, &[0u8; 63], &[0u8; 64]).unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::InvalidPayloadSize {
                table: TableId::Wheel,
                expected: 64,
                actual: 63,
            }
        ));
    }

    #[test]
    fn keymap_semantic_diff_named_and_unnamed_slots() {
        let base = DeviceTables::demo_baseline();
        let mut edited = base.clone();
        // Change M1 (slot 17) from f13 -> ctrl+shift+t and unmapped slot 0 from default -> blank
        write_key_binding(
            edited.top_mut(),
            KeySlot::new(17).unwrap(),
            KeyBinding::parse("ctrl+shift+t").unwrap(),
        );
        write_key_binding(
            edited.top_mut(),
            KeySlot::new(0).unwrap(),
            KeyBinding::Blank,
        );

        let td = diff_table(TableId::Top, base.top(), edited.top()).unwrap();
        assert!(td.changed);
        assert!(
            td.details.iter().any(|d| d == "slot 0: default -> blank"),
            "details: {:?}",
            td.details
        );
        assert!(
            td.details
                .iter()
                .any(|d| d == "M1 (slot 17): f13 -> ctrl+shift+t"),
            "details: {:?}",
            td.details
        );
    }

    #[test]
    fn lighting_semantic_diff_active_presets_and_per_key_leds() {
        let base = DeviceTables::demo_baseline();
        let mut edited = base.clone();

        let rec = LightRecord {
            mode: LightMode::Breath,
            color: Rgb::new(0x22, 0xD3, 0xEE),
            rainbow: true,
            brightness: Brightness::new(4).unwrap(),
            speed: Speed::new(7).unwrap(),
        };
        write_lighting_record(edited.lighting_mut(), rec, true);
        write_per_key_led(
            edited.lighting_mut(),
            LedSlot::new(39).unwrap(),
            Rgb::new(0xFF, 0x00, 0x00),
        );

        let td = diff_table(TableId::Lighting, base.lighting(), edited.lighting()).unwrap();
        assert!(td.changed);
        assert!(
            td.details
                .iter()
                .any(|d| d.starts_with("active:") && d.contains("mode=breath"))
        );
        assert!(
            td.details
                .iter()
                .any(|d| d.starts_with("preset 'breath':") && d.contains("color=#22d3ee"))
        );
        assert!(
            td.details
                .iter()
                .any(|d| d == "per-key LEDs: 1 changed (W #ffffff->#ff0000)"),
            "details: {:?}",
            td.details
        );

        // Changing > 6 per-key LEDs summarizes slot count
        for s in 0..10u8 {
            write_per_key_led(
                edited.lighting_mut(),
                LedSlot::new(s).unwrap(),
                Rgb::new(0x01, 0x02, 0x03),
            );
        }
        let td2 = diff_table(TableId::Lighting, base.lighting(), edited.lighting()).unwrap();
        assert!(
            td2.details
                .iter()
                .any(|d| d == "per-key LEDs: 11/144 slots changed"),
            "details: {:?}",
            td2.details
        );
    }

    #[test]
    fn wheel_and_settings_semantic_diffs() {
        let base = DeviceTables::demo_baseline();
        let mut edited = base.clone();

        write_wheel_slot(
            edited.wheel_mut(),
            WheelSlotIndex::from_one_based(1).unwrap(),
            WheelSlot {
                func: WheelFunc::Brightness,
                color: Rgb::new(0xE0, 0x40, 0xFB),
            },
        );
        for i in 0..15usize {
            edited.settings_mut()[i] ^= 0xFF;
        }

        let dev_diff = diff_device(&base, &edited);
        assert!(dev_diff.has_changes());
        assert_eq!(dev_diff.changed_count(), 2);
        assert_eq!(
            dev_diff.changed_tables(),
            vec![TableId::Settings, TableId::Wheel]
        );

        let wheel_diff = dev_diff.table(TableId::Wheel).unwrap();
        assert!(
            wheel_diff
                .details
                .iter()
                .any(|d| d == "slot 1: volume (#ffffff) -> brightness (#e040fb)"),
            "wheel details: {:?}",
            wheel_diff.details
        );

        let settings_diff = dev_diff.table(TableId::Settings).unwrap();
        assert_eq!(settings_diff.changed_bytes, 15);
        assert_eq!(settings_diff.details.len(), 13); // 12 offsets + "... and 3 more byte(s)"
        assert_eq!(settings_diff.details[12], "... and 3 more byte(s)");
    }

    #[test]
    fn wheel_diff_formats_hscroll_and_backlight() {
        let base = DeviceTables::demo_baseline();
        let mut edited = base.clone();
        write_wheel_slot(
            edited.wheel_mut(),
            WheelSlotIndex::from_one_based(3).unwrap(),
            WheelSlot {
                func: WheelFunc::HorizontalScroll,
                color: Rgb::new(0x11, 0x22, 0x33),
            },
        );
        write_wheel_slot(
            edited.wheel_mut(),
            WheelSlotIndex::from_one_based(4).unwrap(),
            WheelSlot {
                func: WheelFunc::KeyboardBacklight,
                color: Rgb::new(0x44, 0x55, 0x66),
            },
        );

        let wheel_diff = diff_table(TableId::Wheel, base.wheel(), edited.wheel()).unwrap();
        assert!(wheel_diff.changed);
        assert!(
            wheel_diff
                .details
                .iter()
                .any(|d| d.contains("slot 3:") && d.contains("-> hscroll (#112233)")),
            "wheel details: {:?}",
            wheel_diff.details
        );
        assert!(
            wheel_diff
                .details
                .iter()
                .any(|d| d.contains("slot 4:") && d.contains("-> backlight (#445566)")),
            "wheel details: {:?}",
            wheel_diff.details
        );
    }
}
