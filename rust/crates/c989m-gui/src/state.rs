//! UI state contract, navigation/layer enums, unidirectional [`UiAction`] vocabulary,
//! and central [`AppState`] reducer with bounded undo history and live diff caching.
//!
//! All views and custom hardware canvases read `&AppState` and return `Vec<UiAction>`;
//! every state mutation, undo snapshot, diff recomputation, and worker command dispatch
//! flows through [`AppState::reduce`] and [`AppState::apply_worker_event`].

use std::borrow::Cow;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use c989m_core::{
    BcdVersion, Brightness, DeviceDiff, DeviceInfoReport, DeviceTables, FIRMWARE_TOTAL_PAGES,
    FirmwareInspection, FirmwarePhase, FirmwareUpdateReport, HostDiagnostics, KEYMAP_SLOTS,
    KeyBinding, KeySlot, LED_SLOTS, LedSlot, LightMode, LightRecord, LightingZone, PID_C989M,
    ProbeBatch, ProbeGroup, ProfileEntry, ProfileFormat, ProfileLibrary, ProfileMeta,
    RestoreReport, Rgb, Speed, TableId, VID_SONIX, WheelFunc, WheelSlotIndex, backup, codec, diff,
    probe, profile,
};
#[cfg(test)]
use c989m_core::{
    FACTORY_TABLE_TAIL_OFFSETS, OEM_ENTER_ISP_MAGIC, SONIX_CS1_FOOTER_LE, SharedFirmwareImage,
    TAIL_MAGIC, firmware,
};
#[cfg(any(test, feature = "screenshot-driver"))]
use c989m_core::{FIRMWARE_IMAGE_SIZE, FirmwareContainerFormat};

use crate::worker::{DialogResult, WorkerCmd, WorkerEvent};

/// Compile-time embedded project MIT License (`LICENSE`).
#[allow(dead_code)]
pub const EMBEDDED_MIT_LICENSE: &str = include_str!("../../../../LICENSE");
/// Compile-time embedded bundled font notices (`Fira Sans` `SIL OFL-1.1` + `DejaVu Sans Mono`).
#[allow(dead_code)]
pub const EMBEDDED_FONT_LICENSES: &str = include_str!("../../../assets/fonts/LICENSES.txt");

/// Primary navigation rail tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavTab {
    /// Local profile library and at-a-glance overview.
    Profiles,
    /// Top & Fn layer keymap editor.
    Layout,
    /// Global lighting effects & per-key RGB painter.
    Lighting,
    /// 4-slot Smart Wheel dial configurator.
    Wheel,
    /// 6-color LED hardware tester & matrix probe.
    Probe,
    /// Device info, backup/restore, settings (`0x16`), and license.
    System,
}

impl NavTab {
    /// All 6 navigation tabs in rail order.
    pub const ALL: [Self; 6] = [
        Self::Profiles,
        Self::Layout,
        Self::Lighting,
        Self::Wheel,
        Self::Probe,
        Self::System,
    ];

    /// Human-readable label for tooltips and headers.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Profiles => "Profiles",
            Self::Layout => "Layout",
            Self::Lighting => "Lighting",
            Self::Wheel => "Smart Wheel",
            Self::Probe => "LED Tester",
            Self::System => "System",
        }
    }

    /// Deterministic lowercase slug used by `--screenshot-dir` capture mode.
    #[cfg(feature = "screenshot-driver")]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Profiles => "profiles",
            Self::Layout => "layout",
            Self::Lighting => "lighting",
            Self::Wheel => "wheel",
            Self::Probe => "probe",
            Self::System => "system",
        }
    }
}

/// Active keymap editing layer (`Top` `0x10` vs `Fn` `0x26`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyLayer {
    /// Top layer (`0x10`/`0x11`).
    Top,
    /// Fn layer (`0x26`/`0x27`).
    Fn,
}

impl KeyLayer {
    /// Display label for the top bar toggle.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Top => "Top Layer",
            Self::Fn => "Fn Layer",
        }
    }
}

/// Active hardware backend connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectionMode {
    /// Initial device discovery / read in progress.
    Connecting,
    /// Live Cloud Nine C989M (`0c45:8006` `if00`) connected via `hidraw`.
    Live,
    /// Cold-boot SONiX `SN32F248B` Mask-ROM ISP recovery mode (`0c45:7040` `if00`).
    BootRomRecovery,
    /// Offline Demo Mode backed by bundled `backups/*.bin` fixtures.
    Demo,
    /// Previously connected hardware disconnected or unavailable.
    Disconnected,
}

/// Live or Demo runtime firmware identity queried via `04 05` + USB `bcdDevice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareInfo {
    /// Runtime `04 05` BCD firmware version (e.g. `BcdVersion(0x0182)` -> `"1.82"`).
    pub bcd_version: BcdVersion,
    /// Optional USB descriptor `bcdDevice` cross-check.
    pub usb_bcd: Option<BcdVersion>,
    /// USB Vendor ID (`0x0C45`).
    pub vid: u16,
    /// USB Product ID (`0x8006`).
    pub pid: u16,
}

impl FirmwareInfo {
    /// Canonical retail C989M `v1.82` firmware metadata used in Demo Mode.
    pub const fn demo_v1_82() -> Self {
        Self {
            bcd_version: BcdVersion::V1_82,
            usb_bcd: Some(BcdVersion::V1_82),
            vid: VID_SONIX,
            pid: PID_C989M,
        }
    }

    /// Construct [`FirmwareInfo`] from a runtime [`DeviceInfoReport`].
    pub const fn from_report(report: DeviceInfoReport) -> Self {
        Self {
            bcd_version: report.bcd_version,
            usb_bcd: report.usb_bcd_device,
            vid: report.vid,
            pid: report.pid,
        }
    }
}

/// Pre-flight inspected firmware container staged in `System -> Firmware Update & Recovery`.
///
/// The `64 KiB` binary image itself stays owned exclusively by the background worker thread
/// (`zero` shared binary memory across UI and worker threads).
#[derive(Debug, Clone)]
pub struct StagedFirmwarePackage {
    /// Path to the user-selected `.exe`, `.hex`, or `.bin` firmware container.
    pub path: PathBuf,
    /// Offline `SR-7` structural and authenticity inspection report.
    pub inspection: FirmwareInspection,
    /// `true` iff `inspection.valid == true` and the worker staged the `64 KiB` payload.
    pub image_ready: bool,
}

/// Lifecycle state of the dedicated non-skippable Firmware Flash Confirmation & Progress Modal.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum FirmwareFlashState {
    /// Firmware Flash Modal is closed.
    Idle,
    /// Pre-start confirmation state (never bypassed by `skip_apply_confirm`).
    Confirming,
    /// Active locked 10-stage ISP programming state (`SR-11`).
    Running {
        /// Current 6-step milestone phase.
        phase: FirmwarePhase,
        /// Completed `64 B` page count (`0..=1,024`).
        page: usize,
        /// Total `64 B` pages (`1,024`).
        total_pages: usize,
        /// Pre-flash 5-table backup directory, if written/selected.
        backup_dir: Option<PathBuf>,
        /// Timestamp when the flash transaction started.
        started_at: Instant,
    },
    /// `SR-10` pre-`0x07` hold state keeping MCU live in Mask-ROM ISP mode for immediate retry.
    HeldInBootRom {
        /// Expected 16-bit LE halfword checksum.
        expected_checksum: u16,
        /// Actual Mask-ROM checksum, if readable.
        actual_checksum: Option<u16>,
        /// Human-readable reason `0x07` reboot was withheld.
        detail: String,
        /// Preserved pre-flash backup directory, if any.
        backup_dir: Option<PathBuf>,
    },
    /// Completed firmware update or BootROM recovery summary.
    Completed(FirmwareUpdateReport),
}

#[allow(dead_code)]
impl FirmwareFlashState {
    /// Returns `true` whenever the Firmware Flash Modal should be rendered.
    pub const fn is_modal_open(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// Returns `true` while an active ISP flash transaction is running (`SR-11` lock active).
    pub const fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

/// Active background HID task progress shown in the top progress strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusyProgress {
    /// Human-readable operation description (e.g., `"Flashing lighting..."`).
    pub label: String,
    /// Completed step count.
    pub step: usize,
    /// Total step count.
    pub total: usize,
}

/// Severity tone for transient toast notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastTone {
    /// Informational cyan toast.
    Info,
    /// Success green toast.
    Success,
    /// Warning amber toast.
    Warning,
    /// Error red toast.
    Error,
}

impl ToastTone {
    /// Auto-dismiss lifetime for toasts of this severity.
    pub const fn lifetime(self) -> Duration {
        match self {
            Self::Info | Self::Success => Duration::from_secs(5),
            Self::Warning | Self::Error => Duration::from_secs(8),
        }
    }
}

/// Transient toast notification displayed above the main viewport.
#[derive(Debug, Clone)]
pub struct Toast {
    /// Severity tone.
    pub tone: ToastTone,
    /// Short heading.
    pub title: String,
    /// Optional detail body.
    pub detail: Option<String>,
    /// Creation timestamp for auto-dismissal.
    pub created_at: Instant,
}

/// Key assignment palette category in the Layout view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyPaletteTab {
    /// Standard HID keyboard keys, F1–F24, modifiers, and numpad.
    Standard,
    /// Mouse button bindings (`mouse:left`..`mouse:forward`).
    Mouse,
    /// Consumer Control / media keys and custom 16-bit hex codes.
    Media,
}

/// Side effects requested by [`AppState::reduce`] and executed by the app shell (`app.rs`).
#[derive(Debug, Clone)]
pub enum AppEffect {
    /// Send a command to the serialized background HID worker.
    Worker(WorkerCmd),
    /// Open the non-blocking native profile import file picker.
    OpenImportProfileDialog,
    /// Open the non-blocking native profile export save dialog.
    OpenExportProfileDialog {
        /// Requested output format.
        format: ProfileFormat,
        /// Suggested default filename stem.
        default_name: String,
    },
    /// Open the non-blocking native folder picker for 5-table backup.
    OpenBackupDirDialog,
    /// Open the non-blocking native folder picker for backup restore.
    OpenRestoreSourceDialog,
    /// Open the non-blocking native `.exe` / `.hex` / `.bin` firmware file picker.
    OpenFirmwareFileDialog,
    /// Open the non-blocking native folder picker for post-BootROM-recovery backup restore.
    OpenFirmwareRestoreDirDialog,
    /// Copy text to the system clipboard via `egui::Context::copy_text`.
    CopyToClipboard(String),
}

/// Unidirectional UI actions emitted by views and hardware widgets.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum UiAction {
    /// Switch active navigation tab.
    SelectTab(NavTab),
    /// Switch active keymap layer (`Top` vs `Fn`).
    SelectLayer(KeyLayer),
    /// Switch key palette category inside the Layout view.
    SelectKeyPaletteTab(KeyPaletteTab),
    /// Toggle modifier chord bitmask in the Layout view.
    SetChordMods(u8),
    /// Open the Review & Apply diff modal.
    OpenApplyModal,
    /// Close the Review & Apply modal.
    CloseApplyModal,
    /// Open the Native Linux Setup Checklist modal.
    OpenSetupModal,
    /// Close the Setup Checklist modal.
    CloseSetupModal,
    /// Dismiss a toast by index.
    DismissToast(usize),
    /// Select or clear the active keymap slot on the keyboard canvas.
    SelectKeySlot(Option<KeySlot>),
    /// Select one of the 4 Smart Wheel slots (`1..=4`).
    SelectWheelSlot(WheelSlotIndex),
    /// Update the active brush color used by the Color Picker and LED painter.
    SetBrushColor(Rgb),
    /// Push a single undo snapshot at the start of a drag-paint stroke.
    BeginPaintStroke,
    /// Paint a single per-key LED slot in `working.lighting` (no undo push).
    PaintKeyLed {
        /// Target LED slot.
        slot: LedSlot,
        /// Target RGB color (`Rgb::OFF` to erase).
        color: Rgb,
    },
    /// Paint all LEDs belonging to a [`LightingZone`] preset.
    PaintLightingZone {
        /// Target lighting zone.
        zone: LightingZone,
        /// Fill color.
        color: Rgb,
    },
    /// Invert on/off per-key LEDs (lit keys turn off, off keys take `brush_rgb`).
    InvertLightingZone,
    /// Turn off all 144 per-key LEDs.
    ClearAllPerKeyLeds,
    /// Assign a [`KeyBinding`] to a slot in the given layer.
    SetKeyBinding {
        /// Target layer.
        layer: KeyLayer,
        /// Target keymap slot.
        slot: KeySlot,
        /// New binding.
        binding: KeyBinding,
    },
    /// Reset all 159 slots in `layer` to firmware default (`00000000`) in staged `working` tables.
    ResetLayerToDefaults(KeyLayer),
    /// Select active onboard lighting mode (`0x01..=0x13` or `0x80`).
    SelectLightMode(LightMode),
    /// Update primary color of the active lighting mode.
    SetLightingColor(Rgb),
    /// Toggle full-spectrum / rainbow flag of the active lighting mode.
    SetLightingRainbow(bool),
    /// Update brightness (`0..=6`) of the active lighting mode.
    SetLightingBrightness(Brightness),
    /// Update animation speed (`0..=9`) of the active lighting mode.
    SetLightingSpeed(Speed),
    /// Update the function assigned to a Smart Wheel slot.
    SetWheelFunc {
        /// Target wheel slot.
        slot: WheelSlotIndex,
        /// New dial function.
        func: WheelFunc,
    },
    /// Update the ring LED color assigned to a Smart Wheel slot.
    SetWheelColor {
        /// Target wheel slot.
        slot: WheelSlotIndex,
        /// New RGB color.
        color: Rgb,
    },
    /// Pop the most recent undo snapshot (`Ctrl+Z`).
    Undo,
    /// Discard all staged edits and revert `working` back to `snapshot`.
    DiscardChanges,
    /// Toggle post-write read-back verification in the Apply modal.
    SetVerifyReadback(bool),
    /// Toggle bypassing the Review & Apply confirmation modal on top-bar Apply click.
    SetSkipApplyConfirm(bool),
    /// Rescan local profiles under `~/.config/c989m/profiles/`.
    RefreshProfiles,
    /// Load a saved profile into staged `working` tables (does not auto-flash!).
    LoadProfileFile(PathBuf),
    /// Save the current staged workspace as a new local profile.
    NewProfile {
        /// Profile display name.
        name: String,
        /// Optional description.
        description: String,
    },
    /// Overwrite an existing saved profile in the library with the current staged workspace.
    UpdateProfile(PathBuf),
    /// Duplicate an existing saved profile.
    DuplicateProfile {
        /// Source profile path.
        source: PathBuf,
        /// New profile name.
        new_name: String,
    },
    /// Rename an existing saved profile.
    RenameProfile {
        /// Source profile path.
        source: PathBuf,
        /// New profile name.
        new_name: String,
    },
    /// Delete a saved profile file.
    DeleteProfile(PathBuf),
    /// Open a non-blocking native file dialog to import a `.toml`/`.json` profile.
    RequestImportProfile,
    /// Open a non-blocking native save dialog to export the current workspace.
    RequestExportProfile(ProfileFormat),
    /// Attempt to connect to live C989M hardware over `hidraw`.
    ConnectLive,
    /// Switch to offline Demo Mode.
    SwitchToDemo,
    /// Re-read all 5 tables from the active device.
    RefreshDevice,
    /// Flash only changed tables from `working` vs `snapshot` to the active device.
    ApplyStagedChanges {
        /// Whether to verify read-back after commit.
        verify_readback: bool,
    },
    /// Open a non-blocking folder picker to dump all 5 `.bin` backups.
    RequestBackupAll,
    /// Open a non-blocking file/folder picker to preview & restore `.bin` backups.
    RequestRestoreBackup,
    /// Clear the pending restore preview modal/card.
    CancelRestorePreview,
    /// Toggle force-write-unchanged on the restore preview.
    SetRestoreForceAll(bool),
    /// Execute a validated backup restore via the HID worker.
    ConfirmRestoreBackup {
        /// Backup directory or single `.bin` file.
        source: PathBuf,
        /// Whether to write unchanged tables too.
        force_all: bool,
        /// Whether to verify read-back.
        verify_readback: bool,
    },
    /// Select an LED Tester slot group.
    SelectProbeGroup(ProbeGroup),
    /// Select a 0-based batch index within the active LED Tester group.
    SelectProbeBatch(usize),
    /// Adjust LED Tester brightness (`1..=6`).
    SetProbeBrightness(Brightness),
    /// Flash the selected 6-color LED test batch (auto-backing up `0x12` first).
    LightProbeBatch,
    /// Restore original lighting from the recovery backup.
    RestoreProbeLighting,
    /// Re-run read-only Linux USB / `udev` / `HID-BPF` diagnostics.
    RunDiagnostics,
    /// Open a non-blocking native file picker to select a `.exe`, `.hex`, or `.bin` firmware package.
    RequestSelectFirmwareFile,
    /// Clear the currently staged firmware package in the System view.
    ClearStagedFirmware,
    /// Toggle automatic 5-table preservation (`true` = preserve & restore, `false` = `--factory-defaults`).
    SetFirmwarePreserveConfig(bool),
    /// Open a non-blocking folder picker to choose a backup folder for `0c45:7040` BootROM recovery.
    RequestSelectFirmwareRestoreDir,
    /// Clear the optional post-recovery backup folder selection.
    ClearFirmwareRestoreDir,
    /// Open the non-skippable Firmware Flash Confirmation Modal.
    OpenFirmwareModal,
    /// Close the Firmware Flash Modal (ignored while `FirmwareFlashState::Running`).
    CloseFirmwareModal,
    /// Confirm and start the 10-stage firmware update or BootROM recovery transaction.
    ConfirmStartFirmwareUpdate,
    /// Retry programming directly in Mask-ROM ISP mode from `FirmwareFlashState::HeldInBootRom`.
    RetryFirmwareInBootRom,
    /// Show or hide the embedded MIT & Font Licenses modal in `System -> About`.
    SetShowLicenseModal(bool),
    /// Copy text to the system clipboard and display a confirmation toast.
    CopyText(String),
}

/// Maximum number of undo steps retained in memory.
pub const MAX_UNDO_STEPS: usize = 32;

const MAX_VISIBLE_TOASTS: usize = 5;
const COLOR_DRAG_COALESCE_WINDOW: Duration = Duration::from_millis(350);
static PREFS_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Persisted GUI preferences stored at `${XDG_CONFIG_HOME:-~/.config}/c989m/gui.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuiPrefs {
    /// Bypass the Review & Apply confirmation modal when clicking Apply in the top bar.
    pub skip_apply_confirm: bool,
    /// Re-read modified tables after flashing to verify byte-for-byte integrity.
    pub verify_readback: bool,
}

impl Default for GuiPrefs {
    fn default() -> Self {
        Self {
            skip_apply_confirm: false,
            verify_readback: true,
        }
    }
}

impl GuiPrefs {
    /// Serialize preferences as clean, human-readable TOML.
    pub fn to_toml(self) -> String {
        format!(
            "# Cloud Nine C989M GUI preferences\nskip_apply_confirm = {}\nverify_readback = {}\n",
            self.skip_apply_confirm, self.verify_readback
        )
    }

    /// Parse key-value TOML preferences, falling back to defaults for omitted or invalid entries.
    pub fn parse_toml(text: &str) -> Self {
        let mut prefs = Self::default();
        for raw_line in text.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim();
            let val = raw_val.trim();
            let parsed_bool = match val {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            if let Some(flag) = parsed_bool {
                match key {
                    "skip_apply_confirm" => prefs.skip_apply_confirm = flag,
                    "verify_readback" => prefs.verify_readback = flag,
                    _ => {}
                }
            }
        }
        prefs
    }

    /// Load preferences from `path`, returning [`Self::default()`] if the file does not exist or cannot be read.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path).map_or_else(|_| Self::default(), |text| Self::parse_toml(&text))
    }

    /// Atomically persist preferences to `path` using a sibling temporary file and atomic rename.
    pub fn save_atomic(self, path: &Path) -> std::io::Result<()> {
        atomic_write_prefs(path, self.to_toml().as_bytes())
    }
}

/// Resolve `${XDG_CONFIG_HOME:-~/.config}/c989m/gui.toml` without external crate dependencies.
pub fn default_prefs_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return Some(path.join("c989m").join("gui.toml"));
        }
    }
    let home = std::env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("c989m")
            .join("gui.toml"),
    )
}

fn atomic_write_prefs(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("gui.toml");
    let pid = std::process::id();

    let (tmp_path, mut tmp_file) = loop {
        let seq = PREFS_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.{pid}.{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    };

    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(data)?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    drop(tmp_file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContinuousEditKind {
    LightingColor,
    WheelColor(WheelSlotIndex),
}

/// Authoritative UI-thread application state.
pub struct AppState {
    /// Active connection state (`Connecting`, `Live`, `Demo`, `Disconnected`).
    pub connection: ConnectionMode,
    /// Optional status detail (e.g. `/dev/hidraw0` or fallback reason).
    pub connection_detail: Option<String>,
    /// `true` when startup fell back to Demo Mode due to a live-connect error.
    pub live_fallback_error: bool,
    /// Last-read authoritative snapshot of all 5 tables on the keyboard / demo device.
    pub snapshot: DeviceTables,
    /// In-memory staged tables edited directly by UI controls.
    pub working: DeviceTables,
    /// Cached diff between `snapshot` and `working` (recomputed only on mutation).
    pub cached_diff: DeviceDiff,
    /// Discrete undo history stack (capped at [`MAX_UNDO_STEPS`]).
    pub undo_stack: Vec<DeviceTables>,
    /// Active navigation rail view.
    pub active_tab: NavTab,
    /// Active keymap editing layer (`Top` vs `Fn`).
    pub active_layer: KeyLayer,
    /// Currently selected keymap slot on the keyboard canvas.
    pub selected_key_slot: Option<KeySlot>,
    /// Currently selected Smart Wheel slot (`1..=4`).
    pub selected_wheel_slot: WheelSlotIndex,
    /// Active brush color shared by Lighting and Smart Wheel color picker.
    pub brush_rgb: Rgb,
    /// Active background worker progress, if any.
    pub busy: Option<BusyProgress>,
    /// Whether the Review & Apply modal is open.
    pub show_apply_modal: bool,
    /// Whether the Native Linux Setup Checklist modal is open.
    pub show_setup_modal: bool,
    /// Active toast notifications.
    pub toasts: Vec<Toast>,
    /// Latest read-only host diagnostics snapshot.
    pub diagnostics: Option<HostDiagnostics>,
    /// Cached local profile entries from `~/.config/c989m/profiles/`.
    pub profiles: Vec<ProfileEntry>,
    /// Path of the most recently loaded local profile, if any.
    pub active_profile_path: Option<PathBuf>,
    /// Selected LED Tester slot group.
    pub probe_group: ProbeGroup,
    /// Cached LED Tester batches for `cached_probe_group` (avoids per-frame batch rebuilds).
    cached_probe_group: ProbeGroup,
    cached_probe_batches: Vec<ProbeBatch>,
    /// Selected 0-based batch index within `probe_group`.
    pub probe_batch_index: usize,
    /// Brightness used when lighting an LED Tester batch (`1..=6`).
    pub probe_brightness: Brightness,
    /// Path to an active recovery backup if a test batch was lit.
    pub probe_active_backup: Option<PathBuf>,
    /// Connection mode (`Live` or `Demo`) that owns `probe_active_backup`.
    pub probe_backup_mode: Option<ConnectionMode>,
    /// Saved `(connection, connection_detail)` prior to a `Connecting` attempt so failure restores UI/worker sync.
    prev_connection: Option<(ConnectionMode, Option<String>)>,
    /// Whether post-write read-back verification is enabled.
    pub verify_readback: bool,
    /// Whether clicking the top-bar Apply CTA flashes directly without opening the Review & Apply modal.
    pub skip_apply_confirm: bool,
    /// Staged restore preview awaiting user confirmation.
    pub pending_restore_preview: Option<RestoreReport>,
    /// Force-write unchanged tables flag for pending restore.
    pub pending_restore_force_all: bool,
    /// Selected key assignment palette tab in the Layout view.
    pub key_palette_tab: KeyPaletteTab,
    /// Active modifier chord bitmask in the Layout view.
    pub chord_mods: u8,
    /// Live or Demo firmware identity (`Some(v1.82)` in `Live`/`Demo`, `None` in `BootRomRecovery`).
    pub firmware_info: Option<FirmwareInfo>,
    /// Pre-flight inspected firmware package staged for update or recovery.
    pub staged_firmware: Option<StagedFirmwarePackage>,
    /// Preserve & restore all 5 user tables across runtime firmware updates (default `true`).
    pub firmware_preserve_config: bool,
    /// Optional backup folder to restore after cold-boot `0c45:7040` BootROM recovery.
    pub firmware_restore_dir: Option<PathBuf>,
    /// Lifecycle state of the dedicated Firmware Flash Confirmation & Progress Modal.
    pub firmware_flash: FirmwareFlashState,
    /// Whether the embedded MIT & Font Licenses viewer modal is open.
    pub show_license_modal: bool,
    /// Optional profile library root override (used by headless unit tests).
    profile_library_override: Option<PathBuf>,
    /// Optional firmware backups root override (used by headless unit tests).
    fw_backups_root_override: Option<PathBuf>,
    /// Optional path for persisted GUI preferences (`None` disables disk writes, e.g. screenshot mode / tests).
    prefs_path: Option<PathBuf>,
    /// Coalescing tracker for continuous HSV color wheel drags.
    last_continuous_edit: Option<(ContinuousEditKind, Instant)>,
}

impl AppState {
    /// Construct initial state preloaded with bundled demo baseline tables.
    pub fn new_demo() -> Self {
        let snapshot = DeviceTables::demo_baseline();
        let working = snapshot.clone();
        let cached_diff = diff::diff_device(&snapshot, &working);
        let brush_rgb = codec::read_active_lighting(working.lighting())
            .ok()
            .filter(|rec| rec.color != Rgb::OFF)
            .map_or(Rgb::new(0x22, 0xD3, 0xEE), |rec| rec.color);

        let demo_probe_backup = probe::demo_backup_path();
        let probe_active_backup = demo_probe_backup.is_file().then_some(demo_probe_backup);
        let probe_backup_mode = probe_active_backup.as_ref().map(|_| ConnectionMode::Demo);

        Self {
            connection: ConnectionMode::Demo,
            connection_detail: Some("Offline Demo Mode".to_owned()),
            live_fallback_error: false,
            snapshot,
            working,
            cached_diff,
            undo_stack: Vec::new(),
            active_tab: NavTab::Layout,
            active_layer: KeyLayer::Top,
            selected_key_slot: KeySlot::new(17).ok(),
            selected_wheel_slot: WheelSlotIndex::default(),
            brush_rgb,
            busy: None,
            show_apply_modal: false,
            show_setup_modal: false,
            toasts: Vec::new(),
            diagnostics: None,
            profiles: Vec::new(),
            active_profile_path: None,
            probe_group: ProbeGroup::Numpad,
            cached_probe_group: ProbeGroup::Numpad,
            cached_probe_batches: probe::build_probe_batches(ProbeGroup::Numpad, 6)
                .unwrap_or_default(),
            probe_batch_index: 0,
            probe_brightness: Brightness::clamped(5),
            probe_active_backup,
            probe_backup_mode,
            prev_connection: None,
            verify_readback: GuiPrefs::default().verify_readback,
            skip_apply_confirm: GuiPrefs::default().skip_apply_confirm,
            pending_restore_preview: None,
            pending_restore_force_all: false,
            key_palette_tab: KeyPaletteTab::Standard,
            chord_mods: 0,
            firmware_info: Some(FirmwareInfo::demo_v1_82()),
            staged_firmware: None,
            firmware_preserve_config: true,
            firmware_restore_dir: None,
            firmware_flash: FirmwareFlashState::Idle,
            show_license_modal: false,
            profile_library_override: None,
            fw_backups_root_override: None,
            prefs_path: None,
            last_continuous_edit: None,
        }
    }

    /// Construct initial startup state while connecting to live hardware in the background.
    pub fn new_connecting() -> Self {
        let mut state = Self::new_demo();
        state.connection = ConnectionMode::Connecting;
        state.connection_detail = Some("Discovering C989M (0c45:8006)...".to_owned());
        state.firmware_info = None;
        state.probe_active_backup = None;
        state.probe_backup_mode = None;
        state.prev_connection = None;
        state.busy = Some(BusyProgress {
            label: "Connecting to Cloud Nine C989M...".to_owned(),
            step: 0,
            total: 40,
        });
        state
    }

    /// Return the canonical stock factory `fn_0x26` keymap table (`640` bytes).
    pub fn factory_fn_table() -> [u8; 640] {
        *DeviceTables::demo_baseline().fn_layer()
    }

    /// Return the canonical stock factory `fn_0x26` binding for `slot`.
    pub fn factory_fn_binding(slot: KeySlot) -> KeyBinding {
        codec::read_key_binding(DeviceTables::demo_baseline().fn_layer(), slot)
    }

    /// Resolve the isolated probe recovery backup path for `mode`.
    pub fn probe_backup_path_for(mode: ConnectionMode) -> Option<PathBuf> {
        match mode {
            ConnectionMode::Live => Some(probe::default_backup_path()),
            ConnectionMode::Demo => Some(probe::demo_backup_path()),
            ConnectionMode::Connecting
            | ConnectionMode::BootRomRecovery
            | ConnectionMode::Disconnected => None,
        }
    }

    /// Returns `true` when connected to an active runtime Live or Demo backend.
    pub const fn is_connected(&self) -> bool {
        matches!(self.connection, ConnectionMode::Live | ConnectionMode::Demo)
    }

    /// Returns `true` while an active firmware ISP flash transaction is running (`SR-11`).
    pub const fn is_firmware_running(&self) -> bool {
        self.firmware_flash.is_running()
    }

    fn preserve_staged_edits_to_undo(&mut self, reason: &str) {
        if self.cached_diff.has_changes() {
            self.push_undo();
            self.push_toast(
                ToastTone::Info,
                "Previous staged edits saved to Undo",
                Some(format!("{reason} — press Ctrl+Z to restore staged edits.")),
            );
        }
    }

    /// Handle a window close request (`SR-11`): returns `true` when window close MUST be cancelled
    /// (`ViewportCommand::CancelClose`) because a firmware flash transaction is running.
    pub fn handle_close_request(&mut self) -> bool {
        const LOCKED_TITLE: &str = "Firmware update in progress";
        if !self.is_firmware_running() {
            return false;
        }
        if self.toasts.last().is_none_or(|t| t.title != LOCKED_TITLE) {
            self.push_toast(
                ToastTone::Warning,
                LOCKED_TITLE,
                Some(
                    "Do not close the window or unplug the keyboard until flash programming completes."
                        .to_owned(),
                ),
            );
        }
        true
    }

    const fn is_blocked_while_firmware_running(action: &UiAction) -> bool {
        match action {
            UiAction::DismissToast(_) | UiAction::CopyText(_) => false,
            UiAction::SelectTab(_)
            | UiAction::SelectLayer(_)
            | UiAction::SelectKeyPaletteTab(_)
            | UiAction::SetChordMods(_)
            | UiAction::OpenApplyModal
            | UiAction::CloseApplyModal
            | UiAction::OpenSetupModal
            | UiAction::CloseSetupModal
            | UiAction::SelectKeySlot(_)
            | UiAction::SelectWheelSlot(_)
            | UiAction::SetBrushColor(_)
            | UiAction::BeginPaintStroke
            | UiAction::PaintKeyLed { .. }
            | UiAction::PaintLightingZone { .. }
            | UiAction::InvertLightingZone
            | UiAction::ClearAllPerKeyLeds
            | UiAction::SetKeyBinding { .. }
            | UiAction::ResetLayerToDefaults(_)
            | UiAction::SelectLightMode(_)
            | UiAction::SetLightingColor(_)
            | UiAction::SetLightingRainbow(_)
            | UiAction::SetLightingBrightness(_)
            | UiAction::SetLightingSpeed(_)
            | UiAction::SetWheelFunc { .. }
            | UiAction::SetWheelColor { .. }
            | UiAction::Undo
            | UiAction::DiscardChanges
            | UiAction::SetVerifyReadback(_)
            | UiAction::SetSkipApplyConfirm(_)
            | UiAction::RefreshProfiles
            | UiAction::LoadProfileFile(_)
            | UiAction::NewProfile { .. }
            | UiAction::UpdateProfile(_)
            | UiAction::DuplicateProfile { .. }
            | UiAction::RenameProfile { .. }
            | UiAction::DeleteProfile(_)
            | UiAction::RequestImportProfile
            | UiAction::RequestExportProfile(_)
            | UiAction::ConnectLive
            | UiAction::SwitchToDemo
            | UiAction::RefreshDevice
            | UiAction::ApplyStagedChanges { .. }
            | UiAction::RequestBackupAll
            | UiAction::RequestRestoreBackup
            | UiAction::CancelRestorePreview
            | UiAction::SetRestoreForceAll(_)
            | UiAction::ConfirmRestoreBackup { .. }
            | UiAction::SelectProbeGroup(_)
            | UiAction::SelectProbeBatch(_)
            | UiAction::SetProbeBrightness(_)
            | UiAction::LightProbeBatch
            | UiAction::RestoreProbeLighting
            | UiAction::RunDiagnostics
            | UiAction::RequestSelectFirmwareFile
            | UiAction::ClearStagedFirmware
            | UiAction::SetFirmwarePreserveConfig(_)
            | UiAction::RequestSelectFirmwareRestoreDir
            | UiAction::ClearFirmwareRestoreDir
            | UiAction::OpenFirmwareModal
            | UiAction::CloseFirmwareModal
            | UiAction::ConfirmStartFirmwareUpdate
            | UiAction::RetryFirmwareInBootRom
            | UiAction::SetShowLicenseModal(_) => true,
        }
    }

    const fn is_blocked_while_busy(action: &UiAction) -> bool {
        match action {
            UiAction::CloseApplyModal
            | UiAction::BeginPaintStroke
            | UiAction::PaintKeyLed { .. }
            | UiAction::PaintLightingZone { .. }
            | UiAction::InvertLightingZone
            | UiAction::ClearAllPerKeyLeds
            | UiAction::SetKeyBinding { .. }
            | UiAction::ResetLayerToDefaults(_)
            | UiAction::SelectLightMode(_)
            | UiAction::SetLightingColor(_)
            | UiAction::SetLightingRainbow(_)
            | UiAction::SetLightingBrightness(_)
            | UiAction::SetLightingSpeed(_)
            | UiAction::SetWheelFunc { .. }
            | UiAction::SetWheelColor { .. }
            | UiAction::Undo
            | UiAction::DiscardChanges
            | UiAction::SetVerifyReadback(_)
            | UiAction::SetSkipApplyConfirm(_)
            | UiAction::LoadProfileFile(_)
            | UiAction::NewProfile { .. }
            | UiAction::UpdateProfile(_)
            | UiAction::DuplicateProfile { .. }
            | UiAction::RenameProfile { .. }
            | UiAction::DeleteProfile(_)
            | UiAction::RequestImportProfile
            | UiAction::SetRestoreForceAll(_)
            | UiAction::RequestSelectFirmwareFile
            | UiAction::ClearStagedFirmware
            | UiAction::SetFirmwarePreserveConfig(_)
            | UiAction::RequestSelectFirmwareRestoreDir
            | UiAction::ClearFirmwareRestoreDir
            | UiAction::OpenFirmwareModal
            | UiAction::ConfirmStartFirmwareUpdate
            | UiAction::RetryFirmwareInBootRom => true,
            UiAction::SelectTab(_)
            | UiAction::SelectLayer(_)
            | UiAction::SelectKeyPaletteTab(_)
            | UiAction::SetChordMods(_)
            | UiAction::OpenApplyModal
            | UiAction::OpenSetupModal
            | UiAction::CloseSetupModal
            | UiAction::DismissToast(_)
            | UiAction::SelectKeySlot(_)
            | UiAction::SelectWheelSlot(_)
            | UiAction::SetBrushColor(_)
            | UiAction::RefreshProfiles
            | UiAction::RequestExportProfile(_)
            | UiAction::ConnectLive
            | UiAction::SwitchToDemo
            | UiAction::RefreshDevice
            | UiAction::ApplyStagedChanges { .. }
            | UiAction::RequestBackupAll
            | UiAction::RequestRestoreBackup
            | UiAction::CancelRestorePreview
            | UiAction::ConfirmRestoreBackup { .. }
            | UiAction::SelectProbeGroup(_)
            | UiAction::SelectProbeBatch(_)
            | UiAction::SetProbeBrightness(_)
            | UiAction::LightProbeBatch
            | UiAction::RestoreProbeLighting
            | UiAction::RunDiagnostics
            | UiAction::CloseFirmwareModal
            | UiAction::SetShowLicenseModal(_)
            | UiAction::CopyText(_) => false,
        }
    }

    /// Bind and load persisted GUI preferences from `path` (gracefully falling back to defaults if absent).
    pub fn load_prefs_from(&mut self, path: PathBuf) {
        let prefs = GuiPrefs::load(&path);
        self.skip_apply_confirm = prefs.skip_apply_confirm;
        self.verify_readback = prefs.verify_readback;
        self.prefs_path = Some(path);
    }

    fn save_prefs_best_effort(&mut self) {
        let Some(path) = self.prefs_path.as_deref() else {
            return;
        };
        let prefs = GuiPrefs {
            skip_apply_confirm: self.skip_apply_confirm,
            verify_readback: self.verify_readback,
        };
        if let Err(err) = prefs.save_atomic(path) {
            self.push_toast(
                ToastTone::Warning,
                "Failed to save preferences",
                Some(err.to_string()),
            );
        }
    }

    /// Override the profile library directory (for isolated headless unit tests).
    #[cfg(test)]
    pub fn with_profile_library_dir(mut self, root: PathBuf) -> Self {
        self.profile_library_override = Some(root);
        self
    }

    /// Bind and load persisted preferences from a custom file path (for isolated unit tests).
    #[cfg(test)]
    pub fn with_prefs_path(mut self, path: PathBuf) -> Self {
        self.load_prefs_from(path);
        self
    }

    /// Override the firmware backups root directory (for isolated headless BootROM recovery tests).
    #[cfg(test)]
    pub fn with_fw_backups_root(mut self, root: PathBuf) -> Self {
        self.fw_backups_root_override = Some(root);
        self
    }

    fn latest_fw_backup_dir(&self) -> Option<PathBuf> {
        self.fw_backups_root_override.as_deref().map_or_else(
            backup::latest_fw_backup_dir,
            backup::latest_fw_backup_dir_in,
        )
    }

    /// Recompute `cached_diff` from `snapshot` vs `working`.
    pub fn recompute_diff(&mut self) {
        self.cached_diff = diff::diff_device(&self.snapshot, &self.working);
    }

    /// Push the current `working` buffer onto the bounded undo stack.
    pub fn push_undo(&mut self) {
        self.last_continuous_edit = None;
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.working.clone());
    }

    fn push_undo_continuous(&mut self, kind: ContinuousEditKind) {
        let now = Instant::now();
        let should_coalesce = self
            .last_continuous_edit
            .is_some_and(|(prev_kind, prev_at)| {
                prev_kind == kind
                    && now.saturating_duration_since(prev_at) <= COLOR_DRAG_COALESCE_WINDOW
            });
        if !should_coalesce {
            if self.undo_stack.len() >= MAX_UNDO_STEPS {
                self.undo_stack.remove(0);
            }
            self.undo_stack.push(self.working.clone());
        }
        self.last_continuous_edit = Some((kind, now));
    }

    /// Returns `true` if at least one undo step is available.
    pub const fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Returns `true` while a background HID transfer or active firmware flash is running.
    pub const fn is_busy(&self) -> bool {
        self.busy.is_some() || self.firmware_flash.is_running()
    }

    /// Return the decoded active lighting record from `working.lighting()`.
    pub fn active_light_record(&self) -> LightRecord {
        codec::read_active_lighting(self.working.lighting()).unwrap_or_default()
    }

    /// Borrow the active layer's 640-byte working keymap table.
    pub const fn active_layer_table(&self) -> &[u8; 640] {
        match self.active_layer {
            KeyLayer::Top => self.working.top(),
            KeyLayer::Fn => self.working.fn_layer(),
        }
    }

    /// Borrow the active layer's 640-byte authoritative snapshot keymap table.
    pub const fn snapshot_layer_table(&self) -> &[u8; 640] {
        match self.active_layer {
            KeyLayer::Top => self.snapshot.top(),
            KeyLayer::Fn => self.snapshot.fn_layer(),
        }
    }

    /// Push a transient toast notification (bounded to the most recent entries).
    pub fn push_toast(
        &mut self,
        tone: ToastTone,
        title: impl Into<String>,
        detail: Option<String>,
    ) {
        if self.toasts.len() >= MAX_VISIBLE_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            tone,
            title: title.into(),
            detail,
            created_at: Instant::now(),
        });
    }

    /// Remove expired toast notifications; returns `true` if any active toasts remain.
    pub fn prune_expired_toasts(&mut self, now: Instant) -> bool {
        self.toasts
            .retain(|t| now.saturating_duration_since(t.created_at) < t.tone.lifetime());
        !self.toasts.is_empty()
    }

    /// Borrow cached LED Tester batches for `self.probe_group` without per-frame heap rebuilds.
    pub fn probe_batches(&self) -> Cow<'_, [ProbeBatch]> {
        if self.cached_probe_group == self.probe_group {
            Cow::Borrowed(&self.cached_probe_batches)
        } else {
            Cow::Owned(probe::build_probe_batches(self.probe_group, 6).unwrap_or_default())
        }
    }

    /// Reset `snapshot` and `working` back to the clean bundled demo baseline.
    #[cfg(any(test, feature = "screenshot-driver"))]
    pub fn reset_to_clean_demo(&mut self) {
        let base = DeviceTables::demo_baseline();
        self.snapshot = base.clone();
        self.working = base;
        self.undo_stack.clear();
        self.last_continuous_edit = None;
        self.live_fallback_error = false;
        self.recompute_diff();
        self.sync_chord_mods_from_selection();
    }

    /// Sync `chord_mods` from the selected key slot's current binding on `active_layer`.
    pub fn sync_chord_mods_from_selection(&mut self) {
        self.chord_mods = self.selected_key_slot.map_or(0, |slot| {
            match codec::read_key_binding(self.active_layer_table(), slot) {
                KeyBinding::Key { mods, .. } => mods,
                KeyBinding::Default
                | KeyBinding::Blank
                | KeyBinding::Mouse(_)
                | KeyBinding::Consumer(_)
                | KeyBinding::HostTrigger(_)
                | KeyBinding::Raw(_) => 0,
            }
        });
    }

    /// Human-readable primary Apply CTA label matching current connection mode and preferences.
    const fn apply_cta_hint(&self) -> &'static str {
        if matches!(self.connection, ConnectionMode::Demo) {
            "Simulate Apply"
        } else if self.skip_apply_confirm {
            "Apply Changes"
        } else {
            "Review & Apply"
        }
    }

    /// Stage a vivid `UserDefine` per-key RGB showcase for `--screenshot-dir` capture (`lighting.png`).
    #[cfg(feature = "screenshot-driver")]
    pub fn stage_screenshot_lighting(&mut self) {
        self.reset_to_clean_demo();
        self.activate_light_mode_raw(LightMode::UserDefine);
        let mut rec = self.active_light_record();
        rec.brightness = Brightness::clamped(6);
        rec.color = Rgb::new(0x22, 0xD3, 0xEE);
        codec::write_lighting_record(self.working.lighting_mut(), rec, true);

        let fills: [(LightingZone, Rgb); 6] = [
            (LightingZone::All, Rgb::new(0x1E, 0x3A, 0x5F)),
            (LightingZone::Digits, Rgb::new(0xFB, 0xBF, 0x24)),
            (LightingZone::Numpad, Rgb::new(0x34, 0xD3, 0x99)),
            (LightingZone::Macros, Rgb::new(0xE0, 0x40, 0xFB)),
            (LightingZone::Arrows, Rgb::new(0x22, 0xD3, 0xEE)),
            (LightingZone::Wasd, Rgb::new(0x22, 0xD3, 0xEE)),
        ];
        for (zone, rgb) in fills {
            for slot in zone.led_slots() {
                codec::write_per_key_led(self.working.lighting_mut(), slot, rgb);
            }
        }
        self.brush_rgb = Rgb::new(0x22, 0xD3, 0xEE);
        self.recompute_diff();
    }

    /// Stage realistic Top + Lighting diffs for `--screenshot-dir` capture (`apply_modal.png`).
    #[cfg(feature = "screenshot-driver")]
    pub fn stage_screenshot_apply_modal(&mut self) {
        self.reset_to_clean_demo();
        if let (Ok(m1), Ok(binding)) = (KeySlot::new(17), KeyBinding::parse("ctrl+shift+t")) {
            codec::write_key_binding(self.working.top_mut(), m1, binding);
        }
        if let (Ok(m2), Ok(binding)) = (KeySlot::new(35), KeyBinding::parse("f14")) {
            codec::write_key_binding(self.working.top_mut(), m2, binding);
        }
        if let (Ok(copy), Ok(binding)) = (KeySlot::new(18), KeyBinding::parse("consumer:0x00cd")) {
            codec::write_key_binding(self.working.top_mut(), copy, binding);
        }

        self.activate_light_mode_raw(LightMode::UserDefine);
        let mut rec = self.active_light_record();
        rec.brightness = Brightness::clamped(6);
        codec::write_lighting_record(self.working.lighting_mut(), rec, true);
        for slot in LightingZone::Wasd.led_slots() {
            codec::write_per_key_led(
                self.working.lighting_mut(),
                slot,
                Rgb::new(0x22, 0xD3, 0xEE),
            );
        }
        self.recompute_diff();
    }

    /// Construct a deterministic `0x00`-filled `64 KiB` C989M `v1.82` (`0x7855`) firmware image on the heap.
    #[cfg(test)]
    pub(crate) fn synthetic_v1_82_firmware_image() -> Option<SharedFirmwareImage> {
        let mut buf = vec![0u8; FIRMWARE_IMAGE_SIZE];
        buf[0..4].copy_from_slice(&0x2000_1658u32.to_le_bytes());
        buf[4..8].copy_from_slice(&0x0000_5B41u32.to_le_bytes());
        buf[0x149C..0x14A4].copy_from_slice(&OEM_ENTER_ISP_MAGIC);
        buf[0x5EF2..0x5F04].copy_from_slice(&[
            0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40, 0x45, 0x0C, 0x06, 0x80, 0x82, 0x01,
            0x01, 0x02, 0x00, 0x01,
        ]);
        buf[0x9000..0x900C].copy_from_slice(&[
            0x40, 0x30, 0x00, 0x00, 0x45, 0x0C, 0x06, 0x80, 0x82, 0x01, 0xFF, 0xFF,
        ]);
        let demo = DeviceTables::demo_baseline();
        for (id, offset) in firmware::FLASH_TABLE_OFFSETS {
            let table_bytes = demo.table(id);
            buf[offset..offset + table_bytes.len()].copy_from_slice(table_bytes);
        }
        for &off in &FACTORY_TABLE_TAIL_OFFSETS {
            buf[off..off + 2].copy_from_slice(&TAIL_MAGIC);
        }
        buf[0xFFFC..0x10000].copy_from_slice(&SONIX_CS1_FOOTER_LE);
        let (words, _) = buf.as_chunks::<2>();
        let current = words.iter().fold(0u16, |acc, pair| {
            acc.wrapping_add(u16::from_le_bytes(*pair))
        });
        let adjust = 0x7855u16.wrapping_sub(current);
        buf[0x0100..0x0102].copy_from_slice(&adjust.to_le_bytes());
        firmware::shared_image_from_slice(&buf)
    }

    /// Stage a verified `C989_FW_Upgrade_V1.82.exe` (`v1.82` / `0x7855`) package in
    /// [`FirmwareFlashState::Confirming`] on [`NavTab::System`] for `--screenshot-dir` (`firmware_modal.png`).
    #[cfg(any(test, feature = "screenshot-driver"))]
    pub fn stage_screenshot_firmware_modal(&mut self) {
        self.reset_to_clean_demo();
        self.connection = ConnectionMode::Demo;
        self.connection_detail = Some("Offline Demo Mode".to_owned());
        self.firmware_info = Some(FirmwareInfo::demo_v1_82());
        self.firmware_preserve_config = true;
        self.firmware_restore_dir = None;
        self.staged_firmware = Some(StagedFirmwarePackage {
            path: PathBuf::from("C989_FW_Upgrade_V1.82.exe"),
            inspection: FirmwareInspection {
                valid: true,
                container_format: FirmwareContainerFormat::Pe32Exe,
                source_member: Some("Settings\\FWFiles\\SN32F240B_32.hex".to_owned()),
                chip_name: "SN32F248B".to_owned(),
                image_size: FIRMWARE_IMAGE_SIZE,
                usb_vid: Some(VID_SONIX),
                usb_pid: Some(PID_C989M),
                bcd_version: Some(BcdVersion::V1_82),
                sha256: "f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d"
                    .to_owned(),
                halfword_checksum16: 0x7855,
                initial_sp: 0x2000_1658,
                reset_handler: 0x0000_5B41,
                start_linear_address: Some(0x0000_00C1),
                vectors_ok: true,
                descriptor_ok: true,
                enter_isp_magic_ok: true,
                factory_tails_ok: true,
                cs1_footer_ok: true,
                errors: Vec::new(),
                warnings: Vec::new(),
            },
            image_ready: true,
        });
        self.active_tab = NavTab::System;
        self.firmware_flash = FirmwareFlashState::Confirming;
    }

    fn profile_library(&self) -> Result<ProfileLibrary, c989m_core::ProfileError> {
        self.profile_library_override
            .as_ref()
            .map_or_else(ProfileLibrary::default_location, |root| {
                Ok(ProfileLibrary::new(root.clone()))
            })
    }

    fn activate_light_mode_raw(&mut self, mode: LightMode) {
        let preset =
            codec::read_lighting_preset(self.working.lighting(), mode).unwrap_or_else(|_| {
                LightRecord {
                    mode,
                    ..LightRecord::default()
                }
            });
        codec::write_lighting_record(self.working.lighting_mut(), preset, true);
    }

    fn export_default_name(&self) -> String {
        self.active_profile_path
            .as_deref()
            .and_then(Path::file_stem)
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .map_or_else(|| "c989m-profile".to_owned(), str::to_owned)
    }

    /// Central unidirectional reducer handling every [`UiAction`] variant exhaustively.
    #[allow(clippy::too_many_lines)]
    pub fn reduce(&mut self, action: UiAction) -> Vec<AppEffect> {
        let mut effects = Vec::new();

        if self.is_firmware_running() && Self::is_blocked_while_firmware_running(&action) {
            return effects;
        }

        if self.is_busy() && Self::is_blocked_while_busy(&action) {
            return effects;
        }

        match action {
            UiAction::SelectTab(tab) => {
                self.active_tab = tab;
            }
            UiAction::SelectLayer(layer) => {
                self.active_layer = layer;
                self.sync_chord_mods_from_selection();
            }
            UiAction::SelectKeyPaletteTab(tab) => {
                self.key_palette_tab = tab;
            }
            UiAction::SetChordMods(mods) => {
                self.chord_mods = mods;
            }
            UiAction::OpenApplyModal => {
                if self.connection == ConnectionMode::BootRomRecovery {
                    self.push_toast(
                        ToastTone::Warning,
                        "BootROM Recovery Mode active (0c45:7040)",
                        Some(
                            "Recover keyboard firmware in System before applying runtime tables."
                                .to_owned(),
                        ),
                    );
                } else {
                    self.show_apply_modal = true;
                }
            }
            UiAction::CloseApplyModal => {
                self.show_apply_modal = false;
            }
            UiAction::OpenSetupModal => {
                self.show_setup_modal = true;
            }
            UiAction::CloseSetupModal => {
                self.show_setup_modal = false;
            }
            UiAction::DismissToast(idx) => {
                if idx < self.toasts.len() {
                    self.toasts.remove(idx);
                }
            }
            UiAction::SelectKeySlot(slot) => {
                self.selected_key_slot = slot;
                self.sync_chord_mods_from_selection();
            }
            UiAction::SelectWheelSlot(slot) => {
                self.selected_wheel_slot = slot;
                if let Ok(ws) = codec::read_wheel_slot(self.working.wheel(), slot) {
                    self.brush_rgb = ws.color;
                }
            }
            UiAction::SetBrushColor(rgb) => {
                self.brush_rgb = rgb;
            }
            UiAction::BeginPaintStroke => {
                self.push_undo();
            }
            UiAction::PaintKeyLed { slot, color } => {
                if codec::read_per_key_led(self.working.lighting(), slot) != color {
                    codec::write_per_key_led(self.working.lighting_mut(), slot, color);
                    self.recompute_diff();
                }
            }
            UiAction::PaintLightingZone { zone, color } => {
                self.push_undo();
                if self.active_light_record().mode != LightMode::UserDefine {
                    self.activate_light_mode_raw(LightMode::UserDefine);
                }
                for slot in zone.led_slots() {
                    codec::write_per_key_led(self.working.lighting_mut(), slot, color);
                }
                self.recompute_diff();
            }
            UiAction::InvertLightingZone => {
                self.push_undo();
                if self.active_light_record().mode != LightMode::UserDefine {
                    self.activate_light_mode_raw(LightMode::UserDefine);
                }
                let fill_rgb = if self.brush_rgb == Rgb::OFF {
                    Rgb::WHITE
                } else {
                    self.brush_rgb
                };
                for slot in LightingZone::All.led_slots() {
                    let current = codec::read_per_key_led(self.working.lighting(), slot);
                    let next = if current == Rgb::OFF {
                        fill_rgb
                    } else {
                        Rgb::OFF
                    };
                    codec::write_per_key_led(self.working.lighting_mut(), slot, next);
                }
                self.recompute_diff();
            }
            UiAction::ClearAllPerKeyLeds => {
                self.push_undo();
                for idx in 0..LED_SLOTS {
                    if let Ok(slot) = LedSlot::new(idx as u8) {
                        codec::write_per_key_led(self.working.lighting_mut(), slot, Rgb::OFF);
                    }
                }
                self.recompute_diff();
            }
            UiAction::SetKeyBinding {
                layer,
                slot,
                binding,
            } => {
                let current = match layer {
                    KeyLayer::Top => codec::read_key_binding(self.working.top(), slot),
                    KeyLayer::Fn => codec::read_key_binding(self.working.fn_layer(), slot),
                };
                if current != binding {
                    self.push_undo();
                    match layer {
                        KeyLayer::Top => {
                            codec::write_key_binding(self.working.top_mut(), slot, binding);
                        }
                        KeyLayer::Fn => {
                            codec::write_key_binding(self.working.fn_layer_mut(), slot, binding);
                        }
                    }
                    self.recompute_diff();
                }
            }
            UiAction::ResetLayerToDefaults(layer) => {
                let cta = self.apply_cta_hint();
                match layer {
                    KeyLayer::Top => {
                        let has_overrides = self.working.top()[..KEYMAP_SLOTS * 4]
                            .iter()
                            .any(|&b| b != 0);
                        if has_overrides {
                            self.push_undo();
                            self.working.top_mut()[..KEYMAP_SLOTS * 4].fill(0);
                            self.recompute_diff();
                            self.sync_chord_mods_from_selection();
                            self.push_toast(
                                ToastTone::Info,
                                "Staged Top Layer reset to defaults",
                                Some(format!("Click {cta} to apply staged changes.")),
                            );
                        } else {
                            self.push_toast(
                                ToastTone::Info,
                                "Top Layer is already at firmware defaults",
                                None,
                            );
                        }
                    }
                    KeyLayer::Fn => {
                        let factory_fn = Self::factory_fn_table();
                        let differs = self.working.fn_layer()[..KEYMAP_SLOTS * 4]
                            != factory_fn[..KEYMAP_SLOTS * 4];
                        if differs {
                            self.push_undo();
                            self.working.fn_layer_mut()[..KEYMAP_SLOTS * 4]
                                .copy_from_slice(&factory_fn[..KEYMAP_SLOTS * 4]);
                            self.recompute_diff();
                            self.sync_chord_mods_from_selection();
                            self.push_toast(
                                ToastTone::Info,
                                "Staged Fn Layer reset to factory defaults",
                                Some(format!("Click {cta} to apply staged changes.")),
                            );
                        } else {
                            self.push_toast(
                                ToastTone::Info,
                                "Fn Layer is already at factory defaults",
                                None,
                            );
                        }
                    }
                }
            }
            UiAction::SelectLightMode(mode) => {
                let current = self.active_light_record();
                if current.mode != mode {
                    self.push_undo();
                    self.activate_light_mode_raw(mode);
                    let updated = self.active_light_record();
                    if mode != LightMode::UserDefine && updated.color != Rgb::OFF {
                        self.brush_rgb = updated.color;
                    }
                    self.recompute_diff();
                }
            }
            UiAction::SetLightingColor(rgb) => {
                self.brush_rgb = rgb;
                let mut rec = self.active_light_record();
                if rec.color != rgb || rec.rainbow {
                    self.push_undo_continuous(ContinuousEditKind::LightingColor);
                    rec.color = rgb;
                    rec.rainbow = false;
                    codec::write_lighting_record(self.working.lighting_mut(), rec, true);
                    self.recompute_diff();
                }
            }
            UiAction::SetLightingRainbow(rainbow) => {
                let mut rec = self.active_light_record();
                if rec.rainbow != rainbow {
                    self.push_undo();
                    rec.rainbow = rainbow;
                    codec::write_lighting_record(self.working.lighting_mut(), rec, true);
                    self.recompute_diff();
                }
            }
            UiAction::SetLightingBrightness(brightness) => {
                let mut rec = self.active_light_record();
                if rec.brightness != brightness {
                    self.push_undo();
                    rec.brightness = brightness;
                    codec::write_lighting_record(self.working.lighting_mut(), rec, true);
                    self.recompute_diff();
                }
            }
            UiAction::SetLightingSpeed(speed) => {
                let mut rec = self.active_light_record();
                if rec.speed != speed {
                    self.push_undo();
                    rec.speed = speed;
                    codec::write_lighting_record(self.working.lighting_mut(), rec, true);
                    self.recompute_diff();
                }
            }
            UiAction::SetWheelFunc { slot, func } => {
                if let Ok(mut ws) = codec::read_wheel_slot(self.working.wheel(), slot)
                    && ws.func != func
                {
                    self.push_undo();
                    ws.func = func;
                    codec::write_wheel_slot(self.working.wheel_mut(), slot, ws);
                    self.recompute_diff();
                }
            }
            UiAction::SetWheelColor { slot, color } => {
                self.brush_rgb = color;
                if let Ok(mut ws) = codec::read_wheel_slot(self.working.wheel(), slot)
                    && ws.color != color
                {
                    self.push_undo_continuous(ContinuousEditKind::WheelColor(slot));
                    ws.color = color;
                    codec::write_wheel_slot(self.working.wheel_mut(), slot, ws);
                    self.recompute_diff();
                }
            }
            UiAction::Undo => {
                if let Some(prev) = self.undo_stack.pop() {
                    self.last_continuous_edit = None;
                    self.working = prev;
                    self.recompute_diff();
                    self.sync_chord_mods_from_selection();
                }
            }
            UiAction::DiscardChanges => {
                if self.cached_diff.has_changes() {
                    self.push_undo();
                    self.working = self.snapshot.clone();
                    self.recompute_diff();
                    self.sync_chord_mods_from_selection();
                    self.push_toast(ToastTone::Info, "Discarded all staged changes", None);
                }
            }
            UiAction::SetVerifyReadback(verify) => {
                if self.verify_readback != verify {
                    self.verify_readback = verify;
                    self.save_prefs_best_effort();
                }
            }
            UiAction::SetSkipApplyConfirm(skip) => {
                if self.skip_apply_confirm != skip {
                    self.skip_apply_confirm = skip;
                    self.save_prefs_best_effort();
                }
            }
            UiAction::RefreshProfiles => {
                self.refresh_profiles_inner(false);
            }
            UiAction::LoadProfileFile(path) => {
                self.load_profile_from_path(&path);
            }
            UiAction::NewProfile { name, description } => {
                self.save_new_profile(&name, &description);
            }
            UiAction::UpdateProfile(path) => {
                self.update_profile(&path);
            }
            UiAction::DuplicateProfile { source, new_name } => {
                self.duplicate_profile(&source, &new_name);
            }
            UiAction::RenameProfile { source, new_name } => {
                self.rename_profile(&source, &new_name);
            }
            UiAction::DeleteProfile(path) => {
                self.delete_profile(&path);
            }
            UiAction::RequestImportProfile => {
                effects.push(AppEffect::OpenImportProfileDialog);
            }
            UiAction::RequestExportProfile(format) => {
                effects.push(AppEffect::OpenExportProfileDialog {
                    format,
                    default_name: self.export_default_name(),
                });
            }
            UiAction::ConnectLive => {
                if self.is_busy() {
                    self.push_toast(
                        ToastTone::Warning,
                        "Operation in progress",
                        Some("Wait for the current transfer to complete.".to_owned()),
                    );
                } else {
                    self.prev_connection = Some((self.connection, self.connection_detail.clone()));
                    self.connection = ConnectionMode::Connecting;
                    self.connection_detail = Some("Connecting to C989M...".to_owned());
                    self.busy = Some(BusyProgress {
                        label: "Connecting to Cloud Nine C989M...".to_owned(),
                        step: 0,
                        total: 40,
                    });
                    effects.push(AppEffect::Worker(WorkerCmd::ConnectLive {
                        fallback_to_demo: false,
                    }));
                }
            }
            UiAction::SwitchToDemo => {
                if !self.is_busy() {
                    effects.push(AppEffect::Worker(WorkerCmd::SwitchToDemo));
                }
            }
            UiAction::RefreshDevice => {
                if self.connection == ConnectionMode::BootRomRecovery {
                    self.push_toast(
                        ToastTone::Warning,
                        "BootROM Recovery Mode active (0c45:7040)",
                        Some(
                            "Runtime flash tables are unavailable until firmware is programmed."
                                .to_owned(),
                        ),
                    );
                } else if !self.is_busy() {
                    self.busy = Some(BusyProgress {
                        label: "Reading tables from device...".to_owned(),
                        step: 0,
                        total: 40,
                    });
                    effects.push(AppEffect::Worker(WorkerCmd::ReadAll));
                }
            }
            UiAction::ApplyStagedChanges { verify_readback } => {
                if self.is_busy() {
                    self.push_toast(
                        ToastTone::Warning,
                        "Transfer already running",
                        Some("Wait for the current transfer to finish.".to_owned()),
                    );
                } else if self.connection == ConnectionMode::BootRomRecovery {
                    self.push_toast(
                        ToastTone::Warning,
                        "BootROM Recovery Mode active (0c45:7040)",
                        Some(
                            "Recover keyboard firmware in System before applying runtime tables."
                                .to_owned(),
                        ),
                    );
                } else if !self.is_connected() {
                    self.push_toast(
                        ToastTone::Warning,
                        "No active device connected",
                        Some(
                            "Reconnect to hardware or switch to Demo Mode before flashing."
                                .to_owned(),
                        ),
                    );
                } else if !self.cached_diff.has_changes() {
                    self.push_toast(ToastTone::Info, "No staged changes to flash", None);
                } else {
                    self.verify_readback = verify_readback;
                    let total_chunks: usize = self
                        .cached_diff
                        .changed_tables()
                        .iter()
                        .map(|t| usize::from(t.spec().chunks))
                        .sum::<usize>()
                        .max(1);
                    let busy_label = if self.connection == ConnectionMode::Demo {
                        "Simulating apply in Demo Mode...".to_owned()
                    } else {
                        "Flashing changed tables...".to_owned()
                    };
                    self.busy = Some(BusyProgress {
                        label: busy_label,
                        step: 0,
                        total: total_chunks,
                    });
                    effects.push(AppEffect::Worker(WorkerCmd::ApplyDiff {
                        snapshot: Box::new(self.snapshot.clone()),
                        working: Box::new(self.working.clone()),
                        verify_readback,
                    }));
                }
            }
            UiAction::RequestBackupAll => {
                if self.connection != ConnectionMode::Live {
                    self.push_toast(
                        ToastTone::Warning,
                        "Live Hardware required for backup",
                        Some("Connect Live Hardware to back up your keyboard.".to_owned()),
                    );
                } else if !self.is_busy() {
                    effects.push(AppEffect::OpenBackupDirDialog);
                }
            }
            UiAction::RequestRestoreBackup => {
                if !self.is_busy() {
                    effects.push(AppEffect::OpenRestoreSourceDialog);
                }
            }
            UiAction::CancelRestorePreview => {
                self.pending_restore_preview = None;
                self.pending_restore_force_all = false;
            }
            UiAction::SetRestoreForceAll(force_all) => {
                self.pending_restore_force_all = force_all;
                if let Some(prev) = &self.pending_restore_preview {
                    let source = prev.source.clone();
                    if let Ok(updated) =
                        backup::plan_restore(&self.snapshot, &source, None, force_all)
                    {
                        self.pending_restore_preview = Some(updated);
                    }
                }
            }
            UiAction::ConfirmRestoreBackup {
                source,
                force_all,
                verify_readback,
            } => {
                if !self.is_busy() {
                    self.verify_readback = verify_readback;
                    self.busy = Some(BusyProgress {
                        label: "Validating & restoring backup...".to_owned(),
                        step: 0,
                        total: 2,
                    });
                    effects.push(AppEffect::Worker(WorkerCmd::RestoreBackup {
                        source,
                        tables: None,
                        force_all,
                        verify_readback,
                    }));
                }
            }
            UiAction::SelectProbeGroup(group) => {
                self.probe_group = group;
                self.cached_probe_group = group;
                self.cached_probe_batches =
                    probe::build_probe_batches(group, 6).unwrap_or_default();
                self.probe_batch_index = 0;
            }
            UiAction::SelectProbeBatch(idx) => {
                let count = self.probe_batches().len();
                self.probe_batch_index = if count == 0 {
                    0
                } else {
                    idx.min(count.saturating_sub(1))
                };
            }
            UiAction::SetProbeBrightness(brightness) => {
                self.probe_brightness = Brightness::clamped(brightness.get().max(1));
            }
            UiAction::LightProbeBatch => {
                if !self.is_busy() {
                    let Some(default_path) = Self::probe_backup_path_for(self.connection) else {
                        self.push_toast(
                            ToastTone::Warning,
                            "No active device connected",
                            Some(
                                "Connect to Live Hardware or Demo Mode to run the LED Tester."
                                    .to_owned(),
                            ),
                        );
                        return effects;
                    };
                    match probe::build_probe_batches(self.probe_group, 6) {
                        Ok(batches) => {
                            if let Some(batch) = batches.get(self.probe_batch_index).cloned() {
                                let backup_path = if self.probe_backup_mode == Some(self.connection)
                                {
                                    self.probe_active_backup.clone().unwrap_or(default_path)
                                } else {
                                    default_path
                                };
                                self.busy = Some(BusyProgress {
                                    label: format!(
                                        "Lighting LED test batch {}/{}...",
                                        batch.index, batch.total_batches
                                    ),
                                    step: 0,
                                    total: 2,
                                });
                                effects.push(AppEffect::Worker(WorkerCmd::ProbeLight {
                                    batch,
                                    brightness: self.probe_brightness,
                                    backup_path,
                                    expected_mode: self.connection,
                                }));
                            } else {
                                self.push_toast(
                                    ToastTone::Warning,
                                    "No LED slots in current selection",
                                    None,
                                );
                            }
                        }
                        Err(err) => {
                            self.push_toast(
                                ToastTone::Error,
                                "LED Tester Error",
                                Some(err.to_string()),
                            );
                        }
                    }
                }
            }
            UiAction::RestoreProbeLighting => {
                if !self.is_busy() {
                    let Some(default_path) = Self::probe_backup_path_for(self.connection) else {
                        self.push_toast(
                            ToastTone::Warning,
                            "No active device connected",
                            Some(
                                "Connect to Live Hardware or Demo Mode before restoring lighting."
                                    .to_owned(),
                            ),
                        );
                        return effects;
                    };
                    if let Some(backup_mode) = self.probe_backup_mode
                        && backup_mode != self.connection
                    {
                        self.push_toast(
                            ToastTone::Error,
                            "Probe Restore Blocked",
                            Some(format!(
                                "Active recovery backup belongs to {backup_mode:?}, not {:?}.",
                                self.connection
                            )),
                        );
                        return effects;
                    }
                    let backup_path = if self.probe_backup_mode == Some(self.connection) {
                        self.probe_active_backup.clone().unwrap_or(default_path)
                    } else {
                        default_path
                    };
                    self.busy = Some(BusyProgress {
                        label: "Restoring original lighting...".to_owned(),
                        step: 0,
                        total: 2,
                    });
                    effects.push(AppEffect::Worker(WorkerCmd::ProbeRestore {
                        backup_path,
                        expected_mode: self.connection,
                    }));
                }
            }
            UiAction::RunDiagnostics => {
                effects.push(AppEffect::Worker(WorkerCmd::RunDiagnostics));
            }
            UiAction::RequestSelectFirmwareFile => {
                if !self.is_busy() && !self.is_firmware_running() {
                    effects.push(AppEffect::OpenFirmwareFileDialog);
                }
            }
            UiAction::ClearStagedFirmware => {
                if !self.is_firmware_running() {
                    self.staged_firmware = None;
                    self.firmware_flash = FirmwareFlashState::Idle;
                    effects.push(AppEffect::Worker(WorkerCmd::ClearStagedFirmware));
                }
            }
            UiAction::SetFirmwarePreserveConfig(preserve) => {
                if !self.is_firmware_running() {
                    self.firmware_preserve_config = preserve;
                }
            }
            UiAction::RequestSelectFirmwareRestoreDir => {
                if !self.is_busy() && !self.is_firmware_running() {
                    effects.push(AppEffect::OpenFirmwareRestoreDirDialog);
                }
            }
            UiAction::ClearFirmwareRestoreDir => {
                if !self.is_firmware_running() {
                    self.firmware_restore_dir = None;
                }
            }
            UiAction::OpenFirmwareModal => {
                if !self.is_busy()
                    && !self.is_firmware_running()
                    && self
                        .staged_firmware
                        .as_ref()
                        .is_some_and(|pkg| pkg.inspection.valid && pkg.image_ready)
                {
                    self.firmware_flash = FirmwareFlashState::Confirming;
                }
            }
            UiAction::CloseFirmwareModal => {
                if !self.is_firmware_running() {
                    self.firmware_flash = FirmwareFlashState::Idle;
                }
            }
            UiAction::ConfirmStartFirmwareUpdate => {
                if !self.is_busy()
                    && !self.is_firmware_running()
                    && let Some(pkg) = &self.staged_firmware
                    && pkg.inspection.valid
                    && pkg.image_ready
                {
                    self.firmware_flash = FirmwareFlashState::Running {
                        phase: FirmwarePhase::BackingUpTables,
                        page: 0,
                        total_pages: FIRMWARE_TOTAL_PAGES,
                        backup_dir: self.firmware_restore_dir.clone(),
                        started_at: Instant::now(),
                    };
                    effects.push(AppEffect::Worker(WorkerCmd::StartFirmwareUpdate {
                        path: pkg.path.clone(),
                        image: None,
                        expected_checksum: pkg.inspection.halfword_checksum16,
                        preserve_config: self.firmware_preserve_config,
                        restore_from: self.firmware_restore_dir.clone(),
                    }));
                }
            }
            UiAction::RetryFirmwareInBootRom => {
                if let FirmwareFlashState::HeldInBootRom { backup_dir, .. } = &self.firmware_flash
                    && let Some(pkg) = &self.staged_firmware
                    && pkg.image_ready
                {
                    let preserved_dir = backup_dir.clone();
                    self.firmware_flash = FirmwareFlashState::Running {
                        phase: FirmwarePhase::HandshakingAndErasing,
                        page: 0,
                        total_pages: FIRMWARE_TOTAL_PAGES,
                        backup_dir: preserved_dir.clone(),
                        started_at: Instant::now(),
                    };
                    effects.push(AppEffect::Worker(WorkerCmd::RetryBootRomFlash {
                        image: None,
                        expected_checksum: pkg.inspection.halfword_checksum16,
                        preserve_config: self.firmware_preserve_config,
                        backup_dir: preserved_dir,
                    }));
                }
            }
            UiAction::SetShowLicenseModal(show) => {
                if !self.is_firmware_running() {
                    self.show_license_modal = show;
                }
            }
            UiAction::CopyText(text) => {
                effects.push(AppEffect::CopyToClipboard(text));
                self.push_toast(ToastTone::Success, "Copied to clipboard", None);
            }
        }

        effects
    }

    /// Apply a [`WorkerEvent`] emitted by the background HID worker or dialog helper thread.
    #[allow(clippy::too_many_lines)]
    pub fn apply_worker_event(&mut self, event: WorkerEvent) -> Vec<AppEffect> {
        let mut effects = Vec::new();

        match event {
            WorkerEvent::Progress { label, step, total } => {
                self.busy = Some(BusyProgress { label, step, total });
            }
            WorkerEvent::Connected {
                mode,
                detail,
                tables,
                firmware,
            } => {
                self.busy = None;
                self.prev_connection = None;
                self.connection = mode;
                self.firmware_info = firmware;
                if mode == ConnectionMode::BootRomRecovery {
                    self.active_tab = NavTab::System;
                    if self.firmware_restore_dir.is_none() {
                        self.firmware_restore_dir = self.latest_fw_backup_dir();
                    }
                } else {
                    self.firmware_restore_dir = None;
                }
                self.live_fallback_error = mode == ConnectionMode::Demo
                    && detail
                        .as_deref()
                        .is_some_and(|d| d.starts_with("Demo Mode ("));
                self.connection_detail = detail;
                let mode_backup = Self::probe_backup_path_for(mode).filter(|p| p.is_file());
                self.probe_backup_mode = mode_backup.as_ref().map(|_| mode);
                self.probe_active_backup = mode_backup;
                self.preserve_staged_edits_to_undo("Loaded device tables");
                self.snapshot = tables.clone();
                self.working = tables;
                self.last_continuous_edit = None;
                self.recompute_diff();
                self.sync_chord_mods_from_selection();
                if let Ok(rec) = codec::read_active_lighting(self.working.lighting())
                    && rec.color != Rgb::OFF
                {
                    self.brush_rgb = rec.color;
                }
            }
            WorkerEvent::Disconnected { detail } => {
                self.busy = None;
                self.prev_connection = None;
                self.connection = ConnectionMode::Disconnected;
                self.connection_detail = Some(detail.clone());
                // Preserve staged `working` tables and `undo_stack` so user edits are never lost.
                self.push_toast(
                    ToastTone::Error,
                    "Device Disconnected",
                    Some(format!("{detail} — staged edits preserved in workspace.")),
                );
            }
            WorkerEvent::Applied {
                written,
                skipped,
                tables,
            } => {
                self.busy = None;
                self.snapshot = tables.clone();
                self.working = tables;
                self.undo_stack.clear();
                self.last_continuous_edit = None;
                self.recompute_diff();
                self.show_apply_modal = false;

                if written.is_empty() {
                    self.push_toast(ToastTone::Info, "Device already matched workspace", None);
                } else if self.connection == ConnectionMode::Demo {
                    let written_names: Vec<&str> = written.iter().map(|t| t.name()).collect();
                    let detail = if skipped.is_empty() {
                        format!("Simulated: {}", written_names.join(", "))
                    } else {
                        format!(
                            "Simulated: {} ({} unchanged skipped)",
                            written_names.join(", "),
                            skipped.len()
                        )
                    };
                    self.push_toast(
                        ToastTone::Info,
                        format!(
                            "Simulated apply of {} table(s) (Demo Mode — no hardware written)",
                            written.len()
                        ),
                        Some(detail),
                    );
                } else {
                    let written_names: Vec<&str> = written.iter().map(|t| t.name()).collect();
                    let detail = if skipped.is_empty() {
                        format!("Flashed: {}", written_names.join(", "))
                    } else {
                        format!(
                            "Flashed: {} ({} unchanged skipped)",
                            written_names.join(", "),
                            skipped.len()
                        )
                    };
                    self.push_toast(
                        ToastTone::Success,
                        format!("Applied {} table(s) to keyboard", written.len()),
                        Some(detail),
                    );
                }
            }
            WorkerEvent::PartialApplied {
                written,
                tables,
                title,
                detail,
                disconnected,
            } => {
                self.busy = None;
                if disconnected {
                    self.prev_connection = None;
                    self.connection = ConnectionMode::Disconnected;
                    self.connection_detail = Some(detail.clone());
                }
                // Update authoritative snapshot to every table that actually committed,
                // while keeping `working` intact so un-flashed tables remain Pending.
                self.snapshot = tables;
                self.recompute_diff();
                let written_names: Vec<&str> = written.iter().map(|t| t.name()).collect();
                self.push_toast(
                    ToastTone::Error,
                    title,
                    Some(format!(
                        "Committed [{}] before error: {detail}",
                        written_names.join(", ")
                    )),
                );
            }
            WorkerEvent::BackupSaved { dir, files, tables } => {
                self.busy = None;
                self.snapshot = tables;
                self.recompute_diff();
                self.push_toast(
                    ToastTone::Success,
                    format!("Saved {files} backup files"),
                    Some(dir.display().to_string()),
                );
            }
            WorkerEvent::RestorePreview(report) => {
                self.busy = None;
                self.pending_restore_preview = Some(report);
            }
            WorkerEvent::Restored { report, tables } => {
                self.busy = None;
                self.pending_restore_preview = None;
                self.pending_restore_force_all = false;
                self.preserve_staged_edits_to_undo("Backup restored");
                self.snapshot = tables.clone();
                self.working = tables;
                self.last_continuous_edit = None;
                self.recompute_diff();

                let restored = report.restored_tables();
                let skipped = report.skipped_tables();
                self.push_toast(
                    ToastTone::Success,
                    format!(
                        "Restored {} table(s), skipped {}",
                        restored.len(),
                        skipped.len()
                    ),
                    Some(report.source.display().to_string()),
                );
            }
            WorkerEvent::ProbeLit {
                mode,
                backup_path,
                batch_index,
                lighting,
            } => {
                self.busy = None;
                self.probe_active_backup = Some(backup_path.clone());
                self.probe_backup_mode = Some(mode);
                self.preserve_staged_edits_to_undo("LED Tester batch activated");
                if let Err(err) = self.snapshot.set_table(TableId::Lighting, &lighting) {
                    self.push_toast(
                        ToastTone::Error,
                        "Failed to sync probe lighting snapshot",
                        Some(err.to_string()),
                    );
                }
                if let Err(err) = self.working.set_table(TableId::Lighting, &lighting) {
                    self.push_toast(
                        ToastTone::Error,
                        "Failed to sync probe lighting workspace",
                        Some(err.to_string()),
                    );
                }
                self.recompute_diff();
                self.push_toast(
                    ToastTone::Info,
                    format!("LED Tester batch {batch_index} active"),
                    Some(format!("Recovery backup: {}", backup_path.display())),
                );
            }
            WorkerEvent::ProbeRestored { wrote, lighting } => {
                self.busy = None;
                self.probe_active_backup = None;
                self.probe_backup_mode = None;
                self.preserve_staged_edits_to_undo("Original lighting restored");
                if let Err(err) = self.snapshot.set_table(TableId::Lighting, &lighting) {
                    self.push_toast(
                        ToastTone::Error,
                        "Failed to sync restored lighting snapshot",
                        Some(err.to_string()),
                    );
                }
                if let Err(err) = self.working.set_table(TableId::Lighting, &lighting) {
                    self.push_toast(
                        ToastTone::Error,
                        "Failed to sync restored lighting workspace",
                        Some(err.to_string()),
                    );
                }
                self.recompute_diff();
                let msg = if wrote {
                    "Restored original lighting"
                } else {
                    "Lighting already matched recovery backup"
                };
                self.push_toast(ToastTone::Success, msg, None);
            }
            WorkerEvent::Diagnostics(diag) => {
                self.diagnostics = Some(diag);
            }
            WorkerEvent::Dialog(result) => match result {
                DialogResult::ImportProfile(path) => {
                    if self.is_busy() {
                        self.push_toast(
                            ToastTone::Warning,
                            "Import skipped while transfer is running",
                            None,
                        );
                    } else {
                        self.import_profile_from_path(&path);
                    }
                }
                DialogResult::ExportProfile { path, format } => {
                    self.export_profile_to_path(&path, format);
                }
                DialogResult::BackupDir(dir) => {
                    if self.is_busy() {
                        self.push_toast(
                            ToastTone::Warning,
                            "Backup skipped while transfer is running",
                            None,
                        );
                    } else {
                        self.busy = Some(BusyProgress {
                            label: "Backing up all 5 tables...".to_owned(),
                            step: 0,
                            total: 40,
                        });
                        effects.push(AppEffect::Worker(WorkerCmd::BackupAll { dir }));
                    }
                }
                DialogResult::RestoreSource(source) => {
                    if self.is_busy() {
                        self.push_toast(
                            ToastTone::Warning,
                            "Restore preview skipped while transfer is running",
                            None,
                        );
                    } else {
                        self.busy = Some(BusyProgress {
                            label: "Validating backup files...".to_owned(),
                            step: 0,
                            total: 1,
                        });
                        effects.push(AppEffect::Worker(WorkerCmd::PreviewRestore {
                            source,
                            force_all: self.pending_restore_force_all,
                        }));
                    }
                }
                DialogResult::FirmwareFile(path) => {
                    if !self.is_busy() && !self.is_firmware_running() {
                        self.busy = Some(BusyProgress {
                            label: "Inspecting firmware package...".to_owned(),
                            step: 0,
                            total: 1,
                        });
                        effects.push(AppEffect::Worker(WorkerCmd::InspectFirmware { path }));
                    }
                }
                DialogResult::FirmwareRestoreDir(dir) => {
                    if !self.is_firmware_running() {
                        self.firmware_restore_dir = Some(dir);
                    }
                }
                DialogResult::Cancelled => {}
            },
            WorkerEvent::FirmwareInspected { path, result } => {
                self.busy = None;
                match result {
                    Ok((inspection, image_ready)) => {
                        self.staged_firmware = Some(StagedFirmwarePackage {
                            path,
                            inspection,
                            image_ready,
                        });
                    }
                    Err(err) => {
                        self.staged_firmware = None;
                        self.push_toast(ToastTone::Error, "Firmware Inspection Failed", Some(err));
                    }
                }
            }
            WorkerEvent::FirmwarePhaseProgress {
                phase,
                page,
                total_pages,
                backup_dir,
            } => {
                let started_at = match &self.firmware_flash {
                    FirmwareFlashState::Running { started_at, .. } => *started_at,
                    FirmwareFlashState::Idle
                    | FirmwareFlashState::Confirming
                    | FirmwareFlashState::HeldInBootRom { .. }
                    | FirmwareFlashState::Completed(_) => Instant::now(),
                };
                self.firmware_flash = FirmwareFlashState::Running {
                    phase,
                    page,
                    total_pages,
                    backup_dir,
                    started_at,
                };
            }
            WorkerEvent::FirmwareHeldInBootRom {
                expected_checksum,
                actual_checksum,
                detail,
                backup_dir,
            } => {
                self.busy = None;
                self.connection = ConnectionMode::BootRomRecovery;
                self.connection_detail = Some("Mask-ROM ISP Hold (0x07 withheld)".to_owned());
                self.firmware_info = None;
                if self.firmware_restore_dir.is_none() {
                    self.firmware_restore_dir.clone_from(&backup_dir);
                }
                self.firmware_flash = FirmwareFlashState::HeldInBootRom {
                    expected_checksum,
                    actual_checksum,
                    detail,
                    backup_dir,
                };
            }
            WorkerEvent::FirmwareCompleted {
                report,
                tables,
                firmware,
            } => {
                self.busy = None;
                if report.simulated {
                    self.connection = ConnectionMode::Demo;
                    self.connection_detail = Some("Offline Demo Mode".to_owned());
                } else {
                    self.connection = ConnectionMode::Live;
                    if self.connection_detail.as_deref().is_none_or(|d| {
                        d.contains("BootROM") || d.contains("7040") || d.contains("Mask-ROM")
                    }) {
                        self.connection_detail = Some("Live USB HID (0c45:8006)".to_owned());
                    }
                }
                self.firmware_restore_dir = None;
                self.firmware_info = firmware;
                self.snapshot = tables.clone();
                self.working = tables;
                self.undo_stack.clear();
                self.last_continuous_edit = None;
                self.recompute_diff();
                self.sync_chord_mods_from_selection();
                self.firmware_flash = FirmwareFlashState::Completed(report);
            }
            WorkerEvent::Error { title, detail } => {
                self.busy = None;
                if self.firmware_flash.is_running() {
                    self.firmware_flash = FirmwareFlashState::Confirming;
                }
                if self.connection == ConnectionMode::Connecting {
                    if let Some((prev_mode, prev_detail)) = self.prev_connection.take() {
                        self.connection = prev_mode;
                        self.connection_detail = prev_detail;
                    } else {
                        self.connection = ConnectionMode::Disconnected;
                    }
                }
                self.push_toast(ToastTone::Error, title, Some(detail));
            }
        }

        effects
    }

    fn refresh_profiles_inner(&mut self, notify_on_error: bool) {
        match self.profile_library().and_then(|lib| lib.list()) {
            Ok(entries) => {
                self.profiles = entries;
            }
            Err(err) => {
                if notify_on_error {
                    self.push_toast(
                        ToastTone::Warning,
                        "Failed to read profile library",
                        Some(err.to_string()),
                    );
                }
            }
        }
    }

    fn load_profile_from_path(&mut self, path: &Path) {
        match profile::load_profile(path, None)
            .and_then(|prof| profile::apply_profile_to_tables(&self.working, &prof))
        {
            Ok((updated, plan)) => {
                self.push_undo();
                self.working = updated;
                self.active_profile_path = Some(path.to_path_buf());
                self.recompute_diff();
                self.sync_chord_mods_from_selection();
                let name = plan
                    .profile
                    .meta
                    .and_then(|m| m.name)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        path.file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("profile")
                            .to_owned()
                    });
                let cta = self.apply_cta_hint();
                self.push_toast(
                    ToastTone::Success,
                    format!("Loaded profile '{name}'"),
                    Some(format!("Staged in workspace — click {cta} to apply.")),
                );
            }
            Err(err) => {
                self.push_toast(
                    ToastTone::Error,
                    "Failed to load profile",
                    Some(err.to_string()),
                );
            }
        }
    }

    fn import_profile_from_path(&mut self, path: &Path) {
        match profile::load_profile(path, None)
            .and_then(|prof| profile::apply_profile_to_tables(&self.working, &prof))
        {
            Ok((updated, plan)) => {
                self.push_undo();
                self.working = updated;
                self.recompute_diff();
                self.sync_chord_mods_from_selection();

                let name = plan
                    .profile
                    .meta
                    .as_ref()
                    .and_then(|m| m.name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map_or_else(
                        || {
                            path.file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("imported-profile")
                                .to_owned()
                        },
                        ToOwned::to_owned,
                    );

                let fmt = ProfileFormat::from_path(path).unwrap_or(ProfileFormat::Toml);
                let saved_to_library = match self.profile_library() {
                    Ok(lib) if lib.contains_path(path) => {
                        self.active_profile_path = Some(path.to_path_buf());
                        self.refresh_profiles_inner(false);
                        false
                    }
                    Ok(lib) => match lib.save_unique(&name, &plan.profile, fmt) {
                        Ok(saved_path) => {
                            self.active_profile_path = Some(saved_path);
                            self.refresh_profiles_inner(false);
                            true
                        }
                        Err(err) => {
                            self.active_profile_path = Some(path.to_path_buf());
                            self.push_toast(
                                ToastTone::Warning,
                                "Imported to workspace, but could not save library copy",
                                Some(err.to_string()),
                            );
                            false
                        }
                    },
                    Err(_) => {
                        self.active_profile_path = Some(path.to_path_buf());
                        false
                    }
                };

                let cta = self.apply_cta_hint();
                let detail = if saved_to_library {
                    format!("Saved copy to Profile Library & staged — click {cta} to apply.")
                } else {
                    format!("Staged in workspace — click {cta} to apply.")
                };
                self.push_toast(
                    ToastTone::Success,
                    format!("Imported profile '{name}'"),
                    Some(detail),
                );
            }
            Err(err) => {
                self.push_toast(
                    ToastTone::Error,
                    "Failed to import profile",
                    Some(err.to_string()),
                );
            }
        }
    }

    fn update_profile(&mut self, path: &Path) {
        let existing_entry = self.profiles.iter().find(|e| e.path == path);
        let fallback_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("profile")
            .to_owned();

        let meta = existing_entry.map_or_else(
            || {
                let loaded_meta = profile::load_profile(path, None).ok().and_then(|p| p.meta);
                let name = loaded_meta
                    .as_ref()
                    .and_then(|m| m.name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map_or(fallback_name, ToOwned::to_owned);
                let description = loaded_meta.and_then(|m| m.description);
                ProfileMeta {
                    name: Some(name),
                    description,
                }
            },
            |entry| ProfileMeta {
                name: Some(entry.name.clone()),
                description: entry.description.clone(),
            },
        );
        let display_name = meta.name.clone().unwrap_or_else(|| "profile".to_owned());

        let result = self.profile_library().and_then(|lib| {
            let exported = profile::export_profile(&self.working, Some(meta), None)?;
            lib.save_overwrite(path, &exported)
        });

        match result {
            Ok(saved_path) => {
                self.active_profile_path = Some(saved_path.clone());
                self.refresh_profiles_inner(false);
                self.push_toast(
                    ToastTone::Success,
                    format!("Updated profile '{display_name}'"),
                    Some(saved_path.display().to_string()),
                );
            }
            Err(err) => {
                self.push_toast(
                    ToastTone::Error,
                    "Failed to update profile",
                    Some(err.to_string()),
                );
            }
        }
    }

    fn save_new_profile(&mut self, name: &str, description: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            self.push_toast(ToastTone::Warning, "Profile name cannot be empty", None);
            return;
        }
        let desc = description.trim();
        let meta = ProfileMeta {
            name: Some(trimmed.to_owned()),
            description: (!desc.is_empty()).then(|| desc.to_owned()),
        };

        let result = self.profile_library().and_then(|lib| {
            let exported = profile::export_profile(&self.working, Some(meta), None)?;
            lib.save(trimmed, &exported, ProfileFormat::Toml)
        });

        match result {
            Ok(saved_path) => {
                self.active_profile_path = Some(saved_path.clone());
                self.refresh_profiles_inner(false);
                self.push_toast(
                    ToastTone::Success,
                    format!("Saved profile '{trimmed}'"),
                    Some(saved_path.display().to_string()),
                );
            }
            Err(err) => {
                self.push_toast(
                    ToastTone::Error,
                    "Failed to save profile",
                    Some(err.to_string()),
                );
            }
        }
    }

    fn duplicate_profile(&mut self, source: &Path, new_name: &str) {
        let result = self
            .profile_library()
            .and_then(|lib| lib.duplicate(source, new_name));

        match result {
            Ok(path) => {
                self.refresh_profiles_inner(false);
                self.push_toast(
                    ToastTone::Success,
                    format!("Duplicated profile as '{}'", new_name.trim()),
                    Some(path.display().to_string()),
                );
            }
            Err(err) => {
                self.push_toast(
                    ToastTone::Error,
                    "Failed to duplicate profile",
                    Some(err.to_string()),
                );
            }
        }
    }

    fn rename_profile(&mut self, source: &Path, new_name: &str) {
        let result = self
            .profile_library()
            .and_then(|lib| lib.rename(source, new_name));

        match result {
            Ok(target) => {
                if self.active_profile_path.as_deref() == Some(source) {
                    self.active_profile_path = Some(target.clone());
                }
                self.refresh_profiles_inner(false);
                self.push_toast(
                    ToastTone::Success,
                    format!("Renamed profile to '{}'", new_name.trim()),
                    Some(target.display().to_string()),
                );
            }
            Err(err) => {
                self.push_toast(
                    ToastTone::Error,
                    "Failed to rename profile",
                    Some(err.to_string()),
                );
            }
        }
    }

    fn delete_profile(&mut self, path: &Path) {
        let result = self.profile_library().and_then(|lib| lib.delete(path));

        match result {
            Ok(()) => {
                if self.active_profile_path.as_deref() == Some(path) {
                    self.active_profile_path = None;
                }
                self.refresh_profiles_inner(false);
                self.push_toast(ToastTone::Info, "Deleted saved profile", None);
            }
            Err(err) => {
                self.push_toast(
                    ToastTone::Error,
                    "Failed to delete profile",
                    Some(err.to_string()),
                );
            }
        }
    }

    fn export_profile_to_path(&mut self, path: &Path, format: ProfileFormat) {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .map(ToOwned::to_owned);
        let meta = ProfileMeta {
            name: stem,
            description: Some("Exported from Cloud Nine C989M".to_owned()),
        };

        let result = profile::export_profile(&self.working, Some(meta), None)
            .and_then(|prof| profile::save_profile(path, &prof, Some(format)));

        match result {
            Ok(()) => {
                self.push_toast(
                    ToastTone::Success,
                    format!("Exported {} profile", format.extension().to_uppercase()),
                    Some(path.display().to_string()),
                );
            }
            Err(err) => {
                self.push_toast(
                    ToastTone::Error,
                    "Profile Export Failed",
                    Some(err.to_string()),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use c989m_core::{MemoryDevice, WheelSlot};

    use super::*;
    use crate::worker::HidWorker;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "c989m-gui-state-{tag}-{}-{}",
            std::process::id(),
            TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn edit_live_diff_undo_discard_and_apply_roundtrip() {
        let mut state = AppState::new_demo();
        assert!(!state.cached_diff.has_changes());
        assert!(!state.can_undo());

        // 1. Edit Top layer M1 (slot 17) -> cached_diff updates immediately
        let m1 = KeySlot::new(17).unwrap();
        let chord = KeyBinding::parse("ctrl+shift+t").unwrap();
        let effects = state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: chord,
        });
        assert!(effects.is_empty());
        assert!(state.cached_diff.has_changes());
        assert_eq!(state.cached_diff.changed_tables(), vec![TableId::Top]);
        assert!(state.can_undo());

        // 2. Edit Smart Wheel slot 1 -> now 2 tables changed
        let ws1 = WheelSlotIndex::from_one_based(1).unwrap();
        state.reduce(UiAction::SetWheelFunc {
            slot: ws1,
            func: WheelFunc::Brightness,
        });
        assert_eq!(
            state.cached_diff.changed_tables(),
            vec![TableId::Top, TableId::Wheel]
        );

        // 3. Undo pops Wheel edit while preserving Top edit
        state.reduce(UiAction::Undo);
        assert_eq!(state.cached_diff.changed_tables(), vec![TableId::Top]);
        assert_eq!(codec::read_key_binding(state.working.top(), m1), chord);

        // 4. Discard reverts working back to snapshot (0 changes), still undoable
        state.reduce(UiAction::DiscardChanges);
        assert!(!state.cached_diff.has_changes());
        assert_eq!(state.working, state.snapshot);

        // 5. Undo the Discard restores the Top edit, then dispatch ApplyStagedChanges to worker!
        state.reduce(UiAction::Undo);
        assert_eq!(state.cached_diff.changed_tables(), vec![TableId::Top]);

        let effects = state.reduce(UiAction::ApplyStagedChanges {
            verify_readback: true,
        });
        assert!(state.is_busy());
        assert_eq!(effects.len(), 1);

        let worker = HidWorker::spawn_headless_demo(MemoryDevice::new(state.snapshot.clone()));
        for effect in effects {
            if let AppEffect::Worker(cmd) = effect {
                worker.send(cmd);
            }
        }

        loop {
            let ev = worker
                .recv_timeout(Duration::from_secs(2))
                .expect("worker event");
            let is_applied = matches!(ev, WorkerEvent::Applied { .. });
            let _ = state.apply_worker_event(ev);
            if is_applied {
                break;
            }
        }

        assert!(!state.is_busy());
        assert!(!state.cached_diff.has_changes());
        assert_eq!(codec::read_key_binding(state.snapshot.top(), m1), chord);
    }

    #[test]
    fn undo_stack_is_bounded_to_max_undo_steps() {
        let mut state = AppState::new_demo();
        let m1 = KeySlot::new(17).unwrap();

        for idx in 0..(MAX_UNDO_STEPS + 10) {
            let binding = if idx % 2 == 0 {
                KeyBinding::Blank
            } else {
                KeyBinding::Default
            };
            state.reduce(UiAction::SetKeyBinding {
                layer: KeyLayer::Top,
                slot: m1,
                binding,
            });
        }

        assert_eq!(state.undo_stack.len(), MAX_UNDO_STEPS);
    }

    #[test]
    fn drag_paint_stroke_and_lighting_zones_update_per_key_leds() {
        let mut state = AppState::new_demo();

        // Single undo snapshot for a multi-key drag paint stroke
        state.reduce(UiAction::BeginPaintStroke);
        let red = Rgb::new(0xFF, 0x00, 0x00);
        for raw_slot in [39u8, 56, 57, 58] {
            state.reduce(UiAction::PaintKeyLed {
                slot: LedSlot::new(raw_slot).unwrap(),
                color: red,
            });
        }
        assert_eq!(state.undo_stack.len(), 1);
        assert_eq!(state.cached_diff.changed_tables(), vec![TableId::Lighting]);

        // Single Undo reverts the entire 4-key drag stroke
        state.reduce(UiAction::Undo);
        assert!(!state.cached_diff.has_changes());

        // Zone paint switches to UserDefine and paints WASD
        let cyan = Rgb::new(0x22, 0xD3, 0xEE);
        state.reduce(UiAction::PaintLightingZone {
            zone: LightingZone::Wasd,
            color: cyan,
        });
        assert_eq!(state.active_light_record().mode, LightMode::UserDefine);
        assert_eq!(
            codec::read_per_key_led(state.working.lighting(), LedSlot::new(39).unwrap()),
            cyan
        );

        // ClearAllPerKeyLeds turns off all LEDs
        state.reduce(UiAction::ClearAllPerKeyLeds);
        assert_eq!(
            codec::read_per_key_led(state.working.lighting(), LedSlot::new(39).unwrap()),
            Rgb::OFF
        );

        // InvertLightingZone lights all mapped keys with brush_rgb
        state.reduce(UiAction::SetBrushColor(cyan));
        state.reduce(UiAction::InvertLightingZone);
        assert_eq!(
            codec::read_per_key_led(state.working.lighting(), LedSlot::new(39).unwrap()),
            cyan
        );
    }

    #[test]
    fn profile_library_crud_and_staged_load() {
        let lib_dir = temp_dir("profiles");
        let mut state = AppState::new_demo().with_profile_library_dir(lib_dir.clone());

        // Stage a wheel change and save as new profile
        let ws2 = WheelSlotIndex::from_one_based(2).unwrap();
        state.reduce(UiAction::SetWheelFunc {
            slot: ws2,
            func: WheelFunc::VerticalScroll,
        });
        state.reduce(UiAction::NewProfile {
            name: "Coding".to_owned(),
            description: "Dev profile".to_owned(),
        });
        assert_eq!(state.profiles.len(), 1);
        let coding_path = state.profiles[0].path.clone();

        // Duplicate -> 2 profiles
        state.reduce(UiAction::DuplicateProfile {
            source: coding_path.clone(),
            new_name: "Gaming".to_owned(),
        });
        assert_eq!(state.profiles.len(), 2);

        // Rename Coding -> Work
        state.reduce(UiAction::RenameProfile {
            source: coding_path,
            new_name: "Work".to_owned(),
        });
        assert!(state.profiles.iter().any(|p| p.name == "Work"));

        // Discard staged edit, then load Work profile back into staged working state
        state.reduce(UiAction::DiscardChanges);
        assert!(!state.cached_diff.has_changes());
        let work_path = state
            .profiles
            .iter()
            .find(|p| p.name == "Work")
            .unwrap()
            .path
            .clone();
        state.reduce(UiAction::LoadProfileFile(work_path.clone()));
        assert!(state.cached_diff.has_changes());
        assert_eq!(
            codec::read_wheel_slot(state.working.wheel(), ws2)
                .unwrap()
                .func,
            WheelFunc::VerticalScroll
        );

        // Delete Work -> 1 profile left
        state.reduce(UiAction::DeleteProfile(work_path));
        assert_eq!(state.profiles.len(), 1);

        let _ = std::fs::remove_dir_all(&lib_dir);
    }

    #[test]
    fn disconnect_preserves_staged_edits_and_toasts_auto_expire() {
        let mut state = AppState::new_demo();
        let m1 = KeySlot::new(17).unwrap();
        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: KeyBinding::Blank,
        });

        let _ = state.apply_worker_event(WorkerEvent::Disconnected {
            detail: "USB unplugged".to_owned(),
        });
        assert_eq!(state.connection, ConnectionMode::Disconnected);
        assert!(state.cached_diff.has_changes());
        assert_eq!(
            codec::read_key_binding(state.working.top(), m1),
            KeyBinding::Blank
        );

        // Toast auto-expires past its lifetime
        let future = Instant::now() + Duration::from_secs(30);
        assert!(!state.prune_expired_toasts(future));
        assert!(state.toasts.is_empty());

        // Wheel slot selection syncs brush_rgb
        let ws3 = WheelSlotIndex::from_one_based(3).unwrap();
        let expected_ws3 = codec::read_wheel_slot(state.working.wheel(), ws3)
            .unwrap_or(WheelSlot {
                func: WheelFunc::VerticalScroll,
                color: Rgb::OFF,
            })
            .color;
        state.reduce(UiAction::SelectWheelSlot(ws3));
        assert_eq!(state.brush_rgb, expected_ws3);
    }

    #[test]
    fn gui_prefs_atomic_roundtrip_and_state_persistence() {
        let dir = temp_dir("prefs");
        let prefs_path = dir.join("gui.toml");

        // Missing file falls back to safe defaults
        assert_eq!(GuiPrefs::load(&prefs_path), GuiPrefs::default());
        assert!(!GuiPrefs::default().skip_apply_confirm);
        assert!(GuiPrefs::default().verify_readback);

        // Save and reload via GuiPrefs directly (atomic write leaves 0 temp files)
        let custom = GuiPrefs {
            skip_apply_confirm: true,
            verify_readback: false,
        };
        custom.save_atomic(&prefs_path).unwrap();
        assert_eq!(GuiPrefs::load(&prefs_path), custom);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        // Parser ignores comments, blank lines, and invalid keys gracefully
        let parsed = GuiPrefs::parse_toml(
            "# comment\n\n[section]\nskip_apply_confirm = true # inline\nunknown = 123\nverify_readback = maybe\n",
        );
        assert!(parsed.skip_apply_confirm);
        assert!(parsed.verify_readback);

        // AppState loads persisted values and saves updates on SetSkipApplyConfirm / SetVerifyReadback
        let mut state = AppState::new_demo().with_prefs_path(prefs_path.clone());
        assert!(state.skip_apply_confirm);
        assert!(!state.verify_readback);

        state.reduce(UiAction::SetSkipApplyConfirm(false));
        state.reduce(UiAction::SetVerifyReadback(true));

        let reloaded = AppState::new_demo().with_prefs_path(prefs_path.clone());
        assert!(!reloaded.skip_apply_confirm);
        assert!(reloaded.verify_readback);

        // Toggle back to skip_apply_confirm=true and verify persistence
        state.reduce(UiAction::SetSkipApplyConfirm(true));
        let reloaded2 = AppState::new_demo().with_prefs_path(prefs_path);
        assert!(reloaded2.skip_apply_confirm);
        assert!(reloaded2.verify_readback);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_backup_isolated_between_demo_and_live_modes() {
        let mut state = AppState::new_demo();
        assert_eq!(state.connection, ConnectionMode::Demo);

        // Lighting probe in Demo mode emits ProbeLight with demo backup path & Demo mode.
        let effects = state.reduce(UiAction::LightProbeBatch);
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            AppEffect::Worker(WorkerCmd::ProbeLight {
                backup_path,
                expected_mode,
                ..
            }) => {
                assert_eq!(*expected_mode, ConnectionMode::Demo);
                assert_eq!(backup_path, &probe::demo_backup_path());
            }
            other => panic!("expected ProbeLight, got {other:?}"),
        }

        // Simulate ProbeLit in Demo mode.
        let demo_backup = probe::demo_backup_path();
        let _ = state.apply_worker_event(WorkerEvent::ProbeLit {
            mode: ConnectionMode::Demo,
            backup_path: demo_backup.clone(),
            batch_index: 1,
            lighting: state.working.lighting().to_vec(),
        });
        assert_eq!(state.probe_active_backup.as_ref(), Some(&demo_backup));
        assert_eq!(state.probe_backup_mode, Some(ConnectionMode::Demo));

        // Switching to Live refreshes backup state to Live mode (never carries Demo backup into Live!).
        let _ = state.apply_worker_event(WorkerEvent::Connected {
            mode: ConnectionMode::Live,
            detail: Some("/dev/hidraw0".to_owned()),
            tables: DeviceTables::demo_baseline(),
            firmware: Some(FirmwareInfo::demo_v1_82()),
        });
        assert_ne!(state.probe_active_backup.as_ref(), Some(&demo_backup));
        if state.probe_active_backup.is_some() {
            assert_eq!(state.probe_backup_mode, Some(ConnectionMode::Live));
        }

        // Even if a mismatched backup mode were somehow present, RestoreProbeLighting refuses it.
        state.probe_active_backup = Some(demo_backup);
        state.probe_backup_mode = Some(ConnectionMode::Demo);
        let blocked = state.reduce(UiAction::RestoreProbeLighting);
        assert!(blocked.is_empty());
        assert!(!state.is_busy());
        assert!(
            state
                .toasts
                .last()
                .is_some_and(|t| t.title.contains("Blocked"))
        );
    }

    #[test]
    fn reconnect_failure_restores_previous_connection_and_gates_apply_when_disconnected() {
        let mut state = AppState::new_demo();
        assert_eq!(state.connection, ConnectionMode::Demo);

        // User-initiated ConnectLive must pass fallback_to_demo=false and save previous mode.
        let effects = state.reduce(UiAction::ConnectLive);
        assert_eq!(state.connection, ConnectionMode::Connecting);
        assert!(matches!(
            effects.as_slice(),
            [AppEffect::Worker(WorkerCmd::ConnectLive {
                fallback_to_demo: false
            })]
        ));

        // When worker returns Error, UI restores Demo instead of desyncing to Disconnected.
        let _ = state.apply_worker_event(WorkerEvent::Error {
            title: "Live Hardware Unavailable".to_owned(),
            detail: "not found".to_owned(),
        });
        assert_eq!(state.connection, ConnectionMode::Demo);
        assert!(!state.is_busy());

        // When actually Disconnected, ApplyStagedChanges is refused.
        let m1 = KeySlot::new(17).unwrap();
        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: KeyBinding::Blank,
        });
        let _ = state.apply_worker_event(WorkerEvent::Disconnected {
            detail: "unplugged".to_owned(),
        });
        let blocked = state.reduce(UiAction::ApplyStagedChanges {
            verify_readback: true,
        });
        assert!(blocked.is_empty());
        assert!(!state.is_busy());
    }

    #[test]
    fn staged_edits_saved_to_undo_on_connected_restored_and_probe_events() {
        let mut state = AppState::new_demo();
        let m1 = KeySlot::new(17).unwrap();
        let edited_binding = KeyBinding::parse("ctrl+shift+t").unwrap();
        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: edited_binding,
        });
        assert!(state.cached_diff.has_changes());

        // Connected preserves staged working tables in undo_stack rather than wiping them.
        let _ = state.apply_worker_event(WorkerEvent::Connected {
            mode: ConnectionMode::Demo,
            detail: Some("Re-read".to_owned()),
            tables: DeviceTables::demo_baseline(),
            firmware: Some(FirmwareInfo::demo_v1_82()),
        });
        assert!(!state.cached_diff.has_changes());
        assert!(state.can_undo());
        assert!(
            state
                .toasts
                .iter()
                .any(|t| t.title.contains("saved to Undo"))
        );

        // Pressing Undo recovers the staged Top edit!
        state.reduce(UiAction::Undo);
        assert!(state.cached_diff.has_changes());
        assert_eq!(
            codec::read_key_binding(state.working.top(), m1),
            edited_binding
        );

        // ProbeLit also saves staged edits into Undo before syncing lighting.
        let _ = state.apply_worker_event(WorkerEvent::ProbeLit {
            mode: ConnectionMode::Demo,
            backup_path: probe::demo_backup_path(),
            batch_index: 1,
            lighting: DeviceTables::demo_baseline().lighting().to_vec(),
        });
        assert!(state.can_undo());
    }

    #[test]
    fn mutating_actions_and_import_are_busy_gated_and_partial_apply_updates_snapshot() {
        let mut state = AppState::new_demo();
        let m1 = KeySlot::new(17).unwrap();
        let ws1 = WheelSlotIndex::from_one_based(1).unwrap();

        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: KeyBinding::Blank,
        });
        state.reduce(UiAction::SetWheelFunc {
            slot: ws1,
            func: WheelFunc::Brightness,
        });
        state.reduce(UiAction::OpenApplyModal);
        assert!(state.show_apply_modal);

        // Start Apply -> busy
        let effects = state.reduce(UiAction::ApplyStagedChanges {
            verify_readback: true,
        });
        assert!(state.is_busy());
        assert_eq!(effects.len(), 1);

        // Mutating actions & CloseApplyModal are ignored while busy
        let working_snapshot = state.working.clone();
        state.reduce(UiAction::CloseApplyModal);
        assert!(state.show_apply_modal);
        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: KeyBinding::Default,
        });
        state.reduce(UiAction::Undo);
        state.reduce(UiAction::DiscardChanges);
        assert_eq!(state.working, working_snapshot);

        // Late ImportProfile dialog is skipped while busy
        let _ = state.apply_worker_event(WorkerEvent::Dialog(DialogResult::ImportProfile(
            PathBuf::from("/nonexistent.toml"),
        )));
        assert_eq!(state.working, working_snapshot);

        // PartialApplied updates snapshot for Top (committed) while keeping Wheel pending in working!
        let mut partial_tables = state.snapshot.clone();
        partial_tables
            .set_table(TableId::Top, state.working.top())
            .unwrap();
        let _ = state.apply_worker_event(WorkerEvent::PartialApplied {
            written: vec![TableId::Top],
            tables: partial_tables,
            title: "Flash Failed (wheel)".to_owned(),
            detail: "checksum mismatch".to_owned(),
            disconnected: false,
        });

        assert!(!state.is_busy());
        assert_eq!(state.connection, ConnectionMode::Demo);
        assert_eq!(state.cached_diff.changed_tables(), vec![TableId::Wheel]);
        assert_eq!(
            codec::read_key_binding(state.snapshot.top(), m1),
            KeyBinding::Blank
        );
    }

    #[test]
    fn new_profile_does_not_overwrite_existing_profile_on_stem_collision() {
        let lib_dir = temp_dir("new-profile-collision");
        let mut state = AppState::new_demo().with_profile_library_dir(lib_dir.clone());

        state.reduce(UiAction::NewProfile {
            name: "Work".to_owned(),
            description: "Original".to_owned(),
        });
        assert_eq!(state.profiles.len(), 1);

        // Attempting to create "Work!" (same sanitized stem "Work") must fail instead of clobbering
        state.reduce(UiAction::NewProfile {
            name: "Work!".to_owned(),
            description: "Clobber attempt".to_owned(),
        });
        assert_eq!(state.profiles.len(), 1);
        assert_eq!(state.profiles[0].description.as_deref(), Some("Original"));
        assert!(
            state
                .toasts
                .last()
                .is_some_and(|t| t.tone == ToastTone::Error)
        );

        let _ = std::fs::remove_dir_all(&lib_dir);
    }

    #[test]
    fn demo_apply_toast_and_backup_guard_are_honest() {
        let mut state = AppState::new_demo();
        assert_eq!(state.connection, ConnectionMode::Demo);

        // Backup is disabled in Demo Mode
        let effects = state.reduce(UiAction::RequestBackupAll);
        assert!(effects.is_empty());
        assert!(state.toasts.last().is_some_and(|t| {
            t.detail
                .as_deref()
                .is_some_and(|d| d.contains("Connect Live Hardware"))
        }));

        // Demo Mode Applied event reports simulated apply (no hardware written)
        let _ = state.apply_worker_event(WorkerEvent::Applied {
            written: vec![TableId::Top],
            skipped: vec![
                TableId::Lighting,
                TableId::Settings,
                TableId::Wheel,
                TableId::Fn,
            ],
            tables: state.working.clone(),
        });
        assert!(state.toasts.last().is_some_and(|t| {
            t.title == "Simulated apply of 1 table(s) (Demo Mode — no hardware written)"
        }));

        // Live Mode allows backup dialog and reports hardware apply
        state.connection = ConnectionMode::Live;
        let live_backup = state.reduce(UiAction::RequestBackupAll);
        assert!(matches!(
            live_backup.as_slice(),
            [AppEffect::OpenBackupDirDialog]
        ));

        let _ = state.apply_worker_event(WorkerEvent::Applied {
            written: vec![TableId::Top],
            skipped: Vec::new(),
            tables: state.working.clone(),
        });
        assert!(
            state
                .toasts
                .last()
                .is_some_and(|t| t.title == "Applied 1 table(s) to keyboard")
        );
    }

    #[test]
    fn chord_mods_sync_on_slot_and_layer_switch_and_fn_reset_preserves_factory() {
        let mut state = AppState::new_demo();
        let m1 = KeySlot::new(17).unwrap();
        let m2 = KeySlot::new(35).unwrap();

        // Bind M1 on Top to Ctrl+Shift+T (mods = 0x03)
        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: KeyBinding::parse("ctrl+shift+t").unwrap(),
        });

        // Selecting M1 syncs chord_mods to 0x03; selecting M2 (plain f14) resets chord_mods to 0
        state.reduce(UiAction::SelectKeySlot(Some(m1)));
        assert_eq!(state.chord_mods, 0x03);
        state.reduce(UiAction::SelectKeySlot(Some(m2)));
        assert_eq!(state.chord_mods, 0);

        // Select M1 again (0x03), then switch to Fn layer (where M1 is Blank) -> chord_mods becomes 0
        state.reduce(UiAction::SelectKeySlot(Some(m1)));
        assert_eq!(state.chord_mods, 0x03);
        state.reduce(UiAction::SelectLayer(KeyLayer::Fn));
        assert_eq!(state.chord_mods, 0);

        // Mutate a factory Fn media key (F2 -> consumer:0x00cd), then ResetLayerToDefaults(Fn)
        let factory_fn = AppState::factory_fn_table();
        let f2 = c989m_core::keymap::resolve_key_slot("F2").unwrap();
        let expected_f2 = AppState::factory_fn_binding(f2);
        assert_eq!(expected_f2, KeyBinding::Consumer(0x00CD));

        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Fn,
            slot: f2,
            binding: KeyBinding::Default,
        });
        assert_eq!(
            codec::read_key_binding(state.working.fn_layer(), f2),
            KeyBinding::Default
        );

        state.reduce(UiAction::ResetLayerToDefaults(KeyLayer::Fn));
        assert_eq!(
            state.working.fn_layer()[..KEYMAP_SLOTS * 4],
            factory_fn[..KEYMAP_SLOTS * 4]
        );
        assert_eq!(
            codec::read_key_binding(state.working.fn_layer(), f2),
            KeyBinding::Consumer(0x00CD)
        );
    }

    #[test]
    fn update_profile_overwrites_and_import_saves_copy_into_library() {
        let lib_dir = temp_dir("update-import-lib");
        let ext_dir = temp_dir("update-import-ext");
        let mut state = AppState::new_demo().with_profile_library_dir(lib_dir.clone());

        // Save initial profile "Daily"
        state.reduce(UiAction::NewProfile {
            name: "Daily".to_owned(),
            description: "My daily board".to_owned(),
        });
        assert_eq!(state.profiles.len(), 1);
        let daily_path = state.profiles[0].path.clone();

        // Edit workspace and Update "Daily" in place
        let ws1 = WheelSlotIndex::from_one_based(1).unwrap();
        state.reduce(UiAction::SetWheelFunc {
            slot: ws1,
            func: WheelFunc::HorizontalScroll,
        });
        state.reduce(UiAction::UpdateProfile(daily_path.clone()));
        assert_eq!(state.profiles.len(), 1);
        assert_eq!(
            state.profiles[0].description.as_deref(),
            Some("My daily board")
        );

        // Discard and reload Daily -> has updated wheel func
        state.reduce(UiAction::DiscardChanges);
        state.reduce(UiAction::LoadProfileFile(daily_path));
        assert_eq!(
            codec::read_wheel_slot(state.working.wheel(), ws1)
                .unwrap()
                .func,
            WheelFunc::HorizontalScroll
        );

        // Import an external profile whose name collides with "Daily" -> auto-suffixed copy in library
        let ext_file = ext_dir.join("external.toml");
        std::fs::write(
            &ext_file,
            "[meta]\nname = \"Daily\"\n[wheel.2]\nfunc = \"backlight\"\ncolor = \"#22d3ee\"\n",
        )
        .unwrap();

        let _ =
            state.apply_worker_event(WorkerEvent::Dialog(DialogResult::ImportProfile(ext_file)));
        assert_eq!(state.profiles.len(), 2);
        let ws2 = WheelSlotIndex::from_one_based(2).unwrap();
        assert_eq!(
            codec::read_wheel_slot(state.working.wheel(), ws2)
                .unwrap()
                .func,
            WheelFunc::KeyboardBacklight
        );

        let _ = std::fs::remove_dir_all(&lib_dir);
        let _ = std::fs::remove_dir_all(&ext_dir);
    }

    #[test]
    fn embedded_licenses_and_bootrom_recovery_contracts_are_wired() {
        assert!(EMBEDDED_MIT_LICENSE.contains("MIT License"));
        assert!(EMBEDDED_FONT_LICENSES.contains("SIL Open Font License"));

        let mut state = AppState::new_demo();
        assert_eq!(state.firmware_info, Some(FirmwareInfo::demo_v1_82()));
        assert!(state.firmware_preserve_config);
        assert!(!state.firmware_flash.is_modal_open());

        let _ = state.reduce(UiAction::SetShowLicenseModal(true));
        assert!(state.show_license_modal);
        let _ = state.reduce(UiAction::SetShowLicenseModal(false));
        assert!(!state.show_license_modal);

        // Connecting in BootRomRecovery mode switches active_tab to System and disables routine is_connected()
        let _ = state.apply_worker_event(WorkerEvent::Connected {
            mode: ConnectionMode::BootRomRecovery,
            detail: Some("0c45:7040".to_owned()),
            tables: DeviceTables::demo_baseline(),
            firmware: None,
        });
        assert_eq!(state.connection, ConnectionMode::BootRomRecovery);
        assert_eq!(state.active_tab, NavTab::System);
        assert!(state.firmware_info.is_none());
        assert!(!state.is_connected());
    }

    #[test]
    fn bootrom_recovery_auto_discovers_latest_fw_backup_and_blocks_routine_apply() {
        let root = temp_dir("fw-backups-root");
        let older = root.join("20260101-120000");
        let newer = root.join("20260102-093000");
        backup::write_atomic_fw_backup(&DeviceTables::demo_baseline(), &older).unwrap();
        backup::write_atomic_fw_backup(&DeviceTables::demo_baseline(), &newer).unwrap();

        let mut state = AppState::new_demo().with_fw_backups_root(root.clone());
        let m1 = KeySlot::new(17).unwrap();
        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: KeyBinding::Blank,
        });
        assert!(state.cached_diff.has_changes());

        let _ = state.apply_worker_event(WorkerEvent::Connected {
            mode: ConnectionMode::BootRomRecovery,
            detail: Some("0c45:7040".to_owned()),
            tables: DeviceTables::demo_baseline(),
            firmware: None,
        });

        assert_eq!(state.active_tab, NavTab::System);
        assert_eq!(state.firmware_restore_dir.as_deref(), Some(newer.as_path()));
        assert!(!state.is_connected());

        // Routine 5-table OpenApplyModal, ApplyStagedChanges, and RefreshDevice are blocked in BootRomRecovery
        let effects = state.reduce(UiAction::OpenApplyModal);
        assert!(effects.is_empty());
        assert!(!state.show_apply_modal);

        let effects = state.reduce(UiAction::ApplyStagedChanges {
            verify_readback: true,
        });
        assert!(effects.is_empty());
        assert!(!state.is_busy());

        let effects = state.reduce(UiAction::RefreshDevice);
        assert!(effects.is_empty());
        assert!(!state.is_busy());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skip_apply_confirm_never_bypasses_firmware_confirming_and_sr11_locks_ui() {
        let mut state = AppState::new_demo();
        state.skip_apply_confirm = true;
        state.stage_screenshot_firmware_modal();
        state.firmware_flash = FirmwareFlashState::Idle;
        state.skip_apply_confirm = true;

        // Even with skip_apply_confirm = true, OpenFirmwareModal MUST stop at FirmwareFlashState::Confirming
        let effects = state.reduce(UiAction::OpenFirmwareModal);
        assert!(effects.is_empty());
        assert!(matches!(
            state.firmware_flash,
            FirmwareFlashState::Confirming
        ));
        assert!(!state.is_firmware_running());
        assert!(!state.handle_close_request());

        // Confirming starts Running (SR-11 active)
        let start_effects = state.reduce(UiAction::ConfirmStartFirmwareUpdate);
        assert_eq!(start_effects.len(), 1);
        assert!(state.is_firmware_running());
        assert!(state.is_busy());

        // Window close is intercepted with warning toast (deduplicated on repeat close attempts)
        assert!(state.handle_close_request());
        assert_eq!(state.toasts.len(), 1);
        assert!(state.handle_close_request());
        assert_eq!(state.toasts.len(), 1);

        // Navigation, layer toggle, modal close, undo/discard, and license modal are locked while Running
        assert!(state.reduce(UiAction::SelectTab(NavTab::Layout)).is_empty());
        assert_eq!(state.active_tab, NavTab::System);
        assert!(state.reduce(UiAction::SelectLayer(KeyLayer::Fn)).is_empty());
        assert_eq!(state.active_layer, KeyLayer::Top);
        assert!(state.reduce(UiAction::CloseFirmwareModal).is_empty());
        assert!(state.is_firmware_running());
        assert!(state.reduce(UiAction::SetShowLicenseModal(true)).is_empty());
        assert!(!state.show_license_modal);

        // Dismissing the warning toast remains permitted
        let _ = state.reduce(UiAction::DismissToast(0));
        assert!(state.toasts.is_empty());

        // Pre-erase WorkerEvent::Error releases SR-11 back to Confirming so UI never deadlocks
        let _ = state.apply_worker_event(WorkerEvent::Error {
            title: "ISP Chip ID Mismatch".to_owned(),
            detail: "aborted before erase".to_owned(),
        });
        assert!(!state.is_firmware_running());
        assert!(matches!(
            state.firmware_flash,
            FirmwareFlashState::Confirming
        ));
        assert!(!state.handle_close_request());
    }

    fn dispatch_and_wait_fw_completed(
        worker: &HidWorker,
        state: &mut AppState,
        effects: Vec<AppEffect>,
    ) {
        for eff in effects {
            if let AppEffect::Worker(cmd) = eff {
                worker.send(cmd);
            }
        }
        loop {
            let ev = worker
                .recv_timeout(Duration::from_secs(3))
                .expect("firmware worker event");
            let done = matches!(ev, WorkerEvent::FirmwareCompleted { .. });
            let _ = state.apply_worker_event(ev);
            if done {
                break;
            }
        }
    }

    #[test]
    fn firmware_inspect_demo_simulation_and_held_in_bootrom_retry_end_to_end() {
        let dir = temp_dir("state-fw-e2e");
        let bin_path = dir.join("c989m_v182.bin");
        let hold_backup = dir.join("hold-backup");
        let image = AppState::synthetic_v1_82_firmware_image().unwrap();
        std::fs::write(&bin_path, image.as_slice()).unwrap();

        let mut state = AppState::new_demo();
        let m1 = KeySlot::new(17).unwrap();
        let chord = KeyBinding::parse("ctrl+shift+t").unwrap();
        state.reduce(UiAction::SetKeyBinding {
            layer: KeyLayer::Top,
            slot: m1,
            binding: chord,
        });

        let worker = HidWorker::spawn_headless_demo(MemoryDevice::new(state.working.clone()));

        // 1. DialogResult::FirmwareFile triggers offline WorkerCmd::InspectFirmware
        let inspect_effects =
            state.apply_worker_event(WorkerEvent::Dialog(DialogResult::FirmwareFile(bin_path)));
        assert_eq!(inspect_effects.len(), 1);
        for eff in inspect_effects {
            if let AppEffect::Worker(cmd) = eff {
                worker.send(cmd);
            }
        }
        let inspected_ev = worker
            .recv_timeout(Duration::from_secs(2))
            .expect("inspected");
        let _ = state.apply_worker_event(inspected_ev);
        assert!(state.staged_firmware.as_ref().is_some_and(
            |pkg| pkg.inspection.valid && pkg.inspection.halfword_checksum16 == 0x7855
        ));

        // 2. OpenFirmwareModal -> ConfirmStartFirmwareUpdate -> Demo ISP simulation -> Completed
        let _ = state.reduce(UiAction::OpenFirmwareModal);
        let flash_effects = state.reduce(UiAction::ConfirmStartFirmwareUpdate);
        dispatch_and_wait_fw_completed(&worker, &mut state, flash_effects);
        assert!(matches!(
            state.firmware_flash,
            FirmwareFlashState::Completed(_)
        ));
        assert_eq!(state.connection, ConnectionMode::Demo);
        assert_eq!(codec::read_key_binding(state.snapshot.top(), m1), chord);

        // 3. HeldInBootRom -> RetryFirmwareInBootRom -> Completed
        backup::write_atomic_fw_backup(&state.snapshot, &hold_backup).unwrap();
        let _ = state.apply_worker_event(WorkerEvent::FirmwareHeldInBootRom {
            expected_checksum: 0x7855,
            actual_checksum: Some(0x1234),
            detail: "checksum mismatch".to_owned(),
            backup_dir: Some(hold_backup),
        });
        assert_eq!(state.connection, ConnectionMode::BootRomRecovery);
        assert!(state.firmware_info.is_none());

        let retry_effects = state.reduce(UiAction::RetryFirmwareInBootRom);
        assert_eq!(retry_effects.len(), 1);
        assert!(state.is_firmware_running());
        dispatch_and_wait_fw_completed(&worker, &mut state, retry_effects);
        assert!(matches!(
            state.firmware_flash,
            FirmwareFlashState::Completed(_)
        ));
        assert_eq!(state.connection, ConnectionMode::Demo);
        assert_eq!(state.firmware_info, Some(FirmwareInfo::demo_v1_82()));
        assert_eq!(codec::read_key_binding(state.snapshot.top(), m1), chord);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
