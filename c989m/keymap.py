"""Physical keymap (159 slots) & per-key LED matrix (144 slots) for Cloud Nine C989M.

Both the 159-slot keymap tables (`0x10`/`0x11` Top layer, `0x26`/`0x27` Fn layer)
and the 144-slot per-key LED table (`0x12`/`0x13` bytes `512..1087`) share an
18-column row-major matrix stride (`slot = row * 18 + col`):

- Keymap: 159 slots = rows `0..7` (cols `0..17`) + row `8` (cols `0..14`).
- Per-key LEDs: 144 slots = rows `0..7` (cols `0..17`).

Confidence / honesty tracking:
- ``"verified"``:
  - Keymap: 8 left-column slots directly flashed & confirmed on hardware
    (`M1=17`, `M2=35`, `M3=53`, `M4=71`, `COPY=18`, `PASTE=36`, `CUT=54`,
    `SELECT_ALL=90`), plus 5 function-row slots unambiguously proven by
    Consumer Control codes in ``backups/fn_0x26.bin`` matching the C989M manual
    (`F1=2` Media `0x0183`, `F2=3` Play/Pause `0x00cd`, `F3=4` Stop `0x00b7`,
    `F4=5` Prev `0x00b6`, `F5=6` Next `0x00b5`).
  - LEDs: 114 / 114 (100%) mapped slots hardware-verified (`W=39`, `A=56`, `S=57`,
    `D=58` from ``backups/lighting_0x12.bin`` plus 110 slots confirmed via live
    6-color hardware LED probes, including corrected slots `KP_7=50`,
    `KP_8=51`, `KP_9=52`, `BACKSLASH=67`, `ENTER=85`, `LEFT=99`, `DOWN=100`,
    `UP=101`, `RIGHT=102`).
- ``"inferred"``:
  - Keymap (101 / 114 slots): Reconstructed from the shared 18-column physical
    geometry, the `W/A/S/D` and left-column anchors, the 101 occupied slots in
    ``backups/fn_0x26.bin`` (94 ``05030000`` disabled + 5 Consumer Control + 2
    HID keys `0x47` SCRLK at slot 112 and `0x49` INSERT at slot 115), known
    hardcoded firmware Fn shortcuts (`Fn+Esc` at slot 1, `Fn+Q` at slot 38,
    `Fn` at slot 92, `Fn+Space` at slot 96), and corroborated by the 100%
    hardware-verified LED matrix (114 / 114 slots).
  - LEDs (0 / 114 slots): None — all 114 mapped LED slots are hardware-verified.
"""

from __future__ import annotations

import argparse
import dataclasses
import re
from typing import Any

KEYMAP_SLOTS = 159
LED_SLOTS = 144
MATRIX_COLS = 18

VALID_STATUSES = ("verified", "inferred")
_SLOT_SPEC_RE = re.compile(r"^slot_?(\d+)$", re.IGNORECASE)


@dataclasses.dataclass(frozen=True)
class SlotInfo:
    slot: int
    name: str
    row: int
    col: int
    section: str
    status: str
    aliases: tuple[str, ...] = ()
    note: str = ""


# Master physical switch definitions shared across keymap (0..158) and LED (0..143)
# matrices. Tuple format:
#   (slot, name, section, keymap_status, led_status, aliases, keymap_note, led_note)
_RAW_SLOTS: tuple[
    tuple[int, str, str, str, str, tuple[str, ...], str, str], ...
] = (
    # --- Row 0 (slots 0..17): Function row + M1 ---
    (
        1,
        "ESC",
        "function",
        "inferred",
        "verified",
        ("ESCAPE",),
        "00000000 in fn_0x26.bin (hardcoded Fn+Esc lighting off / 3s factory reset); left of verified F1=2",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        2,
        "F1",
        "function",
        "verified",
        "verified",
        (),
        "Proven by fn_0x26.bin consumer:0x0183 (Media Player) matching C989M Fn+F1",
        "Hardware-verified via live 6-color LED probe; keymap anchor F1=2",
    ),
    (
        3,
        "F2",
        "function",
        "verified",
        "verified",
        (),
        "Proven by fn_0x26.bin consumer:0x00cd (Play/Pause) matching C989M Fn+F2",
        "Hardware-verified via live 6-color LED probe; keymap anchor F2=3",
    ),
    (
        4,
        "F3",
        "function",
        "verified",
        "verified",
        (),
        "Proven by fn_0x26.bin consumer:0x00b7 (Stop) matching C989M Fn+F3",
        "Hardware-verified via live 6-color LED probe; keymap anchor F3=4",
    ),
    (
        5,
        "F4",
        "function",
        "verified",
        "verified",
        (),
        "Proven by fn_0x26.bin consumer:0x00b6 (Previous Track) matching C989M Fn+F4",
        "Hardware-verified via live 6-color LED probe; keymap anchor F4=5",
    ),
    (
        6,
        "F5",
        "function",
        "verified",
        "verified",
        (),
        "Proven by fn_0x26.bin consumer:0x00b5 (Next Track) matching C989M Fn+F5",
        "Hardware-verified via live 6-color LED probe; keymap anchor F5=6",
    ),
    (7, "F6", "function", "inferred", "verified", (), "fn_0x26.bin 05030000; contiguous F-row", "Hardware-verified via live 6-color LED probe"),
    (8, "F7", "function", "inferred", "verified", (), "fn_0x26.bin 05030000; contiguous F-row", "Hardware-verified via live 6-color LED probe"),
    (9, "F8", "function", "inferred", "verified", (), "fn_0x26.bin 05030000; contiguous F-row", "Hardware-verified via live 6-color LED probe"),
    (10, "F9", "function", "inferred", "verified", (), "fn_0x26.bin 05030000; contiguous F-row", "Hardware-verified via live 6-color LED probe"),
    (11, "F10", "function", "inferred", "verified", (), "fn_0x26.bin 05030000; contiguous F-row", "Hardware-verified via live 6-color LED probe"),
    (12, "F11", "function", "inferred", "verified", (), "fn_0x26.bin 05030000; contiguous F-row", "Hardware-verified via live 6-color LED probe"),
    (13, "F12", "function", "inferred", "verified", (), "fn_0x26.bin 05030000; contiguous F-row", "Hardware-verified via live 6-color LED probe"),
    (
        17,
        "M1",
        "macro",
        "verified",
        "verified",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F13)",
        "Hardware-verified via live 6-color LED probe; keymap-verified M1=17",
    ),
    # --- Row 1 (slots 18..35): COPY + Number row + Numpad top + M2 ---
    (
        18,
        "COPY",
        "edit",
        "verified",
        "verified",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F18)",
        "Hardware-verified via live 6-color LED probe; keymap-verified COPY=18",
    ),
    (19, "GRAVE", "number", "inferred", "verified", ("TILDE", "BACKTICK"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (20, "1", "number", "inferred", "verified", ("KEY_1",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (21, "2", "number", "inferred", "verified", ("KEY_2",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (22, "3", "number", "inferred", "verified", ("KEY_3",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (23, "4", "number", "inferred", "verified", ("KEY_4",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (24, "5", "number", "inferred", "verified", ("KEY_5",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (25, "6", "number", "inferred", "verified", ("KEY_6",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (26, "7", "number", "inferred", "verified", ("KEY_7",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (27, "8", "number", "inferred", "verified", ("KEY_8",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (28, "9", "number", "inferred", "verified", ("KEY_9",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (29, "0", "number", "inferred", "verified", ("KEY_0",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (30, "MINUS", "number", "inferred", "verified", ("DASH", "HYPHEN"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (31, "EQUAL", "number", "inferred", "verified", ("EQUALS", "PLUS"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (
        32,
        "NUMLOCK",
        "numpad",
        "inferred",
        "verified",
        ("NUM_LOCK", "NMLK", "KP_NUMLOCK"),
        "fn_0x26.bin 05030000; corroborated by LED-verified NUMLOCK=32",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        33,
        "KP_SLASH",
        "numpad",
        "inferred",
        "verified",
        ("KP_DIV", "KP_DIVIDE", "NUM_SLASH", "NUMPAD_SLASH"),
        "fn_0x26.bin 05030000; corroborated by LED-verified KP_SLASH=33",
        "Hardware-verified via live LED probe (Batch 3 MAGENTA)",
    ),
    (
        34,
        "KP_ASTERISK",
        "numpad",
        "inferred",
        "verified",
        ("KP_STAR", "KP_MUL", "KP_MULTIPLY", "NUM_ASTERISK", "NUMPAD_ASTERISK"),
        "fn_0x26.bin 05030000; corroborated by LED-verified KP_ASTERISK=34",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        35,
        "M2",
        "macro",
        "verified",
        "verified",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F14)",
        "Hardware-verified via live 6-color LED probe; keymap-verified M2=35",
    ),
    # --- Row 2 (slots 36..53): PASTE + QWERTY row + KP_7..9 + M3 ---
    (
        36,
        "PASTE",
        "edit",
        "verified",
        "verified",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F19)",
        "Hardware-verified via live 6-color LED probe; keymap-verified PASTE=36",
    ),
    (37, "TAB", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (
        38,
        "Q",
        "alpha",
        "inferred",
        "verified",
        (),
        "00000000 in fn_0x26.bin (hardcoded Fn+Q Smart Wheel backlight toggle); immediately left of LED-verified W=39",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        39,
        "W",
        "alpha",
        "inferred",
        "verified",
        (),
        "fn_0x26.bin 05030000; corroborated by LED-verified W=39",
        "Hardware-verified in lighting_0x12.bin (#ffffff)",
    ),
    (40, "E", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (41, "R", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (42, "T", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (43, "Y", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (44, "U", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (45, "I", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (46, "O", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (47, "P", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (48, "LBRACKET", "alpha", "inferred", "verified", ("LEFT_BRACKET", "LBRACK"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (49, "RBRACKET", "alpha", "inferred", "verified", ("RIGHT_BRACKET", "RBRACK"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (
        50,
        "KP_7",
        "numpad",
        "inferred",
        "verified",
        ("KP7", "NUM7", "NUMPAD_7"),
        "fn_0x26.bin 05030000; corroborated by LED-verified KP_7=50 (aligns vertically with NUMLOCK=32, KP_4=68, KP_1=86, KP_0=104)",
        "Hardware-verified via live 6-color LED probe (Row 2 Batch 3 GREEN)",
    ),
    (
        51,
        "KP_8",
        "numpad",
        "inferred",
        "verified",
        ("KP8", "NUM8", "NUMPAD_8"),
        "fn_0x26.bin 05030000; corroborated by LED-verified KP_8=51 (aligns vertically with KP_SLASH=33, KP_5=69, KP_2=87, KP_DOT=105)",
        "Hardware-verified via live 6-color LED probe (Numpad Batch 1 YELLOW / Row 2 Batch 3 BLUE)",
    ),
    (
        52,
        "KP_9",
        "numpad",
        "inferred",
        "verified",
        ("KP9", "NUM9", "NUMPAD_9"),
        "fn_0x26.bin 05030000; corroborated by LED-verified KP_9=52 (aligns vertically with KP_ASTERISK=34, KP_6=70, KP_3=88, KP_ENTER=106)",
        "Hardware-verified via live 6-color LED probe (Numpad Batch 1 CYAN / Row 2 Batch 3 YELLOW)",
    ),
    (
        53,
        "M3",
        "macro",
        "verified",
        "verified",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F15)",
        "Hardware-verified via live 6-color LED probe; keymap-verified M3=53",
    ),
    # --- Row 3 (slots 54..71): CUT + Home row + BACKSLASH + KP_4..6 + M4 ---
    (
        54,
        "CUT",
        "edit",
        "verified",
        "verified",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F20)",
        "Hardware-verified via live 6-color LED probe; keymap-verified CUT=54",
    ),
    (55, "CAPSLOCK", "alpha", "inferred", "verified", ("CAPS", "CAPS_LOCK"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (
        56,
        "A",
        "alpha",
        "inferred",
        "verified",
        (),
        "fn_0x26.bin 05030000; corroborated by LED-verified A=56",
        "Hardware-verified in lighting_0x12.bin (#ffffff)",
    ),
    (
        57,
        "S",
        "alpha",
        "inferred",
        "verified",
        (),
        "fn_0x26.bin 05030000; corroborated by LED-verified S=57",
        "Hardware-verified in lighting_0x12.bin (#ffffff)",
    ),
    (
        58,
        "D",
        "alpha",
        "inferred",
        "verified",
        (),
        "fn_0x26.bin 05030000; corroborated by LED-verified D=58",
        "Hardware-verified in lighting_0x12.bin (#ffffff)",
    ),
    (59, "F", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (60, "G", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (61, "H", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (62, "J", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (63, "K", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (64, "L", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (65, "SEMICOLON", "alpha", "inferred", "verified", ("SEMI",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (66, "APOSTROPHE", "alpha", "inferred", "verified", ("QUOTE", "APOS"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (
        67,
        "BACKSLASH",
        "alpha",
        "inferred",
        "verified",
        ("BSLASH", "PIPE"),
        "fn_0x26.bin 05030000; corroborated by LED-verified BACKSLASH=67",
        "Hardware-verified via live 6-color LED probe (Row 3 Batch 2 CYAN)",
    ),
    (
        68,
        "KP_4",
        "numpad",
        "inferred",
        "verified",
        ("KP4", "NUM4", "NUMPAD_4"),
        "fn_0x26.bin 05030000; corroborated by LED-verified KP_4=68 (aligns vertically with NUMLOCK=32, KP_7=50, KP_1=86, KP_0=104)",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        69,
        "KP_5",
        "numpad",
        "inferred",
        "verified",
        ("KP5", "NUM5", "NUMPAD_5"),
        "fn_0x26.bin 05030000; corroborated by LED-verified KP_5=69 (aligns vertically with KP_SLASH=33, KP_8=51, KP_2=87, KP_DOT=105)",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        70,
        "KP_6",
        "numpad",
        "inferred",
        "verified",
        ("KP6", "NUM6", "NUMPAD_6"),
        "fn_0x26.bin 05030000; corroborated by LED-verified KP_6=70 (aligns vertically with KP_ASTERISK=34, KP_9=52, KP_3=88, KP_ENTER=106)",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        71,
        "M4",
        "macro",
        "verified",
        "verified",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F16)",
        "Hardware-verified via live 6-color LED probe; keymap-verified M4=71",
    ),
    # --- Row 4 (slots 72..89): LFN + Shift row + ENTER + KP_1..3 ---
    (
        72,
        "LFN",
        "bottom",
        "inferred",
        "verified",
        ("LEFT_FN",),
        "00000000 in fn_0x26.bin (lower-left Fn modifier); corroborated by LED-verified LFN=72",
        "Hardware-verified via live LED probe (Batch 3 RED)",
    ),
    (73, "LSHIFT", "alpha", "inferred", "verified", ("LEFT_SHIFT", "LSH"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (74, "Z", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (75, "X", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (76, "C", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (77, "V", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (78, "B", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (79, "N", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (80, "M", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (81, "COMMA", "alpha", "inferred", "verified", (), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (82, "PERIOD", "alpha", "inferred", "verified", ("DOT",), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (83, "SLASH", "alpha", "inferred", "verified", ("FSLASH", "QUESTION"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (84, "RSHIFT", "alpha", "inferred", "verified", ("RIGHT_SHIFT", "RSH"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (
        85,
        "ENTER",
        "alpha",
        "inferred",
        "verified",
        ("RETURN", "RET"),
        "fn_0x26.bin 05030000; corroborated by LED-verified ENTER=85",
        "Hardware-verified via live 6-color LED probe (Nav Batch 1 YELLOW / Row 4 Batch 3 RED)",
    ),
    (86, "KP_1", "numpad", "inferred", "verified", ("KP1", "NUM1", "NUMPAD_1"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (87, "KP_2", "numpad", "inferred", "verified", ("KP2", "NUM2", "NUMPAD_2"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (88, "KP_3", "numpad", "inferred", "verified", ("KP3", "NUM3", "NUMPAD_3"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    # --- Row 5 (slots 90..107): SELECT_ALL + Bottom row + Arrows (LEFT/DOWN/UP/RIGHT) + BACKSPACE + Numpad bottom ---
    (
        90,
        "SELECT_ALL",
        "edit",
        "verified",
        "verified",
        ("SELECTALL", "SEL_ALL", "SELALL"),
        "Hardware-verified in top_0x10.bin (flashed to F17)",
        "Hardware-verified via live 6-color LED probe; keymap-verified SELECT_ALL=90",
    ),
    (91, "LCTRL", "bottom", "inferred", "verified", ("LEFT_CTRL", "CTRL", "LCONTROL"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (
        92,
        "LWIN",
        "bottom",
        "inferred",
        "verified",
        ("LSUPER", "LEFT_WIN", "LEFT_SUPER", "SUPER", "WIN", "META", "LMETA"),
        "00000000 in fn_0x26.bin (hardcoded Fn+LWin WinLock); corroborated by LED-verified LWIN=92",
        "Hardware-verified via live LED probe (Batch 1 GREEN)",
    ),
    (
        93,
        "LALT",
        "bottom",
        "inferred",
        "verified",
        ("LEFT_ALT", "ALT"),
        "fn_0x26.bin 05030000; corroborated by LED-verified LALT=93",
        "Hardware-verified via live LED probe (Batch 1 BLUE)",
    ),
    (
        94,
        "LSPACE",
        "bottom",
        "inferred",
        "verified",
        ("LEFT_SPACE", "SPACE_LEFT", "SPACE", "SPACEBAR"),
        "fn_0x26.bin 05030000; left half of split spacebar; corroborated by LED-verified LSPACE=94",
        "Hardware-verified via live LED probe (Batch 2 RED)",
    ),
    (
        95,
        "RALT",
        "bottom",
        "inferred",
        "verified",
        ("RIGHT_ALT", "ALTGR"),
        "fn_0x26.bin 05030000; corroborated by LED-verified RALT=95",
        "Hardware-verified via live LED probe (Batch 2 GREEN)",
    ),
    (
        96,
        "RFN",
        "bottom",
        "inferred",
        "verified",
        ("FN", "RIGHT_FN", "FUNCTION"),
        "00000000 in fn_0x26.bin (right-side Fn modifier); corroborated by LED-verified RFN=96",
        "Hardware-verified via live LED probe (Batch 2 BLUE)",
    ),
    (
        97,
        "MENU",
        "bottom",
        "inferred",
        "verified",
        ("APP", "APPS", "APPLICATION", "CONTEXT"),
        "fn_0x26.bin 05030000; corroborated by LED-verified MENU=97",
        "Hardware-verified via live LED probe (Batch 2 YELLOW)",
    ),
    (
        98,
        "RCTRL",
        "bottom",
        "inferred",
        "verified",
        ("RIGHT_CTRL", "RCONTROL"),
        "fn_0x26.bin 05030000; corroborated by LED-verified RCTRL=98",
        "Hardware-verified via live LED probe (Batch 2 CYAN)",
    ),
    (
        99,
        "LEFT",
        "nav",
        "inferred",
        "verified",
        ("ARROW_LEFT", "LEFT_ARROW"),
        "fn_0x26.bin 05030000; corroborated by LED-verified LEFT=99",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        100,
        "DOWN",
        "nav",
        "inferred",
        "verified",
        ("ARROW_DOWN", "DOWN_ARROW"),
        "fn_0x26.bin 05030000; corroborated by LED-verified DOWN=100",
        "Hardware-verified via live 6-color LED probe (Nav Batch 1 CYAN / Row 5 Batch 1 BLUE)",
    ),
    (
        101,
        "UP",
        "nav",
        "inferred",
        "verified",
        ("ARROW_UP", "UP_ARROW"),
        "fn_0x26.bin 05030000; corroborated by LED-verified UP=101",
        "Hardware-verified via live 6-color LED probe (Row 5 Batch 1 YELLOW)",
    ),
    (
        102,
        "RIGHT",
        "nav",
        "inferred",
        "verified",
        ("ARROW_RIGHT", "RIGHT_ARROW"),
        "fn_0x26.bin 05030000; corroborated by LED-verified RIGHT=102",
        "Hardware-verified via live 6-color LED probe (Numpad Batch 1 MAGENTA / Row 5 Batch 1 CYAN)",
    ),
    (
        103,
        "BACKSPACE",
        "number",
        "inferred",
        "verified",
        ("BS", "BKSP", "BKSPC"),
        "fn_0x26.bin 05030000; corroborated by LED-verified BACKSPACE=103",
        "Hardware-verified via live LED probe (Batch 3 BLUE)",
    ),
    (104, "KP_0", "numpad", "inferred", "verified", ("KP0", "NUM0", "NUMPAD_0"), "fn_0x26.bin 05030000", "Hardware-verified via live 6-color LED probe"),
    (
        105,
        "KP_DOT",
        "numpad",
        "inferred",
        "verified",
        ("KPDOT", "KP_DECIMAL", "KP_PERIOD", "NUM_DOT", "NUMPAD_DOT"),
        "fn_0x26.bin 05030000",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        106,
        "KP_ENTER",
        "numpad",
        "inferred",
        "verified",
        ("KPENTER", "NUM_ENTER", "NUMPAD_ENTER"),
        "fn_0x26.bin 05030000",
        "Hardware-verified via live 6-color LED probe",
    ),
    # --- Row 6 (slots 108..125): RSPACE + System (PRTSC/SCRLK/PAUSE) + Nav cluster + Numpad overflow ---
    (
        109,
        "RSPACE",
        "bottom",
        "inferred",
        "verified",
        ("RIGHT_SPACE", "SPACE_RIGHT"),
        "fn_0x26.bin 05030000; right half of split spacebar; corroborated by LED-verified RSPACE=109",
        "Hardware-verified via live LED probe (Batch 1 RED)",
    ),
    (
        112,
        "PRTSC",
        "nav",
        "inferred",
        "verified",
        ("PRINT", "PRINTSCREEN", "PRINT_SCREEN", "PSCR", "FN_SCRLK"),
        "fn_0x26.bin maps Fn+slot112 -> HID 0x47 (SCRLK); corroborated by LED-verified PRTSC=112",
        "Hardware-verified via live LED probe (Batch 1 YELLOW)",
    ),
    (
        113,
        "SCRLK",
        "nav",
        "inferred",
        "verified",
        ("SCROLLLOCK", "SCROLL_LOCK", "SLK"),
        "fn_0x26.bin 05030000; corroborated by LED-verified SCRLK=113",
        "Hardware-verified via live LED probe (Batch 1 CYAN)",
    ),
    (
        115,
        "PAUSE",
        "nav",
        "inferred",
        "verified",
        ("BREAK", "PAUSE_BREAK", "FN_INSERT"),
        "fn_0x26.bin maps Fn+slot115 -> HID 0x49 (INSERT); corroborated by LED-verified PAUSE=115",
        "Hardware-verified via live LED probe (Batch 1 MAGENTA)",
    ),
    (
        116,
        "INSERT",
        "nav",
        "inferred",
        "verified",
        ("INS",),
        "fn_0x26.bin 05030000; start of 6-key nav block (116..121); corroborated by LED-verified INSERT=116",
        "Hardware-verified via live LED probe (Batch 2 MAGENTA)",
    ),
    (
        117,
        "HOME",
        "nav",
        "inferred",
        "verified",
        (),
        "fn_0x26.bin 05030000; corroborated by LED-verified HOME=117",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        118,
        "PGUP",
        "nav",
        "inferred",
        "verified",
        ("PAGEUP", "PAGE_UP"),
        "fn_0x26.bin 05030000; corroborated by LED-verified PGUP=118",
        "Hardware-verified via live LED probe (Batch 3 YELLOW)",
    ),
    (
        119,
        "DELETE",
        "nav",
        "inferred",
        "verified",
        ("DEL",),
        "fn_0x26.bin 05030000; nav cluster lower row (119..121); corroborated by LED-verified DELETE=119",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        120,
        "END",
        "nav",
        "inferred",
        "verified",
        (),
        "fn_0x26.bin 05030000; corroborated by LED-verified END=120",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        121,
        "PGDN",
        "nav",
        "inferred",
        "verified",
        ("PAGEDOWN", "PAGE_DOWN"),
        "fn_0x26.bin 05030000; corroborated by LED-verified PGDN=121",
        "Hardware-verified via live LED probe (Batch 3 CYAN)",
    ),
    (
        122,
        "KP_MINUS",
        "numpad",
        "inferred",
        "verified",
        ("KP_SUB", "KP_SUBTRACT", "NUM_MINUS", "NUMPAD_MINUS"),
        "fn_0x26.bin 05030000; row 6 overflow slot after PGDN=121; corroborated by LED-verified KP_MINUS=122",
        "Hardware-verified via live 6-color LED probe",
    ),
    (
        123,
        "KP_PLUS",
        "numpad",
        "inferred",
        "verified",
        ("KP_ADD", "NUM_PLUS", "NUMPAD_PLUS"),
        "fn_0x26.bin 05030000; row 6 overflow slot after PGDN=121; corroborated by LED-verified KP_PLUS=123",
        "Hardware-verified via live 6-color LED probe",
    ),
)

KEYMAP_SLOTS_INFO: dict[int, SlotInfo] = {}
KEYMAP_NAME_TO_SLOT: dict[str, int] = {}
KEYMAP_SLOT_TO_NAME: dict[int, str] = {}
KEYMAP_ALIASES: dict[str, str] = {}
KEYMAP_SLOT_STATUS: dict[int, str] = {}

LED_SLOTS_INFO: dict[int, SlotInfo] = {}
LED_NAME_TO_SLOT: dict[str, int] = {}
LED_SLOT_TO_NAME: dict[int, str] = {}
LED_ALIASES: dict[str, str] = {}
LED_SLOT_STATUS: dict[int, str] = {}

for (
    _slot,
    _name,
    _section,
    _km_status,
    _led_status,
    _aliases,
    _km_note,
    _led_note,
) in _RAW_SLOTS:
    _row, _col = divmod(_slot, MATRIX_COLS)
    _km_info = SlotInfo(
        slot=_slot,
        name=_name,
        row=_row,
        col=_col,
        section=_section,
        status=_km_status,
        aliases=_aliases,
        note=_km_note,
    )
    KEYMAP_SLOTS_INFO[_slot] = _km_info
    KEYMAP_NAME_TO_SLOT[_name] = _slot
    KEYMAP_SLOT_TO_NAME[_slot] = _name
    KEYMAP_SLOT_STATUS[_slot] = _km_status
    for _alias in _aliases:
        KEYMAP_ALIASES[_alias] = _name

    if _slot < LED_SLOTS:
        _led_info = SlotInfo(
            slot=_slot,
            name=_name,
            row=_row,
            col=_col,
            section=_section,
            status=_led_status,
            aliases=_aliases,
            note=_led_note,
        )
        LED_SLOTS_INFO[_slot] = _led_info
        LED_NAME_TO_SLOT[_name] = _slot
        LED_SLOT_TO_NAME[_slot] = _name
        LED_SLOT_STATUS[_slot] = _led_status
        for _alias in _aliases:
            LED_ALIASES[_alias] = _name


def _resolve_slot(
    spec: str | int,
    *,
    name_to_slot: dict[str, int],
    aliases: dict[str, str],
    limit: int,
    label: str,
) -> int:
    if isinstance(spec, bool):
        raise ValueError(f"Invalid {label} slot specification: {spec!r}")
    if isinstance(spec, int):
        slot = spec
    elif isinstance(spec, str):
        raw = spec.strip()
        if not raw:
            raise ValueError(f"Empty {label} slot specification")
        m = _SLOT_SPEC_RE.match(raw)
        if m is not None:
            slot = int(m.group(1), 10)
        else:
            key = raw.upper().replace("-", "_").replace(" ", "_")
            key = aliases.get(key, key)
            if key in name_to_slot:
                slot = name_to_slot[key]
            else:
                try:
                    slot = int(raw, 0)
                except ValueError as exc:
                    raise ValueError(f"Unknown {label} slot '{spec}'") from exc
    else:
        raise ValueError(f"Invalid {label} slot specification: {spec!r}")

    if not (0 <= slot < limit):
        raise ValueError(f"{label.capitalize()} slot {slot} out of range (0..{limit - 1})")
    return slot


def resolve_key_slot(spec: str | int) -> int:
    """Resolve a key name, alias, 'slotNN', or index to a keymap slot (0..158)."""
    return _resolve_slot(
        spec,
        name_to_slot=KEYMAP_NAME_TO_SLOT,
        aliases=KEYMAP_ALIASES,
        limit=KEYMAP_SLOTS,
        label="keymap",
    )


def resolve_led_slot(spec: str | int) -> int:
    """Resolve a key name, alias, 'slotNN', or index to a per-key LED slot (0..143)."""
    return _resolve_slot(
        spec,
        name_to_slot=LED_NAME_TO_SLOT,
        aliases=LED_ALIASES,
        limit=LED_SLOTS,
        label="per-key LED",
    )


def key_slot_label(slot: int) -> str:
    """Return canonical key name for a keymap slot, or 'slotNN' if unmapped."""
    return KEYMAP_SLOT_TO_NAME.get(slot, f"slot{slot}")


def led_slot_label(slot: int) -> str:
    """Return canonical key name for a per-key LED slot, or 'slotNN' if unmapped."""
    return LED_SLOT_TO_NAME.get(slot, f"slot{slot}")


def get_key_info(spec: str | int) -> SlotInfo | None:
    """Return SlotInfo for a keymap slot spec, or None if unknown/unmapped."""
    try:
        slot = resolve_key_slot(spec)
    except ValueError:
        return None
    return KEYMAP_SLOTS_INFO.get(slot)


def get_led_info(spec: str | int) -> SlotInfo | None:
    """Return SlotInfo for a per-key LED slot spec, or None if unknown/unmapped."""
    try:
        slot = resolve_led_slot(spec)
    except ValueError:
        return None
    return LED_SLOTS_INFO.get(slot)


def _normalize_status(status: str | None) -> str | None:
    if status is None:
        return None
    norm = status.strip().lower()
    if norm == "all":
        return None
    if norm not in VALID_STATUSES:
        raise ValueError(f"Unknown status filter '{status}' (expected verified, inferred, or all)")
    return norm


def list_slots(kind: str = "keymap", status: str | None = None) -> list[SlotInfo]:
    """List mapped SlotInfo entries for 'keymap' or 'led', optionally filtered by status."""
    k = kind.strip().lower()
    if k == "keymap":
        info_map = KEYMAP_SLOTS_INFO
    elif k == "led":
        info_map = LED_SLOTS_INFO
    else:
        raise ValueError(f"Unknown slot kind '{kind}' (expected 'keymap' or 'led')")

    status_filter = _normalize_status(status)
    items = [info_map[s] for s in sorted(info_map)]
    if status_filter is not None:
        items = [it for it in items if it.status == status_filter]
    return items


def _format_single_report(
    kind: str,
    *,
    grid: bool,
    status_filter: str | None,
) -> str:
    total_slots = KEYMAP_SLOTS if kind == "keymap" else LED_SLOTS
    info_map = KEYMAP_SLOTS_INFO if kind == "keymap" else LED_SLOTS_INFO
    title = "Keymap Matrix (0x10 Top / 0x26 Fn)" if kind == "keymap" else "Per-Key LED Matrix (0x12 bytes 512..1087)"

    all_items = [info_map[s] for s in sorted(info_map)]
    verified_count = sum(1 for it in all_items if it.status == "verified")
    inferred_count = sum(1 for it in all_items if it.status == "inferred")
    filtered = [it for it in all_items if status_filter is None or it.status == status_filter]

    lines = [
        f"=== {title} ===",
        f"Total slots: {total_slots} | Mapped: {len(all_items)} "
        f"(verified: {verified_count}, inferred: {inferred_count}) | "
        f"Unmapped/empty: {total_slots - len(all_items)}",
    ]
    if status_filter is not None:
        lines.append(f"Filter: status={status_filter} ({len(filtered)} shown)")

    if grid:
        lines.append("Legend: NAME* = verified, NAME = inferred, . = unmapped/filtered")
        num_rows = (total_slots + MATRIX_COLS - 1) // MATRIX_COLS
        header = "     " + "".join(f"c{c:<9d}" for c in range(MATRIX_COLS))
        lines.append(header.rstrip())
        for row in range(num_rows):
            cols = min(MATRIX_COLS, total_slots - row * MATRIX_COLS)
            cells: list[str] = []
            for col in range(cols):
                slot = row * MATRIX_COLS + col
                info = info_map.get(slot)
                if info is not None and (status_filter is None or info.status == status_filter):
                    mark = "*" if info.status == "verified" else ""
                    label = f"{info.name}{mark}"
                    if len(label) > 9:
                        label = label[:8] + ("*" if mark else "")
                    cells.append(f"{label:<10s}")
                else:
                    cells.append(f"{'.':<10s}")
            lines.append(f"r{row}:  " + "".join(cells).rstrip())
    else:
        lines.append(f"{'SLOT':>4s}  {'ROW,COL':<7s}  {'NAME':<12s}  {'SECTION':<8s}  {'STATUS':<8s}  NOTE")
        for it in filtered:
            rc = f"r{it.row},c{it.col}"
            lines.append(
                f"{it.slot:4d}  {rc:<7s}  {it.name:<12s}  {it.section:<8s}  {it.status:<8s}  {it.note}"
            )
    return "\n".join(lines)


def format_matrix_report(
    kind: str = "both",
    *,
    grid: bool = False,
    status: str | None = None,
) -> str:
    """Format a human-readable report of the C989M keymap and/or LED matrix."""
    k = kind.strip().lower()
    if k not in ("keymap", "led", "both"):
        raise ValueError(f"Unknown report kind '{kind}' (expected 'keymap', 'led', or 'both')")
    status_filter = _normalize_status(status)

    sections: list[str] = []
    if k in ("keymap", "both"):
        sections.append(_format_single_report("keymap", grid=grid, status_filter=status_filter))
    if k in ("led", "both"):
        sections.append(_format_single_report("led", grid=grid, status_filter=status_filter))
    return "\n\n".join(sections)


def _format_lookup(spec: str, kind: str) -> str:
    k = kind.strip().lower()
    if k not in ("keymap", "led", "both"):
        raise ValueError(f"Unknown kind '{kind}' (expected 'keymap', 'led', or 'both')")

    lines: list[str] = []
    errors: list[str] = []

    if k in ("keymap", "both"):
        try:
            slot = resolve_key_slot(spec)
            info = KEYMAP_SLOTS_INFO.get(slot)
            row, col = divmod(slot, MATRIX_COLS)
            if info is not None:
                aliases = ", ".join(info.aliases) if info.aliases else "none"
                lines.append(
                    f"keymap: slot {info.slot} (r{info.row},c{info.col}) name={info.name} "
                    f"section={info.section} status={info.status} aliases=[{aliases}]"
                    + (f" — {info.note}" if info.note else "")
                )
            else:
                lines.append(
                    f"keymap: slot {slot} (r{row},c{col}) name=slot{slot} status=unmapped"
                )
        except ValueError as exc:
            errors.append(str(exc))

    if k in ("led", "both"):
        try:
            slot = resolve_led_slot(spec)
            info = LED_SLOTS_INFO.get(slot)
            row, col = divmod(slot, MATRIX_COLS)
            if info is not None:
                aliases = ", ".join(info.aliases) if info.aliases else "none"
                lines.append(
                    f"led:    slot {info.slot} (r{info.row},c{info.col}) name={info.name} "
                    f"section={info.section} status={info.status} aliases=[{aliases}]"
                    + (f" — {info.note}" if info.note else "")
                )
            else:
                lines.append(
                    f"led:    slot {slot} (r{row},c{col}) name=slot{slot} status=unmapped"
                )
        except ValueError as exc:
            errors.append(str(exc))

    if not lines:
        raise ValueError("; ".join(errors))
    return "\n".join(lines)


def register_subcommand(subparsers: Any) -> argparse.ArgumentParser:
    """Register the offline `keys` subcommand on an argparse subparsers group."""
    parser = subparsers.add_parser(
        "keys",
        help="Inspect the 159-slot keymap and 144-slot per-key LED matrices (offline)",
    )
    parser.add_argument(
        "--kind",
        choices=["keymap", "led", "both"],
        default="both",
        help="Which matrix to display or query (default: both)",
    )
    parser.add_argument(
        "--grid",
        action="store_true",
        help="Display the 18-column physical matrix grid instead of a table",
    )
    parser.add_argument(
        "--status",
        choices=["verified", "inferred", "all"],
        default="all",
        help="Filter slots by confidence status (default: all)",
    )
    parser.add_argument(
        "--lookup",
        metavar="SPEC",
        help="Look up a single key name, alias, 'slotNN', or numeric index",
    )
    parser.set_defaults(handler=cmd_keys, needs_device=False)
    return parser


def cmd_keys(dev: Any, args: argparse.Namespace) -> None:
    """CLI handler for `c989mctl keys` (offline; works with dev=None)."""
    del dev  # purely offline
    lookup = getattr(args, "lookup", None)
    kind = getattr(args, "kind", "both")
    if lookup is not None:
        print(_format_lookup(lookup, kind))
        return
    grid = bool(getattr(args, "grid", False))
    status = getattr(args, "status", "all")
    print(format_matrix_report(kind=kind, grid=grid, status=status))
