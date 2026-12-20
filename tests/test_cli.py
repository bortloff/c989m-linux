"""End-to-end CLI and cross-module integration tests (offline using MemoryDevice)."""

from __future__ import annotations

import contextlib
import io
import json
import pathlib
import struct
import tempfile
import unittest
from unittest import mock

from c989m import firmware as fw
from c989m.cli import build_parser, cmd_backup, cmd_rgb, main, run_cli
from c989m.protocol import (
    DEVICE_INFO_HEADER,
    DiscoveredDevice,
    MODE_BOOTROM,
    MemoryDevice,
    PID_C989M,
    PID_SONIX_BOOTROM,
    TABLES,
    VID_SONIX,
)

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUPS_DIR = REPO_ROOT / "backups"
EXAMPLE_PROFILE = REPO_ROOT / "examples" / "profile.toml"


def _make_synthetic_valid_64k_bin(bcd_version: int = 0x0182) -> bytes:
    buf = bytearray(fw.FIRMWARE_IMAGE_SIZE)
    buf[0:4] = struct.pack("<I", 0x2000_1658)
    buf[4:8] = struct.pack("<I", 0x0000_5B41)
    buf[0x149C:0x14A4] = fw.OEM_ENTER_ISP_MAGIC
    buf[0x5EF2:0x5F04] = (
        bytes([0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40])
        + struct.pack("<HHH", VID_SONIX, PID_C989M, bcd_version)
        + bytes([0x01, 0x02, 0x00, 0x01])
    )
    buf[0x9000:0x900C] = (
        DEVICE_INFO_HEADER
        + struct.pack("<HHH", VID_SONIX, PID_C989M, bcd_version)
        + b"\xff\xff"
    )
    for off in fw.FACTORY_TABLE_TAIL_OFFSETS:
        buf[off : off + 2] = b"\xaa\x55"
    buf[0xFFFC:0x10000] = fw.SONIX_CS1_FOOTER_LE
    return bytes(buf)


class TestCLIIntegration(unittest.TestCase):
    def _run(self, argv: list[str], dev: MemoryDevice | None = None) -> tuple[int, str]:
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = main(argv, device=dev)
        return rc, buf.getvalue()

    def test_status_reads_firmware_version_and_baseline_backups(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        rc, out = self._run(["status"], dev=dev)
        self.assertEqual(rc, 0)
        lines = out.splitlines()
        self.assertEqual(lines[0], "Firmware: 1.82 (BCD 0x0182)")
        self.assertIn("Lighting: mode=static", out)
        self.assertIn("per_key_lit=4/144", out)
        self.assertIn("Smart Wheel: 1:volume(#ffffff)", out)
        self.assertIn("M1=f13", out)
        self.assertIn("CUT=f20", out)
        self.assertIn("Fn Layer active bindings (7):", out)
        self.assertIn("F1=consumer:0x0183", out)
        self.assertIn("PRTSC=scrlk", out)
        self.assertIn("PAUSE=insert", out)
        fn_line = next(line for line in lines if line.startswith("Fn Layer"))
        self.assertNotIn("=blank", fn_line)
        self.assertNotIn("=default", fn_line)
        self.assertEqual(len(dev.writes), 0)

    def test_status_reports_bootrom_recovery_mode_with_guidance(self) -> None:
        bootrom = DiscoveredDevice(
            path="/dev/hidraw5",
            mode=MODE_BOOTROM,
            vid=VID_SONIX,
            pid=PID_SONIX_BOOTROM,
        )
        with mock.patch("c989m.cli.discover_c989m_device", return_value=bootrom) as m_disc, \
             mock.patch("c989m.cli.HidrawDevice.open") as m_open:
            rc, out = self._run(["status"], dev=None)
        self.assertEqual(rc, 0)
        m_disc.assert_called_once_with()
        m_open.assert_not_called()
        self.assertIn("Status: SONiX SN32F248B Mask-ROM ISP Recovery Mode (0c45:7040)", out)
        self.assertIn("c989mctl firmware update", out)

    def test_status_fn_layer_shows_remap_and_none_when_empty(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)

        rc, out = self._run(["remap", "--layer", "fn", "H", "left"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertEqual(dev.writes[-1][0], TABLES["fn"].write_op)

        rc, status_out = self._run(["status"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("Fn Layer active bindings (8):", status_out)
        self.assertIn("H=left", status_out)

        fn_buf = bytearray(640)
        for slot in range(0, 10):
            fn_buf[slot * 4 : slot * 4 + 4] = b"\x05\x03\x00\x00"
        fn_buf[638:640] = b"\xaa\x55"
        dev._tables[TABLES["fn"].read_op] = fn_buf

        rc, empty_out = self._run(["status"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("Firmware: 1.82 (BCD 0x0182)", empty_out)
        self.assertIn("Lighting: mode=static", empty_out)
        self.assertIn("Smart Wheel: 1:volume(#ffffff)", empty_out)
        self.assertIn("Top Layer overrides (8):", empty_out)
        self.assertIn("Fn Layer active bindings (0): none", empty_out)

    def test_keys_offline_no_device_required(self) -> None:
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

            rc, out = self._run(["profile", "validate", str(prof_path)], dev=None)
            self.assertEqual(rc, 0)
            self.assertIn("Coding Layout", out)

            rc, out = self._run(["profile", "apply", str(prof_path)], dev=dev)
            self.assertEqual(rc, 0)
            self.assertEqual(
                [op for op, _ in dev.writes],
                [TABLES["lighting"].write_op, TABLES["top"].write_op],
            )

            dev.writes.clear()
            rc, out = self._run(["profile", "apply", str(prof_path)], dev=dev)
            self.assertEqual(rc, 0)
            self.assertEqual(len(dev.writes), 0)
            self.assertIn("0 table(s) written", out)

            exported = pathlib.Path(tmp) / "exported.toml"
            rc, _ = self._run(["profile", "export", "-o", str(exported)], dev=dev)
            self.assertEqual(rc, 0)
            rc, diff_out = self._run(["profile", "diff", str(exported)], dev=dev)
            self.assertEqual(rc, 0)
            self.assertNotIn("[FLASH]", diff_out)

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
        rc, rep = self._run(["probe", "report"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("6-Color LED Hardware Tester", rep)
        self.assertIn("12 groups", rep)

        # Default group when omitted is numpad
        rc, default_plan = self._run(["probe", "plan"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("group=numpad", default_plan)
        self.assertIn("NUMLOCK", default_plan)

        rc, plan = self._run(["probe", "plan", "--group", "numpad"], dev=None)
        self.assertEqual(rc, 0)
        self.assertIn("NUMLOCK", plan)
        self.assertIn("RED", plan)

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
            self.assertEqual(dev.read_table(TABLES["lighting"].read_op)[1088], 0x80)

            rc, _rest_out = self._run(
                ["probe", "restore", "--backup-file", str(bak)], dev=dev
            )
            self.assertEqual(rc, 0)
            self.assertEqual(bytes(dev.read_table(TABLES["lighting"].read_op)), orig_lighting)

    def test_firmware_cli_version_inspect_and_update_subcommands(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        rc, ver_out = self._run(["firmware", "version"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("Firmware: 1.82 (BCD 0x0182)", ver_out)

        rc, ver_json = self._run(["firmware", "version", "--json"], dev=dev)
        self.assertEqual(rc, 0)
        parsed_ver = json.loads(ver_json)
        self.assertEqual(parsed_ver["bcd_version"], 0x0182)
        self.assertEqual(parsed_ver["bcd_version_str"], "1.82")

        with tempfile.TemporaryDirectory() as tmp:
            fw_bin = pathlib.Path(tmp) / "synth_v182.bin"
            fw_bin.write_bytes(_make_synthetic_valid_64k_bin(0x0182))

            # Offline inspect (--json and text) never opens a device
            with mock.patch("c989m.cli.HidrawDevice.open") as m_open:
                rc, insp_json = self._run(["firmware", "inspect", "--json", str(fw_bin)], dev=None)
            self.assertEqual(rc, 0)
            m_open.assert_not_called()
            payload = json.loads(insp_json)
            self.assertTrue(payload["valid"])
            self.assertEqual(payload["container_format"], "raw_bin")
            self.assertEqual(payload["chip_name"], "SN32F248B")
            self.assertEqual(payload["bcd_version"], 0x0182)
            self.assertEqual(payload["bcd_version_str"], "1.82")

            # Dry-run update validates image + 5 live tables with zero writes
            rc, dry_out = self._run(["firmware", "update", "--dry-run", str(fw_bin)], dev=dev)
            self.assertEqual(rc, 0)
            self.assertIn("[DRY-RUN]", dry_out)
            self.assertEqual(dev.writes, [])

            # Non-interactive stdin without --yes is refused before touching hardware
            fake_stdin = io.StringIO("")
            err_buf = io.StringIO()
            with mock.patch("sys.stdin", fake_stdin), contextlib.redirect_stderr(err_buf):
                rc_refused, _ = self._run(["firmware", "update", str(fw_bin)], dev=dev)
            self.assertEqual(rc_refused, 1)
            self.assertIn("--yes", err_buf.getvalue())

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

        rc, out = self._run(["rgb"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(dev.writes, [])

        rc, out = self._run(["rgb", "-m", "static", "-c", "123456", "-b", "4"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertEqual(len(dev.writes), 1)
        rc, out = self._run(["rgb", "-m", "static", "-c", "123456", "-b", "4"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(len(dev.writes), 1)

        dev.writes.clear()
        rc, _ = self._run(["perkey", "--set", "ESC:00ffcc"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertEqual(len(dev.writes), 1)
        rc, out = self._run(["perkey", "--set", "ESC:00ffcc"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(len(dev.writes), 1)

        dev.writes.clear()
        rc, out = self._run(["wheel", "1"], dev=dev)
        self.assertEqual(rc, 0)
        self.assertIn("unchanged", out.lower())
        self.assertEqual(dev.writes, [])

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

            sentinel = b"EXISTING-BACKUP-SENTINEL"
            for spec in TABLES.values():
                (out_dir / spec.filename).write_bytes(sentinel)

            bad_dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
            bad_dev._tables[TABLES["fn"].read_op][638:640] = b"\x00\x00"
            args = build_parser().parse_args(["backup", str(out_dir)])
            with self.assertRaises(ValueError):
                cmd_backup(bad_dev, args)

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

        for subcmd, expected in (
            ("wheel", ("hscroll", "backlight")),
            ("remap", ("slot0..slot9",)),
            ("perkey", ("slot0..slot9",)),
            ("firmware", ("version", "inspect", "update")),
        ):
            help_buf = io.StringIO()
            with contextlib.redirect_stdout(help_buf):
                with self.assertRaises(SystemExit) as cm:
                    parser.parse_args([subcmd, "--help"])
            self.assertEqual(cm.exception.code, 0)
            for token in expected:
                self.assertIn(token, help_buf.getvalue())

        ver_buf = io.StringIO()
        with self.assertRaises(SystemExit) as cm, contextlib.redirect_stdout(ver_buf):
            main(["--version"])
        self.assertEqual(cm.exception.code, 0)
        self.assertEqual(ver_buf.getvalue().strip(), "c989mctl 1.2.0")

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
