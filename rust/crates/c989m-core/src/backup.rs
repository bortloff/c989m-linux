//! Atomic 5-table `.bin` backup writer, discovery, pre-flight validation, and diff-only restore.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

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
}
