//! Core library for the Cloud Nine C989M (ErgoFS) keyboard (`0c45:8006`).
//!
//! Provides the SONiX HID Feature Report wire protocol, strict 5-table structural
//! validation, 159-slot keymap & 144-slot LED matrix definitions, physical ergonomic
//! geometry, semantic diffing, `c989mctl`-compatible TOML/JSON profiles, atomic
//! backup/restore, 6-color LED slot probing, and read-only host diagnostics.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod backup;
pub mod codec;
pub mod diagnostics;
pub mod diff;
pub mod keymap;
pub mod layout;
pub mod probe;
pub mod profile;
pub mod protocol;
pub mod validation;

use thiserror::Error;

pub use backup::{BackupError, RestoreReport, RestoreStatus, StagedBackup, TableRestoreOutcome};
pub use codec::{
    Brightness, CodecError, KeyBinding, KeySlot, LedSlot, LightMode, LightRecord, Rgb, Speed,
    WheelFunc, WheelSlot, WheelSlotIndex,
};
pub use diagnostics::{CheckStatus, DiagnosticCheck, HostDiagnostics};
pub use diff::{DeviceDiff, TableDiff};
pub use keymap::{KEYMAP_SLOTS, LED_SLOTS, MATRIX_COLS, SlotInfo, VerificationStatus};
pub use layout::{KeyCluster, LightingZone, PhysicalKey};
pub use probe::{PROBE_PALETTE, ProbeBatch, ProbeEntry, ProbeError, ProbeGroup};
pub use profile::{
    KeymapSpec, LayerBase, LayerSpec, LightingSpec, PerKeyBase, PerKeySpec, Profile, ProfileEntry,
    ProfileError, ProfileFormat, ProfileLibrary, ProfileMeta, ProfilePlan, SettingsSpec,
    TableChange, WheelSlotSpec,
};
pub use protocol::{
    ApplyOptions, CONFIG_INTERFACE, DeviceTables, DeviceTransport, HidapiTransport, MemoryDevice,
    MockHidTransport, PACKET_PACING_MS, PACKET_SIZE, PID_C989M, ProtocolError, SonixDevice, TABLES,
    TAIL_MAGIC, TableDevice, TableId, TableSpec, VID_SONIX, checksum16,
};
pub use validation::{ValidationError, ValidationResult};

/// Unified top-level error type across all `c989m-core` subsystems.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Wire protocol, transport, or device transaction failure.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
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
    /// LED matrix probe error.
    #[error(transparent)]
    Probe(#[from] ProbeError),
    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
