//! Low-level SONiX HID Feature Report wire protocol, transports, and table models.
//!
//! Hardware provenance notice (*Works On My Machine / YMMV*): all runtime opcodes (`04 18`,
//! `04 05`, `04 10`–`04 27`, `04 02`, `04 f0`), internal `SN32F248B` NOR flash offsets
//! (`0x9000..0xA6BF`), and dual-PID USB discovery (`0c45:8006` runtime + `0c45:7040` Mask-ROM
//! ISP recovery) were proven on a single retail Cloud Nine C989M unit (`0c45:8006`, `v1.82.0.0`).

use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::firmware::{FIRMWARE_PAGE_SIZE, FirmwareError, IspTransport, OEM_ENTER_ISP_MAGIC};

// USB identity: observed on one retail C989M (`0c45:8006`, firmware `v1.82.0.0`, YMMV).
/// SONiX USB Vendor ID.
pub const VID_SONIX: u16 = 0x0C45;
/// Cloud Nine C989M (ErgoFS) runtime USB Product ID (single tested unit, `v1.82.0.0`).
pub const PID_C989M: u16 = 0x8006;
/// Sibling Cloud Nine C989 USB Product ID accepted in firmware descriptors (never hardware-tested).
pub const PID_C989M_ALT: u16 = 0x8009;
/// Cold-boot SONiX `SN32F248B` Mask-ROM ISP recovery USB Product ID (observed on the same unit).
pub const PID_SONIX_BOOTROM: u16 = 0x7040;
/// USB HID configuration interface (`if00`).
pub const CONFIG_INTERFACE: i32 = 0;
/// Fixed SONiX feature report payload length in bytes (excluding leading Report ID `0x00`).
pub const PACKET_SIZE: usize = 64;
/// Required inter-packet pacing delay in milliseconds (empirically safe on `v1.82.0.0`, YMMV).
pub const PACKET_PACING_MS: u64 = 20;
/// Read-only runtime Device Info opcode (`04 05`, `2` chunks = `128 B` @ `0x9000`; `v1.82.0.0`).
pub const OP_READ_DEVICE_INFO: u8 = 0x05;
/// Fixed 64-byte chunk count for [`OP_READ_DEVICE_INFO`] (`128 B`).
pub const DEVICE_INFO_CHUNKS: u8 = 2;
/// Expected 4-byte header at `0x9000..0x9004` in [`OP_READ_DEVICE_INFO`] (seen on `v1.82.0.0`).
pub const DEVICE_INFO_HEADER: [u8; 4] = [0x40, 0x30, 0x00, 0x00];
/// Environment flag signalling that an outer wrapper already holds `c989mctl.lock` (`SR-11`).
pub const LOCK_HELD_ENV: &str = "C989M_LOCK_HELD";

/// Default `128 B` Device Info block served by [`MockHidTransport`] (`0c45:8006`, BCD `0x0182`).
const fn default_device_info_block() -> [u8; PACKET_SIZE * 2] {
    let mut block = [0u8; PACKET_SIZE * 2];
    let head = [
        0x40, 0x30, 0x00, 0x00, 0x45, 0x0C, 0x06, 0x80, 0x82, 0x01, 0xFF, 0xFF,
    ];
    let mut i = 0;
    while i < head.len() {
        block[i] = head[i];
        i += 1;
    }
    block
}
/// Two-byte tail marker (`0xAA 0x55`) used by table and lighting records.
pub const TAIL_MAGIC: [u8; 2] = [0xAA, 0x55];

/// USB attachment mode of the discovered Cloud Nine C989M / SONiX controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceMode {
    /// Normal runtime keyboard firmware (`0c45:8006` `if00`).
    Runtime,
    /// Cold-boot SONiX `SN32F248B` Mask-ROM ISP recovery mode (`0c45:7040` `if00`).
    BootRomRecovery,
}

/// 16-bit Binary-Coded Decimal firmware version (e.g. `0x0182` -> `"1.82"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BcdVersion(pub u16);

impl BcdVersion {
    /// Retail C989M baseline firmware version `1.82` (`0x0182`).
    pub const V1_82: Self = Self(0x0182);

    /// Construct a `BcdVersion` from a raw 16-bit BCD value.
    pub const fn new(raw: u16) -> Self {
        Self(raw)
    }

    /// Raw 16-bit BCD integer (`0x0182`).
    pub const fn raw(self) -> u16 {
        self.0
    }
}

impl fmt::Display for BcdVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:x}.{:02x}", self.0 >> 8, self.0 & 0xFF)
    }
}

/// Parsed `128 B` runtime Device Info block (`04 05` @ `0x9000..0x907F`) and USB `bcdDevice`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfoReport {
    /// `04 05` header bytes `[0..4]` (`40 30 00 00`).
    pub header: [u8; 4],
    /// Little-endian Vendor ID at `0x9004..0x9005` (`0x0C45`).
    pub vid: u16,
    /// Little-endian Product ID at `0x9006..0x9007` (`0x8006`).
    pub pid: u16,
    /// Little-endian BCD version at `0x9008..0x9009` (`0x0182` -> `1.82`).
    pub bcd_version: BcdVersion,
    /// Optional USB descriptor `bcdDevice` from `hidapi::DeviceInfo::release_number()` / sysfs.
    pub usb_bcd_device: Option<BcdVersion>,
}

impl DeviceInfoReport {
    /// Cross-check `04 05` BCD against USB `bcdDevice` (`None` when `bcdDevice` is unavailable).
    pub fn usb_bcd_matches(&self) -> Option<bool> {
        self.usb_bcd_device.map(|usb| usb == self.bcd_version)
    }

    /// `true` when the block reports a Cloud Nine C989M identity (`0c45:8006` or `0c45:8009`).
    pub const fn is_c989m_identity(&self) -> bool {
        self.vid == VID_SONIX && (self.pid == PID_C989M || self.pid == PID_C989M_ALT)
    }
}

const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Identifier for one of the 5 verified C989M onboard flash tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TableId {
    /// Top layer keymap (`0x10`/`0x11`, 10 chunks, 640 B).
    Top,
    /// Lighting presets, active record & 144 per-key LEDs (`0x12`/`0x13`, 18 chunks, 1152 B).
    Lighting,
    /// System settings (`0x16`/`0x17`, 1 chunk, 64 B).
    Settings,
    /// Smart Wheel 4-slot configuration (`0x24`/`0x25`, 1 chunk, 64 B).
    Wheel,
    /// Fn layer keymap (`0x26`/`0x27`, 10 chunks, 640 B).
    Fn,
}

impl TableId {
    /// All 5 onboard tables in canonical order.
    pub const ALL: [Self; 5] = [
        Self::Top,
        Self::Lighting,
        Self::Settings,
        Self::Wheel,
        Self::Fn,
    ];

    /// Return the static wire protocol specification for this table.
    pub const fn spec(self) -> &'static TableSpec {
        match self {
            Self::Top => &TABLES[0],
            Self::Lighting => &TABLES[1],
            Self::Settings => &TABLES[2],
            Self::Wheel => &TABLES[3],
            Self::Fn => &TABLES[4],
        }
    }

    /// Canonical lowercase table name (`"top"`, `"lighting"`, `"settings"`, `"wheel"`, `"fn"`).
    pub const fn name(self) -> &'static str {
        self.spec().name
    }

    /// Canonical backup filename (`"top_0x10.bin"`, etc.).
    pub const fn filename(self) -> &'static str {
        self.spec().filename
    }

    /// Exact payload byte size (`chunks * 64`).
    pub const fn size(self) -> usize {
        self.spec().size()
    }

    /// Parse a canonical table name (case-insensitive).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "top" => Some(Self::Top),
            "lighting" => Some(Self::Lighting),
            "settings" => Some(Self::Settings),
            "wheel" => Some(Self::Wheel),
            "fn" => Some(Self::Fn),
            _ => None,
        }
    }

    /// Infer a table identifier from a canonical backup filename.
    pub fn from_filename(filename: &str) -> Option<Self> {
        match filename {
            "top_0x10.bin" => Some(Self::Top),
            "lighting_0x12.bin" => Some(Self::Lighting),
            "settings_0x16.bin" => Some(Self::Settings),
            "wheel_0x24.bin" => Some(Self::Wheel),
            "fn_0x26.bin" => Some(Self::Fn),
            _ => None,
        }
    }

    /// Look up a table by its read opcode.
    pub const fn from_read_op(op: u8) -> Option<Self> {
        match op {
            0x10 => Some(Self::Top),
            0x12 => Some(Self::Lighting),
            0x16 => Some(Self::Settings),
            0x24 => Some(Self::Wheel),
            0x26 => Some(Self::Fn),
            _ => None,
        }
    }

    /// Look up a table by its write opcode.
    pub const fn from_write_op(op: u8) -> Option<Self> {
        match op {
            0x11 => Some(Self::Top),
            0x13 => Some(Self::Lighting),
            0x17 => Some(Self::Settings),
            0x25 => Some(Self::Wheel),
            0x27 => Some(Self::Fn),
            _ => None,
        }
    }
}

impl fmt::Display for TableId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Static wire protocol descriptor for an onboard flash table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableSpec {
    /// Table identifier.
    pub id: TableId,
    /// Canonical lowercase name.
    pub name: &'static str,
    /// Canonical backup `.bin` filename.
    pub filename: &'static str,
    /// SONiX read opcode (`04 <read_op>`).
    pub read_op: u8,
    /// SONiX write opcode (`04 <write_op>`).
    pub write_op: u8,
    /// Fixed number of 64-byte chunks.
    pub chunks: u8,
    /// Byte offset of table-level `0xAA 0x55` tail marker, or `None` for lighting per-record tails.
    pub tail_offset: Option<usize>,
}

impl TableSpec {
    /// Exact payload length in bytes (`chunks * 64`).
    pub const fn size(&self) -> usize {
        (self.chunks as usize) * PACKET_SIZE
    }
}

/// Canonical specifications for all 5 onboard flash tables.
pub const TABLES: [TableSpec; 5] = [
    TableSpec {
        id: TableId::Top,
        name: "top",
        filename: "top_0x10.bin",
        read_op: 0x10,
        write_op: 0x11,
        chunks: 10,
        tail_offset: Some(638),
    },
    TableSpec {
        id: TableId::Lighting,
        name: "lighting",
        filename: "lighting_0x12.bin",
        read_op: 0x12,
        write_op: 0x13,
        chunks: 18,
        tail_offset: None,
    },
    TableSpec {
        id: TableId::Settings,
        name: "settings",
        filename: "settings_0x16.bin",
        read_op: 0x16,
        write_op: 0x17,
        chunks: 1,
        tail_offset: Some(62),
    },
    TableSpec {
        id: TableId::Wheel,
        name: "wheel",
        filename: "wheel_0x24.bin",
        read_op: 0x24,
        write_op: 0x25,
        chunks: 1,
        tail_offset: Some(62),
    },
    TableSpec {
        id: TableId::Fn,
        name: "fn",
        filename: "fn_0x26.bin",
        read_op: 0x26,
        write_op: 0x27,
        chunks: 10,
        tail_offset: Some(638),
    },
];

/// Compute the SONiX 16-bit little-endian byte-sum checksum.
pub fn checksum16(payload: &[u8]) -> u16 {
    payload
        .iter()
        .fold(0u16, |acc, &byte| acc.wrapping_add(u16::from(byte)))
}

/// Named options controlling profile apply and backup restore operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyOptions {
    /// Preview changes without flashing SPI memory.
    pub dry_run: bool,
    /// Read back each written table and verify byte-for-byte equality.
    pub verify_readback: bool,
    /// Flash even when bytes already match the device (default `false` for flash wear safety).
    pub force_all: bool,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            verify_readback: true,
            force_all: false,
        }
    }
}

/// Errors returned by the wire protocol, transport, or device transaction layer.
#[derive(Debug, Error)]
pub enum ProtocolError {
    /// Cloud Nine C989M (`0c45:8006` `if00`) was not found on USB/HID.
    #[error("Cloud Nine C989M (0c45:8006 if00) not found")]
    DeviceNotFound,
    /// Operating system denied access to `/dev/hidraw*`.
    #[error("Permission denied opening HID device: {0}")]
    PermissionDenied(String),
    /// Underlying HIDAPI error.
    #[error("HID transport error: {0}")]
    Hid(String),
    /// Device disconnected mid-transaction.
    #[error("Device disconnected: {0}")]
    Disconnected(String),
    /// Timed out waiting for the shared `c989mctl.lock` advisory lock.
    #[error("Timed out acquiring HID lock at {0}")]
    LockTimeout(PathBuf),
    /// Payload size did not match the table's compile-time chunk count.
    #[error("Invalid payload size for '{table}': expected {expected}B, got {actual}B")]
    InvalidPayloadSize {
        /// Target table.
        table: TableId,
        /// Expected exact size in bytes.
        expected: usize,
        /// Actual provided size in bytes.
        actual: usize,
    },
    /// Pre-flight structural validation rejected a payload before any HID write.
    #[error("Validation failed for '{table}': {}", errors.join("; "))]
    ValidationFailed {
        /// Target table.
        table: TableId,
        /// Validation error descriptions.
        errors: Vec<String>,
    },
    /// `04 18` session open did not return `04 18 00 01`.
    #[error("Session open (04 18) failed: {:02x?}", .0)]
    SessionOpenFailed([u8; 8]),
    /// Device NACKed a table read command.
    #[error("Read NACK on '{table}': {reply:02x?}")]
    ReadNack {
        /// Target table.
        table: TableId,
        /// First 8 bytes of the reply packet.
        reply: [u8; 8],
    },
    /// Device did not ACK `04 <write_op>`.
    #[error("Write select failed on '{table}': {reply:02x?}")]
    WriteSelectFailed {
        /// Target table.
        table: TableId,
        /// First 8 bytes of the reply packet.
        reply: [u8; 8],
    },
    /// `04 02` verify command did not return `04 02 00 01`.
    #[error("Verify command (04 02) failed on '{table}': {reply:02x?}")]
    VerifyCommandFailed {
        /// Target table.
        table: TableId,
        /// First 8 bytes of the reply packet.
        reply: [u8; 8],
    },
    /// `04 02` 16-bit checksum disagreed with local payload sum (commit aborted before `04 f0`).
    #[error("Checksum mismatch on '{table}': device=0x{device:04x}, local=0x{local:04x}")]
    ChecksumMismatch {
        /// Target table.
        table: TableId,
        /// Checksum reported by the keyboard.
        device: u16,
        /// Checksum computed locally.
        local: u16,
    },
    /// `04 f0` flash commit did not return `04 f0 00 01`.
    #[error("Commit (04 f0) failed on '{table}': {reply:02x?}")]
    CommitFailed {
        /// Target table.
        table: TableId,
        /// First 8 bytes of the reply packet.
        reply: [u8; 8],
    },
    /// Post-commit read-back did not match the written payload.
    #[error(
        "Read-back mismatch on '{table}': {mismatched_bytes} byte(s) differ (first at {first_offset}, expected sum=0x{expected_sum:04x}, got sum=0x{actual_sum:04x})"
    )]
    ReadbackMismatch {
        /// Target table.
        table: TableId,
        /// Count of differing bytes.
        mismatched_bytes: usize,
        /// Offset of the first mismatching byte.
        first_offset: usize,
        /// Local expected checksum.
        expected_sum: u16,
        /// Read-back checksum.
        actual_sum: u16,
    },
    /// Runtime `04 18` table operation attempted while device is in `0c45:7040` Mask-ROM recovery mode.
    #[error(
        "Runtime 04 18 table commands are unavailable in BootROM ISP Recovery Mode (0c45:7040)"
    )]
    BootRomModeUnsupported,
    /// `04 05` Device Info report failed header, NACK, or checksum validation.
    #[error("Invalid 04 05 Device Info report: {0}")]
    InvalidDeviceInfo(String),
    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Complete, fixed-size snapshot of all 5 C989M onboard flash tables (2,560 bytes total).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTables {
    top: [u8; 640],
    lighting: [u8; 1152],
    settings: [u8; 64],
    wheel: [u8; 64],
    fn_layer: [u8; 640],
}

impl Default for DeviceTables {
    fn default() -> Self {
        Self::blank_valid()
    }
}

impl DeviceTables {
    /// Construct structurally valid blank default tables with all `0xAA 0x55` tails and headers.
    pub fn blank_valid() -> Self {
        let mut top = [0u8; 640];
        top[638..640].copy_from_slice(&TAIL_MAGIC);

        let mut lighting = [0u8; 1152];
        for idx in 0..20usize {
            let off = idx * 16;
            lighting[off] = if idx == 19 { 0x80 } else { (idx + 1) as u8 };
            lighting[off + 14..off + 16].copy_from_slice(&TAIL_MAGIC);
        }
        for slot in 0..144usize {
            lighting[512 + slot * 4] = 0x80;
        }
        let mut first_preset = [0u8; 16];
        first_preset.copy_from_slice(&lighting[0..16]);
        lighting[1088..1104].copy_from_slice(&first_preset);

        let mut settings = [0u8; 64];
        settings[62..64].copy_from_slice(&TAIL_MAGIC);

        let mut wheel = [0u8; 64];
        wheel[62..64].copy_from_slice(&TAIL_MAGIC);

        let mut fn_layer = [0u8; 640];
        fn_layer[638..640].copy_from_slice(&TAIL_MAGIC);

        Self {
            top,
            lighting,
            settings,
            wheel,
            fn_layer,
        }
    }

    /// Construct demo baseline tables bundled from the repository's `backups/*.bin` fixtures.
    pub fn demo_baseline() -> Self {
        let top = *include_bytes!("../../../../backups/top_0x10.bin");
        let lighting = *include_bytes!("../../../../backups/lighting_0x12.bin");
        let settings = *include_bytes!("../../../../backups/settings_0x16.bin");
        let wheel = *include_bytes!("../../../../backups/wheel_0x24.bin");
        let fn_layer = *include_bytes!("../../../../backups/fn_0x26.bin");
        Self {
            top,
            lighting,
            settings,
            wheel,
            fn_layer,
        }
    }

    /// Load tables from a backup directory containing `top_0x10.bin`, etc.
    pub fn from_backup_dir(dir: impl AsRef<Path>) -> Result<Self, ProtocolError> {
        let root = dir.as_ref();
        let mut tables = Self::blank_valid();
        for id in TableId::ALL {
            let path = root.join(id.filename());
            if path.is_file() {
                let raw = std::fs::read(&path)?;
                tables.set_table(id, &raw)?;
            }
        }
        Ok(tables)
    }

    /// Borrow a table's raw byte slice.
    pub fn table(&self, id: TableId) -> &[u8] {
        match id {
            TableId::Top => &self.top,
            TableId::Lighting => &self.lighting,
            TableId::Settings => &self.settings,
            TableId::Wheel => &self.wheel,
            TableId::Fn => &self.fn_layer,
        }
    }

    /// Mutably borrow a table's raw byte slice.
    pub fn table_mut(&mut self, id: TableId) -> &mut [u8] {
        match id {
            TableId::Top => &mut self.top,
            TableId::Lighting => &mut self.lighting,
            TableId::Settings => &mut self.settings,
            TableId::Wheel => &mut self.wheel,
            TableId::Fn => &mut self.fn_layer,
        }
    }

    /// Replace a table's contents after checking exact payload length.
    pub fn set_table(&mut self, id: TableId, data: &[u8]) -> Result<(), ProtocolError> {
        let expected = id.size();
        if data.len() != expected {
            return Err(ProtocolError::InvalidPayloadSize {
                table: id,
                expected,
                actual: data.len(),
            });
        }
        self.table_mut(id).copy_from_slice(data);
        Ok(())
    }

    /// Borrow the 640-byte Top layer keymap table.
    pub const fn top(&self) -> &[u8; 640] {
        &self.top
    }

    /// Mutably borrow the 640-byte Top layer keymap table.
    pub const fn top_mut(&mut self) -> &mut [u8; 640] {
        &mut self.top
    }

    /// Borrow the 1152-byte Lighting table.
    pub const fn lighting(&self) -> &[u8; 1152] {
        &self.lighting
    }

    /// Mutably borrow the 1152-byte Lighting table.
    pub const fn lighting_mut(&mut self) -> &mut [u8; 1152] {
        &mut self.lighting
    }

    /// Borrow the 64-byte Settings table.
    pub const fn settings(&self) -> &[u8; 64] {
        &self.settings
    }

    /// Mutably borrow the 64-byte Settings table.
    pub const fn settings_mut(&mut self) -> &mut [u8; 64] {
        &mut self.settings
    }

    /// Borrow the 64-byte Smart Wheel table.
    pub const fn wheel(&self) -> &[u8; 64] {
        &self.wheel
    }

    /// Mutably borrow the 64-byte Smart Wheel table.
    pub const fn wheel_mut(&mut self) -> &mut [u8; 64] {
        &mut self.wheel
    }

    /// Borrow the 640-byte Fn layer keymap table.
    pub const fn fn_layer(&self) -> &[u8; 640] {
        &self.fn_layer
    }

    /// Mutably borrow the 640-byte Fn layer keymap table.
    pub const fn fn_layer_mut(&mut self) -> &mut [u8; 640] {
        &mut self.fn_layer
    }
}

/// RAII advisory file lock guard for serializing HID sessions with `c989mctl` / `c989m-hook.sh`.
///
/// Automatically unlocks when dropped, ensuring early `?` error returns never leak locks.
#[derive(Debug)]
pub struct HidLockGuard {
    file: File,
}

/// Parse a `C989M_LOCK_HELD` environment value (`"1"` means an outer wrapper holds the lock).
fn lock_held_env_value(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

fn begin_locked_transaction_with_env(
    lock_held: bool,
    env_value: Option<&str>,
    path: &Path,
    timeout: Duration,
) -> Result<Option<HidLockGuard>, ProtocolError> {
    if lock_held || lock_held_env_value(env_value) {
        return Ok(None);
    }
    HidLockGuard::acquire(path, timeout).map(Some)
}

/// Shared per-transaction lock policy for live and mock transports (`SR-11`).
///
/// Returns `Ok(None)` without touching the lockfile when `lock_held` is set (outer
/// transaction-spanning [`HidLockGuard`]) or `C989M_LOCK_HELD=1` is exported.
fn begin_locked_transaction(
    lock_held: bool,
    path: &Path,
    timeout: Duration,
) -> Result<Option<HidLockGuard>, ProtocolError> {
    let env_val = std::env::var(LOCK_HELD_ENV).ok();
    begin_locked_transaction_with_env(lock_held, env_val.as_deref(), path, timeout)
}

impl HidLockGuard {
    /// Resolve the shared advisory lockfile path (`$C989M_LOCK_FILE`, `$XDG_RUNTIME_DIR/c989mctl.lock`, or per-UID `/tmp/c989mctl-<uid>.lock`).
    pub fn default_lock_path() -> PathBuf {
        platform::default_lock_path()
    }

    /// `true` when `C989M_LOCK_HELD=1` signals that an outer wrapper already holds the lock.
    pub fn lock_held_externally() -> bool {
        lock_held_env_value(std::env::var(LOCK_HELD_ENV).ok().as_deref())
    }

    /// Acquire the default shared lockfile with the default `5 s` timeout.
    pub fn acquire_default() -> Result<Self, ProtocolError> {
        Self::acquire(&Self::default_lock_path(), DEFAULT_LOCK_TIMEOUT)
    }

    /// Acquire a transaction-spanning lock for a multi-step operation (e.g. firmware update).
    ///
    /// Returns `Ok(None)` when `C989M_LOCK_HELD=1` (outer wrapper already holds the `flock`), so
    /// nested callers never deadlock; otherwise holds the default lockfile until dropped (`SR-11`).
    pub fn acquire_transaction() -> Result<Option<Self>, ProtocolError> {
        begin_locked_transaction(false, &Self::default_lock_path(), DEFAULT_LOCK_TIMEOUT)
    }

    /// Acquire an exclusive advisory lock on `path`, polling with `File::try_lock` until `timeout`.
    pub fn acquire(path: &Path, timeout: Duration) -> Result<Self, ProtocolError> {
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && meta.file_type().is_symlink()
        {
            return Err(ProtocolError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Refusing to open symlink lock file: {}", path.display()),
            )));
        }

        let mut opts = OpenOptions::new();
        opts.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(path)?;
        if !file.metadata()?.is_file() {
            return Err(ProtocolError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Lock path is not a regular file: {}", path.display()),
            )));
        }

        let deadline = Instant::now() + timeout;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file }),
                Err(TryLockError::WouldBlock) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(ProtocolError::LockTimeout(path.to_path_buf()));
                    }
                    let remaining = deadline.saturating_duration_since(now);
                    std::thread::sleep(remaining.min(LOCK_POLL_INTERVAL));
                }
                Err(TryLockError::Error(io_err)) => return Err(ProtocolError::Io(io_err)),
            }
        }
    }
}

impl Drop for HidLockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Low-level 64-byte HID Feature Report transport abstraction.
pub trait DeviceTransport: Send {
    /// Send a 64-byte HID Feature Report payload (transport prepends Report ID `0x00`).
    fn send_feature(&mut self, data64: &[u8; PACKET_SIZE]) -> Result<(), ProtocolError>;

    /// Receive a 64-byte HID Feature Report payload (transport strips leading Report ID `0x00`).
    fn get_feature(&mut self) -> Result<[u8; PACKET_SIZE], ProtocolError>;

    /// Acquire an optional RAII transaction lock for the duration of one table read or write.
    ///
    /// Defaults to a no-op so in-memory / mock transports do not touch the filesystem.
    fn begin_transaction(&mut self) -> Result<Option<HidLockGuard>, ProtocolError> {
        Ok(None)
    }

    /// Current attachment mode of the underlying transport (`Runtime` vs `BootRomRecovery`).
    fn mode(&self) -> DeviceMode {
        DeviceMode::Runtime
    }

    /// Optional USB descriptor `bcdDevice` reported by the OS/HID layer.
    fn usb_bcd_device(&self) -> Option<BcdVersion> {
        None
    }
}

/// High-level flash table device interface implemented by live and mock devices.
pub trait TableDevice: Send {
    /// Read a complete flash table with chunk-level progress callbacks.
    fn read_table_with_progress(
        &mut self,
        table: TableId,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Vec<u8>, ProtocolError>;

    /// Validate and write a complete flash table with chunk-level progress callbacks.
    fn write_table_with_progress(
        &mut self,
        table: TableId,
        payload: &[u8],
        verify_readback: bool,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), ProtocolError>;

    /// Read a complete flash table without progress callbacks.
    fn read_table(&mut self, table: TableId) -> Result<Vec<u8>, ProtocolError> {
        self.read_table_with_progress(table, &mut |_, _| {})
    }

    /// Validate and write a complete flash table without progress callbacks.
    fn write_table(
        &mut self,
        table: TableId,
        payload: &[u8],
        verify_readback: bool,
    ) -> Result<(), ProtocolError> {
        self.write_table_with_progress(table, payload, verify_readback, &mut |_, _| {})
    }

    /// Read all 5 flash tables into a `DeviceTables` snapshot.
    fn read_all(&mut self) -> Result<DeviceTables, ProtocolError> {
        self.read_all_with_progress(&mut |_, _, _| {})
    }

    /// Read all 5 flash tables with table and chunk progress reporting.
    fn read_all_with_progress(
        &mut self,
        on_progress: &mut dyn FnMut(TableId, usize, usize),
    ) -> Result<DeviceTables, ProtocolError> {
        let mut tables = DeviceTables::blank_valid();
        for id in TableId::ALL {
            let data = self.read_table_with_progress(id, &mut |step, total| {
                on_progress(id, step, total);
            })?;
            tables.set_table(id, &data)?;
        }
        Ok(tables)
    }
}

fn cmd_packet(head: &[u8]) -> [u8; PACKET_SIZE] {
    let mut pkt = [0u8; PACKET_SIZE];
    let n = head.len().min(PACKET_SIZE);
    pkt[..n].copy_from_slice(&head[..n]);
    pkt
}

const fn reply_prefix(pkt: &[u8; PACKET_SIZE]) -> [u8; 8] {
    [
        pkt[0], pkt[1], pkt[2], pkt[3], pkt[4], pkt[5], pkt[6], pkt[7],
    ]
}

/// SONiX wire protocol state machine running over any [`DeviceTransport`].
pub struct SonixDevice<T: DeviceTransport> {
    transport: T,
}

impl<T: DeviceTransport> SonixDevice<T> {
    /// Wrap a low-level transport in the SONiX transaction engine.
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Borrow the underlying transport.
    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// Mutably borrow the underlying transport.
    pub const fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Unwrap and return the underlying transport.
    pub fn into_inner(self) -> T {
        self.transport
    }

    /// Read the 2-chunk (`128 B`) runtime Device Info block (`04 05` @ `0x9000..0x907F`) and verify `04 02` byte-sum.
    pub fn read_device_info(&mut self) -> Result<DeviceInfoReport, ProtocolError> {
        if self.transport.mode() == DeviceMode::BootRomRecovery {
            return Err(ProtocolError::BootRomModeUnsupported);
        }
        let _lock = self.transport.begin_transaction()?;
        self.open_session()?;
        self.transport.send_feature(&cmd_packet(&[
            0x04,
            OP_READ_DEVICE_INFO,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            DEVICE_INFO_CHUNKS,
        ]))?;

        let expected_ack = cmd_packet(&[
            0x04,
            OP_READ_DEVICE_INFO,
            0x00,
            0x01,
            0x00,
            0x00,
            0x00,
            0x00,
            DEVICE_INFO_CHUNKS,
        ]);
        let first = self.transport.get_feature()?;
        if first[0] == 0x04
            && first[1] == OP_READ_DEVICE_INFO
            && first[3] == 0xFF
            && first[4..PACKET_SIZE].iter().all(|&b| b == 0)
        {
            return Err(ProtocolError::InvalidDeviceInfo(format!(
                "04 05 NACK: {:02x?}",
                reply_prefix(&first)
            )));
        }
        // Cold-boot v1.82.0.0 quirk: before the first completed 04 02 verify after power-on,
        // the MCU emits an explicit 64-byte 04 05 00 01 ... 02 ACK packet ahead of chunk 0.
        let chunk0 = if first == expected_ack {
            self.transport.get_feature()?
        } else {
            first
        };
        let chunk1 = self.transport.get_feature()?;

        let mut data = [0u8; PACKET_SIZE * 2];
        data[..PACKET_SIZE].copy_from_slice(&chunk0);
        data[PACKET_SIZE..].copy_from_slice(&chunk1);

        let verify = self.send_and_read_verify()?;
        if verify[0..4] != [0x04, 0x02, 0x00, 0x01] {
            return Err(ProtocolError::InvalidDeviceInfo(format!(
                "04 02 verify failed after 04 05: {:02x?}",
                reply_prefix(&verify)
            )));
        }
        let dev_sum = u16::from_le_bytes([verify[4], verify[5]]);
        let local_sum = checksum16(&data);
        if dev_sum != local_sum {
            return Err(ProtocolError::InvalidDeviceInfo(format!(
                "04 05 checksum mismatch: device=0x{dev_sum:04x}, local=0x{local_sum:04x}"
            )));
        }

        let header = [chunk0[0], chunk0[1], chunk0[2], chunk0[3]];
        if header != DEVICE_INFO_HEADER {
            return Err(ProtocolError::InvalidDeviceInfo(format!(
                "unexpected 04 05 header {header:02x?}, expected {DEVICE_INFO_HEADER:02x?}"
            )));
        }

        Ok(DeviceInfoReport {
            header,
            vid: u16::from_le_bytes([chunk0[4], chunk0[5]]),
            pid: u16::from_le_bytes([chunk0[6], chunk0[7]]),
            bcd_version: BcdVersion(u16::from_le_bytes([chunk0[8], chunk0[9]])),
            usb_bcd_device: self.transport.usb_bcd_device(),
        })
    }

    /// Resolve the live firmware version: `04 05` Device Info BCD, falling back to USB `bcdDevice`
    /// when `04 05` is unavailable or malformed (never sends `04 18` in `0c45:7040` BootROM mode).
    pub fn query_firmware_version(&mut self) -> Result<BcdVersion, ProtocolError> {
        if self.transport.mode() == DeviceMode::BootRomRecovery {
            return Err(ProtocolError::BootRomModeUnsupported);
        }
        match self.read_device_info() {
            Ok(info) => Ok(info.bcd_version),
            Err(
                err @ (ProtocolError::InvalidDeviceInfo(_)
                | ProtocolError::SessionOpenFailed(_)
                | ProtocolError::Hid(_)),
            ) => self.transport.usb_bcd_device().ok_or(err),
            Err(err) => Err(err),
        }
    }

    fn ensure_runtime_mode(&self) -> Result<(), ProtocolError> {
        if self.transport.mode() == DeviceMode::BootRomRecovery {
            return Err(ProtocolError::BootRomModeUnsupported);
        }
        Ok(())
    }

    fn send_and_read_verify(&mut self) -> Result<[u8; PACKET_SIZE], ProtocolError> {
        const VERIFY_ECHO_MAX_RETRIES: usize = 2;
        const VERIFY_ECHO_RETRY_DELAY: Duration = Duration::from_millis(25);

        let verify_cmd = cmd_packet(&[0x04, 0x02]);
        self.transport.send_feature(&verify_cmd)?;
        let mut verify = self.transport.get_feature()?;
        for _ in 0..VERIFY_ECHO_MAX_RETRIES {
            if verify != verify_cmd {
                break;
            }
            std::thread::sleep(VERIFY_ECHO_RETRY_DELAY);
            verify = self.transport.get_feature()?;
        }
        Ok(verify)
    }

    fn open_session(&mut self) -> Result<(), ProtocolError> {
        let open_pkt = cmd_packet(&[0x04, 0x18]);
        self.transport.send_feature(&open_pkt)?;
        let mut reply = self.transport.get_feature()?;
        if reply[0..4] == [0x04, 0x18, 0x00, 0xFF] {
            // Previous session was left open and has been reset; retry once.
            self.transport.send_feature(&open_pkt)?;
            reply = self.transport.get_feature()?;
        }
        if reply[0..4] != [0x04, 0x18, 0x00, 0x01] {
            return Err(ProtocolError::SessionOpenFailed(reply_prefix(&reply)));
        }
        Ok(())
    }

    fn read_table_unlocked(
        &mut self,
        table: TableId,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Vec<u8>, ProtocolError> {
        let spec = table.spec();
        let chunks = usize::from(spec.chunks);

        self.open_session()?;
        self.transport.send_feature(&cmd_packet(&[
            0x04,
            spec.read_op,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            spec.chunks,
        ]))?;

        let expected_ack = cmd_packet(&[
            0x04,
            spec.read_op,
            0x00,
            0x01,
            0x00,
            0x00,
            0x00,
            0x00,
            spec.chunks,
        ]);
        let first = self.transport.get_feature()?;
        if first[0] == 0x04
            && first[1] == spec.read_op
            && first[3] == 0xFF
            && first[4..PACKET_SIZE].iter().all(|&b| b == 0)
        {
            return Err(ProtocolError::ReadNack {
                table,
                reply: reply_prefix(&first),
            });
        }

        // Cold-boot v1.82.0.0 quirk: before the first completed 04 02 verify after power-on,
        // the MCU emits an explicit 64-byte 04 <op> 00 01 ... <chunks> ACK packet ahead of chunk 0.
        let mut data = Vec::with_capacity(spec.size());
        let start_idx = if first == expected_ack {
            0
        } else {
            data.extend_from_slice(&first);
            on_progress(1, chunks);
            1
        };

        for idx in start_idx..chunks {
            let chunk = self.transport.get_feature()?;
            data.extend_from_slice(&chunk);
            on_progress(idx + 1, chunks);
        }

        let verify = self.send_and_read_verify()?;
        if verify[0..4] != [0x04, 0x02, 0x00, 0x01] {
            return Err(ProtocolError::VerifyCommandFailed {
                table,
                reply: reply_prefix(&verify),
            });
        }

        let dev_sum = u16::from_le_bytes([verify[4], verify[5]]);
        let local_sum = checksum16(&data);
        if dev_sum != local_sum {
            return Err(ProtocolError::ChecksumMismatch {
                table,
                device: dev_sum,
                local: local_sum,
            });
        }

        Ok(data)
    }

    fn write_table_unlocked(
        &mut self,
        table: TableId,
        payload: &[u8],
        verify_readback: bool,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), ProtocolError> {
        let spec = table.spec();
        let exp_sum = checksum16(payload);

        self.open_session()?;
        self.transport.send_feature(&cmd_packet(&[
            0x04,
            spec.write_op,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            spec.chunks,
        ]))?;

        let ack = self.transport.get_feature()?;
        if ack[0..4] != [0x04, spec.write_op, 0x00, 0x01] {
            return Err(ProtocolError::WriteSelectFailed {
                table,
                reply: reply_prefix(&ack),
            });
        }

        let chunks = usize::from(spec.chunks);
        let (packet_chunks, _rem) = payload.as_chunks::<PACKET_SIZE>();
        for (idx, pkt) in packet_chunks.iter().enumerate() {
            self.transport.send_feature(pkt)?;
            on_progress(idx + 1, chunks);
        }

        // Gate 4: verify 16-bit LE byte-sum BEFORE sending 04 f0 commit.
        let verify = self.send_and_read_verify()?;
        if verify[0..4] != [0x04, 0x02, 0x00, 0x01] {
            return Err(ProtocolError::VerifyCommandFailed {
                table,
                reply: reply_prefix(&verify),
            });
        }
        let dev_sum = u16::from_le_bytes([verify[4], verify[5]]);
        if dev_sum != exp_sum {
            return Err(ProtocolError::ChecksumMismatch {
                table,
                device: dev_sum,
                local: exp_sum,
            });
        }

        // Gate 5: commit buffered table to SPI flash.
        self.transport.send_feature(&cmd_packet(&[0x04, 0xF0]))?;
        let commit = self.transport.get_feature()?;
        if commit[0..4] != [0x04, 0xF0, 0x00, 0x01] {
            return Err(ProtocolError::CommitFailed {
                table,
                reply: reply_prefix(&commit),
            });
        }

        if verify_readback {
            let readback = self.read_table_unlocked(table, &mut |_, _| {})?;
            if readback != payload {
                let mut mismatched_bytes = 0usize;
                let mut first_offset = None;
                for (i, (&got_byte, &exp_byte)) in readback.iter().zip(payload.iter()).enumerate() {
                    if got_byte != exp_byte {
                        if first_offset.is_none() {
                            first_offset = Some(i);
                        }
                        mismatched_bytes += 1;
                    }
                }
                return Err(ProtocolError::ReadbackMismatch {
                    table,
                    mismatched_bytes,
                    first_offset: first_offset.unwrap_or_else(|| readback.len().min(payload.len())),
                    expected_sum: exp_sum,
                    actual_sum: checksum16(&readback),
                });
            }
        }

        Ok(())
    }
}

impl<T: DeviceTransport> TableDevice for SonixDevice<T> {
    fn read_table_with_progress(
        &mut self,
        table: TableId,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Vec<u8>, ProtocolError> {
        self.ensure_runtime_mode()?;
        let _lock = self.transport.begin_transaction()?;
        self.read_table_unlocked(table, on_progress)
    }

    fn write_table_with_progress(
        &mut self,
        table: TableId,
        payload: &[u8],
        verify_readback: bool,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), ProtocolError> {
        // Gate 3: hard compile-time payload size check before any lock or HID traffic.
        let expected = table.size();
        if payload.len() != expected {
            return Err(ProtocolError::InvalidPayloadSize {
                table,
                expected,
                actual: payload.len(),
            });
        }

        // Gate 1: strict structural validation before any lock or HID traffic.
        let validation = crate::validation::validate_table(table, payload);
        if !validation.valid {
            return Err(ProtocolError::ValidationFailed {
                table,
                errors: validation.errors,
            });
        }

        self.ensure_runtime_mode()?;
        let _lock = self.transport.begin_transaction()?;
        self.write_table_unlocked(table, payload, verify_readback, on_progress)
    }
}

/// Mask-ROM reopen poll window after the kernel drops the `0c45:8006` handle post Enter-ISP.
const BOOTROM_REOPEN_TIMEOUT: Duration = Duration::from_secs(3);
/// Poll interval used while waiting for `0c45:7040` to appear.
const BOOTROM_REOPEN_POLL: Duration = Duration::from_millis(250);
/// Retry interval for erase-safe ISP `GET_REPORT` polling.
const ISP_GET_RETRY_INTERVAL: Duration = Duration::from_millis(10);

fn hid_api() -> Result<hidapi::HidApi, ProtocolError> {
    hidapi::HidApi::new().map_err(|err| ProtocolError::Hid(err.to_string()))
}

fn is_runtime_config_interface(info: &hidapi::DeviceInfo) -> bool {
    info.vendor_id() == VID_SONIX
        && info.product_id() == PID_C989M
        && platform::is_config_interface(info)
}

fn is_bootrom_interface(info: &hidapi::DeviceInfo) -> bool {
    info.vendor_id() == VID_SONIX
        && info.product_id() == PID_SONIX_BOOTROM
        && info.interface_number() <= CONFIG_INTERFACE
}

/// Live USB HID transport using `hidapi` (`0c45:8006` runtime or `0c45:7040` BootROM `if00`).
///
/// Implements both the runtime [`DeviceTransport`] (`04 18` table protocol, refused while the
/// MCU speaks Mask-ROM ISP) and the SONiX [`IspTransport`] (`SN32F248B` Mask-ROM ISP).
pub struct HidapiTransport {
    device: hidapi::HidDevice,
    device_path: Option<String>,
    mode: DeviceMode,
    usb_bcd_device: Option<BcdVersion>,
    lock_path: PathBuf,
    lock_timeout: Duration,
    lock_held: bool,
    /// MCU is executing Mask-ROM ISP code (cold `0c45:7040` or hot in-place `bx 0x1FFF0301`).
    isp_active: bool,
    /// Kernel reported `ENODEV`/`EPIPE` on the current handle during ISP traffic.
    handle_dropped: bool,
}

impl HidapiTransport {
    /// Open the Cloud Nine C989M runtime configuration interface (`0c45:8006` `if00`).
    pub fn open() -> Result<Self, ProtocolError> {
        let api = hid_api()?;
        let Some(info) = api
            .device_list()
            .find(|info| is_runtime_config_interface(info))
        else {
            return Err(ProtocolError::DeviceNotFound);
        };
        Self::open_from_info(&api, info, DeviceMode::Runtime)
    }

    /// Discover and open either runtime C989M (`0c45:8006` `if00`, verified 79-byte report
    /// descriptor on Linux) or, if absent, cold-boot SONiX Mask-ROM ISP (`0c45:7040` `if00`).
    pub fn discover() -> Result<Self, ProtocolError> {
        let api = hid_api()?;
        if let Some(info) = api
            .device_list()
            .find(|info| is_runtime_config_interface(info))
        {
            return Self::open_from_info(&api, info, DeviceMode::Runtime);
        }
        if let Some(info) = api.device_list().find(|info| is_bootrom_interface(info)) {
            return Self::open_from_info(&api, info, DeviceMode::BootRomRecovery);
        }
        Err(ProtocolError::DeviceNotFound)
    }

    /// Open a handle for retrying Mask-ROM ISP after an `SR-10` hold (`0x07` withheld).
    ///
    /// Prefers `0c45:7040` (`if00`); otherwise reopens the `0c45:8006` `if00` node that remained
    /// enumerated after the hot in-place `bx 0x1FFF0301` jump. The returned transport always
    /// speaks ISP and refuses runtime `04 18` packets.
    pub fn open_isp_session() -> Result<Self, ProtocolError> {
        let api = hid_api()?;
        let mut transport =
            if let Some(info) = api.device_list().find(|info| is_bootrom_interface(info)) {
                Self::open_from_info(&api, info, DeviceMode::BootRomRecovery)?
            } else if let Some(info) = api
                .device_list()
                .find(|info| is_runtime_config_interface(info))
            {
                Self::open_from_info(&api, info, DeviceMode::Runtime)?
            } else {
                return Err(ProtocolError::DeviceNotFound);
            };
        transport.isp_active = true;
        transport.usb_bcd_device = None;
        Ok(transport)
    }

    fn open_from_info(
        api: &hidapi::HidApi,
        info: &hidapi::DeviceInfo,
        mode: DeviceMode,
    ) -> Result<Self, ProtocolError> {
        let device_path = info.path().to_str().ok().map(str::to_owned);
        let rel = info.release_number();
        let usb_bcd_device = (rel != 0 && mode == DeviceMode::Runtime).then_some(BcdVersion(rel));
        let device = info
            .open_device(api)
            .map_err(|err| map_hid_open_error(device_path.as_deref(), &err))?;

        Ok(Self {
            device,
            device_path,
            mode,
            usb_bcd_device,
            lock_path: HidLockGuard::default_lock_path(),
            lock_timeout: DEFAULT_LOCK_TIMEOUT,
            lock_held: false,
            isp_active: mode == DeviceMode::BootRomRecovery,
            handle_dropped: false,
        })
    }

    /// Mark an outer transaction-spanning [`HidLockGuard`] as already held (`SR-11`) so inner
    /// table calls do not re-lock or drop `c989mctl.lock`.
    pub const fn with_held_lock(mut self, held: bool) -> Self {
        self.lock_held = held;
        self
    }

    /// Return the active USB attachment mode (`Runtime` `0c45:8006` vs `BootRomRecovery` `0c45:7040`).
    pub const fn mode(&self) -> DeviceMode {
        self.mode
    }

    /// `true` once the MCU is executing SONiX Mask-ROM ISP code on this handle.
    pub const fn isp_active(&self) -> bool {
        self.isp_active
    }

    /// Return the USB descriptor `bcdDevice` reported by `hidapi`, if present.
    pub const fn usb_bcd_device(&self) -> Option<BcdVersion> {
        self.usb_bcd_device
    }

    /// Return the OS device path, if known.
    pub fn device_path(&self) -> Option<&str> {
        self.device_path.as_deref()
    }

    const fn runtime_allowed(&self) -> bool {
        matches!(self.mode, DeviceMode::Runtime) && !self.isp_active
    }

    fn send_raw_feature(&self, data64: &[u8; PACKET_SIZE]) -> Result<(), ProtocolError> {
        let mut buf = [0u8; PACKET_SIZE + 1];
        buf[1..].copy_from_slice(data64);
        self.device
            .send_feature_report(&buf)
            .map_err(|err| map_hid_io_error(&err))
    }

    fn get_raw_feature(&self) -> Result<[u8; PACKET_SIZE], ProtocolError> {
        let mut buf = [0u8; PACKET_SIZE + 1];
        let read_len = self
            .device
            .get_feature_report(&mut buf)
            .map_err(|err| map_hid_io_error(&err))?;
        if read_len < PACKET_SIZE + 1 {
            return Err(ProtocolError::Hid(format!(
                "Short HID feature report: expected at least {} bytes, got {read_len}",
                PACKET_SIZE + 1
            )));
        }
        let mut out = [0u8; PACKET_SIZE];
        out.copy_from_slice(&buf[1..=PACKET_SIZE]);
        Ok(out)
    }

    fn current_path_present(&self, api: &hidapi::HidApi) -> bool {
        self.device_path.as_deref().is_some_and(|path| {
            api.device_list()
                .any(|info| info.path().to_str().ok() == Some(path))
        })
    }
}

impl DeviceTransport for HidapiTransport {
    fn send_feature(&mut self, data64: &[u8; PACKET_SIZE]) -> Result<(), ProtocolError> {
        if !self.runtime_allowed() {
            return Err(ProtocolError::BootRomModeUnsupported);
        }
        self.send_raw_feature(data64)?;
        std::thread::sleep(Duration::from_millis(PACKET_PACING_MS));
        Ok(())
    }

    fn get_feature(&mut self) -> Result<[u8; PACKET_SIZE], ProtocolError> {
        if !self.runtime_allowed() {
            return Err(ProtocolError::BootRomModeUnsupported);
        }
        let out = self.get_raw_feature();
        std::thread::sleep(Duration::from_millis(PACKET_PACING_MS));
        out
    }

    fn begin_transaction(&mut self) -> Result<Option<HidLockGuard>, ProtocolError> {
        begin_locked_transaction(self.lock_held, &self.lock_path, self.lock_timeout)
    }

    fn mode(&self) -> DeviceMode {
        if self.isp_active {
            DeviceMode::BootRomRecovery
        } else {
            self.mode
        }
    }

    fn usb_bcd_device(&self) -> Option<BcdVersion> {
        self.usb_bcd_device
    }
}

impl IspTransport for HidapiTransport {
    fn initial_mode(&self) -> DeviceMode {
        self.mode
    }

    fn send_isp_feature(
        &mut self,
        data64: &[u8; FIRMWARE_PAGE_SIZE],
        post_delay: Duration,
    ) -> Result<(), FirmwareError> {
        if !self.isp_active {
            // Only the C989 OEM Enter-ISP trigger may be sent to runtime firmware; never retried.
            if data64[..OEM_ENTER_ISP_MAGIC.len()] != OEM_ENTER_ISP_MAGIC {
                return Err(FirmwareError::IspTransfer(
                    "Refusing ISP packet: MCU is not in Mask-ROM ISP mode".to_owned(),
                ));
            }
            self.send_raw_feature(data64)
                .map_err(|err| FirmwareError::IspTransfer(err.to_string()))?;
            self.isp_active = true;
        } else if let Err(err) = self.send_raw_feature(data64) {
            if !matches!(err, ProtocolError::Disconnected(_)) {
                return Err(FirmwareError::IspTransfer(err.to_string()));
            }
            // Kernel dropped the handle: reopen 0c45:7040 once and resend this packet.
            self.handle_dropped = true;
            self.reopen_bootrom_if_needed()?;
            self.send_raw_feature(data64)
                .map_err(|err| FirmwareError::IspTransfer(err.to_string()))?;
        }
        if !post_delay.is_zero() {
            std::thread::sleep(post_delay);
        }
        Ok(())
    }

    fn get_isp_feature(
        &mut self,
        timeout: Duration,
    ) -> Result<[u8; FIRMWARE_PAGE_SIZE], FirmwareError> {
        if !self.isp_active {
            return Err(FirmwareError::IspTransfer(
                "Refusing ISP GET_REPORT: MCU is not in Mask-ROM ISP mode".to_owned(),
            ));
        }
        // Mass erase may stall EP0 for seconds: poll until `timeout` instead of failing fast.
        let deadline = Instant::now() + timeout.max(ISP_GET_RETRY_INTERVAL);
        loop {
            let last_err = match self.get_raw_feature() {
                Ok(out) => return Ok(out),
                Err(err) => err,
            };
            if Instant::now() >= deadline {
                return Err(FirmwareError::IspTransfer(format!(
                    "ISP GET_REPORT timed out after {} ms: {last_err}",
                    timeout.as_millis()
                )));
            }
            std::thread::sleep(ISP_GET_RETRY_INTERVAL);
        }
    }

    fn reopen_bootrom_if_needed(&mut self) -> Result<(), FirmwareError> {
        let mut api = hid_api()?;
        if !self.handle_dropped && self.current_path_present(&api) {
            // Hot in-place `bx 0x1FFF0301`: same if00 node, no USB re-enumeration.
            self.isp_active = true;
            return Ok(());
        }
        let deadline = Instant::now() + BOOTROM_REOPEN_TIMEOUT;
        loop {
            if let Some(info) = api.device_list().find(|info| is_bootrom_interface(info)) {
                let path = info.path().to_str().ok().map(str::to_owned);
                let device = info
                    .open_device(&api)
                    .map_err(|err| map_hid_open_error(path.as_deref(), &err))?;
                self.device = device;
                self.device_path = path;
                self.mode = DeviceMode::BootRomRecovery;
                self.usb_bcd_device = None;
                self.isp_active = true;
                self.handle_dropped = false;
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(FirmwareError::IspTransfer(
                    "0c45:8006 handle dropped and SONiX Mask-ROM 0c45:7040 did not enumerate"
                        .to_owned(),
                ));
            }
            std::thread::sleep(BOOTROM_REOPEN_POLL);
            api.refresh_devices()
                .map_err(|err| FirmwareError::IspTransfer(err.to_string()))?;
        }
    }
}

fn map_hid_open_error(path: Option<&str>, err: &hidapi::HidError) -> ProtocolError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("permission") || lower.contains("access denied") || lower.contains("eacces") {
        let detail = match path {
            Some(p) => format!("{p}: {msg}"),
            None => msg,
        };
        ProtocolError::PermissionDenied(detail)
    } else {
        ProtocolError::Hid(msg)
    }
}

fn map_hid_io_error(err: &hidapi::HidError) -> ProtocolError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("no such device")
        || lower.contains("disconnected")
        || lower.contains("enodev")
        || lower.contains("enxio")
        || lower.contains("broken pipe")
        || lower.contains("epipe")
        || lower.contains("input/output error")
        || lower.contains("removed")
    {
        ProtocolError::Disconnected(msg)
    } else {
        ProtocolError::Hid(msg)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    use super::CONFIG_INTERFACE;

    const IF00_RDESC_LEN: usize = 79;
    const RDESC_STOCK: [u8; 3] = [0x2A, 0x65, 0x00];
    const RDESC_PATCHED: [u8; 3] = [0x2A, 0xFF, 0x00];

    pub fn resolve_lock_path(
        explicit: Option<&str>,
        xdg_runtime_dir: Option<&str>,
        uid: Option<u32>,
    ) -> PathBuf {
        if let Some(path) = explicit.filter(|v| !v.is_empty()) {
            return PathBuf::from(path);
        }
        if let Some(xdg) = xdg_runtime_dir.filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("c989mctl.lock");
        }
        if let Some(u) = uid {
            return PathBuf::from(format!("/tmp/c989mctl-{u}.lock"));
        }
        PathBuf::from("/tmp/c989mctl.lock")
    }

    pub fn current_euid() -> Option<u32> {
        std::fs::metadata("/proc/self").ok().map(|meta| meta.uid())
    }

    pub fn default_lock_path() -> PathBuf {
        let explicit = std::env::var("C989M_LOCK_FILE").ok();
        let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
        resolve_lock_path(explicit.as_deref(), xdg.as_deref(), current_euid())
    }

    pub fn is_valid_if00_report_descriptor(bytes: &[u8]) -> bool {
        bytes.len() == IF00_RDESC_LEN
            && matches!(&bytes[59..62], s if s == RDESC_STOCK || s == RDESC_PATCHED)
    }

    pub fn sysfs_rdesc_matches_c989m(device_path: &Path, sysfs_root: &Path) -> bool {
        let Some(hidraw_name) = device_path.file_name().and_then(|s| s.to_str()) else {
            return true;
        };
        if !hidraw_name.starts_with("hidraw") {
            return true;
        }
        let rdesc_path = sysfs_root
            .join("class")
            .join("hidraw")
            .join(hidraw_name)
            .join("device")
            .join("report_descriptor");
        std::fs::read(rdesc_path).map_or(true, |bytes| is_valid_if00_report_descriptor(&bytes))
    }

    pub fn is_config_interface(info: &hidapi::DeviceInfo) -> bool {
        let iface = info.interface_number();
        let iface_ok = if iface == CONFIG_INTERFACE {
            true
        } else if iface >= 0 {
            false
        } else {
            // Fallback if hidapi did not populate interface_number: inspect sysfs for /dev/hidrawN.
            let Ok(path_str) = info.path().to_str() else {
                return false;
            };
            let Some(hidraw_name) = Path::new(path_str).file_name().and_then(|s| s.to_str()) else {
                return false;
            };
            if !hidraw_name.starts_with("hidraw") {
                return false;
            }
            let dev_link = PathBuf::from("/sys/class/hidraw")
                .join(hidraw_name)
                .join("device");
            let Ok(real_dev) = std::fs::canonicalize(dev_link) else {
                return false;
            };
            let Some(usb_iface_dir) = real_dev.parent() else {
                return false;
            };
            std::fs::read_to_string(usb_iface_dir.join("bInterfaceNumber"))
                .is_ok_and(|raw| raw.trim() == "00")
        };

        if !iface_ok {
            return false;
        }

        if let Ok(path_str) = info.path().to_str() {
            return sysfs_rdesc_matches_c989m(Path::new(path_str), Path::new("/sys"));
        }
        true
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::path::PathBuf;

    use super::CONFIG_INTERFACE;

    pub fn default_lock_path() -> PathBuf {
        if let Ok(explicit) = std::env::var("C989M_LOCK_FILE")
            && !explicit.is_empty()
        {
            return PathBuf::from(explicit);
        }
        std::env::temp_dir().join("c989mctl.lock")
    }

    pub fn is_config_interface(info: &hidapi::DeviceInfo) -> bool {
        info.interface_number() == CONFIG_INTERFACE
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MockSessionState {
    Idle,
    SessionOpen,
    ReadingDeviceInfo {
        next_chunk: usize,
        running_sum: u16,
    },
    Reading {
        table: TableId,
        next_chunk: usize,
        total_chunks: usize,
        running_sum: u16,
    },
    Writing {
        table: TableId,
        received_chunks: usize,
        total_chunks: usize,
    },
    WriteVerified {
        table: TableId,
    },
}

/// Wire-accurate firmware state-machine simulator for deterministic unit testing.
pub struct MockHidTransport {
    tables: DeviceTables,
    stale_session: bool,
    cold_boot_ack: bool,
    verify_echo_delays: usize,
    pending_verify_echoes: usize,
    corrupt_checksum: bool,
    read_nack: bool,
    corrupt_readback: bool,
    write_select_nack: bool,
    commit_nack: bool,
    commit_count: usize,
    state: MockSessionState,
    pending_reply: Option<[u8; PACKET_SIZE]>,
    staging: Vec<u8>,
    device_info: [u8; PACKET_SIZE * 2],
    usb_bcd: Option<BcdVersion>,
    mode: DeviceMode,
    lock_file: Option<(PathBuf, Duration)>,
    lock_held: bool,
    transactions: usize,
}

impl MockHidTransport {
    /// Create a mock HID transport preloaded with the given table contents.
    ///
    /// Serves `04 05` Device Info for `0c45:8006` firmware `v1.82` (`BCD 0x0182`) by default.
    pub const fn new(initial: DeviceTables) -> Self {
        Self {
            tables: initial,
            stale_session: false,
            cold_boot_ack: false,
            verify_echo_delays: 0,
            pending_verify_echoes: 0,
            corrupt_checksum: false,
            read_nack: false,
            corrupt_readback: false,
            write_select_nack: false,
            commit_nack: false,
            commit_count: 0,
            state: MockSessionState::Idle,
            pending_reply: None,
            staging: Vec::new(),
            device_info: default_device_info_block(),
            usb_bcd: None,
            mode: DeviceMode::Runtime,
            lock_file: None,
            lock_held: false,
            transactions: 0,
        }
    }

    /// Replace the `128 B` `04 05` Device Info block (`0x9000..0x907F`) served by the mock.
    pub const fn with_device_info(mut self, block: [u8; PACKET_SIZE * 2]) -> Self {
        self.device_info = block;
        self
    }

    /// Simulate the OS-reported USB descriptor `bcdDevice`.
    pub const fn with_usb_bcd_device(mut self, bcd: Option<BcdVersion>) -> Self {
        self.usb_bcd = bcd;
        self
    }

    /// Simulate the attachment mode (`BootRomRecovery` makes every runtime call fail).
    pub const fn with_mode(mut self, mode: DeviceMode) -> Self {
        self.mode = mode;
        self
    }

    /// Acquire a real advisory [`HidLockGuard`] on `path` for every transaction (lock tests).
    pub fn with_lock_file(mut self, path: impl Into<PathBuf>, timeout: Duration) -> Self {
        self.lock_file = Some((path.into(), timeout));
        self
    }

    /// Mark an outer transaction-spanning lock as held so per-transaction locking is skipped.
    pub const fn with_held_lock(mut self, held: bool) -> Self {
        self.lock_held = held;
        self
    }

    /// Number of `begin_transaction` calls observed so far.
    pub const fn transactions(&self) -> usize {
        self.transactions
    }

    /// Configure whether the next `04 18` session open returns a stale `ff` reply first.
    pub const fn with_stale_session(mut self, stale: bool) -> Self {
        self.stale_session = stale;
        self
    }

    /// Simulate the `v1.82.0.0` cold-boot read quirk: emit an explicit 64-byte
    /// `04 <op> 00 01 00 00 00 00 <chunks> 00...` ACK packet before chunk `0` until the
    /// first `04 02` verify completes cleanly.
    pub const fn with_cold_boot_ack(mut self, enabled: bool) -> Self {
        self.cold_boot_ack = enabled;
        self
    }

    /// Inject `count` transient unprocessed `04 02 00 00...` command echoes on `GET_REPORT`
    /// before returning the real `04 02 00 01 <sum>` verification reply.
    pub const fn with_verify_echo_delays(mut self, count: usize) -> Self {
        self.verify_echo_delays = count;
        self
    }

    /// Configure whether `04 02` returns a corrupted checksum to test commit abort.
    pub const fn with_corrupt_checksum(mut self, corrupt: bool) -> Self {
        self.corrupt_checksum = corrupt;
        self
    }

    /// Configure whether table reads return a NACK packet.
    pub const fn with_read_nack(mut self, nack: bool) -> Self {
        self.read_nack = nack;
        self
    }

    /// Configure whether read-back after commit returns corrupted data.
    pub const fn with_corrupt_readback(mut self, corrupt: bool) -> Self {
        self.corrupt_readback = corrupt;
        self
    }

    /// Configure whether write table selection (`04 <write_op>`) returns a NACK packet.
    pub const fn with_write_select_nack(mut self, nack: bool) -> Self {
        self.write_select_nack = nack;
        self
    }

    /// Configure whether flash commit (`04 f0`) returns a NACK packet.
    pub const fn with_commit_nack(mut self, nack: bool) -> Self {
        self.commit_nack = nack;
        self
    }

    /// Borrow the simulated flash table storage.
    pub const fn tables(&self) -> &DeviceTables {
        &self.tables
    }

    /// Number of successful `04 f0` flash commits performed so far.
    pub const fn commit_count(&self) -> usize {
        self.commit_count
    }

    /// Dynamically toggle checksum corruption (useful for recovery tests after an aborted write).
    pub const fn set_corrupt_checksum(&mut self, corrupt: bool) {
        self.corrupt_checksum = corrupt;
    }

    fn handle_open_session(&mut self) {
        if self.stale_session || self.state != MockSessionState::Idle {
            self.stale_session = false;
            self.state = MockSessionState::Idle;
            self.staging.clear();
            self.pending_reply = Some(cmd_packet(&[0x04, 0x18, 0x00, 0xFF]));
        } else {
            self.state = MockSessionState::SessionOpen;
            self.staging.clear();
            self.pending_reply = Some(cmd_packet(&[0x04, 0x18, 0x00, 0x01]));
        }
    }

    fn handle_verify(&mut self) {
        match self.state {
            MockSessionState::Reading {
                next_chunk,
                total_chunks,
                running_sum,
                ..
            } if next_chunk == total_chunks => {
                let sum = if self.corrupt_checksum {
                    running_sum ^ 0xFFFF
                } else {
                    running_sum
                };
                let [lo, hi] = sum.to_le_bytes();
                self.cold_boot_ack = false;
                self.pending_verify_echoes = self.verify_echo_delays;
                self.state = MockSessionState::Idle;
                self.pending_reply = Some(cmd_packet(&[0x04, 0x02, 0x00, 0x01, lo, hi]));
            }
            MockSessionState::ReadingDeviceInfo {
                next_chunk,
                running_sum,
            } if next_chunk == usize::from(DEVICE_INFO_CHUNKS) => {
                let sum = if self.corrupt_checksum {
                    running_sum ^ 0xFFFF
                } else {
                    running_sum
                };
                let [lo, hi] = sum.to_le_bytes();
                self.cold_boot_ack = false;
                self.pending_verify_echoes = self.verify_echo_delays;
                self.state = MockSessionState::Idle;
                self.pending_reply = Some(cmd_packet(&[0x04, 0x02, 0x00, 0x01, lo, hi]));
            }
            MockSessionState::Writing {
                table,
                received_chunks,
                total_chunks,
            } if received_chunks == total_chunks => {
                let raw_sum = checksum16(&self.staging);
                let sum = if self.corrupt_checksum {
                    raw_sum ^ 0xFFFF
                } else {
                    raw_sum
                };
                let [lo, hi] = sum.to_le_bytes();
                self.cold_boot_ack = false;
                self.pending_verify_echoes = self.verify_echo_delays;
                self.state = MockSessionState::WriteVerified { table };
                self.pending_reply = Some(cmd_packet(&[0x04, 0x02, 0x00, 0x01, lo, hi]));
            }
            MockSessionState::Idle
            | MockSessionState::SessionOpen
            | MockSessionState::ReadingDeviceInfo { .. }
            | MockSessionState::Reading { .. }
            | MockSessionState::Writing { .. }
            | MockSessionState::WriteVerified { .. } => {
                self.state = MockSessionState::Idle;
                self.pending_reply = Some(cmd_packet(&[0x04, 0x02, 0x00, 0xFF]));
            }
        }
    }

    fn handle_commit(&mut self) -> Result<(), ProtocolError> {
        if let MockSessionState::WriteVerified { table } = self.state {
            if self.commit_nack {
                self.state = MockSessionState::Idle;
                self.staging.clear();
                self.pending_reply = Some(cmd_packet(&[0x04, 0xF0, 0x00, 0xFF]));
            } else {
                self.tables.set_table(table, &self.staging)?;
                self.commit_count += 1;
                self.staging.clear();
                self.state = MockSessionState::Idle;
                self.pending_reply = Some(cmd_packet(&[0x04, 0xF0, 0x00, 0x01]));
            }
        } else {
            self.state = MockSessionState::Idle;
            self.pending_reply = Some(cmd_packet(&[0x04, 0xF0, 0x00, 0xFF]));
        }
        Ok(())
    }

    fn handle_select_table(&mut self, op: u8, req_chunks: u8) {
        if self.state != MockSessionState::SessionOpen {
            self.state = MockSessionState::Idle;
            self.pending_reply = Some(cmd_packet(&[0x04, op, 0x00, 0xFF]));
            return;
        }

        if op == OP_READ_DEVICE_INFO {
            if req_chunks != DEVICE_INFO_CHUNKS || self.read_nack {
                self.state = MockSessionState::Idle;
                self.pending_reply = Some(cmd_packet(&[0x04, op, 0x00, 0xFF]));
            } else {
                self.state = MockSessionState::ReadingDeviceInfo {
                    next_chunk: 0,
                    running_sum: 0,
                };
                self.pending_reply = self.cold_boot_ack.then(|| {
                    cmd_packet(&[0x04, op, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, req_chunks])
                });
            }
            return;
        }

        if let Some(table) = TableId::from_read_op(op) {
            if req_chunks != table.spec().chunks || self.read_nack {
                self.state = MockSessionState::Idle;
                self.pending_reply = Some(cmd_packet(&[0x04, op, 0x00, 0xFF]));
            } else {
                self.state = MockSessionState::Reading {
                    table,
                    next_chunk: 0,
                    total_chunks: usize::from(req_chunks),
                    running_sum: 0,
                };
                self.pending_reply = self.cold_boot_ack.then(|| {
                    cmd_packet(&[0x04, op, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, req_chunks])
                });
            }
        } else if let Some(table) = TableId::from_write_op(op) {
            if req_chunks != table.spec().chunks || self.write_select_nack {
                self.state = MockSessionState::Idle;
                self.pending_reply = Some(cmd_packet(&[0x04, op, 0x00, 0xFF]));
            } else {
                self.staging.clear();
                self.state = MockSessionState::Writing {
                    table,
                    received_chunks: 0,
                    total_chunks: usize::from(req_chunks),
                };
                self.pending_reply = Some(cmd_packet(&[0x04, op, 0x00, 0x01]));
            }
        } else {
            self.state = MockSessionState::Idle;
            self.pending_reply = Some(cmd_packet(&[0x04, op, 0x00, 0xFF]));
        }
    }
}

impl DeviceTransport for MockHidTransport {
    fn send_feature(&mut self, data64: &[u8; PACKET_SIZE]) -> Result<(), ProtocolError> {
        if self.mode == DeviceMode::BootRomRecovery {
            return Err(ProtocolError::BootRomModeUnsupported);
        }
        // While receiving raw 64-byte write chunks, do not interpret payload bytes as commands.
        if let MockSessionState::Writing {
            table,
            received_chunks,
            total_chunks,
        } = self.state
            && received_chunks < total_chunks
        {
            self.staging.extend_from_slice(data64);
            self.state = MockSessionState::Writing {
                table,
                received_chunks: received_chunks + 1,
                total_chunks,
            };
            self.pending_reply = None;
            return Ok(());
        }

        if data64[0] != 0x04 {
            self.state = MockSessionState::Idle;
            self.pending_reply = Some(cmd_packet(&[data64[0], data64[1], 0x00, 0xFF]));
            return Ok(());
        }

        match data64[1] {
            0x18 => self.handle_open_session(),
            0x02 => self.handle_verify(),
            0xF0 => self.handle_commit()?,
            op => self.handle_select_table(op, data64[8]),
        }

        Ok(())
    }

    fn get_feature(&mut self) -> Result<[u8; PACKET_SIZE], ProtocolError> {
        if self.mode == DeviceMode::BootRomRecovery {
            return Err(ProtocolError::BootRomModeUnsupported);
        }
        if self.pending_verify_echoes > 0 {
            self.pending_verify_echoes -= 1;
            return Ok(cmd_packet(&[0x04, 0x02, 0x00, 0x00]));
        }
        if let Some(pkt) = self.pending_reply.take() {
            return Ok(pkt);
        }

        if let MockSessionState::ReadingDeviceInfo {
            next_chunk,
            running_sum,
        } = &mut self.state
            && *next_chunk < usize::from(DEVICE_INFO_CHUNKS)
        {
            let start = *next_chunk * PACKET_SIZE;
            let mut pkt = [0u8; PACKET_SIZE];
            pkt.copy_from_slice(&self.device_info[start..start + PACKET_SIZE]);
            *running_sum = running_sum.wrapping_add(checksum16(&pkt));
            *next_chunk += 1;
            return Ok(pkt);
        }

        if let MockSessionState::Reading {
            table,
            next_chunk,
            total_chunks,
            running_sum,
        } = &mut self.state
            && *next_chunk < *total_chunks
        {
            let start = *next_chunk * PACKET_SIZE;
            let end = start + PACKET_SIZE;
            let mut pkt = [0u8; PACKET_SIZE];
            pkt.copy_from_slice(&self.tables.table(*table)[start..end]);

            if self.corrupt_readback && self.commit_count > 0 && *next_chunk == 0 {
                pkt[0] ^= 0x01;
            }

            *running_sum = running_sum.wrapping_add(checksum16(&pkt));
            *next_chunk += 1;
            return Ok(pkt);
        }

        Err(ProtocolError::Hid(
            "MockHidTransport: get_feature called with no pending response".to_owned(),
        ))
    }

    fn begin_transaction(&mut self) -> Result<Option<HidLockGuard>, ProtocolError> {
        self.transactions += 1;
        match &self.lock_file {
            Some((path, timeout)) => begin_locked_transaction(self.lock_held, path, *timeout),
            None => Ok(None),
        }
    }

    fn mode(&self) -> DeviceMode {
        self.mode
    }

    fn usb_bcd_device(&self) -> Option<BcdVersion> {
        self.usb_bcd
    }
}

/// High-level in-memory mock device used for Demo Mode and unit tests.
pub struct MemoryDevice {
    tables: DeviceTables,
    reads: Vec<TableId>,
    writes: Vec<(TableId, Vec<u8>)>,
}

impl MemoryDevice {
    /// Create a memory-backed device from initial table contents.
    pub const fn new(tables: DeviceTables) -> Self {
        Self {
            tables,
            reads: Vec::new(),
            writes: Vec::new(),
        }
    }

    /// Create a demo device preloaded with bundled baseline `backups/*.bin` tables.
    pub fn demo() -> Self {
        Self::new(DeviceTables::demo_baseline())
    }

    /// Create a memory device loaded from a backup directory.
    pub fn from_backup_dir(dir: impl AsRef<Path>) -> Result<Self, ProtocolError> {
        Ok(Self::new(DeviceTables::from_backup_dir(dir)?))
    }

    /// Borrow the current stored flash tables.
    pub const fn tables(&self) -> &DeviceTables {
        &self.tables
    }

    /// Sequence of tables read so far.
    pub fn reads(&self) -> &[TableId] {
        &self.reads
    }

    /// Sequence of `(table, payload)` writes performed so far.
    pub fn writes(&self) -> &[(TableId, Vec<u8>)] {
        &self.writes
    }

    /// Clear recorded read/write logs.
    pub fn clear_log(&mut self) {
        self.reads.clear();
        self.writes.clear();
    }
}

impl TableDevice for MemoryDevice {
    fn read_table_with_progress(
        &mut self,
        table: TableId,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Vec<u8>, ProtocolError> {
        let chunks = usize::from(table.spec().chunks);
        for idx in 0..chunks {
            on_progress(idx + 1, chunks);
        }
        self.reads.push(table);
        Ok(self.tables.table(table).to_vec())
    }

    fn write_table_with_progress(
        &mut self,
        table: TableId,
        payload: &[u8],
        _verify_readback: bool,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), ProtocolError> {
        let expected = table.size();
        if payload.len() != expected {
            return Err(ProtocolError::InvalidPayloadSize {
                table,
                expected,
                actual: payload.len(),
            });
        }
        let validation = crate::validation::validate_table(table, payload);
        if !validation.valid {
            return Err(ProtocolError::ValidationFailed {
                table,
                errors: validation.errors,
            });
        }

        self.tables.set_table(table, payload)?;
        let chunks = usize::from(table.spec().chunks);
        for idx in 0..chunks {
            on_progress(idx + 1, chunks);
        }
        self.writes.push((table, payload.to_vec()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backups_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("backups")
    }

    #[test]
    fn table_specs_and_lookup_invariants() {
        assert_eq!(TableId::Top.size(), 640);
        assert_eq!(TableId::Lighting.size(), 1152);
        assert_eq!(TableId::Settings.size(), 64);
        assert_eq!(TableId::Wheel.size(), 64);
        assert_eq!(TableId::Fn.size(), 640);

        for id in TableId::ALL {
            let spec = id.spec();
            assert_eq!(spec.id, id);
            assert_eq!(TableId::from_name(spec.name), Some(id));
            assert_eq!(TableId::from_filename(spec.filename), Some(id));
            assert_eq!(TableId::from_read_op(spec.read_op), Some(id));
            assert_eq!(TableId::from_write_op(spec.write_op), Some(id));
        }
        assert_eq!(TableId::from_name("unknown"), None);
        assert_eq!(TableId::from_read_op(0x99), None);
        assert_eq!(TableId::from_write_op(0x99), None);
    }

    #[test]
    fn checksum16_wraps_modulo_65536() {
        assert_eq!(checksum16(&[]), 0);
        assert_eq!(checksum16(&[0x01, 0x02, 0x03]), 6);
        let buf = vec![0xFFu8; 300];
        assert_eq!(checksum16(&buf), ((300u32 * 255u32) & 0xFFFF) as u16);
    }

    #[test]
    fn demo_baseline_matches_backups_dir() {
        let bundled = DeviceTables::demo_baseline();
        let from_disk = DeviceTables::from_backup_dir(backups_dir()).unwrap();
        assert_eq!(bundled, from_disk);
    }

    #[test]
    fn sonix_device_roundtrips_all_five_tables_with_progress() {
        let baseline = DeviceTables::demo_baseline();
        let transport = MockHidTransport::new(DeviceTables::blank_valid());
        let mut dev = SonixDevice::new(transport);

        for id in TableId::ALL {
            let target = baseline.table(id);
            let mut write_steps = Vec::new();
            dev.write_table_with_progress(id, target, true, &mut |step, total| {
                write_steps.push((step, total));
            })
            .unwrap();

            let expected_chunks = usize::from(id.spec().chunks);
            assert_eq!(write_steps.len(), expected_chunks);
            assert_eq!(
                write_steps.last().copied(),
                Some((expected_chunks, expected_chunks))
            );
        }

        assert_eq!(dev.transport().commit_count(), 5);

        let mut read_events = Vec::new();
        let read_back = dev
            .read_all_with_progress(&mut |id, step, total| {
                read_events.push((id, step, total));
            })
            .unwrap();

        assert_eq!(read_back, baseline);
        // 10 + 18 + 1 + 1 + 10 = 40 chunks total across all 5 tables
        assert_eq!(read_events.len(), 40);
    }

    #[test]
    fn stale_session_04_18_00_ff_recovers_on_retry_for_read_and_write() {
        let baseline = DeviceTables::demo_baseline();
        let transport = MockHidTransport::new(baseline.clone()).with_stale_session(true);
        let mut dev = SonixDevice::new(transport);

        // Read recovers after a single 04 18 00 ff reset reply.
        let wheel = dev.read_table(TableId::Wheel).unwrap();
        assert_eq!(wheel.as_slice(), baseline.wheel());

        // Write also recovers after a single 04 18 00 ff reset reply.
        let mut modified_wheel = *baseline.wheel();
        modified_wheel[0] = 2; // scroll
        let transport2 = MockHidTransport::new(baseline).with_stale_session(true);
        let mut dev2 = SonixDevice::new(transport2);
        dev2.write_table(TableId::Wheel, &modified_wheel, true)
            .unwrap();
        assert_eq!(dev2.transport().commit_count(), 1);
        assert_eq!(dev2.transport().tables().wheel(), &modified_wheel);
    }

    #[test]
    fn persistent_session_open_failure_returns_error() {
        struct AlwaysStaleTransport;
        impl DeviceTransport for AlwaysStaleTransport {
            fn send_feature(&mut self, _data64: &[u8; PACKET_SIZE]) -> Result<(), ProtocolError> {
                Ok(())
            }
            fn get_feature(&mut self) -> Result<[u8; PACKET_SIZE], ProtocolError> {
                Ok(cmd_packet(&[0x04, 0x18, 0x00, 0xFF]))
            }
        }

        let mut dev = SonixDevice::new(AlwaysStaleTransport);
        let err = dev.read_table(TableId::Wheel).unwrap_err();
        assert!(matches!(err, ProtocolError::SessionOpenFailed(prefix) if prefix[3] == 0xFF));
    }

    #[test]
    fn checksum_mismatch_aborts_before_04_f0_commit_and_recovers_next_session() {
        let initial = DeviceTables::blank_valid();
        let baseline = DeviceTables::demo_baseline();
        let transport = MockHidTransport::new(initial.clone()).with_corrupt_checksum(true);
        let mut dev = SonixDevice::new(transport);

        let err = dev
            .write_table(TableId::Wheel, baseline.wheel(), true)
            .unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::ChecksumMismatch {
                table: TableId::Wheel,
                ..
            }
        ));
        // Gate 4 invariant: 04 f0 MUST NOT be sent on checksum mismatch.
        assert_eq!(dev.transport().commit_count(), 0);
        assert_eq!(dev.transport().tables(), &initial);

        // Once checksum corruption clears, the next transaction resets the unclosed session
        // via 04 18 00 ff -> retry 04 18 00 01 and commits cleanly.
        dev.transport_mut().set_corrupt_checksum(false);
        dev.write_table(TableId::Wheel, baseline.wheel(), true)
            .unwrap();
        assert_eq!(dev.transport().commit_count(), 1);
        assert_eq!(dev.transport().tables().wheel(), baseline.wheel());
    }

    #[test]
    fn read_checksum_mismatch_and_verify_nack_errors() {
        // Transport that ACKs 04 18 and 04 25, accepts chunks, then NACKs 04 02.
        struct VerifyNackTransport {
            last_op: u8,
            in_chunks: usize,
            commits_seen: usize,
        }
        impl DeviceTransport for VerifyNackTransport {
            fn send_feature(&mut self, data64: &[u8; PACKET_SIZE]) -> Result<(), ProtocolError> {
                if self.in_chunks > 0 {
                    self.in_chunks -= 1;
                    return Ok(());
                }
                self.last_op = data64[1];
                if self.last_op == 0x25 {
                    self.in_chunks = usize::from(data64[8]);
                } else if self.last_op == 0xF0 {
                    self.commits_seen += 1;
                }
                Ok(())
            }
            fn get_feature(&mut self) -> Result<[u8; PACKET_SIZE], ProtocolError> {
                let status = if self.last_op == 0x02 { 0xFF } else { 0x01 };
                Ok(cmd_packet(&[0x04, self.last_op, 0x00, status]))
            }
        }

        let baseline = DeviceTables::demo_baseline();
        let mut dev =
            SonixDevice::new(MockHidTransport::new(baseline.clone()).with_corrupt_checksum(true));
        let err = dev.read_table(TableId::Top).unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::ChecksumMismatch {
                table: TableId::Top,
                ..
            }
        ));

        let mut dev_nack = SonixDevice::new(VerifyNackTransport {
            last_op: 0,
            in_chunks: 0,
            commits_seen: 0,
        });
        let err = dev_nack
            .write_table(TableId::Wheel, baseline.wheel(), true)
            .unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::VerifyCommandFailed {
                table: TableId::Wheel,
                ..
            }
        ));
        assert_eq!(dev_nack.transport().commits_seen, 0);
    }

    #[test]
    fn read_nack_and_write_select_nack_and_commit_nack_errors() {
        let baseline = DeviceTables::demo_baseline();

        let mut read_nack_dev =
            SonixDevice::new(MockHidTransport::new(baseline.clone()).with_read_nack(true));
        let err = read_nack_dev.read_table(TableId::Top).unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::ReadNack {
                table: TableId::Top,
                ..
            }
        ));

        let mut write_nack_dev =
            SonixDevice::new(MockHidTransport::new(baseline.clone()).with_write_select_nack(true));
        let err = write_nack_dev
            .write_table(TableId::Wheel, baseline.wheel(), true)
            .unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::WriteSelectFailed {
                table: TableId::Wheel,
                ..
            }
        ));
        assert_eq!(write_nack_dev.transport().commit_count(), 0);

        let mut commit_nack_dev =
            SonixDevice::new(MockHidTransport::new(baseline.clone()).with_commit_nack(true));
        let err = commit_nack_dev
            .write_table(TableId::Wheel, baseline.wheel(), true)
            .unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::CommitFailed {
                table: TableId::Wheel,
                ..
            }
        ));
        assert_eq!(commit_nack_dev.transport().commit_count(), 0);
    }

    #[test]
    fn readback_mismatch_returns_structured_error_when_verify_enabled() {
        let baseline = DeviceTables::demo_baseline();
        let transport =
            MockHidTransport::new(DeviceTables::blank_valid()).with_corrupt_readback(true);
        let mut dev = SonixDevice::new(transport);

        let err = dev
            .write_table(TableId::Wheel, baseline.wheel(), true)
            .unwrap_err();
        match err {
            ProtocolError::ReadbackMismatch {
                table,
                mismatched_bytes,
                first_offset,
                expected_sum,
                actual_sum,
            } => {
                assert_eq!(table, TableId::Wheel);
                assert_eq!(mismatched_bytes, 1);
                assert_eq!(first_offset, 0);
                assert_eq!(expected_sum, checksum16(baseline.wheel()));
                assert_ne!(expected_sum, actual_sum);
            }
            other => panic!("expected ReadbackMismatch, got {other:?}"),
        }

        // With verify_readback = false, write commits without reading back.
        let transport2 =
            MockHidTransport::new(DeviceTables::blank_valid()).with_corrupt_readback(true);
        let mut dev2 = SonixDevice::new(transport2);
        dev2.write_table(TableId::Wheel, baseline.wheel(), false)
            .unwrap();
        assert_eq!(dev2.transport().commit_count(), 1);
    }

    #[test]
    fn gate1_and_gate3_reject_invalid_payloads_before_hid_io() {
        struct PanicTransport;
        impl DeviceTransport for PanicTransport {
            fn send_feature(&mut self, _data64: &[u8; PACKET_SIZE]) -> Result<(), ProtocolError> {
                panic!("HID transport must never be called when pre-flight gates fail");
            }
            fn get_feature(&mut self) -> Result<[u8; PACKET_SIZE], ProtocolError> {
                panic!("HID transport must never be called when pre-flight gates fail");
            }
        }

        let mut dev = SonixDevice::new(PanicTransport);

        // Gate 3: wrong size
        let err = dev
            .write_table(TableId::Wheel, &[0u8; 63], true)
            .unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::InvalidPayloadSize {
                table: TableId::Wheel,
                expected: 64,
                actual: 63
            }
        ));

        // Gate 1: corrupt tail magic
        let mut bad_wheel = *DeviceTables::demo_baseline().wheel();
        bad_wheel[62] = 0x00;
        let err = dev
            .write_table(TableId::Wheel, &bad_wheel, true)
            .unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::ValidationFailed {
                table: TableId::Wheel,
                ..
            }
        ));

        // Gate 1: corrupt lighting padding
        let mut bad_lighting = *DeviceTables::demo_baseline().lighting();
        bad_lighting[400] = 0x55;
        let err = dev
            .write_table(TableId::Lighting, &bad_lighting, true)
            .unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::ValidationFailed {
                table: TableId::Lighting,
                ..
            }
        ));
    }

    #[test]
    fn memory_device_enforces_validation_and_logs_reads_writes() {
        let mut mem = MemoryDevice::from_backup_dir(backups_dir()).unwrap();
        let top = mem.read_table(TableId::Top).unwrap();
        assert_eq!(top.len(), 640);
        assert_eq!(mem.reads(), &[TableId::Top]);

        // Corrupt payload must be rejected with zero writes recorded.
        let mut bad_top = top.clone();
        bad_top[639] = 0x00;
        assert!(matches!(
            mem.write_table(TableId::Top, &bad_top, true),
            Err(ProtocolError::ValidationFailed {
                table: TableId::Top,
                ..
            })
        ));
        assert_eq!(mem.writes(), []);

        // Valid write succeeds and logs cleanly.
        let mut good_top = top;
        good_top[0..4].copy_from_slice(&[0x05, 0x03, 0x00, 0x00]); // blank
        mem.write_table(TableId::Top, &good_top, true).unwrap();
        assert_eq!(mem.writes().len(), 1);
        assert_eq!(mem.tables().top().as_slice(), good_top.as_slice());

        mem.clear_log();
        assert_eq!(mem.reads(), []);
        assert_eq!(mem.writes(), []);
    }

    #[test]
    fn hid_lock_guard_serializes_access_and_releases_on_drop() {
        let lock_path =
            std::env::temp_dir().join(format!("c989m-core-lock-test-{}.lock", std::process::id()));

        let guard1 = HidLockGuard::acquire(&lock_path, Duration::from_millis(200)).unwrap();

        // Contention from a second open file descriptor must time out cleanly.
        let err = HidLockGuard::acquire(&lock_path, Duration::from_millis(80)).unwrap_err();
        assert!(matches!(err, ProtocolError::LockTimeout(ref p) if p == &lock_path));

        // Dropping guard1 immediately releases the lock for guard2.
        drop(guard1);
        let guard2 = HidLockGuard::acquire(&lock_path, Duration::from_millis(200)).unwrap();
        drop(guard2);

        let _ = std::fs::remove_file(&lock_path);
    }

    #[test]
    fn read_nack_requires_trailing_zero_padding() {
        let mut tables = DeviceTables::demo_baseline();
        // Craft a valid Top table whose first 4 bytes mimic `04 10 00 ff` while bytes 4..64 are non-zero.
        tables.top_mut()[0..4].copy_from_slice(&[0x04, 0x10, 0x00, 0xFF]);
        tables.top_mut()[4..8].copy_from_slice(&[0x01, 0x02, 0x03, 0x04]);

        let mut dev = SonixDevice::new(MockHidTransport::new(tables.clone()));
        let read_back = dev.read_table(TableId::Top).unwrap();
        assert_eq!(read_back.as_slice(), tables.top());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_lock_path_permissions_symlink_guard_and_rdesc_verification() {
        use std::os::unix::fs::PermissionsExt;

        // Lock path resolution rules
        assert_eq!(
            platform::resolve_lock_path(Some("/custom/lock"), Some("/run/user/1000"), Some(1000)),
            PathBuf::from("/custom/lock")
        );
        assert_eq!(
            platform::resolve_lock_path(None, Some("/run/user/1000"), Some(1000)),
            PathBuf::from("/run/user/1000/c989mctl.lock")
        );
        assert_eq!(
            platform::resolve_lock_path(None, Some(""), Some(1000)),
            PathBuf::from("/tmp/c989mctl-1000.lock")
        );
        assert_eq!(
            platform::resolve_lock_path(None, None, Some(42)),
            PathBuf::from("/tmp/c989mctl-42.lock")
        );
        assert!(platform::current_euid().is_some());

        // Lock file created with 0o600 and refuses symlinks
        let dir = std::env::temp_dir().join(format!("c989m-core-lock-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let real_lock = dir.join("c989mctl.lock");
        let guard = HidLockGuard::acquire(&real_lock, Duration::from_millis(100)).unwrap();
        let mode = std::fs::metadata(&real_lock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        drop(guard);

        let sym_lock = dir.join("sym.lock");
        std::os::unix::fs::symlink(&real_lock, &sym_lock).unwrap();
        let err = HidLockGuard::acquire(&sym_lock, Duration::from_millis(100)).unwrap_err();
        assert!(
            matches!(err, ProtocolError::Io(ref io_err) if io_err.kind() == std::io::ErrorKind::InvalidInput)
        );

        // Report descriptor check rejects unrelated 0c45:8006 OEM boards
        let mut stock_rdesc = vec![0u8; 79];
        stock_rdesc[59..62].copy_from_slice(&[0x2A, 0x65, 0x00]);
        assert!(platform::is_valid_if00_report_descriptor(&stock_rdesc));

        let mut patched_rdesc = vec![0u8; 79];
        patched_rdesc[59..62].copy_from_slice(&[0x2A, 0xFF, 0x00]);
        assert!(platform::is_valid_if00_report_descriptor(&patched_rdesc));

        let mut foreign_rdesc = vec![0u8; 79];
        foreign_rdesc[59..62].copy_from_slice(&[0x2A, 0x73, 0x00]);
        assert!(!platform::is_valid_if00_report_descriptor(&foreign_rdesc));
        assert!(!platform::is_valid_if00_report_descriptor(&vec![0u8; 268]));

        // Sysfs verification via mock root
        let mock_sys = dir.join("sys");
        let hr5_dev = mock_sys.join("class/hidraw/hidraw5/device");
        let hr6_dev = mock_sys.join("class/hidraw/hidraw6/device");
        std::fs::create_dir_all(&hr5_dev).unwrap();
        std::fs::create_dir_all(&hr6_dev).unwrap();
        std::fs::write(hr5_dev.join("report_descriptor"), &patched_rdesc).unwrap();
        std::fs::write(hr6_dev.join("report_descriptor"), &foreign_rdesc).unwrap();

        assert!(platform::sysfs_rdesc_matches_c989m(
            Path::new("/dev/hidraw5"),
            &mock_sys
        ));
        assert!(!platform::sysfs_rdesc_matches_c989m(
            Path::new("/dev/hidraw6"),
            &mock_sys
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_device_info_04_05_parses_v1_82_and_bcd_formats_cleanly() {
        assert_eq!(BcdVersion::V1_82.raw(), 0x0182);
        assert_eq!(BcdVersion::V1_82.to_string(), "1.82");
        assert_eq!(BcdVersion::new(0x0105).to_string(), "1.05");

        let mut dev = SonixDevice::new(MockHidTransport::new(DeviceTables::demo_baseline()));
        let info = dev.read_device_info().unwrap();
        assert_eq!(info.header, DEVICE_INFO_HEADER);
        assert_eq!(info.vid, VID_SONIX);
        assert_eq!(info.pid, PID_C989M);
        assert_eq!(info.bcd_version, BcdVersion::V1_82);
        assert!(info.is_c989m_identity());
        assert_eq!(info.usb_bcd_matches(), None);
    }

    #[test]
    fn device_info_04_05_nack_checksum_bad_header_and_usb_bcd_fallback() {
        // Matching and mismatching USB bcdDevice cross-checks
        let mut dev_match = SonixDevice::new(
            MockHidTransport::new(DeviceTables::demo_baseline())
                .with_usb_bcd_device(Some(BcdVersion::V1_82)),
        );
        let info = dev_match.read_device_info().unwrap();
        assert_eq!(info.usb_bcd_matches(), Some(true));

        let mut dev_mismatch = SonixDevice::new(
            MockHidTransport::new(DeviceTables::demo_baseline())
                .with_usb_bcd_device(Some(BcdVersion::new(0x0180))),
        );
        assert_eq!(
            dev_mismatch.read_device_info().unwrap().usb_bcd_matches(),
            Some(false)
        );

        // Sibling PID 0x8009 is recognized as C989M identity, foreign PID is not
        let mut alt_block = default_device_info_block();
        alt_block[6..8].copy_from_slice(&PID_C989M_ALT.to_le_bytes());
        let mut dev_alt = SonixDevice::new(
            MockHidTransport::new(DeviceTables::blank_valid()).with_device_info(alt_block),
        );
        let alt_info = dev_alt.read_device_info().unwrap();
        assert!(alt_info.is_c989m_identity());

        let mut foreign_block = default_device_info_block();
        foreign_block[6..8].copy_from_slice(&PID_SONIX_BOOTROM.to_le_bytes());
        let mut dev_foreign = SonixDevice::new(
            MockHidTransport::new(DeviceTables::blank_valid()).with_device_info(foreign_block),
        );
        assert!(!dev_foreign.read_device_info().unwrap().is_c989m_identity());

        // 04 05 NACK -> InvalidDeviceInfo, but query_firmware_version falls back to USB bcdDevice
        let mut dev_nack = SonixDevice::new(
            MockHidTransport::new(DeviceTables::blank_valid())
                .with_read_nack(true)
                .with_usb_bcd_device(Some(BcdVersion::V1_82)),
        );
        assert!(matches!(
            dev_nack.read_device_info(),
            Err(ProtocolError::InvalidDeviceInfo(_))
        ));
        assert_eq!(
            dev_nack.query_firmware_version().unwrap(),
            BcdVersion::V1_82
        );

        // Without USB bcdDevice fallback, query_firmware_version surfaces InvalidDeviceInfo
        let mut dev_nack_no_usb = SonixDevice::new(
            MockHidTransport::new(DeviceTables::blank_valid()).with_read_nack(true),
        );
        assert!(matches!(
            dev_nack_no_usb.query_firmware_version(),
            Err(ProtocolError::InvalidDeviceInfo(_))
        ));

        // 04 02 checksum mismatch on 04 05 -> InvalidDeviceInfo
        let mut dev_bad_csum = SonixDevice::new(
            MockHidTransport::new(DeviceTables::blank_valid()).with_corrupt_checksum(true),
        );
        assert!(matches!(
            dev_bad_csum.read_device_info(),
            Err(ProtocolError::InvalidDeviceInfo(msg)) if msg.contains("checksum mismatch")
        ));

        // Bad 04 05 header (!= 40 30 00 00) -> InvalidDeviceInfo
        let mut bad_hdr = default_device_info_block();
        bad_hdr[0] = 0x00;
        let mut dev_bad_hdr = SonixDevice::new(
            MockHidTransport::new(DeviceTables::blank_valid()).with_device_info(bad_hdr),
        );
        assert!(matches!(
            dev_bad_hdr.read_device_info(),
            Err(ProtocolError::InvalidDeviceInfo(msg)) if msg.contains("header")
        ));
    }

    #[test]
    fn bootrom_recovery_mode_rejects_all_runtime_04_18_operations_with_zero_io() {
        let mut dev = SonixDevice::new(
            MockHidTransport::new(DeviceTables::demo_baseline())
                .with_mode(DeviceMode::BootRomRecovery),
        );
        assert!(matches!(
            dev.read_device_info(),
            Err(ProtocolError::BootRomModeUnsupported)
        ));
        assert!(matches!(
            dev.query_firmware_version(),
            Err(ProtocolError::BootRomModeUnsupported)
        ));
        assert!(matches!(
            dev.read_table(TableId::Wheel),
            Err(ProtocolError::BootRomModeUnsupported)
        ));
        assert!(matches!(
            dev.write_table(TableId::Wheel, DeviceTables::demo_baseline().wheel(), true),
            Err(ProtocolError::BootRomModeUnsupported)
        ));
        assert_eq!(dev.transport().transactions(), 0);
        assert_eq!(dev.transport().commit_count(), 0);
    }

    #[test]
    fn transaction_spanning_hid_lock_guard_and_c989m_lock_held_env_prevent_deadlock() {
        let lock_path = std::env::temp_dir().join(format!(
            "c989m-core-spanning-lock-{}.lock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&lock_path);

        // Parse rules for C989M_LOCK_HELD
        assert!(lock_held_env_value(Some("1")));
        assert!(lock_held_env_value(Some(" 1\n")));
        assert!(!lock_held_env_value(Some("0")));
        assert!(!lock_held_env_value(Some("true")));
        assert!(!lock_held_env_value(Some("")));
        assert!(!lock_held_env_value(None));

        // Acquire outer transaction-spanning lock (Stage 2 of SR-11).
        let outer = HidLockGuard::acquire(&lock_path, Duration::from_millis(200)).unwrap();

        // Concurrent unlocked transport is blocked by the outer flock.
        let mut contender = SonixDevice::new(
            MockHidTransport::new(DeviceTables::demo_baseline())
                .with_lock_file(&lock_path, Duration::from_millis(60)),
        );
        assert!(matches!(
            contender.read_table(TableId::Settings),
            Err(ProtocolError::LockTimeout(_))
        ));

        // Inner backup & post-reboot restore transports with `.with_held_lock(true)` run cleanly
        // without deadlocking AND without dropping the outer flock!
        let mut inner_backup = SonixDevice::new(
            MockHidTransport::new(DeviceTables::demo_baseline())
                .with_lock_file(&lock_path, Duration::from_millis(60))
                .with_held_lock(true),
        );
        let snap = inner_backup.read_all().unwrap();
        assert_eq!(inner_backup.transport().transactions(), 5);

        let mut inner_restore = SonixDevice::new(
            MockHidTransport::new(DeviceTables::blank_valid())
                .with_lock_file(&lock_path, Duration::from_millis(60))
                .with_held_lock(true),
        );
        inner_restore
            .write_table(TableId::Wheel, snap.wheel(), true)
            .unwrap();
        assert_eq!(
            inner_restore.read_device_info().unwrap().bcd_version,
            BcdVersion::V1_82
        );

        // C989M_LOCK_HELD=1 also bypasses per-call flock acquisition when outer wrapper holds lock.
        let env_guard = begin_locked_transaction_with_env(
            false,
            Some("1"),
            &lock_path,
            Duration::from_millis(60),
        )
        .unwrap();
        assert!(env_guard.is_none());

        // Verify outer flock remained continuously held across every inner call!
        assert!(matches!(
            HidLockGuard::acquire(&lock_path, Duration::from_millis(60)),
            Err(ProtocolError::LockTimeout(_))
        ));

        drop(outer);
        let after = HidLockGuard::acquire(&lock_path, Duration::from_millis(200)).unwrap();
        drop(after);
        let _ = std::fs::remove_file(&lock_path);
    }

    #[test]
    fn cold_boot_leading_ack_and_verify_echo_retry_succeed_on_04_05_and_tables() {
        let baseline = DeviceTables::demo_baseline();

        // 1) Cold-boot leading ACK on `04 05` (`read_device_info`) followed by warm `read_all`.
        let mut dev_info_first = SonixDevice::new(
            MockHidTransport::new(baseline.clone())
                .with_cold_boot_ack(true)
                .with_verify_echo_delays(2),
        );
        let info = dev_info_first.read_device_info().unwrap();
        assert_eq!(info.bcd_version, BcdVersion::V1_82);
        assert!(!dev_info_first.transport().cold_boot_ack);
        let snap = dev_info_first.read_all().unwrap();
        assert_eq!(snap, baseline);

        // 2) Cold-boot leading ACK directly on `04 10` (`read_table(Top)`) with progress callbacks.
        let mut dev_table_first = SonixDevice::new(
            MockHidTransport::new(baseline.clone())
                .with_cold_boot_ack(true)
                .with_verify_echo_delays(1),
        );
        let mut steps = Vec::new();
        let top = dev_table_first
            .read_table_with_progress(TableId::Top, &mut |done, total| steps.push((done, total)))
            .unwrap();
        assert_eq!(top.as_slice(), baseline.top());
        assert_eq!(steps.len(), 10);
        assert_eq!(steps.first().copied(), Some((1, 10)));
        assert_eq!(steps.last().copied(), Some((10, 10)));
        assert!(!dev_table_first.transport().cold_boot_ack);

        // 3) 3+ consecutive unprocessed `04 02 00 00...` echoes exhaust retries and fail cleanly.
        let mut dev_stuck_echo =
            SonixDevice::new(MockHidTransport::new(baseline).with_verify_echo_delays(3));
        assert!(matches!(
            dev_stuck_echo.read_table(TableId::Wheel),
            Err(ProtocolError::VerifyCommandFailed {
                table: TableId::Wheel,
                reply: [0x04, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            })
        ));
    }
}
