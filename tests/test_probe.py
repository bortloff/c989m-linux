"""Unit tests for c989m.probe (offline using MemoryDevice and ./backups/*.bin)."""

from __future__ import annotations

import argparse
import contextlib
import io
import math
import os
import pathlib
import signal
import tempfile
import unittest
from unittest import mock

from c989m.keymap import KEYMAP_SLOTS_INFO, LED_SLOTS, LED_SLOTS_INFO, MATRIX_COLS, resolve_led_slot
from c989m.probe import (
    DEFAULT_BACKUP_PATH,
    PROBE_GROUPS,
    PROBE_PALETTE,
    ProbeBatch,
    build_probe_batches,
    build_probe_lighting_table,
    cmd_probe,
    format_batch_legend,
    format_coverage_report,
    probe_needs_device,
    register_subcommand,
    restore_probe_lighting,
    run_probe_light,
    save_original_lighting,
)
from c989m.protocol import MemoryDevice, TABLES
from c989m.restore import validate_table_payload

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUPS_DIR = REPO_ROOT / "backups"
LIGHTING_READ_OP = TABLES["lighting"].read_op
LIGHTING_WRITE_OP = TABLES["lighting"].write_op


class CorruptLightingReadbackDevice(MemoryDevice):
    """MemoryDevice variant that corrupts a byte on lighting readback after a write."""

    def __init__(self, *args, **kwargs) -> None:
        super().__init__(*args, **kwargs)
        self._written = False

    def write_table(self, write_op: int, payload: bytes) -> None:
        super().write_table(write_op, payload)
        if write_op == LIGHTING_WRITE_OP:
            self._written = True

    def read_table(self, read_op: int) -> bytearray:
        data = super().read_table(read_op)
        if read_op == LIGHTING_READ_OP and self._written:
            data[512 + 39 * 4 + 1] ^= 0xFF
        return data


def _build_test_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(prog="c989mctl")
    sub = ap.add_subparsers(dest="cmd", required=True)
    register_subcommand(sub)
    return ap


def _run_probe_cli(
    argv: list[str], dev: MemoryDevice | None = None
) -> tuple[int, str, argparse.Namespace]:
    parser = _build_test_parser()
    args = parser.parse_args(argv)
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = cmd_probe(dev, args)
    return rc, buf.getvalue(), args


class TestProbePaletteAndGroups(unittest.TestCase):
    def test_palette_has_six_distinct_colors(self) -> None:
        self.assertEqual(
            PROBE_PALETTE,
            [
                ("RED", "#ff0000"),
                ("GREEN", "#00ff00"),
                ("BLUE", "#0044ff"),
                ("YELLOW", "#ffff00"),
                ("CYAN", "#00ffff"),
                ("MAGENTA", "#ff00ff"),
            ],
        )
        names = [n for n, _ in PROBE_PALETTE]
        hexes = [h for _, h in PROBE_PALETTE]
        self.assertEqual(len(set(names)), 6)
        self.assertEqual(len(set(hexes)), 6)

    def test_curated_groups_exist_and_resolve(self) -> None:
        expected_groups = {
            "uncertain",
            "macros",
            "nav",
            "numpad",
            "bottom",
            "row0",
            "row1",
            "row2",
            "row3",
            "row4",
            "row5",
            "row6",
            "inferred",
            "all",
        }
        self.assertTrue(expected_groups.issubset(PROBE_GROUPS.keys()))
        self.assertEqual(PROBE_GROUPS["uncertain"], [])
        self.assertEqual(PROBE_GROUPS["inferred"], [])

        for group_name, keys in PROBE_GROUPS.items():
            if group_name not in ("uncertain", "inferred"):
                self.assertGreater(len(keys), 0, f"Group '{group_name}' should not be empty")
            for spec in keys:
                slot = resolve_led_slot(spec)
                self.assertTrue(0 <= slot < LED_SLOTS)

    def test_row_inferred_and_all_groups_match_keymap(self) -> None:
        for row in range(7):
            slots = [resolve_led_slot(k) for k in PROBE_GROUPS[f"row{row}"]]
            expected = sorted(
                s for s in LED_SLOTS_INFO if s // MATRIX_COLS == row
            )
            self.assertEqual(slots, expected)

        inferred_slots = [resolve_led_slot(k) for k in PROBE_GROUPS["inferred"]]
        expected_inferred = sorted(
            s for s, info in LED_SLOTS_INFO.items() if info.status == "inferred"
        )
        self.assertEqual(inferred_slots, expected_inferred)

        all_slots = [resolve_led_slot(k) for k in PROBE_GROUPS["all"]]
        self.assertEqual(all_slots, sorted(LED_SLOTS_INFO.keys()))


class TestBuildProbeBatches(unittest.TestCase):
    def test_default_uncertain_and_inferred_groups_are_empty_when_all_verified(self) -> None:
        self.assertEqual(build_probe_batches(), [])
        self.assertEqual(build_probe_batches(group="uncertain"), [])
        self.assertEqual(build_probe_batches(group="inferred"), [])

    def test_multibatch_chunking_numpad(self) -> None:
        batches = build_probe_batches(group="numpad")
        self.assertEqual(len(batches), math.ceil(17 / 6))
        self.assertEqual([len(b.entries) for b in batches], [6, 6, 5])
        for idx, b in enumerate(batches, start=1):
            self.assertEqual(b.index, idx)
            self.assertEqual(b.total_batches, 3)
            self.assertEqual(
                [(e.color_name, e.color_hex) for e in b.entries],
                PROBE_PALETTE[: len(b.entries)],
            )

    def test_explicit_slots_deduplicate_preserving_order_and_handle_unmapped(self) -> None:
        batches = build_probe_batches(
            slots=["RSPACE", "right-space", "slot109", "fn", "W", "slot0", "0", "slot0"]
        )
        self.assertEqual(len(batches), 1)
        b = batches[0]
        # RSPACE=109, RFN=96, W=39, slot0=0, "0"=29
        self.assertEqual([e.slot for e in b.entries], [109, 96, 39, 0, 29])
        self.assertEqual([e.label for e in b.entries], ["RSPACE", "RFN", "W", "slot0", "0"])
        self.assertEqual(b.entries[3].status, "unmapped")
        self.assertEqual((b.entries[3].row, b.entries[3].col), (0, 0))
        self.assertEqual(b.entries[2].status, "verified")

    def test_only_inferred_filters_verified_and_unmapped(self) -> None:
        # Row 2 is 100% LED-verified -> only_inferred returns empty list
        row2_all = build_probe_batches(group="row2", only_inferred=False)
        row2_inf = build_probe_batches(group="row2", only_inferred=True)
        self.assertTrue(len(row2_all) > 0)
        self.assertEqual(row2_inf, [])

        # Row 5 (including LEFT = 99) is now 100% LED-verified -> only_inferred returns empty list
        row5_all = build_probe_batches(group="row5", only_inferred=False)
        row5_inf = build_probe_batches(group="row5", only_inferred=True)
        all_labels = [e.label for b in row5_all for e in b.entries]
        self.assertIn("LEFT", all_labels)
        self.assertEqual(row5_inf, [])

        # Only verified slots -> empty batch list
        self.assertEqual(build_probe_batches(slots=["W", "A", "S", "D"], only_inferred=True), [])

    def test_batch_size_limits_and_invalid_inputs(self) -> None:
        batches = build_probe_batches(group="macros", batch_size=2)
        self.assertEqual(len(batches), 4)
        self.assertEqual([len(b.entries) for b in batches], [2, 2, 2, 2])

        batches_one = build_probe_batches(slots=["NUMLOCK", "LEFT"], batch_size=1)
        self.assertEqual(len(batches_one), 2)
        self.assertTrue(all(b.entries[0].color_name == "RED" for b in batches_one))

        for bad_size in (0, -1, 7, True):
            with self.assertRaises(ValueError):
                build_probe_batches(group="uncertain", batch_size=bad_size)  # type: ignore[arg-type]

        with self.assertRaises(ValueError):
            build_probe_batches(group="nonexistent")

        with self.assertRaises(ValueError):
            build_probe_batches(group="uncertain", slots=["NUMLOCK"])

        with self.assertRaises(ValueError):
            build_probe_batches(slots=[])

    def test_format_batch_legend(self) -> None:
        batch = build_probe_batches(slots=["LEFT"])[0]
        legend = format_batch_legend(batch)
        self.assertIn("Batch 1/1 (1 key(s)):", legend)
        self.assertIn("Color", legend)
        self.assertIn("Expected Key", legend)
        self.assertIn("RED", legend)
        self.assertIn("#ff0000", legend)
        self.assertIn("LEFT", legend)
        self.assertIn("r5,c9", legend)
        self.assertIn("verified", legend)


class TestBuildProbeLightingTable(unittest.TestCase):
    def setUp(self) -> None:
        self.orig = (BACKUPS_DIR / TABLES["lighting"].filename).read_bytes()

    def test_builds_valid_user_mode_payload_preserving_presets(self) -> None:
        batch = build_probe_batches(
            slots=["NUMLOCK", "KP_ASTERISK", "KP_7", "LEFT", "DOWN", "KP_MINUS"]
        )[0]
        payload = build_probe_lighting_table(self.orig, batch, brightness=4)

        val = validate_table_payload("lighting", payload)
        self.assertTrue(val.valid, f"Validation errors: {val.errors}")
        self.assertEqual(val.errors, [])
        self.assertEqual(val.warnings, [])

        # Built-in mode presets 0..18 (bytes 0..303) untouched
        self.assertEqual(payload[0:304], self.orig[0:304])
        # Padding chunks 5..7 (bytes 320..511) and chunk 17 tail (1104..1152) untouched
        self.assertEqual(payload[320:512], self.orig[320:512])
        self.assertEqual(payload[1104:1152], b"\x00" * 48)

        # User mode preset 19 (304:320) & active record (1088:1104) match and are active User 0x80
        self.assertEqual(payload[304:320], payload[1088:1104])
        rec = payload[1088:1104]
        self.assertEqual(rec[0], 0x80)
        self.assertEqual(rec[9], 4)
        self.assertEqual(rec[14:16], b"\xaa\x55")
        # Non-brightness fields of preset 19 preserved
        self.assertEqual(rec[1:9], self.orig[305:313])
        self.assertEqual(rec[10:14], self.orig[314:318])

        # With default brightness=5, preset 19 is byte-identical to original backup
        payload_b5 = build_probe_lighting_table(self.orig, batch, brightness=5)
        self.assertEqual(payload_b5[0:320], self.orig[0:320])

        # Verify ONLY the 6 batch slots are lit, with exact RGB & 0x80 prefix
        expected_rgb = {
            32: b"\x80\xff\x00\x00",   # NUMLOCK RED
            34: b"\x80\x00\xff\x00",   # KP_ASTERISK GREEN
            50: b"\x80\x00\x44\xff",   # KP_7 BLUE
            99: b"\x80\xff\xff\x00",   # LEFT YELLOW
            100: b"\x80\x00\xff\xff",  # DOWN CYAN
            122: b"\x80\xff\x00\xff",  # KP_MINUS MAGENTA
        }
        for slot in range(LED_SLOTS):
            cell = payload[512 + slot * 4 : 512 + slot * 4 + 4]
            self.assertEqual(cell, expected_rgb.get(slot, b"\x80\x00\x00\x00"))

        # Previously lit WASD in baseline backup must be cleared to off
        for wasd_slot in (39, 56, 57, 58):
            self.assertEqual(
                payload[512 + wasd_slot * 4 : 512 + wasd_slot * 4 + 4],
                b"\x80\x00\x00\x00",
            )

    def test_rejects_invalid_brightness_empty_batch_and_corrupt_original(self) -> None:
        batch = build_probe_batches(slots=["LEFT"])[0]
        for bad_bri in (0, -1, 7, True):
            with self.assertRaises(ValueError):
                build_probe_lighting_table(self.orig, batch, brightness=bad_bri)  # type: ignore[arg-type]

        empty_batch = ProbeBatch(index=1, total_batches=1, entries=[])
        with self.assertRaises(ValueError):
            build_probe_lighting_table(self.orig, empty_batch)

        corrupt = bytearray(self.orig)
        corrupt[320] = 0xFF  # illegal non-zero padding
        with self.assertRaises(ValueError):
            build_probe_lighting_table(bytes(corrupt), batch)


class TestSaveOriginalLighting(unittest.TestCase):
    def setUp(self) -> None:
        self.orig = (BACKUPS_DIR / TABLES["lighting"].filename).read_bytes()

    def test_save_preserves_existing_valid_backup_unless_overwrite(self) -> None:
        batch = build_probe_batches(slots=["LEFT"])[0]
        probe_bytes = build_probe_lighting_table(self.orig, batch)

        with tempfile.TemporaryDirectory() as tmp:
            backup_path = pathlib.Path(tmp) / "nested" / "probe-restore-0x12.bin"

            saved_path, wrote_new = save_original_lighting(self.orig, backup_path)
            self.assertEqual(saved_path, backup_path)
            self.assertTrue(wrote_new)
            self.assertEqual(backup_path.read_bytes(), self.orig)

            # Second save without overwrite preserves original bytes
            saved_path2, wrote_new2 = save_original_lighting(probe_bytes, backup_path)
            self.assertEqual(saved_path2, backup_path)
            self.assertFalse(wrote_new2)
            self.assertEqual(backup_path.read_bytes(), self.orig)

            # With overwrite=True it replaces the backup
            saved_path3, wrote_new3 = save_original_lighting(
                probe_bytes, backup_path, overwrite=True
            )
            self.assertEqual(saved_path3, backup_path)
            self.assertTrue(wrote_new3)
            self.assertEqual(backup_path.read_bytes(), probe_bytes)

    def test_save_replaces_corrupt_existing_file_and_rejects_invalid_input(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            backup_path = pathlib.Path(tmp) / "probe-restore-0x12.bin"
            backup_path.write_bytes(b"corrupt-short-data")

            _, wrote_new = save_original_lighting(self.orig, backup_path)
            self.assertTrue(wrote_new)
            self.assertEqual(backup_path.read_bytes(), self.orig)

            bad_path = pathlib.Path(tmp) / "never-created.bin"
            with self.assertRaises(ValueError):
                save_original_lighting(b"\x00" * 100, bad_path)
            self.assertFalse(bad_path.exists())

            with self.assertRaises(IsADirectoryError):
                save_original_lighting(self.orig, pathlib.Path(tmp))


class TestRunProbeLightAndRestore(unittest.TestCase):
    def setUp(self) -> None:
        self.dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        self.orig = bytes(self.dev.read_table(LIGHTING_READ_OP))
        self.dev.reads.clear()
        self.dev.writes.clear()

    def test_dry_run_performs_zero_writes_and_no_backup_file(self) -> None:
        batch = build_probe_batches(group="numpad")[0]
        with tempfile.TemporaryDirectory() as tmp:
            backup_path = pathlib.Path(tmp) / "backup.bin"
            res = run_probe_light(
                self.dev,
                batch,
                backup_path=backup_path,
                dry_run=True,
                restore_after=True,
            )
            self.assertTrue(res.dry_run)
            self.assertFalse(res.probe_written)
            self.assertFalse(res.restored)
            self.assertFalse(res.backup_written)
            self.assertEqual(len(self.dev.writes), 0)
            self.assertFalse(backup_path.exists())
            self.assertTrue(validate_table_payload("lighting", res.probe_payload).valid)

    def test_restore_after_writes_probe_then_restores_original(self) -> None:
        batch = build_probe_batches(group="numpad")[0]
        seen_during_wait: list[bytes] = []

        def fake_wait() -> None:
            seen_during_wait.append(bytes(self.dev.read_table(LIGHTING_READ_OP)))

        with tempfile.TemporaryDirectory() as tmp:
            backup_path = pathlib.Path(tmp) / "backup.bin"
            res = run_probe_light(
                self.dev,
                batch,
                backup_path=backup_path,
                brightness=6,
                restore_after=True,
                wait_fn=fake_wait,
            )
            self.assertTrue(res.probe_written)
            self.assertTrue(res.restored)
            self.assertTrue(res.backup_written)
            self.assertFalse(res.backup_preserved)
            self.assertEqual([op for op, _ in self.dev.writes], [LIGHTING_WRITE_OP, LIGHTING_WRITE_OP])
            self.assertEqual(seen_during_wait[0], res.probe_payload)
            self.assertEqual(bytes(self.dev.read_table(LIGHTING_READ_OP)), self.orig)
            self.assertEqual(backup_path.read_bytes(), self.orig)

    def test_restore_after_restores_even_on_keyboard_interrupt(self) -> None:
        batch = build_probe_batches(group="numpad")[0]

        def interrupt_wait() -> None:
            # Confirm probe is lit before interrupt
            self.assertNotEqual(bytes(self.dev.read_table(LIGHTING_READ_OP)), self.orig)
            raise KeyboardInterrupt()

        with tempfile.TemporaryDirectory() as tmp:
            backup_path = pathlib.Path(tmp) / "backup.bin"
            with self.assertRaises(KeyboardInterrupt):
                run_probe_light(
                    self.dev,
                    batch,
                    backup_path=backup_path,
                    restore_after=True,
                    wait_fn=interrupt_wait,
                )
            # Both probe write and finally-block restore write occurred!
            self.assertEqual([op for op, _ in self.dev.writes], [LIGHTING_WRITE_OP, LIGHTING_WRITE_OP])
            self.assertEqual(bytes(self.dev.read_table(LIGHTING_READ_OP)), self.orig)
            self.assertEqual(backup_path.read_bytes(), self.orig)

    def test_restore_after_with_hold_seconds_uses_sleep(self) -> None:
        batch = build_probe_batches(group="numpad")[0]
        with tempfile.TemporaryDirectory() as tmp:
            backup_path = pathlib.Path(tmp) / "backup.bin"
            with mock.patch("c989m.probe.time.sleep") as mock_sleep:
                res = run_probe_light(
                    self.dev,
                    batch,
                    backup_path=backup_path,
                    restore_after=True,
                    hold_seconds=2.5,
                )
            mock_sleep.assert_called_once_with(2.5)
            self.assertTrue(res.restored)
            self.assertEqual(bytes(self.dev.read_table(LIGHTING_READ_OP)), self.orig)

    def test_no_restore_preserves_original_backup_across_multiple_probes_then_restores(self) -> None:
        batch1 = build_probe_batches(group="numpad")[0]
        batch2 = build_probe_batches(group="macros")[0]

        with tempfile.TemporaryDirectory() as tmp:
            backup_path = pathlib.Path(tmp) / "backup.bin"

            # First --no-restore probe writes original backup & leaves batch1 lit
            res1 = run_probe_light(
                self.dev,
                batch1,
                backup_path=backup_path,
                restore_after=False,
            )
            self.assertTrue(res1.probe_written)
            self.assertFalse(res1.restored)
            self.assertTrue(res1.backup_written)
            self.assertFalse(res1.backup_preserved)
            self.assertEqual(len(self.dev.writes), 1)
            self.assertEqual(bytes(self.dev.read_table(LIGHTING_READ_OP)), res1.probe_payload)
            self.assertEqual(backup_path.read_bytes(), self.orig)

            # Second --no-restore probe MUST preserve original backup (NOT overwrite with batch1!)
            res2 = run_probe_light(
                self.dev,
                batch2,
                backup_path=backup_path,
                restore_after=False,
            )
            self.assertTrue(res2.probe_written)
            self.assertFalse(res2.restored)
            self.assertFalse(res2.backup_written)
            self.assertTrue(res2.backup_preserved)
            self.assertEqual(len(self.dev.writes), 2)
            self.assertEqual(bytes(self.dev.read_table(LIGHTING_READ_OP)), res2.probe_payload)
            self.assertEqual(backup_path.read_bytes(), self.orig)

            # Dry-run restore does 0 writes and keeps backup
            self.dev.writes.clear()
            wrote_dry = restore_probe_lighting(
                self.dev, backup_path, dry_run=True, remove_backup=True
            )
            self.assertFalse(wrote_dry)
            self.assertEqual(len(self.dev.writes), 0)
            self.assertTrue(backup_path.exists())

            # Real restore writes original bytes and verifies readback
            wrote = restore_probe_lighting(
                self.dev, backup_path, dry_run=False, remove_backup=False
            )
            self.assertTrue(wrote)
            self.assertEqual([op for op, _ in self.dev.writes], [LIGHTING_WRITE_OP])
            self.assertEqual(bytes(self.dev.read_table(LIGHTING_READ_OP)), self.orig)
            self.assertTrue(backup_path.exists())

            # Second restore when already identical skips write and removes backup when requested
            self.dev.writes.clear()
            wrote_again = restore_probe_lighting(
                self.dev, backup_path, dry_run=False, remove_backup=True
            )
            self.assertFalse(wrote_again)
            self.assertEqual(len(self.dev.writes), 0)
            self.assertFalse(backup_path.exists())

    def test_restore_rejects_missing_corrupt_backup_and_readback_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            missing = pathlib.Path(tmp) / "missing.bin"
            with self.assertRaises(FileNotFoundError):
                restore_probe_lighting(self.dev, missing)

            corrupt = pathlib.Path(tmp) / "corrupt.bin"
            bad = bytearray(self.orig)
            bad[14:16] = b"\x00\x00"  # break aa 55 tail
            corrupt.write_bytes(bytes(bad))
            with self.assertRaises(ValueError):
                restore_probe_lighting(self.dev, corrupt)
            self.assertEqual(len(self.dev.writes), 0)

            # Readback mismatch raises RuntimeError and keeps backup file intact
            bad_dev = CorruptLightingReadbackDevice.from_backup_dir(BACKUPS_DIR)
            batch = build_probe_batches(group="numpad")[0]
            backup_path = pathlib.Path(tmp) / "orig.bin"
            run_probe_light(bad_dev, batch, backup_path=backup_path, restore_after=False)
            with self.assertRaises(RuntimeError):
                restore_probe_lighting(bad_dev, backup_path, remove_backup=True)
            self.assertTrue(backup_path.exists())


class TestCoverageReport(unittest.TestCase):
    def test_coverage_report_contains_counts_and_groups(self) -> None:
        report = format_coverage_report()
        km_ver = sum(1 for i in KEYMAP_SLOTS_INFO.values() if i.status == "verified")
        km_inf = len(KEYMAP_SLOTS_INFO) - km_ver
        led_ver = sum(1 for i in LED_SLOTS_INFO.values() if i.status == "verified")
        led_inf = len(LED_SLOTS_INFO) - led_ver

        self.assertIn(f"verified: {km_ver}, inferred: {km_inf}", report)
        self.assertIn("verified: 114, inferred: 0", report)
        self.assertIn("All 114/114 mapped LED slots are hardware-verified", report)
        for group_name in ("uncertain", "macros", "nav", "numpad", "bottom", "row0", "row6", "inferred", "all"):
            self.assertIn(group_name, report)


class TestProbeCLI(unittest.TestCase):
    def test_probe_needs_device(self) -> None:
        parser = _build_test_parser()
        self.assertFalse(probe_needs_device(parser.parse_args(["probe", "report"])))
        self.assertFalse(probe_needs_device(parser.parse_args(["probe", "plan"])))
        self.assertTrue(probe_needs_device(parser.parse_args(["probe", "light"])))
        self.assertTrue(probe_needs_device(parser.parse_args(["probe", "restore"])))

    def test_cli_report_and_plan_offline(self) -> None:
        rc, out, _ = _run_probe_cli(["probe", "report"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("Matrix Verification Coverage", out)
        self.assertIn("uncertain", out)

        rc, out, _ = _run_probe_cli(["probe", "plan", "--group", "uncertain"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("All 114/114 mapped LED slots are hardware-verified", out)

        rc, out, _ = _run_probe_cli(["probe", "plan", "--group", "numpad"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("3 batch(es)", out)
        self.assertIn("NUMLOCK", out)
        self.assertIn("RED", out)

        rc, out, _ = _run_probe_cli(
            ["probe", "plan", "--slots", "W", "A", "--only-inferred"], dev=None
        )
        self.assertEqual(rc, 0)
        self.assertIn("No matching LED slots", out)

    def test_cli_light_and_restore_lifecycle(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        orig = bytes(dev.read_table(LIGHTING_READ_OP))
        dev.writes.clear()

        with tempfile.TemporaryDirectory() as tmp:
            backup_file = str(pathlib.Path(tmp) / "probe-0x12.bin")

            # Empty uncertain group exits 0 cleanly without flashing
            rc, out, _ = _run_probe_cli(
                ["probe", "light", "--group", "uncertain", "--backup-file", backup_file],
                dev=dev,
            )
            self.assertEqual(rc, 0)
            self.assertIn("All 114/114 mapped LED slots are hardware-verified", out)
            self.assertEqual(len(dev.writes), 0)

            # Dry run
            rc, out, _ = _run_probe_cli(
                ["probe", "light", "--group", "numpad", "--dry-run", "--backup-file", backup_file],
                dev=dev,
            )
            self.assertEqual(rc, 0)
            self.assertIn("[DRY-RUN]", out)
            self.assertEqual(len(dev.writes), 0)
            self.assertFalse(pathlib.Path(backup_file).exists())

            # --no-restore first probe
            rc, out, _ = _run_probe_cli(
                [
                    "probe",
                    "light",
                    "--group",
                    "numpad",
                    "--no-restore",
                    "--backup-file",
                    backup_file,
                ],
                dev=dev,
            )
            self.assertEqual(rc, 0)
            self.assertIn("c989mctl probe restore --backup-file", out)
            self.assertEqual(len(dev.writes), 1)
            self.assertEqual(pathlib.Path(backup_file).read_bytes(), orig)

            # --no-restore second probe warns that original backup is preserved
            rc, out, _ = _run_probe_cli(
                [
                    "probe",
                    "light",
                    "--group",
                    "macros",
                    "--batch",
                    "2",
                    "--no-restore",
                    "--backup-file",
                    backup_file,
                ],
                dev=dev,
            )
            self.assertEqual(rc, 0)
            self.assertIn("Preserved existing original lighting backup", out)
            self.assertEqual(pathlib.Path(backup_file).read_bytes(), orig)

            # Default backup path command hint check (using patched DEFAULT_BACKUP_PATH)
            dev_def = MemoryDevice.from_backup_dir(BACKUPS_DIR)
            default_tmp = str(pathlib.Path(tmp) / "default-0x12.bin")
            with mock.patch("c989m.probe.DEFAULT_BACKUP_PATH", default_tmp):
                rc_def, out_def, _ = _run_probe_cli(
                    ["probe", "light", "--group", "numpad", "--no-restore", "--backup-file", default_tmp],
                    dev=dev_def,
                )
            self.assertEqual(rc_def, 0)
            self.assertIn("  c989mctl probe restore\n", out_def + "\n")

            # Restore --dry-run
            dev.writes.clear()
            rc, out, _ = _run_probe_cli(
                ["probe", "restore", "--dry-run", "--backup-file", backup_file],
                dev=dev,
            )
            self.assertEqual(rc, 0)
            self.assertIn("[DRY-RUN]", out)
            self.assertEqual(len(dev.writes), 0)
            self.assertTrue(pathlib.Path(backup_file).exists())

            # Restore --keep-backup
            rc, out, _ = _run_probe_cli(
                ["probe", "restore", "--keep-backup", "--backup-file", backup_file],
                dev=dev,
            )
            self.assertEqual(rc, 0)
            self.assertIn("[RESTORED]", out)
            self.assertIn("Kept backup file", out)
            self.assertEqual(bytes(dev.read_table(LIGHTING_READ_OP)), orig)
            self.assertTrue(pathlib.Path(backup_file).exists())

            # Restore again without --keep-backup -> skips write and cleans up backup
            dev.writes.clear()
            rc, out, _ = _run_probe_cli(
                ["probe", "restore", "--backup-file", backup_file],
                dev=dev,
            )
            self.assertEqual(rc, 0)
            self.assertIn("[SKIP]", out)
            self.assertEqual(len(dev.writes), 0)
            self.assertFalse(pathlib.Path(backup_file).exists())

            # Interactive Ctrl-C during probe light restores original & exits 130
            with mock.patch("builtins.input", side_effect=KeyboardInterrupt):
                rc, out, _ = _run_probe_cli(
                    ["probe", "light", "--group", "numpad", "--backup-file", backup_file],
                    dev=dev,
                )
            self.assertEqual(rc, 130)
            self.assertIn("Interrupted", out)
            self.assertEqual(bytes(dev.read_table(LIGHTING_READ_OP)), orig)

    def test_cli_error_cases(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        with self.assertRaises(RuntimeError):
            _run_probe_cli(["probe", "light"], dev=None)
        with self.assertRaises(RuntimeError):
            _run_probe_cli(["probe", "restore"], dev=None)
        with self.assertRaises(ValueError):
            _run_probe_cli(["probe", "light", "--group", "macros", "--batch", "3"], dev=dev)
        self.assertEqual(DEFAULT_BACKUP_PATH, "~/.cache/c989m/probe-restore-0x12.bin")

    def test_run_probe_light_rejects_non_finite_and_negative_hold_seconds_before_io(self) -> None:
        batch = build_probe_batches(group="numpad")[0]
        for bad_hold in (float("nan"), float("inf"), float("-inf"), -1.0, True):
            with self.subTest(bad_hold=bad_hold):
                dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
                with tempfile.TemporaryDirectory() as tmp:
                    bak = pathlib.Path(tmp) / "backup.bin"
                    with self.assertRaises(ValueError):
                        run_probe_light(
                            dev,
                            batch,
                            backup_path=bak,
                            hold_seconds=bad_hold,  # type: ignore[arg-type]
                        )
                    self.assertEqual(dev.reads, [])
                    self.assertEqual(dev.writes, [])
                    self.assertFalse(bak.exists())

    def test_save_original_lighting_fsyncs_atomically(self) -> None:
        orig = (BACKUPS_DIR / TABLES["lighting"].filename).read_bytes()
        with tempfile.TemporaryDirectory() as tmp:
            bak = pathlib.Path(tmp) / "probe-atomic.bin"
            with mock.patch("c989m.protocol.os.fsync", wraps=os.fsync) as m_fsync:
                saved, wrote_new = save_original_lighting(orig, bak)
            self.assertEqual(saved, bak)
            self.assertTrue(wrote_new)
            m_fsync.assert_called_once()
            self.assertEqual(bak.read_bytes(), orig)

    def test_probe_light_defers_sigint_during_restore_and_reports_incomplete_restore(self) -> None:
        # 1) SIGINT handler is deferred during restore write and restored afterward
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        orig = bytes(dev.read_table(LIGHTING_READ_OP))
        dev.writes.clear()
        orig_handler = signal.getsignal(signal.SIGINT)
        seen_restore_handler = []

        orig_write = dev.write_table

        def _spy_write(op: int, payload: bytes) -> None:
            if len(dev.writes) == 1:  # second write is the restore write
                seen_restore_handler.append(signal.getsignal(signal.SIGINT))
            orig_write(op, payload)

        dev.write_table = _spy_write  # type: ignore[method-assign]
        with tempfile.TemporaryDirectory() as tmp:
            bak = str(pathlib.Path(tmp) / "probe-0x12.bin")
            with mock.patch("builtins.input", side_effect=KeyboardInterrupt):
                rc, out, _ = _run_probe_cli(
                    ["probe", "light", "--group", "numpad", "--backup-file", bak],
                    dev=dev,
                )
        self.assertEqual(rc, 130)
        self.assertIn("Interrupted — original lighting restored.", out)
        self.assertEqual(len(seen_restore_handler), 1)
        self.assertIsNot(seen_restore_handler[0], orig_handler)
        self.assertIs(signal.getsignal(signal.SIGINT), orig_handler)
        self.assertEqual(bytes(dev.read_table(LIGHTING_READ_OP)), orig)

        # 2) If restore itself is interrupted (or never runs), CLI must NOT claim restored
        class InterruptOnRestoreDevice(MemoryDevice):
            def write_table(self, write_op: int, payload: bytes) -> None:
                if len(self.writes) >= 1:
                    raise KeyboardInterrupt()
                super().write_table(write_op, payload)

        bad_dev = InterruptOnRestoreDevice.from_backup_dir(BACKUPS_DIR)
        with tempfile.TemporaryDirectory() as tmp:
            bak = str(pathlib.Path(tmp) / "probe-incomplete.bin")
            with mock.patch("builtins.input", side_effect=KeyboardInterrupt):
                rc2, out2, _ = _run_probe_cli(
                    ["probe", "light", "--group", "numpad", "--backup-file", bak],
                    dev=bad_dev,
                )
        self.assertEqual(rc2, 130)
        self.assertNotIn("original lighting restored", out2)
        self.assertIn("did NOT complete", out2)
        self.assertIn(bak, out2)
        self.assertIs(signal.getsignal(signal.SIGINT), orig_handler)


if __name__ == "__main__":
    unittest.main()
