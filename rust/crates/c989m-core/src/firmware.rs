//! Firmware container loader, `SR-7` validator, and SONiX `SN32F248B` Mask-ROM ISP engine.
//!
//! Supports `PE32`/`PE32+` `.rsrc` PKZIP (`object` + `zip`), `I32HEX` `0x00` gap-fill (`ihex`),
//! raw `64 KiB` `.bin`, and `sha2` SHA-256 hashing — all in memory, with zero external processes
//! and zero temporary files. Also hosts the 10-stage firmware update / `0c45:7040` BootROM
//! recovery pipeline ([`run_firmware_update`]) with live ([`LiveFirmwareHost`]) and deterministic
//! offline ([`SimulatedFirmwareHost`]) backends.
//!
//! Hardware provenance notice (*Works On My Machine / YMMV*): all internal NOR flash offsets
//! (`0x0000..0xFFFF`), OEM Enter-ISP magic (`AA 42 89 5A FF 71 62 CC`), `0x7855` halfword
//! checksum (`0x00` erased-NOR gap fill), and `SN32F248B` (`0x00000320`) Mask-ROM ISP commands
//! were proven on a single retail Cloud Nine C989M unit (`0c45:8006`, firmware `1.82.0.0` +
//! Mask-ROM `0c45:7040`). Other batches and sibling PIDs (`0c45:8009`) are untested.

use std::fmt;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use object::LittleEndian as LE;
use object::pe::{ImageNtHeaders32, ImageNtHeaders64, ImageResourceDataEntry, RT_RCDATA};
use object::read::pe::{
    ImageNtHeaders, PeFile, ResourceDirectory, ResourceDirectoryEntryData, ResourceDirectoryTable,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::backup::{self, BackupError};
use crate::protocol::{
    BcdVersion, DEVICE_INFO_HEADER, DeviceInfoReport, DeviceMode, DeviceTables, DeviceTransport,
    HidLockGuard, HidapiTransport, MockHidTransport, PID_C989M, PID_C989M_ALT, ProtocolError,
    SonixDevice, TAIL_MAGIC, TableDevice, TableId, VID_SONIX,
};
use crate::validation::{self, ValidationError};

/// Exact decoded `SN32F248B` internal NOR flash image size (`64 KiB` = `1,024 × 64 B` pages).
pub const FIRMWARE_IMAGE_SIZE: usize = 65_536;
/// Heap-allocated, thread-safe `64 KiB` (`65,536 B`) firmware image shared across UI and worker threads.
pub type SharedFirmwareImage = Arc<[u8; FIRMWARE_IMAGE_SIZE]>;
/// Fixed SONiX Mask-ROM ISP flash page / HID Feature Report chunk size in bytes.
pub const FIRMWARE_PAGE_SIZE: usize = 64;
/// Total number of `64 B` flash pages in `SN32F248B` internal NOR flash.
pub const FIRMWARE_TOTAL_PAGES: usize = FIRMWARE_IMAGE_SIZE / FIRMWARE_PAGE_SIZE;
/// Hard per-entry uncompressed size cap (`4 MiB`) when reading `RT_RCDATA/4011` PKZIP archives.
pub const MAX_ZIP_ENTRY_BYTES: usize = 4 * 1024 * 1024;

/// Cloud Nine C989M OEM runtime Enter-ISP Feature Report trigger (`if00`, `0x149C` in `v1.82`).
pub const OEM_ENTER_ISP_MAGIC: [u8; 8] = [0xAA, 0x42, 0x89, 0x5A, 0xFF, 0x71, 0x62, 0xCC];
/// SONiX `CS1` Code Security option word (`0xAAAA5555` LE) stored at `0xFFFC..0xFFFF`.
pub const SONIX_CS1_FOOTER_LE: [u8; 4] = [0x55, 0x55, 0xAA, 0xAA];
/// Internal NOR flash byte offsets of the 6 factory runtime table `0xAA 0x55` tail markers.
pub const FACTORY_TABLE_TAIL_OFFSETS: [usize; 6] = [
    0x90BE, // settings_0x16 tail
    0x933E, // top_0x10 tail
    0x978E, // lighting_0x12 active record tail
    0xA3FE, // hardware macros 0x14 tail
    0xA43E, // wheel_0x24 tail
    0xA6BE, // fn_0x26 tail
];

/// SONiX Mask-ROM ISP BootROM ACK literal (`0xFAFAFAFA` LE).
pub const ISP_BOOTROM_ACK: u32 = 0xFAFA_FAFA;
/// SONiX `SN32F248B` / `SN32F240B` Mask-ROM Chip/ROM ID (`0x00000320` LE).
pub const ISP_CHIP_ID_SN32F248B: u32 = 0x0000_0320;
/// Forbidden mass-production-locked security halfword (`0xAA55` LE) checked in ISP Step 1 (`0x01`).
pub const ISP_SECURITY_LOCKED_MP: u16 = 0xAA55;
/// `CodeSecurity = 1` (`CS1`) command halfword (`0x5A5A` LE) written in ISP Step 2 (`0x03`).
pub const ISP_SECURITY_CS1_CMD: u16 = 0x5A5A;
/// Full-chip `64 KiB` page count (`1,024` = `0x0400`) passed to ISP Step 3 (`0x05`).
pub const ISP_FLASH_PAGE_COUNT: u16 = 0x0400;
/// Minimum post-write pacing delay in milliseconds after each `64 B` ISP flash page (`>= 8 ms`).
pub const ISP_PAGE_PACING_MS: u64 = 8;

/// Input firmware file container format detected purely in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirmwareContainerFormat {
    /// Official Windows updater executable (`PE32` `.rsrc` `RT_RCDATA/4011` PKZIP).
    Pe32Exe,
    /// Standalone Intel HEX (`I32HEX`, decoded over a `0x00`-prefilled `64 KiB` buffer).
    IntelHex,
    /// Raw `65,536`-byte (`64 KiB`) internal NOR flash binary image.
    RawBin,
}

impl FirmwareContainerFormat {
    /// Short human-readable container format label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pe32Exe => "PE32 Executable (.exe)",
            Self::IntelHex => "Intel HEX (.hex)",
            Self::RawBin => "Raw 64 KiB Binary (.bin)",
        }
    }
}

impl fmt::Display for FirmwareContainerFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Offline `SR-7` structural & authenticity inspection report for a candidate firmware image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareInspection {
    /// `true` iff all required `SR-7` structural and authenticity checks passed.
    pub valid: bool,
    /// Detected input container format (`Pe32Exe`, `IntelHex`, or `RawBin`).
    pub container_format: FirmwareContainerFormat,
    /// Inner archive/member source name when extracted from a container (e.g. `SN32F240B_32.hex`).
    pub source_member: Option<String>,
    /// Target controller identifier (`"SN32F248B"`).
    pub chip_name: String,
    /// Decoded payload size in bytes (`65,536` for valid images).
    pub image_size: usize,
    /// Embedded USB Vendor ID if a C989M USB Device Descriptor was located (`0x0C45`).
    pub usb_vid: Option<u16>,
    /// Embedded USB Product ID if located (`0x8006` or `0x8009`).
    pub usb_pid: Option<u16>,
    /// Embedded BCD firmware version (e.g. `BcdVersion(0x0182)` -> `"1.82"`).
    pub bcd_version: Option<BcdVersion>,
    /// `0x00`-filled `64 KiB` lowercase hexadecimal SHA-256 digest.
    pub sha256: String,
    /// SONiX Mask-ROM 16-bit little-endian halfword wrapping checksum (`0x7855` for `v1.82`).
    pub halfword_checksum16: u16,
    /// ARMv6-M `Initial_SP` word at `0x0000..0x0004` (`0x20001658` in `v1.82`).
    pub initial_sp: u32,
    /// ARMv6-M `Reset_Handler` Thumb entry point at `0x0004..0x0008` (`0x00005B41` in `v1.82`).
    pub reset_handler: u32,
    /// Optional `I32HEX` `StartLinearAddress` (`0x05` record, e.g. `0x000000C1`).
    pub start_linear_address: Option<u32>,
    /// `SR-7.2`: ARMv6-M `Initial_SP` and odd Thumb `Reset_Handler` check passed.
    pub vectors_ok: bool,
    /// `SR-7.3`: Embedded Cloud Nine C989M (`0c45:8006` / `0c45:8009`) USB descriptor check passed.
    pub descriptor_ok: bool,
    /// `SR-7.4`: Embedded C989 OEM Enter-ISP magic (`AA 42 89 5A FF 71 62 CC`) present.
    pub enter_isp_magic_ok: bool,
    /// `SR-7.5`: All 6 factory config table `0xAA 0x55` tail markers present.
    pub factory_tails_ok: bool,
    /// `SR-7.6`: SONiX `CS1` footer (`55 55 AA AA`) present at `0xFFFC..0xFFFF`.
    pub cs1_footer_ok: bool,
    /// Human-readable `SR-7` validation errors (empty when `valid == true`).
    pub errors: Vec<String>,
    /// Non-blocking informational warnings.
    pub warnings: Vec<String>,
}

/// Milestone phase of the 10-stage firmware update and `0c45:7040` BootROM recovery pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirmwarePhase {
    /// Milestone 1: Read, validate (`SR-3`), and `fsync`-persist all 5 runtime tables (`SR-9`).
    BackingUpTables,
    /// Milestone 2: Transmit C989 OEM Enter-ISP magic (`AA 42 89 5A...`) and enter Mask-ROM (`SR-8.1`).
    EnteringIsp,
    /// Milestone 3: ISP `0x01` handshake (`0x0320`), `0x03` `CS1`, and `0x05` `64 KiB` mass erase (`SR-8.2`).
    HandshakingAndErasing,
    /// Milestone 4: Stream `1,024 × 64 B` raw firmware pages (`>= 8 ms` pacing).
    Programming,
    /// Milestone 5: Verify pre-`0x07` Mask-ROM 16-bit LE halfword checksum (`SR-10`).
    VerifyingChecksum,
    /// Milestone 6: ISP `0x07` reboot, `0c45:8006` re-enumeration poll, version verify, and 5-table restore.
    RebootingAndRestoring,
}

impl FirmwarePhase {
    /// All 6 UI milestone phases in canonical execution order.
    pub const ALL: [Self; 6] = [
        Self::BackingUpTables,
        Self::EnteringIsp,
        Self::HandshakingAndErasing,
        Self::Programming,
        Self::VerifyingChecksum,
        Self::RebootingAndRestoring,
    ];

    /// 1-based milestone step number (`1..=6`).
    pub const fn step_number(self) -> u8 {
        match self {
            Self::BackingUpTables => 1,
            Self::EnteringIsp => 2,
            Self::HandshakingAndErasing => 3,
            Self::Programming => 4,
            Self::VerifyingChecksum => 5,
            Self::RebootingAndRestoring => 6,
        }
    }

    /// Human-readable milestone description for CLI and GUI progress trackers.
    pub const fn label(self) -> &'static str {
        match self {
            Self::BackingUpTables => "Back up 5 runtime tables to disk (fsync)",
            Self::EnteringIsp => "Enter SONiX Mask-ROM ISP mode",
            Self::HandshakingAndErasing => "Verify SN32F248B (0x0320) & erase 64 KiB NOR flash",
            Self::Programming => "Stream 1,024 × 64 B firmware pages",
            Self::VerifyingChecksum => "Verify Mask-ROM 16-bit halfword checksum",
            Self::RebootingAndRestoring => "Reboot 0c45:8006, verify version & restore 5 tables",
        }
    }
}

impl fmt::Display for FirmwarePhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Execution options controlling the 10-stage firmware update / BootROM recovery pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FirmwareUpdateOpts {
    /// Skip post-reboot 5-table configuration restore (`--factory-defaults`); still writes pre-flash backup in Runtime mode (`SR-9`).
    pub factory_defaults: bool,
    /// Optional backup directory to restore after `0c45:7040` BootROM recovery.
    pub restore_from: Option<PathBuf>,
    /// Allow images lacking factory `0xAA 0x55` config table tails (CLI `--allow-custom-firmware` only).
    pub allow_custom_firmware: bool,
    /// Validate image and device/backup state without writing backups or sending ISP commands.
    pub dry_run: bool,
}

/// Outcome report produced upon completing a firmware update or `0c45:7040` BootROM recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareUpdateReport {
    /// Initial USB attachment mode prior to ISP entry (`Runtime` `0c45:8006` or `BootRomRecovery` `0c45:7040`).
    pub initial_mode: DeviceMode,
    /// Embedded target BCD firmware version from the programmed image.
    pub target_version: Option<BcdVersion>,
    /// Live BCD firmware version verified after `0c45:8006` reboot via `04 05` / `bcdDevice`.
    pub verified_version: Option<BcdVersion>,
    /// Confirmed 16-bit LE halfword checksum (`0x7855` for `v1.82`).
    pub halfword_checksum16: u16,
    /// `0x00`-filled `64 KiB` lowercase SHA-256 hex digest of the programmed image.
    pub sha256: String,
    /// Number of `64 B` pages streamed (`1,024` for a full flash, `0` for `dry_run`).
    pub pages_written: usize,
    /// Directory containing the `fsync`-persisted pre-flash 5-table `.bin` backup, if written or restored.
    pub backup_dir: Option<PathBuf>,
    /// Runtime tables restored after reboot (`empty` when `factory_defaults` or cold recovery without `restore_from`).
    pub restored_tables: Vec<TableId>,
    /// `true` when executed in `dry_run` or Demo simulation mode (zero live USB writes).
    pub simulated: bool,
}

/// Structured errors returned by firmware container ingestion, `SR-7` validation, and `SN32F248B` ISP execution.
#[derive(Debug, Error)]
pub enum FirmwareError {
    /// Input file bytes did not match `.exe` (`MZ`), `.hex` (`:`), or `65,536 B` `.bin`.
    #[error("Unsupported firmware container format: {0}")]
    UnsupportedFormat(String),
    /// `PE32` resource `RT_RCDATA/4012` indicated an encrypted vendor container (`!= 0x00`).
    #[error("Encrypted PE32 firmware container (RT_RCDATA/4012 != 0x00) is not supported")]
    EncryptedContainer,
    /// `PE32` / `.rsrc` parsing failed.
    #[error("PE32 resource extraction failed: {0}")]
    PeParse(String),
    /// Embedded PKZIP extraction or CRC-32 check failed.
    #[error("Firmware ZIP archive error: {0}")]
    ZipExtract(String),
    /// An embedded ZIP entry exceeded the `4 MiB` safety cap.
    #[error("Firmware ZIP entry '{name}' exceeds {max_bytes}-byte safety cap")]
    ZipEntryTooLarge {
        /// Archive member path.
        name: String,
        /// Maximum allowed uncompressed size in bytes.
        max_bytes: usize,
    },
    /// Intel HEX record targeted an address outside the `64 KiB` (`0x0000..0xFFFF`) flash window.
    #[error("Intel HEX record at 0x{address:04X} ({len} B) exceeds 64 KiB flash boundary")]
    HexAddressOverflow {
        /// Linear byte address of the overflowing record.
        address: usize,
        /// Byte length of the record data.
        len: usize,
    },
    /// Malformed Intel HEX framing, checksum, record order, or unsupported segment record.
    #[error("Intel HEX decode error: {0}")]
    IntelHex(String),
    /// `SR-7` structural or authenticity validation rejected the `64 KiB` image before ISP entry.
    #[error("Firmware image failed SR-7 validation: {}", errors.join("; "))]
    ValidationFailed {
        /// Specific `SR-7` check failure descriptions.
        errors: Vec<String>,
    },
    /// ISP Step 1 (`0x01`) reported a non-`SN32F248B` Chip/ROM ID (`SR-8.2` pre-erase abort).
    #[error(
        "ISP Chip ID mismatch: expected 0x{expected:08X} (SN32F248B), got 0x{actual:08X} — aborted before erase"
    )]
    ChipIdMismatch {
        /// Expected `SN32F248B` Chip ID (`0x00000320`).
        expected: u32,
        /// Actual Chip ID returned by BootROM.
        actual: u32,
    },
    /// ISP Step 1 (`0x01`) reported forbidden `0xAA55` MP-locked security state (`SR-8.2` pre-erase abort).
    #[error("MCU reported locked MP security halfword 0x{0:04X} — aborted before erase")]
    SecurityLockedMp(u16),
    /// ISP `0x01` handshake reply failed header/ACK check before erase.
    #[error("ISP 0x01 handshake failed: {0}")]
    IspHandshakeFailed(String),
    /// ISP `0x05` unlock/mass-erase command failed.
    #[error("ISP 0x05 mass-erase failed: {0}")]
    IspEraseFailed(String),
    /// Low-level ISP HID Feature Report transport error prior to mass-erase.
    #[error("ISP transport error: {0}")]
    IspTransfer(String),
    /// Post-`0x05` transfer failure or pre-`0x07` checksum mismatch; `0x07` was withheld so MCU stays in BootROM (`SR-10`).
    #[error(
        "Held in Mask-ROM ISP mode (0x07 reboot withheld): {detail} (expected checksum 0x{expected_checksum:04X}, got {})",
        actual_checksum.map_or_else(|| "none".to_owned(), |c| format!("0x{c:04X}"))
    )]
    HeldInBootRom {
        /// Expected `0x00`-filled 16-bit LE halfword checksum.
        expected_checksum: u16,
        /// Checksum reported by Mask-ROM completion `GET_REPORT`, if readable.
        actual_checksum: Option<u16>,
        /// Human-readable reason `0x07` was withheld.
        detail: String,
        /// Pre-flash backup directory preserved on disk, if any.
        backup_dir: Option<PathBuf>,
    },
    /// Timed out polling for `0c45:8006` (`if00`) runtime USB re-enumeration after `0x07` reboot.
    #[error("Timed out after {timeout_ms} ms waiting for C989M (0c45:8006) to re-enumerate")]
    ReenumerationTimeout {
        /// Poll timeout in milliseconds.
        timeout_ms: u64,
    },
    /// Pre-flash 5-table backup or post-reboot restore error.
    #[error(transparent)]
    Backup(#[from] BackupError),
    /// Runtime `04 18` / `04 05` protocol or `hidraw` lock error.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    /// Runtime table structural validation error.
    #[error(transparent)]
    Validation(#[from] ValidationError),
    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Low-level 64-byte HID Feature Report transport for the SONiX `SN32F248B` Mask-ROM ISP engine.
pub trait IspTransport: Send {
    /// Current attachment mode (`Runtime` `0c45:8006` or `BootRomRecovery` `0c45:7040`).
    fn initial_mode(&self) -> DeviceMode;
    /// Send a 64-byte Feature Report (Report ID `0x00`) and sleep `post_delay`.
    fn send_isp_feature(
        &mut self,
        data64: &[u8; FIRMWARE_PAGE_SIZE],
        post_delay: Duration,
    ) -> Result<(), FirmwareError>;
    /// Read a 64-byte Feature Report (Report ID `0x00`) with erase-safe timeout support.
    fn get_isp_feature(
        &mut self,
        timeout: Duration,
    ) -> Result<[u8; FIRMWARE_PAGE_SIZE], FirmwareError>;
    /// Re-open `0c45:7040` only if the kernel dropped the `0c45:8006` handle after Enter-ISP.
    fn reopen_bootrom_if_needed(&mut self) -> Result<(), FirmwareError>;
    /// Host-side protocol delay between ISP steps (e.g. the `20 ms` pre-`0x03` settle).
    ///
    /// Live transports really sleep; deterministic simulators may account for it virtually.
    fn sleep(&mut self, duration: Duration) {
        if !duration.is_zero() {
            std::thread::sleep(duration);
        }
    }
}

// ISP wire framing & timing below were captured from the vendor updater against one retail
// C989M (`0c45:8006`, `v1.82.0.0`, Mask-ROM `0c45:7040`). Works On My Machine / YMMV.
/// Common `AA 55 00` header following every ISP command opcode byte.
const ISP_CMD_HEADER: [u8; 3] = [0xAA, 0x55, 0x00];
/// Expected `0x05` erase ACK / post-stream completion header (`05 AA 55 00 FA FA FA FA`).
const ISP_COMPLETION_HEADER: [u8; 8] = [0x05, 0xAA, 0x55, 0x00, 0xFA, 0xFA, 0xFA, 0xFA];
/// Settle delay after the hot OEM Enter-ISP trigger (`bx 0x1FFF0301`, `10..50 ms` observed safe).
pub const ISP_ENTER_SETTLE_MS: u64 = 25;
/// Post-`SET_REPORT` delay after ISP command packets (`0x01`, `0x03`, `0x05`).
pub const ISP_COMMAND_DELAY_MS: u64 = 10;
/// Pre-delay before ISP Step 2 (`0x03` `CodeOption` + `CS1`).
pub const ISP_CODE_OPTION_PRE_DELAY_MS: u64 = 20;
/// Default ISP `GET_REPORT` timeout for handshake and completion replies.
pub const ISP_REPLY_TIMEOUT_MS: u64 = 1_000;
/// Erase-safe `GET_REPORT` timeout after the `0x05` `64 KiB` mass erase.
pub const ISP_ERASE_TIMEOUT_MS: u64 = 5_000;
/// Initial wait after `0x07` before polling for `0c45:8006` re-enumeration.
pub const REBOOT_INITIAL_DELAY_MS: u64 = 500;
/// Maximum time to wait for `0c45:8006` (`if00`) re-enumeration after `0x07`.
pub const REENUMERATION_TIMEOUT_MS: u64 = 10_000;
/// Poll interval while waiting for `0c45:8006` re-enumeration.
pub const REENUMERATION_POLL_MS: u64 = 250;

/// `RT_RCDATA` resource ID of the 1-byte vendor encryption flag (`m_bEnableEncryption`).
pub const RCDATA_ENCRYPTION_FLAG_ID: u16 = 4012;
/// `RT_RCDATA` resource ID of the embedded vendor PKZIP archive.
pub const RCDATA_FIRMWARE_ZIP_ID: u16 = 4011;
/// Default firmware archive member when `UISettings.ini` lacks `FWName`.
pub const DEFAULT_FW_MEMBER: &str = "Settings\\FWFiles\\SN32F240B_32.hex";
/// Vendor updater UI settings archive member (UTF-16LE INI).
pub const UISETTINGS_MEMBER: &str = "Settings\\UISettings.ini";

/// Internal NOR flash offsets of the 5 runtime tables inside a `64 KiB` image (`v1.82.0.0`).
pub const FLASH_TABLE_OFFSETS: [(TableId, usize); 5] = [
    (TableId::Top, 0x90C0),
    (TableId::Lighting, 0x9340),
    (TableId::Settings, 0x9080),
    (TableId::Wheel, 0xA400),
    (TableId::Fn, 0xA440),
];
/// Internal NOR flash offset of the `128 B` `04 05` Device Info block.
pub const FLASH_DEVICE_INFO_OFFSET: usize = 0x9000;
/// Unbooted factory NOR flash lighting-region tail offset (`0x97BE`, end of `0x9340..0x97BF`
/// in `C989_FW_Upgrade_V1.82.exe` before runtime `04 12` wire formatting).
pub const FACTORY_LIGHTING_REGION_TAIL_OFFSET: usize = 0x97BE;

fn isp_command(op: u8, args: &[u8]) -> [u8; FIRMWARE_PAGE_SIZE] {
    let mut pkt = [0u8; FIRMWARE_PAGE_SIZE];
    pkt[0] = op;
    pkt[1..4].copy_from_slice(&ISP_CMD_HEADER);
    let n = args.len().min(FIRMWARE_PAGE_SIZE - 4);
    pkt[4..4 + n].copy_from_slice(&args[..n]);
    pkt
}

const fn le_u16(bytes: &[u8; FIRMWARE_PAGE_SIZE], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

const fn le_u32(bytes: &[u8; FIRMWARE_PAGE_SIZE], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Parsed ISP Step 1 (`0x01`) handshake reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IspHandshake {
    /// Mask-ROM Chip/ROM ID (`0x00000320` for `SN32F248B`).
    pub chip_id: u32,
    /// Captured `CodeOption[15:0]`, preserved verbatim in ISP Step 2 (`0x03`).
    pub code_option: u16,
    /// Security halfword (`!= 0xAA55`).
    pub security: u16,
}

/// SONiX `SN32F248B` Mask-ROM ISP state-machine wrapper over any [`IspTransport`].
pub struct SonixIspDevice<T: IspTransport> {
    transport: T,
}

impl<T: IspTransport> SonixIspDevice<T> {
    /// Wrap an [`IspTransport`] in the `SN32F248B` Mask-ROM ISP engine.
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Borrow the underlying [`IspTransport`].
    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// Mutably borrow the underlying [`IspTransport`].
    pub const fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Unwrap and return the underlying [`IspTransport`].
    pub fn into_inner(self) -> T {
        self.transport
    }

    /// Stage 4 (`SR-8.1`): send the C989 OEM Enter-ISP trigger on runtime `0c45:8006` `if00`.
    ///
    /// The C989M EP0 ISR jumps in place (`bx 0x1FFF0301`) into Mask-ROM without USB
    /// re-enumeration; after a `25 ms` settle the same handle is reused, re-opening
    /// `0c45:7040` only if the kernel dropped it.
    pub fn enter_isp_from_runtime(&mut self) -> Result<(), FirmwareError> {
        let mut pkt = [0u8; FIRMWARE_PAGE_SIZE];
        pkt[..OEM_ENTER_ISP_MAGIC.len()].copy_from_slice(&OEM_ENTER_ISP_MAGIC);
        self.transport
            .send_isp_feature(&pkt, Duration::from_millis(ISP_ENTER_SETTLE_MS))?;
        self.transport.reopen_bootrom_if_needed()
    }

    /// ISP Step 1 (`0x01`, `SR-8.2`): verify echo, `0xFAFAFAFA` ACK, Chip ID `0x00000320`, and
    /// `security != 0xAA55`, capturing `CodeOption`. Aborts before any erase on mismatch.
    ///
    /// A transport failure triggers one `reopen_bootrom_if_needed` + retry (dropped handle).
    pub fn handshake(&mut self) -> Result<IspHandshake, FirmwareError> {
        match self.handshake_once() {
            Err(FirmwareError::IspTransfer(first)) => {
                self.transport.reopen_bootrom_if_needed().map_err(|err| {
                    FirmwareError::IspTransfer(format!("{first}; BootROM reopen failed: {err}"))
                })?;
                self.handshake_once()
            }
            other => other,
        }
    }

    fn handshake_once(&mut self) -> Result<IspHandshake, FirmwareError> {
        self.transport.send_isp_feature(
            &isp_command(0x01, &[]),
            Duration::from_millis(ISP_COMMAND_DELAY_MS),
        )?;
        let rx = self
            .transport
            .get_isp_feature(Duration::from_millis(ISP_REPLY_TIMEOUT_MS))?;
        if rx[0] != 0x01 || rx[1..4] != ISP_CMD_HEADER {
            return Err(FirmwareError::IspHandshakeFailed(format!(
                "unexpected 0x01 echo {:02x?}",
                &rx[..8]
            )));
        }
        let ack = le_u32(&rx, 4);
        if ack != ISP_BOOTROM_ACK {
            return Err(FirmwareError::IspHandshakeFailed(format!(
                "BootROM ACK 0x{ack:08X} != 0x{ISP_BOOTROM_ACK:08X}"
            )));
        }
        let chip_id = le_u32(&rx, 8);
        if chip_id != ISP_CHIP_ID_SN32F248B {
            return Err(FirmwareError::ChipIdMismatch {
                expected: ISP_CHIP_ID_SN32F248B,
                actual: chip_id,
            });
        }
        let security = le_u16(&rx, 14);
        if security == ISP_SECURITY_LOCKED_MP {
            return Err(FirmwareError::SecurityLockedMp(security));
        }
        Ok(IspHandshake {
            chip_id,
            code_option: le_u16(&rx, 12),
            security,
        })
    }

    /// ISP Step 2 (`0x03`): after a `20 ms` pre-delay, preserve `CodeOption` and set `CS1`
    /// (`0x5A5A`). `SET_REPORT` only — no `GET_REPORT` is issued.
    pub fn set_code_security(&mut self, code_option: u16) -> Result<(), FirmwareError> {
        self.transport
            .sleep(Duration::from_millis(ISP_CODE_OPTION_PRE_DELAY_MS));
        let [opt_lo, opt_hi] = code_option.to_le_bytes();
        let [cs_lo, cs_hi] = ISP_SECURITY_CS1_CMD.to_le_bytes();
        self.transport.send_isp_feature(
            &isp_command(0x03, &[opt_lo, opt_hi, cs_lo, cs_hi]),
            Duration::from_millis(ISP_COMMAND_DELAY_MS),
        )
    }

    /// ISP Step 3 (`0x05`): unlock, mass-erase `64 KiB` and arm `1,024` pages
    /// (`start = 0`, `count = 0x0400`, `5 s` erase-safe reply timeout).
    pub fn mass_erase(&mut self) -> Result<(), FirmwareError> {
        let [cnt_lo, cnt_hi] = ISP_FLASH_PAGE_COUNT.to_le_bytes();
        self.transport
            .send_isp_feature(
                &isp_command(0x05, &[0x00, 0x00, 0x00, 0x00, cnt_lo, cnt_hi]),
                Duration::from_millis(ISP_COMMAND_DELAY_MS),
            )
            .map_err(|err| FirmwareError::IspEraseFailed(err.to_string()))?;
        let rx = self
            .transport
            .get_isp_feature(Duration::from_millis(ISP_ERASE_TIMEOUT_MS))
            .map_err(|err| FirmwareError::IspEraseFailed(err.to_string()))?;
        if rx[..8] != ISP_COMPLETION_HEADER {
            return Err(FirmwareError::IspEraseFailed(format!(
                "0x05 NACK {:02x?}",
                &rx[..8]
            )));
        }
        Ok(())
    }

    /// ISP Step 4: stream all `1,024 × 64 B` raw pages (no opcode prefix, no intermediate
    /// `GET_REPORT`) with `>= 8 ms` post-write pacing after every page, including page `1,023`.
    pub fn program_pages(
        &mut self,
        image: &[u8; FIRMWARE_IMAGE_SIZE],
        on_page: &mut dyn FnMut(usize, usize),
    ) -> Result<(), FirmwareError> {
        let (pages, _) = image.as_chunks::<FIRMWARE_PAGE_SIZE>();
        for (idx, page) in pages.iter().enumerate() {
            self.transport
                .send_isp_feature(page, Duration::from_millis(ISP_PAGE_PACING_MS))
                .map_err(|err| FirmwareError::IspTransfer(format!("page {idx}: {err}")))?;
            on_page(idx + 1, FIRMWARE_TOTAL_PAGES);
        }
        Ok(())
    }

    /// ISP Step 5: read the single completion `GET_REPORT` and return the Mask-ROM halfword sum.
    pub fn read_completion_checksum(&mut self) -> Result<u16, FirmwareError> {
        let rx = self
            .transport
            .get_isp_feature(Duration::from_millis(ISP_REPLY_TIMEOUT_MS))?;
        if rx[..8] != ISP_COMPLETION_HEADER {
            return Err(FirmwareError::IspTransfer(format!(
                "unexpected completion header {:02x?}",
                &rx[..8]
            )));
        }
        Ok(le_u16(&rx, 8))
    }

    /// ISP Step 6 (`0x07`): reboot into user firmware. `SET_REPORT` only, no reply.
    ///
    /// Must only be called after [`Self::read_completion_checksum`] matched (`SR-10`).
    pub fn reboot(&mut self) -> Result<(), FirmwareError> {
        self.transport
            .send_isp_feature(&isp_command(0x07, &[]), Duration::ZERO)
    }

    /// ISP Steps 1–5: handshake, `CS1`, erase, stream, and verify — never sending `0x07`.
    ///
    /// Any failure after `0x05` returns [`FirmwareError::HeldInBootRom`] so the MCU stays live
    /// in Mask-ROM ISP mode for an immediate retry (`SR-10`).
    pub fn flash_image(
        &mut self,
        image: &[u8; FIRMWARE_IMAGE_SIZE],
        expected_checksum: u16,
        backup_dir: Option<&Path>,
        on_progress: &mut dyn FnMut(FirmwarePhase, usize, usize),
    ) -> Result<IspHandshake, FirmwareError> {
        let held = |detail: String, actual_checksum: Option<u16>| FirmwareError::HeldInBootRom {
            expected_checksum,
            actual_checksum,
            detail,
            backup_dir: backup_dir.map(Path::to_path_buf),
        };

        on_progress(FirmwarePhase::HandshakingAndErasing, 0, 3);
        let hs = self.handshake()?;
        on_progress(FirmwarePhase::HandshakingAndErasing, 1, 3);
        self.set_code_security(hs.code_option)?;
        on_progress(FirmwarePhase::HandshakingAndErasing, 2, 3);
        self.mass_erase()?;
        on_progress(FirmwarePhase::HandshakingAndErasing, 3, 3);

        on_progress(FirmwarePhase::Programming, 0, FIRMWARE_TOTAL_PAGES);
        self.program_pages(image, &mut |page, total| {
            on_progress(FirmwarePhase::Programming, page, total);
        })
        .map_err(|err| held(format!("page transfer failed: {err}"), None))?;

        on_progress(FirmwarePhase::VerifyingChecksum, 0, 1);
        let actual = self
            .read_completion_checksum()
            .map_err(|err| held(format!("completion GET_REPORT failed: {err}"), None))?;
        if actual != expected_checksum {
            return Err(held(
                "Mask-ROM halfword checksum mismatch".to_owned(),
                Some(actual),
            ));
        }
        on_progress(FirmwarePhase::VerifyingChecksum, 1, 1);
        Ok(hs)
    }
}

/// Wire-level event recorded by [`MockIspTransport`] for ordering assertions in tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockIspEvent {
    /// C989 OEM Enter-ISP trigger received on runtime firmware.
    EnterIsp,
    /// ISP command packet (`0x01`, `0x03`, `0x05`, `0x07`).
    Command(u8),
    /// Raw `64 B` flash page with its 0-based index.
    Page(usize),
    /// `GET_REPORT` issued by the host.
    GetReport,
    /// Host re-opened `0c45:7040` after a simulated kernel handle drop.
    Reopen,
}

/// Deterministic wire-accurate `SN32F248B` Mask-ROM ISP simulator with injectable fault toggles.
#[derive(Debug, Clone)]
pub struct MockIspTransport {
    mode: DeviceMode,
    in_bootrom: bool,
    magic_received: bool,
    handshake_done: bool,
    handle_dropped: bool,
    code_option: u16,
    code_option_written: Option<u16>,
    security_written: Option<u16>,
    flash: Vec<u8>,
    armed_pages: usize,
    pages_received: usize,
    pending_reply: Option<[u8; FIRMWARE_PAGE_SIZE]>,
    rebooted: bool,
    events: Vec<MockIspEvent>,
    min_page_delay: Option<Duration>,
    simulated_sleep: Duration,
    realtime: bool,
    /// Fault toggle: return a non-`0x00000320` Chip ID in ISP Step 1 (`0x01`).
    pub wrong_chip_id: Option<u32>,
    /// Fault toggle: return forbidden `0xAA55` security halfword in ISP Step 1 (`0x01`).
    pub locked_security_aa55: bool,
    /// Fault toggle: return NACK on ISP Step 3 (`0x05`) mass-erase.
    pub erase_nack: bool,
    /// Fault toggle: fail `send_isp_feature` at the given 0-based page index during streaming.
    pub fail_at_chunk: Option<usize>,
    /// Fault toggle: XOR `0xFFFF` into the Mask-ROM completion `GET_REPORT` halfword checksum.
    pub corrupt_completion_checksum: bool,
    /// Fault toggle: simulate post-`0x07` `0c45:8006` re-enumeration timeout.
    pub reenum_timeout: bool,
    /// Fault toggle: kernel drops the `0c45:8006` handle right after Enter-ISP (needs reopen).
    pub drop_handle_after_enter: bool,
}

impl MockIspTransport {
    /// Create a simulated device starting in `0c45:8006` Runtime mode (requires `OEM_ENTER_ISP_MAGIC` first).
    pub fn new_runtime() -> Self {
        Self::with_mode(DeviceMode::Runtime)
    }

    /// Create a simulated device starting directly in cold-boot `0c45:7040` Mask-ROM ISP recovery mode.
    pub fn new_bootrom() -> Self {
        Self::with_mode(DeviceMode::BootRomRecovery)
    }

    /// Create a simulated ISP transport starting in `mode`.
    pub fn with_mode(mode: DeviceMode) -> Self {
        Self {
            mode,
            in_bootrom: mode == DeviceMode::BootRomRecovery,
            magic_received: false,
            handshake_done: false,
            handle_dropped: false,
            code_option: 0x0000,
            code_option_written: None,
            security_written: None,
            flash: vec![0u8; FIRMWARE_IMAGE_SIZE],
            armed_pages: 0,
            pages_received: 0,
            pending_reply: None,
            rebooted: false,
            events: Vec::new(),
            min_page_delay: None,
            simulated_sleep: Duration::ZERO,
            realtime: false,
            wrong_chip_id: None,
            locked_security_aa55: false,
            erase_nack: false,
            fail_at_chunk: None,
            corrupt_completion_checksum: false,
            reenum_timeout: false,
            drop_handle_after_enter: false,
        }
    }

    /// Preload the simulated flash contents (e.g. the currently installed firmware).
    pub fn with_flash(mut self, image: &[u8]) -> Self {
        let n = image.len().min(FIRMWARE_IMAGE_SIZE);
        self.flash[..n].copy_from_slice(&image[..n]);
        self
    }

    /// Set the `CodeOption[15:0]` reported by ISP Step 1 (`0x01`).
    pub const fn with_code_option(mut self, code_option: u16) -> Self {
        self.code_option = code_option;
        self
    }

    /// Honour `post_delay` / protocol delays with real sleeps (GUI Demo progress pacing).
    pub const fn with_realtime_delays(mut self, realtime: bool) -> Self {
        self.realtime = realtime;
        self
    }

    /// Borrow the simulated `64 KiB` internal NOR flash slice.
    pub fn flash(&self) -> &[u8] {
        &self.flash
    }

    /// Whether ISP `0x07` reboot was transmitted.
    pub const fn rebooted(&self) -> bool {
        self.rebooted
    }

    /// Whether the simulated MCU is currently active in Mask-ROM ISP mode.
    pub const fn in_bootrom(&self) -> bool {
        self.in_bootrom
    }

    /// Ordered wire events observed so far.
    pub fn events(&self) -> &[MockIspEvent] {
        &self.events
    }

    /// Clear the recorded wire event log.
    pub fn clear_events(&mut self) {
        self.events.clear();
    }

    /// `CodeOption` written by ISP Step 2 (`0x03`), if any.
    pub const fn code_option_written(&self) -> Option<u16> {
        self.code_option_written
    }

    /// Security command halfword written by ISP Step 2 (`0x03`), if any (`0x5A5A`).
    pub const fn security_written(&self) -> Option<u16> {
        self.security_written
    }

    /// Smallest `post_delay` passed with any streamed flash page.
    pub const fn min_page_delay(&self) -> Option<Duration> {
        self.min_page_delay
    }

    /// Total host protocol delay requested through [`IspTransport::sleep`] and `post_delay`.
    pub const fn simulated_sleep(&self) -> Duration {
        self.simulated_sleep
    }

    /// Number of `0x07` reboot commands observed.
    pub fn reboot_count(&self) -> usize {
        self.events
            .iter()
            .filter(|e| **e == MockIspEvent::Command(0x07))
            .count()
    }

    fn account_delay(&mut self, delay: Duration) {
        self.simulated_sleep = self.simulated_sleep.saturating_add(delay);
        if self.realtime && !delay.is_zero() {
            std::thread::sleep(delay);
        }
    }

    fn ack_reply(op: u8) -> [u8; FIRMWARE_PAGE_SIZE] {
        let mut reply = [0u8; FIRMWARE_PAGE_SIZE];
        reply[0] = op;
        reply[1..4].copy_from_slice(&ISP_CMD_HEADER);
        reply[4..8].copy_from_slice(&ISP_BOOTROM_ACK.to_le_bytes());
        reply
    }

    fn receive_page(&mut self, data64: &[u8; FIRMWARE_PAGE_SIZE], post_delay: Duration) {
        let idx = self.pages_received;
        self.min_page_delay = Some(
            self.min_page_delay
                .map_or(post_delay, |d| d.min(post_delay)),
        );
        let start = idx * FIRMWARE_PAGE_SIZE;
        self.flash[start..start + FIRMWARE_PAGE_SIZE].copy_from_slice(data64);
        self.pages_received += 1;
        self.events.push(MockIspEvent::Page(idx));
        if self.pages_received == self.armed_pages {
            let mut sum = <&[u8; FIRMWARE_IMAGE_SIZE]>::try_from(self.flash.as_slice())
                .map_or(0, halfword_checksum16);
            if self.corrupt_completion_checksum {
                sum ^= 0xFFFF;
            }
            let mut reply = Self::ack_reply(0x05);
            reply[8..10].copy_from_slice(&sum.to_le_bytes());
            self.pending_reply = Some(reply);
        }
    }

    fn handle_command(&mut self, data64: &[u8; FIRMWARE_PAGE_SIZE]) -> Result<(), FirmwareError> {
        let op = data64[0];
        if data64[1..4] != ISP_CMD_HEADER {
            return Err(FirmwareError::IspTransfer(format!(
                "MockIspTransport: malformed ISP header {:02x?}",
                &data64[..4]
            )));
        }
        self.events.push(MockIspEvent::Command(op));
        match op {
            0x01 => {
                let mut reply = Self::ack_reply(0x01);
                let chip = self.wrong_chip_id.unwrap_or(ISP_CHIP_ID_SN32F248B);
                reply[8..12].copy_from_slice(&chip.to_le_bytes());
                reply[12..14].copy_from_slice(&self.code_option.to_le_bytes());
                let sec = if self.locked_security_aa55 {
                    ISP_SECURITY_LOCKED_MP
                } else {
                    0x0000
                };
                reply[14..16].copy_from_slice(&sec.to_le_bytes());
                self.handshake_done = true;
                self.pending_reply = Some(reply);
            }
            0x03 => {
                let opt = u16::from_le_bytes([data64[4], data64[5]]);
                self.code_option_written = Some(opt);
                self.security_written = Some(u16::from_le_bytes([data64[6], data64[7]]));
                self.code_option = opt;
                self.pending_reply = None;
            }
            0x05 => {
                let start = u32::from_le_bytes([data64[4], data64[5], data64[6], data64[7]]);
                let count = u16::from_le_bytes([data64[8], data64[9]]);
                let mut reply = [0u8; FIRMWARE_PAGE_SIZE];
                reply[0] = 0x05;
                reply[1..4].copy_from_slice(&ISP_CMD_HEADER);
                self.armed_pages = 0;
                self.pages_received = 0;
                if !self.erase_nack
                    && self.handshake_done
                    && start == 0
                    && usize::from(count) == FIRMWARE_TOTAL_PAGES
                {
                    self.flash.fill(0x00);
                    self.armed_pages = usize::from(count);
                    reply = Self::ack_reply(0x05);
                }
                self.pending_reply = Some(reply);
            }
            0x07 => {
                self.rebooted = true;
                self.in_bootrom = false;
                self.magic_received = false;
                self.handshake_done = false;
                self.armed_pages = 0;
                self.pages_received = 0;
                self.pending_reply = None;
            }
            other => {
                return Err(FirmwareError::IspTransfer(format!(
                    "Unexpected MockIspTransport opcode 0x{other:02X}"
                )));
            }
        }
        Ok(())
    }
}

impl IspTransport for MockIspTransport {
    fn initial_mode(&self) -> DeviceMode {
        self.mode
    }

    fn send_isp_feature(
        &mut self,
        data64: &[u8; FIRMWARE_PAGE_SIZE],
        post_delay: Duration,
    ) -> Result<(), FirmwareError> {
        if self.handle_dropped {
            return Err(FirmwareError::IspTransfer(
                "MockIspTransport: ENODEV (0c45:8006 handle dropped after Enter-ISP)".to_owned(),
            ));
        }
        if !self.in_bootrom {
            if data64[0..8] == OEM_ENTER_ISP_MAGIC && data64[8..].iter().all(|&b| b == 0) {
                self.in_bootrom = true;
                self.magic_received = true;
                self.rebooted = false;
                self.pending_reply = None;
                self.events.push(MockIspEvent::EnterIsp);
                self.handle_dropped = self.drop_handle_after_enter;
                self.account_delay(post_delay);
                return Ok(());
            }
            return Err(FirmwareError::IspTransfer(
                "MockIspTransport: received ISP packet before OEM Enter-ISP magic".to_owned(),
            ));
        }

        if self.armed_pages > 0 && self.pages_received < self.armed_pages {
            if self.fail_at_chunk == Some(self.pages_received) {
                let failed = self.pages_received;
                self.armed_pages = 0;
                self.pages_received = 0;
                return Err(FirmwareError::IspTransfer(format!(
                    "Simulated chunk transfer failure at page {failed}"
                )));
            }
            self.receive_page(data64, post_delay);
            self.account_delay(post_delay);
            return Ok(());
        }

        self.handle_command(data64)?;
        self.account_delay(post_delay);
        Ok(())
    }

    fn get_isp_feature(
        &mut self,
        _timeout: Duration,
    ) -> Result<[u8; FIRMWARE_PAGE_SIZE], FirmwareError> {
        if self.handle_dropped {
            return Err(FirmwareError::IspTransfer(
                "MockIspTransport: ENODEV on GET_REPORT".to_owned(),
            ));
        }
        self.events.push(MockIspEvent::GetReport);
        self.pending_reply.take().ok_or_else(|| {
            FirmwareError::IspTransfer("MockIspTransport: no pending ISP reply".to_owned())
        })
    }

    fn reopen_bootrom_if_needed(&mut self) -> Result<(), FirmwareError> {
        if self.handle_dropped {
            self.handle_dropped = false;
            self.events.push(MockIspEvent::Reopen);
        }
        if self.in_bootrom || self.magic_received || self.mode == DeviceMode::BootRomRecovery {
            self.in_bootrom = true;
            return Ok(());
        }
        Err(FirmwareError::IspTransfer(
            "MockIspTransport: no SONiX Mask-ROM (0c45:7040) device present".to_owned(),
        ))
    }

    fn sleep(&mut self, duration: Duration) {
        self.account_delay(duration);
    }
}

/// SONiX Mask-ROM 16-bit little-endian HALFWORD wrapping sum across all `32,768` words (`64 KiB`).
///
/// Verified vector for C989M `v1.82` (`0x00` gap fill): `0x7855` (NOT 8-bit byte sum!).
pub fn halfword_checksum16(image: &[u8; FIRMWARE_IMAGE_SIZE]) -> u16 {
    let (words, _) = image.as_chunks::<2>();
    words.iter().fold(0u16, |acc, pair| {
        acc.wrapping_add(u16::from_le_bytes(*pair))
    })
}

/// Compute lowercase hexadecimal SHA-256 digest of a byte slice using audited `sha2::Sha256`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn scan_c989m_usb_descriptor(image: &[u8]) -> Option<(u16, u16, BcdVersion)> {
    // 18-byte USB 2.0 Device Descriptor: 12 01 00 02 00 00 00 40 45 0C <pid_lo> <pid_hi> <bcd_lo> <bcd_hi>
    // (found at 0x5EF2 in v1.82.0.0 on the single tested unit).
    if image.len() < 18 {
        return None;
    }
    let [vid_lo, vid_hi] = VID_SONIX.to_le_bytes();
    let prefix = [
        0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40, vid_lo, vid_hi,
    ];
    for window in image.windows(18) {
        if window[0..10] == prefix {
            let pid = u16::from_le_bytes([window[10], window[11]]);
            if pid == PID_C989M || pid == PID_C989M_ALT {
                let bcd = BcdVersion(u16::from_le_bytes([window[12], window[13]]));
                return Some((VID_SONIX, pid, bcd));
            }
        }
    }
    None
}

fn cross_check_device_info_block(
    image: &[u8],
    usb_bcd: BcdVersion,
    errors: &mut Vec<String>,
) -> bool {
    if image.len() < 0x900A || image[0x9000..0x9004] != DEVICE_INFO_HEADER {
        return true;
    }
    let block_vendor = u16::from_le_bytes([image[0x9004], image[0x9005]]);
    let block_product = u16::from_le_bytes([image[0x9006], image[0x9007]]);
    let block_bcd = BcdVersion(u16::from_le_bytes([image[0x9008], image[0x9009]]));
    if block_vendor != VID_SONIX
        || (block_product != PID_C989M && block_product != PID_C989M_ALT)
        || block_bcd != usb_bcd
    {
        errors.push(format!(
            "SR-7.3: 0x9000 Device Info ({block_vendor:04x}:{block_product:04x} BCD 0x{:04X}) disagrees with USB descriptor BCD 0x{:04X}",
            block_bcd.0, usb_bcd.0
        ));
        return false;
    }
    true
}

/// Run all 6 `SR-7` structural and authenticity checks against a decoded firmware image slice.
pub fn validate_firmware_image(image: &[u8], allow_custom_firmware: bool) -> FirmwareInspection {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    if image.len() != FIRMWARE_IMAGE_SIZE {
        errors.push(format!(
            "SR-7.1: expected exact {FIRMWARE_IMAGE_SIZE}-byte (64 KiB) image, got {} bytes",
            image.len()
        ));
    }

    let initial_sp = image
        .get(0..4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let reset_handler = image
        .get(4..8)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));

    let sp_ok =
        initial_sp.trailing_zeros() >= 2 && (0x2000_0100..=0x2000_2000).contains(&initial_sp);
    let reset_ok = (reset_handler & 1) == 1 && (0x0000_00C1..=0x0000_FFFB).contains(&reset_handler);
    let vectors_ok = sp_ok && reset_ok;
    if !vectors_ok {
        errors.push(format!(
            "SR-7.2: invalid ARMv6-M vector table (Initial_SP=0x{initial_sp:08X}, Reset_Handler=0x{reset_handler:08X})"
        ));
    }

    let desc_match = scan_c989m_usb_descriptor(image);
    let descriptor_ok = if let Some((_, _, usb_bcd)) = desc_match {
        cross_check_device_info_block(image, usb_bcd, &mut errors)
    } else {
        errors.push(
            "SR-7.3: missing Cloud Nine C989M (0c45:8006 / 0c45:8009) USB Device Descriptor"
                .to_owned(),
        );
        false
    };

    let enter_isp_magic_ok = find_subslice(image, &OEM_ENTER_ISP_MAGIC).is_some();
    if !enter_isp_magic_ok {
        errors.push(
            "SR-7.4: missing C989 OEM Enter-ISP magic (AA 42 89 5A FF 71 62 CC) in firmware code"
                .to_owned(),
        );
    }

    let has_factory_tail = |off: usize| -> bool {
        image
            .get(off..off + 2)
            .is_some_and(|pair| pair == TAIL_MAGIC)
            || (off == 0x978E
                && image
                    .get(
                        FACTORY_LIGHTING_REGION_TAIL_OFFSET
                            ..FACTORY_LIGHTING_REGION_TAIL_OFFSET + 2,
                    )
                    .is_some_and(|pair| pair == TAIL_MAGIC))
    };
    let factory_tails_ok = image.len() == FIRMWARE_IMAGE_SIZE
        && FACTORY_TABLE_TAIL_OFFSETS
            .iter()
            .all(|&off| has_factory_tail(off));
    if !factory_tails_ok {
        if allow_custom_firmware {
            warnings.push(
                "SR-7.5: factory 0xAA 0x55 config table tails missing (allowed via allow_custom_firmware)"
                    .to_owned(),
            );
        } else {
            errors.push(
                "SR-7.5: missing factory 0xAA 0x55 tail markers across 0x9080..0xA6BF config tables"
                    .to_owned(),
            );
        }
    }

    let cs1_footer_ok =
        image.len() == FIRMWARE_IMAGE_SIZE && image[0xFFFC..0x10000] == SONIX_CS1_FOOTER_LE;
    if !cs1_footer_ok {
        errors.push(
            "SR-7.6: missing SONiX CS1 Code Security footer (55 55 AA AA) at 0xFFFC..0xFFFF"
                .to_owned(),
        );
    }

    let halfword_sum = <&[u8; FIRMWARE_IMAGE_SIZE]>::try_from(image).map_or(0, halfword_checksum16);

    FirmwareInspection {
        valid: errors.is_empty(),
        container_format: FirmwareContainerFormat::RawBin,
        source_member: None,
        chip_name: "SN32F248B".to_owned(),
        image_size: image.len(),
        usb_vid: desc_match.map(|(v, _, _)| v),
        usb_pid: desc_match.map(|(_, p, _)| p),
        bcd_version: desc_match.map(|(_, _, b)| b),
        sha256: sha256_hex(image),
        halfword_checksum16: halfword_sum,
        initial_sp,
        reset_handler,
        start_linear_address: None,
        vectors_ok,
        descriptor_ok,
        enter_isp_magic_ok,
        factory_tails_ok,
        cs1_footer_ok,
        errors,
        warnings,
    }
}

// ---------------------------------------------------------------------------------------------
// Container ingestion (PE32 `.rsrc` → PKZIP → UISettings.ini → I32HEX, or raw `.bin`)
// ---------------------------------------------------------------------------------------------

/// Fully decoded firmware container (pre-`SR-7`), produced purely in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFirmware {
    /// Detected container format.
    pub container_format: FirmwareContainerFormat,
    /// Archive member the image was decoded from (PE32 containers only).
    pub source_member: Option<String>,
    /// Decoded `0x00`-filled image bytes (`65,536 B` unless the source was malformed).
    pub image: Vec<u8>,
    /// Optional `I32HEX` `StartLinearAddress` (`0x05`).
    pub start_linear_address: Option<u32>,
    /// `ChipName` from `UISettings.ini` (e.g. `"SN32F24xB"`), if present.
    pub ini_chip_name: Option<String>,
    /// Non-blocking container warnings (unexpected `ChipName`, `CheckDeviceCmd`, etc.).
    pub warnings: Vec<String>,
}

/// Parsed subset of the vendor updater's `Settings\UISettings.ini`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiSettings {
    /// `ChipName` of the selected `[SpecialPID*]` section (e.g. `"SN32F24xB"`).
    pub chip_name: Option<String>,
    /// `CheckDeviceCmd` hex string (e.g. `"AA42895AFF7162CC"`).
    pub check_device_cmd: Option<String>,
    /// `FWName` of the selected `[SpecialPID*]` section (e.g. `"SN32F240B_32.hex"`).
    pub fw_name: Option<String>,
    /// `FWType` of the selected section (e.g. `"HEX"`).
    pub fw_type: Option<String>,
}

fn pe_err(err: impl fmt::Display) -> FirmwareError {
    FirmwareError::PeParse(err.to_string())
}

/// `RT_RCDATA/4012` (encryption flag) and `RT_RCDATA/4011` (PKZIP) resource slices.
struct PeFirmwareResources<'d> {
    encryption_flag: Option<&'d [u8]>,
    firmware_zip: Option<&'d [u8]>,
}

fn first_data_entry<'d>(
    data: ResourceDirectoryEntryData<'d>,
    rsrc: ResourceDirectory<'d>,
) -> Result<&'d ImageResourceDataEntry, FirmwareError> {
    match data {
        ResourceDirectoryEntryData::Data(entry) => Ok(entry),
        ResourceDirectoryEntryData::Table(languages) => {
            let lang = languages.entries.first().ok_or_else(|| {
                FirmwareError::PeParse("empty RT_RCDATA language directory".to_owned())
            })?;
            match lang.data(rsrc).map_err(pe_err)? {
                ResourceDirectoryEntryData::Data(entry) => Ok(entry),
                ResourceDirectoryEntryData::Table(_) => Err(FirmwareError::PeParse(
                    "resource directory nesting exceeds 3 levels".to_owned(),
                )),
            }
        }
    }
}

fn find_rcdata_table<'d>(
    root: &ResourceDirectoryTable<'d>,
    rsrc: ResourceDirectory<'d>,
) -> Result<Option<ResourceDirectoryTable<'d>>, FirmwareError> {
    let Some(entry) = root
        .entries
        .iter()
        .find(|e| e.name_or_id().id() == Some(RT_RCDATA))
    else {
        return Ok(None);
    };
    match entry.data(rsrc).map_err(pe_err)? {
        ResourceDirectoryEntryData::Table(table) => Ok(Some(table)),
        ResourceDirectoryEntryData::Data(_) => Err(FirmwareError::PeParse(
            "RT_RCDATA type entry is not a directory".to_owned(),
        )),
    }
}

fn find_pe_resources<'d, Pe: ImageNtHeaders>(
    raw: &'d [u8],
) -> Result<PeFirmwareResources<'d>, FirmwareError> {
    let pe = PeFile::<Pe>::parse(raw).map_err(pe_err)?;
    let sections = pe.section_table();
    let rsrc = pe
        .data_directories()
        .resource_directory(raw, &sections)
        .map_err(pe_err)?
        .ok_or_else(|| FirmwareError::PeParse("no .rsrc resource directory".to_owned()))?;
    let root = rsrc.root().map_err(pe_err)?;
    let Some(rcdata) = find_rcdata_table(&root, rsrc)? else {
        return Ok(PeFirmwareResources {
            encryption_flag: None,
            firmware_zip: None,
        });
    };

    let lookup = |id: u16| -> Result<Option<&'d [u8]>, FirmwareError> {
        let Some(entry) = rcdata
            .entries
            .iter()
            .find(|e| e.name_or_id().id() == Some(id))
        else {
            return Ok(None);
        };
        let data_entry = first_data_entry(entry.data(rsrc).map_err(pe_err)?, rsrc)?;
        let rva = data_entry.offset_to_data.get(LE);
        let size = data_entry.size.get(LE) as usize;
        sections
            .pe_data_at(raw, rva)
            .and_then(|data| data.get(..size))
            .map(Some)
            .ok_or_else(|| {
                FirmwareError::PeParse(format!(
                    "RT_RCDATA/{id} data (RVA 0x{rva:08X}, {size} B) lies outside mapped sections"
                ))
            })
    };

    Ok(PeFirmwareResources {
        encryption_flag: lookup(RCDATA_ENCRYPTION_FLAG_ID)?,
        firmware_zip: lookup(RCDATA_FIRMWARE_ZIP_ID)?,
    })
}

/// Parse `PE32` (falling back to `PE32+`) and return the unencrypted `RT_RCDATA/4011` PKZIP slice.
fn extract_pe_firmware_zip(raw: &[u8]) -> Result<&[u8], FirmwareError> {
    let resources = match find_pe_resources::<ImageNtHeaders32>(raw) {
        Ok(res) => res,
        Err(err32) => find_pe_resources::<ImageNtHeaders64>(raw)
            .map_err(|err64| FirmwareError::PeParse(format!("PE32: {err32}; PE32+: {err64}")))?,
    };
    let flag = resources.encryption_flag.ok_or_else(|| {
        FirmwareError::PeParse("missing RT_RCDATA/4012 encryption flag resource".to_owned())
    })?;
    match flag.first() {
        Some(0x00) => {}
        Some(_) => return Err(FirmwareError::EncryptedContainer),
        None => {
            return Err(FirmwareError::PeParse(
                "empty RT_RCDATA/4012 encryption flag resource".to_owned(),
            ));
        }
    }
    resources.firmware_zip.ok_or_else(|| {
        FirmwareError::PeParse("missing RT_RCDATA/4011 firmware PKZIP resource".to_owned())
    })
}

/// Normalize an archive member path (`\` → `/`, ASCII lowercase, no leading `/`).
fn normalize_member(name: &str) -> String {
    name.replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn member_basename(normalized: &str) -> &str {
    normalized.rsplit('/').next().unwrap_or(normalized)
}

/// Read one ZIP entry fully, enforcing the `4 MiB` cap and `zip`'s built-in CRC-32 check.
fn read_zip_member(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    index: usize,
) -> Result<(String, Vec<u8>), FirmwareError> {
    let mut entry = archive
        .by_index(index)
        .map_err(|err| FirmwareError::ZipExtract(err.to_string()))?;
    let name = entry
        .name()
        .map_err(|err| FirmwareError::ZipExtract(err.to_string()))?
        .into_owned();
    if entry.encrypted() {
        return Err(FirmwareError::ZipExtract(format!(
            "encrypted ZIP entry '{name}' is not supported"
        )));
    }
    let too_large = || FirmwareError::ZipEntryTooLarge {
        name: name.clone(),
        max_bytes: MAX_ZIP_ENTRY_BYTES,
    };
    if entry.size() > MAX_ZIP_ENTRY_BYTES as u64 {
        return Err(too_large());
    }
    let mut out = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or(0));
    (&mut entry)
        .take(MAX_ZIP_ENTRY_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|err| FirmwareError::ZipExtract(format!("{name}: {err}")))?;
    if out.len() > MAX_ZIP_ENTRY_BYTES {
        return Err(too_large());
    }
    Ok((name, out))
}

/// Decode INI text: UTF-16LE (with `FF FE` BOM or NUL-interleaved), falling back to UTF-8.
fn decode_ini_text(raw: &[u8]) -> String {
    let utf16 = |bytes: &[u8]| {
        let (pairs, _) = bytes.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|p| u16::from_le_bytes(*p)).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest);
    }
    if raw.len() >= 2 && raw[1] == 0 && raw[0] != 0 {
        return utf16(raw);
    }
    let text = String::from_utf8_lossy(raw);
    text.trim_start_matches('\u{FEFF}').to_owned()
}

/// Parse the vendor `UISettings.ini`, selecting the `[SpecialPID*]` section for `0c45:8006`.
pub fn parse_uisettings(text: &str) -> UiSettings {
    let mut sections: Vec<(String, Vec<(String, String)>)> = vec![(String::new(), Vec::new())];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((name.trim().to_ascii_lowercase(), Vec::new()));
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && let Some((_, entries)) = sections.last_mut()
        {
            entries.push((key.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }

    let get = |entries: &[(String, String)], key: &str| {
        entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
    };
    let parse_hex = |v: &str| {
        let t = v.trim();
        let digits = t
            .strip_prefix("0x")
            .or_else(|| t.strip_prefix("0X"))
            .unwrap_or(t);
        u16::from_str_radix(digits, 16).ok()
    };

    let check_device_cmd = sections
        .iter()
        .find_map(|(_, entries)| get(entries, "checkdevicecmd"));

    let special: Vec<&(String, Vec<(String, String)>)> = sections
        .iter()
        .filter(|(name, entries)| {
            name.starts_with("specialpid") && get(entries, "fwname").is_some()
        })
        .collect();
    let selected = special
        .iter()
        .find(|(_, entries)| {
            get(entries, "pid").and_then(|p| parse_hex(&p)) == Some(PID_C989M)
                && get(entries, "vid")
                    .and_then(|v| parse_hex(&v))
                    .is_none_or(|v| v == VID_SONIX)
        })
        .or_else(|| special.first())
        .map(|(_, entries)| entries.as_slice())
        .or_else(|| {
            sections
                .iter()
                .find(|(_, entries)| get(entries, "fwname").is_some())
                .map(|(_, entries)| entries.as_slice())
        });

    UiSettings {
        chip_name: selected.and_then(|e| get(e, "chipname")).or_else(|| {
            sections
                .iter()
                .find_map(|(_, entries)| get(entries, "chipname"))
        }),
        check_device_cmd,
        fw_name: selected.and_then(|e| get(e, "fwname")),
        fw_type: selected.and_then(|e| get(e, "fwtype")),
    }
}

fn resolve_fw_member(names: &[String], fw_name: &str) -> Option<usize> {
    let wanted = normalize_member(fw_name);
    let base = member_basename(&wanted).to_owned();
    let fallback = format!("settings/fwfiles/{base}");
    let candidates = [wanted, fallback];
    let normalized: Vec<String> = names.iter().map(|n| normalize_member(n)).collect();
    candidates
        .iter()
        .find_map(|cand| normalized.iter().position(|n| n == cand))
        .or_else(|| {
            normalized
                .iter()
                .position(|n| !n.ends_with('/') && member_basename(n) == base)
        })
}

fn decode_pe_container(raw: &[u8]) -> Result<DecodedFirmware, FirmwareError> {
    let zip_bytes = extract_pe_firmware_zip(raw)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|err| FirmwareError::ZipExtract(err.to_string()))?;
    let names: Vec<String> = archive
        .file_names()
        .map(|res| res.map(std::borrow::Cow::into_owned))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| FirmwareError::ZipExtract(err.to_string()))?;
    let mut warnings = Vec::new();

    let ini_norm = normalize_member(UISETTINGS_MEMBER);
    let settings = if let Some(idx) = names.iter().position(|n| normalize_member(n) == ini_norm) {
        let (_, raw_ini) = read_zip_member(&mut archive, idx)?;
        parse_uisettings(&decode_ini_text(&raw_ini))
    } else {
        warnings.push(format!(
            "{UISETTINGS_MEMBER} not found in RT_RCDATA/4011; defaulting to {DEFAULT_FW_MEMBER}"
        ));
        UiSettings::default()
    };
    if let Some(chip) = &settings.chip_name
        && !chip.to_ascii_uppercase().starts_with("SN32F24")
    {
        warnings.push(format!(
            "UISettings.ini ChipName '{chip}' is not an SN32F24x controller"
        ));
    }
    if let Some(cmd) = &settings.check_device_cmd
        && !cmd.eq_ignore_ascii_case("AA42895AFF7162CC")
    {
        warnings.push(format!(
            "UISettings.ini CheckDeviceCmd '{cmd}' differs from C989 OEM magic AA42895AFF7162CC"
        ));
    }

    let fw_name = settings
        .fw_name
        .clone()
        .unwrap_or_else(|| DEFAULT_FW_MEMBER.to_owned());
    let idx = resolve_fw_member(&names, &fw_name)
        .or_else(|| resolve_fw_member(&names, DEFAULT_FW_MEMBER))
        .ok_or_else(|| {
            FirmwareError::ZipExtract(format!("firmware member '{fw_name}' not found in archive"))
        })?;
    let (member, payload) = read_zip_member(&mut archive, idx)?;

    let is_bin = settings
        .fw_type
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case("BIN"))
        || Path::new(&normalize_member(&member))
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bin"));
    let (image, start_linear_address) = if is_bin {
        (payload, None)
    } else {
        let text = std::str::from_utf8(&payload).map_err(|err| {
            FirmwareError::IntelHex(format!("{member} is not ASCII/UTF-8 text: {err}"))
        })?;
        decode_i32hex_64k(text)?
    };

    Ok(DecodedFirmware {
        container_format: FirmwareContainerFormat::Pe32Exe,
        source_member: Some(member.replace('/', "\\")),
        image,
        start_linear_address,
        ini_chip_name: settings.chip_name,
        warnings,
    })
}

/// Decode `I32HEX` text onto a **`0x00`-prefilled** `64 KiB` buffer (`SN32F248B` erased NOR).
///
/// NEVER `0xFF`: erased `SN32F248B` NOR cells read `0x00`, and `0xFF` fill turns the `v1.82`
/// checksum `0x7855` into the bogus `0x6B87`. Returns `(image, start_linear_address)`.
pub fn decode_i32hex_64k(text: &str) -> Result<(Vec<u8>, Option<u32>), FirmwareError> {
    decode_i32hex_with_fill(text, 0x00)
}

fn decode_i32hex_with_fill(text: &str, fill: u8) -> Result<(Vec<u8>, Option<u32>), FirmwareError> {
    let normalized = text
        .trim_start_matches('\u{FEFF}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let reader = ihex::Reader::new_with_options(
        &normalized,
        ihex::ReaderOptions {
            stop_after_first_error: true,
            stop_after_eof: false,
        },
    );

    let mut buf = vec![fill; FIRMWARE_IMAGE_SIZE];
    let mut upper_linear: usize = 0;
    let mut seen_eof = false;
    let mut data_records = 0usize;
    let mut start_linear_address = None;

    for (idx, record) in reader.enumerate() {
        let line = idx + 1;
        let record =
            record.map_err(|err| FirmwareError::IntelHex(format!("record {line}: {err}")))?;
        if seen_eof {
            return Err(FirmwareError::IntelHex(format!(
                "record {line}: data after End-Of-File (0x01) record"
            )));
        }
        match record {
            ihex::Record::Data { offset, value } => {
                let address = (upper_linear << 16) + usize::from(offset);
                let end = address + value.len();
                if address >= FIRMWARE_IMAGE_SIZE || end > FIRMWARE_IMAGE_SIZE {
                    return Err(FirmwareError::HexAddressOverflow {
                        address,
                        len: value.len(),
                    });
                }
                buf[address..end].copy_from_slice(&value);
                data_records += 1;
            }
            ihex::Record::EndOfFile => seen_eof = true,
            ihex::Record::ExtendedLinearAddress(ela) => upper_linear = usize::from(ela),
            ihex::Record::StartLinearAddress(sla) => start_linear_address = Some(sla),
            ihex::Record::ExtendedSegmentAddress(_) => {
                return Err(FirmwareError::IntelHex(format!(
                    "record {line}: unsupported I16HEX segment record 0x02"
                )));
            }
            ihex::Record::StartSegmentAddress { .. } => {
                return Err(FirmwareError::IntelHex(format!(
                    "record {line}: unsupported I16HEX segment record 0x03"
                )));
            }
        }
    }

    if !seen_eof {
        return Err(FirmwareError::IntelHex(
            "missing End-Of-File (0x01) record".to_owned(),
        ));
    }
    if data_records == 0 {
        return Err(FirmwareError::IntelHex(
            "no data (0x00) records present".to_owned(),
        ));
    }
    Ok((buf, start_linear_address))
}

/// Detect and decode a firmware container (`.exe`, `.hex`, or raw `65,536 B` `.bin`) in memory.
pub fn decode_firmware_container(raw: &[u8]) -> Result<DecodedFirmware, FirmwareError> {
    if raw.starts_with(b"MZ") {
        return decode_pe_container(raw);
    }
    if raw.len() == FIRMWARE_IMAGE_SIZE && !raw.starts_with(b":") {
        return Ok(DecodedFirmware {
            container_format: FirmwareContainerFormat::RawBin,
            source_member: None,
            image: raw.to_vec(),
            start_linear_address: None,
            ini_chip_name: None,
            warnings: Vec::new(),
        });
    }
    let body = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    if body.trim_ascii_start().starts_with(b":") {
        let text = std::str::from_utf8(body)
            .map_err(|err| FirmwareError::IntelHex(format!("not ASCII/UTF-8 text: {err}")))?;
        let (image, start_linear_address) = decode_i32hex_64k(text)?;
        return Ok(DecodedFirmware {
            container_format: FirmwareContainerFormat::IntelHex,
            source_member: None,
            image,
            start_linear_address,
            ini_chip_name: None,
            warnings: Vec::new(),
        });
    }
    Err(FirmwareError::UnsupportedFormat(format!(
        "{} bytes; expected PE32 .exe (MZ), Intel HEX (':'), or raw {FIRMWARE_IMAGE_SIZE}-byte .bin",
        raw.len()
    )))
}

/// Convert a decoded image into a heap-allocated [`SharedFirmwareImage`] (`None` if not `64 KiB`).
pub fn shared_image_from_slice(image: &[u8]) -> Option<SharedFirmwareImage> {
    let boxed: Box<[u8; FIRMWARE_IMAGE_SIZE]> =
        image.to_vec().into_boxed_slice().try_into().ok()?;
    Some(Arc::from(boxed))
}

/// Inspect raw firmware container bytes (`.exe`, `.hex`, or `64 KiB` `.bin`) completely offline.
///
/// Returns the `SR-7` inspection plus the shared image iff every required check passed.
pub fn inspect_firmware_bytes(
    raw: &[u8],
    allow_custom_firmware: bool,
) -> Result<(FirmwareInspection, Option<SharedFirmwareImage>), FirmwareError> {
    let decoded = decode_firmware_container(raw)?;
    let mut inspection = validate_firmware_image(&decoded.image, allow_custom_firmware);
    inspection.container_format = decoded.container_format;
    inspection.source_member = decoded.source_member;
    inspection.start_linear_address = decoded.start_linear_address;
    let mut warnings = decoded.warnings;
    warnings.append(&mut inspection.warnings);
    inspection.warnings = warnings;
    let image = if inspection.valid {
        shared_image_from_slice(&decoded.image)
    } else {
        None
    };
    Ok((inspection, image))
}

/// Read a firmware container file from disk and inspect it offline (`zero` USB I/O).
pub fn inspect_firmware_file(
    path: impl AsRef<Path>,
    allow_custom_firmware: bool,
) -> Result<(FirmwareInspection, Option<SharedFirmwareImage>), FirmwareError> {
    let raw = fs::read(path.as_ref())?;
    inspect_firmware_bytes(&raw, allow_custom_firmware)
}

/// Extract the 5 factory runtime tables embedded at `0x9080..0xA6BF` of a `64 KiB` image.
///
/// Tables whose raw NOR flash image representation differs from the runtime `04 <read_op>` wire
/// format prior to first boot (such as `lighting_0x12.bin` in `v1.82`, whose unbooted NOR region
/// ends with `0xAA 0x55` at `0x97BE`) fall back cleanly to [`DeviceTables::blank_valid`].
pub fn factory_tables_from_image(image: &[u8]) -> Result<DeviceTables, FirmwareError> {
    let mut tables = DeviceTables::blank_valid();
    for (id, offset) in FLASH_TABLE_OFFSETS {
        let slice = image.get(offset..offset + id.size()).ok_or_else(|| {
            FirmwareError::ValidationFailed {
                errors: vec![format!("image too short for {id} table at 0x{offset:04X}")],
            }
        })?;
        if validation::validate_table(id, slice).valid {
            tables.set_table(id, slice)?;
        }
    }
    Ok(tables)
}

// ---------------------------------------------------------------------------------------------
// 10-stage firmware update / BootROM recovery pipeline
// ---------------------------------------------------------------------------------------------

/// Host backend abstraction so the 10-stage pipeline runs identically over live `hidapi` and
/// deterministic offline mocks.
pub trait FirmwareHost {
    /// Runtime (`0c45:8006`) `04 18` transport.
    type Runtime: DeviceTransport;
    /// Mask-ROM ISP transport.
    type Isp: IspTransport;

    /// Mode the pipeline starts in (`Runtime` hot update vs `BootRomRecovery` cold/retry).
    fn start_mode(&self) -> DeviceMode;
    /// Runtime table device (pre-flash backup and post-reboot restore).
    fn runtime(&mut self) -> Result<&mut SonixDevice<Self::Runtime>, FirmwareError>;
    /// Hand the USB handle over to the Mask-ROM ISP engine.
    fn isp(&mut self) -> Result<&mut SonixIspDevice<Self::Isp>, FirmwareError>;
    /// After `0x07`: release the ISP handle (keeping the lock) and wait for `0c45:8006`.
    fn reconnect_runtime(&mut self) -> Result<(), FirmwareError>;
    /// `true` for offline simulations (Demo Mode / tests).
    fn is_simulated(&self) -> bool;
}

fn load_restore_tables(dir: &Path) -> Result<Vec<(TableId, Vec<u8>)>, FirmwareError> {
    let staged = backup::validate_backup_source(dir, None)?;
    let invalid: Vec<String> = staged
        .iter()
        .filter(|s| !s.validation.valid)
        .map(|s| {
            format!(
                "{} ({}): {}",
                s.table,
                s.path.display(),
                s.validation.errors.join("; ")
            )
        })
        .collect();
    if !invalid.is_empty() {
        return Err(FirmwareError::Backup(BackupError::ValidationFailed(
            format!(
                "restore source rejected before ISP: {}",
                invalid.join(" | ")
            ),
        )));
    }
    Ok(staged.into_iter().map(|s| (s.table, s.payload)).collect())
}

type RestorePlan = Vec<(TableId, Vec<u8>)>;

fn stage_preflash_backup<H: FirmwareHost>(
    host: &mut H,
    start_mode: DeviceMode,
    simulated: bool,
    opts: &FirmwareUpdateOpts,
    backup_dir: Option<&Path>,
    on_progress: &mut dyn FnMut(FirmwarePhase, usize, usize),
) -> Result<(Option<PathBuf>, RestorePlan), FirmwareError> {
    let total_tables = TableId::ALL.len();
    match start_mode {
        DeviceMode::Runtime => {
            on_progress(FirmwarePhase::BackingUpTables, 0, total_tables);
            let mut done = 0usize;
            let tables = host
                .runtime()?
                .read_all_with_progress(&mut |id, step, total| {
                    if step == total {
                        done = TableId::ALL
                            .iter()
                            .position(|t| *t == id)
                            .map_or(done, |p| p + 1);
                        on_progress(FirmwarePhase::BackingUpTables, done, total_tables);
                    }
                })?;
            for id in TableId::ALL {
                validation::ensure_valid(id, tables.table(id))?;
            }
            if opts.dry_run {
                return Ok((None, Vec::new()));
            }
            let dir = match backup_dir {
                Some(dir) => Some(dir.to_path_buf()),
                None if simulated => None,
                None => Some(backup::new_fw_backup_dir().ok_or_else(|| {
                    BackupError::InvalidSource(
                        "cannot resolve ${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups"
                            .to_owned(),
                    )
                })?),
            };
            if let Some(dir) = &dir {
                backup::write_atomic_fw_backup(&tables, dir)?;
            }
            on_progress(FirmwarePhase::BackingUpTables, total_tables, total_tables);
            let plan = TableId::ALL
                .iter()
                .map(|&id| (id, tables.table(id).to_vec()))
                .collect();
            Ok((dir, plan))
        }
        DeviceMode::BootRomRecovery => match &opts.restore_from {
            Some(dir) => {
                let plan = load_restore_tables(dir)?;
                if opts.dry_run {
                    Ok((Some(dir.clone()), Vec::new()))
                } else {
                    Ok((Some(dir.clone()), plan))
                }
            }
            None => Ok((None, Vec::new())),
        },
    }
}

/// Execute the 10-stage firmware update / `0c45:7040` BootROM recovery pipeline (`SR-7`..`SR-11`).
///
/// Stages: `SR-7` image gate → host lock → `fsync` 5-table backup (`SR-9`) or `restore_from`
/// pre-validation → OEM Enter-ISP (hot only) → `0x01` → `0x03` → `0x05` → `1,024` pages →
/// checksum gate (`SR-10`, never `0x07` on mismatch) → `0x07`, re-enumeration, `04 05`/`bcdDevice`
/// verify, and validated 5-table restore.
///
/// `backup_dir` overrides the default `${XDG_STATE_HOME}/c989m/fw-backups/<ts>/` snapshot path
/// (simulated hosts skip the disk backup when `None`).
pub fn run_firmware_update<H: FirmwareHost>(
    host: &mut H,
    image: &[u8; FIRMWARE_IMAGE_SIZE],
    opts: &FirmwareUpdateOpts,
    backup_dir: Option<&Path>,
    on_progress: &mut dyn FnMut(FirmwarePhase, usize, usize),
) -> Result<FirmwareUpdateReport, FirmwareError> {
    // Stage 1 — SR-7 image gate (zero USB traffic on failure).
    let inspection = validate_firmware_image(image, opts.allow_custom_firmware);
    if !inspection.valid {
        return Err(FirmwareError::ValidationFailed {
            errors: inspection.errors,
        });
    }
    let expected_checksum = inspection.halfword_checksum16;
    let target_version = inspection.bcd_version;
    let start_mode = host.start_mode();
    let simulated = host.is_simulated();

    let mut report = FirmwareUpdateReport {
        initial_mode: start_mode,
        target_version,
        verified_version: None,
        halfword_checksum16: expected_checksum,
        sha256: inspection.sha256,
        pages_written: 0,
        backup_dir: None,
        restored_tables: Vec::new(),
        simulated: simulated || opts.dry_run,
    };

    // Stage 3 — SR-9 pre-flash backup (Runtime) or restore_from pre-validation (BootROM).
    let (persisted_dir, restore_plan) =
        stage_preflash_backup(host, start_mode, simulated, opts, backup_dir, on_progress)?;
    report.backup_dir = persisted_dir;
    if opts.dry_run {
        return Ok(report);
    }

    // Stage 4 — hot OEM Enter-ISP (Runtime) or cold 0c45:7040 direct entry.
    on_progress(FirmwarePhase::EnteringIsp, 0, 1);
    let isp = host.isp()?;
    if start_mode == DeviceMode::Runtime {
        isp.enter_isp_from_runtime()?;
    }
    on_progress(FirmwarePhase::EnteringIsp, 1, 1);

    // Stages 5–9 — 0x01 / 0x03 / 0x05 / 1,024 pages / pre-0x07 checksum gate (SR-10).
    isp.flash_image(
        image,
        expected_checksum,
        report.backup_dir.as_deref(),
        on_progress,
    )?;
    report.pages_written = FIRMWARE_TOTAL_PAGES;

    // Stage 10 — 0x07 reboot, re-enumeration, version verify, validated restore.
    let restore_now = !opts.factory_defaults && !restore_plan.is_empty();
    let restore_count = if restore_now { restore_plan.len() } else { 0 };
    let total_steps = 2 + restore_count;
    on_progress(FirmwarePhase::RebootingAndRestoring, 0, total_steps);
    isp.reboot()?;
    host.reconnect_runtime()?;
    on_progress(FirmwarePhase::RebootingAndRestoring, 1, total_steps);

    let runtime = host.runtime()?;
    let usb_bcd = runtime.transport().usb_bcd_device();
    let verified = runtime
        .read_device_info()
        .map_or(usb_bcd, |info| Some(info.bcd_version));
    if let (Some(target), Some(live)) = (target_version, verified)
        && target != live
    {
        return Err(FirmwareError::Protocol(ProtocolError::InvalidDeviceInfo(
            format!(
                "post-reboot firmware reports v{live} but image embeds v{target}; tables not restored (backup kept)"
            ),
        )));
    }
    report.verified_version = verified;
    on_progress(FirmwarePhase::RebootingAndRestoring, 2, total_steps);

    if restore_now {
        for (idx, (id, payload)) in restore_plan.iter().enumerate() {
            host.runtime()?.write_table(*id, payload, true)?;
            report.restored_tables.push(*id);
            on_progress(FirmwarePhase::RebootingAndRestoring, 3 + idx, total_steps);
        }
    }
    Ok(report)
}

enum LiveState {
    Runtime(SonixDevice<HidapiTransport>),
    Isp(SonixIspDevice<HidapiTransport>),
    Detached,
}

/// Live `hidapi` firmware host holding one transaction-spanning `c989mctl.lock` (`SR-11`)
/// from pre-flash backup through ISP, reboot, and post-flash restore.
pub struct LiveFirmwareHost {
    state: LiveState,
    start_mode: DeviceMode,
    // Declared last so the USB handle is closed before the lock is released.
    _lock: Option<HidLockGuard>,
}

impl LiveFirmwareHost {
    /// Acquire `c989mctl.lock` (skipped if `C989M_LOCK_HELD=1`) and open `0c45:8006` (hot
    /// update) or `0c45:7040` (cold recovery); inner table calls reuse the held lock.
    pub fn connect() -> Result<Self, FirmwareError> {
        let lock = HidLockGuard::acquire_transaction()?;
        let transport = HidapiTransport::discover()?.with_held_lock(true);
        let start_mode = transport.mode();
        let state = match start_mode {
            DeviceMode::Runtime => LiveState::Runtime(SonixDevice::new(transport)),
            DeviceMode::BootRomRecovery => LiveState::Isp(SonixIspDevice::new(transport)),
        };
        Ok(Self {
            state,
            start_mode,
            _lock: lock,
        })
    }

    /// Re-open the board after an `SR-10` hold and resume directly at ISP `0x01`.
    pub fn connect_bootrom_retry() -> Result<Self, FirmwareError> {
        let lock = HidLockGuard::acquire_transaction()?;
        let transport = HidapiTransport::open_isp_session()?.with_held_lock(true);
        Ok(Self {
            state: LiveState::Isp(SonixIspDevice::new(transport)),
            start_mode: DeviceMode::BootRomRecovery,
            _lock: lock,
        })
    }
}

impl FirmwareHost for LiveFirmwareHost {
    type Runtime = HidapiTransport;
    type Isp = HidapiTransport;

    fn start_mode(&self) -> DeviceMode {
        self.start_mode
    }

    fn runtime(&mut self) -> Result<&mut SonixDevice<HidapiTransport>, FirmwareError> {
        match &mut self.state {
            LiveState::Runtime(dev) => Ok(dev),
            LiveState::Isp(_) | LiveState::Detached => Err(FirmwareError::Protocol(
                ProtocolError::BootRomModeUnsupported,
            )),
        }
    }

    fn isp(&mut self) -> Result<&mut SonixIspDevice<HidapiTransport>, FirmwareError> {
        if matches!(self.state, LiveState::Runtime(_))
            && let LiveState::Runtime(dev) = std::mem::replace(&mut self.state, LiveState::Detached)
        {
            self.state = LiveState::Isp(SonixIspDevice::new(dev.into_inner()));
        }
        match &mut self.state {
            LiveState::Isp(isp) => Ok(isp),
            LiveState::Runtime(_) | LiveState::Detached => Err(FirmwareError::IspTransfer(
                "ISP handle unavailable (device detached)".to_owned(),
            )),
        }
    }

    fn reconnect_runtime(&mut self) -> Result<(), FirmwareError> {
        // Close the ISP handle but keep `_lock` held across USB re-enumeration (SR-11).
        self.state = LiveState::Detached;
        std::thread::sleep(Duration::from_millis(REBOOT_INITIAL_DELAY_MS));
        let deadline = Instant::now() + Duration::from_millis(REENUMERATION_TIMEOUT_MS);
        loop {
            match HidapiTransport::open() {
                Ok(transport) => {
                    self.state =
                        LiveState::Runtime(SonixDevice::new(transport.with_held_lock(true)));
                    return Ok(());
                }
                Err(err @ ProtocolError::PermissionDenied(_)) => return Err(err.into()),
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(REENUMERATION_POLL_MS));
                }
                Err(_) => {
                    return Err(FirmwareError::ReenumerationTimeout {
                        timeout_ms: REENUMERATION_TIMEOUT_MS,
                    });
                }
            }
        }
    }

    fn is_simulated(&self) -> bool {
        false
    }
}

/// Run the full update/recovery pipeline against live hardware (`0c45:8006` or `0c45:7040`).
pub fn update_firmware_live(
    image: &[u8; FIRMWARE_IMAGE_SIZE],
    opts: &FirmwareUpdateOpts,
    backup_dir: Option<&Path>,
    on_progress: &mut dyn FnMut(FirmwarePhase, usize, usize),
) -> Result<FirmwareUpdateReport, FirmwareError> {
    let mut host = LiveFirmwareHost::connect()?;
    run_firmware_update(&mut host, image, opts, backup_dir, on_progress)
}

/// Retry programming on live hardware held in Mask-ROM after [`FirmwareError::HeldInBootRom`].
///
/// Pass the held error's `backup_dir` as `opts.restore_from` to restore the pre-flash tables.
pub fn retry_bootrom_flash_live(
    image: &[u8; FIRMWARE_IMAGE_SIZE],
    opts: &FirmwareUpdateOpts,
    on_progress: &mut dyn FnMut(FirmwarePhase, usize, usize),
) -> Result<FirmwareUpdateReport, FirmwareError> {
    let mut host = LiveFirmwareHost::connect_bootrom_retry()?;
    run_firmware_update(&mut host, image, opts, None, on_progress)
}

/// Deterministic offline firmware host over [`MockIspTransport`] + [`MockHidTransport`].
///
/// After `0x07` the simulated keyboard re-enumerates with the factory tables and `04 05` Device
/// Info embedded in the freshly programmed image (exactly like a real mass erase).
pub struct SimulatedFirmwareHost {
    start_mode: DeviceMode,
    runtime: Option<SonixDevice<MockHidTransport>>,
    isp: SonixIspDevice<MockIspTransport>,
}

impl SimulatedFirmwareHost {
    /// Simulated board in `mode` with `tables` as the live runtime configuration (`Runtime` only).
    pub fn new(mode: DeviceMode, tables: DeviceTables) -> Self {
        let runtime =
            (mode == DeviceMode::Runtime).then(|| SonixDevice::new(MockHidTransport::new(tables)));
        Self {
            start_mode: mode,
            runtime,
            isp: SonixIspDevice::new(MockIspTransport::with_mode(mode)),
        }
    }

    /// Simulated board using a pre-configured [`MockIspTransport`] (fault injection).
    pub fn with_isp(isp: MockIspTransport, tables: Option<DeviceTables>) -> Self {
        let start_mode = isp.initial_mode();
        let runtime = match start_mode {
            DeviceMode::Runtime => Some(SonixDevice::new(MockHidTransport::new(
                tables.unwrap_or_default(),
            ))),
            DeviceMode::BootRomRecovery => None,
        };
        Self {
            start_mode,
            runtime,
            isp: SonixIspDevice::new(isp),
        }
    }

    /// Resume directly in Mask-ROM after an `SR-10` hold (retry skips backup and Enter-ISP).
    pub fn resume_in_bootrom(&mut self) {
        self.start_mode = DeviceMode::BootRomRecovery;
        self.runtime = None;
    }

    /// Borrow the simulated ISP transport.
    pub const fn isp_transport(&self) -> &MockIspTransport {
        self.isp.transport()
    }

    /// Mutably borrow the simulated ISP transport (toggle faults between attempts).
    pub const fn isp_transport_mut(&mut self) -> &mut MockIspTransport {
        self.isp.transport_mut()
    }

    /// Current simulated runtime tables (`None` while held in / starting from BootROM).
    pub fn runtime_tables(&self) -> Option<&DeviceTables> {
        self.runtime.as_ref().map(|dev| dev.transport().tables())
    }
}

impl FirmwareHost for SimulatedFirmwareHost {
    type Runtime = MockHidTransport;
    type Isp = MockIspTransport;

    fn start_mode(&self) -> DeviceMode {
        self.start_mode
    }

    fn runtime(&mut self) -> Result<&mut SonixDevice<MockHidTransport>, FirmwareError> {
        self.runtime.as_mut().ok_or(FirmwareError::Protocol(
            ProtocolError::BootRomModeUnsupported,
        ))
    }

    fn isp(&mut self) -> Result<&mut SonixIspDevice<MockIspTransport>, FirmwareError> {
        self.runtime = None;
        Ok(&mut self.isp)
    }

    fn reconnect_runtime(&mut self) -> Result<(), FirmwareError> {
        let mock = self.isp.transport();
        if mock.reenum_timeout {
            return Err(FirmwareError::ReenumerationTimeout {
                timeout_ms: REENUMERATION_TIMEOUT_MS,
            });
        }
        if !mock.rebooted() {
            return Err(FirmwareError::IspTransfer(
                "simulated MCU never received 0x07 reboot".to_owned(),
            ));
        }
        let flash = mock.flash();
        let tables = factory_tables_from_image(flash)?;
        let mut info = [0u8; 128];
        info.copy_from_slice(&flash[FLASH_DEVICE_INFO_OFFSET..FLASH_DEVICE_INFO_OFFSET + 128]);
        let usb_bcd = scan_c989m_usb_descriptor(flash).map(|(_, _, bcd)| bcd);
        self.runtime = Some(SonixDevice::new(
            MockHidTransport::new(tables)
                .with_device_info(info)
                .with_usb_bcd_device(usb_bcd),
        ));
        Ok(())
    }

    fn is_simulated(&self) -> bool {
        true
    }
}

/// Deterministic offline simulation of the full pipeline (Demo Mode / tests, zero hardware I/O).
///
/// Returns the report plus the simulated keyboard's final runtime tables.
pub fn simulate_firmware_update(
    start_mode: DeviceMode,
    tables: &DeviceTables,
    image: &[u8; FIRMWARE_IMAGE_SIZE],
    opts: &FirmwareUpdateOpts,
    backup_dir: Option<&Path>,
    on_progress: &mut dyn FnMut(FirmwarePhase, usize, usize),
) -> Result<(FirmwareUpdateReport, Option<DeviceTables>), FirmwareError> {
    let mut host = SimulatedFirmwareHost::new(start_mode, tables.clone());
    let report = run_firmware_update(&mut host, image, opts, backup_dir, on_progress)?;
    Ok((report, host.runtime_tables().cloned()))
}

/// Summarise a live `04 05` Device Info report against an expected firmware version.
pub fn device_info_matches(info: &DeviceInfoReport, expected: BcdVersion) -> bool {
    info.bcd_version == expected && info.usb_bcd_matches().unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};

    use zip::CompressionMethod;
    use zip::write::SimpleFileOptions;

    use super::*;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "c989m-core-fw-{tag}-{}-{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// Build a deterministic valid `64 KiB` C989M `v1.82` firmware image whose populated region is
    /// `0x0000..0xE660` + `0xFFFC..0x10000` (leaving `0xE660..0xFFFC` = `6,556 B` unpopulated
    /// `0x00`, identical to real `v1.82`) and whose `0x00`-filled halfword checksum is `0x7855`
    /// (so `0xFF` gap fill yields the `0x6B87` checksum trap: `0x7855 - 3278 == 0x6B87`).
    fn synthetic_valid_64k_bin() -> Box<[u8; FIRMWARE_IMAGE_SIZE]> {
        let mut buf: Box<[u8; FIRMWARE_IMAGE_SIZE]> = vec![0u8; FIRMWARE_IMAGE_SIZE]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        // ARMv6-M Initial_SP (0x20001658) + odd Thumb Reset_Handler (0x00005B41)
        buf[0..4].copy_from_slice(&0x2000_1658u32.to_le_bytes());
        buf[4..8].copy_from_slice(&0x0000_5B41u32.to_le_bytes());
        // Embedded C989 OEM Enter-ISP magic @ 0x149C
        buf[0x149C..0x14A4].copy_from_slice(&OEM_ENTER_ISP_MAGIC);
        // Embedded C989M USB Device Descriptor (0c45:8006, BCD 0x0182) @ 0x5EF2
        buf[0x5EF2..0x5F04].copy_from_slice(&[
            0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40, 0x45, 0x0C, 0x06, 0x80, 0x82, 0x01,
            0x01, 0x02, 0x00, 0x01,
        ]);
        // 0x9000 Device Info header + VID:PID:BCD
        buf[0x9000..0x900C].copy_from_slice(&[
            0x40, 0x30, 0x00, 0x00, 0x45, 0x0C, 0x06, 0x80, 0x82, 0x01, 0xFF, 0xFF,
        ]);
        // 6 factory table 0xAA 0x55 tails + non-zero marker at end of upper M0 code (0xE65E)
        for &off in &FACTORY_TABLE_TAIL_OFFSETS {
            buf[off..off + 2].copy_from_slice(&TAIL_MAGIC);
        }
        buf[0xE65E..0xE660].copy_from_slice(&[0x34, 0x12]);
        // SONiX CS1 footer @ 0xFFFC..0xFFFF
        buf[0xFFFC..0x10000].copy_from_slice(&SONIX_CS1_FOOTER_LE);

        // Calibrate a single padding halfword @ 0x0100 so halfword_checksum16 == 0x7855.
        let current = halfword_checksum16(&buf);
        let adjust = 0x7855u16.wrapping_sub(current);
        buf[0x0100..0x0102].copy_from_slice(&adjust.to_le_bytes());
        assert_eq!(halfword_checksum16(&buf), 0x7855);
        buf
    }

    /// Encode a `64 KiB` image into `I32HEX` matching `SN32F240B_32.hex` (`0x0000..0xE660` +
    /// `0xFFFC..0x10000`, omitting the `6,556 B` unpopulated `0xE660..0xFFFC` gap so decoders
    /// MUST pre-fill `0x00` rather than `0xFF`).
    fn encode_sparse_i32hex(image: &[u8; FIRMWARE_IMAGE_SIZE], sla: Option<u32>) -> String {
        let mut records = vec![ihex::Record::ExtendedLinearAddress(0x0000)];
        for addr in (0..0xE660usize).step_by(16) {
            records.push(ihex::Record::Data {
                offset: u16::try_from(addr).unwrap(),
                value: image[addr..addr + 16].to_vec(),
            });
        }
        records.push(ihex::Record::ExtendedLinearAddress(0x0000));
        records.push(ihex::Record::Data {
            offset: 0xFFFC,
            value: image[0xFFFC..0x10000].to_vec(),
        });
        if let Some(entry) = sla {
            records.push(ihex::Record::StartLinearAddress(entry));
        }
        records.push(ihex::Record::EndOfFile);
        ihex::create_object_file_representation(&records).unwrap()
    }

    fn encode_utf16le_bom(text: &str) -> Vec<u8> {
        let mut out = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    fn default_uisettings_utf16le(fw_name: &str) -> Vec<u8> {
        let ini = format!(
            "[UISettings]\r\n\
             ISPTitle=C989 ErgoFS Firmware Update\r\n\
             CheckDeviceCmd=AA42895AFF7162CC\r\n\
             \r\n\
             [SpecialPID]\r\n\
             Count=2\r\n\
             \r\n\
             [SpecialPID0]\r\n\
             VID=0x0C45\r\n\
             PID=0x8006\r\n\
             ChipName=SN32F24xB\r\n\
             FWName={fw_name}\r\n\
             FWType=HEX\r\n\
             CodeSecurity=1\r\n"
        );
        encode_utf16le_bom(&ini)
    }

    fn build_synthetic_zip(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &(name, data, method) in entries {
            let opts = SimpleFileOptions::default().compression_method(method);
            writer.start_file(name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// Build a minimal valid in-memory `PE32` (`is_64 = false`) or `PE32+` (`is_64 = true`) `.exe`
    /// containing an `.rsrc` `RT_RCDATA` resource directory with the given `(id, payload)` leaves.
    fn build_synthetic_pe_exe(resources: &[(u16, &[u8])], is_64: bool) -> Vec<u8> {
        const RSRC_RVA: u32 = 0x1000;
        const RSRC_RAW_PTR: usize = 0x0200;

        // Build 3-level `.rsrc` section (`Type=10 RT_RCDATA` -> `ID` -> `Lang=0x0409` -> DataEntry)
        let mut sorted: Vec<(u16, &[u8])> = resources.to_vec();
        sorted.sort_by_key(|(id, _)| *id);
        let n = sorted.len();

        let mut rsrc = Vec::new();
        if n == 0 {
            // Empty root resource directory (16 bytes)
            rsrc.resize(16, 0);
        } else {
            let root_size = 16 + 8; // 1 type entry (RT_RCDATA = 10)
            let type_dir_off = root_size;
            let type_dir_size = 16 + n * 8;
            let lang_dirs_off = type_dir_off + type_dir_size;
            let lang_dir_size = 16 + 8;
            let data_entries_off = lang_dirs_off + n * lang_dir_size;
            let payloads_off = data_entries_off + n * 16;

            rsrc.resize(payloads_off, 0);

            // Level 1: Root directory -> 1 ID entry (RT_RCDATA = 10)
            rsrc[14..16].copy_from_slice(&1u16.to_le_bytes());
            rsrc[16..20].copy_from_slice(&u32::from(RT_RCDATA).to_le_bytes());
            rsrc[20..24].copy_from_slice(
                &(0x8000_0000u32 | u32::try_from(type_dir_off).unwrap()).to_le_bytes(),
            );

            // Level 2: RT_RCDATA ID directory
            rsrc[type_dir_off + 14..type_dir_off + 16]
                .copy_from_slice(&u16::try_from(n).unwrap().to_le_bytes());

            for (i, &(id, payload)) in sorted.iter().enumerate() {
                while rsrc.len() % 4 != 0 {
                    rsrc.push(0);
                }
                let data_off = rsrc.len();
                rsrc.extend_from_slice(payload);

                let e2 = type_dir_off + 16 + i * 8;
                let lang_off = lang_dirs_off + i * lang_dir_size;
                rsrc[e2..e2 + 4].copy_from_slice(&u32::from(id).to_le_bytes());
                rsrc[e2 + 4..e2 + 8].copy_from_slice(
                    &(0x8000_0000u32 | u32::try_from(lang_off).unwrap()).to_le_bytes(),
                );

                // Level 3: Language directory -> 0x0409
                let de_off = data_entries_off + i * 16;
                rsrc[lang_off + 14..lang_off + 16].copy_from_slice(&1u16.to_le_bytes());
                rsrc[lang_off + 16..lang_off + 20].copy_from_slice(&0x0409u32.to_le_bytes());
                rsrc[lang_off + 20..lang_off + 24]
                    .copy_from_slice(&u32::try_from(de_off).unwrap().to_le_bytes());

                // Leaf ImageResourceDataEntry (RVA, Size, CodePage=0, Reserved=0)
                let data_rva = RSRC_RVA + u32::try_from(data_off).unwrap();
                let data_len = u32::try_from(payload.len()).unwrap();
                rsrc[de_off..de_off + 4].copy_from_slice(&data_rva.to_le_bytes());
                rsrc[de_off + 4..de_off + 8].copy_from_slice(&data_len.to_le_bytes());
            }
        }

        let rsrc_vsize = u32::try_from(rsrc.len()).unwrap();
        let rsrc_raw_size = (rsrc.len().max(1) + 0x1FF) & !0x1FF;
        let mut exe = vec![0u8; RSRC_RAW_PTR + rsrc_raw_size];

        // DOS Header
        exe[0..2].copy_from_slice(b"MZ");
        exe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

        // NT Signature + COFF File Header at 0x80
        exe[0x80..0x84].copy_from_slice(b"PE\0\0");
        let (machine, opt_size, characteristics): (u16, u16, u16) = if is_64 {
            (0x8664, 240, 0x0022)
        } else {
            (0x014C, 224, 0x0102)
        };
        exe[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        exe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections = 1
        exe[0x94..0x96].copy_from_slice(&opt_size.to_le_bytes());
        exe[0x96..0x98].copy_from_slice(&characteristics.to_le_bytes());

        // Optional Header at 0x98
        let opt = 0x98usize;
        let aligned_vsize = (rsrc_vsize + 0xFFF) & !0xFFF;
        let size_of_image = RSRC_RVA + aligned_vsize.max(0x1000);
        if is_64 {
            exe[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
            exe[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_4000_0000u64.to_le_bytes());
            exe[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
            exe[opt + 36..opt + 40].copy_from_slice(&0x0200u32.to_le_bytes());
            exe[opt + 56..opt + 60].copy_from_slice(&size_of_image.to_le_bytes());
            exe[opt + 60..opt + 64].copy_from_slice(&0x0200u32.to_le_bytes());
            exe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
            // DataDirectory[2] = Resource Directory
            let dd2 = opt + 112 + 2 * 8;
            exe[dd2..dd2 + 4].copy_from_slice(&RSRC_RVA.to_le_bytes());
            exe[dd2 + 4..dd2 + 8].copy_from_slice(&rsrc_vsize.to_le_bytes());
        } else {
            exe[opt..opt + 2].copy_from_slice(&0x010Bu16.to_le_bytes());
            exe[opt + 28..opt + 32].copy_from_slice(&0x0040_0000u32.to_le_bytes());
            exe[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
            exe[opt + 36..opt + 40].copy_from_slice(&0x0200u32.to_le_bytes());
            exe[opt + 56..opt + 60].copy_from_slice(&size_of_image.to_le_bytes());
            exe[opt + 60..opt + 64].copy_from_slice(&0x0200u32.to_le_bytes());
            exe[opt + 92..opt + 96].copy_from_slice(&16u32.to_le_bytes());
            // DataDirectory[2] = Resource Directory
            let dd2 = opt + 96 + 2 * 8;
            exe[dd2..dd2 + 4].copy_from_slice(&RSRC_RVA.to_le_bytes());
            exe[dd2 + 4..dd2 + 8].copy_from_slice(&rsrc_vsize.to_le_bytes());
        }

        // Section Header [0] = .rsrc
        let sh = opt + usize::from(opt_size);
        exe[sh..sh + 8].copy_from_slice(b".rsrc\0\0\0");
        exe[sh + 8..sh + 12].copy_from_slice(&rsrc_vsize.to_le_bytes());
        exe[sh + 12..sh + 16].copy_from_slice(&RSRC_RVA.to_le_bytes());
        exe[sh + 16..sh + 20].copy_from_slice(&u32::try_from(rsrc_raw_size).unwrap().to_le_bytes());
        exe[sh + 20..sh + 24].copy_from_slice(&u32::try_from(RSRC_RAW_PTR).unwrap().to_le_bytes());
        exe[sh + 36..sh + 40].copy_from_slice(&0x4000_0040u32.to_le_bytes());

        exe[RSRC_RAW_PTR..RSRC_RAW_PTR + rsrc.len()].copy_from_slice(&rsrc);
        exe
    }

    fn build_valid_synthetic_exe(image: &[u8; FIRMWARE_IMAGE_SIZE], is_64: bool) -> Vec<u8> {
        let hex_str = encode_sparse_i32hex(image, Some(0x0000_00C1));
        let ini = default_uisettings_utf16le("SN32F240B_32.hex");
        let pkzip = build_synthetic_zip(&[
            (
                "Settings\\UISettings.ini",
                &ini,
                CompressionMethod::Deflated,
            ),
            (
                "Settings\\FWFiles\\SN32F240B_32.hex",
                hex_str.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        build_synthetic_pe_exe(
            &[
                (RCDATA_ENCRYPTION_FLAG_ID, &[0x00]),
                (RCDATA_FIRMWARE_ZIP_ID, &pkzip),
            ],
            is_64,
        )
    }

    fn customized_user_tables() -> DeviceTables {
        let mut tables = DeviceTables::demo_baseline();
        // Customize every one of the 5 tables so post-flash preservation is proven across all 5!
        tables.top_mut()[0..4].copy_from_slice(&[0x02, 0x00, 0x29, 0x00]); // ESC remap
        tables.lighting_mut()[512..516].copy_from_slice(&[0x80, 0x11, 0x22, 0x33]); // per-key RGB
        tables.settings_mut()[0] = 0x01;
        tables.wheel_mut()[0..4].copy_from_slice(&[0x02, 0xAA, 0xBB, 0xCC]); // scroll + custom RGB
        tables.fn_layer_mut()[0..4].copy_from_slice(&[0x03, 0xE2, 0x00, 0x00]); // consumer mute
        for id in TableId::ALL {
            assert!(validation::validate_table(id, tables.table(id)).valid);
        }
        tables
    }

    #[test]
    fn pe32_pe64_zip_i32hex_and_raw_bin_produce_byte_identical_image_and_expose_0xff_trap() {
        let bin = synthetic_valid_64k_bin();
        let hex_text = encode_sparse_i32hex(&bin, Some(0x0000_00C1));
        let pe32 = build_valid_synthetic_exe(&bin, false);
        let pe64 = build_valid_synthetic_exe(&bin, true);

        let (bin_insp, bin_img) = inspect_firmware_bytes(bin.as_slice(), false).unwrap();
        let (hex_insp, hex_img) = inspect_firmware_bytes(hex_text.as_bytes(), false).unwrap();
        let (pe32_insp, pe32_img) = inspect_firmware_bytes(&pe32, false).unwrap();
        let (pe64_insp, pe64_img) = inspect_firmware_bytes(&pe64, false).unwrap();

        assert!(bin_insp.valid && hex_insp.valid && pe32_insp.valid && pe64_insp.valid);
        assert_eq!(bin_insp.container_format, FirmwareContainerFormat::RawBin);
        assert_eq!(hex_insp.container_format, FirmwareContainerFormat::IntelHex);
        assert_eq!(pe32_insp.container_format, FirmwareContainerFormat::Pe32Exe);
        assert_eq!(pe64_insp.container_format, FirmwareContainerFormat::Pe32Exe);
        assert_eq!(
            pe32_insp.source_member.as_deref(),
            Some("Settings\\FWFiles\\SN32F240B_32.hex")
        );
        assert_eq!(hex_insp.start_linear_address, Some(0x0000_00C1));
        assert_eq!(pe32_insp.start_linear_address, Some(0x0000_00C1));

        let b_arr = bin_img.unwrap();
        let h_arr = hex_img.unwrap();
        let p32_arr = pe32_img.unwrap();
        let p64_arr = pe64_img.unwrap();
        assert_eq!(b_arr.as_slice(), bin.as_slice());
        assert_eq!(h_arr.as_slice(), bin.as_slice());
        assert_eq!(p32_arr.as_slice(), bin.as_slice());
        assert_eq!(p64_arr.as_slice(), bin.as_slice());

        assert_eq!(bin_insp.sha256, hex_insp.sha256);
        assert_eq!(bin_insp.sha256, pe32_insp.sha256);
        assert_eq!(bin_insp.sha256, pe64_insp.sha256);
        assert_eq!(pe32_insp.halfword_checksum16, 0x7855);
        assert_eq!(pe32_insp.bcd_version, Some(BcdVersion::V1_82));

        // Prove the 0x00 vs 0xFF erased-NOR gap-fill trap (`0x7855` vs `0x6B87`):
        let (zero_filled, _) = decode_i32hex_with_fill(&hex_text, 0x00).unwrap();
        let (ff_filled, _) = decode_i32hex_with_fill(&hex_text, 0xFF).unwrap();
        let zero_sum = halfword_checksum16(
            <&[u8; FIRMWARE_IMAGE_SIZE]>::try_from(zero_filled.as_slice()).unwrap(),
        );
        let ff_sum = halfword_checksum16(
            <&[u8; FIRMWARE_IMAGE_SIZE]>::try_from(ff_filled.as_slice()).unwrap(),
        );
        assert_eq!(zero_sum, 0x7855);
        assert_eq!(ff_sum, 0x6B87);
        assert_ne!(zero_sum, ff_sum);
    }

    #[test]
    fn pe_and_zip_errors_reject_encrypted_4012_corrupt_crc_and_4mib_cap() {
        let bin = synthetic_valid_64k_bin();
        let hex_text = encode_sparse_i32hex(&bin, None);
        let valid_zip = build_synthetic_zip(&[(
            DEFAULT_FW_MEMBER,
            hex_text.as_bytes(),
            CompressionMethod::Deflated,
        )]);

        // 1. RT_RCDATA/4012 != 0x00 -> EncryptedContainer
        let enc_exe = build_synthetic_pe_exe(
            &[
                (RCDATA_ENCRYPTION_FLAG_ID, &[0x01]),
                (RCDATA_FIRMWARE_ZIP_ID, &valid_zip),
            ],
            false,
        );
        assert!(matches!(
            inspect_firmware_bytes(&enc_exe, false),
            Err(FirmwareError::EncryptedContainer)
        ));

        // 2. Missing 4012 or 4011 or truncated MZ -> PeParse
        let no_4012 = build_synthetic_pe_exe(&[(RCDATA_FIRMWARE_ZIP_ID, &valid_zip)], false);
        assert!(matches!(
            inspect_firmware_bytes(&no_4012, false),
            Err(FirmwareError::PeParse(_))
        ));
        let no_4011 = build_synthetic_pe_exe(&[(RCDATA_ENCRYPTION_FLAG_ID, &[0x00])], false);
        assert!(matches!(
            inspect_firmware_bytes(&no_4011, false),
            Err(FirmwareError::PeParse(_))
        ));
        assert!(matches!(
            inspect_firmware_bytes(b"MZ_truncated_not_a_pe", false),
            Err(FirmwareError::PeParse(_))
        ));

        // 3. Corrupt PKZIP CRC-32 / DEFLATE stream -> ZipExtract
        let mut corrupt_zip = valid_zip;
        let hdr_end = 30 + DEFAULT_FW_MEMBER.len() + 4;
        corrupt_zip[hdr_end] ^= 0xFF;
        let corrupt_exe = build_synthetic_pe_exe(
            &[
                (RCDATA_ENCRYPTION_FLAG_ID, &[0x00]),
                (RCDATA_FIRMWARE_ZIP_ID, &corrupt_zip),
            ],
            false,
        );
        assert!(matches!(
            inspect_firmware_bytes(&corrupt_exe, false),
            Err(FirmwareError::ZipExtract(_))
        ));

        // 4. ZIP entry > MAX_ZIP_ENTRY_BYTES (4 MiB + 16 B, highly compressible) -> ZipEntryTooLarge
        let oversized = vec![b'A'; MAX_ZIP_ENTRY_BYTES + 16];
        let bomb_zip =
            build_synthetic_zip(&[(DEFAULT_FW_MEMBER, &oversized, CompressionMethod::Deflated)]);
        let bomb_exe = build_synthetic_pe_exe(
            &[
                (RCDATA_ENCRYPTION_FLAG_ID, &[0x00]),
                (RCDATA_FIRMWARE_ZIP_ID, &bomb_zip),
            ],
            false,
        );
        assert!(matches!(
            inspect_firmware_bytes(&bomb_exe, false),
            Err(FirmwareError::ZipEntryTooLarge {
                max_bytes: MAX_ZIP_ENTRY_BYTES,
                ..
            })
        ));
    }

    #[test]
    fn i32hex_and_format_errors_reject_overflow_segment_records_eof_violations_and_unknown_blobs() {
        let overflow_boundary = ihex::create_object_file_representation(&[
            ihex::Record::Data {
                offset: 0xFFFE,
                value: vec![0x11, 0x22, 0x33, 0x44],
            },
            ihex::Record::EndOfFile,
        ])
        .unwrap();
        assert!(matches!(
            inspect_firmware_bytes(overflow_boundary.as_bytes(), false),
            Err(FirmwareError::HexAddressOverflow {
                address: 0xFFFE,
                len: 4
            })
        ));

        let overflow_ela = ihex::create_object_file_representation(&[
            ihex::Record::ExtendedLinearAddress(0x0001),
            ihex::Record::Data {
                offset: 0x0000,
                value: vec![0xAA],
            },
            ihex::Record::EndOfFile,
        ])
        .unwrap();
        assert!(matches!(
            inspect_firmware_bytes(overflow_ela.as_bytes(), false),
            Err(FirmwareError::HexAddressOverflow {
                address: 0x10000,
                len: 1
            })
        ));

        let seg_02 = ihex::create_object_file_representation(&[
            ihex::Record::ExtendedSegmentAddress(0x1000),
            ihex::Record::Data {
                offset: 0,
                value: vec![0],
            },
            ihex::Record::EndOfFile,
        ])
        .unwrap();
        assert!(matches!(
            inspect_firmware_bytes(seg_02.as_bytes(), false),
            Err(FirmwareError::IntelHex(msg)) if msg.contains("0x02")
        ));

        let seg_03 = ihex::create_object_file_representation(&[
            ihex::Record::Data {
                offset: 0,
                value: vec![0],
            },
            ihex::Record::StartSegmentAddress { cs: 0, ip: 0 },
            ihex::Record::EndOfFile,
        ])
        .unwrap();
        assert!(matches!(
            inspect_firmware_bytes(seg_03.as_bytes(), false),
            Err(FirmwareError::IntelHex(msg)) if msg.contains("0x03")
        ));

        let after_eof = ":0100000000FF\n:00000001FF\n:0100010000FE\n";
        assert!(matches!(
            inspect_firmware_bytes(after_eof.as_bytes(), false),
            Err(FirmwareError::IntelHex(msg)) if msg.contains("after End-Of-File")
        ));

        let missing_eof = ":0100000000FF\n";
        assert!(matches!(
            inspect_firmware_bytes(missing_eof.as_bytes(), false),
            Err(FirmwareError::IntelHex(msg)) if msg.contains("missing End-Of-File")
        ));

        let empty_data = ":00000001FF\n";
        assert!(matches!(
            inspect_firmware_bytes(empty_data.as_bytes(), false),
            Err(FirmwareError::IntelHex(msg)) if msg.contains("no data")
        ));

        let bad_line_csum = ":010000000000\n:00000001FF\n";
        assert!(matches!(
            inspect_firmware_bytes(bad_line_csum.as_bytes(), false),
            Err(FirmwareError::IntelHex(_))
        ));

        assert!(matches!(
            inspect_firmware_bytes(&[0xAA; 1024], false),
            Err(FirmwareError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn all_six_sr7_checks_independently_reject_mutations_and_block_isp_stage1() {
        let base = synthetic_valid_64k_bin();

        // SR-7.1: exact 65,536-byte size check
        let short = validate_firmware_image(&base[..FIRMWARE_IMAGE_SIZE - 1], false);
        assert!(!short.valid && short.errors.iter().any(|e| e.contains("SR-7.1")));

        // SR-7.2: ARMv6-M Initial_SP alignment/range & odd Thumb Reset_Handler
        let mut bad_sp_align = base.clone();
        bad_sp_align[0..4].copy_from_slice(&0x2000_1659u32.to_le_bytes());
        let insp = validate_firmware_image(bad_sp_align.as_slice(), false);
        assert!(
            !insp.valid && !insp.vectors_ok && insp.errors.iter().any(|e| e.contains("SR-7.2"))
        );

        let mut bad_sp_range = base.clone();
        bad_sp_range[0..4].copy_from_slice(&0x2000_2004u32.to_le_bytes());
        assert!(!validate_firmware_image(bad_sp_range.as_slice(), false).vectors_ok);

        let mut even_reset = base.clone();
        even_reset[4..8].copy_from_slice(&0x0000_5B40u32.to_le_bytes());
        let insp = validate_firmware_image(even_reset.as_slice(), false);
        assert!(
            !insp.valid && !insp.vectors_ok && insp.errors.iter().any(|e| e.contains("SR-7.2"))
        );

        // SR-7.3: Embedded C989M USB descriptor (0c45:8006 / 0c45:8009) & 0x9000 BCD cross-check
        let mut foreign_pid = base.clone();
        foreign_pid[0x5EF2 + 10..0x5EF2 + 12].copy_from_slice(&0x7040u16.to_le_bytes());
        let insp = validate_firmware_image(foreign_pid.as_slice(), false);
        assert!(
            !insp.valid && !insp.descriptor_ok && insp.errors.iter().any(|e| e.contains("SR-7.3"))
        );

        let mut bcd_disagree = base.clone();
        bcd_disagree[0x9008..0x900A].copy_from_slice(&0x0181u16.to_le_bytes());
        let insp = validate_firmware_image(bcd_disagree.as_slice(), false);
        assert!(
            !insp.valid
                && !insp.descriptor_ok
                && insp.errors.iter().any(|e| e.contains("disagrees"))
        );

        let mut sibling_8009 = base.clone();
        sibling_8009[0x5EF2 + 10..0x5EF2 + 12].copy_from_slice(&PID_C989M_ALT.to_le_bytes());
        sibling_8009[0x9006..0x9008].copy_from_slice(&PID_C989M_ALT.to_le_bytes());
        let insp = validate_firmware_image(sibling_8009.as_slice(), false);
        assert!(insp.valid && insp.usb_pid == Some(PID_C989M_ALT));

        // SR-7.4: Embedded OEM Enter-ISP magic
        let mut no_magic = base.clone();
        no_magic[0x149C..0x14A4].fill(0x00);
        let insp = validate_firmware_image(no_magic.as_slice(), false);
        assert!(
            !insp.valid
                && !insp.enter_isp_magic_ok
                && insp.errors.iter().any(|e| e.contains("SR-7.4"))
        );

        // SR-7.5: 6 factory table tails (strict vs allow_custom_firmware, plus 0x97BE factory NOR tail)
        let mut no_tail = base.clone();
        no_tail[0xA6BE..0xA6C0].fill(0x00);
        let strict = validate_firmware_image(no_tail.as_slice(), false);
        assert!(
            !strict.valid
                && !strict.factory_tails_ok
                && strict.errors.iter().any(|e| e.contains("SR-7.5"))
        );
        let custom = validate_firmware_image(no_tail.as_slice(), true);
        assert!(
            custom.valid
                && !custom.factory_tails_ok
                && custom.warnings.iter().any(|w| w.contains("SR-7.5"))
        );

        let mut v182_lighting_tail = base.clone();
        v182_lighting_tail[0x978E..0x9790].fill(0x00);
        v182_lighting_tail
            [FACTORY_LIGHTING_REGION_TAIL_OFFSET..FACTORY_LIGHTING_REGION_TAIL_OFFSET + 2]
            .copy_from_slice(&TAIL_MAGIC);
        assert!(validate_firmware_image(v182_lighting_tail.as_slice(), false).valid);

        // SR-7.6: SONiX CS1 footer (55 55 AA AA) at 0xFFFC..0xFFFF
        let mut bad_cs1 = base;
        bad_cs1[0xFFFC..0x10000].fill(0x00);
        let (insp, img) = inspect_firmware_bytes(bad_cs1.as_slice(), false).unwrap();
        assert!(
            !insp.valid
                && img.is_none()
                && !insp.cs1_footer_ok
                && insp.errors.iter().any(|e| e.contains("SR-7.6"))
        );

        // Stage 1 pipeline gate: SR-7 failure aborts before any backup or ISP traffic.
        let bdir = temp_test_dir("sr7-stage1");
        let mut host = SimulatedFirmwareHost::new(DeviceMode::Runtime, customized_user_tables());
        let err = run_firmware_update(
            &mut host,
            &bad_cs1,
            &FirmwareUpdateOpts::default(),
            Some(&bdir),
            &mut |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(err, FirmwareError::ValidationFailed { .. }));
        assert!(!bdir.exists());
        assert_eq!(host.isp_transport().events(), []);
    }

    #[test]
    fn hot_8006_isp_pipeline_writes_sr9_backup_preserves_code_option_and_restores_tables() {
        let image = synthetic_valid_64k_bin();
        let custom = customized_user_tables();
        let bdir = temp_test_dir("hot-preserve");
        let mock_isp = MockIspTransport::new_runtime().with_code_option(0xA5C3);
        let mut host = SimulatedFirmwareHost::with_isp(mock_isp, Some(custom.clone()));
        let mut phases = Vec::new();
        let mut page_steps = 0usize;

        let report = run_firmware_update(
            &mut host,
            &image,
            &FirmwareUpdateOpts::default(),
            Some(&bdir),
            &mut |phase, step, total| {
                if phases.last().copied() != Some(phase) {
                    phases.push(phase);
                }
                if phase == FirmwarePhase::Programming && step > 0 {
                    assert_eq!(total, FIRMWARE_TOTAL_PAGES);
                    page_steps += 1;
                }
            },
        )
        .unwrap();

        assert_eq!(phases, FirmwarePhase::ALL.to_vec());
        assert_eq!(page_steps, FIRMWARE_TOTAL_PAGES);
        assert_eq!(report.initial_mode, DeviceMode::Runtime);
        assert_eq!(report.target_version, Some(BcdVersion::V1_82));
        assert_eq!(report.verified_version, Some(BcdVersion::V1_82));
        assert_eq!(report.halfword_checksum16, 0x7855);
        assert_eq!(report.pages_written, FIRMWARE_TOTAL_PAGES);
        assert_eq!(report.restored_tables, TableId::ALL.to_vec());
        assert!(backup::is_complete_fw_backup_dir(&bdir));
        assert_eq!(DeviceTables::from_backup_dir(&bdir).unwrap(), custom);
        assert_eq!(host.runtime_tables(), Some(&custom));

        let isp = host.isp_transport();
        assert!(isp.rebooted());
        assert_eq!(isp.code_option_written(), Some(0xA5C3));
        assert_eq!(isp.security_written(), Some(ISP_SECURITY_CS1_CMD));
        assert_eq!(
            isp.min_page_delay(),
            Some(Duration::from_millis(ISP_PAGE_PACING_MS))
        );
        // Exact wire packet ordering: EnterIsp -> 0x01 -> Get -> 0x03 (no Get!) -> 0x05 -> Get -> 1024 pages -> Get -> 0x07
        let ev = isp.events();
        assert_eq!(ev[0], MockIspEvent::EnterIsp);
        assert_eq!(ev[1], MockIspEvent::Command(0x01));
        assert_eq!(ev[2], MockIspEvent::GetReport);
        assert_eq!(ev[3], MockIspEvent::Command(0x03));
        assert_eq!(ev[4], MockIspEvent::Command(0x05));
        assert_eq!(ev[5], MockIspEvent::GetReport);
        assert_eq!(ev[6], MockIspEvent::Page(0));
        assert_eq!(ev[6 + 1023], MockIspEvent::Page(1023));
        assert_eq!(ev[6 + 1024], MockIspEvent::GetReport);
        assert_eq!(ev[6 + 1025], MockIspEvent::Command(0x07));
        assert_eq!(ev.len(), 6 + 1026);
        let _ = fs::remove_dir_all(&bdir);
    }

    #[test]
    fn factory_defaults_cold_7040_recovery_dropped_handle_reopen_and_dry_run_behave_safely() {
        let image = synthetic_valid_64k_bin();
        let custom = customized_user_tables();

        // 1. `factory_defaults: true` STILL writes SR-9 disk backup, skips restore
        let bdir_factory = temp_test_dir("hot-factory");
        let (factory_rep, post_tables) = simulate_firmware_update(
            DeviceMode::Runtime,
            &custom,
            &image,
            &FirmwareUpdateOpts {
                factory_defaults: true,
                ..FirmwareUpdateOpts::default()
            },
            Some(&bdir_factory),
            &mut |_, _, _| {},
        )
        .unwrap();
        assert!(backup::is_complete_fw_backup_dir(&bdir_factory));
        assert_eq!(factory_rep.restored_tables, [] as [TableId; 0]);
        assert_ne!(post_tables.as_ref(), Some(&custom));

        // 2. Kernel drops 0c45:8006 handle after Enter-ISP -> reopen 0c45:7040
        let mut drop_isp = MockIspTransport::new_runtime();
        drop_isp.drop_handle_after_enter = true;
        let mut drop_host = SimulatedFirmwareHost::with_isp(drop_isp, Some(custom.clone()));
        let drop_rep = run_firmware_update(
            &mut drop_host,
            &image,
            &FirmwareUpdateOpts::default(),
            None,
            &mut |_, _, _| {},
        )
        .unwrap();
        assert_eq!(drop_rep.pages_written, FIRMWARE_TOTAL_PAGES);
        assert!(
            drop_host
                .isp_transport()
                .events()
                .contains(&MockIspEvent::Reopen)
        );

        // 3. Cold BootROM (0c45:7040) recovery with `restore_from` pre-validated backup dir
        let mut cold_host =
            SimulatedFirmwareHost::new(DeviceMode::BootRomRecovery, DeviceTables::blank_valid());
        let cold_rep = run_firmware_update(
            &mut cold_host,
            &image,
            &FirmwareUpdateOpts {
                restore_from: Some(bdir_factory.clone()),
                ..FirmwareUpdateOpts::default()
            },
            None,
            &mut |phase, _, _| {
                assert_ne!(phase, FirmwarePhase::BackingUpTables);
            },
        )
        .unwrap();
        assert_eq!(cold_rep.initial_mode, DeviceMode::BootRomRecovery);
        assert_eq!(cold_rep.restored_tables, TableId::ALL.to_vec());
        assert_eq!(cold_host.runtime_tables(), Some(&custom));
        assert_eq!(
            cold_host.isp_transport().events().first(),
            Some(&MockIspEvent::Command(0x01))
        );

        // 4. Dry-run performs full validation with zero disk writes and zero ISP packets
        let dry_bdir = temp_test_dir("dry-run");
        let mut dry_host = SimulatedFirmwareHost::new(DeviceMode::Runtime, custom);
        let dry_rep = run_firmware_update(
            &mut dry_host,
            &image,
            &FirmwareUpdateOpts {
                dry_run: true,
                ..FirmwareUpdateOpts::default()
            },
            Some(&dry_bdir),
            &mut |_, _, _| {},
        )
        .unwrap();
        assert_eq!(dry_rep.pages_written, 0);
        assert!(!dry_bdir.exists());
        assert_eq!(dry_host.isp_transport().events(), []);
        let _ = fs::remove_dir_all(&bdir_factory);
    }

    #[test]
    fn cold_7040_bare_recovery_and_corrupt_restore_from_pre_isp_abort() {
        let image = synthetic_valid_64k_bin();
        let mut cold_bare =
            SimulatedFirmwareHost::new(DeviceMode::BootRomRecovery, DeviceTables::blank_valid());
        let bare_rep = run_firmware_update(
            &mut cold_bare,
            &image,
            &FirmwareUpdateOpts::default(),
            None,
            &mut |_, _, _| {},
        )
        .unwrap();
        assert_eq!(bare_rep.restored_tables, [] as [TableId; 0]);

        let bad_dir = temp_test_dir("corrupt-restore");
        backup::write_atomic_fw_backup(&customized_user_tables(), &bad_dir).unwrap();
        fs::write(bad_dir.join(TableId::Wheel.filename()), [0u8; 64]).unwrap();
        let mut cold_bad =
            SimulatedFirmwareHost::new(DeviceMode::BootRomRecovery, DeviceTables::blank_valid());
        assert!(matches!(
            run_firmware_update(
                &mut cold_bad,
                &image,
                &FirmwareUpdateOpts {
                    restore_from: Some(bad_dir.clone()),
                    ..FirmwareUpdateOpts::default()
                },
                None,
                &mut |_, _, _| {},
            ),
            Err(FirmwareError::Backup(BackupError::ValidationFailed(_)))
        ));
        assert_eq!(cold_bad.isp_transport().events(), []);
        let _ = fs::remove_dir_all(&bad_dir);
    }

    #[test]
    fn pre_erase_chip_id_aa55_and_erase_nack_abort_before_streaming() {
        let image = synthetic_valid_64k_bin();

        let mut wrong_chip = MockIspTransport::new_bootrom();
        wrong_chip.wrong_chip_id = Some(0x0000_0240);
        let mut host_chip = SimulatedFirmwareHost::with_isp(wrong_chip, None);
        let err = run_firmware_update(
            &mut host_chip,
            &image,
            &FirmwareUpdateOpts::default(),
            None,
            &mut |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(
            err,
            FirmwareError::ChipIdMismatch {
                expected: ISP_CHIP_ID_SN32F248B,
                actual: 0x0000_0240
            }
        ));
        assert!(
            !host_chip
                .isp_transport()
                .events()
                .contains(&MockIspEvent::Command(0x05))
        );
        assert_eq!(host_chip.isp_transport().reboot_count(), 0);

        let mut locked_sec = MockIspTransport::new_bootrom();
        locked_sec.locked_security_aa55 = true;
        let mut host_sec = SimulatedFirmwareHost::with_isp(locked_sec, None);
        let err = run_firmware_update(
            &mut host_sec,
            &image,
            &FirmwareUpdateOpts::default(),
            None,
            &mut |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(
            err,
            FirmwareError::SecurityLockedMp(ISP_SECURITY_LOCKED_MP)
        ));
        assert!(
            !host_sec
                .isp_transport()
                .events()
                .contains(&MockIspEvent::Command(0x05))
        );
        assert_eq!(host_sec.isp_transport().reboot_count(), 0);

        let mut erase_fail = MockIspTransport::new_bootrom();
        erase_fail.erase_nack = true;
        let mut host_erase = SimulatedFirmwareHost::with_isp(erase_fail, None);
        assert!(matches!(
            run_firmware_update(
                &mut host_erase,
                &image,
                &FirmwareUpdateOpts::default(),
                None,
                &mut |_, _, _| {},
            ),
            Err(FirmwareError::IspEraseFailed(_))
        ));
        assert_eq!(host_erase.isp_transport().reboot_count(), 0);
    }

    #[test]
    fn sr10_held_in_bootrom_withholds_0x07_on_chunk_or_checksum_fault_and_recovers_on_retry() {
        let image = synthetic_valid_64k_bin();
        let custom = customized_user_tables();

        // Mid-stream chunk failure -> HeldInBootRom (0x07 withheld!)
        let mut chunk_fail = MockIspTransport::new_bootrom();
        chunk_fail.fail_at_chunk = Some(300);
        let mut host_chunk = SimulatedFirmwareHost::with_isp(chunk_fail, None);
        let err = run_firmware_update(
            &mut host_chunk,
            &image,
            &FirmwareUpdateOpts::default(),
            None,
            &mut |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(
            err,
            FirmwareError::HeldInBootRom {
                expected_checksum: 0x7855,
                actual_checksum: None,
                ..
            }
        ));
        assert!(host_chunk.isp_transport().in_bootrom());
        assert_eq!(host_chunk.isp_transport().reboot_count(), 0);

        // SR-10 pre-0x07 completion checksum mismatch -> HeldInBootRom -> retry succeeds!
        let bdir = temp_test_dir("sr10-hold-retry");
        let mut bad_csum = MockIspTransport::new_runtime();
        bad_csum.corrupt_completion_checksum = true;
        let mut host_hold = SimulatedFirmwareHost::with_isp(bad_csum, Some(custom.clone()));

        let held_err = run_firmware_update(
            &mut host_hold,
            &image,
            &FirmwareUpdateOpts::default(),
            Some(&bdir),
            &mut |_, _, _| {},
        )
        .unwrap_err();
        let held_backup = match held_err {
            FirmwareError::HeldInBootRom {
                expected_checksum,
                actual_checksum,
                backup_dir,
                ..
            } => {
                assert_eq!(expected_checksum, 0x7855);
                assert_eq!(actual_checksum, Some(0x7855 ^ 0xFFFF));
                backup_dir
            }
            other => panic!("expected HeldInBootRom, got {other:?}"),
        };
        assert_eq!(held_backup.as_deref(), Some(bdir.as_path()));
        assert!(backup::is_complete_fw_backup_dir(&bdir));
        assert!(host_hold.isp_transport().in_bootrom());
        assert!(!host_hold.isp_transport().rebooted());
        assert_eq!(host_hold.isp_transport().reboot_count(), 0);

        // Clear fault and retry directly in BootROM, restoring the preserved pre-flash backup!
        host_hold.isp_transport_mut().corrupt_completion_checksum = false;
        host_hold.resume_in_bootrom();
        let retry_rep = run_firmware_update(
            &mut host_hold,
            &image,
            &FirmwareUpdateOpts {
                restore_from: held_backup,
                ..FirmwareUpdateOpts::default()
            },
            None,
            &mut |_, _, _| {},
        )
        .unwrap();
        assert_eq!(retry_rep.verified_version, Some(BcdVersion::V1_82));
        assert_eq!(retry_rep.restored_tables, TableId::ALL.to_vec());
        assert_eq!(host_hold.isp_transport().reboot_count(), 1);
        assert_eq!(host_hold.runtime_tables(), Some(&custom));

        // Post-0x07 re-enumeration timeout -> ReenumerationTimeout
        let mut timeout_isp = MockIspTransport::new_bootrom();
        timeout_isp.reenum_timeout = true;
        let mut host_timeout = SimulatedFirmwareHost::with_isp(timeout_isp, None);
        assert!(matches!(
            run_firmware_update(
                &mut host_timeout,
                &image,
                &FirmwareUpdateOpts::default(),
                None,
                &mut |_, _, _| {},
            ),
            Err(FirmwareError::ReenumerationTimeout { .. })
        ));
        let _ = fs::remove_dir_all(&bdir);
    }

    #[test]
    fn optional_local_c989_v1_82_exe_matches_verified_hardware_vectors() {
        let candidate = std::env::var_os("C989M_V182_EXE").map_or_else(
            || {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("..")
                    .join("..")
                    .join("..")
                    .join("C989_FW_Upgrade_V1.82.exe")
            },
            PathBuf::from,
        );
        if !candidate.is_file() {
            // Public CI clones do not carry vendor firmware blobs; skip cleanly.
            return;
        }

        let (insp, img) = inspect_firmware_file(&candidate, false).unwrap();
        assert!(
            insp.valid,
            "SR-7 errors on local V1.82.exe: {:?}",
            insp.errors
        );
        assert_eq!(insp.container_format, FirmwareContainerFormat::Pe32Exe);
        assert_eq!(
            insp.source_member.as_deref(),
            Some("Settings\\FWFiles\\SN32F240B_32.hex")
        );
        assert_eq!(insp.chip_name, "SN32F248B");
        assert_eq!(insp.image_size, FIRMWARE_IMAGE_SIZE);
        assert_eq!(insp.usb_vid, Some(VID_SONIX));
        assert_eq!(insp.usb_pid, Some(PID_C989M));
        assert_eq!(insp.bcd_version, Some(BcdVersion::V1_82));
        assert_eq!(insp.halfword_checksum16, 0x7855);
        assert_eq!(
            insp.sha256,
            "f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d"
        );
        assert_eq!(insp.initial_sp, 0x2000_1658);
        assert_eq!(insp.reset_handler, 0x0000_5B41);
        assert_eq!(insp.start_linear_address, Some(0x0000_00C1));
        assert!(
            insp.vectors_ok
                && insp.descriptor_ok
                && insp.enter_isp_magic_ok
                && insp.factory_tails_ok
                && insp.cs1_footer_ok
        );

        // Also run a full 10-stage offline ISP simulation with the genuine v1.82 image!
        let image = img.expect("valid v1.82 image");
        let custom = customized_user_tables();
        let (rep, post_tables) = simulate_firmware_update(
            DeviceMode::Runtime,
            &custom,
            &image,
            &FirmwareUpdateOpts::default(),
            None,
            &mut |_, _, _| {},
        )
        .unwrap();
        assert_eq!(rep.verified_version, Some(BcdVersion::V1_82));
        assert_eq!(rep.halfword_checksum16, 0x7855);
        assert_eq!(post_tables.as_ref(), Some(&custom));
    }
}
