"""End-to-end CLI and cross-module integration tests (offline using MemoryDevice)."""

from __future__ import annotations

import contextlib
import io
import os
import pathlib
import tempfile
import unittest
from unittest import mock

from c989m.cli import build_parser, cmd_backup, cmd_rgb, main, run_cli
from c989m.protocol import MemoryDevice, TABLES

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUPS_DIR = REPO_ROOT / "backups"
EXAMPLE_PROFILE = REPO_ROOT / "examples" / "profile.toml"


class TestCLIIntegration(unittest.TestCase):
    def _run(self, argv: list[str], dev: MemoryDevice | None = None) -> tuple[int, str]:
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = main(argv, device=dev)
        return rc, buf.getvalue()

    def test_status_reads_baseline_backups(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        rc, out = self._run(["status"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("Lighting: mode=static", out)
        self.assertIn("per_key_lit=4/144", out)
        self.assertIn("Smart Wheel: 1:volume(#ffffff)", out)
        self.assertIn("M1=f13", out)
        self.assertIn("CUT=f20", out)
        self.assertIn("Fn Layer active bindings (7):", out)
        self.assertIn("F1=consumer:0x0183", out)
        self.assertIn("PRTSC=scrlk", out)
        self.assertIn("PAUSE=insert", out)
        fn_line = next(line for line in out.splitlines() if line.startswith("Fn Layer"))
        self.assertNotIn("=blank", fn_line)
        self.assertNotIn("=default", fn_line)
        self.assertEqual(len(dev.writes), 0)

    def test_status_fn_layer_shows_remap_and_none_when_empty(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)

        # Remapping an Fn-layer key becomes immediately visible in `c989mctl status`
        rc, out = self._run(["remap", "--layer", "fn", "H", "left"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertEqual(dev.writes[-1][0], TABLES["fn"].write_op)

        rc, status_out = self._run(["status"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("Fn Layer active bindings (8):", status_out)
        self.assertIn("H=left", status_out)

        # When Fn layer contains only `default` (00000000) and `blank` (05030000), report none
        fn_buf = bytearray(640)
        for slot in range(0, 10):
            fn_buf[slot * 4 : slot * 4 + 4] = b"\x05\x03\x00\x00"
        fn_buf[638:640] = b"\xaa\x55"
        dev._tables[TABLES["fn"].read_op] = fn_buf

        rc, empty_out = self._run(["status"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("Lighting: mode=static", empty_out)
        self.assertIn("Smart Wheel: 1:volume(#ffffff)", empty_out)
        self.assertIn("Top Layer overrides (8):", empty_out)
        self.assertIn("Fn Layer active bindings (0): none", empty_out)

    def test_keys_offline_no_device_required(self) -> None:
        # Passing device=None guarantees HidrawDevice.open is never called
        rc, out = self._run(["keys", "--lookup", "capslock"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("slot 55", out)
        self.assertIn("CAPSLOCK", out)

        rc, grid = self._run(["keys", "--kind", "keymap", "--grid"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("M1", grid)
        self.assertIn("KP_ENTER", grid)

    def test_restore_validate_only_offline(self) -> None:
        rc, out = self._run(["restore", str(BACKUPS_DIR), "--validate-only"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("[OK] top", out)
        self.assertIn("[OK] lighting", out)
        self.assertIn("[OK] wheel", out)

    def test_perkey_and_remap_accept_full_keymap_names(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        rc, out = self._run(["perkey", "--set", "ESC:00ffcc", "--set", "KP_ENTER:ff00aa"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("ESC=#00ffcc", out)
        self.assertIn("KP_ENTER=#ff00aa", out)
        self.assertEqual(len(dev.writes), 1)
        self.assertEqual(dev.writes[0][0], TABLES["lighting"].write_op)

        rc, out = self._run(["remap", "CAPSLOCK", "esc"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("slot 55 (CAPSLOCK) -> esc", out)
        self.assertEqual(dev.writes[-1][0], TABLES["top"].write_op)

    def test_wheel_cli_supports_hscroll_and_backlight_modes(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        rc, out = self._run(["wheel", "3", "--func", "horizontal-scroll", "--color", "112233"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("func=hscroll", out)

        rc, out = self._run(["wheel", "4", "--func", "kb-brightness", "--color", "445566"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("func=backlight", out)

        rc, status_out = self._run(["status"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("3:hscroll(#112233)", status_out)
        self.assertIn("4:backlight(#445566)", status_out)

    def test_profile_cross_module_with_expanded_keymap_names_and_restore(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)

        with tempfile.TemporaryDirectory() as tmp:
            prof_path = pathlib.Path(tmp) / "dev.toml"
            prof_path.write_text(
                """
[meta]
name = "Coding Layout"

[lighting]
mode = "user"
brightness = 5

[lighting.per_key]
base = "clear"
keys = { ESC = "#ff3300", CAPSLOCK = "#00ffcc", W = "#ffffff", A = "#ffffff", S = "#ffffff", D = "#ffffff" }

[keymap.top]
base = "keep"
bindings = { CAPSLOCK = "esc", M1 = "f13" }
""",
                encoding="utf-8",
            )

            # Validate offline
            rc, out = self._run(["profile", "validate", str(prof_path)], dev=None)
            self.assertEqual(rc, 0)
            self.assertIn("Coding Layout", out)

            # Apply -> flashes only lighting and top (2 tables, NOT wheel/fn/settings)
            rc, out = self._run(["profile", "apply", str(prof_path)], dev=dev)
            self.assertEqual(rc, 0)
            self.assertEqual(
                [op for op, _ in dev.writes],
                [TABLES["lighting"].write_op, TABLES["top"].write_op],
            )

            # Re-apply -> 0 writes!
            dev.writes.clear()
            rc, out = self._run(["profile", "apply", str(prof_path)], dev=dev)
            self.assertEqual(rc, 0)
            self.assertEqual(len(dev.writes), 0)
            self.assertIn("0 table(s) written", out)

            # Export -> re-diff -> 0 changes
            exported = pathlib.Path(tmp) / "exported.toml"
            rc, _ = self._run(["profile", "export", "-o", str(exported)], dev=dev)
            self.assertEqual(rc, 0)
            rc, diff_out = self._run(["profile", "diff", str(exported)], dev=dev)
            self.assertEqual(rc, 0)
            self.assertNotIn("[FLASH]", diff_out)

            # Restore back to baseline -> flashes ONLY top and lighting (the 2 modified tables!)
            dev.writes.clear()
            rc, rest_out = self._run(["restore", str(BACKUPS_DIR)], dev=dev)
            self.assertEqual(rc, 0)
            self.assertEqual(
                [op for op, _ in dev.writes],
                [TABLES["top"].write_op, TABLES["lighting"].write_op],
            )
            self.assertIn("Restore complete: 2 written, 3 skipped.", rest_out)

    def test_example_profile_matches_baseline_zero_writes(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        rc, out = self._run(["profile", "validate", str(EXAMPLE_PROFILE)], dev=None)
        self.assertEqual(rc, 0)
        rc, out = self._run(["profile", "apply", str(EXAMPLE_PROFILE)], dev=dev)
        self.assertEqual(rc, 0)
        self.assertEqual(len(dev.writes), 0)

    def test_probe_subcommand_offline_and_mock_lifecycle(self) -> None:
        # Offline report & plan require no device
        rc, rep = self._run(["probe", "report"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("verified: 114, inferred: 0", rep)
        self.assertIn("All 114/114 mapped LED slots are hardware-verified", rep)

        rc, empty_plan = self._run(["probe", "plan", "--group", "uncertain"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("All 114/114 mapped LED slots are hardware-verified", empty_plan)

        rc, plan = self._run(["probe", "plan", "--group", "numpad"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("NUMLOCK", plan)
        self.assertIn("RED", plan)

        # Live-style batch light with --no-restore followed by probe restore
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        orig_lighting = bytes(dev.read_table(TABLES["lighting"].read_op))
        with tempfile.TemporaryDirectory() as tmp:
            bak = pathlib.Path(tmp) / "probe-0x12.bin"
            rc, out = self._run(
                [
                    "probe",
                    "light",
                    "--group",
                    "numpad",
                    "--no-restore",
                    "--backup-file",
                    str(bak),
                ],
                dev=dev,
            )
            self.assertEqual(rc, 0)
            self.assertIn("RED", out)
            self.assertTrue(bak.is_file())
            self.assertEqual(len(dev.writes), 1)
            self.assertEqual(dev.writes[0][0], TABLES["lighting"].write_op)
            # Lighting table now in User mode (0x80)
            self.assertEqual(dev.read_table(TABLES["lighting"].read_op)[1088], 0x80)

            # Restore brings exact original bytes back
            rc, rest_out = self._run(
                ["probe", "restore", "--backup-file", str(bak)], dev=dev
            )
            self.assertEqual(rc, 0)
            self.assertEqual(bytes(dev.read_table(TABLES["lighting"].read_op)), orig_lighting)

    def test_rgb_rejects_corrupt_active_mode_id(self) -> None:
        for bad_mode in (0x00, 0x21):
            with self.subTest(bad_mode=bad_mode):
                dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
                dev._tables[TABLES["lighting"].read_op][1088] = bad_mode
                args = build_parser().parse_args(["rgb", "-b", "3"])
                with self.assertRaises(ValueError):
                    cmd_rgb(dev, args)
                self.assertEqual(dev.writes, [])

    def test_diff_only_skip_on_unchanged_rgb_perkey_wheel_and_remap(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)

        # Unchanged rgb (flagless & matching current values) -> 0 writes
        rc, out = self._run(["rgb"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(dev.writes, [])

        # Changed rgb writes once, then repeating same rgb skips write
        rc, out = self._run(["rgb", "-m", "static", "-c", "123456", "-b", "4"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertEqual(len(dev.writes), 1)
        rc, out = self._run(["rgb", "-m", "static", "-c", "123456", "-b", "4"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(len(dev.writes), 1)

        # perkey: first write flashes, repeating identical command skips write
        dev.writes.clear()
        rc, _ = self._run(["perkey", "--set", "ESC:00ffcc"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertEqual(len(dev.writes), 1)
        rc, out = self._run(["perkey", "--set", "ESC:00ffcc"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(len(dev.writes), 1)

        # wheel: flagless & matching value skips write
        dev.writes.clear()
        rc, out = self._run(["wheel", "1"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(dev.writes, [])

        # remap: setting M1 to its existing binding (f13) skips write
        dev.writes.clear()
        rc, out = self._run(["remap", "M1", "f13"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(dev.writes, [])

    def test_cmd_backup_atomic_and_preserves_existing_on_corrupt_table(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        with tempfile.TemporaryDirectory() as tmp:
            out_dir = pathlib.Path(tmp) / "bak"
            rc, out = self._run(["backup", str(out_dir)], dev=dev)
            self.assertEqual(rc, 0)
            for spec in TABLES.values():
                p = out_dir / spec.filename
                self.assertTrue(p.is_file())
                self.assertEqual(p.read_bytes(), (BACKUPS_DIR / spec.filename).read_bytes())

            # Put sentinel contents in existing backup files, then corrupt the LAST table (fn)
            sentinel = b"EXISTING-BACKUP-SENTINEL"
            for spec in TABLES.values():
                (out_dir / spec.filename).write_bytes(sentinel)

            bad_dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
            bad_dev._tables[TABLES["fn"].read_op][638:640] = b"\x00\x00"
            args = build_parser().parse_args(["backup", str(out_dir)])
            with self.assertRaises(ValueError):
                cmd_backup(bad_dev, args)

            # Every pre-existing backup file must remain untouched!
            for spec in TABLES.values():
                self.assertEqual((out_dir / spec.filename).read_bytes(), sentinel)

    def test_cli_help_and_force_device_and_error_handling(self) -> None:
        parser = build_parser()
        args = parser.parse_args(["-d", "/dev/hidraw7", "--force-device", "status"])
        self.assertEqual(args.device, "/dev/hidraw7")
        self.assertTrue(args.force_device)

        with mock.patch("c989m.cli.HidrawDevice.open") as m_open:
            mock_dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
            m_open.return_value.__enter__.return_value = mock_dev
            m_open.return_value.__exit__.return_value = None
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = run_cli(["-d", "/dev/hidraw7", "--force-device", "status"])
            self.assertEqual(rc, 0)
            m_open.assert_called_once_with("/dev/hidraw7", force_device=True)

        # Verify updated --help text for wheel, remap, perkey
        for subcmd, expected in (
            ("wheel", ("hscroll", "backlight")),
            ("remap", ("slot0..slot9",)),
            ("perkey", ("slot0..slot9",)),
        ):
            help_buf = io.StringIO()
            with contextlib.redirect_stdout(help_buf):
                with self.assertRaises(SystemExit) as cm:
                    parser.parse_args([subcmd, "--help"])
            self.assertEqual(cm.exception.code, 0)
            for token in expected:
                self.assertIn(token, help_buf.getvalue())

        # main() error handling: PermissionError, ValueError, EOFError, KeyboardInterrupt, BrokenPipeError
        err_buf = io.StringIO()
        with mock.patch("c989m.cli.run_cli", side_effect=PermissionError("denied")), \
             contextlib.redirect_stderr(err_buf):
            self.assertEqual(main(["status"]), 1)
        self.assertIn("udev/70-c989m.rules", err_buf.getvalue())

        err_buf = io.StringIO()
        with mock.patch("c989m.cli.run_cli", side_effect=ValueError("bad value")), \
             contextlib.redirect_stderr(err_buf):
            self.assertEqual(main(["status"]), 1)
        self.assertIn("c989mctl: error: bad value", err_buf.getvalue())

        err_buf = io.StringIO()
        with mock.patch("c989m.cli.run_cli", side_effect=EOFError()), \
             contextlib.redirect_stderr(err_buf):
            self.assertEqual(main(["status"]), 1)
        self.assertIn("end of input", err_buf.getvalue().lower())

        err_buf = io.StringIO()
        with mock.patch("c989m.cli.run_cli", side_effect=KeyboardInterrupt()), \
             contextlib.redirect_stderr(err_buf):
            self.assertEqual(main(["status"]), 130)
        self.assertIn("interrupted", err_buf.getvalue().lower())

        with mock.patch("c989m.cli.run_cli", side_effect=BrokenPipeError()):
            self.assertEqual(main(["status"]), 0)


if __name__ == "__main__":
    unittest.main()
