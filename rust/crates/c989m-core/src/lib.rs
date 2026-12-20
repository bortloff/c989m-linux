//! Core library for the Cloud Nine C989M (ErgoFS) keyboard (`0c45:8006` runtime / `0c45:7040` Mask-ROM ISP).
//!
//! Provides the SONiX `SN32F248B` runtime (`04 18`/`04 05`) & Mask-ROM ISP wire protocols,
//! audited pure-Rust firmware container parsing (`PE32` `.rsrc` PKZIP, `I32HEX` `0x00` gap-fill,
//! raw `64 KiB` `.bin`) & `SR-7` validation, strict 5-table structural validation, 159-slot keymap
//! & 144-slot LED matrix definitions across all 114 physical keys, physical ergonomic geometry,
//! semantic diffing, `c989mctl`-compatible TOML/JSON profiles, atomic `fsync` backup/restore,
//! 6-color LED Hardware Tester, and read-only host diagnostics.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod backup;
pub mod codec;
pub mod diagnostics;
pub mod diff;
pub mod firmware;
pub mod keymap;
pub mod layout;
pub mod probe;
pub mod profile;
pub mod protocol;
pub mod validation;

use thiserror::Error;

pub use backup::{
    BackupError, RestoreReport, RestoreStatus, StagedBackup, TableRestoreOutcome,
    write_atomic_fw_backup,
};
pub use codec::{
    Brightness, CodecError, KeyBinding, KeySlot, LedSlot, LightMode, LightRecord, Rgb, Speed,
    WheelFunc, WheelSlot, WheelSlotIndex,
};
pub use diagnostics::{CheckStatus, DiagnosticCheck, HostDiagnostics, UsbPresence};
pub use diff::{DeviceDiff, TableDiff};
pub use firmware::{
    FACTORY_TABLE_TAIL_OFFSETS, FIRMWARE_IMAGE_SIZE, FIRMWARE_PAGE_SIZE, FIRMWARE_TOTAL_PAGES,
    FirmwareContainerFormat, FirmwareError, FirmwareInspection, FirmwarePhase, FirmwareUpdateOpts,
    FirmwareUpdateReport, ISP_BOOTROM_ACK, ISP_CHIP_ID_SN32F248B, ISP_FLASH_PAGE_COUNT,
    ISP_PAGE_PACING_MS, ISP_SECURITY_CS1_CMD, ISP_SECURITY_LOCKED_MP, IspTransport,
    MAX_ZIP_ENTRY_BYTES, MockIspTransport, OEM_ENTER_ISP_MAGIC, SONIX_CS1_FOOTER_LE,
    SharedFirmwareImage, SonixIspDevice, halfword_checksum16, inspect_firmware_bytes,
    inspect_firmware_file, validate_firmware_image,
};
pub use keymap::{KEYMAP_SLOTS, LED_SLOTS, MATRIX_COLS, SlotInfo};
pub use layout::{KeyCluster, LightingZone, PhysicalKey};
pub use probe::{PROBE_PALETTE, ProbeBatch, ProbeEntry, ProbeError, ProbeGroup};
pub use profile::{
    KeymapSpec, LayerBase, LayerSpec, LightingSpec, PerKeyBase, PerKeySpec, Profile, ProfileEntry,
    ProfileError, ProfileFormat, ProfileLibrary, ProfileMeta, ProfilePlan, SettingsSpec,
    TableChange, WheelSlotSpec,
};
pub use protocol::{
    ApplyOptions, BcdVersion, CONFIG_INTERFACE, DEVICE_INFO_CHUNKS, DEVICE_INFO_HEADER,
    DeviceInfoReport, DeviceMode, DeviceTables, DeviceTransport, HidLockGuard, HidapiTransport,
    MemoryDevice, MockHidTransport, OP_READ_DEVICE_INFO, PACKET_PACING_MS, PACKET_SIZE, PID_C989M,
    PID_C989M_ALT, PID_SONIX_BOOTROM, ProtocolError, SonixDevice, TABLES, TAIL_MAGIC, TableDevice,
    TableId, TableSpec, VID_SONIX, checksum16,
};
pub use validation::{ValidationError, ValidationResult};

/// Unified top-level error type across all `c989m-core` subsystems.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Wire protocol, transport, or device transaction failure.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    /// Firmware container ingestion, `SR-7` validation, or `SN32F248B` Mask-ROM ISP failure.
    #[error(transparent)]
    Firmware(#[from] FirmwareError),
    /// Strict table validation failure.
    #[error(transparent)]
    Validation(#[from] ValidationError),
    /// Keymap, lighting, RGB, or wheel codec error.
    #[error(transparent)]
    Codec(#[from] CodecError),
    /// Declarative profile parse, plan, export, or library error.
    #[error(transparent)]
    Profile(#[from] ProfileError),
    /// Backup discovery, validation, or restore error.
    #[error(transparent)]
    Backup(#[from] BackupError),
    /// LED Hardware Tester error.
    #[error(transparent)]
    Probe(#[from] ProbeError),
    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
