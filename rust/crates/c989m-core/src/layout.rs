//! Physical 2D split ergonomic geometry and Lighting Zone presets for Cloud Nine C989M.
//!
//! Hardware provenance notice (*Works On My Machine / YMMV*): the 5-cluster split geometry
//! (left 2x5 macro column, split main halves with a `1u` channel, nav/arrows, numpad) and the
//! keycap-to-slot bijection were measured against a single retail Cloud Nine C989M unit
//! (`0c45:8006`, firmware `1.82.0.0`, SONiX `SN32F248B`). Coordinates are logical `1u` units
//! for rendering/hit-testing, not a mechanical CAD drawing; other batches may differ.

use crate::codec::LedSlot;
use crate::keymap::{LED_SLOTS, all_slots};

/// Logical visual cluster of the physical split ergonomic keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCluster {
    /// Left 2x5 macro and edit column (`Select All`, `M1`..`M4`, `Copy`, `Paste`, `Cut`, `LFn`, Backlight).
    LeftMacro,
    /// Left split alpha/number/function half.
    MainLeft,
    /// Right split alpha/number/function half.
    MainRight,
    /// System (`PrtSc`/`ScrLk`/`Pause`), 6-key nav block, and inverted-T arrows.
    Navigation,
    /// Full numpad cluster.
    Numpad,
}

/// Physical keycap rectangle in logical `1u` coordinates for rendering and hit-testing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalKey {
    /// Stable identifier (matches canonical keymap name or `"BACKLIGHT"`).
    pub id: &'static str,
    /// Primary keycap legend.
    pub label: &'static str,
    /// Optional secondary legend (e.g. shifted symbol or Fn hint).
    pub sublabel: Option<&'static str>,
    /// Matrix slot index (`0..159`), or `None` for non-addressable hardware keys like Backlight.
    pub slot: Option<u8>,
    /// Left edge in `1u` units.
    pub x: f32,
    /// Top edge in `1u` units.
    pub y: f32,
    /// Width in `1u` units.
    pub w: f32,
    /// Height in `1u` units.
    pub h: f32,
    /// Visual splay angle in degrees (positive = clockwise).
    pub angle_deg: f32,
    /// Physical cluster membership.
    pub cluster: KeyCluster,
    /// `true` for firmware-locked keys (`LFn`, `Backlight`, `RFn`) that cannot be remapped.
    pub locked: bool,
}

/// Quick-paint lighting zone presets matching ErgoFS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LightingZone {
    /// All mapped keys on the keyboard.
    All,
    /// `W`, `A`, `S`, `D`.
    Wasd,
    /// `Q`, `W`, `E`, `R`, `D`, `F`.
    Qwerdf,
    /// Number row `1`–`0`.
    Digits,
    /// Full numpad block.
    Numpad,
    /// Left macro & edit cluster (`M1`–`M4`, `Select All`, `Copy`, `Paste`, `Cut`).
    Macros,
    /// Arrow keys (`Up`, `Left`, `Down`, `Right`).
    Arrows,
}

// Zone slot tables use the LED-probed matrix indices from `keymap.rs` (0c45:8006, fw 1.82.0.0 —
// YMMV). Note the non-obvious numpad rows (`KP_7..KP_9 = 50..52`) and arrows (`99..102`).
const WASD_SLOTS: [u8; 4] = [39, 56, 57, 58];
const QWERDF_SLOTS: [u8; 6] = [38, 39, 40, 41, 58, 59];
const DIGITS_SLOTS: [u8; 10] = [20, 21, 22, 23, 24, 25, 26, 27, 28, 29];
const NUMPAD_SLOTS: [u8; 17] = [
    32, 33, 34, 50, 51, 52, 68, 69, 70, 86, 87, 88, 104, 105, 106, 122, 123,
];
const MACROS_SLOTS: [u8; 8] = [17, 18, 35, 36, 53, 54, 71, 90];
const ARROWS_SLOTS: [u8; 4] = [99, 100, 101, 102];

impl LightingZone {
    /// All 7 lighting zone presets in UI display order.
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Wasd,
        Self::Qwerdf,
        Self::Digits,
        Self::Numpad,
        Self::Macros,
        Self::Arrows,
    ];

    /// Short UI button label for this zone.
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Wasd => "WASD",
            Self::Qwerdf => "QWERDF",
            Self::Digits => "0-9",
            Self::Numpad => "Numpad",
            Self::Macros => "Macros",
            Self::Arrows => "Arrows",
        }
    }

    /// Return the per-key LED slots belonging to this zone.
    pub fn led_slots(self) -> Vec<LedSlot> {
        match self {
            Self::All => all_slots()
                .iter()
                .filter(|info| usize::from(info.slot) < LED_SLOTS)
                .filter_map(|info| LedSlot::new(info.slot).ok())
                .collect(),
            Self::Wasd => slots_to_leds(&WASD_SLOTS),
            Self::Qwerdf => slots_to_leds(&QWERDF_SLOTS),
            Self::Digits => slots_to_leds(&DIGITS_SLOTS),
            Self::Numpad => slots_to_leds(&NUMPAD_SLOTS),
            Self::Macros => slots_to_leds(&MACROS_SLOTS),
            Self::Arrows => slots_to_leds(&ARROWS_SLOTS),
        }
    }
}

fn slots_to_leds(slots: &[u8]) -> Vec<LedSlot> {
    slots
        .iter()
        .filter_map(|&slot| LedSlot::new(slot).ok())
        .collect()
}

/// Concise constructor for standard unlocked keys.
#[allow(clippy::too_many_arguments)]
const fn key(
    id: &'static str,
    label: &'static str,
    sublabel: Option<&'static str>,
    slot: u8,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cluster: KeyCluster,
) -> PhysicalKey {
    PhysicalKey {
        id,
        label,
        sublabel,
        slot: Some(slot),
        x,
        y,
        w,
        h,
        angle_deg: 0.0,
        cluster,
        locked: false,
    }
}

/// Concise constructor for firmware-locked keys (`LFn`, `Backlight`, `RFn`).
#[allow(clippy::too_many_arguments)]
const fn locked_key(
    id: &'static str,
    label: &'static str,
    sublabel: Option<&'static str>,
    slot: Option<u8>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cluster: KeyCluster,
) -> PhysicalKey {
    PhysicalKey {
        id,
        label,
        sublabel,
        slot,
        x,
        y,
        w,
        h,
        angle_deg: 0.0,
        cluster,
        locked: true,
    }
}

/// All 115 physical keys of the Cloud Nine C989M (ErgoFS) keyboard in logical `1u` coordinates:
/// 114 matrix-mapped switches (exact bijection with `keymap::all_slots()`) + 1 hardware-only
/// locked `BACKLIGHT` (`"☀"`) key with `slot: None`.
///
/// Split ergonomic geometry (cluster offsets, `1u` split channel, `2.75u` split spacebars,
/// `2u` numpad `+`/`Enter`/`0`) traced from one C989M unit (`0c45:8006`, fw `1.82.0.0`) — YMMV.
/// `BACKLIGHT` is handled internally by the firmware and has no addressable keymap/LED slot.
const PHYSICAL_KEYS: [PhysicalKey; 115] = [
    // =========================================================================
    // Cluster 1: Left 2x5 Macro & Edit Column (x = 0.0..2.0, y = 1.25..6.25)
    // =========================================================================
    key(
        "SELECT_ALL",
        "Sel",
        Some("All"),
        90,
        0.0,
        1.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    key(
        "M1",
        "M1",
        None,
        17,
        1.0,
        1.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    key(
        "COPY",
        "Copy",
        None,
        18,
        0.0,
        2.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    key(
        "M2",
        "M2",
        None,
        35,
        1.0,
        2.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    key(
        "PASTE",
        "Paste",
        None,
        36,
        0.0,
        3.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    key(
        "M3",
        "M3",
        None,
        53,
        1.0,
        3.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    key(
        "CUT",
        "Cut",
        None,
        54,
        0.0,
        4.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    key(
        "M4",
        "M4",
        None,
        71,
        1.0,
        4.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    locked_key(
        "LFN",
        "Fn",
        Some("L"),
        Some(72),
        0.0,
        5.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    locked_key(
        "BACKLIGHT",
        "☀",
        None,
        None,
        1.0,
        5.25,
        1.0,
        1.0,
        KeyCluster::LeftMacro,
    ),
    // =========================================================================
    // Cluster 2: Left Split Main Half (x = 2.6..9.85, 1.0u split to MainRight)
    // =========================================================================
    // Row 0 (Function row, y = 0.0)
    key(
        "ESC",
        "Esc",
        None,
        1,
        2.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "F1",
        "F1",
        Some("Media"),
        2,
        4.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "F2",
        "F2",
        Some("Play"),
        3,
        5.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "F3",
        "F3",
        Some("Stop"),
        4,
        6.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "F4",
        "F4",
        Some("Prev"),
        5,
        7.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "F5",
        "F5",
        Some("Next"),
        6,
        8.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    // Row 1 (Number row, y = 1.25)
    key(
        "GRAVE",
        "`",
        Some("~"),
        19,
        2.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "1",
        "1",
        Some("!"),
        20,
        3.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "2",
        "2",
        Some("@"),
        21,
        4.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "3",
        "3",
        Some("#"),
        22,
        5.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "4",
        "4",
        Some("$"),
        23,
        6.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "5",
        "5",
        Some("%"),
        24,
        7.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "6",
        "6",
        Some("^"),
        25,
        8.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    // Row 2 (QWERTY row, y = 2.25)
    key(
        "TAB",
        "Tab",
        None,
        37,
        2.6,
        2.25,
        1.5,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "Q",
        "Q",
        None,
        38,
        4.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "W",
        "W",
        None,
        39,
        5.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "E",
        "E",
        None,
        40,
        6.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "R",
        "R",
        None,
        41,
        7.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "T",
        "T",
        None,
        42,
        8.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    // Row 3 (Home row, y = 3.25)
    key(
        "CAPSLOCK",
        "Caps",
        None,
        55,
        2.6,
        3.25,
        1.75,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "A",
        "A",
        None,
        56,
        4.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "S",
        "S",
        None,
        57,
        5.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "D",
        "D",
        None,
        58,
        6.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "F",
        "F",
        None,
        59,
        7.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "G",
        "G",
        None,
        60,
        8.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    // Row 4 (Shift row, y = 4.25)
    key(
        "LSHIFT",
        "Shift",
        None,
        73,
        2.6,
        4.25,
        2.25,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "Z",
        "Z",
        None,
        74,
        4.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "X",
        "X",
        None,
        75,
        5.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "C",
        "C",
        None,
        76,
        6.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "V",
        "V",
        None,
        77,
        7.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "B",
        "B",
        None,
        78,
        8.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainLeft,
    ),
    // Row 5 (Bottom row with 2.75u left split spacebar, y = 5.25)
    key(
        "LCTRL",
        "Ctrl",
        None,
        91,
        2.6,
        5.25,
        1.5,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "LWIN",
        "Super",
        None,
        92,
        4.1,
        5.25,
        1.25,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "LALT",
        "Alt",
        None,
        93,
        5.35,
        5.25,
        1.5,
        1.0,
        KeyCluster::MainLeft,
    ),
    key(
        "LSPACE",
        "Space",
        Some("L"),
        94,
        6.85,
        5.25,
        2.75,
        1.0,
        KeyCluster::MainLeft,
    ),
    // =========================================================================
    // Cluster 3: Right Split Main Half (1.0u split channel, flush right at 18.6)
    // =========================================================================
    // Row 0 (Function row, y = 0.0)
    key(
        "F6",
        "F6",
        None,
        7,
        10.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "F7",
        "F7",
        None,
        8,
        11.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "F8",
        "F8",
        None,
        9,
        12.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "F9",
        "F9",
        None,
        10,
        14.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "F10",
        "F10",
        None,
        11,
        15.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "F11",
        "F11",
        None,
        12,
        16.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "F12",
        "F12",
        None,
        13,
        17.6,
        0.0,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    // Row 1 (Number row, y = 1.25)
    key(
        "7",
        "7",
        Some("&"),
        26,
        10.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "8",
        "8",
        Some("*"),
        27,
        11.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "9",
        "9",
        Some("("),
        28,
        12.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "0",
        "0",
        Some(")"),
        29,
        13.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "MINUS",
        "-",
        Some("_"),
        30,
        14.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "EQUAL",
        "=",
        Some("+"),
        31,
        15.6,
        1.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "BACKSPACE",
        "Bksp",
        None,
        103,
        16.6,
        1.25,
        2.0,
        1.0,
        KeyCluster::MainRight,
    ),
    // Row 2 (QWERTY row, y = 2.25)
    key(
        "Y",
        "Y",
        None,
        43,
        10.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "U",
        "U",
        None,
        44,
        11.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "I",
        "I",
        None,
        45,
        12.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "O",
        "O",
        None,
        46,
        13.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "P",
        "P",
        None,
        47,
        14.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "LBRACKET",
        "[",
        Some("{"),
        48,
        15.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "RBRACKET",
        "]",
        Some("}"),
        49,
        16.1,
        2.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "BACKSLASH",
        "\\",
        Some("|"),
        67,
        17.1,
        2.25,
        1.5,
        1.0,
        KeyCluster::MainRight,
    ),
    // Row 3 (Home row, y = 3.25)
    key(
        "H",
        "H",
        None,
        61,
        10.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "J",
        "J",
        None,
        62,
        11.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "K",
        "K",
        None,
        63,
        12.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "L",
        "L",
        None,
        64,
        13.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "SEMICOLON",
        ";",
        Some(":"),
        65,
        14.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "APOSTROPHE",
        "'",
        Some("\""),
        66,
        15.35,
        3.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "ENTER",
        "Enter",
        None,
        85,
        16.35,
        3.25,
        2.25,
        1.0,
        KeyCluster::MainRight,
    ),
    // Row 4 (Shift row, y = 4.25)
    key(
        "N",
        "N",
        None,
        79,
        10.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "M",
        "M",
        None,
        80,
        11.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "COMMA",
        ",",
        Some("<"),
        81,
        12.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "PERIOD",
        ".",
        Some(">"),
        82,
        13.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "SLASH",
        "/",
        Some("?"),
        83,
        14.85,
        4.25,
        1.0,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "RSHIFT",
        "Shift",
        None,
        84,
        15.85,
        4.25,
        2.75,
        1.0,
        KeyCluster::MainRight,
    ),
    // Row 5 (Bottom row with 2.75u right split spacebar + locked RFN, y = 5.25)
    key(
        "RSPACE",
        "Space",
        Some("R"),
        109,
        10.6,
        5.25,
        2.75,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "RALT",
        "Alt",
        None,
        95,
        13.35,
        5.25,
        1.25,
        1.0,
        KeyCluster::MainRight,
    ),
    locked_key(
        "RFN",
        "Fn",
        Some("R"),
        Some(96),
        14.6,
        5.25,
        1.25,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "MENU",
        "Menu",
        None,
        97,
        15.85,
        5.25,
        1.25,
        1.0,
        KeyCluster::MainRight,
    ),
    key(
        "RCTRL",
        "Ctrl",
        None,
        98,
        17.1,
        5.25,
        1.5,
        1.0,
        KeyCluster::MainRight,
    ),
    // =========================================================================
    // Cluster 4: System, 6-Key Navigation & Inverted-T Arrows (x = 19.0..22.0)
    // =========================================================================
    key(
        "PRTSC",
        "PrtSc",
        Some("ScrLk"),
        112,
        19.0,
        0.0,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "SCRLK",
        "ScrLk",
        None,
        113,
        20.0,
        0.0,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "PAUSE",
        "Pause",
        Some("Ins"),
        115,
        21.0,
        0.0,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "INSERT",
        "Ins",
        None,
        116,
        19.0,
        1.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "HOME",
        "Home",
        None,
        117,
        20.0,
        1.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "PGUP",
        "PgUp",
        None,
        118,
        21.0,
        1.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "DELETE",
        "Del",
        None,
        119,
        19.0,
        2.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "END",
        "End",
        None,
        120,
        20.0,
        2.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "PGDN",
        "PgDn",
        None,
        121,
        21.0,
        2.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "UP",
        "Up",
        None,
        101,
        20.0,
        4.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "LEFT",
        "Left",
        None,
        99,
        19.0,
        5.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "DOWN",
        "Down",
        None,
        100,
        20.0,
        5.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    key(
        "RIGHT",
        "Right",
        None,
        102,
        21.0,
        5.25,
        1.0,
        1.0,
        KeyCluster::Navigation,
    ),
    // =========================================================================
    // Cluster 5: Full Numpad (x = 22.4..26.4, tall 2u +/Enter, wide 2u 0)
    // =========================================================================
    key(
        "NUMLOCK",
        "Num",
        None,
        32,
        22.4,
        1.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_SLASH",
        "/",
        None,
        33,
        23.4,
        1.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_ASTERISK",
        "*",
        None,
        34,
        24.4,
        1.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_MINUS",
        "-",
        None,
        122,
        25.4,
        1.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_7",
        "7",
        Some("Home"),
        50,
        22.4,
        2.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_8",
        "8",
        Some("Up"),
        51,
        23.4,
        2.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_9",
        "9",
        Some("PgUp"),
        52,
        24.4,
        2.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_PLUS",
        "+",
        None,
        123,
        25.4,
        2.25,
        1.0,
        2.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_4",
        "4",
        Some("Left"),
        68,
        22.4,
        3.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_5",
        "5",
        None,
        69,
        23.4,
        3.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_6",
        "6",
        Some("Right"),
        70,
        24.4,
        3.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_1",
        "1",
        Some("End"),
        86,
        22.4,
        4.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_2",
        "2",
        Some("Down"),
        87,
        23.4,
        4.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_3",
        "3",
        Some("PgDn"),
        88,
        24.4,
        4.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_ENTER",
        "Ent",
        None,
        106,
        25.4,
        4.25,
        1.0,
        2.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_0",
        "0",
        Some("Ins"),
        104,
        22.4,
        5.25,
        2.0,
        1.0,
        KeyCluster::Numpad,
    ),
    key(
        "KP_DOT",
        ".",
        Some("Del"),
        105,
        24.4,
        5.25,
        1.0,
        1.0,
        KeyCluster::Numpad,
    ),
];

/// Return the static physical layout geometry of the Cloud Nine C989M keyboard.
pub const fn physical_keys() -> &'static [PhysicalKey] {
    &PHYSICAL_KEYS
}

/// Return the overall `(width, height)` bounding box of [`physical_keys`] in `1u` units.
pub const fn layout_bounds() -> (f32, f32) {
    (26.4, 6.25)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::codec::KeySlot;
    use crate::keymap::key_slot_info;

    #[test]
    fn zero_overlapping_key_rects_and_exact_bounds() {
        let keys = physical_keys();
        let (bw, bh) = layout_bounds();
        assert_eq!(keys.len(), 115);

        let mut max_x: f32 = 0.0;
        let mut max_y: f32 = 0.0;

        for (i, a) in keys.iter().enumerate() {
            assert!(a.w > 0.0 && a.h > 0.0, "non-positive size on {}", a.id);
            assert!(a.x >= 0.0 && a.y >= 0.0, "negative origin on {}", a.id);
            let a_right = a.x + a.w;
            let a_bottom = a.y + a.h;
            max_x = max_x.max(a_right);
            max_y = max_y.max(a_bottom);
            assert!(a_right <= bw + 1e-4, "{} exceeds layout width", a.id);
            assert!(a_bottom <= bh + 1e-4, "{} exceeds layout height", a.id);

            for b in &keys[i + 1..] {
                let eps = 1e-4;
                let sep_x = (a.x + a.w) <= b.x + eps || (b.x + b.w) <= a.x + eps;
                let sep_y = (a.y + a.h) <= b.y + eps || (b.y + b.h) <= a.y + eps;
                assert!(
                    sep_x || sep_y,
                    "overlapping physical keys: {} ({},{} {}x{}) and {} ({},{} {}x{})",
                    a.id,
                    a.x,
                    a.y,
                    a.w,
                    a.h,
                    b.id,
                    b.x,
                    b.y,
                    b.w,
                    b.h
                );
            }
        }

        assert!((max_x - bw).abs() < 1e-4, "max_x={max_x} != bw={bw}");
        assert!((max_y - bh).abs() < 1e-4, "max_y={max_y} != bh={bh}");
    }

    #[test]
    fn full_slot_bijection_and_locked_keys() {
        let keys = physical_keys();
        let mut layout_slots = BTreeSet::new();
        let mut locked_ids = BTreeSet::new();

        for k in keys {
            if k.locked {
                locked_ids.insert(k.id);
            }
            if let Some(slot) = k.slot {
                assert!(
                    layout_slots.insert(slot),
                    "duplicate slot {slot} on physical key {}",
                    k.id
                );
                let info = key_slot_info(KeySlot::new(slot).unwrap()).unwrap();
                assert_eq!(
                    info.name, k.id,
                    "physical key id {} disagrees with keymap name {} for slot {slot}",
                    k.id, info.name
                );
            } else {
                assert_eq!(k.id, "BACKLIGHT");
                assert_eq!(k.label, "☀");
                assert!(k.locked);
            }
        }

        let keymap_slots: BTreeSet<u8> = all_slots().iter().map(|i| i.slot).collect();
        assert_eq!(layout_slots, keymap_slots);
        assert_eq!(layout_slots.len(), 114);
        assert_eq!(
            locked_ids,
            ["BACKLIGHT", "LFN", "RFN"].into_iter().collect()
        );

        // Verify central 1.0u split channel and split spacebar / numpad dimensions
        let find = |id: &str| keys.iter().find(|k| k.id == id).unwrap();
        let lspace = find("LSPACE");
        let rspace = find("RSPACE");
        assert!((lspace.w - 2.75).abs() < 1e-4);
        assert!((rspace.w - 2.75).abs() < 1e-4);
        assert!(((rspace.x - (lspace.x + lspace.w)) - 1.0).abs() < 1e-4);

        let kp_plus = find("KP_PLUS");
        let kp_enter = find("KP_ENTER");
        let kp_0 = find("KP_0");
        assert!((kp_plus.w - 1.0).abs() < 1e-4 && (kp_plus.h - 2.0).abs() < 1e-4);
        assert!((kp_enter.w - 1.0).abs() < 1e-4 && (kp_enter.h - 2.0).abs() < 1e-4);
        assert!((kp_0.w - 2.0).abs() < 1e-4 && (kp_0.h - 1.0).abs() < 1e-4);
    }

    #[test]
    fn lighting_zone_presets_match_expected_counts_and_slots() {
        assert_eq!(LightingZone::ALL.len(), 7);
        assert_eq!(LightingZone::All.led_slots().len(), 114);
        assert_eq!(
            LightingZone::Wasd
                .led_slots()
                .iter()
                .map(|s| s.get())
                .collect::<Vec<_>>(),
            vec![39, 56, 57, 58]
        );
        assert_eq!(
            LightingZone::Qwerdf
                .led_slots()
                .iter()
                .map(|s| s.get())
                .collect::<Vec<_>>(),
            vec![38, 39, 40, 41, 58, 59]
        );
        assert_eq!(LightingZone::Digits.led_slots().len(), 10);
        assert_eq!(
            LightingZone::Numpad
                .led_slots()
                .iter()
                .map(|s| s.get())
                .collect::<Vec<_>>(),
            vec![
                32, 33, 34, 50, 51, 52, 68, 69, 70, 86, 87, 88, 104, 105, 106, 122, 123
            ]
        );
        assert_eq!(LightingZone::Macros.led_slots().len(), 8);
        assert_eq!(
            LightingZone::Arrows
                .led_slots()
                .iter()
                .map(|s| s.get())
                .collect::<Vec<_>>(),
            vec![99, 100, 101, 102]
        );
    }
}
