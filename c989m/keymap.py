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
  - LEDs: 4 slots directly lit & confirmed on hardware in
    ``backups/lighting_0x12.bin`` (`W=39`, `A=56`, `S=57`, `D=58`).
- ``"inferred"``:
  - Reconstructed from the shared 18-column physical geometry, the `W/A/S/D`
    and left-column anchors, the 101 occupied slots in ``backups/fn_0x26.bin``
    (94 ``05030000`` disabled + 5 Consumer Control + 2 HID keys `0x47` SCRLK
    at slot 112 and `0x49` INSERT at slot 115), and known hardcoded firmware
    Fn shortcuts (`Fn+Esc` at slot 1, `Fn+Q` at slot 38, `Fn` at slot 92,
    `Fn+Space` at slot 96).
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
        "inferred",
        ("ESCAPE",),
        "00000000 in fn_0x26.bin (hardcoded Fn+Esc lighting off / 3s factory reset); left of verified F1=2",
        "Shared 18-col matrix stride (r0, c1)",
    ),
    (
        2,
        "F1",
        "function",
        "verified",
        "inferred",
        (),
        "Proven by fn_0x26.bin consumer:0x0183 (Media Player) matching C989M Fn+F1",
        "Shared 18-col matrix stride (r0, c2); keymap anchor F1=2",
    ),
    (
        3,
        "F2",
        "function",
        "verified",
        "inferred",
        (),
        "Proven by fn_0x26.bin consumer:0x00cd (Play/Pause) matching C989M Fn+F2",
        "Shared 18-col matrix stride (r0, c3); keymap anchor F2=3",
    ),
    (
        4,
        "F3",
        "function",
        "verified",
        "inferred",
        (),
        "Proven by fn_0x26.bin consumer:0x00b7 (Stop) matching C989M Fn+F3",
        "Shared 18-col matrix stride (r0, c4); keymap anchor F3=4",
    ),
    (
        5,
        "F4",
        "function",
        "verified",
        "inferred",
        (),
        "Proven by fn_0x26.bin consumer:0x00b6 (Previous Track) matching C989M Fn+F4",
        "Shared 18-col matrix stride (r0, c5); keymap anchor F4=5",
    ),
    (
        6,
        "F5",
        "function",
        "verified",
        "inferred",
        (),
        "Proven by fn_0x26.bin consumer:0x00b5 (Next Track) matching C989M Fn+F5",
        "Shared 18-col matrix stride (r0, c6); keymap anchor F5=6",
    ),
    (7, "F6", "function", "inferred", "inferred", (), "fn_0x26.bin 05030000; contiguous F-row", "Shared 18-col matrix stride"),
    (8, "F7", "function", "inferred", "inferred", (), "fn_0x26.bin 05030000; contiguous F-row", "Shared 18-col matrix stride"),
    (9, "F8", "function", "inferred", "inferred", (), "fn_0x26.bin 05030000; contiguous F-row", "Shared 18-col matrix stride"),
    (10, "F9", "function", "inferred", "inferred", (), "fn_0x26.bin 05030000; contiguous F-row", "Shared 18-col matrix stride"),
    (11, "F10", "function", "inferred", "inferred", (), "fn_0x26.bin 05030000; contiguous F-row", "Shared 18-col matrix stride"),
    (12, "F11", "function", "inferred", "inferred", (), "fn_0x26.bin 05030000; contiguous F-row", "Shared 18-col matrix stride"),
    (13, "F12", "function", "inferred", "inferred", (), "fn_0x26.bin 05030000; contiguous F-row", "Shared 18-col matrix stride"),
    (
        17,
        "M1",
        "macro",
        "verified",
        "inferred",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F13)",
        "Shared 18-col matrix stride; keymap-verified M1=17",
    ),
    # --- Row 1 (slots 18..35): COPY + Number row + HOME/PGUP + M2 ---
    (
        18,
        "COPY",
        "edit",
        "verified",
        "inferred",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F18)",
        "Shared 18-col matrix stride; keymap-verified COPY=18",
    ),
    (19, "GRAVE", "number", "inferred", "inferred", ("TILDE", "BACKTICK"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (20, "1", "number", "inferred", "inferred", ("KEY_1",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (21, "2", "number", "inferred", "inferred", ("KEY_2",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (22, "3", "number", "inferred", "inferred", ("KEY_3",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (23, "4", "number", "inferred", "inferred", ("KEY_4",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (24, "5", "number", "inferred", "inferred", ("KEY_5",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (25, "6", "number", "inferred", "inferred", ("KEY_6",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (26, "7", "number", "inferred", "inferred", ("KEY_7",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (27, "8", "number", "inferred", "inferred", ("KEY_8",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (28, "9", "number", "inferred", "inferred", ("KEY_9",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (29, "0", "number", "inferred", "inferred", ("KEY_0",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (30, "MINUS", "number", "inferred", "inferred", ("DASH", "HYPHEN"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (31, "EQUAL", "number", "inferred", "inferred", ("EQUALS", "PLUS"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (32, "BACKSPACE", "number", "inferred", "inferred", ("BS", "BKSP"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        33,
        "HOME",
        "nav",
        "inferred",
        "inferred",
        (),
        "fn_0x26.bin 05030000; right-side nav column at r1,c15 (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        34,
        "PGUP",
        "nav",
        "inferred",
        "inferred",
        ("PAGEUP", "PAGE_UP"),
        "fn_0x26.bin 05030000; right-side nav column at r1,c16 (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        35,
        "M2",
        "macro",
        "verified",
        "inferred",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F14)",
        "Shared 18-col matrix stride; keymap-verified M2=35",
    ),
    # --- Row 2 (slots 36..53): PASTE + QWERTY row + END/PGDN + M3 ---
    (
        36,
        "PASTE",
        "edit",
        "verified",
        "inferred",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F19)",
        "Shared 18-col matrix stride; keymap-verified PASTE=36",
    ),
    (37, "TAB", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        38,
        "Q",
        "alpha",
        "inferred",
        "inferred",
        (),
        "00000000 in fn_0x26.bin (hardcoded Fn+Q Smart Wheel backlight toggle); immediately left of LED-verified W=39",
        "Shared 18-col matrix stride; immediately left of verified W=39",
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
    (40, "E", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (41, "R", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (42, "T", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (43, "Y", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (44, "U", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (45, "I", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (46, "O", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (47, "P", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (48, "LBRACKET", "alpha", "inferred", "inferred", ("LEFT_BRACKET", "LBRACK"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (49, "RBRACKET", "alpha", "inferred", "inferred", ("RIGHT_BRACKET", "RBRACK"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (50, "BACKSLASH", "alpha", "inferred", "inferred", ("BSLASH", "PIPE"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        51,
        "END",
        "nav",
        "inferred",
        "inferred",
        (),
        "fn_0x26.bin 05030000; right-side nav column at r2,c15 (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        52,
        "PGDN",
        "nav",
        "inferred",
        "inferred",
        ("PAGEDOWN", "PAGE_DOWN"),
        "fn_0x26.bin 05030000; right-side nav column at r2,c16 (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        53,
        "M3",
        "macro",
        "verified",
        "inferred",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F15)",
        "Shared 18-col matrix stride; keymap-verified M3=53",
    ),
    # --- Row 3 (slots 54..71): CUT + Home row + KP_4..6 + M4 ---
    (
        54,
        "CUT",
        "edit",
        "verified",
        "inferred",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F20)",
        "Shared 18-col matrix stride; keymap-verified CUT=54",
    ),
    (55, "CAPSLOCK", "alpha", "inferred", "inferred", ("CAPS", "CAPS_LOCK"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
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
    (59, "F", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (60, "G", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (61, "H", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (62, "J", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (63, "K", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (64, "L", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (65, "SEMICOLON", "alpha", "inferred", "inferred", ("SEMI",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (66, "APOSTROPHE", "alpha", "inferred", "inferred", ("QUOTE", "APOS"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (67, "ENTER", "alpha", "inferred", "inferred", ("RETURN", "RET"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        68,
        "KP_4",
        "numpad",
        "inferred",
        "inferred",
        ("KP4", "NUM4", "NUMPAD_4"),
        "fn_0x26.bin 05030000; aligns vertically with KP_1 (c14) and KP_0 (c14)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        69,
        "KP_5",
        "numpad",
        "inferred",
        "inferred",
        ("KP5", "NUM5", "NUMPAD_5"),
        "fn_0x26.bin 05030000; aligns vertically with KP_2 (c15) and KP_DOT (c15)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        70,
        "KP_6",
        "numpad",
        "inferred",
        "inferred",
        ("KP6", "NUM6", "NUMPAD_6"),
        "fn_0x26.bin 05030000; aligns vertically with KP_3 (c16) and KP_ENTER (c16)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        71,
        "M4",
        "macro",
        "verified",
        "inferred",
        (),
        "Hardware-verified in top_0x10.bin (flashed to F16)",
        "Shared 18-col matrix stride; keymap-verified M4=71",
    ),
    # --- Row 4 (slots 72..89): Shift row + UP + KP_1..3 ---
    (73, "LSHIFT", "alpha", "inferred", "inferred", ("LEFT_SHIFT", "LSH"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (74, "Z", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (75, "X", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (76, "C", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (77, "V", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (78, "B", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (79, "N", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (80, "M", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (81, "COMMA", "alpha", "inferred", "inferred", (), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (82, "PERIOD", "alpha", "inferred", "inferred", ("DOT",), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (83, "SLASH", "alpha", "inferred", "inferred", ("FSLASH", "QUESTION"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (84, "RSHIFT", "alpha", "inferred", "inferred", ("RIGHT_SHIFT", "RSH"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        85,
        "UP",
        "nav",
        "inferred",
        "inferred",
        ("ARROW_UP", "UP_ARROW"),
        "fn_0x26.bin 05030000; inverted-T top arrow between RSHIFT (c12) and KP_1 (c14)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (86, "KP_1", "numpad", "inferred", "inferred", ("KP1", "NUM1", "NUMPAD_1"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (87, "KP_2", "numpad", "inferred", "inferred", ("KP2", "NUM2", "NUMPAD_2"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (88, "KP_3", "numpad", "inferred", "inferred", ("KP3", "NUM3", "NUMPAD_3"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    # --- Row 5 (slots 90..107): SELECT_ALL + Bottom row + Arrows + Numpad bottom ---
    (
        90,
        "SELECT_ALL",
        "edit",
        "verified",
        "inferred",
        ("SELECTALL", "SEL_ALL", "SELALL"),
        "Hardware-verified in top_0x10.bin (flashed to F17)",
        "Shared 18-col matrix stride; keymap-verified SELECT_ALL=90",
    ),
    (91, "LCTRL", "bottom", "inferred", "inferred", ("LEFT_CTRL", "CTRL", "LCONTROL"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        92,
        "FN",
        "bottom",
        "inferred",
        "inferred",
        ("FUNCTION",),
        "00000000 in fn_0x26.bin; C989M Fn modifier sits between LCTRL and LWIN/LALT (verify if swapped with LWIN on your firmware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        93,
        "LWIN",
        "bottom",
        "inferred",
        "inferred",
        ("LSUPER", "LEFT_WIN", "LEFT_SUPER", "SUPER", "WIN", "META", "LMETA"),
        "fn_0x26.bin 05030000 (verify if swapped with FN on your firmware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (94, "LALT", "bottom", "inferred", "inferred", ("LEFT_ALT", "ALT"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        95,
        "LSPACE",
        "bottom",
        "inferred",
        "inferred",
        ("LEFT_SPACE", "SPACE_LEFT", "SPACE", "SPACEBAR"),
        "fn_0x26.bin 05030000; left half of split spacebar",
        "Shared 18-col matrix stride",
    ),
    (
        96,
        "RSPACE",
        "bottom",
        "inferred",
        "inferred",
        ("RIGHT_SPACE", "SPACE_RIGHT"),
        "00000000 in fn_0x26.bin (hardcoded Fn+Space side-light color/mode toggle); right half of split spacebar",
        "Shared 18-col matrix stride",
    ),
    (97, "RALT", "bottom", "inferred", "inferred", ("RIGHT_ALT", "ALTGR"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        98,
        "RWIN",
        "bottom",
        "inferred",
        "inferred",
        ("RSUPER", "RIGHT_WIN", "RIGHT_SUPER", "RMETA"),
        "fn_0x26.bin 05030000 (verify right-side bottom modifier order on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (99, "MENU", "bottom", "inferred", "inferred", ("APP", "APPS", "CONTEXT"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (100, "RCTRL", "bottom", "inferred", "inferred", ("RIGHT_CTRL", "RCONTROL"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (101, "LEFT", "nav", "inferred", "inferred", ("ARROW_LEFT", "LEFT_ARROW"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (102, "DOWN", "nav", "inferred", "inferred", ("ARROW_DOWN", "DOWN_ARROW"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (103, "RIGHT", "nav", "inferred", "inferred", ("ARROW_RIGHT", "RIGHT_ARROW"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (104, "KP_0", "numpad", "inferred", "inferred", ("KP0", "NUM0", "NUMPAD_0"), "fn_0x26.bin 05030000", "Shared 18-col matrix stride"),
    (
        105,
        "KP_DOT",
        "numpad",
        "inferred",
        "inferred",
        ("KPDOT", "KP_DECIMAL", "KP_PERIOD", "NUM_DOT", "NUMPAD_DOT"),
        "fn_0x26.bin 05030000",
        "Shared 18-col matrix stride",
    ),
    (
        106,
        "KP_ENTER",
        "numpad",
        "inferred",
        "inferred",
        ("KPENTER", "NUM_ENTER", "NUMPAD_ENTER"),
        "fn_0x26.bin 05030000",
        "Shared 18-col matrix stride",
    ),
    # --- Row 6 (slots 108..125): Overflow nav/system + Numpad upper rows ---
    (
        109,
        "CALC",
        "extra",
        "inferred",
        "inferred",
        ("CALCULATOR", "ISO_BSLASH", "EXTRA_109"),
        "fn_0x26.bin 05030000; occupied switch at r6,c1 (inferred utility/ISO switch — verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        112,
        "PAUSE",
        "nav",
        "inferred",
        "inferred",
        ("BREAK", "PAUSE_BREAK", "FN_SCRLK", "SCRLK", "SCROLLLOCK", "SCROLL_LOCK"),
        "fn_0x26.bin explicitly maps Fn+slot112 -> HID 0x47 (SCRLK); top-layer keycap inferred as PAUSE (verify on hardware)",
        "Shared 18-col matrix stride (Fn layer proven = SCRLK)",
    ),
    (
        113,
        "PRTSC",
        "nav",
        "inferred",
        "inferred",
        ("PRINT", "PRINTSCREEN", "PRINT_SCREEN", "PSCR"),
        "fn_0x26.bin 05030000; adjacent to slot 112 (Fn=SCRLK) in r6 (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        115,
        "DELETE",
        "nav",
        "inferred",
        "inferred",
        ("DEL", "FN_INSERT", "INSERT", "INS"),
        "fn_0x26.bin explicitly maps Fn+slot115 -> HID 0x49 (INSERT); top-layer keycap inferred as DELETE (verify on hardware)",
        "Shared 18-col matrix stride (Fn layer proven = INSERT)",
    ),
    (
        116,
        "NUMLOCK",
        "numpad",
        "inferred",
        "inferred",
        ("NUM_LOCK", "NMLK", "KP_NUMLOCK"),
        "fn_0x26.bin 05030000; start of 8-slot numpad upper block (r6, c8..c15; verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        117,
        "KP_SLASH",
        "numpad",
        "inferred",
        "inferred",
        ("KP_DIV", "KP_DIVIDE", "NUM_SLASH", "NUMPAD_SLASH"),
        "fn_0x26.bin 05030000; numpad upper block (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        118,
        "KP_ASTERISK",
        "numpad",
        "inferred",
        "inferred",
        ("KP_STAR", "KP_MUL", "KP_MULTIPLY", "NUM_ASTERISK", "NUMPAD_ASTERISK"),
        "fn_0x26.bin 05030000; numpad upper block (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        119,
        "KP_MINUS",
        "numpad",
        "inferred",
        "inferred",
        ("KP_SUB", "KP_SUBTRACT", "NUM_MINUS", "NUMPAD_MINUS"),
        "fn_0x26.bin 05030000; numpad upper block (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        120,
        "KP_7",
        "numpad",
        "inferred",
        "inferred",
        ("KP7", "NUM7", "NUMPAD_7"),
        "fn_0x26.bin 05030000; numpad upper block (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        121,
        "KP_8",
        "numpad",
        "inferred",
        "inferred",
        ("KP8", "NUM8", "NUMPAD_8"),
        "fn_0x26.bin 05030000; numpad upper block (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        122,
        "KP_9",
        "numpad",
        "inferred",
        "inferred",
        ("KP9", "NUM9", "NUMPAD_9"),
        "fn_0x26.bin 05030000; numpad upper block (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
    ),
    (
        123,
        "KP_PLUS",
        "numpad",
        "inferred",
        "inferred",
        ("KP_ADD", "NUM_PLUS", "NUMPAD_PLUS"),
        "fn_0x26.bin 05030000; numpad upper block (verify on hardware)",
        "Shared 18-col matrix stride (verify on hardware)",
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
