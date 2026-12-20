"""Offline unit tests for c989m.keymap physical matrix and LED layout."""

from __future__ import annotations

import argparse
import contextlib
import dataclasses
import io
import pathlib
import unittest

from c989m import keymap

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUPS_DIR = REPO_ROOT / "backups"


class TestKeymapAnchorsAndIntegrity(unittest.TestCase):
    def test_constants_and_clean_slot_info_schema(self) -> None:
        self.assertEqual(keymap.KEYMAP_SLOTS, 159)
        self.assertEqual(keymap.LED_SLOTS, 144)
        self.assertEqual(keymap.MATRIX_COLS, 18)
        self.assertEqual(len(keymap.KEYMAP_SLOTS_INFO), 114)
        self.assertEqual(len(keymap.LED_SLOTS_INFO), 114)

        field_names = tuple(f.name for f in dataclasses.fields(keymap.SlotInfo))
        self.assertEqual(field_names, ("slot", "name", "row", "col", "section", "aliases"))

    def test_left_column_and_macro_hardware_anchors(self) -> None:
        expected = {
            "M1": 17,
            "M2": 35,
            "M3": 53,
            "M4": 71,
            "SELECT_ALL": 90,
            "COPY": 18,
            "PASTE": 36,
            "CUT": 54,
        }
        for name, slot in expected.items():
            self.assertEqual(keymap.KEYMAP_NAME_TO_SLOT[name], slot)
            self.assertEqual(keymap.KEYMAP_SLOT_TO_NAME[slot], name)
            info = keymap.KEYMAP_SLOTS_INFO[slot]
            self.assertEqual(info.name, name)
            self.assertEqual((info.row, info.col), divmod(slot, 18))

    def test_non_obvious_led_and_matrix_coordinates(self) -> None:
        anchors = {
            "KP_7": 50,
            "KP_8": 51,
            "KP_9": 52,
            "BACKSLASH": 67,
            "ENTER": 85,
            "LSPACE": 94,
            "LEFT": 99,
            "DOWN": 100,
            "UP": 101,
            "RIGHT": 102,
            "RSPACE": 109,
        }
        for name, slot in anchors.items():
            self.assertEqual(keymap.KEYMAP_NAME_TO_SLOT[name], slot)
            self.assertEqual(keymap.KEYMAP_SLOT_TO_NAME[slot], name)
            self.assertEqual(keymap.LED_NAME_TO_SLOT[name], slot)
            self.assertEqual(keymap.LED_SLOT_TO_NAME[slot], name)
            info = keymap.LED_SLOTS_INFO[slot]
            self.assertEqual(info.name, name)
            self.assertEqual((info.row, info.col), divmod(slot, 18))

    def test_uniqueness_bounds_and_consistency(self) -> None:
        # Keymap bijection & bounds
        self.assertEqual(len(keymap.KEYMAP_NAME_TO_SLOT), len(keymap.KEYMAP_SLOT_TO_NAME))
        self.assertEqual(len(keymap.KEYMAP_NAME_TO_SLOT), len(keymap.KEYMAP_SLOTS_INFO))
        for name, slot in keymap.KEYMAP_NAME_TO_SLOT.items():
            self.assertGreaterEqual(slot, 0)
            self.assertLess(slot, keymap.KEYMAP_SLOTS)
            self.assertEqual(keymap.KEYMAP_SLOT_TO_NAME[slot], name)
            info = keymap.KEYMAP_SLOTS_INFO[slot]
            self.assertEqual(info.slot, slot)
            self.assertEqual(info.name, name)
            self.assertEqual((info.row, info.col), divmod(slot, keymap.MATRIX_COLS))

        # LED bijection & bounds
        self.assertEqual(len(keymap.LED_NAME_TO_SLOT), len(keymap.LED_SLOT_TO_NAME))
        self.assertEqual(len(keymap.LED_NAME_TO_SLOT), len(keymap.LED_SLOTS_INFO))
        for name, slot in keymap.LED_NAME_TO_SLOT.items():
            self.assertGreaterEqual(slot, 0)
            self.assertLess(slot, keymap.LED_SLOTS)
            self.assertEqual(keymap.LED_SLOT_TO_NAME[slot], name)
            info = keymap.LED_SLOTS_INFO[slot]
            self.assertEqual(info.slot, slot)
            self.assertEqual(info.name, name)
            self.assertEqual((info.row, info.col), divmod(slot, keymap.MATRIX_COLS))

    def test_alias_integrity(self) -> None:
        for alias, canonical in keymap.KEYMAP_ALIASES.items():
            self.assertEqual(alias, alias.upper())
            self.assertIn(canonical, keymap.KEYMAP_NAME_TO_SLOT)
            self.assertNotIn(alias, keymap.KEYMAP_NAME_TO_SLOT)
            self.assertEqual(
                keymap.resolve_key_slot(alias),
                keymap.KEYMAP_NAME_TO_SLOT[canonical],
            )
        for alias, canonical in keymap.LED_ALIASES.items():
            self.assertEqual(alias, alias.upper())
            self.assertIn(canonical, keymap.LED_NAME_TO_SLOT)
            self.assertNotIn(alias, keymap.LED_NAME_TO_SLOT)
            self.assertEqual(
                keymap.resolve_led_slot(alias),
                keymap.LED_NAME_TO_SLOT[canonical],
            )


class TestBackupCrossCheck(unittest.TestCase):
    def test_fn_0x26_every_occupied_slot_is_mapped(self) -> None:
        fn_path = BACKUPS_DIR / "fn_0x26.bin"
        self.assertTrue(fn_path.exists(), f"Missing backup file: {fn_path}")
        raw = fn_path.read_bytes()
        self.assertEqual(len(raw), 640)

        occupied_slots: list[int] = []
        for slot in range(keymap.KEYMAP_SLOTS):
            entry = raw[slot * 4 : slot * 4 + 4]
            if entry != b"\x00\x00\x00\x00":
                occupied_slots.append(slot)
                self.assertIn(
                    slot,
                    keymap.KEYMAP_SLOT_TO_NAME,
                    f"Occupied fn_0x26.bin slot {slot} ({entry.hex()}) is not mapped!",
                )

        self.assertEqual(len(occupied_slots), 101)

        expected_consumer = {
            2: ("F1", bytes([0x03, 0x83, 0x01, 0x00])),
            3: ("F2", bytes([0x03, 0xCD, 0x00, 0x00])),
            4: ("F3", bytes([0x03, 0xB7, 0x00, 0x00])),
            5: ("F4", bytes([0x03, 0xB6, 0x00, 0x00])),
            6: ("F5", bytes([0x03, 0xB5, 0x00, 0x00])),
        }
        for slot, (name, expected_bytes) in expected_consumer.items():
            self.assertEqual(raw[slot * 4 : slot * 4 + 4], expected_bytes)
            self.assertEqual(keymap.KEYMAP_SLOT_TO_NAME[slot], name)

        # HID 0x47 (SCRLK) @ slot 112 (PRTSC) and HID 0x49 (INSERT) @ slot 115 (PAUSE)
        self.assertEqual(raw[112 * 4 : 112 * 4 + 4], b"\x02\x00\x47\x00")
        self.assertEqual(raw[115 * 4 : 115 * 4 + 4], b"\x02\x00\x49\x00")
        self.assertEqual(keymap.resolve_key_slot("fn_scrlk"), 112)
        self.assertEqual(keymap.resolve_key_slot("fn_insert"), 115)
        self.assertEqual(keymap.resolve_key_slot("prtsc"), 112)
        self.assertEqual(keymap.resolve_key_slot("scrlk"), 113)
        self.assertEqual(keymap.resolve_key_slot("pause"), 115)
        self.assertEqual(keymap.resolve_key_slot("insert"), 116)

    def test_top_0x10_overrides_match_mapped_slots(self) -> None:
        raw = (BACKUPS_DIR / "top_0x10.bin").read_bytes()
        self.assertEqual(len(raw), 640)
        overridden = {
            slot
            for slot in range(keymap.KEYMAP_SLOTS)
            if raw[slot * 4 : slot * 4 + 4] != b"\x00\x00\x00\x00"
        }
        self.assertEqual(overridden, {17, 18, 35, 36, 53, 54, 71, 90})
        for slot in overridden:
            self.assertIn(slot, keymap.KEYMAP_SLOTS_INFO)

    def test_lighting_0x12_lit_leds_match_wasd(self) -> None:
        raw = (BACKUPS_DIR / "lighting_0x12.bin").read_bytes()
        self.assertEqual(len(raw), 1152)
        lit = {
            slot
            for slot in range(keymap.LED_SLOTS)
            if raw[512 + slot * 4 + 1 : 512 + slot * 4 + 4] != b"\x00\x00\x00"
        }
        self.assertEqual(lit, {39, 56, 57, 58})
        self.assertEqual(
            [keymap.LED_SLOT_TO_NAME[s] for s in sorted(lit)],
            ["W", "A", "S", "D"],
        )


class TestResolutionAndFormatting(unittest.TestCase):
    def test_resolve_key_slot_variants(self) -> None:
        self.assertEqual(keymap.resolve_key_slot("M1"), 17)
        self.assertEqual(keymap.resolve_key_slot("m1"), 17)
        self.assertEqual(keymap.resolve_key_slot("select-all"), 90)
        self.assertEqual(keymap.resolve_key_slot("SELECT_ALL"), 90)
        self.assertEqual(keymap.resolve_key_slot("select all"), 90)
        self.assertEqual(keymap.resolve_key_slot("escape"), 1)
        self.assertEqual(keymap.resolve_key_slot("page-up"), 118)
        self.assertEqual(keymap.resolve_key_slot("page-down"), 121)
        self.assertEqual(keymap.resolve_key_slot("backspace"), 103)
        self.assertEqual(keymap.resolve_key_slot("rspace"), 109)
        self.assertEqual(keymap.resolve_key_slot("lfn"), 72)
        self.assertEqual(keymap.resolve_key_slot("rfn"), 96)
        self.assertEqual(keymap.resolve_key_slot("kp-enter"), 106)
        self.assertEqual(keymap.resolve_key_slot("kp_7"), 50)
        self.assertEqual(keymap.resolve_key_slot("kp_8"), 51)
        self.assertEqual(keymap.resolve_key_slot("kp_9"), 52)
        self.assertEqual(keymap.resolve_key_slot("backslash"), 67)
        self.assertEqual(keymap.resolve_key_slot("enter"), 85)
        self.assertEqual(keymap.resolve_key_slot("left"), 99)
        self.assertEqual(keymap.resolve_key_slot("down"), 100)
        self.assertEqual(keymap.resolve_key_slot("up"), 101)
        self.assertEqual(keymap.resolve_key_slot("right"), 102)
        self.assertEqual(keymap.resolve_key_slot("slot17"), 17)
        self.assertEqual(keymap.resolve_key_slot("SLOT_17"), 17)
        self.assertEqual(keymap.resolve_key_slot("17"), 17)
        self.assertEqual(keymap.resolve_key_slot("0x11"), 17)
        self.assertEqual(keymap.resolve_key_slot(158), 158)
        self.assertEqual(keymap.resolve_key_slot(0), 0)

    def test_resolve_key_slot_errors(self) -> None:
        for bad in (-1, 159, 999, "159", "-1", "slot159", "slot-1", "", "   ", "NOT_A_KEY", True, False):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    keymap.resolve_key_slot(bad)  # type: ignore[arg-type]

    def test_resolve_led_slot_variants_and_errors(self) -> None:
        self.assertEqual(keymap.resolve_led_slot("W"), 39)
        self.assertEqual(keymap.resolve_led_slot("w"), 39)
        self.assertEqual(keymap.resolve_led_slot("slot39"), 39)
        self.assertEqual(keymap.resolve_led_slot("select-all"), 90)
        self.assertEqual(keymap.resolve_led_slot(143), 143)
        self.assertEqual(keymap.resolve_led_slot(0), 0)

        for bad in (-1, 144, 158, "144", "slot144", "NOPE", True):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    keymap.resolve_led_slot(bad)  # type: ignore[arg-type]

    def test_labels_info_and_list_slots(self) -> None:
        self.assertEqual(keymap.key_slot_label(17), "M1")
        self.assertEqual(keymap.key_slot_label(0), "slot0")
        self.assertEqual(keymap.led_slot_label(39), "W")
        self.assertEqual(keymap.led_slot_label(140), "slot140")

        info = keymap.get_key_info("m1")
        self.assertIsNotNone(info)
        assert info is not None
        self.assertEqual(info.slot, 17)
        self.assertIsNone(keymap.get_key_info(0))
        self.assertIsNone(keymap.get_key_info("nonexistent"))

        led_info = keymap.get_led_info("w")
        self.assertIsNotNone(led_info)
        assert led_info is not None
        self.assertEqual(led_info.slot, 39)
        self.assertEqual(led_info.section, "alpha")
        self.assertIsNone(keymap.get_led_info(150))

        km_all = keymap.list_slots("keymap")
        led_all = keymap.list_slots("led")
        self.assertEqual(len(km_all), 114)
        self.assertEqual(len(led_all), 114)
        self.assertTrue(
            {
                "W",
                "A",
                "S",
                "D",
                "RSPACE",
                "LFN",
                "RFN",
                "BACKSPACE",
                "KP_7",
                "KP_8",
                "KP_9",
                "BACKSLASH",
                "ENTER",
                "LEFT",
                "DOWN",
                "UP",
                "RIGHT",
            }.issubset({it.name for it in led_all})
        )

        with self.assertRaises(ValueError):
            keymap.list_slots("invalid")

    def test_format_matrix_report(self) -> None:
        rep_both = keymap.format_matrix_report("both")
        self.assertIn("Keymap Matrix", rep_both)
        self.assertIn("Per-Key LED Matrix", rep_both)
        self.assertIn("M1", rep_both)
        self.assertIn("SELECT_ALL", rep_both)
        self.assertIn("ALIASES", rep_both)

        rep_grid = keymap.format_matrix_report("keymap", grid=True)
        self.assertIn("r0:", rep_grid)
        self.assertIn("M1", rep_grid)
        self.assertIn("F1", rep_grid)
        self.assertIn("F6", rep_grid)

        rep_led_grid = keymap.format_matrix_report("led", grid=True)
        for key_name in ("W", "A", "S", "D"):
            self.assertIn(key_name, rep_led_grid)

        with self.assertRaises(ValueError):
            keymap.format_matrix_report("other")

    def test_cli_subcommand_offline(self) -> None:
        ap = argparse.ArgumentParser()
        sub = ap.add_subparsers(dest="cmd", required=True)
        keymap.register_subcommand(sub)

        # Removed --status flag must be rejected
        err_buf = io.StringIO()
        with contextlib.redirect_stderr(err_buf):
            with self.assertRaises(SystemExit):
                ap.parse_args(["keys", "--status", "all"])

        # Table output with dev=None
        args = ap.parse_args(["keys", "--kind", "keymap"])
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            keymap.cmd_keys(None, args)
        out = buf.getvalue()
        self.assertIn("M1", out)
        self.assertIn("Mapped: 114", out)

        # Grid output
        args = ap.parse_args(["keys", "--kind", "led", "--grid"])
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            keymap.cmd_keys(None, args)
        self.assertIn("ESC", buf.getvalue())

        # Lookup output
        args = ap.parse_args(["keys", "--lookup", "select-all"])
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            keymap.cmd_keys(None, args)
        out = buf.getvalue()
        self.assertIn("slot 90", out)
        self.assertIn("SELECT_ALL", out)
        self.assertIn("keymap:", out)
        self.assertIn("led:", out)

        # Lookup unmapped valid slot
        args = ap.parse_args(["keys", "--lookup", "slot0"])
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            keymap.cmd_keys(None, args)
        self.assertIn("(unmapped)", buf.getvalue())

        # Lookup unknown raises ValueError
        args = ap.parse_args(["keys", "--lookup", "definitely_unknown"])
        with self.assertRaises(ValueError):
            keymap.cmd_keys(None, args)


if __name__ == "__main__":
    unittest.main()
