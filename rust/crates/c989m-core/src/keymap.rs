//! 159-slot keymap & 144-slot per-key LED matrix definitions for Cloud Nine C989M.
//!
//! Maintained in strict 1:1 parity with Python `c989m/keymap.py`.
//!
//! Hardware provenance notice (*Works On My Machine / YMMV*): all 114 physical switch slot
//! coordinates across the 18-column row-major matrix (including non-obvious numpad/nav wraps
//! `KP_7..KP_9 = 50..52`, `BACKSLASH = 67`, `ENTER = 85`, `LEFT..RIGHT = 99..102`) were
//! mapped by per-key LED probing and key-press capture on a single retail Cloud Nine C989M
//! unit (`0c45:8006`, firmware `1.82.0.0`, SONiX `SN32F248B`). Other production batches and the
//! sibling `0c45:8009` PID have not been hardware-tested by the author.

use crate::codec::{CodecError, KeySlot, LedSlot, parse_u32_auto_radix};

// Matrix dimensions below were read back from `top_0x10.bin` / `fn_0x26.bin` (640 B = 159 × 4 B
// + `aa 55` tail) and `lighting_0x12.bin` (144 × 4 B per-key block @ 512) on one C989M unit
// (`0c45:8006`, fw `1.82.0.0`, `SN32F248B`) — YMMV on other batches.

/// Total keymap slots in Top (`0x10`) and Fn (`0x26`) tables.
pub const KEYMAP_SLOTS: usize = 159;
/// Total per-key LED slots in the Lighting (`0x12`) table.
pub const LED_SLOTS: usize = 144;
/// Row-major matrix stride (`slot = row * 18 + col`; 18 firmware scan columns on `SN32F248B`).
pub const MATRIX_COLS: usize = 18;

/// Static metadata describing a mapped physical switch slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotInfo {
    /// Matrix slot index (`0..159`).
    pub slot: u8,
    /// Canonical uppercase key name (`"M1"`, `"W"`, `"SELECT_ALL"`, etc.).
    pub name: &'static str,
    /// Row coordinate (`slot / 18`).
    pub row: u8,
    /// Column coordinate (`slot % 18`).
    pub col: u8,
    /// Logical section (`"function"`, `"macro"`, `"edit"`, `"number"`, `"alpha"`, `"nav"`, `"numpad"`, `"bottom"`).
    pub section: &'static str,
    /// Accepted uppercase aliases.
    pub aliases: &'static [&'static str],
}

/// All 114 mapped physical switch definitions (exact 1:1 parity with `c989m/keymap.py`).
const SLOTS: [SlotInfo; 114] = [
    SlotInfo {
        slot: 1,
        name: "ESC",
        row: 0,
        col: 1,
        section: "function",
        aliases: &["ESCAPE"],
    },
    SlotInfo {
        slot: 2,
        name: "F1",
        row: 0,
        col: 2,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 3,
        name: "F2",
        row: 0,
        col: 3,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 4,
        name: "F3",
        row: 0,
        col: 4,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 5,
        name: "F4",
        row: 0,
        col: 5,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 6,
        name: "F5",
        row: 0,
        col: 6,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 7,
        name: "F6",
        row: 0,
        col: 7,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 8,
        name: "F7",
        row: 0,
        col: 8,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 9,
        name: "F8",
        row: 0,
        col: 9,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 10,
        name: "F9",
        row: 0,
        col: 10,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 11,
        name: "F10",
        row: 0,
        col: 11,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 12,
        name: "F11",
        row: 0,
        col: 12,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 13,
        name: "F12",
        row: 0,
        col: 13,
        section: "function",
        aliases: &[],
    },
    SlotInfo {
        slot: 17,
        name: "M1",
        row: 0,
        col: 17,
        section: "macro",
        aliases: &[],
    },
    SlotInfo {
        slot: 18,
        name: "COPY",
        row: 1,
        col: 0,
        section: "edit",
        aliases: &[],
    },
    SlotInfo {
        slot: 19,
        name: "GRAVE",
        row: 1,
        col: 1,
        section: "number",
        aliases: &["TILDE", "BACKTICK"],
    },
    SlotInfo {
        slot: 20,
        name: "1",
        row: 1,
        col: 2,
        section: "number",
        aliases: &["KEY_1"],
    },
    SlotInfo {
        slot: 21,
        name: "2",
        row: 1,
        col: 3,
        section: "number",
        aliases: &["KEY_2"],
    },
    SlotInfo {
        slot: 22,
        name: "3",
        row: 1,
        col: 4,
        section: "number",
        aliases: &["KEY_3"],
    },
    SlotInfo {
        slot: 23,
        name: "4",
        row: 1,
        col: 5,
        section: "number",
        aliases: &["KEY_4"],
    },
    SlotInfo {
        slot: 24,
        name: "5",
        row: 1,
        col: 6,
        section: "number",
        aliases: &["KEY_5"],
    },
    SlotInfo {
        slot: 25,
        name: "6",
        row: 1,
        col: 7,
        section: "number",
        aliases: &["KEY_6"],
    },
    SlotInfo {
        slot: 26,
        name: "7",
        row: 1,
        col: 8,
        section: "number",
        aliases: &["KEY_7"],
    },
    SlotInfo {
        slot: 27,
        name: "8",
        row: 1,
        col: 9,
        section: "number",
        aliases: &["KEY_8"],
    },
    SlotInfo {
        slot: 28,
        name: "9",
        row: 1,
        col: 10,
        section: "number",
        aliases: &["KEY_9"],
    },
    SlotInfo {
        slot: 29,
        name: "0",
        row: 1,
        col: 11,
        section: "number",
        aliases: &["KEY_0"],
    },
    SlotInfo {
        slot: 30,
        name: "MINUS",
        row: 1,
        col: 12,
        section: "number",
        aliases: &["DASH", "HYPHEN"],
    },
    SlotInfo {
        slot: 31,
        name: "EQUAL",
        row: 1,
        col: 13,
        section: "number",
        aliases: &["EQUALS", "PLUS"],
    },
    SlotInfo {
        slot: 32,
        name: "NUMLOCK",
        row: 1,
        col: 14,
        section: "numpad",
        aliases: &["NUM_LOCK", "NMLK", "KP_NUMLOCK"],
    },
    SlotInfo {
        slot: 33,
        name: "KP_SLASH",
        row: 1,
        col: 15,
        section: "numpad",
        aliases: &["KP_DIV", "KP_DIVIDE", "NUM_SLASH", "NUMPAD_SLASH"],
    },
    SlotInfo {
        slot: 34,
        name: "KP_ASTERISK",
        row: 1,
        col: 16,
        section: "numpad",
        aliases: &[
            "KP_STAR",
            "KP_MUL",
            "KP_MULTIPLY",
            "NUM_ASTERISK",
            "NUMPAD_ASTERISK",
        ],
    },
    SlotInfo {
        slot: 35,
        name: "M2",
        row: 1,
        col: 17,
        section: "macro",
        aliases: &[],
    },
    SlotInfo {
        slot: 36,
        name: "PASTE",
        row: 2,
        col: 0,
        section: "edit",
        aliases: &[],
    },
    SlotInfo {
        slot: 37,
        name: "TAB",
        row: 2,
        col: 1,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 38,
        name: "Q",
        row: 2,
        col: 2,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 39,
        name: "W",
        row: 2,
        col: 3,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 40,
        name: "E",
        row: 2,
        col: 4,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 41,
        name: "R",
        row: 2,
        col: 5,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 42,
        name: "T",
        row: 2,
        col: 6,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 43,
        name: "Y",
        row: 2,
        col: 7,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 44,
        name: "U",
        row: 2,
        col: 8,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 45,
        name: "I",
        row: 2,
        col: 9,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 46,
        name: "O",
        row: 2,
        col: 10,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 47,
        name: "P",
        row: 2,
        col: 11,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 48,
        name: "LBRACKET",
        row: 2,
        col: 12,
        section: "alpha",
        aliases: &["LEFT_BRACKET", "LBRACK"],
    },
    SlotInfo {
        slot: 49,
        name: "RBRACKET",
        row: 2,
        col: 13,
        section: "alpha",
        aliases: &["RIGHT_BRACKET", "RBRACK"],
    },
    // Non-obvious: KP_7..KP_9 sit in matrix row 2 (cols 14..16 = slots 50..52) beside the QWERTY
    // row, not in a separate numpad scan row (LED-probed on 0c45:8006 fw 1.82.0.0 — YMMV).
    SlotInfo {
        slot: 50,
        name: "KP_7",
        row: 2,
        col: 14,
        section: "numpad",
        aliases: &["KP7", "NUM7", "NUMPAD_7"],
    },
    SlotInfo {
        slot: 51,
        name: "KP_8",
        row: 2,
        col: 15,
        section: "numpad",
        aliases: &["KP8", "NUM8", "NUMPAD_8"],
    },
    SlotInfo {
        slot: 52,
        name: "KP_9",
        row: 2,
        col: 16,
        section: "numpad",
        aliases: &["KP9", "NUM9", "NUMPAD_9"],
    },
    SlotInfo {
        slot: 53,
        name: "M3",
        row: 2,
        col: 17,
        section: "macro",
        aliases: &[],
    },
    SlotInfo {
        slot: 54,
        name: "CUT",
        row: 3,
        col: 0,
        section: "edit",
        aliases: &[],
    },
    SlotInfo {
        slot: 55,
        name: "CAPSLOCK",
        row: 3,
        col: 1,
        section: "alpha",
        aliases: &["CAPS", "CAPS_LOCK"],
    },
    SlotInfo {
        slot: 56,
        name: "A",
        row: 3,
        col: 2,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 57,
        name: "S",
        row: 3,
        col: 3,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 58,
        name: "D",
        row: 3,
        col: 4,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 59,
        name: "F",
        row: 3,
        col: 5,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 60,
        name: "G",
        row: 3,
        col: 6,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 61,
        name: "H",
        row: 3,
        col: 7,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 62,
        name: "J",
        row: 3,
        col: 8,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 63,
        name: "K",
        row: 3,
        col: 9,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 64,
        name: "L",
        row: 3,
        col: 10,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 65,
        name: "SEMICOLON",
        row: 3,
        col: 11,
        section: "alpha",
        aliases: &["SEMI"],
    },
    SlotInfo {
        slot: 66,
        name: "APOSTROPHE",
        row: 3,
        col: 12,
        section: "alpha",
        aliases: &["QUOTE", "APOS"],
    },
    // Non-obvious: BACKSLASH is scanned in the HOME row (row 3, col 13 = slot 67) although it
    // is physically on the QWERTY row (LED-probed on 0c45:8006 fw 1.82.0.0 — YMMV).
    SlotInfo {
        slot: 67,
        name: "BACKSLASH",
        row: 3,
        col: 13,
        section: "alpha",
        aliases: &["BSLASH", "PIPE"],
    },
    SlotInfo {
        slot: 68,
        name: "KP_4",
        row: 3,
        col: 14,
        section: "numpad",
        aliases: &["KP4", "NUM4", "NUMPAD_4"],
    },
    SlotInfo {
        slot: 69,
        name: "KP_5",
        row: 3,
        col: 15,
        section: "numpad",
        aliases: &["KP5", "NUM5", "NUMPAD_5"],
    },
    SlotInfo {
        slot: 70,
        name: "KP_6",
        row: 3,
        col: 16,
        section: "numpad",
        aliases: &["KP6", "NUM6", "NUMPAD_6"],
    },
    SlotInfo {
        slot: 71,
        name: "M4",
        row: 3,
        col: 17,
        section: "macro",
        aliases: &[],
    },
    SlotInfo {
        slot: 72,
        name: "LFN",
        row: 4,
        col: 0,
        section: "bottom",
        aliases: &["LEFT_FN"],
    },
    SlotInfo {
        slot: 73,
        name: "LSHIFT",
        row: 4,
        col: 1,
        section: "alpha",
        aliases: &["LEFT_SHIFT", "LSH"],
    },
    SlotInfo {
        slot: 74,
        name: "Z",
        row: 4,
        col: 2,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 75,
        name: "X",
        row: 4,
        col: 3,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 76,
        name: "C",
        row: 4,
        col: 4,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 77,
        name: "V",
        row: 4,
        col: 5,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 78,
        name: "B",
        row: 4,
        col: 6,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 79,
        name: "N",
        row: 4,
        col: 7,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 80,
        name: "M",
        row: 4,
        col: 8,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 81,
        name: "COMMA",
        row: 4,
        col: 9,
        section: "alpha",
        aliases: &[],
    },
    SlotInfo {
        slot: 82,
        name: "PERIOD",
        row: 4,
        col: 10,
        section: "alpha",
        aliases: &["DOT"],
    },
    SlotInfo {
        slot: 83,
        name: "SLASH",
        row: 4,
        col: 11,
        section: "alpha",
        aliases: &["FSLASH", "QUESTION"],
    },
    SlotInfo {
        slot: 84,
        name: "RSHIFT",
        row: 4,
        col: 12,
        section: "alpha",
        aliases: &["RIGHT_SHIFT", "RSH"],
    },
    // Non-obvious: ENTER is scanned in the SHIFT row (row 4, col 13 = slot 85) although it is
    // physically on the home row (LED-probed on 0c45:8006 fw 1.82.0.0 — YMMV).
    SlotInfo {
        slot: 85,
        name: "ENTER",
        row: 4,
        col: 13,
        section: "alpha",
        aliases: &["RETURN", "RET"],
    },
    SlotInfo {
        slot: 86,
        name: "KP_1",
        row: 4,
        col: 14,
        section: "numpad",
        aliases: &["KP1", "NUM1", "NUMPAD_1"],
    },
    SlotInfo {
        slot: 87,
        name: "KP_2",
        row: 4,
        col: 15,
        section: "numpad",
        aliases: &["KP2", "NUM2", "NUMPAD_2"],
    },
    SlotInfo {
        slot: 88,
        name: "KP_3",
        row: 4,
        col: 16,
        section: "numpad",
        aliases: &["KP3", "NUM3", "NUMPAD_3"],
    },
    SlotInfo {
        slot: 90,
        name: "SELECT_ALL",
        row: 5,
        col: 0,
        section: "edit",
        aliases: &["SELECTALL", "SEL_ALL", "SELALL"],
    },
    SlotInfo {
        slot: 91,
        name: "LCTRL",
        row: 5,
        col: 1,
        section: "bottom",
        aliases: &["LEFT_CTRL", "CTRL", "LCONTROL"],
    },
    SlotInfo {
        slot: 92,
        name: "LWIN",
        row: 5,
        col: 2,
        section: "bottom",
        aliases: &[
            "LSUPER",
            "LEFT_WIN",
            "LEFT_SUPER",
            "SUPER",
            "WIN",
            "META",
            "LMETA",
        ],
    },
    SlotInfo {
        slot: 93,
        name: "LALT",
        row: 5,
        col: 3,
        section: "bottom",
        aliases: &["LEFT_ALT", "ALT"],
    },
    SlotInfo {
        slot: 94,
        name: "LSPACE",
        row: 5,
        col: 4,
        section: "bottom",
        aliases: &["LEFT_SPACE", "SPACE_LEFT", "SPACE", "SPACEBAR"],
    },
    SlotInfo {
        slot: 95,
        name: "RALT",
        row: 5,
        col: 5,
        section: "bottom",
        aliases: &["RIGHT_ALT", "ALTGR"],
    },
    SlotInfo {
        slot: 96,
        name: "RFN",
        row: 5,
        col: 6,
        section: "bottom",
        aliases: &["FN", "RIGHT_FN", "FUNCTION"],
    },
    SlotInfo {
        slot: 97,
        name: "MENU",
        row: 5,
        col: 7,
        section: "bottom",
        aliases: &["APP", "APPS", "APPLICATION", "CONTEXT"],
    },
    SlotInfo {
        slot: 98,
        name: "RCTRL",
        row: 5,
        col: 8,
        section: "bottom",
        aliases: &["RIGHT_CTRL", "RCONTROL"],
    },
    // Non-obvious: LEFT/DOWN/UP/RIGHT occupy row 5 cols 9..12 (slots 99..102) in Left-Down-Up-
    // Right scan order, wedged between RCTRL and BACKSPACE (LED-probed on 0c45:8006 fw 1.82.0.0
    // — YMMV).
    SlotInfo {
        slot: 99,
        name: "LEFT",
        row: 5,
        col: 9,
        section: "nav",
        aliases: &["ARROW_LEFT", "LEFT_ARROW"],
    },
    SlotInfo {
        slot: 100,
        name: "DOWN",
        row: 5,
        col: 10,
        section: "nav",
        aliases: &["ARROW_DOWN", "DOWN_ARROW"],
    },
    SlotInfo {
        slot: 101,
        name: "UP",
        row: 5,
        col: 11,
        section: "nav",
        aliases: &["ARROW_UP", "UP_ARROW"],
    },
    SlotInfo {
        slot: 102,
        name: "RIGHT",
        row: 5,
        col: 12,
        section: "nav",
        aliases: &["ARROW_RIGHT", "RIGHT_ARROW"],
    },
    SlotInfo {
        slot: 103,
        name: "BACKSPACE",
        row: 5,
        col: 13,
        section: "number",
        aliases: &["BS", "BKSP", "BKSPC"],
    },
    SlotInfo {
        slot: 104,
        name: "KP_0",
        row: 5,
        col: 14,
        section: "numpad",
        aliases: &["KP0", "NUM0", "NUMPAD_0"],
    },
    SlotInfo {
        slot: 105,
        name: "KP_DOT",
        row: 5,
        col: 15,
        section: "numpad",
        aliases: &["KPDOT", "KP_DECIMAL", "KP_PERIOD", "NUM_DOT", "NUMPAD_DOT"],
    },
    SlotInfo {
        slot: 106,
        name: "KP_ENTER",
        row: 5,
        col: 16,
        section: "numpad",
        aliases: &["KPENTER", "NUM_ENTER", "NUMPAD_ENTER"],
    },
    SlotInfo {
        slot: 109,
        name: "RSPACE",
        row: 6,
        col: 1,
        section: "bottom",
        aliases: &["RIGHT_SPACE", "SPACE_RIGHT"],
    },
    SlotInfo {
        slot: 112,
        name: "PRTSC",
        row: 6,
        col: 4,
        section: "nav",
        aliases: &["PRINT", "PRINTSCREEN", "PRINT_SCREEN", "PSCR", "FN_SCRLK"],
    },
    SlotInfo {
        slot: 113,
        name: "SCRLK",
        row: 6,
        col: 5,
        section: "nav",
        aliases: &["SCROLLLOCK", "SCROLL_LOCK", "SLK"],
    },
    SlotInfo {
        slot: 115,
        name: "PAUSE",
        row: 6,
        col: 7,
        section: "nav",
        aliases: &["BREAK", "PAUSE_BREAK", "FN_INSERT"],
    },
    SlotInfo {
        slot: 116,
        name: "INSERT",
        row: 6,
        col: 8,
        section: "nav",
        aliases: &["INS"],
    },
    SlotInfo {
        slot: 117,
        name: "HOME",
        row: 6,
        col: 9,
        section: "nav",
        aliases: &[],
    },
    SlotInfo {
        slot: 118,
        name: "PGUP",
        row: 6,
        col: 10,
        section: "nav",
        aliases: &["PAGEUP", "PAGE_UP"],
    },
    SlotInfo {
        slot: 119,
        name: "DELETE",
        row: 6,
        col: 11,
        section: "nav",
        aliases: &["DEL"],
    },
    SlotInfo {
        slot: 120,
        name: "END",
        row: 6,
        col: 12,
        section: "nav",
        aliases: &[],
    },
    SlotInfo {
        slot: 121,
        name: "PGDN",
        row: 6,
        col: 13,
        section: "nav",
        aliases: &["PAGEDOWN", "PAGE_DOWN"],
    },
    SlotInfo {
        slot: 122,
        name: "KP_MINUS",
        row: 6,
        col: 14,
        section: "numpad",
        aliases: &["KP_SUB", "KP_SUBTRACT", "NUM_MINUS", "NUMPAD_MINUS"],
    },
    SlotInfo {
        slot: 123,
        name: "KP_PLUS",
        row: 6,
        col: 15,
        section: "numpad",
        aliases: &["KP_ADD", "NUM_PLUS", "NUMPAD_PLUS"],
    },
];

/// Return all mapped physical switch definitions.
pub const fn all_slots() -> &'static [SlotInfo] {
    &SLOTS
}

/// Look up static metadata for a keymap slot (`0..159`).
pub fn key_slot_info(slot: KeySlot) -> Option<&'static SlotInfo> {
    all_slots().iter().find(|info| info.slot == slot.get())
}

/// Look up static metadata for a per-key LED slot (`0..144`).
pub fn led_slot_info(slot: LedSlot) -> Option<&'static SlotInfo> {
    all_slots().iter().find(|info| info.slot == slot.get())
}

/// Parse a `slotNN` / `SLOT_NN` prefix (matching Python `^slot_?(\d+)$`).
fn parse_slot_prefix(raw: &str) -> Option<u32> {
    let prefix = raw.get(..4)?;
    if !prefix.eq_ignore_ascii_case("slot") {
        return None;
    }
    let rest = raw.get(4..)?;
    let digits = rest.strip_prefix('_').unwrap_or(rest);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(digits.parse::<u32>().unwrap_or(u32::MAX))
}

/// Shared resolution logic for keymap (`0..159`) and per-key LED (`0..144`) slots.
///
/// Mirrors `c989m/keymap.py::_resolve_slot`:
/// 1. `"slotNN"` / `"slot_NN"` resolves directly to raw slot index `NN`.
/// 2. Canonical names (including `"0"`–`"9"` number-row keys) and aliases match next
///    (case-insensitive, `-` and spaces normalized to `_`).
/// 3. Bare decimal/hex/octal/binary numbers (`"17"`, `"0x11"`, `"158"`) fall back to raw indices.
fn resolve_slot_index(
    spec: &str,
    limit: usize,
    out_of_range: fn(u16) -> CodecError,
) -> Result<u8, CodecError> {
    let raw = spec.trim();
    if raw.is_empty() {
        return Err(CodecError::UnknownSlot(spec.to_owned()));
    }

    if let Some(num) = parse_slot_prefix(raw) {
        if (num as usize) < limit {
            return Ok(num as u8);
        }
        let clamped = u16::try_from(num).unwrap_or(u16::MAX);
        return Err(out_of_range(clamped));
    }

    let normalized = raw.to_ascii_uppercase().replace(['-', ' '], "_");
    for info in &SLOTS {
        if usize::from(info.slot) < limit
            && (info.name == normalized || info.aliases.contains(&normalized.as_str()))
        {
            return Ok(info.slot);
        }
    }

    if let Some(num) = parse_u32_auto_radix(raw) {
        if (num as usize) < limit {
            return Ok(num as u8);
        }
        let clamped = u16::try_from(num).unwrap_or(u16::MAX);
        return Err(out_of_range(clamped));
    }

    Err(CodecError::UnknownSlot(spec.to_owned()))
}

/// Resolve a key name, alias, `"slotNN"`, or raw index into a keymap [`KeySlot`].
pub fn resolve_key_slot(spec: &str) -> Result<KeySlot, CodecError> {
    let idx = resolve_slot_index(spec, KEYMAP_SLOTS, CodecError::KeySlotOutOfRange)?;
    KeySlot::new(idx)
}

/// Resolve a key name, alias, `"slotNN"`, or raw index into a per-key [`LedSlot`].
pub fn resolve_led_slot(spec: &str) -> Result<LedSlot, CodecError> {
    let idx = resolve_slot_index(spec, LED_SLOTS, CodecError::LedSlotOutOfRange)?;
    LedSlot::new(idx)
}

/// Return the canonical key name for a keymap slot, or `"slotNN"` if unmapped.
pub fn key_slot_label(slot: KeySlot) -> String {
    key_slot_info(slot).map_or_else(
        || format!("slot{}", slot.get()),
        |info| info.name.to_owned(),
    )
}

/// Return the canonical key name for an LED slot, or `"slotNN"` if unmapped.
pub fn led_slot_label(slot: LedSlot) -> String {
    led_slot_info(slot).map_or_else(
        || format!("slot{}", slot.get()),
        |info| info.name.to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn counts_bijection_and_alias_integrity() {
        let slots = all_slots();
        assert_eq!(slots.len(), 114);

        let mut seen_slots = BTreeSet::new();
        let mut seen_names = BTreeSet::new();
        for info in slots {
            assert!(seen_slots.insert(info.slot), "duplicate slot {}", info.slot);
            assert!(seen_names.insert(info.name), "duplicate name {}", info.name);
            assert!(usize::from(info.slot) < LED_SLOTS);
            assert_eq!(info.row, info.slot / 18);
            assert_eq!(info.col, info.slot % 18);
            assert_eq!(resolve_key_slot(info.name).unwrap().get(), info.slot);
            assert_eq!(resolve_led_slot(info.name).unwrap().get(), info.slot);
        }

        let mut seen_aliases = BTreeSet::new();
        for info in slots {
            for &alias in info.aliases {
                assert_eq!(alias, alias.to_ascii_uppercase());
                assert!(
                    !seen_names.contains(alias),
                    "alias {alias} collides with canonical name"
                );
                assert!(seen_aliases.insert(alias), "duplicate alias {alias}");
                assert_eq!(resolve_key_slot(alias).unwrap().get(), info.slot);
                assert_eq!(resolve_led_slot(alias).unwrap().get(), info.slot);
            }
        }
    }

    #[test]
    fn hardware_anchors_match_python_parity() {
        let expected_km: &[(&str, u8)] = &[
            ("F1", 2),
            ("F2", 3),
            ("F3", 4),
            ("F4", 5),
            ("F5", 6),
            ("M1", 17),
            ("COPY", 18),
            ("M2", 35),
            ("PASTE", 36),
            ("M3", 53),
            ("CUT", 54),
            ("M4", 71),
            ("SELECT_ALL", 90),
        ];
        for &(name, slot) in expected_km {
            let info = key_slot_info(KeySlot::new(slot).unwrap()).unwrap();
            assert_eq!(info.name, name);
        }

        // Non-obvious hardware-confirmed slot coordinates (9 slots)
        let expected_non_obvious: &[(&str, u8)] = &[
            ("KP_7", 50),
            ("KP_8", 51),
            ("KP_9", 52),
            ("BACKSLASH", 67),
            ("ENTER", 85),
            ("LEFT", 99),
            ("DOWN", 100),
            ("UP", 101),
            ("RIGHT", 102),
        ];
        for &(name, slot) in expected_non_obvious {
            let info = led_slot_info(LedSlot::new(slot).unwrap()).unwrap();
            assert_eq!(info.name, name);
            assert_eq!(resolve_key_slot(name).unwrap().get(), slot);
            assert_eq!(resolve_led_slot(name).unwrap().get(), slot);
        }
    }

    #[test]
    fn number_row_digits_vs_slot_prefix_resolution() {
        // "0".."9" resolve to number-row keys (slots 29 and 20..28)
        assert_eq!(resolve_key_slot("1").unwrap().get(), 20);
        assert_eq!(resolve_key_slot("9").unwrap().get(), 28);
        assert_eq!(resolve_key_slot("0").unwrap().get(), 29);
        assert_eq!(resolve_led_slot("0").unwrap().get(), 29);

        // "slot0".."slot9" resolve to raw matrix indices 0..9
        for i in 0..=9u8 {
            assert_eq!(resolve_key_slot(&format!("slot{i}")).unwrap().get(), i);
            assert_eq!(resolve_led_slot(&format!("SLOT_{i}")).unwrap().get(), i);
        }
        assert_eq!(resolve_key_slot("slot158").unwrap().get(), 158);
        assert_eq!(resolve_led_slot("slot143").unwrap().get(), 143);

        // Aliases, case-insensitivity, hyphens/spaces, raw numbers & hex
        assert_eq!(resolve_key_slot("select-all").unwrap().get(), 90);
        assert_eq!(resolve_key_slot("select all").unwrap().get(), 90);
        assert_eq!(resolve_key_slot("page-up").unwrap().get(), 118);
        assert_eq!(resolve_key_slot("page-down").unwrap().get(), 121);
        assert_eq!(resolve_key_slot("kp-enter").unwrap().get(), 106);
        assert_eq!(resolve_key_slot("fn_scrlk").unwrap().get(), 112);
        assert_eq!(resolve_key_slot("fn_insert").unwrap().get(), 115);
        assert_eq!(resolve_key_slot("17").unwrap().get(), 17);
        assert_eq!(resolve_key_slot("0x11").unwrap().get(), 17);
        assert_eq!(resolve_key_slot("0x00").unwrap().get(), 0);
        assert_eq!(resolve_key_slot("158").unwrap().get(), 158);
        assert_eq!(resolve_led_slot("143").unwrap().get(), 143);

        // Labels
        assert_eq!(key_slot_label(KeySlot::new(17).unwrap()), "M1");
        assert_eq!(key_slot_label(KeySlot::new(0).unwrap()), "slot0");
        assert_eq!(led_slot_label(LedSlot::new(39).unwrap()), "W");
        assert_eq!(led_slot_label(LedSlot::new(140).unwrap()), "slot140");

        // Error cases
        for bad in [
            "",
            "   ",
            "159",
            "-1",
            "slot159",
            "slot-1",
            "slot__17",
            "NOT_A_KEY",
        ] {
            assert!(
                resolve_key_slot(bad).is_err(),
                "expected key err for {bad:?}"
            );
        }
        for bad in ["144", "158", "slot144", "slot158", "-1", "NOPE"] {
            assert!(
                resolve_led_slot(bad).is_err(),
                "expected led err for {bad:?}"
            );
        }
    }

    #[test]
    fn cross_check_against_real_backups() {
        let fn_raw = *include_bytes!("../../../../backups/fn_0x26.bin");
        let mut occupied = Vec::new();
        for slot in 0..KEYMAP_SLOTS {
            let entry = &fn_raw[slot * 4..slot * 4 + 4];
            if entry != [0, 0, 0, 0] {
                occupied.push(slot as u8);
                assert!(
                    key_slot_info(KeySlot::new(slot as u8).unwrap()).is_some(),
                    "occupied fn_0x26.bin slot {slot} is not mapped"
                );
            }
        }
        assert_eq!(occupied.len(), 101);

        let top_raw = *include_bytes!("../../../../backups/top_0x10.bin");
        let top_overridden: BTreeSet<u8> = (0..KEYMAP_SLOTS)
            .filter(|&s| top_raw[s * 4..s * 4 + 4] != [0, 0, 0, 0])
            .map(|s| s as u8)
            .collect();
        let expected_top: BTreeSet<u8> = [17, 18, 35, 36, 53, 54, 71, 90].into_iter().collect();
        assert_eq!(top_overridden, expected_top);
        for slot in top_overridden {
            assert!(key_slot_info(KeySlot::new(slot).unwrap()).is_some());
        }

        let light_raw = *include_bytes!("../../../../backups/lighting_0x12.bin");
        let lit_leds: BTreeSet<u8> = (0..LED_SLOTS)
            .filter(|&s| light_raw[512 + s * 4 + 1..512 + s * 4 + 4] != [0, 0, 0])
            .map(|s| s as u8)
            .collect();
        let expected_lit: BTreeSet<u8> = [39, 56, 57, 58].into_iter().collect();
        assert_eq!(lit_leds, expected_lit);
        for slot in lit_leds {
            assert!(led_slot_info(LedSlot::new(slot).unwrap()).is_some());
        }
    }
}
