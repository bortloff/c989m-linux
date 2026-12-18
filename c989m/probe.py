"""Flash-frugal 6-color per-key LED hardware tester & matrix probe for Cloud Nine C989M.

Tests physical LEDs and matrix slot mappings from ``c989m.keymap`` on live
hardware using up to 6 distinct colors per single SPI flash write (via the
verified ``0x12``/``0x13`` lighting read-modify-write protocol only), with
mandatory pre-write recovery backup and automatic restore safety.
"""

from __future__ import annotations

import argparse
import dataclasses
import math
import pathlib
import shlex
import signal
import threading
import time
from typing import Any, Callable

from c989m.codec import parse_rgb
from c989m.keymap import (
    KEYMAP_SLOTS,
    KEYMAP_SLOTS_INFO,
    LED_SLOTS,
    LED_SLOTS_INFO,
    MATRIX_COLS,
    led_slot_label,
    list_slots,
    resolve_led_slot,
)
from c989m.protocol import C989MDevice, TABLES, atomic_write_bytes, checksum16
from c989m.restore import TableDiff, diff_table_bytes, validate_table_payload

DEFAULT_BACKUP_PATH = "~/.cache/c989m/probe-restore-0x12.bin"

# Maximally distinguishable 6-color palette on RGB mechanical switches.
PROBE_PALETTE: list[tuple[str, str]] = [
    ("RED", "#ff0000"),
    ("GREEN", "#00ff00"),
    ("BLUE", "#0044ff"),
    ("YELLOW", "#ffff00"),
    ("CYAN", "#00ffff"),
    ("MAGENTA", "#ff00ff"),
]

_CURATED_GROUPS: dict[str, tuple[str, list[str]]] = {
    "uncertain": (
        "Remaining unverified LED slots (none — all 114/114 hardware-verified)",
        [],
    ),
    "macros": (
        "Left-column macro & edit keys",
        ["M1", "M2", "M3", "M4", "COPY", "PASTE", "CUT", "SELECT_ALL"],
    ),
    "nav": (
        "Navigation, system & arrow cluster",
        ["PRTSC", "SCRLK", "PAUSE", "INSERT", "HOME", "PGUP", "DELETE", "END", "PGDN", "UP", "LEFT", "DOWN", "RIGHT"],
    ),
    "numpad": (
        "Full numpad block",
        [
            "NUMLOCK",
            "KP_SLASH",
            "KP_ASTERISK",
            "KP_MINUS",
            "KP_7",
            "KP_8",
            "KP_9",
            "KP_PLUS",
            "KP_4",
            "KP_5",
            "KP_6",
            "KP_1",
            "KP_2",
            "KP_3",
            "KP_0",
            "KP_DOT",
            "KP_ENTER",
        ],
    ),
    "bottom": (
        "Bottom modifier, Fn & split-spacebar keys",
        ["LFN", "LCTRL", "LWIN", "LALT", "LSPACE", "RSPACE", "RALT", "RFN", "MENU", "RCTRL"],
    ),
}


def _build_probe_groups() -> tuple[dict[str, list[str]], dict[str, str]]:
    groups: dict[str, list[str]] = {}
    descriptions: dict[str, str] = {}

    for name, (desc, keys) in _CURATED_GROUPS.items():
        groups[name] = list(keys)
        descriptions[name] = desc

    for row in range(7):
        row_name = f"row{row}"
        groups[row_name] = [
            info.name
            for slot, info in sorted(LED_SLOTS_INFO.items())
            if slot // MATRIX_COLS == row
        ]
        descriptions[row_name] = f"All mapped LED slots in physical row {row}"

    groups["inferred"] = [info.name for info in list_slots("led", status="inferred")]
    descriptions["inferred"] = "All mapped LED slots currently tagged inferred"

    groups["all"] = [info.name for info in list_slots("led")]
    descriptions["all"] = "All mapped LED slots"

    return groups, descriptions


PROBE_GROUPS, _PROBE_GROUP_DESCRIPTIONS = _build_probe_groups()


@dataclasses.dataclass(frozen=True)
class ProbeEntry:
    """A single LED slot and its assigned probe color within a batch."""

    slot: int
    label: str
    row: int
    col: int
    color_name: str
    color_hex: str
    status: str
    note: str


@dataclasses.dataclass(frozen=True)
class ProbeBatch:
    """A single flash batch of up to 6 distinct-color LED probe entries."""

    index: int
    total_batches: int
    entries: list[ProbeEntry]


@dataclasses.dataclass
class ProbeLightResult:
    """Outcome summary returned by ``run_probe_light``."""

    batch: ProbeBatch
    backup_path: pathlib.Path
    backup_written: bool
    backup_preserved: bool
    probe_written: bool
    restored: bool
    dry_run: bool
    brightness: int
    probe_payload: bytes


def _validate_lighting_or_raise(data: bytes | bytearray, context: str) -> bytes:
    raw = bytes(data)
    val = validate_table_payload("lighting", raw)
    if not val.valid:
        details = "; ".join(val.errors)
        raise ValueError(f"{context} failed lighting table validation: {details}")
    return raw


def build_probe_batches(
    group: str | None = None,
    slots: list[str] | None = None,
    *,
    batch_size: int = 6,
    only_inferred: bool = False,
) -> list[ProbeBatch]:
    """Resolve group or slot list, deduplicate preserving order, and chunk into batches."""
    if isinstance(batch_size, bool) or not isinstance(batch_size, int):
        raise ValueError(f"batch_size must be an integer, got {batch_size!r}")
    if not (1 <= batch_size <= len(PROBE_PALETTE)):
        raise ValueError(
            f"batch_size must be between 1 and {len(PROBE_PALETTE)}, got {batch_size}"
        )

    if group is not None and slots is not None:
        raise ValueError("Specify either 'group' or 'slots', not both")

    if group is None and slots is None:
        group = "uncertain"

    if group is not None:
        key = group.strip().lower()
        if key not in PROBE_GROUPS:
            available = ", ".join(PROBE_GROUPS.keys())
            raise ValueError(f"Unknown probe group '{group}' (available: {available})")
        raw_specs: list[str | int] = list(PROBE_GROUPS[key])
    else:
        assert slots is not None
        if not slots:
            raise ValueError("At least one slot must be specified")
        raw_specs = list(slots)

    deduped_slots: list[int] = []
    seen: set[int] = set()
    for spec in raw_specs:
        slot = resolve_led_slot(spec)
        if slot in seen:
            continue
        seen.add(slot)
        if only_inferred:
            info = LED_SLOTS_INFO.get(slot)
            if info is None or info.status != "inferred":
                continue
        deduped_slots.append(slot)

    if not deduped_slots:
        return []

    chunks = [
        deduped_slots[i : i + batch_size]
        for i in range(0, len(deduped_slots), batch_size)
    ]
    total = len(chunks)
    batches: list[ProbeBatch] = []

    for batch_idx, chunk in enumerate(chunks, start=1):
        entries: list[ProbeEntry] = []
        for color_idx, slot in enumerate(chunk):
            color_name, color_hex = PROBE_PALETTE[color_idx]
            info = LED_SLOTS_INFO.get(slot)
            if info is not None:
                label = info.name
                row, col = info.row, info.col
                status = info.status
                note = info.note
            else:
                label = led_slot_label(slot)
                row, col = divmod(slot, MATRIX_COLS)
                status = "unmapped"
                note = "Unmapped LED matrix slot"
            entries.append(
                ProbeEntry(
                    slot=slot,
                    label=label,
                    row=row,
                    col=col,
                    color_name=color_name,
                    color_hex=color_hex,
                    status=status,
                    note=note,
                )
            )
        batches.append(ProbeBatch(index=batch_idx, total_batches=total, entries=entries))

    return batches


def format_batch_legend(batch: ProbeBatch) -> str:
    """Format a clean table mapping probe colors to expected physical keys."""
    lines = [f"Batch {batch.index}/{batch.total_batches} ({len(batch.entries)} key(s)):"]
    label_w = max(12, *(len(e.label) for e in batch.entries)) if batch.entries else 12
    header = (
        f"{'Color':<8s} | {'Hex':<7s} | {'Slot':>4s} | {'Pos':<6s} | "
        f"{'Expected Key':<{label_w}s} | {'Status':<8s} | Note"
    )
    sep = (
        f"{'-' * 8}-+-{'-' * 7}-+-{'-' * 4}-+-{'-' * 6}-+-"
        f"{'-' * label_w}-+-{'-' * 8}-+-{'-' * 20}"
    )
    lines.append(header)
    lines.append(sep)
    for e in batch.entries:
        pos = f"r{e.row},c{e.col}"
        lines.append(
            f"{e.color_name:<8s} | {e.color_hex:<7s} | {e.slot:4d} | {pos:<6s} | "
            f"{e.label:<{label_w}s} | {e.status:<8s} | {e.note}"
        )
    return "\n".join(lines)


def build_probe_lighting_table(
    original_lighting: bytes,
    batch: ProbeBatch,
    *,
    brightness: int = 5,
) -> bytes:
    """Build a validated 1152-byte 0x12/0x13 lighting payload lighting only ``batch``.

    Preserves mode presets 0..18 (bytes 0..303), non-brightness fields of User
    preset 19 (bytes 304..319), and padding (bytes 320..511, 1104..1151).
    Clears all 144 per-key LEDs to ``80 00 00 00``, sets only the batch slots
    to their assigned probe RGB colors, and activates User mode ``0x80``.
    """
    if isinstance(brightness, bool) or not isinstance(brightness, int):
        raise ValueError(f"Brightness must be an integer in 1..6, got {brightness!r}")
    if not (1 <= brightness <= 6):
        raise ValueError(f"Probe brightness must be 1..6, got {brightness}")
    if not batch.entries:
        raise ValueError("Cannot build probe lighting table for an empty batch")

    orig = _validate_lighting_or_raise(original_lighting, "Original lighting table")
    buf = bytearray(orig)

    # Clear all 144 per-key LEDs (chunks 8..16, bytes 512..1087) to 80 00 00 00.
    for slot in range(LED_SLOTS):
        off = 512 + slot * 4
        buf[off : off + 4] = b"\x80\x00\x00\x00"

    # Light only the requested batch slots.
    for entry in batch.entries:
        if not (0 <= entry.slot < LED_SLOTS):
            raise ValueError(f"Probe LED slot {entry.slot} out of range (0..{LED_SLOTS - 1})")
        r, g, b = parse_rgb(entry.color_hex)
        off = 512 + entry.slot * 4
        buf[off : off + 4] = bytes([0x80, r, g, b])

    # Activate User mode (0x80) at preset index 19 (304:320) and chunk 17 active (1088:1104).
    rec = bytearray(buf[304:320])
    rec[0] = 0x80
    rec[9] = brightness
    rec[14:16] = b"\xaa\x55"
    buf[304:320] = rec
    buf[1088:1104] = rec

    result = bytes(buf)
    _validate_lighting_or_raise(result, "Generated probe lighting table")
    return result


def _is_valid_backup_file(path: pathlib.Path) -> bool:
    if not path.is_file():
        return False
    try:
        raw = path.read_bytes()
    except OSError:
        return False
    return validate_table_payload("lighting", raw).valid


def save_original_lighting(
    data: bytes,
    backup_path: pathlib.Path,
    *,
    overwrite: bool = False,
) -> tuple[pathlib.Path, bool]:
    """Save a validated 1152-byte lighting table to ``backup_path``.

    If ``backup_path`` already exists and contains a valid lighting table, it is
    preserved (returning ``(path, False)``) unless ``overwrite=True`` is passed,
    so subsequent probe runs do not clobber the user's true original lighting.
    """
    raw = _validate_lighting_or_raise(data, "Backup lighting payload")
    target = pathlib.Path(backup_path).expanduser()

    if target.exists():
        if target.is_dir():
            raise IsADirectoryError(f"Backup path is a directory: {target}")
        if not overwrite and _is_valid_backup_file(target):
            return target, False

    atomic_write_bytes(target, raw)
    return target, True


def run_probe_light(
    dev: C989MDevice,
    batch: ProbeBatch,
    *,
    backup_path: pathlib.Path,
    brightness: int = 5,
    dry_run: bool = False,
    restore_after: bool = True,
    hold_seconds: float | None = None,
    overwrite_backup: bool = False,
    wait_fn: Callable[[], None] | None = None,
) -> ProbeLightResult:
    """Safely flash a 1-to-6 color probe batch to ``0x13`` with backup & restore."""
    if hold_seconds is not None:
        if (
            isinstance(hold_seconds, bool)
            or not isinstance(hold_seconds, (int, float))
            or not math.isfinite(hold_seconds)
            or hold_seconds < 0
        ):
            raise ValueError(
                f"hold_seconds must be a finite number >= 0, got {hold_seconds!r}"
            )

    spec = TABLES["lighting"]
    resolved_backup = pathlib.Path(backup_path).expanduser()
    restored = False
    try:
        current_lighting = _validate_lighting_or_raise(
            dev.read_table(spec.read_op),
            "Device 0x12 lighting table",
        )
        probe_payload = build_probe_lighting_table(
            current_lighting, batch, brightness=brightness
        )

        if dry_run:
            preserved = (not overwrite_backup) and _is_valid_backup_file(resolved_backup)
            return ProbeLightResult(
                batch=batch,
                backup_path=resolved_backup,
                backup_written=False,
                backup_preserved=preserved,
                probe_written=False,
                restored=False,
                dry_run=True,
                brightness=brightness,
                probe_payload=probe_payload,
            )

        resolved_backup, wrote_new = save_original_lighting(
            current_lighting,
            resolved_backup,
            overwrite=overwrite_backup,
        )
        backup_preserved = not wrote_new
        restore_bytes = _validate_lighting_or_raise(
            resolved_backup.read_bytes(),
            f"Saved backup '{resolved_backup}'",
        )

        dev.write_table(spec.write_op, probe_payload)

        if not restore_after:
            return ProbeLightResult(
                batch=batch,
                backup_path=resolved_backup,
                backup_written=wrote_new,
                backup_preserved=backup_preserved,
                probe_written=True,
                restored=False,
                dry_run=False,
                brightness=brightness,
                probe_payload=probe_payload,
            )

        deferred_sigint = False
        try:
            if wait_fn is not None:
                wait_fn()
            elif hold_seconds is not None:
                time.sleep(hold_seconds)
            else:
                input("Press Enter to restore original lighting...")
        finally:
            in_main = threading.current_thread() is threading.main_thread()
            prev_handler: Any = None
            if in_main:
                def _defer_sigint(_signum: int, _frame: Any) -> None:
                    nonlocal deferred_sigint
                    deferred_sigint = True

                prev_handler = signal.signal(signal.SIGINT, _defer_sigint)
            try:
                dev.write_table(spec.write_op, restore_bytes)
                restored = True
            finally:
                if in_main and prev_handler is not None:
                    signal.signal(signal.SIGINT, prev_handler)

        if deferred_sigint:
            raise KeyboardInterrupt()
    except KeyboardInterrupt as exc:
        setattr(exc, "probe_restored", restored)
        setattr(exc, "probe_backup_path", resolved_backup)
        raise

    return ProbeLightResult(
        batch=batch,
        backup_path=resolved_backup,
        backup_written=wrote_new,
        backup_preserved=backup_preserved,
        probe_written=True,
        restored=True,
        dry_run=False,
        brightness=brightness,
        probe_payload=probe_payload,
    )


def _restore_probe_lighting_detail(
    dev: C989MDevice,
    backup_path: pathlib.Path,
    *,
    dry_run: bool = False,
    remove_backup: bool = False,
) -> tuple[bool, bool, TableDiff, pathlib.Path]:
    target = pathlib.Path(backup_path).expanduser()
    if not target.is_file():
        raise FileNotFoundError(f"Probe lighting backup not found: {target}")

    backup_bytes = _validate_lighting_or_raise(
        target.read_bytes(),
        f"Probe lighting backup '{target}'",
    )

    spec = TABLES["lighting"]
    current_bytes = bytes(dev.read_table(spec.read_op))
    diff = diff_table_bytes("lighting", current_bytes, backup_bytes)

    if not diff.changed:
        if remove_backup and not dry_run:
            target.unlink(missing_ok=True)
        return False, False, diff, target

    if dry_run:
        return False, True, diff, target

    dev.write_table(spec.write_op, backup_bytes)
    readback = bytes(dev.read_table(spec.read_op))
    if readback != backup_bytes:
        mismatches = sum(1 for a, b in zip(readback, backup_bytes) if a != b)
        first_off = next(
            (i for i, (a, b) in enumerate(zip(readback, backup_bytes)) if a != b),
            min(len(readback), len(backup_bytes)),
        )
        raise RuntimeError(
            f"Read-back verification failed restoring lighting (04 {spec.read_op:02x}): "
            f"{mismatches} mismatched byte(s), first mismatch at offset {first_off} "
            f"(expected sum=0x{checksum16(backup_bytes):04x}, "
            f"got sum=0x{checksum16(readback):04x})"
        )

    if remove_backup:
        target.unlink(missing_ok=True)

    return True, True, diff, target


def restore_probe_lighting(
    dev: C989MDevice,
    backup_path: pathlib.Path,
    *,
    dry_run: bool = False,
    remove_backup: bool = False,
) -> bool:
    """Restore original lighting from ``backup_path`` to ``0x13`` with read-back check.

    Returns ``True`` if a flash write was performed, ``False`` if skipped because
    device lighting already matched the backup or ``dry_run=True``.
    """
    wrote, _changed, _diff, _target = _restore_probe_lighting_detail(
        dev,
        backup_path,
        dry_run=dry_run,
        remove_backup=remove_backup,
    )
    return wrote


def format_coverage_report() -> str:
    """Summarize verified vs inferred slot coverage and 6-color batch counts."""
    km_mapped = len(KEYMAP_SLOTS_INFO)
    km_verified = sum(1 for info in KEYMAP_SLOTS_INFO.values() if info.status == "verified")
    km_inferred = km_mapped - km_verified

    led_mapped = len(LED_SLOTS_INFO)
    led_verified = sum(1 for info in LED_SLOTS_INFO.values() if info.status == "verified")
    led_inferred = led_mapped - led_verified

    palette_size = len(PROBE_PALETTE)
    lines = [
        "=== C989M Matrix Verification Coverage ===",
        (
            f"Keymap (0x10/0x26): {km_mapped}/{KEYMAP_SLOTS} mapped "
            f"(verified: {km_verified}, inferred: {km_inferred}, "
            f"unmapped: {KEYMAP_SLOTS - km_mapped})"
        ),
        (
            f"Per-Key LED (0x12): {led_mapped}/{LED_SLOTS} mapped "
            f"(verified: {led_verified}, inferred: {led_inferred}, "
            f"unmapped: {LED_SLOTS - led_mapped})"
        ),
        "",
        f"Probe Groups ({palette_size} colors/flash: "
        + ", ".join(name for name, _hex in PROBE_PALETTE)
        + "):",
        (
            f"{'GROUP':<10s} | {'KEYS':>4s} | {'VER':>3s} | {'INF':>3s} | "
            f"{'BATCHES':>7s} | {'INF-ONLY':>8s} | DESCRIPTION"
        ),
        f"{'-' * 10}-+-{'-' * 4}-+-{'-' * 3}-+-{'-' * 3}-+-{'-' * 7}-+-{'-' * 8}-+-{'-' * 24}",
    ]

    for group_name, slot_names in PROBE_GROUPS.items():
        resolved = [resolve_led_slot(s) for s in slot_names]
        total = len(resolved)
        ver = sum(
            1
            for s in resolved
            if s in LED_SLOTS_INFO and LED_SLOTS_INFO[s].status == "verified"
        )
        inf = sum(
            1
            for s in resolved
            if s in LED_SLOTS_INFO and LED_SLOTS_INFO[s].status == "inferred"
        )
        batches_all = math.ceil(total / palette_size) if total else 0
        batches_inf = math.ceil(inf / palette_size) if inf else 0
        desc = _PROBE_GROUP_DESCRIPTIONS.get(group_name, "")
        lines.append(
            f"{group_name:<10s} | {total:4d} | {ver:3d} | {inf:3d} | "
            f"{batches_all:7d} | {batches_inf:8d} | {desc}"
        )

    if led_inferred == 0:
        lines.extend(
            [
                "",
                f"All {led_verified}/{led_mapped} mapped LED slots are hardware-verified (100%).",
                "6-color LED hardware test quick start:",
                "  c989mctl probe plan --group numpad",
                "  c989mctl probe light --group numpad",
            ]
        )
    else:
        lines.extend(
            [
                "",
                "Quick start (remaining unverified LED slot(s)):",
                "  c989mctl probe plan --group uncertain",
                "  c989mctl probe light --group uncertain",
            ]
        )
    return "\n".join(lines)


def probe_needs_device(args: argparse.Namespace) -> bool:
    """Return False for offline subcommands (`report`, `plan`), True for `light`/`restore`."""
    return getattr(args, "probe_cmd", None) not in ("plan", "report")


def _add_selection_args(parser: argparse.ArgumentParser) -> None:
    sel = parser.add_mutually_exclusive_group()
    sel.add_argument(
        "--group",
        choices=list(PROBE_GROUPS.keys()),
        default=None,
        help="Curated slot group to probe (default: uncertain)",
    )
    sel.add_argument(
        "--slots",
        nargs="+",
        metavar="SLOT",
        default=None,
        help="Explicit key names, aliases, or LED slot numbers (0..143)",
    )


def register_subcommand(subparsers: argparse._SubParsersAction[Any]) -> argparse.ArgumentParser:
    """Register the `probe` CLI subcommand tree on an argparse subparsers group."""
    p_probe = subparsers.add_parser(
        "probe",
        help="6-color per-key LED hardware tester & matrix verification probe",
    )
    probe_sub = p_probe.add_subparsers(dest="probe_cmd", required=True)

    probe_sub.add_parser(
        "report",
        help="Show verified vs inferred matrix coverage and batch counts (offline)",
    )

    p_plan = probe_sub.add_parser(
        "plan",
        help="Preview 6-color probe batches and legends without touching hardware (offline)",
    )
    _add_selection_args(p_plan)
    p_plan.add_argument(
        "--batch-size",
        type=int,
        default=len(PROBE_PALETTE),
        help=f"Keys per flash batch, 1..{len(PROBE_PALETTE)} (default: {len(PROBE_PALETTE)})",
    )
    p_plan.add_argument(
        "--only-inferred",
        action="store_true",
        help="Include only LED slots currently tagged 'inferred'",
    )

    p_light = probe_sub.add_parser(
        "light",
        help="Flash one 6-color probe batch to 0x13 with automatic backup & restore",
    )
    _add_selection_args(p_light)
    p_light.add_argument(
        "--batch",
        type=int,
        default=1,
        help="1-based batch number to flash (default: 1)",
    )
    p_light.add_argument(
        "--batch-size",
        type=int,
        default=len(PROBE_PALETTE),
        help=f"Keys per flash batch, 1..{len(PROBE_PALETTE)} (default: {len(PROBE_PALETTE)})",
    )
    p_light.add_argument(
        "--only-inferred",
        action="store_true",
        help="Include only LED slots currently tagged 'inferred'",
    )
    p_light.add_argument(
        "-b",
        "--brightness",
        type=int,
        default=5,
        help="User-mode brightness 1..6 during probe (default: 5)",
    )
    p_light.add_argument(
        "--dry-run",
        action="store_true",
        help="Read device and validate payload without writing backup or flashing 0x13",
    )
    p_light.add_argument(
        "--no-restore",
        action="store_true",
        help="Leave probe colors lit after flashing; restore later with 'c989mctl probe restore'",
    )
    p_light.add_argument(
        "--hold-seconds",
        type=float,
        default=None,
        help="Hold probe pattern for SEC seconds before auto-restoring (default: wait for Enter)",
    )
    p_light.add_argument(
        "--backup-file",
        default=DEFAULT_BACKUP_PATH,
        help=f"Recovery backup path for original 0x12 table (default: {DEFAULT_BACKUP_PATH})",
    )
    p_light.add_argument(
        "--overwrite-backup",
        action="store_true",
        help="Replace an existing valid backup file with current device lighting",
    )

    p_restore = probe_sub.add_parser(
        "restore",
        help="Restore original 0x12 lighting table from the probe recovery backup",
    )
    p_restore.add_argument(
        "--backup-file",
        default=DEFAULT_BACKUP_PATH,
        help=f"Recovery backup path to restore from (default: {DEFAULT_BACKUP_PATH})",
    )
    p_restore.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate backup and show diff without writing to flash",
    )
    p_restore.add_argument(
        "--keep-backup",
        action="store_true",
        help="Keep the backup file on disk after restoring",
    )

    return p_probe


def _format_restore_command(backup_file_arg: str) -> str:
    if backup_file_arg == DEFAULT_BACKUP_PATH:
        return "c989mctl probe restore"
    return f"c989mctl probe restore --backup-file {shlex.quote(backup_file_arg)}"


def _format_empty_batches_message(args: argparse.Namespace) -> str:
    led_mapped = len(LED_SLOTS_INFO)
    led_verified = sum(1 for info in LED_SLOTS_INFO.values() if info.status == "verified")
    only_inferred = bool(getattr(args, "only_inferred", False))
    group_name = (args.group or "uncertain").strip().lower() if args.slots is None else None
    if led_verified == led_mapped and (only_inferred or group_name in ("uncertain", "inferred")):
        return (
            f"All {led_verified}/{led_mapped} mapped LED slots are hardware-verified. "
            "No matching LED slots to probe (try --group numpad or --group macros to test LEDs)."
        )
    return "No matching LED slots to probe."


def cmd_probe(dev: C989MDevice | None, args: argparse.Namespace) -> int:
    """Execute a `probe` CLI subcommand."""
    action = args.probe_cmd

    if action == "report":
        print(format_coverage_report())
        return 0

    if action == "plan":
        batches = build_probe_batches(
            group=args.group,
            slots=args.slots,
            batch_size=args.batch_size,
            only_inferred=bool(args.only_inferred),
        )
        if not batches:
            print(_format_empty_batches_message(args))
            return 0
        total_keys = sum(len(b.entries) for b in batches)
        source_desc = (
            f"group={args.group or 'uncertain'}"
            if args.slots is None
            else f"slots={len(args.slots)} specified"
        )
        print(
            f"Probe plan ({source_desc}): {total_keys} key(s) in "
            f"{len(batches)} batch(es) ({len(batches)} SPI flash write(s) if stepped):"
        )
        for batch in batches:
            print()
            print(format_batch_legend(batch))
        return 0

    if dev is None:
        raise RuntimeError(f"Device connection is required for 'probe {action}'")

    if action == "light":
        batches = build_probe_batches(
            group=args.group,
            slots=args.slots,
            batch_size=getattr(args, "batch_size", len(PROBE_PALETTE)),
            only_inferred=bool(getattr(args, "only_inferred", False)),
        )
        if not batches:
            print(_format_empty_batches_message(args))
            return 0
        if not (1 <= args.batch <= len(batches)):
            raise ValueError(
                f"--batch must be between 1 and {len(batches)}, got {args.batch}"
            )
        batch = batches[args.batch - 1]
        print(format_batch_legend(batch))

        backup_arg = str(args.backup_file)
        try:
            result = run_probe_light(
                dev,
                batch,
                backup_path=pathlib.Path(backup_arg),
                brightness=args.brightness,
                dry_run=bool(args.dry_run),
                restore_after=not bool(args.no_restore),
                hold_seconds=args.hold_seconds,
                overwrite_backup=bool(args.overwrite_backup),
            )
        except KeyboardInterrupt as exc:
            if getattr(exc, "probe_restored", False):
                print("\nInterrupted — original lighting restored.")
            else:
                bak = getattr(exc, "probe_backup_path", pathlib.Path(backup_arg).expanduser())
                cmd = _format_restore_command(backup_arg)
                print(
                    f"\nInterrupted — original lighting restore did NOT complete. "
                    f"Backup path: {bak}\n"
                    f"Restore manually with:\n  {cmd}"
                )
            return 130

        if result.dry_run:
            print(
                f"[DRY-RUN] Validated probe payload (1152B, sum=0x{checksum16(result.probe_payload):04x}, "
                f"brightness={result.brightness}); 0 flash writes. Backup path: {result.backup_path}"
            )
            if result.backup_preserved:
                print(
                    f"NOTE: Existing valid original backup at {result.backup_path} would be preserved "
                    "(pass --overwrite-backup to replace)."
                )
            return 0

        if result.backup_preserved:
            print(
                f"NOTE: Preserved existing original lighting backup at {result.backup_path} "
                "(pass --overwrite-backup to replace)."
            )
        elif result.backup_written:
            print(f"Saved original lighting backup -> {result.backup_path}")

        if result.restored:
            print("Restored original lighting to device.")
        else:
            cmd = _format_restore_command(backup_arg)
            print(
                f"Probe pattern left lit (brightness={result.brightness}). "
                f"Restore original lighting later with:\n  {cmd}"
            )
        return 0

    if action == "restore":
        dry_run = bool(args.dry_run)
        remove_backup = not bool(args.keep_backup)
        wrote, changed, diff, target = _restore_probe_lighting_detail(
            dev,
            pathlib.Path(args.backup_file),
            dry_run=dry_run,
            remove_backup=remove_backup,
        )
        if not changed:
            print(f"[SKIP] Device lighting already matches backup {target} (0 writes).")
            if remove_backup and not dry_run:
                print(f"Removed backup file {target}.")
            return 0

        if dry_run:
            print(
                f"[DRY-RUN] Would restore lighting ({diff.changed_bytes} byte(s) differ) <- {target}"
            )
            for detail in diff.details:
                print(f"  {detail}")
            return 0

        if wrote:
            print(
                f"[RESTORED] Original lighting restored and verified "
                f"({diff.changed_bytes} byte(s) changed) <- {target}"
            )
            for detail in diff.details:
                print(f"  {detail}")
            if remove_backup:
                print(f"Removed backup file {target}.")
            else:
                print(f"Kept backup file {target}.")
        return 0

    raise ValueError(f"Unknown probe subcommand '{action}'")


__all__ = [
    "DEFAULT_BACKUP_PATH",
    "PROBE_GROUPS",
    "PROBE_PALETTE",
    "ProbeBatch",
    "ProbeEntry",
    "ProbeLightResult",
    "build_probe_batches",
    "build_probe_lighting_table",
    "cmd_probe",
    "format_batch_legend",
    "format_coverage_report",
    "probe_needs_device",
    "register_subcommand",
    "restore_probe_lighting",
    "run_probe_light",
    "save_original_lighting",
]
