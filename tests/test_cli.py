"""End-to-end CLI and cross-module integration tests (offline using MemoryDevice)."""

from __future__ import annotations

import contextlib
import io
import pathlib
import tempfile
import unittest

from c989m.cli import main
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
        self.assertEqual(len(dev.writes), 0)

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


if __name__ == "__main__":
    unittest.main()
