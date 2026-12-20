//! Single-threaded background HID worker and non-blocking native file dialog helpers.
//!
//! All USB HID I/O, advisory `flock` waits, table validation/flashing, diagnostics,
//! and native `rfd` portal dialogs run off the `egui` UI thread and report results
//! back over `std::sync::mpsc` followed by `ctx.request_repaint()`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use c989m_core::{
    ApplyOptions, Brightness, DeviceMode, DeviceTables, FIRMWARE_TOTAL_PAGES, FirmwareError,
    FirmwareInspection, FirmwarePhase, FirmwareUpdateOpts, FirmwareUpdateReport, HidapiTransport,
    HostDiagnostics, MemoryDevice, PID_C989M, ProbeBatch, ProfileFormat, ProtocolError,
    RestoreReport, SharedFirmwareImage, SonixDevice, TableDevice, TableId, VID_SONIX, backup,
    diagnostics, diff, firmware, probe, validation,
};

use crate::state::{ConnectionMode, FirmwareInfo};

/// Commands dispatched from the UI thread to the serialized background HID worker.
#[derive(Debug, Clone)]
pub enum WorkerCmd {
    /// Attempt to open live C989M (`0c45:8006` `if00`) hardware and read all 5 tables.
    ///
    /// When `fallback_to_demo` is `true` (initial startup only), automatically falls back
    /// to offline Demo Mode if the keyboard is unplugged or `hidraw` permissions are missing.
    /// When `fallback_to_demo` is `false` (explicit user click), emits an `Error` and leaves
    /// any existing backend untouched.
    ConnectLive {
        /// Fall back to offline Demo Mode if live hardware cannot be opened/read.
        fallback_to_demo: bool,
    },
    /// Switch the active backend to offline Demo Mode (`MemoryDevice`).
    SwitchToDemo,
    /// Re-read all 5 onboard flash tables from the active device.
    ReadAll,
    /// Flash only tables whose bytes differ between `snapshot` and `working`.
    ApplyDiff {
        /// Authoritative device snapshot prior to staged edits.
        snapshot: Box<DeviceTables>,
        /// Staged working tables to commit.
        working: Box<DeviceTables>,
        /// Whether to read back and compare each written table after `04 f0` commit.
        verify_readback: bool,
    },
    /// Read all 5 tables from the active device and atomically write `.bin` backups to `dir`.
    BackupAll {
        /// Destination backup directory.
        dir: PathBuf,
    },
    /// Validate a backup directory or single `.bin` file and compute a dry-run restore preview.
    PreviewRestore {
        /// Backup directory or single `.bin` file.
        source: PathBuf,
        /// Whether unchanged tables should be marked for writing.
        force_all: bool,
    },
    /// Strictly validate and restore `.bin` backup table(s) to the active device.
    RestoreBackup {
        /// Backup directory or single `.bin` file.
        source: PathBuf,
        /// Optional subset of tables to restore (`None` = all discovered).
        tables: Option<Vec<TableId>>,
        /// Whether to flash unchanged tables too.
        force_all: bool,
        /// Whether to read back and verify each flashed table.
        verify_readback: bool,
    },
    /// Save an atomic `0x12` recovery backup and flash a 6-color LED verification batch.
    ProbeLight {
        /// Probe batch to illuminate.
        batch: ProbeBatch,
        /// Probe brightness (`1..=6`).
        brightness: Brightness,
        /// Recovery backup file path (`~/.cache/c989m/probe-restore-0x12.bin` or `.demo.bin`).
        backup_path: PathBuf,
        /// Active connection mode the backup path belongs to (guards Demo vs Live mixing).
        expected_mode: ConnectionMode,
    },
    /// Restore original `0x12` lighting from the probe recovery backup file.
    ProbeRestore {
        /// Recovery backup file path.
        backup_path: PathBuf,
        /// Active connection mode the backup path belongs to (guards Demo vs Live mixing).
        expected_mode: ConnectionMode,
    },
    /// Run read-only host USB / `udev` / `HID-BPF` environment checks off the UI thread.
    RunDiagnostics,
    /// Inspect a `.exe`, `.hex`, or `.bin` firmware container offline off the UI thread.
    InspectFirmware {
        /// Path to the candidate firmware file.
        path: PathBuf,
    },
    /// Drop any previously staged `64 KiB` firmware image owned by the worker thread.
    ClearStagedFirmware,
    /// Execute the 10-stage firmware update / BootROM recovery pipeline (or Demo simulation).
    StartFirmwareUpdate {
        /// Source firmware package path.
        path: PathBuf,
        /// Optional single-owner `64 KiB` image override (when `None`, uses worker-owned staged image).
        image: Option<SharedFirmwareImage>,
        /// Expected 16-bit LE halfword checksum (`0x7855` for `v1.82`).
        expected_checksum: u16,
        /// Preserve and restore 5 runtime tables after reboot (`false` = `--factory-defaults`).
        preserve_config: bool,
        /// Optional backup directory to restore after `0c45:7040` BootROM recovery.
        restore_from: Option<PathBuf>,
    },
    /// Retry programming directly in Mask-ROM ISP mode after an `SR-10` pre-`0x07` hold.
    RetryBootRomFlash {
        /// Optional single-owner `64 KiB` image override (when `None`, uses worker-owned staged image).
        image: Option<SharedFirmwareImage>,
        /// Expected 16-bit LE halfword checksum.
        expected_checksum: u16,
        /// Preserve and restore 5 runtime tables after reboot.
        preserve_config: bool,
        /// Pre-flash backup directory preserved on disk, if any.
        backup_dir: Option<PathBuf>,
    },
    /// Terminate the worker thread cleanly.
    Shutdown,
}

/// Asynchronous result returned from a non-blocking `rfd::FileDialog` helper thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogResult {
    /// User picked a `.toml` or `.json` profile file to import.
    ImportProfile(PathBuf),
    /// User chose a destination path to export the current workspace.
    ExportProfile {
        /// Target file path.
        path: PathBuf,
        /// Requested serialization format.
        format: ProfileFormat,
    },
    /// User picked a directory for saving all 5 `.bin` backup files.
    BackupDir(PathBuf),
    /// User picked a backup directory or `.bin` file to preview/restore.
    RestoreSource(PathBuf),
    /// User picked a `.exe`, `.hex`, or `.bin` firmware container to inspect.
    FirmwareFile(PathBuf),
    /// User picked a backup directory to restore after `0c45:7040` BootROM recovery.
    FirmwareRestoreDir(PathBuf),
    /// User dismissed the native file dialog without selecting a path.
    Cancelled,
}

/// Events emitted by the background HID worker (and dialog helper threads) to the UI thread.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum WorkerEvent {
    /// Chunk-level transfer progress update.
    Progress {
        /// Human-readable operation description.
        label: String,
        /// Completed step count.
        step: usize,
        /// Total step count.
        total: usize,
    },
    /// Device connection or full 5-table read succeeded.
    Connected {
        /// Active connection mode (`Live`, `BootRomRecovery`, or `Demo`).
        mode: ConnectionMode,
        /// Optional status detail (e.g. `/dev/hidraw3` or fallback reason).
        detail: Option<String>,
        /// Full 5-table device snapshot.
        tables: DeviceTables,
        /// Live/demo firmware version info (`None` when `mode == ConnectionMode::BootRomRecovery`).
        firmware: Option<FirmwareInfo>,
    },
    /// Previously connected live device disconnected mid-transaction.
    Disconnected {
        /// Human-readable disconnect detail.
        detail: String,
    },
    /// Staged diff apply completed.
    Applied {
        /// Tables flashed to hardware/demo memory.
        written: Vec<TableId>,
        /// Tables skipped because bytes already matched.
        skipped: Vec<TableId>,
        /// Updated authoritative tables after commit.
        tables: DeviceTables,
    },
    /// Multi-table apply committed one or more tables before failing on a later table.
    PartialApplied {
        /// Tables that successfully committed before the failure.
        written: Vec<TableId>,
        /// Authoritative device snapshot reflecting every table that actually committed.
        tables: DeviceTables,
        /// Short toast heading for the failing table.
        title: String,
        /// Error detail from the failing table.
        detail: String,
        /// Whether the failure disconnected the live backend.
        disconnected: bool,
    },
    /// Atomic 5-table `.bin` backup completed.
    BackupSaved {
        /// Destination backup directory.
        dir: PathBuf,
        /// Number of `.bin` files written.
        files: usize,
        /// Device snapshot read during backup.
        tables: DeviceTables,
    },
    /// Validated dry-run restore preview ready for user confirmation.
    RestorePreview(RestoreReport),
    /// Backup restore completed.
    Restored {
        /// Per-table restore outcomes.
        report: RestoreReport,
        /// Updated device tables after restore.
        tables: DeviceTables,
    },
    /// Matrix Probe batch was flashed after persisting the recovery backup.
    ProbeLit {
        /// Backend mode (`Live` or `Demo`) that owns `backup_path`.
        mode: ConnectionMode,
        /// Persisted recovery backup path.
        backup_path: PathBuf,
        /// 1-based batch index.
        batch_index: usize,
        /// Active probe lighting table payload (`1152` bytes).
        lighting: Vec<u8>,
    },
    /// Original lighting was restored from the probe recovery backup.
    ProbeRestored {
        /// `true` if flash write occurred, `false` if lighting already matched.
        wrote: bool,
        /// Restored `0x12` lighting payload (`1152` bytes).
        lighting: Vec<u8>,
    },
    /// Updated read-only host diagnostics snapshot.
    Diagnostics(HostDiagnostics),
    /// Result from a non-blocking native file dialog.
    Dialog(DialogResult),
    /// Offline `SR-7` firmware container inspection completed.
    FirmwareInspected {
        /// Inspected file path.
        path: PathBuf,
        /// Inspection report and whether the worker staged a valid `64 KiB` image, or error description.
        result: Result<(FirmwareInspection, bool), String>,
    },
    /// Real-time milestone and `1..=1,024` page progress update during firmware programming.
    FirmwarePhaseProgress {
        /// Active 6-step milestone phase.
        phase: FirmwarePhase,
        /// Completed `64 B` page index (`0..=1,024`).
        page: usize,
        /// Total `64 B` pages (`1,024`).
        total_pages: usize,
        /// On-disk pre-flash backup directory once written/selected.
        backup_dir: Option<PathBuf>,
    },
    /// `SR-10` pre-`0x07` checksum mismatch or post-erase transfer error holding MCU in BootROM.
    FirmwareHeldInBootRom {
        /// Expected 16-bit LE halfword checksum.
        expected_checksum: u16,
        /// Actual Mask-ROM checksum, if readable.
        actual_checksum: Option<u16>,
        /// Human-readable error detail.
        detail: String,
        /// Preserved pre-flash backup directory, if any.
        backup_dir: Option<PathBuf>,
    },
    /// Full 10-stage firmware update or BootROM recovery completed cleanly.
    FirmwareCompleted {
        /// Update execution summary report.
        report: FirmwareUpdateReport,
        /// Updated post-flash 5-table snapshot.
        tables: DeviceTables,
        /// Verified live/demo firmware version info after reboot.
        firmware: Option<FirmwareInfo>,
    },
    /// Recoverable error surfaced to the user as a toast.
    Error {
        /// Short toast heading.
        title: String,
        /// Detailed error reason.
        detail: String,
    },
}

#[cfg(test)]
struct TestSimIsp {
    host: firmware::SimulatedFirmwareHost,
    backup_dir: Option<PathBuf>,
    clear_faults_on_retry: bool,
}

enum ActiveBackend {
    Live {
        device: SonixDevice<HidapiTransport>,
        detail: String,
    },
    Demo {
        device: Box<MemoryDevice>,
        #[cfg(test)]
        sim_isp: Option<Box<TestSimIsp>>,
    },
}

impl ActiveBackend {
    fn demo(device: MemoryDevice) -> Self {
        Self::Demo {
            device: Box::new(device),
            #[cfg(test)]
            sim_isp: None,
        }
    }

    const fn mode(&self) -> ConnectionMode {
        match self {
            Self::Live { .. } => ConnectionMode::Live,
            Self::Demo { .. } => ConnectionMode::Demo,
        }
    }

    fn detail(&self) -> String {
        match self {
            Self::Live { detail, .. } => detail.clone(),
            Self::Demo { .. } => "Offline Demo Mode".to_owned(),
        }
    }

    fn read_all_with_progress(
        &mut self,
        on_progress: &mut dyn FnMut(TableId, usize, usize),
    ) -> Result<DeviceTables, ProtocolError> {
        match self {
            Self::Live { device, .. } => device.read_all_with_progress(on_progress),
            Self::Demo { device, .. } => device.read_all_with_progress(on_progress),
        }
    }

    fn write_table_with_progress(
        &mut self,
        table: TableId,
        payload: &[u8],
        verify_readback: bool,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), ProtocolError> {
        match self {
            Self::Live { device, .. } => {
                device.write_table_with_progress(table, payload, verify_readback, on_progress)
            }
            Self::Demo { device, .. } => {
                device.write_table_with_progress(table, payload, verify_readback, on_progress)
            }
        }
    }

    fn apply_restore(
        &mut self,
        source: &std::path::Path,
        tables: Option<&[TableId]>,
        opts: ApplyOptions,
    ) -> Result<RestoreReport, c989m_core::BackupError> {
        match self {
            Self::Live { device, .. } => backup::apply_restore(device, source, tables, opts),
            Self::Demo { device, .. } => {
                backup::apply_restore(device.as_mut(), source, tables, opts)
            }
        }
    }

    fn light_probe_batch(
        &mut self,
        batch: &ProbeBatch,
        brightness: Brightness,
        backup_path: &std::path::Path,
    ) -> Result<(PathBuf, [u8; 1152]), c989m_core::ProbeError> {
        match self {
            Self::Live { device, .. } => {
                probe::light_probe_batch(device, batch, brightness, backup_path)
            }
            Self::Demo { device, .. } => {
                probe::light_probe_batch(device.as_mut(), batch, brightness, backup_path)
            }
        }
    }

    fn restore_probe_lighting(
        &mut self,
        backup_path: &std::path::Path,
        remove_backup: bool,
    ) -> Result<(bool, [u8; 1152]), c989m_core::ProbeError> {
        match self {
            Self::Live { device, .. } => {
                probe::restore_probe_lighting(device, backup_path, remove_backup)
            }
            Self::Demo { device, .. } => {
                probe::restore_probe_lighting(device.as_mut(), backup_path, remove_backup)
            }
        }
    }
}

/// Handle to the serialized background HID worker thread and non-blocking dialog spawners.
pub struct HidWorker {
    cmd_tx: Sender<WorkerCmd>,
    event_rx: Receiver<WorkerEvent>,
    event_tx: Sender<WorkerEvent>,
    repaint: Arc<dyn Fn() + Send + Sync>,
    shutdown_done_rx: Receiver<()>,
    join_handle: Option<JoinHandle<()>>,
}

impl HidWorker {
    /// Spawn the background HID worker hooked up to `egui::Context::request_repaint()`.
    pub fn spawn(ctx: egui::Context) -> Self {
        let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            ctx.request_repaint();
        });
        Self::spawn_inner(None, repaint)
    }

    /// Spawn a headless worker preloaded with a custom [`MemoryDevice`] for deterministic tests.
    #[cfg(test)]
    pub fn spawn_headless_demo(device: MemoryDevice) -> Self {
        let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        Self::spawn_inner(Some(ActiveBackend::demo(device)), repaint)
    }

    /// Spawn a headless worker backed by a wire-accurate [`c989m_core::MockIspTransport`]
    /// (covering hot Runtime, cold `0c45:7040` BootROM, and `SR-10` `HeldInBootRom` faults with zero `/dev/hidraw*`).
    #[cfg(test)]
    pub fn spawn_headless_simulated_isp(
        isp: c989m_core::MockIspTransport,
        tables: Option<DeviceTables>,
        backup_dir: Option<PathBuf>,
        clear_faults_on_retry: bool,
    ) -> Self {
        let mem_tables = tables.clone().unwrap_or_else(DeviceTables::demo_baseline);
        let host = firmware::SimulatedFirmwareHost::with_isp(isp, tables);
        let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        Self::spawn_inner(
            Some(ActiveBackend::Demo {
                device: Box::new(MemoryDevice::new(mem_tables)),
                sim_isp: Some(Box::new(TestSimIsp {
                    host,
                    backup_dir,
                    clear_faults_on_retry,
                })),
            }),
            repaint,
        )
    }

    fn spawn_inner(
        initial_backend: Option<ActiveBackend>,
        repaint: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (event_tx, event_rx) = mpsc::channel::<WorkerEvent>();
        let (shutdown_done_tx, shutdown_done_rx) = mpsc::channel::<()>();

        let worker_tx = event_tx.clone();
        let worker_repaint = Arc::clone(&repaint);

        let join_handle = thread::Builder::new()
            .name("c989m-hid-worker".to_owned())
            .spawn(move || {
                worker_loop(initial_backend, &cmd_rx, &worker_tx, &worker_repaint);
                let _ = shutdown_done_tx.send(());
            })
            .ok();

        Self {
            cmd_tx,
            event_rx,
            event_tx,
            repaint,
            shutdown_done_rx,
            join_handle,
        }
    }

    /// Enqueue a [`WorkerCmd`] without blocking the UI thread.
    pub fn send(&self, cmd: WorkerCmd) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// Drain all pending [`WorkerEvent`]s produced since the last frame.
    pub fn drain_events(&self) -> Vec<WorkerEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        events
    }

    /// Receive the next event with a timeout (used in headless worker unit tests).
    #[cfg(test)]
    pub fn recv_timeout(&self, timeout: std::time::Duration) -> Option<WorkerEvent> {
        self.event_rx.recv_timeout(timeout).ok()
    }

    /// Spawn a non-blocking native file picker to import a `.toml` or `.json` profile.
    pub fn spawn_import_profile_dialog(&self) {
        let tx = self.event_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        let _ = thread::Builder::new()
            .name("c989m-dlg-import".to_owned())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Import Cloud Nine C989M Profile")
                    .add_filter("C989M Profiles", &["toml", "json"])
                    .pick_file();
                let res = picked.map_or(DialogResult::Cancelled, DialogResult::ImportProfile);
                emit_event(&tx, &repaint, WorkerEvent::Dialog(res));
            });
    }

    /// Spawn a non-blocking native save dialog to export the current workspace.
    pub fn spawn_export_profile_dialog(&self, format: ProfileFormat, default_name: String) {
        let tx = self.event_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        let _ = thread::Builder::new()
            .name("c989m-dlg-export".to_owned())
            .spawn(move || {
                let ext = format.extension();
                let filter_label = match format {
                    ProfileFormat::Toml => "TOML Profile",
                    ProfileFormat::Json => "JSON Profile",
                };
                let filename = format!("{default_name}.{ext}");
                let picked = rfd::FileDialog::new()
                    .set_title("Export Cloud Nine C989M Profile")
                    .set_file_name(&filename)
                    .add_filter(filter_label, &[ext])
                    .save_file();
                let res = picked.map_or(DialogResult::Cancelled, |mut path| {
                    if path.extension().is_none() {
                        path.set_extension(ext);
                    }
                    DialogResult::ExportProfile { path, format }
                });
                emit_event(&tx, &repaint, WorkerEvent::Dialog(res));
            });
    }

    /// Spawn a non-blocking native folder picker to dump all 5 `.bin` backup files.
    pub fn spawn_backup_dir_dialog(&self) {
        let tx = self.event_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        let _ = thread::Builder::new()
            .name("c989m-dlg-backup".to_owned())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Select Folder for 5-Table Backup (.bin)")
                    .pick_folder();
                let res = picked.map_or(DialogResult::Cancelled, DialogResult::BackupDir);
                emit_event(&tx, &repaint, WorkerEvent::Dialog(res));
            });
    }

    /// Spawn a non-blocking native folder picker to select a `.bin` backup directory to restore.
    pub fn spawn_restore_source_dialog(&self) {
        let tx = self.event_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        let _ = thread::Builder::new()
            .name("c989m-dlg-restore".to_owned())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Select Backup Directory to Restore")
                    .pick_folder();
                let res = picked.map_or(DialogResult::Cancelled, DialogResult::RestoreSource);
                emit_event(&tx, &repaint, WorkerEvent::Dialog(res));
            });
    }

    /// Spawn a non-blocking native file picker to select a `.exe`, `.hex`, or `.bin` firmware image.
    pub fn spawn_firmware_file_dialog(&self) {
        let tx = self.event_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        let _ = thread::Builder::new()
            .name("c989m-dlg-fw-file".to_owned())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Select Cloud Nine C989M Firmware Package")
                    .add_filter("Firmware (*.exe, *.hex, *.bin)", &["exe", "hex", "bin"])
                    .pick_file();
                let res = picked.map_or(DialogResult::Cancelled, DialogResult::FirmwareFile);
                emit_event(&tx, &repaint, WorkerEvent::Dialog(res));
            });
    }

    /// Spawn a non-blocking native folder picker to select an optional post-recovery backup folder.
    pub fn spawn_firmware_restore_dir_dialog(&self) {
        let tx = self.event_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        let _ = thread::Builder::new()
            .name("c989m-dlg-fw-restore".to_owned())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Select Pre-Flash Backup Folder to Restore After Recovery")
                    .pick_folder();
                let res = picked.map_or(DialogResult::Cancelled, DialogResult::FirmwareRestoreDir);
                emit_event(&tx, &repaint, WorkerEvent::Dialog(res));
            });
    }
}

impl Drop for HidWorker {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(WorkerCmd::Shutdown);
        // Bounded wait so a worker stalled on a 5 s flock/USB transfer never freezes UI close.
        if self
            .shutdown_done_rx
            .recv_timeout(std::time::Duration::from_millis(250))
            .is_ok()
            && let Some(handle) = self.join_handle.take()
        {
            let _ = handle.join();
        }
    }
}

fn emit_event(tx: &Sender<WorkerEvent>, repaint: &Arc<dyn Fn() + Send + Sync>, event: WorkerEvent) {
    let _ = tx.send(event);
    repaint();
}

const TOTAL_ALL_CHUNKS: usize = 40;

fn read_all_emitting_progress(
    backend: &mut ActiveBackend,
    label_prefix: &str,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) -> Result<DeviceTables, ProtocolError> {
    let mut completed = 0usize;
    let mut last_table: Option<TableId> = None;
    let mut last_table_chunks = 0usize;

    backend.read_all_with_progress(&mut |table, step, total| {
        if last_table != Some(table) {
            if last_table.is_some() {
                completed += last_table_chunks;
            }
            last_table = Some(table);
            last_table_chunks = total;
        }
        emit_event(
            tx,
            repaint,
            WorkerEvent::Progress {
                label: format!("{label_prefix} {}...", table.name()),
                step: (completed + step).min(TOTAL_ALL_CHUNKS),
                total: TOTAL_ALL_CHUNKS,
            },
        );
    })
}

fn handle_protocol_error(
    backend: &mut Option<ActiveBackend>,
    err: &ProtocolError,
    title: &str,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    if matches!(err, ProtocolError::Disconnected(_)) {
        *backend = None;
        emit_event(
            tx,
            repaint,
            WorkerEvent::Disconnected {
                detail: err.to_string(),
            },
        );
    } else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: title.to_owned(),
                detail: err.to_string(),
            },
        );
    }
}

#[allow(clippy::too_many_lines)]
fn worker_loop(
    mut backend: Option<ActiveBackend>,
    cmd_rx: &Receiver<WorkerCmd>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let mut staged_image: Option<SharedFirmwareImage> = None;

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            WorkerCmd::ConnectLive { fallback_to_demo } => {
                handle_connect_live(&mut backend, fallback_to_demo, tx, repaint);
            }
            WorkerCmd::SwitchToDemo => handle_switch_to_demo(&mut backend, tx, repaint),
            WorkerCmd::ReadAll => handle_read_all(&mut backend, tx, repaint),
            WorkerCmd::ApplyDiff {
                snapshot,
                working,
                verify_readback,
            } => handle_apply_diff(
                &mut backend,
                &snapshot,
                &working,
                verify_readback,
                tx,
                repaint,
            ),
            WorkerCmd::BackupAll { dir } => handle_backup_all(&mut backend, &dir, tx, repaint),
            WorkerCmd::PreviewRestore { source, force_all } => {
                handle_preview_restore(&mut backend, &source, force_all, tx, repaint);
            }
            WorkerCmd::RestoreBackup {
                source,
                tables,
                force_all,
                verify_readback,
            } => handle_restore_backup(
                &mut backend,
                &source,
                tables.as_deref(),
                force_all,
                verify_readback,
                tx,
                repaint,
            ),
            WorkerCmd::ProbeLight {
                batch,
                brightness,
                backup_path,
                expected_mode,
            } => handle_probe_light(
                &mut backend,
                &batch,
                brightness,
                &backup_path,
                expected_mode,
                tx,
                repaint,
            ),
            WorkerCmd::ProbeRestore {
                backup_path,
                expected_mode,
            } => {
                handle_probe_restore(&mut backend, &backup_path, expected_mode, tx, repaint);
            }
            WorkerCmd::RunDiagnostics => {
                let diag = diagnostics::run_diagnostics();
                emit_event(tx, repaint, WorkerEvent::Diagnostics(diag));
            }
            WorkerCmd::InspectFirmware { path } => {
                handle_inspect_firmware(path, &mut staged_image, tx, repaint);
            }
            WorkerCmd::ClearStagedFirmware => {
                staged_image = None;
            }
            WorkerCmd::StartFirmwareUpdate {
                path,
                image,
                expected_checksum,
                preserve_config,
                restore_from,
            } => dispatch_staged_start_firmware(
                &mut backend,
                &mut staged_image,
                &path,
                image,
                expected_checksum,
                preserve_config,
                restore_from.as_deref(),
                tx,
                repaint,
            ),
            WorkerCmd::RetryBootRomFlash {
                image,
                expected_checksum,
                preserve_config,
                backup_dir,
            } => dispatch_staged_retry_firmware(
                &mut backend,
                &mut staged_image,
                image,
                expected_checksum,
                preserve_config,
                backup_dir.as_deref(),
                tx,
                repaint,
            ),
            WorkerCmd::Shutdown => break,
        }
    }
}

fn handle_inspect_firmware(
    path: PathBuf,
    staged_image: &mut Option<SharedFirmwareImage>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let result = match firmware::inspect_firmware_file(&path, false) {
        Ok((insp, maybe_img)) => {
            let ready = maybe_img.is_some();
            *staged_image = maybe_img;
            Ok((insp, ready))
        }
        Err(err) => {
            *staged_image = None;
            Err(err.to_string())
        }
    };
    emit_event(tx, repaint, WorkerEvent::FirmwareInspected { path, result });
}

#[allow(clippy::too_many_arguments)]
fn dispatch_staged_start_firmware(
    backend: &mut Option<ActiveBackend>,
    staged_image: &mut Option<SharedFirmwareImage>,
    path: &std::path::Path,
    override_image: Option<SharedFirmwareImage>,
    expected_checksum: u16,
    preserve_config: bool,
    restore_from: Option<&std::path::Path>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    if let Some(img) = override_image {
        *staged_image = Some(img);
    }
    if let Some(img) = staged_image.as_ref() {
        handle_start_firmware_update(
            backend,
            path,
            img,
            expected_checksum,
            preserve_config,
            restore_from,
            tx,
            repaint,
        );
    } else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Firmware Update Failed".to_owned(),
                detail: "No validated firmware image is staged on the worker.".to_owned(),
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_staged_retry_firmware(
    backend: &mut Option<ActiveBackend>,
    staged_image: &mut Option<SharedFirmwareImage>,
    override_image: Option<SharedFirmwareImage>,
    expected_checksum: u16,
    preserve_config: bool,
    backup_dir: Option<&std::path::Path>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    if let Some(img) = override_image {
        *staged_image = Some(img);
    }
    if let Some(img) = staged_image.as_ref() {
        handle_retry_bootrom_flash(
            backend,
            img,
            expected_checksum,
            preserve_config,
            backup_dir,
            tx,
            repaint,
        );
    } else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "BootROM Retry Failed".to_owned(),
                detail: "No validated firmware image is staged on the worker.".to_owned(),
            },
        );
    }
}

const fn normalize_firmware_page_progress(phase: FirmwarePhase, step: usize) -> (usize, usize) {
    match phase {
        FirmwarePhase::BackingUpTables
        | FirmwarePhase::EnteringIsp
        | FirmwarePhase::HandshakingAndErasing => (0, FIRMWARE_TOTAL_PAGES),
        FirmwarePhase::Programming => {
            let page = if step > FIRMWARE_TOTAL_PAGES {
                FIRMWARE_TOTAL_PAGES
            } else {
                step
            };
            (page, FIRMWARE_TOTAL_PAGES)
        }
        FirmwarePhase::VerifyingChecksum | FirmwarePhase::RebootingAndRestoring => {
            (FIRMWARE_TOTAL_PAGES, FIRMWARE_TOTAL_PAGES)
        }
    }
}

const fn firmware_info_from_report(report: &FirmwareUpdateReport) -> Option<FirmwareInfo> {
    let bcd = match report.verified_version {
        Some(v) => Some(v),
        None => report.target_version,
    };
    match bcd {
        Some(version) => Some(FirmwareInfo {
            bcd_version: version,
            usb_bcd: Some(version),
            vid: VID_SONIX,
            pid: PID_C989M,
        }),
        None => None,
    }
}

fn query_live_firmware_info(dev: &mut SonixDevice<HidapiTransport>) -> Option<FirmwareInfo> {
    dev.read_device_info()
        .ok()
        .map(FirmwareInfo::from_report)
        .or_else(|| {
            dev.transport().usb_bcd_device().map(|bcd| FirmwareInfo {
                bcd_version: bcd,
                usb_bcd: Some(bcd),
                vid: VID_SONIX,
                pid: PID_C989M,
            })
        })
}

fn verify_expected_image_checksum(
    image: &SharedFirmwareImage,
    expected_checksum: u16,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) -> bool {
    let actual = firmware::halfword_checksum16(image.as_ref());
    if actual != expected_checksum {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Firmware Checksum Mismatch".to_owned(),
                detail: format!(
                    "Staged image halfword checksum 0x{actual:04X} differs from expected 0x{expected_checksum:04X}; aborting before ISP."
                ),
            },
        );
        return false;
    }
    true
}

fn emit_firmware_error(
    err: &FirmwareError,
    fallback_title: &str,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    if let FirmwareError::HeldInBootRom {
        expected_checksum,
        actual_checksum,
        detail,
        backup_dir,
    } = err
    {
        emit_event(
            tx,
            repaint,
            WorkerEvent::FirmwareHeldInBootRom {
                expected_checksum: *expected_checksum,
                actual_checksum: *actual_checksum,
                detail: detail.clone(),
                backup_dir: backup_dir.clone(),
            },
        );
    } else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: fallback_title.to_owned(),
                detail: err.to_string(),
            },
        );
    }
}

fn reconnect_live_after_firmware(
    backend: &mut Option<ActiveBackend>,
    report: FirmwareUpdateReport,
    image: &SharedFirmwareImage,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let fallback_tables = || {
        firmware::factory_tables_from_image(image.as_ref())
            .unwrap_or_else(|_| DeviceTables::demo_baseline())
    };
    if let Ok(transport) = HidapiTransport::open() {
        let detail = transport
            .device_path()
            .map_or_else(|| "Live USB HID (0c45:8006)".to_owned(), str::to_owned);
        let mut dev = SonixDevice::new(transport);
        let fw_info =
            query_live_firmware_info(&mut dev).or_else(|| firmware_info_from_report(&report));
        let tables = dev.read_all().unwrap_or_else(|_| fallback_tables());
        *backend = Some(ActiveBackend::Live {
            device: dev,
            detail,
        });
        emit_event(
            tx,
            repaint,
            WorkerEvent::FirmwareCompleted {
                report,
                tables,
                firmware: fw_info,
            },
        );
    } else {
        *backend = None;
        let fw_info = firmware_info_from_report(&report);
        emit_event(
            tx,
            repaint,
            WorkerEvent::FirmwareCompleted {
                report,
                tables: fallback_tables(),
                firmware: fw_info,
            },
        );
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn run_test_sim_isp_firmware(
    sim: &mut TestSimIsp,
    device: &mut MemoryDevice,
    is_retry: bool,
    image: &SharedFirmwareImage,
    opts: &FirmwareUpdateOpts,
    err_title: &str,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    if is_retry {
        sim.host.resume_in_bootrom();
        if sim.clear_faults_on_retry {
            sim.host.isp_transport_mut().corrupt_completion_checksum = false;
            sim.host.isp_transport_mut().fail_at_chunk = None;
        }
    }
    let backup_override = if is_retry {
        None
    } else {
        sim.backup_dir.clone()
    };
    let progress_dir = backup_override
        .clone()
        .or_else(|| opts.restore_from.clone());
    let res = firmware::run_firmware_update(
        &mut sim.host,
        image.as_ref(),
        opts,
        backup_override.as_deref(),
        &mut |phase, step, _total| {
            let (page, total_pages) = normalize_firmware_page_progress(phase, step);
            emit_event(
                tx,
                repaint,
                WorkerEvent::FirmwarePhaseProgress {
                    phase,
                    page,
                    total_pages,
                    backup_dir: progress_dir.clone(),
                },
            );
        },
    );
    match res {
        Ok(report) => {
            let final_tables = sim
                .host
                .runtime_tables()
                .cloned()
                .unwrap_or_else(|| device.tables().clone());
            *device = MemoryDevice::new(final_tables.clone());
            let fw_info =
                firmware_info_from_report(&report).or_else(|| Some(FirmwareInfo::demo_v1_82()));
            emit_event(
                tx,
                repaint,
                WorkerEvent::FirmwareCompleted {
                    report,
                    tables: final_tables,
                    firmware: fw_info,
                },
            );
        }
        Err(err) => emit_firmware_error(&err, err_title, tx, repaint),
    }
}

#[allow(clippy::too_many_arguments)]
fn try_run_demo_firmware(
    backend: &mut Option<ActiveBackend>,
    start_mode: DeviceMode,
    is_retry: bool,
    image: &SharedFirmwareImage,
    opts: &FirmwareUpdateOpts,
    err_title: &str,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) -> bool {
    let Some(ActiveBackend::Demo {
        device,
        #[cfg(test)]
        sim_isp,
    }) = backend.as_mut()
    else {
        return false;
    };

    #[cfg(test)]
    if let Some(sim) = sim_isp.as_mut() {
        run_test_sim_isp_firmware(sim, device, is_retry, image, opts, err_title, tx, repaint);
        return true;
    }
    #[cfg(not(test))]
    let _ = is_retry;

    let progress_dir = opts.restore_from.clone();
    let sim_res = firmware::simulate_firmware_update(
        start_mode,
        device.tables(),
        image.as_ref(),
        opts,
        None,
        &mut |phase, step, _total| {
            let (page, total_pages) = normalize_firmware_page_progress(phase, step);
            emit_event(
                tx,
                repaint,
                WorkerEvent::FirmwarePhaseProgress {
                    phase,
                    page,
                    total_pages,
                    backup_dir: progress_dir.clone(),
                },
            );
        },
    );
    match sim_res {
        Ok((report, maybe_tables)) => {
            let final_tables = maybe_tables.unwrap_or_else(|| device.tables().clone());
            **device = MemoryDevice::new(final_tables.clone());
            let fw_info =
                firmware_info_from_report(&report).or_else(|| Some(FirmwareInfo::demo_v1_82()));
            emit_event(
                tx,
                repaint,
                WorkerEvent::FirmwareCompleted {
                    report,
                    tables: final_tables,
                    firmware: fw_info,
                },
            );
        }
        Err(err) => emit_firmware_error(&err, err_title, tx, repaint),
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn handle_start_firmware_update(
    backend: &mut Option<ActiveBackend>,
    path: &std::path::Path,
    image: &SharedFirmwareImage,
    expected_checksum: u16,
    preserve_config: bool,
    restore_from: Option<&std::path::Path>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    if !verify_expected_image_checksum(image, expected_checksum, tx, repaint) {
        return;
    }

    let opts = FirmwareUpdateOpts {
        factory_defaults: !preserve_config && restore_from.is_none(),
        restore_from: restore_from.map(std::path::Path::to_path_buf),
        allow_custom_firmware: false,
        dry_run: false,
    };

    if try_run_demo_firmware(
        backend,
        DeviceMode::Runtime,
        false,
        image,
        &opts,
        "Firmware Simulation Failed",
        tx,
        repaint,
    ) {
        return;
    }

    let was_live = matches!(backend, Some(ActiveBackend::Live { .. }));
    // Release any open runtime hidraw handle before LiveFirmwareHost acquires c989mctl.lock & if00.
    *backend = None;

    let live_backup_dir = if was_live {
        backup::new_fw_backup_dir()
    } else {
        None
    };
    let progress_dir = live_backup_dir
        .clone()
        .or_else(|| opts.restore_from.clone());

    let res = firmware::update_firmware_live(
        image.as_ref(),
        &opts,
        live_backup_dir.as_deref(),
        &mut |phase, step, _total| {
            let (page, total_pages) = normalize_firmware_page_progress(phase, step);
            emit_event(
                tx,
                repaint,
                WorkerEvent::FirmwarePhaseProgress {
                    phase,
                    page,
                    total_pages,
                    backup_dir: progress_dir.clone(),
                },
            );
        },
    );

    match res {
        Ok(report) => reconnect_live_after_firmware(backend, report, image, tx, repaint),
        Err(err) => {
            if was_live
                && !matches!(err, FirmwareError::HeldInBootRom { .. })
                && let Ok(transport) = HidapiTransport::open()
            {
                let detail = transport
                    .device_path()
                    .map_or_else(|| "Live USB HID (0c45:8006)".to_owned(), str::to_owned);
                *backend = Some(ActiveBackend::Live {
                    device: SonixDevice::new(transport),
                    detail,
                });
            }
            let file_label = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("firmware");
            let title = format!("Firmware Update Failed ({file_label})");
            emit_firmware_error(&err, &title, tx, repaint);
        }
    }
}

fn handle_retry_bootrom_flash(
    backend: &mut Option<ActiveBackend>,
    image: &SharedFirmwareImage,
    expected_checksum: u16,
    preserve_config: bool,
    backup_dir: Option<&std::path::Path>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    if !verify_expected_image_checksum(image, expected_checksum, tx, repaint) {
        return;
    }

    let opts = FirmwareUpdateOpts {
        factory_defaults: !preserve_config,
        restore_from: backup_dir.map(std::path::Path::to_path_buf),
        allow_custom_firmware: false,
        dry_run: false,
    };
    if try_run_demo_firmware(
        backend,
        DeviceMode::BootRomRecovery,
        true,
        image,
        &opts,
        "BootROM Retry Failed",
        tx,
        repaint,
    ) {
        return;
    }

    let progress_dir = opts.restore_from.clone();
    *backend = None;
    let res =
        firmware::retry_bootrom_flash_live(image.as_ref(), &opts, &mut |phase, step, _total| {
            let (page, total_pages) = normalize_firmware_page_progress(phase, step);
            emit_event(
                tx,
                repaint,
                WorkerEvent::FirmwarePhaseProgress {
                    phase,
                    page,
                    total_pages,
                    backup_dir: progress_dir.clone(),
                },
            );
        });

    match res {
        Ok(report) => reconnect_live_after_firmware(backend, report, image, tx, repaint),
        Err(err) => emit_firmware_error(&err, "BootROM Retry Failed", tx, repaint),
    }
}

fn activate_demo_fallback(
    backend: &mut Option<ActiveBackend>,
    reason: String,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let demo = MemoryDevice::demo();
    let tables = demo.tables().clone();
    *backend = Some(ActiveBackend::demo(demo));
    emit_event(
        tx,
        repaint,
        WorkerEvent::Connected {
            mode: ConnectionMode::Demo,
            detail: Some(reason),
            tables,
            firmware: Some(FirmwareInfo::demo_v1_82()),
        },
    );
}

fn handle_connect_live(
    backend: &mut Option<ActiveBackend>,
    fallback_to_demo: bool,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    match HidapiTransport::discover() {
        Ok(transport) if transport.mode() == DeviceMode::BootRomRecovery => {
            let detail = transport.device_path().map_or_else(
                || "BootROM ISP Recovery (0c45:7040)".to_owned(),
                |p| format!("{p} (BootROM ISP 0c45:7040)"),
            );
            *backend = None;
            emit_event(
                tx,
                repaint,
                WorkerEvent::Connected {
                    mode: ConnectionMode::BootRomRecovery,
                    detail: Some(detail),
                    tables: DeviceTables::demo_baseline(),
                    firmware: None,
                },
            );
        }
        Ok(transport) => {
            let detail = transport
                .device_path()
                .map_or_else(|| "Live USB HID (0c45:8006)".to_owned(), str::to_owned);
            let mut dev = SonixDevice::new(transport);
            let fw_info = query_live_firmware_info(&mut dev);
            let mut live = ActiveBackend::Live {
                device: dev,
                detail: detail.clone(),
            };
            match read_all_emitting_progress(&mut live, "Reading", tx, repaint) {
                Ok(tables) => {
                    *backend = Some(live);
                    emit_event(
                        tx,
                        repaint,
                        WorkerEvent::Connected {
                            mode: ConnectionMode::Live,
                            detail: Some(detail),
                            tables,
                            firmware: fw_info,
                        },
                    );
                }
                Err(err) => {
                    if fallback_to_demo {
                        activate_demo_fallback(
                            backend,
                            format!("Demo Mode (live read failed: {err})"),
                            tx,
                            repaint,
                        );
                    } else {
                        emit_event(
                            tx,
                            repaint,
                            WorkerEvent::Error {
                                title: "Live Connect Failed".to_owned(),
                                detail: err.to_string(),
                            },
                        );
                    }
                }
            }
        }
        Err(err) => {
            if fallback_to_demo {
                let fallback_reason = match &err {
                    ProtocolError::DeviceNotFound => {
                        "Demo Mode (C989M not detected on USB)".to_owned()
                    }
                    ProtocolError::PermissionDenied(_) => {
                        "Demo Mode (hidraw permission denied — check Setup)".to_owned()
                    }
                    other => format!("Demo Mode ({other})"),
                };
                activate_demo_fallback(backend, fallback_reason, tx, repaint);
            } else {
                emit_event(
                    tx,
                    repaint,
                    WorkerEvent::Error {
                        title: "Live Hardware Unavailable".to_owned(),
                        detail: err.to_string(),
                    },
                );
            }
        }
    }
}

fn handle_switch_to_demo(
    backend: &mut Option<ActiveBackend>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let demo = MemoryDevice::demo();
    let tables = demo.tables().clone();
    *backend = Some(ActiveBackend::demo(demo));
    emit_event(
        tx,
        repaint,
        WorkerEvent::Connected {
            mode: ConnectionMode::Demo,
            detail: Some("Offline Demo Mode".to_owned()),
            tables,
            firmware: Some(FirmwareInfo::demo_v1_82()),
        },
    );
}

fn handle_read_all(
    backend: &mut Option<ActiveBackend>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let Some(active) = backend.as_mut() else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "No Active Device".to_owned(),
                detail: "Connect to the C989M or switch to Demo Mode first.".to_owned(),
            },
        );
        return;
    };

    let mode = active.mode();
    let detail = Some(active.detail());
    let firmware = match active {
        ActiveBackend::Live { device, .. } => query_live_firmware_info(device),
        ActiveBackend::Demo { .. } => Some(FirmwareInfo::demo_v1_82()),
    };
    match read_all_emitting_progress(active, "Reading", tx, repaint) {
        Ok(tables) => emit_event(
            tx,
            repaint,
            WorkerEvent::Connected {
                mode,
                detail,
                tables,
                firmware,
            },
        ),
        Err(err) => handle_protocol_error(backend, &err, "Device Read Failed", tx, repaint),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_apply_write_failure(
    backend: &mut Option<ActiveBackend>,
    table: TableId,
    written: Vec<TableId>,
    updated_tables: DeviceTables,
    err: &ProtocolError,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let title = format!("Flash Failed ({})", table.name());
    if written.is_empty() {
        handle_protocol_error(backend, err, &title, tx, repaint);
    } else {
        let disconnected = matches!(err, ProtocolError::Disconnected(_));
        if disconnected {
            *backend = None;
        }
        emit_event(
            tx,
            repaint,
            WorkerEvent::PartialApplied {
                written,
                tables: updated_tables,
                title,
                detail: err.to_string(),
                disconnected,
            },
        );
    }
}

fn handle_apply_diff(
    backend: &mut Option<ActiveBackend>,
    snapshot: &DeviceTables,
    working: &DeviceTables,
    verify_readback: bool,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let Some(active) = backend.as_mut() else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "No Active Device".to_owned(),
                detail: "Connect to the C989M or switch to Demo Mode before flashing.".to_owned(),
            },
        );
        return;
    };

    let device_diff = diff::diff_device(snapshot, working);
    let mut to_write = Vec::new();
    let mut skipped = Vec::new();
    for td in &device_diff.tables {
        if td.changed {
            to_write.push(td.table);
        } else {
            skipped.push(td.table);
        }
    }

    if to_write.is_empty() {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Applied {
                written: Vec::new(),
                skipped,
                tables: snapshot.clone(),
            },
        );
        return;
    }

    // Pre-flight structural validation of ALL changed tables BEFORE any write.
    for &table in &to_write {
        let res = validation::validate_table(table, working.table(table));
        if !res.valid {
            emit_event(
                tx,
                repaint,
                WorkerEvent::Error {
                    title: format!("Validation Failed ({})", table.name()),
                    detail: res.errors.join("; "),
                },
            );
            return;
        }
    }

    let total_chunks: usize = to_write
        .iter()
        .map(|t| usize::from(t.spec().chunks))
        .sum::<usize>()
        .max(1);

    let mut completed_chunks = 0usize;
    let mut written = Vec::with_capacity(to_write.len());
    let mut updated_tables = snapshot.clone();

    for &table in &to_write {
        let payload = working.table(table);
        let table_chunks = usize::from(table.spec().chunks);
        let write_res =
            active.write_table_with_progress(table, payload, verify_readback, &mut |step, _| {
                emit_event(
                    tx,
                    repaint,
                    WorkerEvent::Progress {
                        label: format!("Flashing {}...", table.name()),
                        step: (completed_chunks + step).min(total_chunks),
                        total: total_chunks,
                    },
                );
            });

        match write_res {
            Ok(()) => {
                completed_chunks += table_chunks;
                let _ = updated_tables.set_table(table, payload);
                written.push(table);
            }
            Err(err) => {
                emit_apply_write_failure(
                    backend,
                    table,
                    written,
                    updated_tables,
                    &err,
                    tx,
                    repaint,
                );
                return;
            }
        }
    }

    emit_event(
        tx,
        repaint,
        WorkerEvent::Applied {
            written,
            skipped,
            tables: updated_tables,
        },
    );
}

fn handle_backup_all(
    backend: &mut Option<ActiveBackend>,
    dir: &std::path::Path,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let Some(active) = backend.as_mut() else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Backup Failed".to_owned(),
                detail: "No active device connected.".to_owned(),
            },
        );
        return;
    };

    let tables = match read_all_emitting_progress(active, "Backing up", tx, repaint) {
        Ok(t) => t,
        Err(err) => {
            handle_protocol_error(backend, &err, "Backup Read Failed", tx, repaint);
            return;
        }
    };

    match backup::write_backup(&tables, dir) {
        Ok(paths) => emit_event(
            tx,
            repaint,
            WorkerEvent::BackupSaved {
                dir: dir.to_path_buf(),
                files: paths.len(),
                tables,
            },
        ),
        Err(err) => emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Backup Write Failed".to_owned(),
                detail: err.to_string(),
            },
        ),
    }
}

fn handle_preview_restore(
    backend: &mut Option<ActiveBackend>,
    source: &std::path::Path,
    force_all: bool,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let Some(active) = backend.as_mut() else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Restore Preview Failed".to_owned(),
                detail: "No active device connected.".to_owned(),
            },
        );
        return;
    };

    emit_event(
        tx,
        repaint,
        WorkerEvent::Progress {
            label: "Validating backup files...".to_owned(),
            step: 0,
            total: 1,
        },
    );

    let opts = ApplyOptions {
        dry_run: true,
        verify_readback: false,
        force_all,
    };
    match active.apply_restore(source, None, opts) {
        Ok(report) => emit_event(tx, repaint, WorkerEvent::RestorePreview(report)),
        Err(c989m_core::BackupError::Protocol(perr)) => {
            handle_protocol_error(backend, &perr, "Restore Preview Failed", tx, repaint);
        }
        Err(err) => emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Backup Validation Failed".to_owned(),
                detail: err.to_string(),
            },
        ),
    }
}

fn handle_restore_backup(
    backend: &mut Option<ActiveBackend>,
    source: &std::path::Path,
    tables: Option<&[TableId]>,
    force_all: bool,
    verify_readback: bool,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let Some(active) = backend.as_mut() else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Restore Failed".to_owned(),
                detail: "No active device connected.".to_owned(),
            },
        );
        return;
    };

    emit_event(
        tx,
        repaint,
        WorkerEvent::Progress {
            label: "Restoring validated backup...".to_owned(),
            step: 0,
            total: 2,
        },
    );

    let opts = ApplyOptions {
        dry_run: false,
        verify_readback,
        force_all,
    };

    let report = match active.apply_restore(source, tables, opts) {
        Ok(r) => r,
        Err(c989m_core::BackupError::Protocol(perr)) => {
            handle_protocol_error(backend, &perr, "Backup Restore Failed", tx, repaint);
            return;
        }
        Err(err) => {
            emit_event(
                tx,
                repaint,
                WorkerEvent::Error {
                    title: "Backup Restore Failed".to_owned(),
                    detail: err.to_string(),
                },
            );
            return;
        }
    };

    match read_all_emitting_progress(active, "Syncing", tx, repaint) {
        Ok(fresh_tables) => emit_event(
            tx,
            repaint,
            WorkerEvent::Restored {
                report,
                tables: fresh_tables,
            },
        ),
        Err(err) => handle_protocol_error(backend, &err, "Post-Restore Sync Failed", tx, repaint),
    }
}

fn handle_probe_light(
    backend: &mut Option<ActiveBackend>,
    batch: &ProbeBatch,
    brightness: Brightness,
    backup_path: &std::path::Path,
    expected_mode: ConnectionMode,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let Some(active) = backend.as_mut() else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "LED Tester Failed".to_owned(),
                detail: "No active device connected.".to_owned(),
            },
        );
        return;
    };

    let active_mode = active.mode();
    if active_mode != expected_mode {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "LED Tester Mode Mismatch".to_owned(),
                detail: format!(
                    "Refusing probe flash: requested for {expected_mode:?} but active backend is {active_mode:?}."
                ),
            },
        );
        return;
    }

    emit_event(
        tx,
        repaint,
        WorkerEvent::Progress {
            label: format!(
                "Lighting probe batch {}/{}...",
                batch.index, batch.total_batches
            ),
            step: 1,
            total: 2,
        },
    );

    match active.light_probe_batch(batch, brightness, backup_path) {
        Ok((saved_path, payload)) => emit_event(
            tx,
            repaint,
            WorkerEvent::ProbeLit {
                mode: active_mode,
                backup_path: saved_path,
                batch_index: batch.index,
                lighting: payload.to_vec(),
            },
        ),
        Err(c989m_core::ProbeError::Protocol(perr)) => {
            handle_protocol_error(backend, &perr, "LED Tester Failed", tx, repaint);
        }
        Err(err) => emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "LED Tester Failed".to_owned(),
                detail: err.to_string(),
            },
        ),
    }
}

fn handle_probe_restore(
    backend: &mut Option<ActiveBackend>,
    backup_path: &std::path::Path,
    expected_mode: ConnectionMode,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    let Some(active) = backend.as_mut() else {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Probe Restore Failed".to_owned(),
                detail: "No active device connected.".to_owned(),
            },
        );
        return;
    };

    let active_mode = active.mode();
    if active_mode != expected_mode {
        emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Probe Restore Blocked".to_owned(),
                detail: format!(
                    "Refusing probe restore: backup belongs to {expected_mode:?} but active backend is {active_mode:?}."
                ),
            },
        );
        return;
    }

    emit_event(
        tx,
        repaint,
        WorkerEvent::Progress {
            label: "Restoring original lighting...".to_owned(),
            step: 1,
            total: 2,
        },
    );

    match active.restore_probe_lighting(backup_path, true) {
        Ok((wrote, restored)) => emit_event(
            tx,
            repaint,
            WorkerEvent::ProbeRestored {
                wrote,
                lighting: restored.to_vec(),
            },
        ),
        Err(c989m_core::ProbeError::Protocol(perr)) => {
            handle_protocol_error(backend, &perr, "Probe Restore Failed", tx, repaint);
        }
        Err(err) => emit_event(
            tx,
            repaint,
            WorkerEvent::Error {
                title: "Probe Restore Failed".to_owned(),
                detail: err.to_string(),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use c989m_core::{KeyBinding, KeySlot, LedSlot, ProbeGroup, Rgb, codec, probe};

    use super::*;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "c989m-gui-worker-{tag}-{}-{}",
            std::process::id(),
            TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn apply_diff_flashes_only_changed_tables_and_emits_progress() {
        let snapshot = DeviceTables::demo_baseline();
        let mut working = snapshot.clone();
        // Modify ONLY Top layer (10 chunks) and Wheel (1 chunk); leave Lighting, Settings, Fn untouched.
        codec::write_key_binding(
            working.top_mut(),
            KeySlot::new(17).unwrap(),
            KeyBinding::parse("ctrl+shift+t").unwrap(),
        );
        codec::write_wheel_slot(
            working.wheel_mut(),
            c989m_core::WheelSlotIndex::from_one_based(1).unwrap(),
            c989m_core::WheelSlot {
                func: c989m_core::WheelFunc::Brightness,
                color: Rgb::new(0x22, 0xD3, 0xEE),
            },
        );

        let worker = HidWorker::spawn_headless_demo(MemoryDevice::new(snapshot.clone()));
        worker.send(WorkerCmd::ApplyDiff {
            snapshot: Box::new(snapshot),
            working: Box::new(working.clone()),
            verify_readback: true,
        });

        let mut progress_steps = Vec::new();
        let applied = loop {
            let ev = worker
                .recv_timeout(Duration::from_secs(2))
                .expect("worker event");
            match ev {
                WorkerEvent::Progress { step, total, .. } => progress_steps.push((step, total)),
                WorkerEvent::Applied {
                    written,
                    skipped,
                    tables,
                } => break (written, skipped, tables),
                other => panic!("unexpected worker event: {other:?}"),
            }
        };

        assert_eq!(applied.0, vec![TableId::Top, TableId::Wheel]);
        assert_eq!(
            applied.1,
            vec![TableId::Lighting, TableId::Settings, TableId::Fn]
        );
        assert_eq!(applied.2, working);
        // 10 chunks for Top + 1 chunk for Wheel = 11 progress events ending at (11, 11)
        assert_eq!(progress_steps.len(), 11);
        assert_eq!(progress_steps.last().copied(), Some((11, 11)));

        // Re-reading from worker confirms persisted changes in MemoryDevice
        worker.send(WorkerCmd::ReadAll);
        let read_back = loop {
            let ev = worker
                .recv_timeout(Duration::from_secs(2))
                .expect("read event");
            match ev {
                WorkerEvent::Progress { .. } => {}
                WorkerEvent::Connected { tables, mode, .. } => {
                    assert_eq!(mode, ConnectionMode::Demo);
                    break tables;
                }
                other => panic!("unexpected event on ReadAll: {other:?}"),
            }
        };
        assert_eq!(read_back, working);
    }

    #[test]
    fn apply_diff_with_no_changes_writes_zero_tables() {
        let snapshot = DeviceTables::demo_baseline();
        let worker = HidWorker::spawn_headless_demo(MemoryDevice::new(snapshot.clone()));

        worker.send(WorkerCmd::ApplyDiff {
            snapshot: Box::new(snapshot.clone()),
            working: Box::new(snapshot.clone()),
            verify_readback: true,
        });

        let ev = worker
            .recv_timeout(Duration::from_secs(2))
            .expect("applied event");
        match ev {
            WorkerEvent::Applied {
                written,
                skipped,
                tables,
            } => {
                assert_eq!(written, [] as [TableId; 0]);
                assert_eq!(skipped, TableId::ALL.to_vec());
                assert_eq!(tables, snapshot);
            }
            other => panic!("expected Applied, got {other:?}"),
        }
    }

    #[test]
    fn backup_and_probe_roundtrip_on_memory_device() {
        let dir = temp_dir("probe-roundtrip");
        let backup_dir = dir.join("backup");
        let probe_backup = dir.join("probe-restore-0x12.bin");

        let baseline = DeviceTables::demo_baseline();
        let worker = HidWorker::spawn_headless_demo(MemoryDevice::new(baseline.clone()));

        // 1. Backup all 5 tables
        worker.send(WorkerCmd::BackupAll {
            dir: backup_dir.clone(),
        });
        loop {
            match worker
                .recv_timeout(Duration::from_secs(2))
                .expect("backup event")
            {
                WorkerEvent::Progress { .. } => {}
                WorkerEvent::BackupSaved { files, .. } => {
                    assert_eq!(files, 5);
                    break;
                }
                other => panic!("unexpected backup event: {other:?}"),
            }
        }

        // 2. Light a probe batch & preview restore against mutated probe lighting
        let batch = probe::build_probe_batches(ProbeGroup::Numpad, 6)
            .unwrap()
            .remove(0);
        worker.send(WorkerCmd::ProbeLight {
            batch,
            brightness: Brightness::new(4).unwrap(),
            backup_path: probe_backup.clone(),
            expected_mode: ConnectionMode::Demo,
        });
        loop {
            match worker
                .recv_timeout(Duration::from_secs(2))
                .expect("probe light event")
            {
                WorkerEvent::Progress { .. } => {}
                WorkerEvent::ProbeLit {
                    mode,
                    backup_path,
                    batch_index,
                    lighting,
                } => {
                    assert_eq!(mode, ConnectionMode::Demo);
                    assert_eq!(backup_path, probe_backup);
                    assert_eq!(batch_index, 1);
                    assert_ne!(lighting.as_slice(), baseline.lighting());
                    break;
                }
                other => panic!("unexpected probe light event: {other:?}"),
            }
        }

        worker.send(WorkerCmd::PreviewRestore {
            source: backup_dir,
            force_all: false,
        });
        loop {
            match worker
                .recv_timeout(Duration::from_secs(2))
                .expect("preview event")
            {
                WorkerEvent::Progress { .. } => {}
                WorkerEvent::RestorePreview(report) => {
                    assert_eq!(report.would_write_tables(), vec![TableId::Lighting]);
                    assert_eq!(report.skipped_tables().len(), 4);
                    break;
                }
                other => panic!("unexpected preview event: {other:?}"),
            }
        }

        // 3. Restore probe lighting from recovery backup
        worker.send(WorkerCmd::ProbeRestore {
            backup_path: probe_backup,
            expected_mode: ConnectionMode::Demo,
        });
        loop {
            match worker
                .recv_timeout(Duration::from_secs(2))
                .expect("probe restore event")
            {
                WorkerEvent::Progress { .. } => {}
                WorkerEvent::ProbeRestored { wrote, lighting } => {
                    assert!(wrote);
                    assert_eq!(lighting.as_slice(), baseline.lighting());
                    break;
                }
                other => panic!("unexpected probe restore event: {other:?}"),
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_backup_writes_only_changed_tables() {
        let dir = temp_dir("restore");
        let backup_dir = dir.join("backup");
        let baseline = DeviceTables::demo_baseline();
        backup::write_backup(&baseline, &backup_dir).unwrap();

        let mut mutated = baseline.clone();
        codec::write_per_key_led(
            mutated.lighting_mut(),
            LedSlot::new(39).unwrap(),
            Rgb::new(0x00, 0xFF, 0x88),
        );
        let worker = HidWorker::spawn_headless_demo(MemoryDevice::new(mutated));

        worker.send(WorkerCmd::RestoreBackup {
            source: backup_dir,
            tables: None,
            force_all: false,
            verify_readback: true,
        });
        loop {
            match worker
                .recv_timeout(Duration::from_secs(2))
                .expect("restore event")
            {
                WorkerEvent::Progress { .. } => {}
                WorkerEvent::Restored { report, tables } => {
                    assert_eq!(report.restored_tables(), vec![TableId::Lighting]);
                    assert_eq!(tables, baseline);
                    break;
                }
                other => panic!("unexpected restore event: {other:?}"),
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_restore_blocks_mismatched_mode() {
        let baseline = DeviceTables::demo_baseline();
        let worker = HidWorker::spawn_headless_demo(MemoryDevice::new(baseline));

        worker.send(WorkerCmd::ProbeRestore {
            backup_path: probe::default_backup_path(),
            expected_mode: ConnectionMode::Live,
        });

        let ev = worker
            .recv_timeout(Duration::from_secs(2))
            .expect("mismatch error event");
        match ev {
            WorkerEvent::Error { title, detail } => {
                assert!(title.contains("Blocked"));
                assert!(detail.contains("Live"));
            }
            other => panic!("expected Error for mode mismatch, got {other:?}"),
        }
    }

    fn synthetic_valid_64k_image() -> SharedFirmwareImage {
        let mut buf: Box<[u8; c989m_core::FIRMWARE_IMAGE_SIZE]> =
            vec![0u8; c989m_core::FIRMWARE_IMAGE_SIZE]
                .into_boxed_slice()
                .try_into()
                .unwrap();
        buf[0..4].copy_from_slice(&0x2000_1658u32.to_le_bytes());
        buf[4..8].copy_from_slice(&0x0000_5B41u32.to_le_bytes());
        buf[0x149C..0x14A4].copy_from_slice(&c989m_core::OEM_ENTER_ISP_MAGIC);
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
        for &off in &c989m_core::FACTORY_TABLE_TAIL_OFFSETS {
            buf[off..off + 2].copy_from_slice(&c989m_core::TAIL_MAGIC);
        }
        buf[0xFFFC..0x10000].copy_from_slice(&c989m_core::SONIX_CS1_FOOTER_LE);
        let current = c989m_core::halfword_checksum16(&buf);
        let adjust = 0x7855u16.wrapping_sub(current);
        buf[0x0100..0x0102].copy_from_slice(&adjust.to_le_bytes());
        assert_eq!(c989m_core::halfword_checksum16(&buf), 0x7855);
        buf
    }

    #[test]
    fn inspect_firmware_validates_valid_and_rejects_corrupt_images_offline() {
        let dir = temp_dir("fw-inspect");
        let valid_bin = dir.join("valid_v182.bin");
        let invalid_bin = dir.join("invalid_v182.bin");
        let image = synthetic_valid_64k_image();
        std::fs::write(&valid_bin, image.as_slice()).unwrap();

        let mut bad = image.to_vec();
        bad[0xFFFC..0x10000].fill(0x00); // break SR-7.6 CS1 footer
        std::fs::write(&invalid_bin, &bad).unwrap();

        let worker = HidWorker::spawn_headless_demo(MemoryDevice::demo());

        // 1. Valid 64 KiB image -> valid == true, checksum == 0x7855, image == Some(_)
        worker.send(WorkerCmd::InspectFirmware {
            path: valid_bin.clone(),
        });
        match worker
            .recv_timeout(Duration::from_secs(2))
            .expect("inspect valid event")
        {
            WorkerEvent::FirmwareInspected { path, result } => {
                assert_eq!(path, valid_bin);
                let (insp, ready) = result.expect("valid inspection");
                assert!(insp.valid);
                assert_eq!(insp.bcd_version, Some(c989m_core::BcdVersion::V1_82));
                assert_eq!(insp.halfword_checksum16, 0x7855);
                assert!(ready);
            }
            other => panic!("expected FirmwareInspected, got {other:?}"),
        }

        // 2. Invalid image -> valid == false, ready == false, SR-7.6 error populated
        worker.send(WorkerCmd::InspectFirmware {
            path: invalid_bin.clone(),
        });
        match worker
            .recv_timeout(Duration::from_secs(2))
            .expect("inspect invalid event")
        {
            WorkerEvent::FirmwareInspected { path, result } => {
                assert_eq!(path, invalid_bin);
                let (insp, ready) = result.expect("structured SR-7 rejection");
                assert!(!insp.valid);
                assert!(!insp.cs1_footer_ok);
                assert!(!ready);
            }
            other => panic!("expected FirmwareInspected, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn demo_firmware_update_streams_1024_pages_and_preserves_or_resets_tables() {
        let image = synthetic_valid_64k_image();
        let mut custom = DeviceTables::demo_baseline();
        let m1 = KeySlot::new(17).unwrap();
        let chord = KeyBinding::parse("ctrl+shift+t").unwrap();
        codec::write_key_binding(custom.top_mut(), m1, chord);

        let worker = HidWorker::spawn_headless_demo(MemoryDevice::new(custom.clone()));

        // 1. preserve_config = true -> streams all 1,024 pages & restores custom keymap
        worker.send(WorkerCmd::StartFirmwareUpdate {
            path: PathBuf::from("C989_FW_Upgrade_V1.82.exe"),
            image: Some(image),
            expected_checksum: 0x7855,
            preserve_config: true,
            restore_from: None,
        });

        let mut seen_phases = Vec::new();
        let mut max_programming_page = 0usize;
        let mut programming_events = 0usize;
        let (report, post_tables, fw_info) = loop {
            let ev = worker
                .recv_timeout(Duration::from_secs(3))
                .expect("demo fw event");
            match ev {
                WorkerEvent::FirmwarePhaseProgress {
                    phase,
                    page,
                    total_pages,
                    ..
                } => {
                    assert_eq!(total_pages, FIRMWARE_TOTAL_PAGES);
                    if seen_phases.last().copied() != Some(phase) {
                        seen_phases.push(phase);
                    }
                    if phase == FirmwarePhase::Programming {
                        programming_events += 1;
                        max_programming_page = max_programming_page.max(page);
                    }
                }
                WorkerEvent::FirmwareCompleted {
                    report,
                    tables,
                    firmware,
                } => break (report, tables, firmware),
                other => panic!("unexpected event during Demo firmware update: {other:?}"),
            }
        };

        assert_eq!(seen_phases, FirmwarePhase::ALL.to_vec());
        assert_eq!(max_programming_page, 1024);
        assert!(programming_events >= 1024);
        assert!(report.simulated);
        assert_eq!(report.pages_written, 1024);
        assert_eq!(report.halfword_checksum16, 0x7855);
        assert_eq!(report.restored_tables, TableId::ALL.to_vec());
        assert_eq!(codec::read_key_binding(post_tables.top(), m1), chord);
        assert_eq!(
            fw_info.map(|f| f.bcd_version),
            Some(c989m_core::BcdVersion::V1_82)
        );

        // 2. preserve_config = false (factory defaults) -> reuses worker-owned staged image (None)
        worker.send(WorkerCmd::StartFirmwareUpdate {
            path: PathBuf::from("C989_FW_Upgrade_V1.82.exe"),
            image: None,
            expected_checksum: 0x7855,
            preserve_config: false,
            restore_from: None,
        });
        let (factory_report, factory_tables) = loop {
            match worker
                .recv_timeout(Duration::from_secs(3))
                .expect("factory demo fw event")
            {
                WorkerEvent::FirmwarePhaseProgress { .. } => {}
                WorkerEvent::FirmwareCompleted { report, tables, .. } => break (report, tables),
                other => panic!("unexpected event: {other:?}"),
            }
        };
        assert_eq!(factory_report.restored_tables, [] as [TableId; 0]);
        assert_eq!(
            codec::read_key_binding(factory_tables.top(), m1),
            codec::read_key_binding(DeviceTables::demo_baseline().top(), m1)
        );
    }

    #[test]
    fn simulated_bootrom_recovery_restores_backup_without_hidraw() {
        let dir = temp_dir("fw-bootrom-cold");
        let cold_backup_dir = dir.join("cold-backup");

        let image = synthetic_valid_64k_image();
        let mut custom = DeviceTables::demo_baseline();
        let m1 = KeySlot::new(17).unwrap();
        let chord = KeyBinding::parse("ctrl+alt+p").unwrap();
        codec::write_key_binding(custom.top_mut(), m1, chord);
        backup::write_atomic_fw_backup(&custom, &cold_backup_dir).unwrap();

        let cold_worker = HidWorker::spawn_headless_simulated_isp(
            c989m_core::MockIspTransport::new_bootrom(),
            None,
            None,
            false,
        );
        cold_worker.send(WorkerCmd::StartFirmwareUpdate {
            path: PathBuf::from("C989_FW_Upgrade_V1.82.exe"),
            image: Some(image),
            expected_checksum: 0x7855,
            preserve_config: false, // restore_from overrides preserve_config in BootROM recovery
            restore_from: Some(cold_backup_dir),
        });
        let (cold_report, cold_tables) = loop {
            match cold_worker
                .recv_timeout(Duration::from_secs(3))
                .expect("cold bootrom event")
            {
                WorkerEvent::FirmwarePhaseProgress { .. } => {}
                WorkerEvent::FirmwareCompleted { report, tables, .. } => break (report, tables),
                other => panic!("unexpected cold recovery event: {other:?}"),
            }
        };
        assert_eq!(cold_report.initial_mode, DeviceMode::BootRomRecovery);
        assert_eq!(cold_report.pages_written, 1024);
        assert_eq!(cold_report.restored_tables, TableId::ALL.to_vec());
        assert_eq!(codec::read_key_binding(cold_tables.top(), m1), chord);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn simulated_sr10_held_in_bootrom_retry_restores_preflash_tables() {
        let dir = temp_dir("fw-bootrom-hold");
        let hold_backup_dir = dir.join("hold-backup");

        let image = synthetic_valid_64k_image();
        let mut custom = DeviceTables::demo_baseline();
        let m1 = KeySlot::new(17).unwrap();
        let chord = KeyBinding::parse("ctrl+alt+p").unwrap();
        codec::write_key_binding(custom.top_mut(), m1, chord);

        let mut faulty_isp = c989m_core::MockIspTransport::new_runtime();
        faulty_isp.corrupt_completion_checksum = true;
        let hold_worker = HidWorker::spawn_headless_simulated_isp(
            faulty_isp,
            Some(custom),
            Some(hold_backup_dir.clone()),
            true,
        );

        hold_worker.send(WorkerCmd::StartFirmwareUpdate {
            path: PathBuf::from("C989_FW_Upgrade_V1.82.exe"),
            image: Some(image),
            expected_checksum: 0x7855,
            preserve_config: true,
            restore_from: None,
        });

        let held_backup = loop {
            match hold_worker
                .recv_timeout(Duration::from_secs(3))
                .expect("hold event")
            {
                WorkerEvent::FirmwarePhaseProgress { .. } => {}
                WorkerEvent::FirmwareHeldInBootRom {
                    expected_checksum,
                    actual_checksum,
                    backup_dir,
                    ..
                } => {
                    assert_eq!(expected_checksum, 0x7855);
                    assert_eq!(actual_checksum, Some(0x7855 ^ 0xFFFF));
                    assert_eq!(backup_dir.as_deref(), Some(hold_backup_dir.as_path()));
                    break backup_dir;
                }
                other => panic!("expected FirmwareHeldInBootRom, got {other:?}"),
            }
        };
        assert!(backup::is_complete_fw_backup_dir(&hold_backup_dir));

        hold_worker.send(WorkerCmd::RetryBootRomFlash {
            image: None,
            expected_checksum: 0x7855,
            preserve_config: true,
            backup_dir: held_backup,
        });

        let (retry_report, retry_tables) = loop {
            match hold_worker
                .recv_timeout(Duration::from_secs(3))
                .expect("retry event")
            {
                WorkerEvent::FirmwarePhaseProgress { .. } => {}
                WorkerEvent::FirmwareCompleted { report, tables, .. } => break (report, tables),
                other => panic!("unexpected retry event: {other:?}"),
            }
        };
        assert_eq!(retry_report.pages_written, 1024);
        assert_eq!(retry_report.restored_tables, TableId::ALL.to_vec());
        assert_eq!(codec::read_key_binding(retry_tables.top(), m1), chord);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
