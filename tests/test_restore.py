"""Unit tests for c989m.restore (offline using MemoryDevice and ./backups/*.bin)."""

from __future__ import annotations

import argparse
import contextlib
import io
import pathlib
import shutil
import tempfile
import unittest

from c989m.protocol import MemoryDevice, TABLES, checksum16
from c989m.restore import (
    CANONICAL_TABLES,
    cmd_restore,
    diff_table_bytes,
    discover_backup_files,
    register_subcommand,
    restore_backups,
    validate_table_payload,
)

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUPS_DIR = REPO_ROOT / "backups"


class CorruptReadbackDevice(MemoryDevice):
    """MemoryDevice variant that flips one byte on readback after a write."""

    def __init__(self, *args, corrupt_read_op: int | None = None, **kwargs) -> None:
        super().__init__(*args, **kwargs)
        self._corrupt_read_op = corrupt_read_op
        self._written_ops: set[int] = set()

    def write_table(self, write_op: int, payload: bytes) -> None:
        super().write_table(write_op, payload)
        self._written_ops.add(write_op)

    def read_table(self, read_op: int) -> bytearray:
        data = super().read_table(read_op)
        if self._corrupt_read_op == read_op and self._written_ops:
            data[0] ^= 0x01
        return data


class TestRealBackupValidation(unittest.TestCase):
    def test_all_real_backups_pass_validation(self) -> None:
        for name in CANONICAL_TABLES:
            spec = TABLES[name]
            path = BACKUPS_DIR / spec.filename
            self.assertTrue(path.is_file(), f"Expected backup file missing: {path}")
            raw = path.read_bytes()
            res = validate_table_payload(name, raw)
            self.assertEqual(res.table, name)
            self.assertTrue(res.valid, f"{name} failed validation: {res.errors}")
            self.assertEqual(res.errors, [])
            self.assertEqual(res.warnings, [])
            self.assertEqual(res.checksum, checksum16(raw))


class TestValidationGuardrails(unittest.TestCase):
    def _load(self, name: str) -> bytearray:
        return bytearray((BACKUPS_DIR / TABLES[name].filename).read_bytes())

    def test_unknown_table_rejected(self) -> None:
        res = validate_table_payload("nonexistent", b"\x00" * 64)
        self.assertFalse(res.valid)
        self.assertTrue(any("Unknown table" in e for e in res.errors))

    def test_size_mismatch_rejected_for_all_tables(self) -> None:
        for name in CANONICAL_TABLES:
            raw = self._load(name)
            short_res = validate_table_payload(name, raw[:-1])
            long_res = validate_table_payload(name, raw + b"\x00")
            self.assertFalse(short_res.valid, f"{name} short payload should fail")
            self.assertFalse(long_res.valid, f"{name} long payload should fail")

    def test_bad_tail_rejected(self) -> None:
        for name, tail_off in (("top", 638), ("fn", 638), ("settings", 62), ("wheel", 62)):
            buf = self._load(name)
            buf[tail_off : tail_off + 2] = b"\x00\x00"
            res = validate_table_payload(name, buf)
            self.assertFalse(res.valid, f"{name} with bad tail must fail")
            self.assertTrue(any("tail magic" in e.lower() for e in res.errors))

    def test_keymap_known_and_unrecognized_slot_encodings(self) -> None:
        buf = self._load("top")
        # Known valid encodings: mouse, key, consumer, host trigger, blank
        buf[0:4] = b"\x01\x01\x08\x00"  # mouse back
        buf[4:8] = b"\x02\x01\x04\x00"  # ctrl+a
        buf[8:12] = b"\x03\xcd\x00\x00"  # consumer play/pause
        buf[12:16] = b"\x05\x02\x01\x00"  # host trigger
        buf[16:20] = b"\x05\x03\x00\x00"  # blank
        res_clean = validate_table_payload("top", buf)
        self.assertTrue(res_clean.valid)
        self.assertEqual(res_clean.warnings, [])

        # Unrecognized vendor slot encodings produce warnings, not hard errors
        buf[20:24] = b"\x09\x12\x34\x00"  # unknown vendor tag
        buf[24:28] = b"\x00\x01\x00\x00"  # non-zero under tag 0x00
        buf[28:32] = b"\x01\x02\x01\x00"  # mouse byte1 != 0x01
        buf[32:36] = b"\x02\x00\x04\x01"  # key byte3 != 0x00
        buf[36:40] = b"\x03\xcd\x00\x01"  # consumer byte3 != 0x00
        buf[40:44] = b"\x05\x04\x00\x00"  # host/blank byte1 not in (2, 3)
        res_warn = validate_table_payload("top", buf)
        self.assertTrue(res_warn.valid)
        self.assertEqual(res_warn.errors, [])
        self.assertEqual(len(res_warn.warnings), 6)

    def test_wheel_func_out_of_range_rejected(self) -> None:
        for slot in range(4):
            buf = self._load("wheel")
            buf[slot * 4] = 6
            res = validate_table_payload("wheel", buf)
            self.assertFalse(res.valid)
            self.assertTrue(any(f"slot {slot + 1}" in e for e in res.errors))

        # Values 0..5 are all valid
        buf = self._load("wheel")
        buf[0], buf[4], buf[8], buf[12] = 0, 4, 5, 3
        self.assertTrue(validate_table_payload("wheel", buf).valid)

    def test_lighting_mode_record_guardrails(self) -> None:
        # Bad mode_id in preset 0 (expected 0x01)
        buf = self._load("lighting")
        buf[0] = 0x02
        self.assertFalse(validate_table_payload("lighting", buf).valid)

        # Bad mode_id in preset 19 (expected 0x80)
        buf = self._load("lighting")
        buf[19 * 16] = 0x14
        self.assertFalse(validate_table_payload("lighting", buf).valid)

        # Bad rainbow flag
        buf = self._load("lighting")
        buf[8] = 2
        self.assertFalse(validate_table_payload("lighting", buf).valid)

        # Bad brightness (> 6)
        buf = self._load("lighting")
        buf[9] = 7
        self.assertFalse(validate_table_payload("lighting", buf).valid)

        # Bad speed (> 9)
        buf = self._load("lighting")
        buf[10] = 10
        self.assertFalse(validate_table_payload("lighting", buf).valid)

        # Bad record tail
        buf = self._load("lighting")
        buf[14:16] = b"\x55\xaa"
        self.assertFalse(validate_table_payload("lighting", buf).valid)

    def test_lighting_padding_perkey_and_chunk17_guardrails(self) -> None:
        # Non-zero chunks 5..7 padding
        buf = self._load("lighting")
        buf[320] = 0x01
        res = validate_table_payload("lighting", buf)
        self.assertFalse(res.valid)
        self.assertTrue(any("320..511" in e for e in res.errors))

        # Bad per-key LED prefix (byte 0 != 0x80)
        buf = self._load("lighting")
        buf[512 + 39 * 4] = 0x00
        res = validate_table_payload("lighting", buf)
        self.assertFalse(res.valid)
        self.assertTrue(any("0x80" in e for e in res.errors))

        # Chunk 17 bad mode_id
        buf = self._load("lighting")
        buf[1088] = 0x14
        self.assertFalse(validate_table_payload("lighting", buf).valid)

        # Chunk 17 bad rainbow / brightness / speed / tail
        for offset, bad_val in ((1088 + 8, 2), (1088 + 9, 7), (1088 + 10, 10)):
            buf = self._load("lighting")
            buf[offset] = bad_val
            self.assertFalse(validate_table_payload("lighting", buf).valid)

        buf = self._load("lighting")
        buf[1102:1104] = b"\x00\x00"
        self.assertFalse(validate_table_payload("lighting", buf).valid)

        # Chunk 17 non-zero trailing padding 1104..1151
        buf = self._load("lighting")
        buf[1151] = 0xFF
        res = validate_table_payload("lighting", buf)
        self.assertFalse(res.valid)
        self.assertTrue(any("1104..1151" in e for e in res.errors))


class TestDiscoveryAndDiff(unittest.TestCase):
    def test_discover_directory_all_and_subset(self) -> None:
        all_files = discover_backup_files(BACKUPS_DIR)
        self.assertEqual(list(all_files.keys()), list(CANONICAL_TABLES))

        subset = discover_backup_files(BACKUPS_DIR, tables=["fn", "top"])
        self.assertEqual(list(subset.keys()), ["top", "fn"])

    def test_discover_directory_errors(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            with self.assertRaises(FileNotFoundError):
                discover_backup_files(tmp_path)

            shutil.copy2(BACKUPS_DIR / "top_0x10.bin", tmp_path / "top_0x10.bin")
            self.assertEqual(list(discover_backup_files(tmp_path).keys()), ["top"])
            with self.assertRaises(FileNotFoundError):
                discover_backup_files(tmp_path, tables=["top", "wheel"])

        with self.assertRaises(FileNotFoundError):
            discover_backup_files(BACKUPS_DIR / "does_not_exist")

    def test_discover_single_file_modes(self) -> None:
        top_file = BACKUPS_DIR / "top_0x10.bin"
        self.assertEqual(discover_backup_files(top_file), {"top": top_file})
        self.assertEqual(discover_backup_files(top_file, tables=["top"]), {"top": top_file})

        with self.assertRaises(ValueError):
            discover_backup_files(top_file, tables=["fn"])
        with self.assertRaises(ValueError):
            discover_backup_files(top_file, tables=["top", "fn"])

        with tempfile.TemporaryDirectory() as tmp:
            custom = pathlib.Path(tmp) / "custom_wheel.bin"
            shutil.copy2(BACKUPS_DIR / "wheel_0x24.bin", custom)
            with self.assertRaises(ValueError):
                discover_backup_files(custom)
            self.assertEqual(discover_backup_files(custom, tables=["wheel"]), {"wheel": custom})

    def test_diff_table_bytes_details(self) -> None:
        blank_dev = MemoryDevice()
        top_tgt = (BACKUPS_DIR / "top_0x10.bin").read_bytes()
        top_diff = diff_table_bytes("top", blank_dev.read_table(0x10), top_tgt)
        self.assertTrue(top_diff.changed)
        self.assertGreater(top_diff.changed_bytes, 0)
        self.assertTrue(any("M1" in d and "f13" in d for d in top_diff.details))

        self.assertFalse(diff_table_bytes("top", top_tgt, top_tgt).changed)

        wheel_tgt = (BACKUPS_DIR / "wheel_0x24.bin").read_bytes()
        wheel_diff = diff_table_bytes("wheel", blank_dev.read_table(0x24), wheel_tgt)
        self.assertTrue(wheel_diff.changed)
        self.assertTrue(any("slot 1:" in d and "#ffffff" in d for d in wheel_diff.details))

        wheel_hscroll_backlight = bytearray(wheel_tgt)
        wheel_hscroll_backlight[8:12] = bytes([4, 0x11, 0x22, 0x33])
        wheel_hscroll_backlight[12:16] = bytes([5, 0x44, 0x55, 0x66])
        wheel_diff2 = diff_table_bytes("wheel", wheel_tgt, wheel_hscroll_backlight)
        self.assertTrue(any("slot 3:" in d and "hscroll (#112233)" in d for d in wheel_diff2.details))
        self.assertTrue(
            any("slot 4:" in d and "backlight (#445566)" in d for d in wheel_diff2.details)
        )

        light_tgt = (BACKUPS_DIR / "lighting_0x12.bin").read_bytes()
        light_diff = diff_table_bytes("lighting", blank_dev.read_table(0x12), light_tgt)
        self.assertTrue(light_diff.changed)
        self.assertTrue(any("active:" in d for d in light_diff.details))
        self.assertTrue(any("per-key LEDs:" in d for d in light_diff.details))

        settings_cur = bytearray(blank_dev.read_table(0x16))
        settings_tgt = bytearray(settings_cur)
        settings_tgt[4] = 0x07
        settings_diff = diff_table_bytes("settings", settings_cur, settings_tgt)
        self.assertTrue(settings_diff.changed)
        self.assertEqual(settings_diff.changed_bytes, 1)
        self.assertTrue(any("0x04" in d for d in settings_diff.details))


class TestRestoreExecution(unittest.TestCase):
    def test_directory_restore_canonical_order_and_readback(self) -> None:
        dev = MemoryDevice()  # starts blank (matches settings_0x16.bin, differs from other 4)
        report = restore_backups(dev, BACKUPS_DIR)

        self.assertFalse(report.dry_run)
        self.assertEqual(report.restored_tables, ["top", "lighting", "wheel", "fn"])
        self.assertEqual(report.skipped_tables, ["settings"])
        self.assertEqual(
            [op for op, _ in dev.writes],
            [TABLES[t].write_op for t in ("top", "lighting", "wheel", "fn")],
        )
        for outcome in report.outcomes:
            if outcome.status == "restored":
                self.assertTrue(outcome.verified)
            expected = (BACKUPS_DIR / TABLES[outcome.table].filename).read_bytes()
            self.assertEqual(bytes(dev.read_table(TABLES[outcome.table].read_op)), expected)

    def test_dry_run_performs_zero_writes(self) -> None:
        dev = MemoryDevice()
        report = restore_backups(dev, BACKUPS_DIR, dry_run=True)
        self.assertTrue(report.dry_run)
        self.assertEqual(dev.writes, [])
        self.assertEqual(report.would_write_tables, ["top", "lighting", "wheel", "fn"])
        self.assertEqual(report.skipped_tables, ["settings"])

    def test_skip_unchanged_true_vs_false(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        rep_skip = restore_backups(dev, BACKUPS_DIR, skip_unchanged=True)
        self.assertEqual(dev.writes, [])
        self.assertEqual(rep_skip.skipped_tables, list(CANONICAL_TABLES))

        rep_force = restore_backups(dev, BACKUPS_DIR, skip_unchanged=False)
        self.assertEqual(rep_force.restored_tables, list(CANONICAL_TABLES))
        self.assertEqual(len(dev.writes), 5)

    def test_single_file_restore(self) -> None:
        dev = MemoryDevice()
        wheel_path = BACKUPS_DIR / "wheel_0x24.bin"
        report = restore_backups(dev, wheel_path)
        self.assertEqual(report.restored_tables, ["wheel"])
        self.assertEqual([op for op, _ in dev.writes], [TABLES["wheel"].write_op])
        self.assertEqual(bytes(dev.read_table(TABLES["wheel"].read_op)), wheel_path.read_bytes())

    def test_corrupted_file_in_mixed_dir_aborts_with_zero_writes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            for name in CANONICAL_TABLES:
                fn = TABLES[name].filename
                shutil.copy2(BACKUPS_DIR / fn, tmp_path / fn)

            # Corrupt the LAST table in canonical order (fn) so earlier tables would be
            # written if pre-flight validation did not run before any device I/O.
            fn_path = tmp_path / TABLES["fn"].filename
            bad_fn = bytearray(fn_path.read_bytes())
            bad_fn[638:640] = b"\x00\x00"
            fn_path.write_bytes(bad_fn)

            dev = MemoryDevice()
            with self.assertRaises(ValueError) as ctx:
                restore_backups(dev, tmp_path)
            self.assertIn("fn", str(ctx.exception))
            self.assertEqual(dev.writes, [])
            self.assertEqual(dev.reads, [])

    def test_verify_readback_mismatch_raises_runtime_error(self) -> None:
        dev = CorruptReadbackDevice(corrupt_read_op=TABLES["wheel"].read_op)
        with self.assertRaises(RuntimeError) as ctx:
            restore_backups(dev, BACKUPS_DIR / "wheel_0x24.bin", verify_readback=True)
        self.assertIn("Read-back verification failed", str(ctx.exception))

        # Skipping verify_readback allows write without raising
        dev2 = CorruptReadbackDevice(corrupt_read_op=TABLES["wheel"].read_op)
        report = restore_backups(dev2, BACKUPS_DIR / "wheel_0x24.bin", verify_readback=False)
        self.assertEqual(report.restored_tables, ["wheel"])
        self.assertFalse(report.outcomes[0].verified)


class TestCLISubcommand(unittest.TestCase):
    def _parse(self, argv: list[str]) -> argparse.Namespace:
        parser = argparse.ArgumentParser()
        sub = parser.add_subparsers(dest="cmd", required=True)
        register_subcommand(sub)
        return parser.parse_args(argv)

    def test_validate_only_offline_no_device(self) -> None:
        args = self._parse(["restore", str(BACKUPS_DIR), "--validate-only"])
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = cmd_restore(None, args)
        self.assertEqual(rc, 0)
        self.assertIn("[OK]", out.getvalue())

        with tempfile.TemporaryDirectory() as tmp:
            bad = pathlib.Path(tmp) / "wheel_0x24.bin"
            raw = bytearray((BACKUPS_DIR / "wheel_0x24.bin").read_bytes())
            raw[0] = 9
            bad.write_bytes(raw)
            args_bad = self._parse(["restore", str(bad), "--validate-only"])
            out_bad = io.StringIO()
            with contextlib.redirect_stdout(out_bad):
                rc_bad = cmd_restore(None, args_bad)
            self.assertEqual(rc_bad, 1)
            self.assertIn("[INVALID]", out_bad.getvalue())

    def test_cli_dry_run_and_force_all(self) -> None:
        dev = MemoryDevice()
        args_dry = self._parse(["restore", str(BACKUPS_DIR), "--dry-run", "-t", "top", "-t", "wheel"])
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = cmd_restore(dev, args_dry)
        self.assertEqual(rc, 0)
        self.assertEqual(dev.writes, [])
        self.assertIn("[DRY-RUN]", out.getvalue())

        dev_match = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        args_force = self._parse(
            ["restore", str(BACKUPS_DIR), "--force-all", "--no-verify", "-t", "settings"]
        )
        out2 = io.StringIO()
        with contextlib.redirect_stdout(out2):
            rc2 = cmd_restore(dev_match, args_force)
        self.assertEqual(rc2, 0)
        self.assertEqual([op for op, _ in dev_match.writes], [TABLES["settings"].write_op])
        self.assertIn("unverified", out2.getvalue())


if __name__ == "__main__":
    unittest.main()
