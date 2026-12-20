//! Atomic 5-table `.bin` backup writer, discovery, pre-flight validation, and diff-only restore.
//!
//! Also provides the durable `fsync` pre-flash snapshot writer (`SR-9`) and XDG
//! `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<YYYYMMDD-HHMMSS>/` helpers used to
//! locate the newest valid snapshot for `0c45:7040` BootROM recovery.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::diff::{self, TableDiff};
use crate::profile::atomic_write;
use crate::protocol::{ApplyOptions, DeviceTables, ProtocolError, TableDevice, TableId};
use crate::validation::{self, ValidationError, ValidationResult};

/// Errors produced during backup discovery, validation, writing, or restore.
#[derive(Debug, Error)]
pub enum BackupError {
    /// Backup source path does not exist or contains no matching files.
    #[error("Backup source not found: {0}")]
    NotFound(PathBuf),
    /// Invalid source mapping or conflicting table selection.
    #[error("Invalid backup source: {0}")]
    InvalidSource(String),
    /// One or more backup files failed strict validation before any write.
    #[error("Backup validation failed: {0}")]
    ValidationFailed(String),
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

/// Outcome status for an individual table during restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreStatus {
    /// Flashed to the device.
    Restored,
    /// Skipped because bytes already matched the device.
    Skipped,
    /// Would be flashed in a non-dry-run restore.
    WouldWrite,
}

/// Discovered, read, and validated backup file staged for restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedBackup {
    /// Target table.
    pub table: TableId,
    /// Source `.bin` path on disk.
    pub path: PathBuf,
    /// Raw table payload.
    pub payload: Vec<u8>,
    /// Structural validation result.
    pub validation: ValidationResult,
}

/// Per-table outcome returned in [`RestoreReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRestoreOutcome {
    /// Target table.
    pub table: TableId,
    /// Source `.bin` file path.
    pub path: PathBuf,
    /// Validation outcome.
    pub validation: ValidationResult,
    /// Byte/semantic diff against device contents.
    pub diff: TableDiff,
    /// Whether the table was restored, skipped, or marked for write.
    pub status: RestoreStatus,
    /// `true` if post-write read-back verification succeeded.
    pub verified: bool,
}

/// Aggregate restore plan or execution report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    /// Source directory or single `.bin` file.
    pub source: PathBuf,
    /// Whether this was a dry-run preview.
    pub dry_run: bool,
    /// Per-table outcomes in canonical order.
    pub outcomes: Vec<TableRestoreOutcome>,
}

impl RestoreReport {
    /// Tables that were flashed to hardware.
    pub fn restored_tables(&self) -> Vec<TableId> {
        self.outcomes
            .iter()
            .filter(|o| o.status == RestoreStatus::Restored)
            .map(|o| o.table)
            .collect()
    }

    /// Tables that were skipped because they already matched.
    pub fn skipped_tables(&self) -> Vec<TableId> {
        self.outcomes
            .iter()
            .filter(|o| o.status == RestoreStatus::Skipped)
            .map(|o| o.table)
            .collect()
    }

    /// Tables that would be written in a dry-run plan.
    pub fn would_write_tables(&self) -> Vec<TableId> {
        self.outcomes
            .iter()
            .filter(|o| o.status == RestoreStatus::WouldWrite)
            .map(|o| o.table)
            .collect()
    }
}

/// Validate all 5 runtime tables (`SR-3`) and durably persist them to `dir` with per-file and
/// directory `fsync` (`File::sync_all`) before any firmware ISP trigger is sent (`SR-9`).
///
/// Sequence: validate all 5 tables (zero disk writes on failure) → create `dir` and `fsync` its
/// parent so the new directory entry is durable → for each table write a sibling temp file,
/// `sync_all()` it, and atomically `rename` it into place → `sync_all()` `dir` so all 5 renames are
/// durable → read every file back and compare byte-for-byte.
pub fn write_atomic_fw_backup(
    tables: &DeviceTables,
    dir: impl AsRef<Path>,
) -> Result<Vec<PathBuf>, BackupError> {
    for id in TableId::ALL {
        validation::ensure_valid(id, tables.table(id))?;
    }

    let dest = dir.as_ref();
    if dest.exists() && !dest.is_dir() {
        return Err(BackupError::InvalidSource(format!(
            "Firmware backup destination is not a directory: {}",
            dest.display()
        )));
    }
    fs::create_dir_all(dest)?;
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        sync_dir(parent)?;
    }

    let mut paths = Vec::with_capacity(TableId::ALL.len());
    for id in TableId::ALL {
        let path = dest.join(id.filename());
        write_temp_sync_rename(&path, tables.table(id))?;
        paths.push(path);
    }
    sync_dir(dest)?;

    for (id, path) in TableId::ALL.into_iter().zip(&paths) {
        if fs::read(path)?.as_slice() != tables.table(id) {
            return Err(BackupError::ValidationFailed(format!(
                "read-back mismatch after fsync for {} ({})",
                id,
                path.display()
            )));
        }
    }

    Ok(paths)
}

static FSYNC_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `fsync` a directory so renames/creations inside it are durable (no-op on non-Unix targets).
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

/// Write `data` to a unique sibling temp file, `sync_all()` it, then atomically rename onto `path`.
fn write_temp_sync_rename(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("backup.bin");
    let pid = std::process::id();

    let (tmp_path, mut tmp_file) = loop {
        let seq = FSYNC_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.{pid}.{seq}.fsync.tmp"));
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

    // fsync the temp file descriptor BEFORE rename so the payload is on disk first.
    let write_res = tmp_file.write_all(data).and_then(|()| tmp_file.sync_all());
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

/// Durably and atomically write `data` to `path`.
///
/// Writes a sibling temp file, `fsync`s its descriptor, atomically renames it over `path`, then
/// `fsync`s the parent directory (Unix) so both the payload and the directory entry survive a
/// power loss. Creates missing parent directories.
pub fn atomic_write_fsync(path: impl AsRef<Path>, data: &[u8]) -> std::io::Result<()> {
    let path = path.as_ref();
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    write_temp_sync_rename(path, data)?;
    sync_dir(parent)
}

/// Subdirectory (under the XDG state dir) holding pre-flash firmware backups.
pub const FW_BACKUPS_SUBDIR: &str = "c989m/fw-backups";

/// Resolve the firmware backups root from explicit `XDG_STATE_HOME` / home inputs (pure, testable).
///
/// Per the XDG Base Directory spec, a relative or empty `XDG_STATE_HOME` is ignored and the
/// default `$HOME/.local/state` is used instead.
pub fn resolve_fw_backups_root(
    xdg_state_home: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let state_root = xdg_state_home
        .map(Path::new)
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| {
            home.filter(|h| !h.as_os_str().is_empty())
                .map(|h| h.join(".local").join("state"))
        })?;
    Some(state_root.join(FW_BACKUPS_SUBDIR))
}

/// Default `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/` root (`None` if `$HOME` is unknown).
pub fn default_fw_backups_root() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_STATE_HOME");
    let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf());
    resolve_fw_backups_root(xdg.as_deref(), home.as_deref())
}

/// Convert days since `1970-01-01` to a proleptic Gregorian UTC `(year, month, day)`.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    // Howard Hinnant's `civil_from_days`, specialised to non-negative day counts.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// Format Unix seconds as a UTC `YYYYMMDD-HHMMSS` firmware backup directory name.
pub fn fw_backup_dir_name(unix_secs: u64) -> String {
    let (year, month, day) = civil_from_days(unix_secs / 86_400);
    let rem = unix_secs % 86_400;
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// Parse `YYYYMMDD-HHMMSS` or `YYYYMMDD-HHMMSS-N` into a sortable `(date, time, suffix)` key.
fn parse_fw_backup_dir_name(name: &str) -> Option<(u32, u32, u32)> {
    let bytes = name.as_bytes();
    if bytes.len() < 15 || bytes[8] != b'-' {
        return None;
    }
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let date = name.get(0..8).filter(|s| all_digits(s))?;
    let time = name.get(9..15).filter(|s| all_digits(s))?;
    let suffix = match name.get(15..)? {
        "" => 0,
        rest => {
            let n = rest.strip_prefix('-').filter(|s| all_digits(s))?;
            n.parse::<u32>().ok().filter(|&v| v > 0)?
        }
    };
    Some((date.parse().ok()?, time.parse().ok()?, suffix))
}

/// Build a fresh, not-yet-existing `<root>/<YYYYMMDD-HHMMSS>[-N]` snapshot path (read-only check;
/// performs zero disk writes so it is safe for `--dry-run` planning).
pub fn new_fw_backup_dir_in(root: &Path, unix_secs: u64) -> PathBuf {
    let base = fw_backup_dir_name(unix_secs);
    let first = root.join(&base);
    if !first.exists() {
        return first;
    }
    let mut n: u32 = 1;
    loop {
        let candidate = root.join(format!("{base}-{n}"));
        if !candidate.exists() || n == u32::MAX {
            return candidate;
        }
        n += 1;
    }
}

/// New timestamped snapshot path under [`default_fw_backups_root`] using the current UTC time.
pub fn new_fw_backup_dir() -> Option<PathBuf> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    default_fw_backups_root().map(|root| new_fw_backup_dir_in(&root, now))
}

/// `true` if `dir` holds all 5 canonical `.bin` tables and every one passes strict validation.
pub fn is_complete_fw_backup_dir(dir: &Path) -> bool {
    dir.is_dir()
        && TableId::ALL.into_iter().all(|id| {
            let path = dir.join(id.filename());
            path.is_file()
                && fs::read(&path).is_ok_and(|raw| validation::validate_table(id, &raw).valid)
        })
}

/// List complete, fully-valid 5-table snapshots under `root`, newest first.
///
/// Only real directories (not symlinks) named `YYYYMMDD-HHMMSS[-N]` are considered.
pub fn list_fw_backup_dirs_in(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<((u32, u32, u32), PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let key = e.file_name().to_str().and_then(parse_fw_backup_dir_name)?;
            Some((key, e.path()))
        })
        .filter(|(_, path)| is_complete_fw_backup_dir(path))
        .collect();
    found.sort_by_key(|(key, _)| std::cmp::Reverse(*key));
    found.into_iter().map(|(_, path)| path).collect()
}

/// Newest complete, fully-valid 5-table snapshot under `root`.
pub fn latest_fw_backup_dir_in(root: &Path) -> Option<PathBuf> {
    list_fw_backup_dirs_in(root).into_iter().next()
}

/// Newest valid pre-flash snapshot under [`default_fw_backups_root`] (for `0c45:7040` recovery).
pub fn latest_fw_backup_dir() -> Option<PathBuf> {
    default_fw_backups_root().and_then(|root| latest_fw_backup_dir_in(&root))
}

/// Atomically write all 5 `.bin` backup files from a [`DeviceTables`] snapshot to `dir`.
pub fn write_backup(
    tables: &DeviceTables,
    dir: impl AsRef<Path>,
) -> Result<Vec<PathBuf>, BackupError> {
    let dest = dir.as_ref();
    fs::create_dir_all(dest)?;

    let mut paths = Vec::with_capacity(TableId::ALL.len());
    for id in TableId::ALL {
        let path = dest.join(id.filename());
        atomic_write(&path, tables.table(id))?;
        paths.push(path);
    }
    Ok(paths)
}

/// Read all 5 tables from `dev` and atomically write `.bin` backup files into `dir`.
pub fn backup_device<D: TableDevice>(
    dev: &mut D,
    dir: impl AsRef<Path>,
) -> Result<(DeviceTables, Vec<PathBuf>), BackupError> {
    let tables = dev.read_all()?;
    let paths = write_backup(&tables, dir)?;
    Ok((tables, paths))
}

fn normalize_requested_tables(
    tables: Option<&[TableId]>,
) -> Result<Option<Vec<TableId>>, BackupError> {
    let Some(req) = tables else {
        return Ok(None);
    };
    if req.is_empty() {
        return Err(BackupError::InvalidSource(
            "Requested tables list cannot be empty".to_owned(),
        ));
    }
    let req_set: BTreeSet<TableId> = req.iter().copied().collect();
    let ordered = TableId::ALL
        .into_iter()
        .filter(|id| req_set.contains(id))
        .collect();
    Ok(Some(ordered))
}

/// Discover matching `.bin` backup file(s) from a directory or single `.bin` file.
pub fn discover_backups(
    source: impl AsRef<Path>,
    tables: Option<&[TableId]>,
) -> Result<BTreeMap<TableId, PathBuf>, BackupError> {
    let ordered_tables = normalize_requested_tables(tables)?;
    let src = source.as_ref();

    if !src.exists() {
        return Err(BackupError::NotFound(src.to_path_buf()));
    }

    if src.is_dir() {
        let mut found = BTreeMap::new();
        if let Some(requested) = ordered_tables {
            for id in requested {
                let p = src.join(id.filename());
                if p.is_file() {
                    found.insert(id, p);
                } else {
                    return Err(BackupError::NotFound(p));
                }
            }
            return Ok(found);
        }

        for id in TableId::ALL {
            let p = src.join(id.filename());
            if p.is_file() {
                found.insert(id, p);
            }
        }
        if found.is_empty() {
            return Err(BackupError::NotFound(src.to_path_buf()));
        }
        return Ok(found);
    }

    if src.is_file() {
        let file_name = src.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let inferred = TableId::from_filename(file_name);

        let Some(requested) = ordered_tables else {
            let table = inferred.ok_or_else(|| {
                BackupError::InvalidSource(format!(
                    "Cannot infer table name from file '{file_name}'; specify an explicit table"
                ))
            })?;
            let mut found = BTreeMap::new();
            found.insert(table, src.to_path_buf());
            return Ok(found);
        };

        if requested.len() != 1 {
            let names: Vec<&str> = requested.iter().map(|t| t.name()).collect();
            return Err(BackupError::InvalidSource(format!(
                "Single backup file '{}' cannot be mapped to multiple tables: {}",
                src.display(),
                names.join(", ")
            )));
        }

        let target_table = requested[0];
        if let Some(inf) = inferred
            && inf != target_table
        {
            return Err(BackupError::InvalidSource(format!(
                "Backup file '{file_name}' matches table '{inf}', which conflicts with requested table '{target_table}'"
            )));
        }

        let mut found = BTreeMap::new();
        found.insert(target_table, src.to_path_buf());
        return Ok(found);
    }

    Err(BackupError::InvalidSource(format!(
        "Backup source is neither a file nor a directory: {}",
        src.display()
    )))
}

/// Discover, read, and strictly validate all selected backup files offline.
pub fn validate_backup_source(
    source: impl AsRef<Path>,
    tables: Option<&[TableId]>,
) -> Result<Vec<StagedBackup>, BackupError> {
    let discovered = discover_backups(source, tables)?;
    let mut staged = Vec::with_capacity(discovered.len());

    for (table, path) in discovered {
        let payload = fs::read(&path)?;
        let validation = validation::validate_table(table, &payload);
        staged.push(StagedBackup {
            table,
            path,
            payload,
            validation,
        });
    }

    Ok(staged)
}

fn ensure_all_valid(staged: &[StagedBackup]) -> Result<(), BackupError> {
    let invalid: Vec<&StagedBackup> = staged.iter().filter(|s| !s.validation.valid).collect();
    if invalid.is_empty() {
        return Ok(());
    }

    let mut lines = vec!["aborting with zero device writes:".to_owned()];
    for item in invalid {
        lines.push(format!("  - {} ({}):", item.table, item.path.display()));
        for err in &item.validation.errors {
            lines.push(format!("      * {err}"));
        }
    }
    Err(BackupError::ValidationFailed(lines.join("\n")))
}

/// Preview a restore against an in-memory [`DeviceTables`] snapshot without touching hardware.
pub fn plan_restore(
    current: &DeviceTables,
    source: impl AsRef<Path>,
    tables: Option<&[TableId]>,
    force_all: bool,
) -> Result<RestoreReport, BackupError> {
    let staged = validate_backup_source(source.as_ref(), tables)?;
    ensure_all_valid(&staged)?;

    let mut outcomes = Vec::with_capacity(staged.len());
    for item in staged {
        let diff = diff::diff_table(item.table, current.table(item.table), &item.payload)?;
        let status = if !force_all && !diff.changed {
            RestoreStatus::Skipped
        } else {
            RestoreStatus::WouldWrite
        };
        outcomes.push(TableRestoreOutcome {
            table: item.table,
            path: item.path,
            validation: item.validation,
            diff,
            status,
            verified: false,
        });
    }

    Ok(RestoreReport {
        source: source.as_ref().to_path_buf(),
        dry_run: true,
        outcomes,
    })
}

/// Validate all selected backup files and restore changed tables to `dev`.
pub fn apply_restore<D: TableDevice>(
    dev: &mut D,
    source: impl AsRef<Path>,
    tables: Option<&[TableId]>,
    opts: ApplyOptions,
) -> Result<RestoreReport, BackupError> {
    // Pre-flight validate EVERY selected file BEFORE any device read or write.
    let staged = validate_backup_source(source.as_ref(), tables)?;
    ensure_all_valid(&staged)?;

    let mut outcomes = Vec::with_capacity(staged.len());
    for item in staged {
        let current = dev.read_table(item.table)?;
        let diff = diff::diff_table(item.table, &current, &item.payload)?;

        if !opts.force_all && !diff.changed {
            outcomes.push(TableRestoreOutcome {
                table: item.table,
                path: item.path,
                validation: item.validation,
                diff,
                status: RestoreStatus::Skipped,
                verified: false,
            });
            continue;
        }

        if opts.dry_run {
            outcomes.push(TableRestoreOutcome {
                table: item.table,
                path: item.path,
                validation: item.validation,
                diff,
                status: RestoreStatus::WouldWrite,
                verified: false,
            });
            continue;
        }

        dev.write_table(item.table, &item.payload, opts.verify_readback)?;
        outcomes.push(TableRestoreOutcome {
            table: item.table,
            path: item.path,
            validation: item.validation,
            diff,
            status: RestoreStatus::Restored,
            verified: opts.verify_readback,
        });
    }

    Ok(RestoreReport {
        source: source.as_ref().to_path_buf(),
        dry_run: opts.dry_run,
        outcomes,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::protocol::MemoryDevice;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn backups_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("backups")
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "c989m-core-backup-{tag}-{}-{}",
            std::process::id(),
            TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_backup_and_backup_device_write_all_five_files_atomically() {
        let dir = temp_dir("write");
        let mut dev = MemoryDevice::demo();
        let (tables, paths) = backup_device(&mut dev, &dir).unwrap();

        assert_eq!(paths.len(), 5);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 5);
        for (id, path) in TableId::ALL.into_iter().zip(paths.iter()) {
            assert_eq!(
                path.file_name().and_then(|n| n.to_str()),
                Some(id.filename())
            );
            let raw = fs::read(path).unwrap();
            assert_eq!(raw.as_slice(), tables.table(id));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discover_backups_directory_subset_and_single_file_rules() {
        let bdir = backups_dir();
        let all = discover_backups(&bdir, None).unwrap();
        assert_eq!(
            all.keys().copied().collect::<Vec<_>>(),
            TableId::ALL.to_vec()
        );

        let subset = discover_backups(&bdir, Some(&[TableId::Fn, TableId::Top])).unwrap();
        assert_eq!(
            subset.keys().copied().collect::<Vec<_>>(),
            vec![TableId::Top, TableId::Fn]
        );

        // Single canonical file
        let top_file = bdir.join("top_0x10.bin");
        let single = discover_backups(&top_file, None).unwrap();
        assert_eq!(
            single.keys().copied().collect::<Vec<_>>(),
            vec![TableId::Top]
        );
        assert!(discover_backups(&top_file, Some(&[TableId::Fn])).is_err());
        assert!(discover_backups(&top_file, Some(&[TableId::Top, TableId::Fn])).is_err());

        // Single custom-named file requires explicit single table
        let tmp = temp_dir("custom");
        let custom = tmp.join("custom_wheel.bin");
        fs::copy(bdir.join("wheel_0x24.bin"), &custom).unwrap();
        assert!(discover_backups(&custom, None).is_err());
        let explicit = discover_backups(&custom, Some(&[TableId::Wheel])).unwrap();
        assert_eq!(explicit.get(&TableId::Wheel), Some(&custom));

        // Empty table slice and nonexistent paths fail
        assert!(discover_backups(&bdir, Some(&[])).is_err());
        assert!(discover_backups(tmp.join("does_not_exist"), None).is_err());
        let empty_dir = temp_dir("empty");
        assert!(discover_backups(&empty_dir, None).is_err());

        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_dir_all(&empty_dir);
    }

    #[test]
    fn restore_canonical_order_diff_only_dry_run_and_force_all() {
        let bdir = backups_dir();

        // Blank device matches settings_0x16.bin (all zeros + aa55), differs from the other 4
        let mut dev = MemoryDevice::new(DeviceTables::blank_valid());
        let dry = apply_restore(
            &mut dev,
            &bdir,
            None,
            ApplyOptions {
                dry_run: true,
                verify_readback: true,
                force_all: false,
            },
        )
        .unwrap();
        assert!(dry.dry_run);
        assert_eq!(dev.writes(), []);
        assert_eq!(
            dry.would_write_tables(),
            vec![TableId::Top, TableId::Lighting, TableId::Wheel, TableId::Fn]
        );
        assert_eq!(dry.skipped_tables(), vec![TableId::Settings]);

        // Real restore flashes only the 4 differing tables
        dev.clear_log();
        let report = apply_restore(&mut dev, &bdir, None, ApplyOptions::default()).unwrap();
        assert!(!report.dry_run);
        assert_eq!(
            report.restored_tables(),
            vec![TableId::Top, TableId::Lighting, TableId::Wheel, TableId::Fn]
        );
        assert_eq!(report.skipped_tables(), vec![TableId::Settings]);
        assert_eq!(dev.writes().len(), 4);
        for outcome in &report.outcomes {
            if outcome.status == RestoreStatus::Restored {
                assert!(outcome.verified);
            }
        }

        // Immediate second restore skips all 5 tables (0 writes)
        dev.clear_log();
        let second = apply_restore(&mut dev, &bdir, None, ApplyOptions::default()).unwrap();
        assert_eq!(dev.writes(), []);
        assert_eq!(second.skipped_tables(), TableId::ALL.to_vec());

        // force_all writes all 5 even when unchanged
        dev.clear_log();
        let forced = apply_restore(
            &mut dev,
            &bdir,
            None,
            ApplyOptions {
                dry_run: false,
                verify_readback: false,
                force_all: true,
            },
        )
        .unwrap();
        assert_eq!(forced.restored_tables(), TableId::ALL.to_vec());
        assert_eq!(dev.writes().len(), 5);
    }

    #[test]
    fn corrupt_backup_in_mixed_dir_aborts_with_zero_reads_and_zero_writes() {
        let tmp = temp_dir("corrupt");
        let bdir = backups_dir();
        for id in TableId::ALL {
            fs::copy(bdir.join(id.filename()), tmp.join(id.filename())).unwrap();
        }

        // Corrupt the tail magic of the LAST table in canonical order (Fn) so pre-flight
        // structural validation must catch it BEFORE any earlier table is read or flashed!
        let fn_path = tmp.join(TableId::Fn.filename());
        let mut bad_fn = fs::read(&fn_path).unwrap();
        bad_fn[638] = 0x00;
        bad_fn[639] = 0x00;
        fs::write(&fn_path, &bad_fn).unwrap();

        let mut dev = MemoryDevice::new(DeviceTables::blank_valid());
        let err = apply_restore(&mut dev, &tmp, None, ApplyOptions::default()).unwrap_err();
        assert!(matches!(err, BackupError::ValidationFailed(_)));
        assert!(err.to_string().contains("fn"));
        assert_eq!(dev.reads(), [], "expected 0 reads on pre-flight abort");
        assert_eq!(dev.writes(), [], "expected 0 writes on pre-flight abort");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn single_file_restore_writes_only_selected_table() {
        let bdir = backups_dir();
        let wheel_file = bdir.join("wheel_0x24.bin");
        let mut dev = MemoryDevice::new(DeviceTables::blank_valid());
        let report = apply_restore(&mut dev, &wheel_file, None, ApplyOptions::default()).unwrap();
        assert_eq!(report.restored_tables(), vec![TableId::Wheel]);
        assert_eq!(dev.writes().len(), 1);
        assert_eq!(
            dev.tables().wheel(),
            fs::read(&wheel_file).unwrap().as_slice()
        );
    }

    #[test]
    fn plan_restore_offline_matches_apply_dry_run() {
        let bdir = backups_dir();
        let blank = DeviceTables::blank_valid();
        let plan = plan_restore(&blank, &bdir, None, false).unwrap();
        assert!(plan.dry_run);
        assert_eq!(
            plan.would_write_tables(),
            vec![TableId::Top, TableId::Lighting, TableId::Wheel, TableId::Fn]
        );
        assert_eq!(plan.skipped_tables(), vec![TableId::Settings]);
    }

    fn customized_tables() -> DeviceTables {
        let mut tables = DeviceTables::demo_baseline();
        // Distinct per-key RGB on W so the snapshot differs from the factory baseline.
        let lighting = tables.table_mut(TableId::Lighting);
        lighting[512 + 39 * 4..512 + 39 * 4 + 4].copy_from_slice(&[0x80, 0x12, 0x34, 0x56]);
        tables
    }

    fn dir_entry_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn fw_backup_writes_five_validated_tables_with_no_temp_leftovers() {
        let root = temp_dir("fw-write");
        let dest = root.join("fw-backups").join("20261220-105507");
        let tables = customized_tables();

        let paths = write_atomic_fw_backup(&tables, &dest).unwrap();
        assert_eq!(paths.len(), 5);
        let mut expected: Vec<String> = TableId::ALL
            .iter()
            .map(|id| id.filename().to_owned())
            .collect();
        expected.sort();
        assert_eq!(dir_entry_names(&dest), expected, "no .tmp files may remain");
        for (id, path) in TableId::ALL.into_iter().zip(&paths) {
            assert_eq!(fs::read(path).unwrap().as_slice(), tables.table(id));
        }

        // Snapshot round-trips through strict restore validation and discovery helpers.
        let staged = validate_backup_source(&dest, None).unwrap();
        assert_eq!(staged.len(), 5);
        assert!(staged.iter().all(|s| s.validation.valid));
        assert!(is_complete_fw_backup_dir(&dest));

        // Re-writing the same snapshot directory atomically replaces files in place.
        let again = write_atomic_fw_backup(&DeviceTables::demo_baseline(), &dest).unwrap();
        assert_eq!(again, paths);
        assert_eq!(dir_entry_names(&dest), expected);
        assert_eq!(
            fs::read(dest.join(TableId::Lighting.filename()))
                .unwrap()
                .as_slice(),
            DeviceTables::demo_baseline().table(TableId::Lighting)
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fw_backup_rejects_invalid_table_before_any_disk_write() {
        let root = temp_dir("fw-invalid");
        let dest = root.join("snapshot");
        let mut tables = DeviceTables::demo_baseline();
        let fn_table = tables.table_mut(TableId::Fn);
        fn_table[638] = 0x00;
        fn_table[639] = 0x00;

        let err = write_atomic_fw_backup(&tables, &dest).unwrap_err();
        assert!(matches!(err, BackupError::Validation(_)), "{err:?}");
        assert!(!dest.exists(), "SR-3 failure must create zero files/dirs");

        // A regular file at the destination path is refused.
        let file_dest = root.join("not-a-dir");
        fs::write(&file_dest, b"x").unwrap();
        assert!(matches!(
            write_atomic_fw_backup(&DeviceTables::demo_baseline(), &file_dest),
            Err(BackupError::InvalidSource(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn atomic_write_fsync_creates_parents_and_replaces_atomically() {
        let root = temp_dir("fsync-write");
        let target = root.join("a").join("b").join("file.bin");
        atomic_write_fsync(&target, b"first").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");
        atomic_write_fsync(&target, b"second payload").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second payload");
        assert_eq!(dir_entry_names(target.parent().unwrap()), vec!["file.bin"]);

        // Writing onto an existing directory fails and leaves no temp file behind.
        let dir_target = root.join("a").join("b");
        assert!(atomic_write_fsync(&dir_target, b"x").is_err());
        assert_eq!(dir_entry_names(&root.join("a")), vec!["b"]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fw_backup_dir_names_are_utc_yyyymmdd_hhmmss() {
        assert_eq!(fw_backup_dir_name(0), "19700101-000000");
        assert_eq!(fw_backup_dir_name(951_782_400), "20000229-000000");
        assert_eq!(fw_backup_dir_name(1_797_764_107), "20261220-105507");
        assert_eq!(fw_backup_dir_name(4_102_444_799), "20991231-235959");
        assert_eq!(fw_backup_dir_name(4_107_542_400), "21000301-000000");

        assert_eq!(
            parse_fw_backup_dir_name("20261220-105507"),
            Some((20_261_220, 105_507, 0))
        );
        assert_eq!(
            parse_fw_backup_dir_name("20261220-105507-3"),
            Some((20_261_220, 105_507, 3))
        );
        for bad in [
            "",
            "20261220",
            "20261220_105507",
            "2026122a-105507",
            "20261220-105507-",
            "20261220-105507-0",
            "20261220-105507x",
            "20261220-1055071",
            "probe-restore",
        ] {
            assert_eq!(parse_fw_backup_dir_name(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn fw_backups_root_follows_xdg_state_home_spec() {
        let home = Path::new("/home/tester");
        assert_eq!(
            resolve_fw_backups_root(Some(OsStr::new("/var/state")), Some(home)),
            Some(PathBuf::from("/var/state/c989m/fw-backups"))
        );
        // Unset, empty, or relative XDG_STATE_HOME falls back to ~/.local/state.
        for xdg in [None, Some(""), Some("relative/state")] {
            assert_eq!(
                resolve_fw_backups_root(xdg.map(OsStr::new), Some(home)),
                Some(PathBuf::from("/home/tester/.local/state/c989m/fw-backups")),
                "{xdg:?}"
            );
        }
        assert_eq!(resolve_fw_backups_root(None, None), None);
        assert_eq!(resolve_fw_backups_root(Some(OsStr::new("rel")), None), None);
        assert!(
            default_fw_backups_root()
                .is_none_or(|p| p.ends_with("c989m/fw-backups") && p.is_absolute())
        );
    }

    #[test]
    fn new_fw_backup_dir_is_read_only_and_avoids_collisions() {
        let root = temp_dir("fw-new");
        let ts = 1_797_764_107;
        let first = new_fw_backup_dir_in(&root, ts);
        assert_eq!(first, root.join("20261220-105507"));
        assert!(!first.exists(), "path generation must not touch disk");

        fs::create_dir_all(&first).unwrap();
        assert_eq!(
            new_fw_backup_dir_in(&root, ts),
            root.join("20261220-105507-1")
        );
        fs::create_dir_all(root.join("20261220-105507-1")).unwrap();
        assert_eq!(
            new_fw_backup_dir_in(&root, ts),
            root.join("20261220-105507-2")
        );

        assert!(new_fw_backup_dir().is_none_or(|p| {
            p.file_name()
                .and_then(OsStr::to_str)
                .and_then(parse_fw_backup_dir_name)
                .is_some()
        }));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn latest_fw_backup_dir_picks_newest_complete_valid_snapshot() {
        let root = temp_dir("fw-latest");
        assert_eq!(latest_fw_backup_dir_in(&root), None);
        assert_eq!(latest_fw_backup_dir_in(&root.join("missing")), None);

        let tables = customized_tables();
        let older = root.join("20261219-235959");
        let newest_valid = root.join("20261220-105507-1");
        write_atomic_fw_backup(&tables, &older).unwrap();
        write_atomic_fw_backup(&tables, root.join("20261220-105507")).unwrap();
        write_atomic_fw_backup(&tables, &newest_valid).unwrap();

        // Newer but incomplete (missing fn table) snapshot is skipped.
        let incomplete = root.join("20261221-000000");
        write_atomic_fw_backup(&tables, &incomplete).unwrap();
        fs::remove_file(incomplete.join(TableId::Fn.filename())).unwrap();

        // Newer but corrupt (bad wheel tail) snapshot is skipped.
        let corrupt = root.join("20261222-000000");
        write_atomic_fw_backup(&tables, &corrupt).unwrap();
        let wheel = corrupt.join(TableId::Wheel.filename());
        let mut raw = fs::read(&wheel).unwrap();
        raw[62] = 0;
        fs::write(&wheel, raw).unwrap();

        // Non-timestamp directories and plain files are ignored.
        write_atomic_fw_backup(&tables, root.join("zzzz-manual")).unwrap();
        fs::write(root.join("20991231-235959"), b"not a dir").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&older, root.join("20991231-000000")).unwrap();

        assert_eq!(latest_fw_backup_dir_in(&root), Some(newest_valid.clone()));
        assert_eq!(
            list_fw_backup_dirs_in(&root),
            vec![newest_valid, root.join("20261220-105507"), older.clone()]
        );
        assert!(!is_complete_fw_backup_dir(&incomplete));
        assert!(!is_complete_fw_backup_dir(&corrupt));
        assert!(is_complete_fw_backup_dir(&older));

        let _ = fs::remove_dir_all(&root);
    }
}
