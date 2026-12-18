"""Safe backup discovery, strict validation, diffing, and restore for Cloud Nine C989M."""

from __future__ import annotations

import argparse
import dataclasses
import pathlib
from typing import Iterable

from c989m.codec import (
    LIGHT_NAMES,
    WHEEL_NAMES,
    format_key_spec,
    format_rgb,
)
from c989m.keymap import KEYMAP_SLOTS, LED_SLOTS, key_slot_label, led_slot_label
from c989m.protocol import (
    C989MDevice,
    TABLES,
    TABLES_BY_FILENAME,
    checksum16,
)

CANONICAL_TABLES: tuple[str, ...] = ("top", "lighting", "settings", "wheel", "fn")
DEFAULT_BACKUP_DIR = "~/.config/c989m/backup"
TAIL_MAGIC = b"\xaa\x55"


@dataclasses.dataclass
class ValidationResult:
    """Outcome of strict structural validation for a single table payload."""

    table: str
    valid: bool
    errors: list[str]
    warnings: list[str]
    checksum: int


@dataclasses.dataclass
class TableDiff:
    """Byte-level and semantic diff between current device table and target backup."""

    table: str
    changed: bool
    changed_bytes: int
    details: list[str]


@dataclasses.dataclass
class TableRestoreOutcome:
    """Per-table result produced by restore_backups."""

    table: str
    path: pathlib.Path
    validation: ValidationResult
    diff: TableDiff
    status: str  # "restored" | "skipped" | "would_write"
    verified: bool = False


@dataclasses.dataclass
class RestoreReport:
    """Aggregate report returned by restore_backups."""

    source: pathlib.Path
    dry_run: bool
    outcomes: list[TableRestoreOutcome]

    @property
    def restored_tables(self) -> list[str]:
        return [o.table for o in self.outcomes if o.status == "restored"]

    @property
    def skipped_tables(self) -> list[str]:
        return [o.table for o in self.outcomes if o.status == "skipped"]

    @property
    def would_write_tables(self) -> list[str]:
        return [o.table for o in self.outcomes if o.status == "would_write"]


def _validate_keymap_table(data: bytes, errors: list[str], warnings: list[str]) -> None:
    if data[638:640] != TAIL_MAGIC:
        errors.append(
            f"Invalid tail magic at bytes 638..639: expected aa55, got {data[638:640].hex()}"
        )
    if data[636:638] != b"\x00\x00":
        warnings.append(
            f"Non-zero reserved bytes at 636..637: {data[636:638].hex()}"
        )

    for slot in range(KEYMAP_SLOTS):
        entry = data[slot * 4 : slot * 4 + 4]
        b0, b1, b2, b3 = entry
        label = key_slot_label(slot)
        slot_desc = f"slot {slot} ({label})" if label != f"slot{slot}" else f"slot {slot}"

        if b0 == 0x00:
            if entry != b"\x00\x00\x00\x00":
                warnings.append(
                    f"{slot_desc}: non-zero bytes with tag 0x00 ({entry.hex()})"
                )
        elif b0 == 0x01:
            if b1 != 0x01 or b3 != 0x00:
                warnings.append(
                    f"{slot_desc}: non-standard mouse slot encoding ({entry.hex()})"
                )
        elif b0 == 0x02:
            if b3 != 0x00:
                warnings.append(
                    f"{slot_desc}: non-zero trailing byte in key slot ({entry.hex()})"
                )
        elif b0 == 0x03:
            if b3 != 0x00:
                warnings.append(
                    f"{slot_desc}: non-zero trailing byte in consumer slot ({entry.hex()})"
                )
        elif b0 == 0x05:
            if b1 not in (0x02, 0x03) or b3 != 0x00:
                warnings.append(
                    f"{slot_desc}: unrecognized host/blank encoding ({entry.hex()})"
                )
        else:
            warnings.append(
                f"{slot_desc}: unrecognized vendor slot encoding ({entry.hex()})"
            )


def _validate_lighting_record(
    rec: bytes,
    label: str,
    expected_mode_id: int | None,
    errors: list[str],
    warnings: list[str],
) -> None:
    mode_id = rec[0]
    if expected_mode_id is not None:
        if mode_id != expected_mode_id:
            errors.append(
                f"{label}: expected mode_id 0x{expected_mode_id:02x}, got 0x{mode_id:02x}"
            )
    else:
        if not (1 <= mode_id <= 19 or mode_id == 0x80):
            errors.append(
                f"{label}: invalid mode_id 0x{mode_id:02x} (expected 0x01..0x13 or 0x80)"
            )

    rainbow = rec[8]
    if rainbow not in (0, 1):
        errors.append(f"{label}: invalid rainbow flag {rainbow} (expected 0 or 1)")

    brightness = rec[9]
    if not (0 <= brightness <= 6):
        errors.append(f"{label}: brightness {brightness} out of range 0..6")

    speed = rec[10]
    if not (0 <= speed <= 9):
        errors.append(f"{label}: speed {speed} out of range 0..9")

    if rec[14:16] != TAIL_MAGIC:
        errors.append(
            f"{label}: invalid record tail expected aa55, got {rec[14:16].hex()}"
        )

    if any(rec[4:8]) or any(rec[11:14]):
        warnings.append(f"{label}: non-zero reserved bytes in lighting record ({rec.hex()})")


def _validate_lighting_table(data: bytes, errors: list[str], warnings: list[str]) -> None:
    # Chunks 0..4 (bytes 0..319): 20 x 16-byte mode records
    for idx in range(20):
        rec = data[idx * 16 : (idx + 1) * 16]
        expected_id = 0x80 if idx == 19 else (idx + 1)
        _validate_lighting_record(
            rec,
            f"mode record {idx} (offset {idx * 16})",
            expected_id,
            errors,
            warnings,
        )

    # Chunks 5..7 (bytes 320..511): zero padding
    pad_5_7 = data[320:512]
    nonzero_pad = sum(1 for b in pad_5_7 if b != 0)
    if nonzero_pad:
        errors.append(
            f"Lighting padding chunks 5..7 (bytes 320..511) must be zero ({nonzero_pad} non-zero bytes)"
        )

    # Chunks 8..16 (bytes 512..1087): 144 x 4-byte per-key LED slots with 0x80 prefix
    bad_perkey: list[tuple[int, int]] = []
    for slot in range(LED_SLOTS):
        prefix = data[512 + slot * 4]
        if prefix != 0x80:
            bad_perkey.append((slot, prefix))
    if bad_perkey:
        sample = ", ".join(f"slot {s}=0x{p:02x}" for s, p in bad_perkey[:5])
        suffix = f" (+{len(bad_perkey) - 5} more)" if len(bad_perkey) > 5 else ""
        errors.append(
            f"Per-key LED prefix mismatch (expected 0x80) in {len(bad_perkey)} slot(s): {sample}{suffix}"
        )

    # Chunk 17 (bytes 1088..1151): active mode record + 48 bytes zero padding
    _validate_lighting_record(
        data[1088:1104],
        "chunk 17 active mode record (offset 1088)",
        None,
        errors,
        warnings,
    )
    chunk17_rest = data[1104:1152]
    nonzero_rest = sum(1 for b in chunk17_rest if b != 0)
    if nonzero_rest:
        errors.append(
            f"Chunk 17 trailing bytes 1104..1151 must be zero ({nonzero_rest} non-zero bytes)"
        )


def _validate_settings_table(data: bytes, errors: list[str], _warnings: list[str]) -> None:
    if data[62:64] != TAIL_MAGIC:
        errors.append(
            f"Invalid tail magic at bytes 62..63: expected aa55, got {data[62:64].hex()}"
        )


def _validate_wheel_table(data: bytes, errors: list[str], warnings: list[str]) -> None:
    if data[62:64] != TAIL_MAGIC:
        errors.append(
            f"Invalid tail magic at bytes 62..63: expected aa55, got {data[62:64].hex()}"
        )
    for slot in range(4):
        func = data[slot * 4]
        if not (0 <= func <= 5):
            errors.append(
                f"Smart Wheel slot {slot + 1}: function {func} (0x{func:02x}) out of range 0..5"
            )
    if any(data[16:62]):
        warnings.append("Smart Wheel reserved bytes 16..61 contain non-zero data")


def validate_table_payload(table_name: str, data: bytes | bytearray) -> ValidationResult:
    """Strictly validate a binary table payload before any flash write."""
    raw = bytes(data)
    csum = checksum16(raw)
    errors: list[str] = []
    warnings: list[str] = []

    if table_name not in TABLES:
        errors.append(
            f"Unknown table '{table_name}' (expected one of: {', '.join(CANONICAL_TABLES)})"
        )
        return ValidationResult(
            table=table_name,
            valid=False,
            errors=errors,
            warnings=warnings,
            checksum=csum,
        )

    spec = TABLES[table_name]
    if len(raw) != spec.size:
        errors.append(
            f"Table '{table_name}' size mismatch: expected {spec.size} bytes, got {len(raw)} bytes"
        )
        return ValidationResult(
            table=table_name,
            valid=False,
            errors=errors,
            warnings=warnings,
            checksum=csum,
        )

    if table_name in ("top", "fn"):
        _validate_keymap_table(raw, errors, warnings)
    elif table_name == "lighting":
        _validate_lighting_table(raw, errors, warnings)
    elif table_name == "settings":
        _validate_settings_table(raw, errors, warnings)
    elif table_name == "wheel":
        _validate_wheel_table(raw, errors, warnings)

    return ValidationResult(
        table=table_name,
        valid=len(errors) == 0,
        errors=errors,
        warnings=warnings,
        checksum=csum,
    )


def _normalize_requested_tables(tables: Iterable[str] | None) -> list[str] | None:
    if tables is None:
        return None
    requested = list(tables)
    if not requested:
        raise ValueError("Requested tables list cannot be empty")
    unknown = [t for t in requested if t not in TABLES]
    if unknown:
        raise ValueError(
            f"Unknown table name(s): {', '.join(unknown)} "
            f"(expected one of: {', '.join(CANONICAL_TABLES)})"
        )
    req_set = set(requested)
    return [t for t in CANONICAL_TABLES if t in req_set]


def discover_backup_files(
    source: str | pathlib.Path,
    tables: list[str] | None = None,
) -> dict[str, pathlib.Path]:
    """Locate backup .bin file(s) from a backup directory or single .bin path."""
    ordered_tables = _normalize_requested_tables(tables)
    src = pathlib.Path(source).expanduser()

    if not src.exists():
        raise FileNotFoundError(f"Backup source not found: {src}")

    if src.is_dir():
        found: dict[str, pathlib.Path] = {}
        if ordered_tables is not None:
            missing: list[str] = []
            for name in ordered_tables:
                p = src / TABLES[name].filename
                if p.is_file():
                    found[name] = p
                else:
                    missing.append(f"{name} ({TABLES[name].filename})")
            if missing:
                raise FileNotFoundError(
                    f"Missing requested backup file(s) in {src}: {', '.join(missing)}"
                )
            return found

        for name in CANONICAL_TABLES:
            p = src / TABLES[name].filename
            if p.is_file():
                found[name] = p
        if not found:
            expected = ", ".join(TABLES[t].filename for t in CANONICAL_TABLES)
            raise FileNotFoundError(
                f"No recognized backup files found in {src} (expected any of: {expected})"
            )
        return found

    if src.is_file():
        inferred = TABLES_BY_FILENAME.get(src.name)
        if ordered_tables is None:
            if inferred is None:
                raise ValueError(
                    f"Cannot infer table name from file '{src.name}'; "
                    f"pass --table ({', '.join(CANONICAL_TABLES)})"
                )
            return {inferred.name: src}

        if len(ordered_tables) != 1:
            raise ValueError(
                f"Single backup file '{src}' cannot be mapped to multiple tables: "
                f"{', '.join(ordered_tables)}"
            )
        target_table = ordered_tables[0]
        if inferred is not None and inferred.name != target_table:
            raise ValueError(
                f"Backup file '{src.name}' matches table '{inferred.name}', "
                f"which conflicts with requested table '{target_table}'"
            )
        return {target_table: src}

    raise ValueError(f"Backup source is neither a file nor a directory: {src}")


def _format_lighting_rec(rec: bytes) -> str:
    mode_id = rec[0]
    mode_name = LIGHT_NAMES.get(mode_id, f"0x{mode_id:02x}")
    color = format_rgb(rec[1], rec[2], rec[3])
    return f"mode={mode_name} color={color} rainbow={rec[8]} bri={rec[9]} spd={rec[10]}"


def diff_table_bytes(
    table_name: str,
    current: bytes | bytearray,
    target: bytes | bytearray,
) -> TableDiff:
    """Compute byte-count and human-readable semantic diff between two table images."""
    if table_name not in TABLES:
        raise ValueError(f"Unknown table '{table_name}'")
    spec = TABLES[table_name]
    cur = bytes(current)
    tgt = bytes(target)
    if len(cur) != spec.size or len(tgt) != spec.size:
        raise ValueError(
            f"Table '{table_name}' diff expects {spec.size}B images "
            f"(got current={len(cur)}B, target={len(tgt)}B)"
        )

    changed_bytes = sum(1 for a, b in zip(cur, tgt) if a != b)
    if changed_bytes == 0:
        return TableDiff(table=table_name, changed=False, changed_bytes=0, details=[])

    details: list[str] = []

    if table_name in ("top", "fn"):
        for slot in range(KEYMAP_SLOTS):
            c_entry = cur[slot * 4 : slot * 4 + 4]
            t_entry = tgt[slot * 4 : slot * 4 + 4]
            if c_entry != t_entry:
                label = key_slot_label(slot)
                slot_desc = f"{label} (slot {slot})" if label != f"slot{slot}" else f"slot {slot}"
                details.append(
                    f"{slot_desc}: {format_key_spec(c_entry)} -> {format_key_spec(t_entry)}"
                )
        if cur[636:640] != tgt[636:640]:
            details.append(
                f"tail/reserved 636..639: {cur[636:640].hex()} -> {tgt[636:640].hex()}"
            )

    elif table_name == "wheel":
        for slot in range(4):
            c_rec = cur[slot * 4 : slot * 4 + 4]
            t_rec = tgt[slot * 4 : slot * 4 + 4]
            if c_rec != t_rec:
                c_fn = WHEEL_NAMES.get(c_rec[0], str(c_rec[0]))
                t_fn = WHEEL_NAMES.get(t_rec[0], str(t_rec[0]))
                c_rgb = format_rgb(c_rec[1], c_rec[2], c_rec[3])
                t_rgb = format_rgb(t_rec[1], t_rec[2], t_rec[3])
                details.append(f"slot {slot + 1}: {c_fn} ({c_rgb}) -> {t_fn} ({t_rgb})")
        extra_diff = sum(1 for a, b in zip(cur[16:64], tgt[16:64]) if a != b)
        if extra_diff:
            details.append(f"reserved/tail bytes 16..63: {extra_diff} byte(s) changed")

    elif table_name == "settings":
        offsets = [i for i in range(spec.size) if cur[i] != tgt[i]]
        for idx in offsets[:12]:
            details.append(f"offset 0x{idx:02x}: 0x{cur[idx]:02x} -> 0x{tgt[idx]:02x}")
        if len(offsets) > 12:
            details.append(f"... and {len(offsets) - 12} more byte(s)")

    elif table_name == "lighting":
        if cur[1088:1104] != tgt[1088:1104]:
            details.append(
                f"active: {_format_lighting_rec(cur[1088:1104])} -> "
                f"{_format_lighting_rec(tgt[1088:1104])}"
            )

        changed_presets: list[str] = []
        for idx in range(20):
            c_rec = cur[idx * 16 : (idx + 1) * 16]
            t_rec = tgt[idx * 16 : (idx + 1) * 16]
            if c_rec != t_rec:
                mode_id = t_rec[0]
                name = LIGHT_NAMES.get(mode_id, f"0x{mode_id:02x}")
                changed_presets.append(
                    f"preset '{name}': {_format_lighting_rec(c_rec)} -> {_format_lighting_rec(t_rec)}"
                )
        if len(changed_presets) <= 4:
            details.extend(changed_presets)
        else:
            details.append(f"presets: {len(changed_presets)}/20 mode records changed")

        changed_leds: list[int] = [
            slot
            for slot in range(LED_SLOTS)
            if cur[512 + slot * 4 : 512 + slot * 4 + 4]
            != tgt[512 + slot * 4 : 512 + slot * 4 + 4]
        ]
        if changed_leds:
            if len(changed_leds) <= 6:
                parts = []
                for slot in changed_leds:
                    c_rgb = format_rgb(
                        cur[512 + slot * 4 + 1],
                        cur[512 + slot * 4 + 2],
                        cur[512 + slot * 4 + 3],
                    )
                    t_rgb = format_rgb(
                        tgt[512 + slot * 4 + 1],
                        tgt[512 + slot * 4 + 2],
                        tgt[512 + slot * 4 + 3],
                    )
                    parts.append(f"{led_slot_label(slot)} {c_rgb}->{t_rgb}")
                details.append(
                    f"per-key LEDs: {len(changed_leds)} changed ({', '.join(parts)})"
                )
            else:
                details.append(f"per-key LEDs: {len(changed_leds)}/144 slots changed")

        pad_diff = sum(1 for a, b in zip(cur[320:512], tgt[320:512]) if a != b)
        pad_diff += sum(1 for a, b in zip(cur[1104:1152], tgt[1104:1152]) if a != b)
        if pad_diff:
            details.append(f"padding bytes changed: {pad_diff}")

    return TableDiff(
        table=table_name,
        changed=True,
        changed_bytes=changed_bytes,
        details=details,
    )


def validate_backup_source(
    source: str | pathlib.Path,
    tables: list[str] | None = None,
) -> list[tuple[str, pathlib.Path, bytes, ValidationResult]]:
    """Discover, read, and validate all selected backup files offline."""
    discovered = discover_backup_files(source, tables=tables)
    results: list[tuple[str, pathlib.Path, bytes, ValidationResult]] = []
    for table_name in CANONICAL_TABLES:
        if table_name not in discovered:
            continue
        path = discovered[table_name]
        payload = path.read_bytes()
        validation = validate_table_payload(table_name, payload)
        results.append((table_name, path, payload, validation))
    return results


def restore_backups(
    dev: C989MDevice,
    source: str | pathlib.Path,
    tables: list[str] | None = None,
    *,
    dry_run: bool = False,
    skip_unchanged: bool = True,
    verify_readback: bool = True,
) -> RestoreReport:
    """Validate and restore C989M flash table backup(s) with safety guardrails."""
    staged = validate_backup_source(source, tables=tables)

    invalid = [(name, path, val) for name, path, _data, val in staged if not val.valid]
    if invalid:
        lines = ["Backup validation failed; aborting with zero device writes:"]
        for name, path, val in invalid:
            lines.append(f"  - {name} ({path}):")
            for err in val.errors:
                lines.append(f"      * {err}")
        raise ValueError("\n".join(lines))

    outcomes: list[TableRestoreOutcome] = []
    for table_name, path, target_bytes, validation in staged:
        spec = TABLES[table_name]
        current_bytes = bytes(dev.read_table(spec.read_op))
        diff = diff_table_bytes(table_name, current_bytes, target_bytes)

        if skip_unchanged and not diff.changed:
            outcomes.append(
                TableRestoreOutcome(
                    table=table_name,
                    path=path,
                    validation=validation,
                    diff=diff,
                    status="skipped",
                    verified=False,
                )
            )
            continue

        if dry_run:
            outcomes.append(
                TableRestoreOutcome(
                    table=table_name,
                    path=path,
                    validation=validation,
                    diff=diff,
                    status="would_write",
                    verified=False,
                )
            )
            continue

        dev.write_table(spec.write_op, target_bytes)
        verified = False
        if verify_readback:
            readback = bytes(dev.read_table(spec.read_op))
            if readback != target_bytes:
                mismatches = sum(1 for a, b in zip(readback, target_bytes) if a != b)
                first_off = next(
                    (i for i, (a, b) in enumerate(zip(readback, target_bytes)) if a != b),
                    min(len(readback), len(target_bytes)),
                )
                raise RuntimeError(
                    f"Read-back verification failed for '{table_name}' "
                    f"(04 {spec.read_op:02x}): {mismatches} mismatched byte(s), "
                    f"first mismatch at offset {first_off} "
                    f"(expected sum=0x{checksum16(target_bytes):04x}, "
                    f"got sum=0x{checksum16(readback):04x})"
                )
            verified = True

        outcomes.append(
            TableRestoreOutcome(
                table=table_name,
                path=path,
                validation=validation,
                diff=diff,
                status="restored",
                verified=verified,
            )
        )

    return RestoreReport(
        source=pathlib.Path(source).expanduser(),
        dry_run=dry_run,
        outcomes=outcomes,
    )


def register_subcommand(subparsers: argparse._SubParsersAction) -> argparse.ArgumentParser:
    """Register the `restore` CLI subcommand on an argparse subparsers group."""
    parser = subparsers.add_parser(
        "restore",
        help="Validate and restore flash table backup(s) from a directory or .bin file",
    )
    parser.add_argument(
        "source",
        nargs="?",
        default=DEFAULT_BACKUP_DIR,
        help=f"Backup directory or single .bin file (default: {DEFAULT_BACKUP_DIR})",
    )
    parser.add_argument(
        "-t",
        "--table",
        action="append",
        choices=list(TABLES.keys()),
        help="Specific table(s) to restore; default all found",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Show validation and diffs without writing to flash",
    )
    parser.add_argument(
        "--force-all",
        action="store_true",
        help="Write even if target bytes already match device",
    )
    parser.add_argument(
        "--no-verify",
        action="store_true",
        help="Skip read-back verification after write",
    )
    parser.add_argument(
        "--validate-only",
        action="store_true",
        help="Validate backup file(s) offline without opening the device",
    )
    return parser


def cmd_restore(dev: C989MDevice | None, args: argparse.Namespace) -> int:
    """Execute the `restore` CLI subcommand (supports dev=None with --validate-only)."""
    if getattr(args, "validate_only", False):
        staged = validate_backup_source(args.source, tables=args.table)
        all_valid = True
        for table_name, path, data, val in staged:
            state = "OK" if val.valid else "INVALID"
            print(
                f"[{state}] {table_name:8s} ({len(data):4d}B, sum=0x{val.checksum:04x}) <- {path}"
            )
            for warn in val.warnings:
                print(f"  WARN: {warn}")
            for err in val.errors:
                print(f"  ERROR: {err}")
            if not val.valid:
                all_valid = False
        return 0 if all_valid else 1

    if dev is None:
        raise ValueError("Device handle is required unless --validate-only is specified")

    report = restore_backups(
        dev,
        args.source,
        tables=args.table,
        dry_run=bool(args.dry_run),
        skip_unchanged=not bool(args.force_all),
        verify_readback=not bool(args.no_verify),
    )

    for outcome in report.outcomes:
        for warn in outcome.validation.warnings:
            print(f"WARN [{outcome.table}]: {warn}")

        if outcome.status == "skipped":
            print(f"[SKIP] {outcome.table:8s} unchanged ({outcome.path.name})")
        elif outcome.status == "would_write":
            print(
                f"[DRY-RUN] {outcome.table:8s} would write "
                f"({outcome.diff.changed_bytes} byte(s) differ) <- {outcome.path.name}"
            )
        else:
            v_tag = "verified" if outcome.verified else "unverified"
            print(
                f"[RESTORED] {outcome.table:8s} ({v_tag}, "
                f"{outcome.diff.changed_bytes} byte(s) changed) <- {outcome.path.name}"
            )

        for detail in outcome.diff.details:
            print(f"  {detail}")

    if report.dry_run:
        print(
            f"Dry run complete: {len(report.would_write_tables)} would write, "
            f"{len(report.skipped_tables)} unchanged."
        )
    else:
        print(
            f"Restore complete: {len(report.restored_tables)} written, "
            f"{len(report.skipped_tables)} skipped."
        )
    return 0


__all__ = [
    "CANONICAL_TABLES",
    "DEFAULT_BACKUP_DIR",
    "RestoreReport",
    "TableDiff",
    "TableRestoreOutcome",
    "ValidationResult",
    "cmd_restore",
    "diff_table_bytes",
    "discover_backup_files",
    "register_subcommand",
    "restore_backups",
    "validate_backup_source",
    "validate_table_payload",
]
