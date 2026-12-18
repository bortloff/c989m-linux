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
    ApplyOptions, Brightness, DeviceTables, HidapiTransport, HostDiagnostics, MemoryDevice,
    ProbeBatch, ProfileFormat, ProtocolError, RestoreReport, SonixDevice, TableDevice, TableId,
    backup, diagnostics, diff, probe, validation,
};

use crate::state::ConnectionMode;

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
    /// User dismissed the native file dialog without selecting a path.
    Cancelled,
}

/// Events emitted by the background HID worker (and dialog helper threads) to the UI thread.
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
        /// Active connection mode (`Live` or `Demo`).
        mode: ConnectionMode,
        /// Optional status detail (e.g. `/dev/hidraw3` or fallback reason).
        detail: Option<String>,
        /// Full 5-table device snapshot.
        tables: DeviceTables,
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
    /// Recoverable error surfaced to the user as a toast.
    Error {
        /// Short toast heading.
        title: String,
        /// Detailed error reason.
        detail: String,
    },
}

enum ActiveBackend {
    Live {
        device: SonixDevice<HidapiTransport>,
        detail: String,
    },
    Demo(Box<MemoryDevice>),
}

impl ActiveBackend {
    const fn mode(&self) -> ConnectionMode {
        match self {
            Self::Live { .. } => ConnectionMode::Live,
            Self::Demo(_) => ConnectionMode::Demo,
        }
    }

    fn detail(&self) -> String {
        match self {
            Self::Live { detail, .. } => detail.clone(),
            Self::Demo(_) => "Offline Demo Mode".to_owned(),
        }
    }

    fn read_all_with_progress(
        &mut self,
        on_progress: &mut dyn FnMut(TableId, usize, usize),
    ) -> Result<DeviceTables, ProtocolError> {
        match self {
            Self::Live { device, .. } => device.read_all_with_progress(on_progress),
            Self::Demo(mem) => mem.read_all_with_progress(on_progress),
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
            Self::Demo(mem) => {
                mem.write_table_with_progress(table, payload, verify_readback, on_progress)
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
            Self::Demo(mem) => backup::apply_restore(mem.as_mut(), source, tables, opts),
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
            Self::Demo(mem) => {
                probe::light_probe_batch(mem.as_mut(), batch, brightness, backup_path)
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
            Self::Demo(mem) => {
                probe::restore_probe_lighting(mem.as_mut(), backup_path, remove_backup)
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
        Self::spawn_inner(Some(ActiveBackend::Demo(Box::new(device))), repaint)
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

fn worker_loop(
    mut backend: Option<ActiveBackend>,
    cmd_rx: &Receiver<WorkerCmd>,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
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
            WorkerCmd::Shutdown => break,
        }
    }
}

fn handle_connect_live(
    backend: &mut Option<ActiveBackend>,
    fallback_to_demo: bool,
    tx: &Sender<WorkerEvent>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) {
    match HidapiTransport::open() {
        Ok(transport) => {
            let detail = transport
                .device_path()
                .map_or_else(|| "Live USB HID (0c45:8006)".to_owned(), str::to_owned);
            let mut live = ActiveBackend::Live {
                device: SonixDevice::new(transport),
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
                        },
                    );
                }
                Err(err) => {
                    if fallback_to_demo {
                        let fallback_reason = format!("Demo Mode (live read failed: {err})");
                        let mut demo = ActiveBackend::Demo(Box::new(MemoryDevice::demo()));
                        let tables = demo.read_all_with_progress(&mut |_, _, _| {}).ok();
                        *backend = Some(demo);
                        emit_event(
                            tx,
                            repaint,
                            WorkerEvent::Connected {
                                mode: ConnectionMode::Demo,
                                detail: Some(fallback_reason),
                                tables: tables.unwrap_or_else(DeviceTables::demo_baseline),
                            },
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
                let demo = MemoryDevice::demo();
                let tables = demo.tables().clone();
                *backend = Some(ActiveBackend::Demo(Box::new(demo)));
                emit_event(
                    tx,
                    repaint,
                    WorkerEvent::Connected {
                        mode: ConnectionMode::Demo,
                        detail: Some(fallback_reason),
                        tables,
                    },
                );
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
    *backend = Some(ActiveBackend::Demo(Box::new(demo)));
    emit_event(
        tx,
        repaint,
        WorkerEvent::Connected {
            mode: ConnectionMode::Demo,
            detail: Some("Offline Demo Mode".to_owned()),
            tables,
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
    match read_all_emitting_progress(active, "Reading", tx, repaint) {
        Ok(tables) => emit_event(
            tx,
            repaint,
            WorkerEvent::Connected {
                mode,
                detail,
                tables,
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
        let batch = probe::build_probe_batches(ProbeGroup::Numpad, 6, false)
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
}
