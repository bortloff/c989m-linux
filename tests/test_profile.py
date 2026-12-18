"""Unit tests for c989m.profile declarative profiles, diff-only flashing, and export."""

from __future__ import annotations

import argparse
import contextlib
import io
import json
import os
import pathlib
import tempfile
import tomllib
import unittest
from unittest import mock

from c989m.codec import WHEEL_NAMES, parse_key_spec, parse_wheel_func
from c989m.profile import (
    apply_profile,
    cmd_profile,
    dump_profile_json,
    dump_profile_toml,
    export_profile_dict,
    format_plan,
    load_profile,
    parse_profile_dict,
    plan_profile,
    profile_needs_device,
    register_subcommand,
)
from c989m.protocol import MemoryDevice, TABLES

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUP_DIR = REPO_ROOT / "backups"
EXAMPLE_PROFILE = REPO_ROOT / "examples" / "profile.toml"


class CorruptingMemoryDevice(MemoryDevice):
    """Test double that flips a bit after write to verify readback checks."""

    def write_table(self, write_op: int, payload: bytes) -> None:
        super().write_table(write_op, payload)
        for spec in TABLES.values():
            if spec.write_op == write_op:
                self._tables[spec.read_op][0] ^= 0x01
                break


class TestProfileParsingAndValidation(unittest.TestCase):
    def test_load_example_profile_toml(self) -> None:
        prof = load_profile(EXAMPLE_PROFILE)
        self.assertIsNotNone(prof.meta)
        assert prof.meta is not None
        self.assertEqual(prof.meta.name, "hyprland-f13-f20")
        self.assertEqual(prof.referenced_tables, ["lighting", "wheel", "top"])
        self.assertIsNotNone(prof.lighting)
        self.assertIsNotNone(prof.lighting.per_key)  # type: ignore[union-attr]
        self.assertEqual(len(prof.wheel or {}), 4)
        self.assertIsNotNone(prof.keymap)
        assert prof.keymap is not None
        self.assertIsNotNone(prof.keymap.top)
        self.assertIsNone(prof.keymap.fn)
        self.assertIsNone(prof.settings)

    def test_toml_and_json_equivalence(self) -> None:
        raw = {
            "meta": {"name": "demo", "description": "desc"},
            "lighting": {
                "mode": "breath",
                "color": "#112233",
                "brightness": 4,
                "speed": 7,
                "rainbow": False,
                "per_key": {
                    "base": "clear",
                    "activate": False,
                    "keys": {"W": "#ff0000", "39": None},
                },
            },
            "wheel": {"1": {"func": "volume", "color": "#abcdef"}},
            "keymap": {"top": {"base": "keep", "bindings": {"M1": "f13", "90": "f17"}}},
            "settings": {"bytes": {"0": 1, "61": 255}},
        }
        del raw["lighting"]["per_key"]["keys"]["39"]

        with tempfile.TemporaryDirectory() as tmp:
            t_path = pathlib.Path(tmp) / "p.toml"
            j_path = pathlib.Path(tmp) / "p.json"
            custom_path = pathlib.Path(tmp) / "p.cfg"
            t_path.write_text(dump_profile_toml(raw), encoding="utf-8")
            j_path.write_text(dump_profile_json(raw), encoding="utf-8")
            custom_path.write_text(dump_profile_json(raw), encoding="utf-8")

            p_toml = load_profile(t_path)
            p_json = load_profile(j_path)
            p_custom = load_profile(custom_path, fmt="json")
            self.assertEqual(p_toml, p_json)
            self.assertEqual(p_toml, p_custom)

            with self.assertRaises(ValueError):
                load_profile(custom_path)

    def test_invalid_schema_rejected(self) -> None:
        bad_profiles = [
            {"unknown_section": {}},
            {"meta": {"unknown": "x"}},
            {"meta": {"name": 123}},
            {"lighting": {"unknown": 1}},
            {"lighting": {"mode": "not_a_mode"}},
            {"lighting": {"mode": True}},
            {"lighting": {"color": "#12345"}},
            {"lighting": {"brightness": 7}},
            {"lighting": {"brightness": -1}},
            {"lighting": {"brightness": True}},
            {"lighting": {"speed": 10}},
            {"lighting": {"speed": False}},
            {"lighting": {"rainbow": 2}},
            {"lighting": {"rainbow": "yes"}},
            {"lighting": {"per_key": {"base": "invalid"}}},
            {"lighting": {"per_key": {"activate": "true"}}},
            {"lighting": {"per_key": {"brightness": 9}}},
            {"lighting": {"per_key": {"keys": {"999": "#ffffff"}}}},
            {"lighting": {"per_key": {"keys": {"W": "notacolor"}}}},
            {"lighting": {"per_key": {"keys": {"W": "#ff0000", "39": "#00ff00"}}}},
            {"wheel": {"0": {"func": "volume"}}},
            {"wheel": {"5": {"func": "volume"}}},
            {"wheel": {"1": {"func": 6}}},
            {"wheel": {"1": {"func": True}}},
            {"wheel": {"1": {"color": "xyz"}}},
            {"wheel": {"1": {"extra": 1}}},
            {"keymap": {"bottom": {}}},
            {"keymap": {"top": {"base": "clear"}}},
            {"keymap": {"top": {"base": "default", "M1": "f13"}}},
            {"keymap": {"top": {"M1": "not_a_key"}}},
            {"keymap": {"top": {"M1": "f13", "17": "f14"}}},
            {"keymap": {"top": {"159": "f13"}}},
            {"settings": {"raw_hex": "00" * 10}},
            {"settings": {"raw_hex": "zz" * 62}},
            {"settings": {"bytes": {"62": 1}}},
            {"settings": {"bytes": {"-1": 1}}},
            {"settings": {"bytes": {"0": 256}}},
            {"settings": {"bytes": {"0": True}}},
            {"settings": {"extra": 1}},
        ]
        for bad in bad_profiles:
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    parse_profile_dict(bad)

        with self.assertRaises(ValueError):
            parse_profile_dict("not a dict")  # type: ignore[arg-type]


class TestDiffOnlyEngine(unittest.TestCase):
    def setUp(self) -> None:
        self.dev = MemoryDevice.from_backup_dir(BACKUP_DIR)

    def test_example_profile_matches_backup_zero_writes(self) -> None:
        prof = load_profile(EXAMPLE_PROFILE)
        plan = plan_profile(self.dev, prof)
        # Only reads lighting (0x12), wheel (0x24), top (0x10) — never fn (0x26) or settings (0x16)
        self.assertEqual(self.dev.reads, [0x12, 0x24, 0x10])
        self.assertFalse(plan.has_changes)
        self.assertEqual(plan.tables_to_write, [])
        self.assertEqual([c.table for c in plan.tables_unchanged], ["lighting", "wheel", "top"])

        self.dev.reads.clear()
        result = apply_profile(self.dev, prof)
        self.assertEqual(self.dev.writes, [])
        self.assertEqual(result.written_tables, [])
        self.assertEqual(result.skipped_tables, ["lighting", "wheel", "top"])

    def test_change_only_wheel_writes_single_table_and_reapply_is_noop(self) -> None:
        prof = parse_profile_dict(
            {
                "wheel": {
                    "2": {"func": "scroll", "color": "#00ff88"},
                }
            }
        )
        res1 = apply_profile(self.dev, prof)
        self.assertEqual(res1.written_tables, ["wheel"])
        self.assertEqual(res1.skipped_tables, [])
        self.assertTrue(res1.verified)
        self.assertEqual([op for op, _ in self.dev.writes], [0x25])
        # Only touched 0x24 (plan read + verify read)
        self.assertEqual(self.dev.reads, [0x24, 0x24])

        # Check bytes written
        wheel_bytes = bytes(self.dev.read_table(0x24))
        self.assertEqual(wheel_bytes[4:8], bytes([2, 0x00, 0xFF, 0x88]))
        self.assertEqual(wheel_bytes[62:64], b"\xaa\x55")

        # Re-applying immediately performs 0 writes
        self.dev.writes.clear()
        self.dev.reads.clear()
        res2 = apply_profile(self.dev, prof)
        self.assertEqual(self.dev.writes, [])
        self.assertEqual(res2.written_tables, [])
        self.assertEqual(res2.skipped_tables, ["wheel"])

    def test_dry_run_performs_zero_writes(self) -> None:
        prof = parse_profile_dict(
            {
                "lighting": {"mode": "breath", "color": "#00ffcc", "brightness": 3},
                "wheel": {"1": {"color": "#123456"}},
                "keymap": {"top": {"M1": "f21"}},
            }
        )
        res = apply_profile(self.dev, prof, dry_run=True)
        self.assertTrue(res.dry_run)
        self.assertFalse(res.verified)
        self.assertEqual(self.dev.writes, [])
        self.assertEqual(res.written_tables, [])
        self.assertEqual([c.table for c in res.plan.tables_to_write], ["lighting", "wheel", "top"])

        formatted = format_plan(res.plan)
        self.assertIn("[FLASH] lighting", formatted)
        self.assertIn("[FLASH] wheel", formatted)
        self.assertIn("[FLASH] top", formatted)
        self.assertIn("M1", formatted)

    def test_verify_readback_detects_mismatch(self) -> None:
        bad_dev = CorruptingMemoryDevice.from_backup_dir(BACKUP_DIR)
        prof = parse_profile_dict({"wheel": {"1": {"color": "#112233"}}})
        with self.assertRaises(RuntimeError):
            apply_profile(bad_dev, prof, verify_readback=True)

        # Without verification it completes without extra readback
        bad_dev2 = CorruptingMemoryDevice.from_backup_dir(BACKUP_DIR)
        res = apply_profile(bad_dev2, prof, verify_readback=False)
        self.assertEqual(res.written_tables, ["wheel"])
        self.assertFalse(res.verified)
        self.assertEqual(bad_dev2.reads, [0x24])


class TestLightingKeymapSettingsSemantics(unittest.TestCase):
    def setUp(self) -> None:
        self.dev = MemoryDevice.from_backup_dir(BACKUP_DIR)

    def test_lighting_color_clears_rainbow_unless_explicit(self) -> None:
        # In backup, volcano (0x07, preset 6) has rainbow=1
        prof1 = parse_profile_dict({"lighting": {"mode": "volcano", "color": "#00ffcc"}})
        apply_profile(self.dev, prof1)
        data = self.dev.read_table(0x12)
        rec = data[6 * 16 : 7 * 16]
        self.assertEqual(rec[0], 0x07)
        self.assertEqual(rec[1:4], b"\x00\xff\xcc")
        self.assertEqual(rec[8], 0)
        self.assertEqual(rec[14:16], b"\xaa\x55")
        self.assertEqual(data[1088:1104], rec)

        # Explicit rainbow=True keeps rainbow=1 even with color
        prof2 = parse_profile_dict(
            {"lighting": {"mode": "volcano", "color": "#112233", "rainbow": True}}
        )
        apply_profile(self.dev, prof2)
        data = self.dev.read_table(0x12)
        self.assertEqual(data[1088 + 8], 1)
        self.assertEqual(data[6 * 16 + 8], 1)

    def test_per_key_bases_and_auto_activate(self) -> None:
        # base = "keep" preserves W/A/S/D (#ffffff) from backup and adds slot 0
        static_before = bytes(self.dev.read_table(0x12)[0:16])
        prof_keep = parse_profile_dict(
            {
                "lighting": {
                    "brightness": 4,
                    "per_key": {"base": "keep", "keys": {"slot0": "#123456"}},
                }
            }
        )
        apply_profile(self.dev, prof_keep)
        data = self.dev.read_table(0x12)
        # Mode omitted + per_key present -> auto-activates user mode (0x80) with brightness=4
        self.assertEqual(data[1088], 0x80)
        self.assertEqual(data[1088 + 9], 4)
        self.assertEqual(data[304:320], data[1088:1104])
        # Static preset was NOT clobbered
        self.assertEqual(bytes(data[0:16]), static_before)
        # W (39) preserved, slot 0 updated
        self.assertEqual(data[512 + 39 * 4 : 512 + 39 * 4 + 4], b"\x80\xff\xff\xff")
        self.assertEqual(data[512 : 516], b"\x80\x12\x34\x56")

        # base = "#112233" fills all 144 slots, "off" clears W
        prof_fill = parse_profile_dict(
            {
                "lighting": {
                    "per_key": {
                        "base": "#112233",
                        "brightness": 6,
                        "keys": {"W": "off", "D": "#ff0000"},
                    }
                }
            }
        )
        apply_profile(self.dev, prof_fill)
        data = self.dev.read_table(0x12)
        self.assertEqual(data[1088 + 9], 6)
        self.assertEqual(data[512 + 39 * 4 : 512 + 39 * 4 + 4], b"\x80\x00\x00\x00")
        self.assertEqual(data[512 + 58 * 4 : 512 + 58 * 4 + 4], b"\x80\xff\x00\x00")
        self.assertEqual(data[512 + 10 * 4 : 512 + 10 * 4 + 4], b"\x80\x11\x22\x33")

        # base = "clear" turns all 144 slots off except specified keys
        prof_clear = parse_profile_dict(
            {"lighting": {"per_key": {"base": "clear", "keys": {"A": "#00ff00"}}}}
        )
        apply_profile(self.dev, prof_clear)
        data = self.dev.read_table(0x12)
        self.assertEqual(data[512 + 56 * 4 : 512 + 56 * 4 + 4], b"\x80\x00\xff\x00")
        self.assertEqual(data[512 + 10 * 4 : 512 + 10 * 4 + 4], b"\x80\x00\x00\x00")

    def test_keymap_keep_vs_default_and_shorthand(self) -> None:
        # Shorthand flat dict -> base = "keep", leaves M2..CUT intact
        prof_keep = parse_profile_dict({"keymap": {"top": {"M1": "f21"}}})
        apply_profile(self.dev, prof_keep)
        top = self.dev.read_table(0x10)
        self.assertEqual(bytes(top[17 * 4 : 17 * 4 + 4]), parse_key_spec("f21"))
        self.assertEqual(bytes(top[35 * 4 : 35 * 4 + 4]), parse_key_spec("f14"))
        self.assertEqual(bytes(top[638:640]), b"\xaa\x55")

        # base = "default" resets all unspecified slots to 00000000
        prof_def = parse_profile_dict(
            {"keymap": {"top": {"base": "default", "bindings": {"M1": "f22"}}}}
        )
        apply_profile(self.dev, prof_def)
        top = self.dev.read_table(0x10)
        self.assertEqual(bytes(top[17 * 4 : 17 * 4 + 4]), parse_key_spec("f22"))
        self.assertEqual(bytes(top[35 * 4 : 35 * 4 + 4]), b"\x00\x00\x00\x00")
        self.assertEqual(bytes(top[638:640]), b"\xaa\x55")

    def test_settings_raw_hex_and_byte_overrides_preserve_tail(self) -> None:
        # 128 hex chars with bogus tail still preserves aa55
        prof = parse_profile_dict(
            {
                "settings": {
                    "raw_hex": ("01" * 62) + "0000",
                    "bytes": {"0": 0x42, "61": 0x99},
                }
            }
        )
        apply_profile(self.dev, prof)
        st = self.dev.read_table(0x16)
        self.assertEqual(st[0], 0x42)
        self.assertEqual(st[1], 0x01)
        self.assertEqual(st[61], 0x99)
        self.assertEqual(bytes(st[62:64]), b"\xaa\x55")


class TestExportAndRoundTrip(unittest.TestCase):
    def test_export_toml_and_json_roundtrip_zero_writes_from_backups(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUP_DIR)
        exported = export_profile_dict(dev)
        # Settings in backup are all zeros -> omitted by default
        self.assertNotIn("settings", exported)
        self.assertIn("lighting", exported)
        self.assertIn("wheel", exported)
        self.assertIn("keymap", exported)
        self.assertIn("top", exported["keymap"])
        self.assertIn("fn", exported["keymap"])

        # TOML round-trip -> 0 changes / 0 writes
        toml_text = dump_profile_toml(exported)
        reloaded_toml = tomllib.loads(toml_text)
        self.assertEqual(reloaded_toml, exported)
        prof_toml = parse_profile_dict(reloaded_toml)
        dev.writes.clear()
        plan = plan_profile(dev, prof_toml)
        self.assertFalse(plan.has_changes, format_plan(plan))
        res = apply_profile(dev, prof_toml)
        self.assertEqual(dev.writes, [])
        self.assertEqual(res.written_tables, [])

        # JSON round-trip -> 0 changes / 0 writes
        json_text = dump_profile_json(exported)
        reloaded_json = json.loads(json_text)
        self.assertEqual(reloaded_json, exported)
        prof_json = parse_profile_dict(reloaded_json)
        plan_json = plan_profile(dev, prof_json)
        self.assertFalse(plan_json.has_changes, format_plan(plan_json))

    def test_export_roundtrip_user_mode_and_nonzero_settings(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUP_DIR)
        # Put device into user mode, wheel func 4, and non-zero settings
        setup = parse_profile_dict(
            {
                "lighting": {
                    "brightness": 3,
                    "per_key": {"base": "clear", "keys": {"W": "#ff00aa", "10": "#00ff11"}},
                },
                "wheel": {"4": {"func": 4, "color": "#abcdef"}},
                "settings": {"bytes": {"5": 0xAB}},
            }
        )
        apply_profile(dev, setup)
        dev.writes.clear()

        exported = export_profile_dict(dev)
        self.assertIn("settings", exported)
        self.assertEqual(exported["lighting"]["mode"], "user")
        self.assertTrue(exported["lighting"]["per_key"]["activate"])
        self.assertEqual(exported["wheel"]["4"]["func"], "hscroll")

        toml_text = dump_profile_toml(exported)
        reloaded = tomllib.loads(toml_text)
        self.assertEqual(reloaded, exported)
        prof = parse_profile_dict(reloaded)
        plan = plan_profile(dev, prof)
        self.assertFalse(plan.has_changes, format_plan(plan))
        apply_profile(dev, prof)
        self.assertEqual(dev.writes, [])

    def test_export_table_subset(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUP_DIR)
        exported = export_profile_dict(dev, tables=["wheel"])
        self.assertEqual(dev.reads, [0x24])
        self.assertEqual(list(exported.keys()), ["wheel"])

    def test_wheel_modes_4_and_5_parse_format_and_profile_roundtrip(self) -> None:
        for alias in ("hscroll", "horizontal-scroll", "horizontal_scroll", "horiz-scroll", "func4", "4", 4):
            self.assertEqual(parse_wheel_func(alias), 4, f"alias={alias!r}")
        for alias in (
            "backlight",
            "kb-brightness",
            "kbd-brightness",
            "keyboard-brightness",
            "keyboard-backlight",
            "func5",
            "5",
            5,
        ):
            self.assertEqual(parse_wheel_func(alias), 5, f"alias={alias!r}")
        self.assertEqual(WHEEL_NAMES[4], "hscroll")
        self.assertEqual(WHEEL_NAMES[5], "backlight")

        dev = MemoryDevice.from_backup_dir(BACKUP_DIR)
        prof = parse_profile_dict(
            {
                "wheel": {
                    "1": {"func": "horizontal-scroll", "color": "#11aa22"},
                    "2": {"func": "kb-brightness", "color": "#ff8800"},
                    "3": {"func": "func4", "color": "#00ccff"},
                    "4": {"func": "keyboard-backlight", "color": "#aa00ff"},
                }
            }
        )
        res = apply_profile(dev, prof)
        self.assertEqual(res.written_tables, ["wheel"])
        wheel_bytes = bytes(dev.read_table(0x24))
        self.assertEqual(wheel_bytes[0], 4)
        self.assertEqual(wheel_bytes[4], 5)
        self.assertEqual(wheel_bytes[8], 4)
        self.assertEqual(wheel_bytes[12], 5)

        exported = export_profile_dict(dev, tables=["wheel"])
        self.assertEqual(exported["wheel"]["1"]["func"], "hscroll")
        self.assertEqual(exported["wheel"]["2"]["func"], "backlight")
        self.assertEqual(exported["wheel"]["3"]["func"], "hscroll")
        self.assertEqual(exported["wheel"]["4"]["func"], "backlight")

        toml_text = dump_profile_toml(exported)
        self.assertIn('func = "hscroll"', toml_text)
        self.assertIn('func = "backlight"', toml_text)
        reloaded = parse_profile_dict(tomllib.loads(toml_text))
        dev.writes.clear()
        self.assertFalse(plan_profile(dev, reloaded).has_changes)
        apply_profile(dev, reloaded)
        self.assertEqual(dev.writes, [])


class TestProfileCLI(unittest.TestCase):
    def _build_parser(self) -> argparse.ArgumentParser:
        ap = argparse.ArgumentParser()
        sub = ap.add_subparsers(dest="cmd", required=True)
        register_subcommand(sub)
        return ap

    def test_cli_validate_diff_apply_export(self) -> None:
        ap = self._build_parser()
        dev = MemoryDevice.from_backup_dir(BACKUP_DIR)

        # validate (offline, dev=None)
        args = ap.parse_args(["profile", "validate", str(EXAMPLE_PROFILE)])
        self.assertFalse(profile_needs_device(args))
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = cmd_profile(None, args)
        self.assertEqual(rc, 0)
        self.assertIn("Valid profile", buf.getvalue())

        # diff (0 writes)
        args = ap.parse_args(["profile", "diff", str(EXAMPLE_PROFILE)])
        self.assertTrue(profile_needs_device(args))
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = cmd_profile(dev, args)
        self.assertEqual(rc, 0)
        self.assertEqual(dev.writes, [])
        self.assertIn("0 tables to flash", buf.getvalue())

        # apply --dry-run and real apply with a changed profile
        with tempfile.TemporaryDirectory() as tmp:
            changed_path = pathlib.Path(tmp) / "change.toml"
            changed_path.write_text('[wheel.1]\ncolor = "#00ff00"\n', encoding="utf-8")

            args_dry = ap.parse_args(["profile", "apply", str(changed_path), "--dry-run"])
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cmd_profile(dev, args_dry)
            self.assertEqual(rc, 0)
            self.assertEqual(dev.writes, [])
            self.assertIn("Dry run complete", buf.getvalue())

            args_apply = ap.parse_args(["profile", "apply", str(changed_path)])
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cmd_profile(dev, args_apply)
            self.assertEqual(rc, 0)
            self.assertEqual([op for op, _ in dev.writes], [0x25])
            self.assertIn("flashed 1 table(s) (wheel)", buf.getvalue())

            # export to file and verify round-trip diff == 0
            out_toml = pathlib.Path(tmp) / "exported.toml"
            args_exp = ap.parse_args(["profile", "export", "--format", "toml", "-o", str(out_toml)])
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cmd_profile(dev, args_exp)
            self.assertEqual(rc, 0)
            self.assertTrue(out_toml.exists())

            prof_exp = load_profile(out_toml)
            self.assertFalse(plan_profile(dev, prof_exp).has_changes)

    def test_corrupt_active_mode_id_rejected_and_atomic_export(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUP_DIR)
        dev._tables[TABLES["lighting"].read_op][1088] = 0x25

        # plan_profile with per_key activate=False preserves corrupt 1088 -> _diff_lighting rejects it
        prof_pk = parse_profile_dict(
            {"lighting": {"per_key": {"base": "keep", "activate": False, "keys": {"W": "#112233"}}}}
        )
        with self.assertRaises(ValueError):
            plan_profile(dev, prof_pk)

        # export_profile_dict also rejects corrupt data[1088]
        with self.assertRaises(ValueError):
            export_profile_dict(dev, tables=["lighting"])

        # apply_profile pre-flight rejects corrupt target table before flashing earlier tables
        dev2 = MemoryDevice.from_backup_dir(BACKUP_DIR)
        dev2._tables[TABLES["lighting"].read_op][320] = 0xFF  # bad padding
        prof_multi = parse_profile_dict(
            {"wheel": {"1": {"color": "#112233"}}, "lighting": {"mode": "static", "color": "#223344"}}
        )
        with self.assertRaises(ValueError):
            apply_profile(dev2, prof_multi)
        self.assertEqual(dev2.writes, [])

        # export -o uses atomic_write_text (fsync + replace)
        ap = self._build_parser()
        dev_ok = MemoryDevice.from_backup_dir(BACKUP_DIR)
        with tempfile.TemporaryDirectory() as tmp:
            out_toml = pathlib.Path(tmp) / "atomic_export.toml"
            args_exp = ap.parse_args(["profile", "export", "-o", str(out_toml)])
            buf = io.StringIO()
            with mock.patch("c989m.protocol.os.fsync", wraps=os.fsync) as m_fsync, \
                 contextlib.redirect_stdout(buf):
                rc = cmd_profile(dev_ok, args_exp)
            self.assertEqual(rc, 0)
            m_fsync.assert_called_once()
            self.assertTrue(out_toml.is_file())


if __name__ == "__main__":
    unittest.main()
