//! 6-color per-key LED hardware tester & matrix probe with mandatory recovery backup.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::codec::{Brightness, CodecError, LedSlot, Rgb};
use crate::keymap::{self, LED_SLOTS, MATRIX_COLS, VerificationStatus};
use crate::profile::atomic_write;
use crate::protocol::{ProtocolError, TAIL_MAGIC, TableDevice, TableId};
use crate::validation::{self, ValidationError};

/// Maximally distinguishable 6-color palette on RGB mechanical switches.
pub const PROBE_PALETTE: [(&str, Rgb); 6] = [
    ("RED", Rgb::new(0xFF, 0x00, 0x00)),
    ("GREEN", Rgb::new(0x00, 0xFF, 0x00)),
    ("BLUE", Rgb::new(0x00, 0x44, 0xFF)),
    ("YELLOW", Rgb::new(0xFF, 0xFF, 0x00)),
    ("CYAN", Rgb::new(0x00, 0xFF, 0xFF)),
    ("MAGENTA", Rgb::new(0xFF, 0x00, 0xFF)),
];

const GROUP_UNCERTAIN: &[&str] = &[];

const GROUP_MACROS: &[&str] = &["M1", "M2", "M3", "M4", "COPY", "PASTE", "CUT", "SELECT_ALL"];

const GROUP_NAV: &[&str] = &[
    "PRTSC", "SCRLK", "PAUSE", "INSERT", "HOME", "PGUP", "DELETE", "END", "PGDN", "UP", "LEFT",
    "DOWN", "RIGHT",
];

const GROUP_NUMPAD: &[&str] = &[
    "NUMLOCK",
    "KP_SLASH",
    "KP_ASTERISK",
    "KP_MINUS",
    "KP_7",
    "KP_8",
    "KP_9",
    "KP_PLUS",
    "KP_4",
    "KP_5",
    "KP_6",
    "KP_1",
    "KP_2",
    "KP_3",
    "KP_0",
    "KP_DOT",
    "KP_ENTER",
];

const GROUP_BOTTOM: &[&str] = &[
    "LFN", "LCTRL", "LWIN", "LALT", "LSPACE", "RSPACE", "RALT", "RFN", "MENU", "RCTRL",
];

/// Curated slot groups available for 6-color LED probing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProbeGroup {
    /// Remaining unverified LED slots (empty once all 114/114 slots are hardware-verified).
    Uncertain,
    /// Left-column macro & edit keys.
    Macros,
    /// Navigation, system & arrow cluster.
    Nav,
    /// Full numpad block.
    Numpad,
    /// Bottom modifier, Fn & split-spacebar keys.
    Bottom,
    /// Physical matrix row 0.
    Row0,
    /// Physical matrix row 1.
    Row1,
    /// Physical matrix row 2.
    Row2,
    /// Physical matrix row 3.
    Row3,
    /// Physical matrix row 4.
    Row4,
    /// Physical matrix row 5.
    Row5,
    /// Physical matrix row 6.
    Row6,
    /// All mapped LED slots currently tagged inferred.
    Inferred,
    /// All mapped LED slots.
    All,
}

impl ProbeGroup {
    /// All 14 probe groups in canonical UI order.
    pub const ALL: [Self; 14] = [
        Self::Uncertain,
        Self::Macros,
        Self::Nav,
        Self::Numpad,
        Self::Bottom,
        Self::Row0,
        Self::Row1,
        Self::Row2,
        Self::Row3,
        Self::Row4,
        Self::Row5,
        Self::Row6,
        Self::Inferred,
        Self::All,
    ];

    /// Canonical `c989mctl` CLI group name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Uncertain => "uncertain",
            Self::Macros => "macros",
            Self::Nav => "nav",
            Self::Numpad => "numpad",
            Self::Bottom => "bottom",
            Self::Row0 => "row0",
            Self::Row1 => "row1",
            Self::Row2 => "row2",
            Self::Row3 => "row3",
            Self::Row4 => "row4",
            Self::Row5 => "row5",
            Self::Row6 => "row6",
            Self::Inferred => "inferred",
            Self::All => "all",
        }
    }

    /// Friendly display label for dropdowns.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Uncertain => "Remaining Unverified",
            Self::Macros => "Macros & Edit",
            Self::Nav => "Nav & Arrows",
            Self::Numpad => "Numpad",
            Self::Bottom => "Bottom Row",
            Self::Row0 => "Row 0 (Function)",
            Self::Row1 => "Row 1 (Numbers)",
            Self::Row2 => "Row 2 (QWERTY)",
            Self::Row3 => "Row 3 (Home)",
            Self::Row4 => "Row 4 (Shift)",
            Self::Row5 => "Row 5 (Bottom)",
            Self::Row6 => "Row 6 (Nav/Split)",
            Self::Inferred => "All Inferred",
            Self::All => "All Mapped",
        }
    }

    /// Human-readable description matching `c989m/probe.py`.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Uncertain => "Remaining unverified LED slots (all 114/114 hardware-verified)",
            Self::Macros => "Left-column macro & edit keys",
            Self::Nav => "Navigation, system & arrow cluster",
            Self::Numpad => "Full numpad block",
            Self::Bottom => "Bottom modifier, Fn & split-spacebar keys",
            Self::Row0 => "All mapped LED slots in physical row 0",
            Self::Row1 => "All mapped LED slots in physical row 1",
            Self::Row2 => "All mapped LED slots in physical row 2",
            Self::Row3 => "All mapped LED slots in physical row 3",
            Self::Row4 => "All mapped LED slots in physical row 4",
            Self::Row5 => "All mapped LED slots in physical row 5",
            Self::Row6 => "All mapped LED slots in physical row 6",
            Self::Inferred => "All mapped LED slots currently tagged inferred",
            Self::All => "All mapped LED slots",
        }
    }

    /// Parse a group name (case-insensitive).
    pub fn parse(s: &str) -> Result<Self, ProbeError> {
        let low = s.trim().to_ascii_lowercase();
        for group in Self::ALL {
            if group.name() == low {
                return Ok(group);
            }
        }
        Err(ProbeError::InvalidArgument(format!(
            "Unknown probe group '{s}'"
        )))
    }
}

/// A single LED slot and its assigned probe color within a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeEntry {
    /// Target per-key LED slot (`0..144`).
    pub slot: LedSlot,
    /// Expected physical key label.
    pub label: String,
    /// Matrix row (`slot / 18`).
    pub row: u8,
    /// Matrix column (`slot % 18`).
    pub col: u8,
    /// Color name from [`PROBE_PALETTE`].
    pub color_name: &'static str,
    /// Assigned RGB color.
    pub color: Rgb,
    /// Verification status (`None` for unmapped slots).
    pub status: Option<VerificationStatus>,
    /// Matrix provenance note.
    pub note: String,
}

/// A single flash batch of up to 6 distinct-color LED probe entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeBatch {
    /// 1-based batch index.
    pub index: usize,
    /// Total number of batches in the plan.
    pub total_batches: usize,
    /// Up to 6 entries to light simultaneously.
    pub entries: Vec<ProbeEntry>,
}

/// Errors produced by the LED probe subsystem.
#[derive(Debug, Error)]
pub enum ProbeError {
    /// Invalid probe parameter (e.g., empty batch, invalid brightness, invalid batch size).
    #[error("Invalid probe configuration: {0}")]
    InvalidArgument(String),
    /// Recovery backup missing on disk.
    #[error("Probe recovery backup not found: {0}")]
    BackupNotFound(PathBuf),
    /// Codec error.
    #[error(transparent)]
    Codec(#[from] CodecError),
    /// Validation error.
    #[error(transparent)]
    Validation(#[from] ValidationError),
    /// Device protocol error.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

fn fallback_tmp_backup_path(filename: &str) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = fs::metadata("/proc/self") {
            let uid = meta.uid();
            return PathBuf::from(format!("/tmp/c989m-{uid}-{filename}"));
        }
    }
    PathBuf::from(format!("/tmp/c989m-{filename}"))
}

/// Resolve the default live-hardware recovery backup path (`~/.cache/c989m/probe-restore-0x12.bin`).
pub fn default_backup_path() -> PathBuf {
    directories::BaseDirs::new().map_or_else(
        || fallback_tmp_backup_path("probe-restore-0x12.bin"),
        |base| {
            base.cache_dir()
                .join("c989m")
                .join("probe-restore-0x12.bin")
        },
    )
}

/// Resolve the separate Demo-mode recovery backup path (`~/.cache/c989m/probe-restore-0x12.demo.bin`).
pub fn demo_backup_path() -> PathBuf {
    directories::BaseDirs::new().map_or_else(
        || fallback_tmp_backup_path("probe-restore-0x12.demo.bin"),
        |base| {
            base.cache_dir()
                .join("c989m")
                .join("probe-restore-0x12.demo.bin")
        },
    )
}

/// Resolve the session checksum sidecar path paired with a probe recovery backup.
pub fn probe_hash_sidecar_path(backup_path: &Path) -> PathBuf {
    let mut os = backup_path.as_os_str().to_os_string();
    os.push(".probe-hash");
    PathBuf::from(os)
}

fn lighting_fingerprint(data: &[u8; 1152]) -> String {
    // 128-bit FNV-1a digest (zero external deps, deterministic across platforms).
    const OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET_BASIS;
    for &byte in data {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:032x}")
}

fn sidecar_matches_current(backup_path: &Path, current: &[u8; 1152]) -> bool {
    let sidecar = probe_hash_sidecar_path(backup_path);
    let Ok(recorded) = fs::read_to_string(sidecar) else {
        return false;
    };
    recorded
        .trim()
        .eq_ignore_ascii_case(&lighting_fingerprint(current))
}

fn validate_batch_size(batch_size: usize) -> Result<(), ProbeError> {
    if batch_size == 0 || batch_size > PROBE_PALETTE.len() {
        return Err(ProbeError::InvalidArgument(format!(
            "batch_size must be between 1 and {}, got {batch_size}",
            PROBE_PALETTE.len()
        )));
    }
    Ok(())
}

fn resolve_named_group(names: &[&str]) -> Result<Vec<LedSlot>, ProbeError> {
    let mut out = Vec::with_capacity(names.len());
    for &name in names {
        out.push(keymap::resolve_led_slot(name)?);
    }
    Ok(out)
}

fn collect_row_slots(row: u8) -> Result<Vec<LedSlot>, ProbeError> {
    let mut raw: Vec<u8> = keymap::all_slots()
        .iter()
        .filter(|info| usize::from(info.slot) < LED_SLOTS && info.row == row)
        .map(|info| info.slot)
        .collect();
    raw.sort_unstable();
    raw.into_iter()
        .map(|s| LedSlot::new(s).map_err(ProbeError::from))
        .collect()
}

fn resolve_group_slots(group: ProbeGroup) -> Result<Vec<LedSlot>, ProbeError> {
    match group {
        ProbeGroup::Uncertain => resolve_named_group(GROUP_UNCERTAIN),
        ProbeGroup::Macros => resolve_named_group(GROUP_MACROS),
        ProbeGroup::Nav => resolve_named_group(GROUP_NAV),
        ProbeGroup::Numpad => resolve_named_group(GROUP_NUMPAD),
        ProbeGroup::Bottom => resolve_named_group(GROUP_BOTTOM),
        ProbeGroup::Row0 => collect_row_slots(0),
        ProbeGroup::Row1 => collect_row_slots(1),
        ProbeGroup::Row2 => collect_row_slots(2),
        ProbeGroup::Row3 => collect_row_slots(3),
        ProbeGroup::Row4 => collect_row_slots(4),
        ProbeGroup::Row5 => collect_row_slots(5),
        ProbeGroup::Row6 => collect_row_slots(6),
        ProbeGroup::Inferred => {
            let mut raw: Vec<u8> = keymap::all_slots()
                .iter()
                .filter(|info| {
                    usize::from(info.slot) < LED_SLOTS
                        && info.led_status == VerificationStatus::Inferred
                })
                .map(|info| info.slot)
                .collect();
            raw.sort_unstable();
            raw.into_iter()
                .map(|s| LedSlot::new(s).map_err(ProbeError::from))
                .collect()
        }
        ProbeGroup::All => {
            let mut raw: Vec<u8> = keymap::all_slots()
                .iter()
                .filter(|info| usize::from(info.slot) < LED_SLOTS)
                .map(|info| info.slot)
                .collect();
            raw.sort_unstable();
            raw.into_iter()
                .map(|s| LedSlot::new(s).map_err(ProbeError::from))
                .collect()
        }
    }
}

fn chunk_slots_into_batches(
    slots: &[LedSlot],
    batch_size: usize,
    only_inferred: bool,
) -> Vec<ProbeBatch> {
    let mut deduped = Vec::with_capacity(slots.len());
    let mut seen = BTreeSet::new();

    for &slot in slots {
        if !seen.insert(slot) {
            continue;
        }
        if only_inferred {
            let is_inferred = keymap::led_slot_info(slot)
                .is_some_and(|info| info.led_status == VerificationStatus::Inferred);
            if !is_inferred {
                continue;
            }
        }
        deduped.push(slot);
    }

    if deduped.is_empty() {
        return Vec::new();
    }

    let chunks: Vec<&[LedSlot]> = deduped.chunks(batch_size).collect();
    let total_batches = chunks.len();
    let mut batches = Vec::with_capacity(total_batches);

    for (batch_idx, chunk) in chunks.into_iter().enumerate() {
        let mut entries = Vec::with_capacity(chunk.len());
        for (color_idx, &slot) in chunk.iter().enumerate() {
            let (color_name, color) = PROBE_PALETTE[color_idx];
            let (label, row, col, status, note) = keymap::led_slot_info(slot).map_or_else(
                || {
                    let s = usize::from(slot.get());
                    (
                        keymap::led_slot_label(slot),
                        (s / MATRIX_COLS) as u8,
                        (s % MATRIX_COLS) as u8,
                        None,
                        "Unmapped LED matrix slot".to_owned(),
                    )
                },
                |info| {
                    (
                        info.name.to_owned(),
                        info.row,
                        info.col,
                        Some(info.led_status),
                        info.led_note.to_owned(),
                    )
                },
            );
            entries.push(ProbeEntry {
                slot,
                label,
                row,
                col,
                color_name,
                color,
                status,
                note,
            });
        }
        batches.push(ProbeBatch {
            index: batch_idx + 1,
            total_batches,
            entries,
        });
    }

    batches
}

/// Build 6-color probe batches for a curated [`ProbeGroup`].
pub fn build_probe_batches(
    group: ProbeGroup,
    batch_size: usize,
    only_inferred: bool,
) -> Result<Vec<ProbeBatch>, ProbeError> {
    validate_batch_size(batch_size)?;
    let slots = resolve_group_slots(group)?;
    Ok(chunk_slots_into_batches(&slots, batch_size, only_inferred))
}

/// Build 6-color probe batches for an explicit list of LED slots.
pub fn build_probe_batches_for_slots(
    slots: &[LedSlot],
    batch_size: usize,
) -> Result<Vec<ProbeBatch>, ProbeError> {
    validate_batch_size(batch_size)?;
    if slots.is_empty() {
        return Err(ProbeError::InvalidArgument(
            "At least one slot must be specified".to_owned(),
        ));
    }
    Ok(chunk_slots_into_batches(slots, batch_size, false))
}

/// Build a validated 1152-byte lighting table lighting only `batch` in `UserDefine` mode.
pub fn build_probe_lighting(
    original_lighting: &[u8; 1152],
    batch: &ProbeBatch,
    brightness: Brightness,
) -> Result<[u8; 1152], ProbeError> {
    if brightness.get() == 0 {
        return Err(ProbeError::InvalidArgument(
            "Probe brightness must be 1..=6".to_owned(),
        ));
    }
    if batch.entries.is_empty() {
        return Err(ProbeError::InvalidArgument(
            "Cannot build probe lighting table for an empty batch".to_owned(),
        ));
    }

    validation::ensure_valid(TableId::Lighting, original_lighting)?;

    let mut buf = *original_lighting;

    // Clear all 144 per-key LEDs (chunks 8..16, bytes 512..1087) to 80 00 00 00.
    for slot in 0..LED_SLOTS {
        let off = 512 + slot * 4;
        buf[off..off + 4].copy_from_slice(&[0x80, 0x00, 0x00, 0x00]);
    }

    // Light only the requested batch slots.
    for entry in &batch.entries {
        let off = 512 + entry.slot.as_usize() * 4;
        buf[off] = 0x80;
        buf[off + 1] = entry.color.r;
        buf[off + 2] = entry.color.g;
        buf[off + 3] = entry.color.b;
    }

    // Activate User mode (0x80) at preset index 19 (304..320) and chunk 17 active (1088..1104).
    let mut rec = [0u8; 16];
    rec.copy_from_slice(&buf[304..320]);
    rec[0] = 0x80;
    rec[9] = brightness.get();
    rec[14..16].copy_from_slice(&TAIL_MAGIC);
    buf[304..320].copy_from_slice(&rec);
    buf[1088..1104].copy_from_slice(&rec);

    validation::ensure_valid(TableId::Lighting, &buf)?;
    Ok(buf)
}

fn is_valid_lighting_backup_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    fs::read(path).is_ok_and(|raw| validation::validate_table(TableId::Lighting, &raw).valid)
}

/// Atomically save a validated 1152-byte original lighting table, preserving any existing valid backup unless `overwrite` is `true`.
pub fn save_original_lighting(
    data: &[u8; 1152],
    backup_path: impl AsRef<Path>,
    overwrite: bool,
) -> Result<(PathBuf, bool), ProbeError> {
    validation::ensure_valid(TableId::Lighting, data)?;
    let target = backup_path.as_ref().to_path_buf();

    if target.exists() {
        if target.is_dir() {
            return Err(ProbeError::Io(std::io::Error::new(
                std::io::ErrorKind::IsADirectory,
                format!("Backup path is a directory: {}", target.display()),
            )));
        }
        if !overwrite && is_valid_lighting_backup_file(&target) {
            return Ok((target, false));
        }
    }

    atomic_write(&target, data)?;
    Ok((target, true))
}

fn to_lighting_array(raw: &[u8]) -> Result<[u8; 1152], ProbeError> {
    let arr: [u8; 1152] = raw
        .try_into()
        .map_err(|_| ProtocolError::InvalidPayloadSize {
            table: TableId::Lighting,
            expected: TableId::Lighting.size(),
            actual: raw.len(),
        })?;
    Ok(arr)
}

/// Save original lighting backup, build probe table, and flash `0x13`.
///
/// Uses a `.probe-hash` sidecar alongside `backup_path` to distinguish multi-batch
/// probing in the same session (which preserves the original backup) from a later
/// session after the user changed their keyboard lighting (which refreshes the
/// backup with the new lighting instead of keeping a stale old backup).
pub fn light_probe_batch<D: TableDevice>(
    dev: &mut D,
    batch: &ProbeBatch,
    brightness: Brightness,
    backup_path: impl AsRef<Path>,
) -> Result<(PathBuf, [u8; 1152]), ProbeError> {
    let backup_ref = backup_path.as_ref();
    let current_raw = dev.read_table(TableId::Lighting)?;
    let current = to_lighting_array(&current_raw)?;
    let probe_payload = build_probe_lighting(&current, batch, brightness)?;

    // Preserve an existing valid recovery backup ONLY when the device's current lighting
    // matches our last probe payload checksum sidecar (i.e. sequential batches of one session).
    // If the user changed their keyboard's lighting in a later session, overwrite the stale
    // backup so restore never rolls back their newer lighting.
    let preserve_existing =
        is_valid_lighting_backup_file(backup_ref) && sidecar_matches_current(backup_ref, &current);
    let (saved_path, _) = save_original_lighting(&current, backup_ref, !preserve_existing)?;

    // Re-read and verify saved recovery backup on disk before flashing 0x13.
    let persisted = fs::read(&saved_path)?;
    validation::ensure_valid(TableId::Lighting, &persisted)?;

    dev.write_table(TableId::Lighting, &probe_payload, false)?;

    // Record the flashed probe payload's fingerprint so subsequent batches preserve `saved_path`.
    let sidecar = probe_hash_sidecar_path(&saved_path);
    let digest = format!("{}\n", lighting_fingerprint(&probe_payload));
    atomic_write(&sidecar, digest.as_bytes())?;

    Ok((saved_path, probe_payload))
}

/// Restore original `0x12` lighting from the recovery backup file (diff-only + read-back verified).
pub fn restore_probe_lighting<D: TableDevice>(
    dev: &mut D,
    backup_path: impl AsRef<Path>,
    remove_backup: bool,
) -> Result<(bool, [u8; 1152]), ProbeError> {
    let target = backup_path.as_ref();
    if !target.is_file() {
        return Err(ProbeError::BackupNotFound(target.to_path_buf()));
    }

    let raw = fs::read(target)?;
    validation::ensure_valid(TableId::Lighting, &raw)?;
    let backup = to_lighting_array(&raw)?;

    let current = dev.read_table(TableId::Lighting)?;
    let wrote = if current.as_slice() == backup.as_slice() {
        false
    } else {
        dev.write_table(TableId::Lighting, &backup, true)?;
        true
    };

    if remove_backup {
        let _ = fs::remove_file(target);
        let _ = fs::remove_file(probe_hash_sidecar_path(target));
    }

    Ok((wrote, backup))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::protocol::{DeviceTables, MemoryDevice};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "c989m-core-probe-{tag}-{}-{}",
            std::process::id(),
            TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn palette_and_explicit_slot_batches() {
        assert_eq!(PROBE_PALETTE.len(), 6);
        assert_eq!(PROBE_PALETTE[0], ("RED", Rgb::new(0xFF, 0x00, 0x00)));
        assert_eq!(PROBE_PALETTE[2], ("BLUE", Rgb::new(0x00, 0x44, 0xFF)));
        assert_eq!(PROBE_PALETTE[5], ("MAGENTA", Rgb::new(0xFF, 0x00, 0xFF)));

        // Deduplicates preserving order and chunks into batches of size 2
        let slots = [
            LedSlot::new(32).unwrap(),
            LedSlot::new(34).unwrap(),
            LedSlot::new(32).unwrap(),
            LedSlot::new(51).unwrap(),
        ];
        let batches = build_probe_batches_for_slots(&slots, 2).unwrap();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].index, 1);
        assert_eq!(batches[0].total_batches, 2);
        assert_eq!(batches[0].entries.len(), 2);
        assert_eq!(batches[0].entries[0].color_name, "RED");
        assert_eq!(batches[0].entries[1].color_name, "GREEN");
        assert_eq!(batches[1].entries.len(), 1);
        assert_eq!(batches[1].entries[0].slot.get(), 51);
        assert_eq!(batches[1].entries[0].color_name, "RED");

        // Invalid batch sizes / empty list rejected
        assert!(build_probe_batches_for_slots(&slots, 0).is_err());
        assert!(build_probe_batches_for_slots(&slots, 7).is_err());
        assert!(build_probe_batches_for_slots(&[], 6).is_err());
    }

    #[test]
    fn build_probe_lighting_preserves_presets_and_lights_only_batch() {
        let orig = *DeviceTables::demo_baseline().lighting();
        let slots = [
            LedSlot::new(32).unwrap(),
            LedSlot::new(34).unwrap(),
            LedSlot::new(51).unwrap(),
            LedSlot::new(100).unwrap(),
            LedSlot::new(101).unwrap(),
            LedSlot::new(122).unwrap(),
        ];
        let batch = build_probe_batches_for_slots(&slots, 6).unwrap().remove(0);

        let payload = build_probe_lighting(&orig, &batch, Brightness::new(4).unwrap()).unwrap();
        assert!(validation::validate_table(TableId::Lighting, &payload).valid);

        // Mode presets 0..18 and padding preserved verbatim
        assert_eq!(&payload[0..304], &orig[0..304]);
        assert_eq!(&payload[320..512], &orig[320..512]);
        assert_eq!(&payload[1104..1152], &[0u8; 48]);

        // Preset 19 and active chunk 17 are UserDefine (0x80) at brightness 4
        assert_eq!(&payload[304..320], &payload[1088..1104]);
        assert_eq!(payload[1088], 0x80);
        assert_eq!(payload[1088 + 9], 4);
        assert_eq!(&payload[1088 + 14..1088 + 16], &TAIL_MAGIC);

        // Previously lit WASD (39, 56, 57, 58) cleared to off
        for wasd in [39usize, 56, 57, 58] {
            assert_eq!(
                &payload[512 + wasd * 4..512 + wasd * 4 + 4],
                &[0x80, 0x00, 0x00, 0x00]
            );
        }

        // Batch slots have exact expected RGB with 0x80 prefix
        assert_eq!(
            &payload[512 + 32 * 4..512 + 32 * 4 + 4],
            &[0x80, 0xFF, 0x00, 0x00]
        );
        assert_eq!(
            &payload[512 + 51 * 4..512 + 51 * 4 + 4],
            &[0x80, 0x00, 0x44, 0xFF]
        );
        assert_eq!(
            &payload[512 + 122 * 4..512 + 122 * 4 + 4],
            &[0x80, 0xFF, 0x00, 0xFF]
        );

        // Brightness 0 and empty batch rejected
        assert!(build_probe_lighting(&orig, &batch, Brightness::new(0).unwrap()).is_err());
        let empty = ProbeBatch {
            index: 1,
            total_batches: 1,
            entries: Vec::new(),
        };
        assert!(build_probe_lighting(&orig, &empty, Brightness::new(5).unwrap()).is_err());
    }

    #[test]
    fn recovery_backup_never_overwritten_across_sequential_probes_and_restores_cleanly() {
        let dir = temp_dir("lifecycle");
        let backup_path = dir.join("nested").join("probe-restore-0x12.bin");

        let mut dev = MemoryDevice::demo();
        let orig = *dev.tables().lighting();

        let b1 = build_probe_batches_for_slots(&[LedSlot::new(32).unwrap()], 6)
            .unwrap()
            .remove(0);
        let b2 = build_probe_batches_for_slots(&[LedSlot::new(34).unwrap()], 6)
            .unwrap()
            .remove(0);

        // First probe saves original backup & flashes batch 1
        let (path1, payload1) =
            light_probe_batch(&mut dev, &b1, Brightness::new(5).unwrap(), &backup_path).unwrap();
        assert_eq!(path1, backup_path);
        assert_eq!(fs::read(&backup_path).unwrap().as_slice(), &orig);
        assert_eq!(dev.tables().lighting(), &payload1);
        assert_eq!(dev.writes().len(), 1);

        // Second probe MUST preserve original backup (not overwrite with batch 1!)
        let (_, payload2) =
            light_probe_batch(&mut dev, &b2, Brightness::new(5).unwrap(), &backup_path).unwrap();
        assert_eq!(fs::read(&backup_path).unwrap().as_slice(), &orig);
        assert_eq!(dev.tables().lighting(), &payload2);
        assert_eq!(dev.writes().len(), 2);

        // save_original_lighting returns (path, false) when valid backup exists & overwrite=false
        let (_, wrote_new) = save_original_lighting(&payload2, &backup_path, false).unwrap();
        assert!(!wrote_new);
        assert_eq!(fs::read(&backup_path).unwrap().as_slice(), &orig);

        // Restore flashes original bytes and keeps backup when remove_backup=false
        dev.clear_log();
        let (wrote, restored) = restore_probe_lighting(&mut dev, &backup_path, false).unwrap();
        assert!(wrote);
        assert_eq!(restored, orig);
        assert_eq!(dev.tables().lighting(), &orig);
        assert_eq!(dev.writes().len(), 1);
        assert!(backup_path.is_file());

        // Second restore when already matching skips write (0 writes) and removes backup + sidecar when requested
        dev.clear_log();
        let (wrote_again, _) = restore_probe_lighting(&mut dev, &backup_path, true).unwrap();
        assert!(!wrote_again);
        assert_eq!(dev.writes(), []);
        assert!(!backup_path.exists());
        assert!(!probe_hash_sidecar_path(&backup_path).exists());

        // Missing backup returns BackupNotFound
        assert!(matches!(
            restore_probe_lighting(&mut dev, &backup_path, false),
            Err(ProbeError::BackupNotFound(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn demo_backup_path_is_separate_and_sidecar_refreshes_stale_backup_after_external_lighting_change()
     {
        assert_ne!(default_backup_path(), demo_backup_path());
        assert!(
            demo_backup_path()
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| name.contains(".demo."))
        );

        let dir = temp_dir("stale-sidecar");
        let backup_path = dir.join("probe-restore-0x12.bin");
        let sidecar_path = probe_hash_sidecar_path(&backup_path);

        let mut dev = MemoryDevice::demo();
        let lighting_a = *dev.tables().lighting();
        let b1 = build_probe_batches_for_slots(&[LedSlot::new(32).unwrap()], 6)
            .unwrap()
            .remove(0);

        // Session 1: probes lighting A, creating backup(A) + sidecar(probe1).
        light_probe_batch(&mut dev, &b1, Brightness::new(5).unwrap(), &backup_path).unwrap();
        assert_eq!(fs::read(&backup_path).unwrap().as_slice(), &lighting_a);
        assert!(sidecar_path.is_file());

        // Later session: user manually changes keyboard lighting to B without restoring the old probe backup.
        let mut lighting_b = lighting_a;
        lighting_b[512 + 39 * 4 + 1] = 0x11;
        lighting_b[512 + 39 * 4 + 2] = 0x22;
        lighting_b[512 + 39 * 4 + 3] = 0x33;
        dev.write_table(TableId::Lighting, &lighting_b, false)
            .unwrap();

        // Session 2: next probe sees current lighting B != sidecar(probe1), so it saves B (not stale A!).
        let b2 = build_probe_batches_for_slots(&[LedSlot::new(34).unwrap()], 6)
            .unwrap()
            .remove(0);
        light_probe_batch(&mut dev, &b2, Brightness::new(4).unwrap(), &backup_path).unwrap();
        assert_eq!(fs::read(&backup_path).unwrap().as_slice(), &lighting_b);

        // Restoring now restores B, preserving the user's newer lighting!
        let (wrote, restored) = restore_probe_lighting(&mut dev, &backup_path, true).unwrap();
        assert!(wrote);
        assert_eq!(restored, lighting_b);
        assert!(!backup_path.exists());
        assert!(!sidecar_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_groups_match_keymap_and_filter_inferred() {
        for group in ProbeGroup::ALL {
            assert_eq!(ProbeGroup::parse(group.name()).unwrap(), group);
        }
        assert!(ProbeGroup::parse("nonexistent").is_err());

        let batches = build_probe_batches(ProbeGroup::Uncertain, 6, false).unwrap();
        assert_eq!(batches.len(), 0);

        let numpad = build_probe_batches(ProbeGroup::Numpad, 6, false).unwrap();
        assert_eq!(numpad.len(), 3);
        assert_eq!(numpad[0].entries.len(), 6);
        assert_eq!(numpad[1].entries.len(), 6);
        assert_eq!(numpad[2].entries.len(), 5);

        // Row 2 is 100% LED-verified, so only_inferred yields 0 batches.
        let row2_all = build_probe_batches(ProbeGroup::Row2, 6, false).unwrap();
        let row2_inf = build_probe_batches(ProbeGroup::Row2, 6, true).unwrap();
        assert_eq!(row2_all.len(), 3);
        assert_eq!(row2_inf.len(), 0);

        // Row 5 (including LEFT = 99) is now 100% LED-verified, so only_inferred yields 0 batches.
        let row5_all = build_probe_batches(ProbeGroup::Row5, 6, false).unwrap();
        let row5_inf = build_probe_batches(ProbeGroup::Row5, 6, true).unwrap();
        assert!(
            row5_all
                .iter()
                .flat_map(|b| b.entries.iter().map(|e| e.label.as_str()))
                .any(|label| label == "LEFT")
        );
        assert_eq!(row5_inf.len(), 0);

        // All 114 / 114 mapped LED slots are hardware-verified (0 Inferred).
        let all_led_count: usize = build_probe_batches(ProbeGroup::All, 6, false)
            .unwrap()
            .iter()
            .map(|b| b.entries.len())
            .sum();
        let inf_led_count: usize = build_probe_batches(ProbeGroup::Inferred, 6, false)
            .unwrap()
            .iter()
            .map(|b| b.entries.len())
            .sum();
        assert_eq!(all_led_count, 114);
        assert_eq!(inf_led_count, 0);
        assert_eq!(all_led_count - inf_led_count, keymap::led_verified_count());
        assert_eq!(keymap::led_verified_count(), 114);
    }
}
