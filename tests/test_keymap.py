"""Offline unit tests for c989m.keymap physical matrix and LED layout."""

from __future__ import annotations

import argparse
import contextlib
import io
import pathlib
import unittest

from c989m import keymap

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUPS_DIR = REPO_ROOT / "backups"


class TestKeymapAnchorsAndIntegrity(unittest.TestCase):
    def test_constants(self) -> None:
        self.assertEqual(keymap.KEYMAP_SLOTS, 159)
        self.assertEqual(keymap.LED_SLOTS, 144)
        self.assertEqual(keymap.MATRIX_COLS, 18)

    def test_verified_keymap_hardware_anchors(self) -> None:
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
            self.assertEqual(keymap.KEYMAP_SLOT_STATUS[slot], "verified")
            info = keymap.KEYMAP_SLOTS_INFO[slot]
            self.assertEqual(info.name, name)
            self.assertEqual(info.status, "verified")
            self.assertEqual((info.row, info.col), divmod(slot, 18))

    def test_verified_led_hardware_anchors(self) -> None:
        # 9 corrected live-probed matrix positions
        corrected = {
            "KP_7": (50, "verified"),
            "KP_8": (51, "verified"),
            "KP_9": (52, "verified"),
            "BACKSLASH": (67, "verified"),
            "ENTER": (85, "verified"),
            "LEFT": (99, "verified"),
            "DOWN": (100, "verified"),
            "UP": (101, "verified"),
            "RIGHT": (102, "verified"),
        }
        for name, (slot, expected_status) in corrected.items():
            self.assertEqual(keymap.KEYMAP_NAME_TO_SLOT[name], slot)
            self.assertEqual(keymap.KEYMAP_SLOT_TO_NAME[slot], name)
            self.assertEqual(keymap.LED_NAME_TO_SLOT[name], slot)
            self.assertEqual(keymap.LED_SLOT_TO_NAME[slot], name)
            self.assertEqual(keymap.LED_SLOT_STATUS[slot], expected_status)
            info = keymap.LED_SLOTS_INFO[slot]
            self.assertEqual(info.name, name)
            self.assertEqual(info.status, expected_status)
            self.assertEqual((info.row, info.col), divmod(slot, 18))

        # All 114 / 114 LED slots are hardware-verified (0 inferred)
        verified_leds = {s for s, st in keymap.LED_SLOT_STATUS.items() if st == "verified"}
        inferred_leds = {s for s, st in keymap.LED_SLOT_STATUS.items() if st == "inferred"}
        self.assertEqual(len(verified_leds), 114)
        self.assertEqual(inferred_leds, set())
        self.assertEqual(keymap.LED_SLOT_TO_NAME[99], "LEFT")
        self.assertEqual(verified_leds | inferred_leds, set(keymap.LED_SLOTS_INFO.keys()))

    def test_uniqueness_bounds_and_consistency(self) -> None:
        # Keymap bijection & bounds
        self.assertEqual(len(keymap.KEYMAP_NAME_TO_SLOT), len(keymap.KEYMAP_SLOT_TO_NAME))
        self.assertEqual(len(keymap.KEYMAP_NAME_TO_SLOT), len(keymap.KEYMAP_SLOTS_INFO))
        self.assertEqual(len(keymap.KEYMAP_NAME_TO_SLOT), len(keymap.KEYMAP_SLOT_STATUS))
        for name, slot in keymap.KEYMAP_NAME_TO_SLOT.items():
            self.assertGreaterEqual(slot, 0)
            self.assertLess(slot, keymap.KEYMAP_SLOTS)
            self.assertEqual(keymap.KEYMAP_SLOT_TO_NAME[slot], name)
            info = keymap.KEYMAP_SLOTS_INFO[slot]
            self.assertEqual(info.slot, slot)
            self.assertEqual(info.name, name)
            self.assertEqual((info.row, info.col), divmod(slot, keymap.MATRIX_COLS))
            self.assertIn(info.status, ("verified", "inferred"))
            self.assertEqual(keymap.KEYMAP_SLOT_STATUS[slot], info.status)

        # LED bijection & bounds
        self.assertEqual(len(keymap.LED_NAME_TO_SLOT), len(keymap.LED_SLOT_TO_NAME))
        self.assertEqual(len(keymap.LED_NAME_TO_SLOT), len(keymap.LED_SLOTS_INFO))
        self.assertEqual(len(keymap.LED_NAME_TO_SLOT), len(keymap.LED_SLOT_STATUS))
        for name, slot in keymap.LED_NAME_TO_SLOT.items():
            self.assertGreaterEqual(slot, 0)
            self.assertLess(slot, keymap.LED_SLOTS)
            self.assertEqual(keymap.LED_SLOT_TO_NAME[slot], name)
            info = keymap.LED_SLOTS_INFO[slot]
            self.assertEqual(info.slot, slot)
            self.assertEqual(info.name, name)
            self.assertEqual((info.row, info.col), divmod(slot, keymap.MATRIX_COLS))
            self.assertIn(info.status, ("verified", "inferred"))
            self.assertEqual(keymap.LED_SLOT_STATUS[slot], info.status)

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

        # Sanity check: fn_0x26.bin has 101 non-zero slots
        self.assertEqual(len(occupied_slots), 101)

        # Functional Fn mappings proven by fn_0x26.bin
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
            self.assertEqual(keymap.KEYMAP_SLOT_STATUS[slot], "verified")

        # HID 0x47 (SCRLK) @ slot 112 (PRTSC) and HID 0x49 (INSERT) @ slot 115 (PAUSE)
        self.assertEqual(raw[112 * 4 : 112 * 4 + 4], b"\x02\x00\x47\x00")
        self.assertEqual(raw[115 * 4 : 115 * 4 + 4], b"\x02\x00\x49\x00")
        self.assertEqual(keymap.resolve_key_slot("fn_scrlk"), 112)
        self.assertEqual(keymap.resolve_key_slot("fn_insert"), 115)
        self.assertEqual(keymap.resolve_key_slot("prtsc"), 112)
        self.assertEqual(keymap.resolve_key_slot("scrlk"), 113)
        self.assertEqual(keymap.resolve_key_slot("pause"), 115)
        self.assertEqual(keymap.resolve_key_slot("insert"), 116)

    def test_top_0x10_overrides_match_verified_slots(self) -> None:
        raw = (BACKUPS_DIR / "top_0x10.bin").read_bytes()
        self.assertEqual(len(raw), 640)
        overridden = {
            slot
            for slot in range(keymap.KEYMAP_SLOTS)
            if raw[slot * 4 : slot * 4 + 4] != b"\x00\x00\x00\x00"
        }
        self.assertEqual(overridden, {17, 18, 35, 36, 53, 54, 71, 90})
        for slot in overridden:
            self.assertEqual(keymap.KEYMAP_SLOT_STATUS[slot], "verified")

    def test_lighting_0x12_lit_leds_match_verified_wasd(self) -> None:
        raw = (BACKUPS_DIR / "lighting_0x12.bin").read_bytes()
        self.assertEqual(len(raw), 1152)
        lit = {
            slot
            for slot in range(keymap.LED_SLOTS)
            if raw[512 + slot * 4 + 1 : 512 + slot * 4 + 4] != b"\x00\x00\x00"
        }
        self.assertEqual(lit, {39, 56, 57, 58})
        for slot in lit:
            self.assertEqual(keymap.LED_SLOT_STATUS[slot], "verified")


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
        self.assertEqual(led_info.status, "verified")
        self.assertIsNone(keymap.get_led_info(150))

        km_all = keymap.list_slots("keymap")
        km_ver = keymap.list_slots("keymap", status="verified")
        km_inf = keymap.list_slots("keymap", status="inferred")
        self.assertEqual(len(km_all), len(km_ver) + len(km_inf))
        self.assertEqual(len(km_ver), 13)  # 8 left-column + F1..F5

        led_ver = keymap.list_slots("led", status="verified")
        led_inf = keymap.list_slots("led", status="inferred")
        self.assertEqual(len(led_ver), 114)
        self.assertEqual(led_inf, [])
        self.assertTrue({"W", "A", "S", "D", "RSPACE", "LFN", "RFN", "BACKSPACE", "KP_7", "KP_8", "KP_9", "BACKSLASH", "ENTER", "LEFT", "DOWN", "UP", "RIGHT"}.issubset({it.name for it in led_ver}))

        with self.assertRaises(ValueError):
            keymap.list_slots("invalid")
        with self.assertRaises(ValueError):
            keymap.list_slots("keymap", status="bogus")

    def test_format_matrix_report(self) -> None:
        rep_both = keymap.format_matrix_report("both")
        self.assertIn("Keymap Matrix", rep_both)
        self.assertIn("Per-Key LED Matrix", rep_both)
        self.assertIn("M1", rep_both)
        self.assertIn("SELECT_ALL", rep_both)

        rep_grid = keymap.format_matrix_report("keymap", grid=True, status="verified")
        self.assertIn("r0:", rep_grid)
        self.assertIn("M1*", rep_grid)
        self.assertIn("F1*", rep_grid)
        self.assertNotIn("F6", rep_grid)

        rep_led_grid = keymap.format_matrix_report("led", grid=True, status="verified")
        self.assertIn("W*", rep_led_grid)
        self.assertIn("A*", rep_led_grid)
        self.assertIn("S*", rep_led_grid)
        self.assertIn("D*", rep_led_grid)

        with self.assertRaises(ValueError):
            keymap.format_matrix_report("other")

    def test_cli_subcommand_offline(self) -> None:
        ap = argparse.ArgumentParser()
        sub = ap.add_subparsers(dest="cmd", required=True)
        keymap.register_subcommand(sub)

        # Table output with dev=None
        args = ap.parse_args(["keys", "--kind", "keymap", "--status", "verified"])
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            keymap.cmd_keys(None, args)
        out = buf.getvalue()
        self.assertIn("M1", out)
        self.assertIn("verified", out)

        # Grid output
        args = ap.parse_args(["keys", "--kind", "led", "--grid"])
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            keymap.cmd_keys(None, args)
        self.assertIn("W*", buf.getvalue())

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

        # Lookup unknown raises ValueError
        args = ap.parse_args(["keys", "--lookup", "definitely_unknown"])
        with self.assertRaises(ValueError):
            keymap.cmd_keys(None, args)


if __name__ == "__main__":
    unittest.main()
