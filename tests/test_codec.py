"""Unit tests for c989m.codec RGB, mode, wheel, and key-spec parsing/formatting."""

from __future__ import annotations

import unittest

from c989m.codec import (
    format_key_spec,
    format_rgb,
    parse_key_spec,
    parse_mode,
    parse_rgb,
    parse_wheel_func,
)


class TestParseRgb(unittest.TestCase):
    def test_valid_rgb_hex(self) -> None:
        self.assertEqual(parse_rgb("ff00aa"), (255, 0, 170))
        self.assertEqual(parse_rgb("#ff00aa"), (255, 0, 170))
        self.assertEqual(parse_rgb("  #00FFcc  "), (0, 255, 204))
        self.assertEqual(parse_rgb("000000"), (0, 0, 0))
        self.assertEqual(format_rgb(0, 255, 204), "#00ffcc")

    def test_rejects_malformed_multi_hash_signed_and_spaced_strings(self) -> None:
        bad_inputs = [
            "###ff0000",
            "##ff0000",
            "+12345",
            "-1-2-3",
            " 1 2 3",
            "# 1 2 3",
            "# ff0000",
            "12345",
            "1234567",
            "gggggg",
            "#12345z",
            "",
            "#",
        ]
        for raw in bad_inputs:
            with self.subTest(raw=raw):
                with self.assertRaises(ValueError):
                    parse_rgb(raw)


class TestParseModeAndWheel(unittest.TestCase):
    def test_parse_mode_valid(self) -> None:
        self.assertEqual(parse_mode("static"), 0x01)
        self.assertEqual(parse_mode("  USER "), 0x80)
        self.assertEqual(parse_mode(1), 0x01)
        self.assertEqual(parse_mode(19), 0x13)
        self.assertEqual(parse_mode(20), 0x80)
        self.assertEqual(parse_mode(0x80), 0x80)
        self.assertEqual(parse_mode("20"), 0x80)
        self.assertEqual(parse_mode("0x80"), 0x80)

    def test_parse_mode_rejects_booleans_and_out_of_range(self) -> None:
        for bad in (True, False, 0, 21, -1, 0x81, "0", "21", "invalid"):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    parse_mode(bad)

    def test_parse_wheel_func_rejects_booleans_and_out_of_range(self) -> None:
        self.assertEqual(parse_wheel_func("volume"), 0)
        self.assertEqual(parse_wheel_func("hscroll"), 4)
        self.assertEqual(parse_wheel_func("backlight"), 5)
        for bad in (True, False, -1, 6, "6", "unknown"):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    parse_wheel_func(bad)


class TestParseKeySpec(unittest.TestCase):
    def test_valid_key_specs_and_roundtrip(self) -> None:
        self.assertEqual(parse_key_spec("default"), b"\x00\x00\x00\x00")
        self.assertEqual(parse_key_spec("reset"), b"\x00\x00\x00\x00")
        self.assertEqual(parse_key_spec("blank"), b"\x05\x03\x00\x00")
        self.assertEqual(parse_key_spec("a"), b"\x02\x00\x04\x00")
        self.assertEqual(parse_key_spec("ctrl+shift+x"), b"\x02\x03\x1b\x00")
        self.assertEqual(parse_key_spec("ctrl + shift + x"), b"\x02\x03\x1b\x00")
        self.assertEqual(parse_key_spec("0x00"), b"\x02\x00\x00\x00")
        self.assertEqual(parse_key_spec("0x04"), b"\x02\x00\x04\x00")
        self.assertEqual(parse_key_spec("0xff"), b"\x02\x00\xff\x00")
        self.assertEqual(parse_key_spec("ctrl+0X04"), b"\x02\x01\x04\x00")
        self.assertEqual(parse_key_spec("mouse:left"), b"\x01\x01\x01\x00")
        self.assertEqual(parse_key_spec("mouse: left"), b"\x01\x01\x01\x00")
        self.assertEqual(parse_key_spec("mouse:  0x08 "), b"\x01\x01\x08\x00")
        self.assertEqual(parse_key_spec("consumer:0x0192"), b"\x03\x92\x01\x00")
        self.assertEqual(parse_key_spec("raw:01020304"), b"\x01\x02\x03\x04")

        self.assertEqual(format_key_spec(b"\x01\x01\x01\x00"), "mouse:left")
        self.assertEqual(format_key_spec(b"\x02\x01\x04\x00"), "ctrl+a")
        self.assertEqual(format_key_spec(b"\x03\x92\x01\x00"), "consumer:0x0192")

    def test_rejects_out_of_range_and_malformed_hex_hid_usages(self) -> None:
        bad_hex = [
            "0x100",
            "0x1ff",
            "ctrl+0x104",
            "0x-1",
            "-0x04",
            "0x+4",
            "0x1_0",
            "0x",
            "0xgg",
        ]
        for spec in bad_hex:
            with self.subTest(spec=spec):
                with self.assertRaises(ValueError):
                    parse_key_spec(spec)

    def test_rejects_empty_plus_tokens_and_invalid_mouse(self) -> None:
        bad_specs = [
            "",
            "   ",
            "ctrl++a",
            "lctrl+",
            "+a",
            "+",
            "ctrl+ +a",
            "mouse:",
            "mouse:   ",
            "mouse:0x100",
            "mouse:-1",
            "unknownmod+a",
            "not_a_real_key",
            "raw:0102",
        ]
        for spec in bad_specs:
            with self.subTest(spec=spec):
                with self.assertRaises(ValueError):
                    parse_key_spec(spec)


if __name__ == "__main__":
    unittest.main()
