//! UI state contract, navigation/layer enums, unidirectional [`UiAction`] vocabulary,
//! and central [`AppState`] reducer with bounded undo history and live diff caching.
//!
//! All views and custom hardware canvases read `&AppState` and return `Vec<UiAction>`;
//! every state mutation, undo snapshot, diff recomputation, and worker command dispatch
//! flows through [`AppState::reduce`] and [`AppState::apply_worker_event`].

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use c989m_core::{
    Brightness, DeviceDiff, DeviceTables, HostDiagnostics, KEYMAP_SLOTS, KeyBinding, KeySlot,
    LED_SLOTS, LedSlot, LightMode, LightRecord, LightingZone, ProbeGroup, ProfileEntry,
    ProfileFormat, ProfileLibrary, ProfileMeta, RestoreReport, Rgb, Speed, TableId, WheelFunc,
    WheelSlotIndex, backup, codec, diff, probe, profile,
};

use crate::worker::{DialogResult, WorkerCmd, WorkerEvent};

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
    /// Live Cloud Nine C989M (`0c45:8006`) connected via `hidraw`.
    Live,
    /// Offline Demo Mode backed by bundled `backups/*.bin` fixtures.
    Demo,
    /// Previously connected hardware disconnected or unavailable.
    Disconnected,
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
    /// Copy text to the system clipboard via `egui::Context::copy_text`.
    CopyToClipboard(String),
}

/// Unidirectional UI actions emitted by views and hardware widgets.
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
    /// Selected 0-based batch index within `probe_group`.
    pub probe_batch_index: usize,
    /// Brightness used when lighting an LED Tester batch (`1..=6`).
    pub probe_brightness: Brightness,
    /// Path to an active recovery backup if a test batch was lit.
    pub probe_active_backup: Option<PathBuf>,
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
    /// Optional profile library root override (used by headless unit tests).
    profile_library_override: Option<PathBuf>,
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

        let default_probe_backup = probe::default_backup_path();
        let probe_active_backup = default_probe_backup
            .is_file()
            .then_some(default_probe_backup);

        Self {
            connection: ConnectionMode::Demo,
            connection_detail: Some("Offline Demo Mode".to_owned()),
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
            probe_batch_index: 0,
            probe_brightness: Brightness::clamped(5),
            probe_active_backup,
            verify_readback: GuiPrefs::default().verify_readback,
            skip_apply_confirm: GuiPrefs::default().skip_apply_confirm,
            pending_restore_preview: None,
            pending_restore_force_all: false,
            key_palette_tab: KeyPaletteTab::Standard,
            chord_mods: 0,
            profile_library_override: None,
            prefs_path: None,
            last_continuous_edit: None,
        }
    }

    /// Construct initial startup state while connecting to live hardware in the background.
    pub fn new_connecting() -> Self {
        let mut state = Self::new_demo();
        state.connection = ConnectionMode::Connecting;
        state.connection_detail = Some("Discovering C989M (0c45:8006)...".to_owned());
        state.busy = Some(BusyProgress {
            label: "Connecting to Cloud Nine C989M...".to_owned(),
            step: 0,
            total: 40,
        });
        state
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

    /// Returns `true` while a background HID transfer is running.
    pub const fn is_busy(&self) -> bool {
        self.busy.is_some()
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

    /// Reset `snapshot` and `working` back to the clean bundled demo baseline.
    pub fn reset_to_clean_demo(&mut self) {
        let base = DeviceTables::demo_baseline();
        self.snapshot = base.clone();
        self.working = base;
        self.undo_stack.clear();
        self.last_continuous_edit = None;
        self.recompute_diff();
    }

    /// Stage a vivid `UserDefine` per-key RGB showcase for `--screenshot-dir` capture (`lighting.png`).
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

        match action {
            UiAction::SelectTab(tab) => {
                self.active_tab = tab;
            }
            UiAction::SelectLayer(layer) => {
                self.active_layer = layer;
            }
            UiAction::SelectKeyPaletteTab(tab) => {
                self.key_palette_tab = tab;
            }
            UiAction::SetChordMods(mods) => {
                self.chord_mods = mods;
            }
            UiAction::OpenApplyModal => {
                self.show_apply_modal = true;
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
                let table_bytes = match layer {
                    KeyLayer::Top => self.working.top(),
                    KeyLayer::Fn => self.working.fn_layer(),
                };
                let has_overrides = table_bytes[..KEYMAP_SLOTS * 4].iter().any(|&b| b != 0);
                if has_overrides {
                    self.push_undo();
                    let target = match layer {
                        KeyLayer::Top => self.working.top_mut(),
                        KeyLayer::Fn => self.working.fn_layer_mut(),
                    };
                    target[..KEYMAP_SLOTS * 4].fill(0);
                    self.recompute_diff();
                    let cta = if self.skip_apply_confirm {
                        "Apply Changes"
                    } else {
                        "Review & Apply"
                    };
                    self.push_toast(
                        ToastTone::Info,
                        format!("Staged {} reset to defaults", layer.label()),
                        Some(format!("Click {cta} to flash to keyboard.")),
                    );
                } else {
                    self.push_toast(
                        ToastTone::Info,
                        format!("{} is already at firmware defaults", layer.label()),
                        None,
                    );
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
                }
            }
            UiAction::DiscardChanges => {
                if self.cached_diff.has_changes() {
                    self.push_undo();
                    self.working = self.snapshot.clone();
                    self.recompute_diff();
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
                    self.connection = ConnectionMode::Connecting;
                    self.connection_detail = Some("Connecting to C989M...".to_owned());
                    self.busy = Some(BusyProgress {
                        label: "Connecting to Cloud Nine C989M...".to_owned(),
                        step: 0,
                        total: 40,
                    });
                    effects.push(AppEffect::Worker(WorkerCmd::ConnectLive));
                }
            }
            UiAction::SwitchToDemo => {
                if !self.is_busy() {
                    effects.push(AppEffect::Worker(WorkerCmd::SwitchToDemo));
                }
            }
            UiAction::RefreshDevice => {
                if !self.is_busy() {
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
                    self.busy = Some(BusyProgress {
                        label: "Flashing changed tables...".to_owned(),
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
                if !self.is_busy() {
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
                self.probe_batch_index = 0;
            }
            UiAction::SelectProbeBatch(idx) => {
                let count =
                    probe::build_probe_batches(self.probe_group, 6, false).map_or(0, |b| b.len());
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
                    match probe::build_probe_batches(self.probe_group, 6, false) {
                        Ok(batches) => {
                            if let Some(batch) = batches.get(self.probe_batch_index).cloned() {
                                let backup_path = self
                                    .probe_active_backup
                                    .clone()
                                    .unwrap_or_else(probe::default_backup_path);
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
                    let backup_path = self
                        .probe_active_backup
                        .clone()
                        .unwrap_or_else(probe::default_backup_path);
                    self.busy = Some(BusyProgress {
                        label: "Restoring original lighting...".to_owned(),
                        step: 0,
                        total: 2,
                    });
                    effects.push(AppEffect::Worker(WorkerCmd::ProbeRestore { backup_path }));
                }
            }
            UiAction::RunDiagnostics => {
                effects.push(AppEffect::Worker(WorkerCmd::RunDiagnostics));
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
            } => {
                self.busy = None;
                self.connection = mode;
                self.connection_detail = detail;
                self.snapshot = tables.clone();
                self.working = tables;
                self.undo_stack.clear();
                self.last_continuous_edit = None;
                self.recompute_diff();
                if let Ok(rec) = codec::read_active_lighting(self.working.lighting())
                    && rec.color != Rgb::OFF
                {
                    self.brush_rgb = rec.color;
                }
            }
            WorkerEvent::Disconnected { detail } => {
                self.busy = None;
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
                self.snapshot = tables.clone();
                self.working = tables;
                self.undo_stack.clear();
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
                backup_path,
                batch_index,
                lighting,
            } => {
                self.busy = None;
                self.probe_active_backup = Some(backup_path.clone());
                let _ = self.snapshot.set_table(TableId::Lighting, &lighting);
                let _ = self.working.set_table(TableId::Lighting, &lighting);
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
                let _ = self.snapshot.set_table(TableId::Lighting, &lighting);
                let _ = self.working.set_table(TableId::Lighting, &lighting);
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
                    self.load_profile_from_path(&path);
                }
                DialogResult::ExportProfile { path, format } => {
                    self.export_profile_to_path(&path, format);
                }
                DialogResult::BackupDir(dir) => {
                    self.busy = Some(BusyProgress {
                        label: "Backing up all 5 tables...".to_owned(),
                        step: 0,
                        total: 40,
                    });
                    effects.push(AppEffect::Worker(WorkerCmd::BackupAll { dir }));
                }
                DialogResult::RestoreSource(source) => {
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
                DialogResult::Cancelled => {}
            },
            WorkerEvent::Error { title, detail } => {
                self.busy = None;
                if self.connection == ConnectionMode::Connecting {
                    self.connection = ConnectionMode::Disconnected;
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
                let cta = if self.skip_apply_confirm {
                    "Apply Changes"
                } else {
                    "Review & Apply"
                };
                self.push_toast(
                    ToastTone::Success,
                    format!("Loaded profile '{name}'"),
                    Some(format!("Staged in workspace — click {cta} to flash.")),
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
}
