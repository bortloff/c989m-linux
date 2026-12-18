//! Strict pre-flight structural validators for all 5 C989M flash tables.
//!
//! Mirrors every guardrail from Python `c989m/restore.py`.

use std::fmt::Write as _;

use thiserror::Error;

use crate::codec::KeySlot;
use crate::keymap::{KEYMAP_SLOTS, LED_SLOTS, key_slot_label};
use crate::protocol::{DeviceTables, TAIL_MAGIC, TableId, checksum16};

/// Outcome of strict structural validation for a single table payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationResult {
    /// Table that was validated.
    pub table: TableId,
    /// `true` iff `errors.is_empty()`.
    pub valid: bool,
    /// Hard structural errors that must abort any flash write.
    pub errors: Vec<String>,
    /// Non-fatal anomalies (such as non-zero reserved bytes or unknown vendor tags).
    pub warnings: Vec<String>,
    /// 16-bit SONiX byte-sum checksum of the inspected payload.
    pub checksum: u16,
}

/// Error returned when a payload fails strict pre-flight validation.
#[derive(Debug, Error)]
pub enum ValidationError {
    /// Table payload had one or more structural errors.
    #[error("Table '{table}' validation failed: {}", errors.join("; "))]
    InvalidTable {
        /// Failing table identifier.
        table: TableId,
        /// List of structural error messages.
        errors: Vec<String>,
    },
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn validate_keymap_table(data: &[u8; 640], errors: &mut Vec<String>, warnings: &mut Vec<String>) {
    if data[638..640] != TAIL_MAGIC {
        errors.push(format!(
            "Invalid tail magic at bytes 638..639: expected aa55, got {}",
            hex_bytes(&data[638..640])
        ));
    }
    if data[636..638] != [0x00, 0x00] {
        warnings.push(format!(
            "Non-zero reserved bytes at 636..637: {}",
            hex_bytes(&data[636..638])
        ));
    }

    for slot in 0..KEYMAP_SLOTS {
        let off = slot * 4;
        let entry = [data[off], data[off + 1], data[off + 2], data[off + 3]];
        let [b0, b1, _b2, b3] = entry;

        let default_label = format!("slot{slot}");
        let slot_desc = u8::try_from(slot)
            .ok()
            .and_then(|idx| KeySlot::new(idx).ok())
            .map(key_slot_label)
            .filter(|label| *label != default_label)
            .map_or_else(
                || format!("slot {slot}"),
                |label| format!("slot {slot} ({label})"),
            );

        match b0 {
            0x00 => {
                if entry != [0x00, 0x00, 0x00, 0x00] {
                    warnings.push(format!(
                        "{slot_desc}: non-zero bytes with tag 0x00 ({})",
                        hex_bytes(&entry)
                    ));
                }
            }
            0x01 => {
                if b1 != 0x01 || b3 != 0x00 {
                    warnings.push(format!(
                        "{slot_desc}: non-standard mouse slot encoding ({})",
                        hex_bytes(&entry)
                    ));
                }
            }
            0x02 => {
                if b3 != 0x00 {
                    warnings.push(format!(
                        "{slot_desc}: non-zero trailing byte in key slot ({})",
                        hex_bytes(&entry)
                    ));
                }
            }
            0x03 => {
                if b3 != 0x00 {
                    warnings.push(format!(
                        "{slot_desc}: non-zero trailing byte in consumer slot ({})",
                        hex_bytes(&entry)
                    ));
                }
            }
            0x05 => {
                if !matches!(b1, 0x02 | 0x03) || b3 != 0x00 {
                    warnings.push(format!(
                        "{slot_desc}: unrecognized host/blank encoding ({})",
                        hex_bytes(&entry)
                    ));
                }
            }
            _ => {
                warnings.push(format!(
                    "{slot_desc}: unrecognized vendor slot encoding ({})",
                    hex_bytes(&entry)
                ));
            }
        }
    }
}

fn validate_lighting_record(
    rec: &[u8],
    label: &str,
    expected_mode_id: Option<u8>,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    if rec.len() != 16 {
        errors.push(format!(
            "{label}: invalid lighting record length {} (expected 16)",
            rec.len()
        ));
        return;
    }

    let mode_id = rec[0];
    if let Some(expected) = expected_mode_id {
        if mode_id != expected {
            errors.push(format!(
                "{label}: expected mode_id 0x{expected:02x}, got 0x{mode_id:02x}"
            ));
        }
    } else if !(1..=19).contains(&mode_id) && mode_id != 0x80 {
        errors.push(format!(
            "{label}: invalid mode_id 0x{mode_id:02x} (expected 0x01..0x13 or 0x80)"
        ));
    }

    let rainbow = rec[8];
    if rainbow > 1 {
        errors.push(format!(
            "{label}: invalid rainbow flag {rainbow} (expected 0 or 1)"
        ));
    }

    let brightness = rec[9];
    if brightness > 6 {
        errors.push(format!(
            "{label}: brightness {brightness} out of range 0..6"
        ));
    }

    let speed = rec[10];
    if speed > 9 {
        errors.push(format!("{label}: speed {speed} out of range 0..9"));
    }

    if rec[14..16] != TAIL_MAGIC {
        errors.push(format!(
            "{label}: invalid record tail expected aa55, got {}",
            hex_bytes(&rec[14..16])
        ));
    }

    if rec[4..8].iter().any(|&b| b != 0) || rec[11..14].iter().any(|&b| b != 0) {
        warnings.push(format!(
            "{label}: non-zero reserved bytes in lighting record ({})",
            hex_bytes(rec)
        ));
    }
}

fn validate_lighting_table(
    data: &[u8; 1152],
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    // Chunks 0..4 (bytes 0..319): 20 x 16-byte mode records
    for idx in 0..20usize {
        let off = idx * 16;
        let rec = &data[off..off + 16];
        let expected_id = if idx == 19 { 0x80 } else { (idx + 1) as u8 };
        let label = format!("mode record {idx} (offset {off})");
        validate_lighting_record(rec, &label, Some(expected_id), errors, warnings);
    }

    // Chunks 5..7 (bytes 320..511): zero padding
    let nonzero_pad = data[320..512].iter().filter(|&&b| b != 0).count();
    if nonzero_pad > 0 {
        errors.push(format!(
            "Lighting padding chunks 5..7 (bytes 320..511) must be zero ({nonzero_pad} non-zero bytes)"
        ));
    }

    // Chunks 8..16 (bytes 512..1087): 144 x 4-byte per-key LED slots with 0x80 prefix
    let mut bad_perkey: Vec<(usize, u8)> = Vec::new();
    for slot in 0..LED_SLOTS {
        let prefix = data[512 + slot * 4];
        if prefix != 0x80 {
            bad_perkey.push((slot, prefix));
        }
    }
    if !bad_perkey.is_empty() {
        let sample = bad_perkey
            .iter()
            .take(5)
            .map(|(slot, prefix)| format!("slot {slot}=0x{prefix:02x}"))
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if bad_perkey.len() > 5 {
            format!(" (+{} more)", bad_perkey.len() - 5)
        } else {
            String::new()
        };
        errors.push(format!(
            "Per-key LED prefix mismatch (expected 0x80) in {} slot(s): {sample}{suffix}",
            bad_perkey.len()
        ));
    }

    // Chunk 17 (bytes 1088..1151): active mode record + 48 bytes zero padding
    validate_lighting_record(
        &data[1088..1104],
        "chunk 17 active mode record (offset 1088)",
        None,
        errors,
        warnings,
    );
    let nonzero_rest = data[1104..1152].iter().filter(|&&b| b != 0).count();
    if nonzero_rest > 0 {
        errors.push(format!(
            "Chunk 17 trailing bytes 1104..1151 must be zero ({nonzero_rest} non-zero bytes)"
        ));
    }
}

fn validate_settings_table(data: &[u8; 64], errors: &mut Vec<String>) {
    if data[62..64] != TAIL_MAGIC {
        errors.push(format!(
            "Invalid tail magic at bytes 62..63: expected aa55, got {}",
            hex_bytes(&data[62..64])
        ));
    }
}

fn validate_wheel_table(data: &[u8; 64], errors: &mut Vec<String>, warnings: &mut Vec<String>) {
    if data[62..64] != TAIL_MAGIC {
        errors.push(format!(
            "Invalid tail magic at bytes 62..63: expected aa55, got {}",
            hex_bytes(&data[62..64])
        ));
    }
    for slot in 0..4usize {
        let func = data[slot * 4];
        if func > 5 {
            errors.push(format!(
                "Smart Wheel slot {}: function {func} (0x{func:02x}) out of range 0..5",
                slot + 1
            ));
        }
    }
    if data[16..62].iter().any(|&b| b != 0) {
        warnings.push("Smart Wheel reserved bytes 16..61 contain non-zero data".to_owned());
    }
}

/// Strictly validate a binary table payload before any flash write.
pub fn validate_table(table: TableId, data: &[u8]) -> ValidationResult {
    let checksum = checksum16(data);
    let expected = table.size();
    if data.len() != expected {
        return ValidationResult {
            table,
            valid: false,
            errors: vec![format!(
                "Table '{table}' size mismatch: expected {expected} bytes, got {} bytes",
                data.len()
            )],
            warnings: Vec::new(),
            checksum,
        };
    }

    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    match table {
        TableId::Top | TableId::Fn => {
            if let Ok(arr) = <&[u8; 640]>::try_from(data) {
                validate_keymap_table(arr, &mut errors, &mut warnings);
            }
        }
        TableId::Lighting => {
            if let Ok(arr) = <&[u8; 1152]>::try_from(data) {
                validate_lighting_table(arr, &mut errors, &mut warnings);
            }
        }
        TableId::Settings => {
            if let Ok(arr) = <&[u8; 64]>::try_from(data) {
                validate_settings_table(arr, &mut errors);
            }
        }
        TableId::Wheel => {
            if let Ok(arr) = <&[u8; 64]>::try_from(data) {
                validate_wheel_table(arr, &mut errors, &mut warnings);
            }
        }
    }

    ValidationResult {
        table,
        valid: errors.is_empty(),
        errors,
        warnings,
        checksum,
    }
}

/// Validate a payload and convert errors into [`ValidationError`].
pub fn ensure_valid(table: TableId, data: &[u8]) -> Result<ValidationResult, ValidationError> {
    let res = validate_table(table, data);
    if res.valid {
        Ok(res)
    } else {
        Err(ValidationError::InvalidTable {
            table,
            errors: res.errors,
        })
    }
}

/// Validate all 5 tables inside a [`DeviceTables`] snapshot.
pub fn validate_device_tables(tables: &DeviceTables) -> Vec<ValidationResult> {
    TableId::ALL
        .into_iter()
        .map(|id| validate_table(id, tables.table(id)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn baseline() -> DeviceTables {
        DeviceTables::demo_baseline()
    }

    #[test]
    fn all_five_real_backups_pass_with_zero_errors_and_zero_warnings() {
        let tables = baseline();
        let results = validate_device_tables(&tables);
        assert_eq!(results.len(), 5);

        for res in results {
            assert!(
                res.valid,
                "table '{}' failed validation: {:?}",
                res.table, res.errors
            );
            assert!(res.errors.is_empty(), "unexpected errors: {:?}", res.errors);
            assert!(
                res.warnings.is_empty(),
                "unexpected warnings for '{}': {:?}",
                res.table,
                res.warnings
            );
            assert_eq!(res.checksum, checksum16(tables.table(res.table)));
        }
    }

    #[test]
    fn blank_valid_tables_pass_with_zero_errors_and_zero_warnings() {
        let tables = DeviceTables::blank_valid();
        for res in validate_device_tables(&tables) {
            assert!(res.valid, "{}: {:?}", res.table, res.errors);
            assert_eq!(res.errors, Vec::<String>::new());
            assert_eq!(res.warnings, Vec::<String>::new());
        }
    }

    #[test]
    fn size_mismatch_rejected_for_all_tables() {
        let tables = baseline();
        for id in TableId::ALL {
            let raw = tables.table(id);
            let short = validate_table(id, &raw[..raw.len() - 1]);
            assert!(!short.valid, "{id} short payload must fail");
            assert!(short.errors.iter().any(|e| e.contains("size mismatch")));

            let mut long_buf = raw.to_vec();
            long_buf.push(0x00);
            let long = validate_table(id, &long_buf);
            assert!(!long.valid, "{id} long payload must fail");
            assert!(long.errors.iter().any(|e| e.contains("size mismatch")));
        }
    }

    #[test]
    fn bad_tail_magic_rejected_for_top_fn_settings_wheel() {
        let tables = baseline();
        for (id, off) in [
            (TableId::Top, 638usize),
            (TableId::Fn, 638),
            (TableId::Settings, 62),
            (TableId::Wheel, 62),
        ] {
            let mut buf = tables.table(id).to_vec();
            buf[off] = 0x00;
            buf[off + 1] = 0x00;
            let res = validate_table(id, &buf);
            assert!(!res.valid, "{id} with bad tail must fail");
            assert!(
                res.errors
                    .iter()
                    .any(|e| e.to_ascii_lowercase().contains("tail magic")),
                "expected tail magic error for {id}, got {:?}",
                res.errors
            );
            assert!(ensure_valid(id, &buf).is_err());
        }
    }

    #[test]
    fn keymap_known_and_unrecognized_slot_encodings() {
        let mut buf = baseline().top().to_vec();
        // Known valid encodings: mouse, key, consumer, host trigger, blank
        buf[0..4].copy_from_slice(&[0x01, 0x01, 0x08, 0x00]); // mouse back
        buf[4..8].copy_from_slice(&[0x02, 0x01, 0x04, 0x00]); // ctrl+a
        buf[8..12].copy_from_slice(&[0x03, 0xCD, 0x00, 0x00]); // consumer play/pause
        buf[12..16].copy_from_slice(&[0x05, 0x02, 0x01, 0x00]); // host trigger
        buf[16..20].copy_from_slice(&[0x05, 0x03, 0x00, 0x00]); // blank
        let clean = validate_table(TableId::Top, &buf);
        assert!(clean.valid);
        assert_eq!(clean.warnings, Vec::<String>::new());

        // Unrecognized / anomalous encodings produce warnings, not hard errors
        buf[20..24].copy_from_slice(&[0x09, 0x12, 0x34, 0x00]); // unknown vendor tag
        buf[24..28].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]); // non-zero under tag 0x00
        buf[28..32].copy_from_slice(&[0x01, 0x02, 0x01, 0x00]); // mouse b1 != 0x01
        buf[32..36].copy_from_slice(&[0x02, 0x00, 0x04, 0x01]); // key b3 != 0x00
        buf[36..40].copy_from_slice(&[0x03, 0xCD, 0x00, 0x01]); // consumer b3 != 0x00
        buf[40..44].copy_from_slice(&[0x05, 0x04, 0x00, 0x00]); // host/blank b1 not in (2, 3)
        buf[636..638].copy_from_slice(&[0x00, 0x01]); // reserved bytes warning
        let warned = validate_table(TableId::Top, &buf);
        assert!(warned.valid);
        assert_eq!(warned.errors, Vec::<String>::new());
        assert_eq!(warned.warnings.len(), 7);
    }

    #[test]
    fn wheel_func_bounds_enforced() {
        let base = baseline();
        for slot in 0..4usize {
            let mut buf = base.wheel().to_vec();
            buf[slot * 4] = 6;
            let res = validate_table(TableId::Wheel, &buf);
            assert!(!res.valid);
            let needle = format!("slot {}", slot + 1);
            assert!(
                res.errors.iter().any(|e| e.contains(&needle)),
                "expected error mentioning '{needle}', got {:?}",
                res.errors
            );
        }

        // Values 0..=5 are all valid
        let mut ok_buf = base.wheel().to_vec();
        ok_buf[0] = 0;
        ok_buf[4] = 4;
        ok_buf[8] = 5;
        ok_buf[12] = 3;
        let ok = validate_table(TableId::Wheel, &ok_buf);
        assert!(ok.valid);
        assert_eq!(ok.warnings, Vec::<String>::new());

        // Non-zero reserved bytes 16..61 emit warning
        ok_buf[20] = 0xAA;
        let warned = validate_table(TableId::Wheel, &ok_buf);
        assert!(warned.valid);
        assert_eq!(warned.warnings.len(), 1);
    }

    #[test]
    fn lighting_mode_record_guardrails() {
        let base = baseline();

        // Bad mode_id in preset 0 (expected 0x01)
        let mut buf = base.lighting().to_vec();
        buf[0] = 0x02;
        assert!(!validate_table(TableId::Lighting, &buf).valid);

        // Bad mode_id in preset 19 (expected 0x80)
        let mut buf = base.lighting().to_vec();
        buf[19 * 16] = 0x14;
        assert!(!validate_table(TableId::Lighting, &buf).valid);

        // Bad rainbow flag (> 1)
        let mut buf = base.lighting().to_vec();
        buf[8] = 2;
        assert!(!validate_table(TableId::Lighting, &buf).valid);

        // Bad brightness (> 6)
        let mut buf = base.lighting().to_vec();
        buf[9] = 7;
        assert!(!validate_table(TableId::Lighting, &buf).valid);

        // Bad speed (> 9)
        let mut buf = base.lighting().to_vec();
        buf[10] = 10;
        assert!(!validate_table(TableId::Lighting, &buf).valid);

        // Bad record tail
        let mut buf = base.lighting().to_vec();
        buf[14] = 0x55;
        buf[15] = 0xAA;
        assert!(!validate_table(TableId::Lighting, &buf).valid);

        // Non-zero reserved bytes inside lighting record -> warning only
        let mut buf = base.lighting().to_vec();
        buf[5] = 0x01;
        let warned = validate_table(TableId::Lighting, &buf);
        assert!(warned.valid);
        assert_eq!(warned.warnings.len(), 1);
    }

    #[test]
    fn lighting_padding_perkey_and_chunk17_guardrails() {
        let base = baseline();

        // Non-zero chunks 5..7 padding (bytes 320..511)
        let mut buf = base.lighting().to_vec();
        buf[320] = 0x01;
        let res = validate_table(TableId::Lighting, &buf);
        assert!(!res.valid);
        assert!(res.errors.iter().any(|e| e.contains("320..511")));

        // Bad per-key LED prefix (expected 0x80) — test sample truncation > 5 too
        let mut buf = base.lighting().to_vec();
        for slot in [0usize, 1, 2, 3, 4, 39] {
            buf[512 + slot * 4] = 0x00;
        }
        let res = validate_table(TableId::Lighting, &buf);
        assert!(!res.valid);
        assert!(
            res.errors
                .iter()
                .any(|e| e.contains("0x80") && e.contains("+1 more"))
        );

        // Chunk 17 bad mode_id (0x00 and 0x14)
        for bad_mode in [0x00u8, 0x14, 0x7F, 0x81] {
            let mut buf = base.lighting().to_vec();
            buf[1088] = bad_mode;
            assert!(!validate_table(TableId::Lighting, &buf).valid);
        }

        // Chunk 17 bad rainbow / brightness / speed
        for (offset, bad_val) in [(1088 + 8, 2u8), (1088 + 9, 7), (1088 + 10, 10)] {
            let mut buf = base.lighting().to_vec();
            buf[offset] = bad_val;
            assert!(!validate_table(TableId::Lighting, &buf).valid);
        }

        // Chunk 17 bad record tail
        let mut buf = base.lighting().to_vec();
        buf[1102] = 0x00;
        buf[1103] = 0x00;
        assert!(!validate_table(TableId::Lighting, &buf).valid);

        // Chunk 17 non-zero trailing padding 1104..1151
        let mut buf = base.lighting().to_vec();
        buf[1151] = 0xFF;
        let res = validate_table(TableId::Lighting, &buf);
        assert!(!res.valid);
        assert!(res.errors.iter().any(|e| e.contains("1104..1151")));
    }
}
