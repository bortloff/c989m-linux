//! Domain value types and encoding/decoding helpers for keymaps, lighting, RGB, and Smart Wheel.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors produced when parsing or constructing bounded C989M domain values.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CodecError {
    /// Invalid RGB hex string.
    #[error("Invalid RGB hex '{0}' (expected RRGGBB or #RRGGBB)")]
    InvalidRgb(String),
    /// Brightness value outside `0..=6`.
    #[error("Brightness {0} out of range (expected 0..=6)")]
    BrightnessOutOfRange(u8),
    /// Speed value outside `0..=9`.
    #[error("Speed {0} out of range (expected 0..=9)")]
    SpeedOutOfRange(u8),
    /// Keymap slot outside `0..159`.
    #[error("Keymap slot {0} out of range (expected 0..=158)")]
    KeySlotOutOfRange(u16),
    /// Per-key LED slot outside `0..144`.
    #[error("Per-key LED slot {0} out of range (expected 0..=143)")]
    LedSlotOutOfRange(u16),
    /// Smart Wheel slot outside `1..=4` (or `0..4`).
    #[error("Wheel slot {0} out of range (expected 1..=4)")]
    WheelSlotOutOfRange(u8),
    /// Unrecognized lighting mode name or ID.
    #[error("Unknown lighting mode '{0}'")]
    UnknownLightMode(String),
    /// Unrecognized Smart Wheel function name or ID.
    #[error(
        "Unknown wheel function '{0}' (expected 0..=5 or volume/task/scroll/brightness/hscroll/backlight)"
    )]
    UnknownWheelFunc(String),
    /// Invalid key specification string.
    #[error("Invalid key spec: {0}")]
    InvalidKeySpec(String),
    /// Invalid slot specification string.
    #[error("Unknown slot '{0}'")]
    UnknownSlot(String),
}

/// 24-bit RGB LED color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rgb {
    /// Red channel (`0..=255`).
    pub r: u8,
    /// Green channel (`0..=255`).
    pub g: u8,
    /// Blue channel (`0..=255`).
    pub b: u8,
}

impl Rgb {
    /// LED off (`#000000`).
    pub const OFF: Self = Self { r: 0, g: 0, b: 0 };
    /// Pure white (`#ffffff`).
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
    };

    /// Construct a new RGB color.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Convert to a `[r, g, b]` array.
    pub const fn to_bytes(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    /// Parse `#RRGGBB` or `RRGGBB` into [`Rgb`].
    pub fn parse_hex(s: &str) -> Result<Self, CodecError> {
        let trimmed = s.trim();
        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(CodecError::InvalidRgb(s.to_owned()));
        }
        let r =
            u8::from_str_radix(&hex[0..2], 16).map_err(|_| CodecError::InvalidRgb(s.to_owned()))?;
        let g =
            u8::from_str_radix(&hex[2..4], 16).map_err(|_| CodecError::InvalidRgb(s.to_owned()))?;
        let b =
            u8::from_str_radix(&hex[4..6], 16).map_err(|_| CodecError::InvalidRgb(s.to_owned()))?;
        Ok(Self { r, g, b })
    }

    /// Parse `#RRGGBB`, `RRGGBB`, or `"off"` (case-insensitive) into [`Rgb`].
    pub fn parse_led_color(s: &str) -> Result<Self, CodecError> {
        if s.trim().eq_ignore_ascii_case("off") {
            return Ok(Self::OFF);
        }
        Self::parse_hex(s)
    }

    /// Format as lowercase `#rrggbb`.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// Validated lighting brightness level (`0..=6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Brightness(u8);

impl Brightness {
    /// Minimum brightness (off).
    pub const MIN: u8 = 0;
    /// Maximum brightness.
    pub const MAX: u8 = 6;

    /// Construct a validated brightness level (`0..=6`).
    pub const fn new(value: u8) -> Result<Self, CodecError> {
        if value <= Self::MAX {
            Ok(Self(value))
        } else {
            Err(CodecError::BrightnessOutOfRange(value))
        }
    }

    /// Construct a brightness level clamped to `0..=6`.
    pub const fn clamped(value: u8) -> Self {
        if value > Self::MAX {
            Self(Self::MAX)
        } else {
            Self(value)
        }
    }

    /// Return the underlying brightness value (`0..=6`).
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for Brightness {
    fn default() -> Self {
        Self(5)
    }
}

/// Validated lighting animation speed (`0..=9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Speed(u8);

impl Speed {
    /// Slowest animation speed.
    pub const MIN: u8 = 0;
    /// Fastest animation speed.
    pub const MAX: u8 = 9;

    /// Construct a validated animation speed (`0..=9`).
    pub const fn new(value: u8) -> Result<Self, CodecError> {
        if value <= Self::MAX {
            Ok(Self(value))
        } else {
            Err(CodecError::SpeedOutOfRange(value))
        }
    }

    /// Construct an animation speed clamped to `0..=9`.
    pub const fn clamped(value: u8) -> Self {
        if value > Self::MAX {
            Self(Self::MAX)
        } else {
            Self(value)
        }
    }

    /// Return the underlying speed value (`0..=9`).
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for Speed {
    fn default() -> Self {
        Self(5)
    }
}

/// Validated keymap matrix slot index (`0..159`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct KeySlot(u8);

impl KeySlot {
    /// Total number of 4-byte keymap slots in Top (`0x10`) and Fn (`0x26`) tables.
    pub const COUNT: usize = 159;

    /// Construct a validated keymap slot (`0..=158`).
    pub const fn new(index: u8) -> Result<Self, CodecError> {
        if (index as usize) < Self::COUNT {
            Ok(Self(index))
        } else {
            Err(CodecError::KeySlotOutOfRange(index as u16))
        }
    }

    /// Return the underlying `0..=158` slot index.
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Return the slot index as `usize`.
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Validated per-key LED matrix slot index (`0..144`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LedSlot(u8);

impl LedSlot {
    /// Total number of 4-byte per-key LED slots in the Lighting (`0x12`) table.
    pub const COUNT: usize = 144;

    /// Construct a validated per-key LED slot (`0..=143`).
    pub const fn new(index: u8) -> Result<Self, CodecError> {
        if (index as usize) < Self::COUNT {
            Ok(Self(index))
        } else {
            Err(CodecError::LedSlotOutOfRange(index as u16))
        }
    }

    /// Return the underlying `0..=143` slot index.
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Return the slot index as `usize`.
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Validated Smart Wheel slot index (`0..4` internal, `1..=4` user-facing).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct WheelSlotIndex(u8);

impl WheelSlotIndex {
    /// Number of Smart Wheel slots.
    pub const COUNT: usize = 4;
    /// All 4 Smart Wheel slots in order (`1..=4`).
    pub const ALL: [Self; 4] = [Self(0), Self(1), Self(2), Self(3)];

    /// Construct from a 0-based index (`0..=3`).
    pub const fn from_zero_based(index: u8) -> Result<Self, CodecError> {
        if (index as usize) < Self::COUNT {
            Ok(Self(index))
        } else {
            Err(CodecError::WheelSlotOutOfRange(index))
        }
    }

    /// Construct from a 1-based user slot number (`1..=4`).
    pub const fn from_one_based(slot: u8) -> Result<Self, CodecError> {
        if slot >= 1 && slot <= 4 {
            Ok(Self(slot - 1))
        } else {
            Err(CodecError::WheelSlotOutOfRange(slot))
        }
    }

    /// Return the 0-based index (`0..=3`).
    pub const fn zero_based(self) -> usize {
        self.0 as usize
    }

    /// Return the 1-based slot number (`1..=4`).
    pub const fn one_based(self) -> u8 {
        self.0 + 1
    }
}

/// Canonical modifier bit order matching `c989m/codec.py::_CANONICAL_MODS`.
const CANONICAL_MODS: [(u8, &str, &str); 8] = [
    (0x01, "ctrl", "C"),
    (0x02, "shift", "S"),
    (0x04, "alt", "A"),
    (0x08, "super", "M"),
    (0x10, "rctrl", "RC"),
    (0x20, "rshift", "RS"),
    (0x40, "ralt", "RA"),
    (0x80, "rsuper", "RM"),
];

/// Parse a modifier name (already lowercased & trimmed) into its HID bitmask.
fn modifier_bit_from_name(name: &str) -> Option<u8> {
    match name {
        "lctrl" | "ctrl" => Some(0x01),
        "lshift" | "shift" => Some(0x02),
        "lalt" | "alt" => Some(0x04),
        "lsuper" | "super" | "win" => Some(0x08),
        "rctrl" => Some(0x10),
        "rshift" => Some(0x20),
        "ralt" => Some(0x40),
        "rsuper" => Some(0x80),
        _ => None,
    }
}

/// Parse an unsigned integer string supporting `0x` hex, `0o` octal, `0b` binary, or base-10 decimal.
pub(crate) fn parse_u32_auto_radix(raw: &str) -> Option<u32> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('+') || s.starts_with('-') {
        return None;
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return u32::from_str_radix(hex, 16).ok();
    }
    if let Some(oct) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        if oct.is_empty() || !oct.bytes().all(|b| matches!(b, b'0'..=b'7')) {
            return None;
        }
        return u32::from_str_radix(oct, 8).ok();
    }
    if let Some(bin) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        if bin.is_empty() || !bin.bytes().all(|b| matches!(b, b'0' | b'1')) {
            return None;
        }
        return u32::from_str_radix(bin, 2).ok();
    }
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok()
}

/// Decoded 4-byte keymap slot binding in Top (`0x10`) or Fn (`0x26`) tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyBinding {
    /// `00 00 00 00` — firmware default key behavior.
    Default,
    /// `05 03 00 00` — disabled / blank key.
    Blank,
    /// `02 <mods> <usage> 00` — standard HID keyboard key with optional modifier bitmask.
    Key {
        /// HID modifier bitmask (`LCtrl=0x01..RSuper=0x80`).
        mods: u8,
        /// USB HID Keyboard/Keypad Page (`0x07`) usage code.
        usage: u8,
    },
    /// `01 01 <mask> 00` — mouse button bitmask (`left=0x01..forward=0x10`).
    Mouse(u8),
    /// `03 <lo> <hi> 00` — USB HID Consumer Control Page (`0x0C`) 16-bit usage code.
    Consumer(u16),
    /// `05 02 <code> 00` — vendor host-software trigger code.
    HostTrigger(u8),
    /// Unrecognized raw 4-byte vendor encoding preserved verbatim.
    Raw([u8; 4]),
}

impl KeyBinding {
    /// Parse a `c989mctl`-compatible key spec string (`default`, `blank`, `f13`, `ctrl+shift+x`, `mouse:back`, `consumer:0x0183`, `raw:XXXXXXXX`).
    pub fn parse(spec: &str) -> Result<Self, CodecError> {
        let s = spec.trim().to_ascii_lowercase();
        if s.is_empty() {
            return Err(CodecError::InvalidKeySpec(
                "Empty key specification".to_owned(),
            ));
        }
        if matches!(s.as_str(), "default" | "reset") {
            return Ok(Self::Default);
        }
        if matches!(s.as_str(), "blank" | "disable" | "none") {
            return Ok(Self::Blank);
        }
        if let Some(raw_hex) = s.strip_prefix("raw:") {
            let compact: String = raw_hex
                .chars()
                .filter(|c| !c.is_ascii_whitespace())
                .collect();
            if compact.len() != 8 || !compact.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(CodecError::InvalidKeySpec(
                    "raw: expects exactly 4 bytes (8 hex chars)".to_owned(),
                ));
            }
            let b0 = u8::from_str_radix(&compact[0..2], 16)
                .map_err(|_| CodecError::InvalidKeySpec(spec.to_owned()))?;
            let b1 = u8::from_str_radix(&compact[2..4], 16)
                .map_err(|_| CodecError::InvalidKeySpec(spec.to_owned()))?;
            let b2 = u8::from_str_radix(&compact[4..6], 16)
                .map_err(|_| CodecError::InvalidKeySpec(spec.to_owned()))?;
            let b3 = u8::from_str_radix(&compact[6..8], 16)
                .map_err(|_| CodecError::InvalidKeySpec(spec.to_owned()))?;
            return Ok(Self::decode([b0, b1, b2, b3]));
        }
        if let Some(code_str) = s.strip_prefix("consumer:") {
            let val = parse_u32_auto_radix(code_str).ok_or_else(|| {
                CodecError::InvalidKeySpec(format!("Invalid consumer code '{code_str}'"))
            })?;
            let code = u16::try_from(val).map_err(|_| {
                CodecError::InvalidKeySpec(format!("Consumer code out of range: {val}"))
            })?;
            return Ok(Self::Consumer(code));
        }
        if let Some(btn_str) = s.strip_prefix("mouse:") {
            let trimmed_btn = btn_str.trim();
            if let Some(mask) = mouse_button_from_name(trimmed_btn) {
                return Ok(Self::Mouse(mask));
            }
            let val = parse_u32_auto_radix(trimmed_btn).ok_or_else(|| {
                CodecError::InvalidKeySpec(format!("Invalid mouse button '{trimmed_btn}'"))
            })?;
            let mask = u8::try_from(val).map_err(|_| {
                CodecError::InvalidKeySpec(format!("Mouse mask out of range: {val}"))
            })?;
            return Ok(Self::Mouse(mask));
        }

        let parts: Vec<&str> = s
            .split('+')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        let Some((&last, mod_parts)) = parts.split_last() else {
            return Err(CodecError::InvalidKeySpec(
                "Empty key specification".to_owned(),
            ));
        };

        let mut mods = 0u8;
        for &part in mod_parts {
            let bit = modifier_bit_from_name(part)
                .ok_or_else(|| CodecError::InvalidKeySpec(format!("Unknown modifier '{part}'")))?;
            mods |= bit;
        }

        let usage = if let Some(hex) = last.strip_prefix("0x") {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(CodecError::InvalidKeySpec(format!("Unknown key '{last}'")));
            }
            let val = u32::from_str_radix(hex, 16)
                .map_err(|_| CodecError::InvalidKeySpec(format!("Unknown key '{last}'")))?;
            u8::try_from(val).map_err(|_| {
                CodecError::InvalidKeySpec(format!("HID usage out of range: '{last}'"))
            })?
        } else if let Some(u) = hid_usage_from_name(last) {
            u
        } else {
            return Err(CodecError::InvalidKeySpec(format!("Unknown key '{last}'")));
        };

        Ok(Self::Key { mods, usage })
    }

    /// Decode a 4-byte keymap slot entry.
    pub const fn decode(bytes: [u8; 4]) -> Self {
        match bytes {
            [0x00, 0x00, 0x00, 0x00] => Self::Default,
            [0x05, 0x03, 0x00, 0x00] => Self::Blank,
            [0x01, 0x01, mask, 0x00] => Self::Mouse(mask),
            [0x02, mods, usage, 0x00] => Self::Key { mods, usage },
            [0x03, lo, hi, 0x00] => Self::Consumer(u16::from_le_bytes([lo, hi])),
            [0x05, 0x02, code, 0x00] => Self::HostTrigger(code),
            raw => Self::Raw(raw),
        }
    }

    /// Encode this binding to its 4-byte wire representation.
    pub const fn encode(self) -> [u8; 4] {
        match self {
            Self::Default => [0x00, 0x00, 0x00, 0x00],
            Self::Blank => [0x05, 0x03, 0x00, 0x00],
            Self::Key { mods, usage } => [0x02, mods, usage, 0x00],
            Self::Mouse(mask) => [0x01, 0x01, mask, 0x00],
            Self::Consumer(code) => {
                let [lo, hi] = code.to_le_bytes();
                [0x03, lo, hi, 0x00]
            }
            Self::HostTrigger(code) => [0x05, 0x02, code, 0x00],
            Self::Raw(raw) => raw,
        }
    }

    /// Format into a round-trippable `c989mctl` key spec string.
    pub fn format_spec(self) -> String {
        match self {
            Self::Default => "default".to_owned(),
            Self::Blank => "blank".to_owned(),
            Self::Key { mods, usage } => {
                let mut parts: Vec<String> = Vec::new();
                for (bit, name, _) in CANONICAL_MODS {
                    if mods & bit != 0 {
                        parts.push(name.to_owned());
                    }
                }
                let key =
                    hid_usage_name(usage).map_or_else(|| format!("0x{usage:02x}"), str::to_owned);
                parts.push(key);
                parts.join("+")
            }
            Self::Mouse(mask) => mouse_button_name(mask).map_or_else(
                || format!("mouse:0x{mask:02x}"),
                |name| format!("mouse:{name}"),
            ),
            Self::Consumer(code) => format!("consumer:0x{code:04x}"),
            Self::HostTrigger(code) => format!("raw:0502{code:02x}00"),
            Self::Raw([b0, b1, b2, b3]) => format!("raw:{b0:02x}{b1:02x}{b2:02x}{b3:02x}"),
        }
    }

    /// Compact legend string suitable for keycap rendering.
    pub fn short_label(self) -> String {
        match self {
            Self::Default => String::new(),
            Self::Blank => "OFF".to_owned(),
            Self::Key { mods, usage } => {
                let key_short = short_hid_key_label(usage);
                if mods == 0 {
                    key_short
                } else {
                    let mut parts: Vec<&str> = Vec::new();
                    for (bit, _, short) in CANONICAL_MODS {
                        if mods & bit != 0 {
                            parts.push(short);
                        }
                    }
                    format!("{}+{key_short}", parts.join("+"))
                }
            }
            Self::Mouse(mask) => match mask {
                0x01 => "LMB".to_owned(),
                0x02 => "RMB".to_owned(),
                0x04 => "MMB".to_owned(),
                0x08 => "MB4".to_owned(),
                0x10 => "MB5".to_owned(),
                other => format!("M{other:02X}"),
            },
            Self::Consumer(code) => match code {
                0x00B5 => "NEXT".to_owned(),
                0x00B6 => "PREV".to_owned(),
                0x00B7 => "STOP".to_owned(),
                0x00CD => "PLAY".to_owned(),
                0x00E2 => "MUTE".to_owned(),
                0x00E9 => "VOL+".to_owned(),
                0x00EA => "VOL-".to_owned(),
                0x0183 => "MEDIA".to_owned(),
                0x0192 => "CALC".to_owned(),
                other => format!("C:{other:04X}"),
            },
            Self::HostTrigger(code) => format!("H:{code:02X}"),
            Self::Raw([b0, b1, b2, b3]) => format!("{b0:02X}{b1:02X}{b2:02X}{b3:02X}"),
        }
    }

    /// Returns `true` if this binding emits an extended function key (`F13`–`F24`, usage `0x68..=0x73`).
    pub const fn is_extended_fn(self) -> bool {
        matches!(
            self,
            Self::Key {
                usage: 0x68..=0x73,
                ..
            }
        )
    }
}

/// Compact uppercase legend for a USB HID Keyboard/Keypad usage code (`0x07`).
fn short_hid_key_label(usage: u8) -> String {
    match usage {
        0x28 => "ENT".to_owned(),
        0x29 => "ESC".to_owned(),
        0x2A => "BKSP".to_owned(),
        0x2B => "TAB".to_owned(),
        0x2C => "SPC".to_owned(),
        0x2D => "-".to_owned(),
        0x2E => "=".to_owned(),
        0x2F => "[".to_owned(),
        0x30 => "]".to_owned(),
        0x31 => "\\".to_owned(),
        0x33 => ";".to_owned(),
        0x34 => "'".to_owned(),
        0x35 => "`".to_owned(),
        0x36 => ",".to_owned(),
        0x37 => ".".to_owned(),
        0x38 => "/".to_owned(),
        0x39 => "CAPS".to_owned(),
        0x46 => "PRT".to_owned(),
        0x47 => "SLK".to_owned(),
        0x48 => "PAU".to_owned(),
        0x49 => "INS".to_owned(),
        0x4A => "HOM".to_owned(),
        0x4B => "PGU".to_owned(),
        0x4C => "DEL".to_owned(),
        0x4D => "END".to_owned(),
        0x4E => "PGD".to_owned(),
        0x4F => "RGT".to_owned(),
        0x50 => "LFT".to_owned(),
        0x51 => "DWN".to_owned(),
        0x52 => "UP".to_owned(),
        0x53 => "NUM".to_owned(),
        0x54 => "KP/".to_owned(),
        0x55 => "KP*".to_owned(),
        0x56 => "KP-".to_owned(),
        0x57 => "KP+".to_owned(),
        0x58 => "KPE".to_owned(),
        0x63 => "KP.".to_owned(),
        0x65 => "MENU".to_owned(),
        other => {
            hid_usage_name(other).map_or_else(|| format!("0x{other:02X}"), str::to_ascii_uppercase)
        }
    }
}

/// All 20 onboard C989M lighting modes (`0x01..=0x13` built-in + `0x80` User Define).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightMode {
    /// `0x01` — Static solid color.
    Static,
    /// `0x02` — Colorful.
    Colorful,
    /// `0x03` — Falling.
    Falling,
    /// `0x04` — Glittering.
    Glittering,
    /// `0x05` — Breath.
    Breath,
    /// `0x06` — Spectrum.
    Spectrum,
    /// `0x07` — Volcano.
    Volcano,
    /// `0x08` — Scrolling.
    Scrolling,
    /// `0x09` — Rolling.
    Rolling,
    /// `0x0A` — Pinwheel.
    Pinwheel,
    /// `0x0B` — Explode.
    Explode,
    /// `0x0C` — Launch.
    Launch,
    /// `0x0D` — Ripples.
    Ripples,
    /// `0x0E` — Flowing.
    Flowing,
    /// `0x0F` — Sine.
    Sine,
    /// `0x10` — Tilt.
    Tilt,
    /// `0x11` — Shuttle.
    Shuttle,
    /// `0x12` — Single-on.
    SingleOn,
    /// `0x13` — Single-off.
    SingleOff,
    /// `0x80` — User define (per-key RGB).
    UserDefine,
}

impl LightMode {
    /// All 20 modes in table preset order (`0..=19`).
    pub const ALL: [Self; 20] = [
        Self::Static,
        Self::Colorful,
        Self::Falling,
        Self::Glittering,
        Self::Breath,
        Self::Spectrum,
        Self::Volcano,
        Self::Scrolling,
        Self::Rolling,
        Self::Pinwheel,
        Self::Explode,
        Self::Launch,
        Self::Ripples,
        Self::Flowing,
        Self::Sine,
        Self::Tilt,
        Self::Shuttle,
        Self::SingleOn,
        Self::SingleOff,
        Self::UserDefine,
    ];

    /// Firmware wire mode ID (`0x01..=0x13` or `0x80`).
    pub const fn id(self) -> u8 {
        match self {
            Self::Static => 0x01,
            Self::Colorful => 0x02,
            Self::Falling => 0x03,
            Self::Glittering => 0x04,
            Self::Breath => 0x05,
            Self::Spectrum => 0x06,
            Self::Volcano => 0x07,
            Self::Scrolling => 0x08,
            Self::Rolling => 0x09,
            Self::Pinwheel => 0x0A,
            Self::Explode => 0x0B,
            Self::Launch => 0x0C,
            Self::Ripples => 0x0D,
            Self::Flowing => 0x0E,
            Self::Sine => 0x0F,
            Self::Tilt => 0x10,
            Self::Shuttle => 0x11,
            Self::SingleOn => 0x12,
            Self::SingleOff => 0x13,
            Self::UserDefine => 0x80,
        }
    }

    /// Index into the 20-entry preset array (`0..=19`).
    pub const fn preset_index(self) -> usize {
        match self {
            Self::Static => 0,
            Self::Colorful => 1,
            Self::Falling => 2,
            Self::Glittering => 3,
            Self::Breath => 4,
            Self::Spectrum => 5,
            Self::Volcano => 6,
            Self::Scrolling => 7,
            Self::Rolling => 8,
            Self::Pinwheel => 9,
            Self::Explode => 10,
            Self::Launch => 11,
            Self::Ripples => 12,
            Self::Flowing => 13,
            Self::Sine => 14,
            Self::Tilt => 15,
            Self::Shuttle => 16,
            Self::SingleOn => 17,
            Self::SingleOff => 18,
            Self::UserDefine => 19,
        }
    }

    /// Canonical `c989mctl` profile name (`"static"`, ..., `"user"`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Colorful => "colorful",
            Self::Falling => "falling",
            Self::Glittering => "glittering",
            Self::Breath => "breath",
            Self::Spectrum => "spectrum",
            Self::Volcano => "volcano",
            Self::Scrolling => "scrolling",
            Self::Rolling => "rolling",
            Self::Pinwheel => "pinwheel",
            Self::Explode => "explode",
            Self::Launch => "launch",
            Self::Ripples => "ripples",
            Self::Flowing => "flowing",
            Self::Sine => "sine",
            Self::Tilt => "tilt",
            Self::Shuttle => "shuttle",
            Self::SingleOn => "single-on",
            Self::SingleOff => "single-off",
            Self::UserDefine => "user",
        }
    }

    /// Human-friendly display label for UI buttons.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Static => "Static",
            Self::Colorful => "Colorful",
            Self::Falling => "Falling",
            Self::Glittering => "Glittering",
            Self::Breath => "Breath",
            Self::Spectrum => "Spectrum",
            Self::Volcano => "Volcano",
            Self::Scrolling => "Scrolling",
            Self::Rolling => "Rolling",
            Self::Pinwheel => "Pinwheel",
            Self::Explode => "Explode",
            Self::Launch => "Launch",
            Self::Ripples => "Ripples",
            Self::Flowing => "Flowing",
            Self::Sine => "Sine",
            Self::Tilt => "Tilt",
            Self::Shuttle => "Shuttle",
            Self::SingleOn => "Single-On",
            Self::SingleOff => "Single-Off",
            Self::UserDefine => "User Define",
        }
    }

    /// Convert a strict firmware wire mode byte (`0x01..=0x13` or `0x80`) into [`LightMode`].
    ///
    /// Unlike [`Self::from_id`], rejects the CLI/profile alias `20` (`0x14`), which is invalid in flash.
    pub fn from_wire_id(id: u8) -> Result<Self, CodecError> {
        match id {
            0x01 => Ok(Self::Static),
            0x02 => Ok(Self::Colorful),
            0x03 => Ok(Self::Falling),
            0x04 => Ok(Self::Glittering),
            0x05 => Ok(Self::Breath),
            0x06 => Ok(Self::Spectrum),
            0x07 => Ok(Self::Volcano),
            0x08 => Ok(Self::Scrolling),
            0x09 => Ok(Self::Rolling),
            0x0A => Ok(Self::Pinwheel),
            0x0B => Ok(Self::Explode),
            0x0C => Ok(Self::Launch),
            0x0D => Ok(Self::Ripples),
            0x0E => Ok(Self::Flowing),
            0x0F => Ok(Self::Sine),
            0x10 => Ok(Self::Tilt),
            0x11 => Ok(Self::Shuttle),
            0x12 => Ok(Self::SingleOn),
            0x13 => Ok(Self::SingleOff),
            0x80 => Ok(Self::UserDefine),
            other => Err(CodecError::UnknownLightMode(format!("0x{other:02x}"))),
        }
    }

    /// Convert a mode ID (`0x01..=0x13`, CLI alias `20`, or `0x80`) into [`LightMode`].
    pub fn from_id(id: u8) -> Result<Self, CodecError> {
        if id == 20 {
            return Ok(Self::UserDefine);
        }
        Self::from_wire_id(id)
    }

    /// Parse a lighting mode name or numeric ID string (decimal or `0x` hex, including `20` -> `UserDefine`).
    pub fn parse(s: &str) -> Result<Self, CodecError> {
        let low = s.trim().to_ascii_lowercase();
        for mode in Self::ALL {
            if mode.name() == low {
                return Ok(mode);
            }
        }
        if let Some(val) = parse_u32_auto_radix(&low)
            && let Ok(id) = u8::try_from(val)
            && let Ok(mode) = Self::from_id(id)
        {
            return Ok(mode);
        }
        Err(CodecError::UnknownLightMode(s.to_owned()))
    }
}

/// Decoded 16-byte lighting preset or active mode record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightRecord {
    /// Mode identifier.
    pub mode: LightMode,
    /// Primary RGB color.
    pub color: Rgb,
    /// Whether full-spectrum / rainbow cycling is active.
    pub rainbow: bool,
    /// Brightness (`0..=6`).
    pub brightness: Brightness,
    /// Speed (`0..=9`).
    pub speed: Speed,
}

impl Default for LightRecord {
    fn default() -> Self {
        Self {
            mode: LightMode::Static,
            color: Rgb::new(0x22, 0xD3, 0xEE),
            rainbow: false,
            brightness: Brightness::default(),
            speed: Speed::default(),
        }
    }
}

impl LightRecord {
    /// Decode a 16-byte lighting record using strict wire mode IDs (`0x01..=0x13` or `0x80`).
    pub fn decode(bytes: &[u8; 16]) -> Result<Self, CodecError> {
        Ok(Self {
            mode: LightMode::from_wire_id(bytes[0])?,
            color: Rgb::new(bytes[1], bytes[2], bytes[3]),
            rainbow: bytes[8] != 0,
            brightness: Brightness::new(bytes[9])?,
            speed: Speed::new(bytes[10])?,
        })
    }

    /// Encode this record onto an existing 16-byte base, preserving reserved bytes and `0xAA 0x55` tail.
    pub const fn encode(self, base: &[u8; 16]) -> [u8; 16] {
        let mut out = *base;
        out[0] = self.mode.id();
        out[1] = self.color.r;
        out[2] = self.color.g;
        out[3] = self.color.b;
        out[8] = if self.rainbow { 1 } else { 0 };
        out[9] = self.brightness.get();
        out[10] = self.speed.get();
        out[14] = 0xAA;
        out[15] = 0x55;
        out
    }

    /// Encode into a fresh zero-initialized 16-byte record with `0xAA 0x55` tail.
    pub const fn encode_fresh(self) -> [u8; 16] {
        self.encode(&[0u8; 16])
    }
}

/// Smart Wheel slot function ID (`0..=5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum WheelFunc {
    /// `0` — Volume control.
    Volume = 0,
    /// `1` — Task switcher.
    TaskSwitcher = 1,
    /// `2` — Vertical scroll.
    VerticalScroll = 2,
    /// `3` — Screen brightness.
    Brightness = 3,
    /// `4` — Horizontal scroll.
    HorizontalScroll = 4,
    /// `5` — Keyboard backlight brightness.
    KeyboardBacklight = 5,
}

impl WheelFunc {
    /// All 6 valid Smart Wheel functions.
    pub const ALL: [Self; 6] = [
        Self::Volume,
        Self::TaskSwitcher,
        Self::VerticalScroll,
        Self::Brightness,
        Self::HorizontalScroll,
        Self::KeyboardBacklight,
    ];

    /// Numeric firmware ID (`0..=5`).
    pub const fn id(self) -> u8 {
        self as u8
    }

    /// Canonical `c989mctl` profile name (`"volume"`, `"task"`, `"scroll"`, `"brightness"`, `"hscroll"`, `"backlight"`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::TaskSwitcher => "task",
            Self::VerticalScroll => "scroll",
            Self::Brightness => "brightness",
            Self::HorizontalScroll => "hscroll",
            Self::KeyboardBacklight => "backlight",
        }
    }

    /// Human-friendly display label.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Volume => "Volume",
            Self::TaskSwitcher => "Task Switcher",
            Self::VerticalScroll => "Vertical Scroll",
            Self::Brightness => "Display Brightness",
            Self::HorizontalScroll => "Horizontal Scroll",
            Self::KeyboardBacklight => "Keyboard Backlight",
        }
    }

    /// Convert a numeric firmware ID (`0..=5`) into [`WheelFunc`].
    pub fn from_id(id: u8) -> Result<Self, CodecError> {
        match id {
            0 => Ok(Self::Volume),
            1 => Ok(Self::TaskSwitcher),
            2 => Ok(Self::VerticalScroll),
            3 => Ok(Self::Brightness),
            4 => Ok(Self::HorizontalScroll),
            5 => Ok(Self::KeyboardBacklight),
            other => Err(CodecError::UnknownWheelFunc(other.to_string())),
        }
    }

    /// Parse a Smart Wheel function name, alias, or numeric ID string (`0..=5`, decimal or `0x` hex).
    pub fn parse(s: &str) -> Result<Self, CodecError> {
        let low = s.trim().to_ascii_lowercase();
        match low.as_str() {
            "volume" => Ok(Self::Volume),
            "task" => Ok(Self::TaskSwitcher),
            "scroll" => Ok(Self::VerticalScroll),
            "brightness" => Ok(Self::Brightness),
            "hscroll" | "horizontal-scroll" | "horizontal_scroll" | "horiz-scroll" | "func4" => {
                Ok(Self::HorizontalScroll)
            }
            "backlight"
            | "kb-brightness"
            | "kbd-brightness"
            | "keyboard-brightness"
            | "keyboard-backlight"
            | "func5" => Ok(Self::KeyboardBacklight),
            _ => {
                if let Some(val) = parse_u32_auto_radix(&low)
                    && let Ok(id) = u8::try_from(val)
                    && let Ok(func) = Self::from_id(id)
                {
                    return Ok(func);
                }
                Err(CodecError::UnknownWheelFunc(s.to_owned()))
            }
        }
    }
}

/// Decoded 4-byte Smart Wheel slot record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WheelSlot {
    /// Assigned dial function.
    pub func: WheelFunc,
    /// Indicator ring RGB color.
    pub color: Rgb,
}

impl WheelSlot {
    /// Decode a 4-byte Smart Wheel slot record.
    pub fn decode(bytes: [u8; 4]) -> Result<Self, CodecError> {
        Ok(Self {
            func: WheelFunc::from_id(bytes[0])?,
            color: Rgb::new(bytes[1], bytes[2], bytes[3]),
        })
    }

    /// Encode this slot to its 4-byte wire format.
    pub const fn encode(self) -> [u8; 4] {
        [self.func.id(), self.color.r, self.color.g, self.color.b]
    }
}

/// Read a single key binding from a 640-byte Top or Fn keymap table.
pub fn read_key_binding(table: &[u8; 640], slot: KeySlot) -> KeyBinding {
    let off = slot.as_usize() * 4;
    KeyBinding::decode([table[off], table[off + 1], table[off + 2], table[off + 3]])
}

/// Write a single key binding into a 640-byte Top or Fn keymap table.
pub fn write_key_binding(table: &mut [u8; 640], slot: KeySlot, binding: KeyBinding) {
    let off = slot.as_usize() * 4;
    table[off..off + 4].copy_from_slice(&binding.encode());
}

/// Read the active chunk-17 lighting record from a 1152-byte lighting table.
pub fn read_active_lighting(table: &[u8; 1152]) -> Result<LightRecord, CodecError> {
    let mut buf = [0u8; 16];
    buf.copy_from_slice(&table[1088..1104]);
    LightRecord::decode(&buf)
}

/// Read one of the 20 preset lighting records from a 1152-byte lighting table.
pub fn read_lighting_preset(
    table: &[u8; 1152],
    mode: LightMode,
) -> Result<LightRecord, CodecError> {
    let off = mode.preset_index() * 16;
    let mut buf = [0u8; 16];
    buf.copy_from_slice(&table[off..off + 16]);
    LightRecord::decode(&buf)
}

/// Write a lighting record into its preset slot and optionally activate it in chunk 17.
pub fn write_lighting_record(table: &mut [u8; 1152], record: LightRecord, activate: bool) {
    let off = record.mode.preset_index() * 16;
    let mut base = [0u8; 16];
    base.copy_from_slice(&table[off..off + 16]);
    let encoded = record.encode(&base);
    table[off..off + 16].copy_from_slice(&encoded);
    if activate {
        table[1088..1104].copy_from_slice(&encoded);
    }
}

/// Read a per-key RGB LED color from a 1152-byte lighting table.
pub const fn read_per_key_led(table: &[u8; 1152], slot: LedSlot) -> Rgb {
    let off = 512 + slot.as_usize() * 4;
    Rgb::new(table[off + 1], table[off + 2], table[off + 3])
}

/// Write a per-key RGB LED color into a 1152-byte lighting table (preserving `0x80` prefix).
pub const fn write_per_key_led(table: &mut [u8; 1152], slot: LedSlot, color: Rgb) {
    let off = 512 + slot.as_usize() * 4;
    table[off] = 0x80;
    table[off + 1] = color.r;
    table[off + 2] = color.g;
    table[off + 3] = color.b;
}

/// Read one of the 4 Smart Wheel slots from a 64-byte wheel table.
pub fn read_wheel_slot(table: &[u8; 64], idx: WheelSlotIndex) -> Result<WheelSlot, CodecError> {
    let off = idx.zero_based() * 4;
    WheelSlot::decode([table[off], table[off + 1], table[off + 2], table[off + 3]])
}

/// Write one of the 4 Smart Wheel slots into a 64-byte wheel table.
pub fn write_wheel_slot(table: &mut [u8; 64], idx: WheelSlotIndex, slot: WheelSlot) {
    let off = idx.zero_based() * 4;
    table[off..off + 4].copy_from_slice(&slot.encode());
}

/// Look up a USB HID Keyboard/Keypad usage code (`0x07`) by canonical name or alias.
///
/// Mirrors `c989m/codec.py::HID_KEYS` 1:1.
#[allow(clippy::too_many_lines)]
pub fn hid_usage_from_name(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "a" => Some(0x04),
        "b" => Some(0x05),
        "c" => Some(0x06),
        "d" => Some(0x07),
        "e" => Some(0x08),
        "f" => Some(0x09),
        "g" => Some(0x0A),
        "h" => Some(0x0B),
        "i" => Some(0x0C),
        "j" => Some(0x0D),
        "k" => Some(0x0E),
        "l" => Some(0x0F),
        "m" => Some(0x10),
        "n" => Some(0x11),
        "o" => Some(0x12),
        "p" => Some(0x13),
        "q" => Some(0x14),
        "r" => Some(0x15),
        "s" => Some(0x16),
        "t" => Some(0x17),
        "u" => Some(0x18),
        "v" => Some(0x19),
        "w" => Some(0x1A),
        "x" => Some(0x1B),
        "y" => Some(0x1C),
        "z" => Some(0x1D),
        "1" => Some(0x1E),
        "2" => Some(0x1F),
        "3" => Some(0x20),
        "4" => Some(0x21),
        "5" => Some(0x22),
        "6" => Some(0x23),
        "7" => Some(0x24),
        "8" => Some(0x25),
        "9" => Some(0x26),
        "0" => Some(0x27),
        "enter" | "return" => Some(0x28),
        "esc" | "escape" => Some(0x29),
        "backspace" => Some(0x2A),
        "tab" => Some(0x2B),
        "space" => Some(0x2C),
        "minus" => Some(0x2D),
        "equal" => Some(0x2E),
        "lbracket" => Some(0x2F),
        "rbracket" => Some(0x30),
        "backslash" => Some(0x31),
        "semicolon" => Some(0x33),
        "apostrophe" => Some(0x34),
        "grave" => Some(0x35),
        "comma" => Some(0x36),
        "period" => Some(0x37),
        "slash" => Some(0x38),
        "capslock" => Some(0x39),
        "f1" => Some(0x3A),
        "f2" => Some(0x3B),
        "f3" => Some(0x3C),
        "f4" => Some(0x3D),
        "f5" => Some(0x3E),
        "f6" => Some(0x3F),
        "f7" => Some(0x40),
        "f8" => Some(0x41),
        "f9" => Some(0x42),
        "f10" => Some(0x43),
        "f11" => Some(0x44),
        "f12" => Some(0x45),
        "print" | "prtsc" => Some(0x46),
        "scrlk" | "scrolllock" => Some(0x47),
        "pause" => Some(0x48),
        "insert" => Some(0x49),
        "home" => Some(0x4A),
        "pgup" | "pageup" => Some(0x4B),
        "delete" | "del" => Some(0x4C),
        "end" => Some(0x4D),
        "pgdn" | "pagedown" => Some(0x4E),
        "right" => Some(0x4F),
        "left" => Some(0x50),
        "down" => Some(0x51),
        "up" => Some(0x52),
        "numlock" => Some(0x53),
        "kp_slash" => Some(0x54),
        "kp_asterisk" => Some(0x55),
        "kp_minus" => Some(0x56),
        "kp_plus" => Some(0x57),
        "kp_enter" => Some(0x58),
        "kp_1" => Some(0x59),
        "kp_2" => Some(0x5A),
        "kp_3" => Some(0x5B),
        "kp_4" => Some(0x5C),
        "kp_5" => Some(0x5D),
        "kp_6" => Some(0x5E),
        "kp_7" => Some(0x5F),
        "kp_8" => Some(0x60),
        "kp_9" => Some(0x61),
        "kp_0" => Some(0x62),
        "kp_dot" => Some(0x63),
        "menu" => Some(0x65),
        "f13" => Some(0x68),
        "f14" => Some(0x69),
        "f15" => Some(0x6A),
        "f16" => Some(0x6B),
        "f17" => Some(0x6C),
        "f18" => Some(0x6D),
        "f19" => Some(0x6E),
        "f20" => Some(0x6F),
        "f21" => Some(0x70),
        "f22" => Some(0x71),
        "f23" => Some(0x72),
        "f24" => Some(0x73),
        "lctrl" => Some(0xE0),
        "lshift" => Some(0xE1),
        "lalt" => Some(0xE2),
        "lsuper" => Some(0xE3),
        "rctrl" => Some(0xE4),
        "rshift" => Some(0xE5),
        "ralt" => Some(0xE6),
        "rsuper" => Some(0xE7),
        _ => None,
    }
}

/// Look up the canonical `c989mctl` key name for a USB HID usage code (`0x07`).
///
/// Mirrors `c989m/codec.py::HID_KEY_NAMES` 1:1 (first alias wins).
#[allow(clippy::too_many_lines)]
pub const fn hid_usage_name(usage: u8) -> Option<&'static str> {
    match usage {
        0x04 => Some("a"),
        0x05 => Some("b"),
        0x06 => Some("c"),
        0x07 => Some("d"),
        0x08 => Some("e"),
        0x09 => Some("f"),
        0x0A => Some("g"),
        0x0B => Some("h"),
        0x0C => Some("i"),
        0x0D => Some("j"),
        0x0E => Some("k"),
        0x0F => Some("l"),
        0x10 => Some("m"),
        0x11 => Some("n"),
        0x12 => Some("o"),
        0x13 => Some("p"),
        0x14 => Some("q"),
        0x15 => Some("r"),
        0x16 => Some("s"),
        0x17 => Some("t"),
        0x18 => Some("u"),
        0x19 => Some("v"),
        0x1A => Some("w"),
        0x1B => Some("x"),
        0x1C => Some("y"),
        0x1D => Some("z"),
        0x1E => Some("1"),
        0x1F => Some("2"),
        0x20 => Some("3"),
        0x21 => Some("4"),
        0x22 => Some("5"),
        0x23 => Some("6"),
        0x24 => Some("7"),
        0x25 => Some("8"),
        0x26 => Some("9"),
        0x27 => Some("0"),
        0x28 => Some("enter"),
        0x29 => Some("esc"),
        0x2A => Some("backspace"),
        0x2B => Some("tab"),
        0x2C => Some("space"),
        0x2D => Some("minus"),
        0x2E => Some("equal"),
        0x2F => Some("lbracket"),
        0x30 => Some("rbracket"),
        0x31 => Some("backslash"),
        0x33 => Some("semicolon"),
        0x34 => Some("apostrophe"),
        0x35 => Some("grave"),
        0x36 => Some("comma"),
        0x37 => Some("period"),
        0x38 => Some("slash"),
        0x39 => Some("capslock"),
        0x3A => Some("f1"),
        0x3B => Some("f2"),
        0x3C => Some("f3"),
        0x3D => Some("f4"),
        0x3E => Some("f5"),
        0x3F => Some("f6"),
        0x40 => Some("f7"),
        0x41 => Some("f8"),
        0x42 => Some("f9"),
        0x43 => Some("f10"),
        0x44 => Some("f11"),
        0x45 => Some("f12"),
        0x46 => Some("print"),
        0x47 => Some("scrlk"),
        0x48 => Some("pause"),
        0x49 => Some("insert"),
        0x4A => Some("home"),
        0x4B => Some("pgup"),
        0x4C => Some("delete"),
        0x4D => Some("end"),
        0x4E => Some("pgdn"),
        0x4F => Some("right"),
        0x50 => Some("left"),
        0x51 => Some("down"),
        0x52 => Some("up"),
        0x53 => Some("numlock"),
        0x54 => Some("kp_slash"),
        0x55 => Some("kp_asterisk"),
        0x56 => Some("kp_minus"),
        0x57 => Some("kp_plus"),
        0x58 => Some("kp_enter"),
        0x59 => Some("kp_1"),
        0x5A => Some("kp_2"),
        0x5B => Some("kp_3"),
        0x5C => Some("kp_4"),
        0x5D => Some("kp_5"),
        0x5E => Some("kp_6"),
        0x5F => Some("kp_7"),
        0x60 => Some("kp_8"),
        0x61 => Some("kp_9"),
        0x62 => Some("kp_0"),
        0x63 => Some("kp_dot"),
        0x65 => Some("menu"),
        0x68 => Some("f13"),
        0x69 => Some("f14"),
        0x6A => Some("f15"),
        0x6B => Some("f16"),
        0x6C => Some("f17"),
        0x6D => Some("f18"),
        0x6E => Some("f19"),
        0x6F => Some("f20"),
        0x70 => Some("f21"),
        0x71 => Some("f22"),
        0x72 => Some("f23"),
        0x73 => Some("f24"),
        0xE0 => Some("lctrl"),
        0xE1 => Some("lshift"),
        0xE2 => Some("lalt"),
        0xE3 => Some("lsuper"),
        0xE4 => Some("rctrl"),
        0xE5 => Some("rshift"),
        0xE6 => Some("ralt"),
        0xE7 => Some("rsuper"),
        _ => None,
    }
}

/// Look up a mouse button mask (`0x01..=0x10`) by name (`left`, `right`, `middle`, `back`, `forward`).
pub fn mouse_button_from_name(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "left" => Some(0x01),
        "right" => Some(0x02),
        "middle" => Some(0x04),
        "back" => Some(0x08),
        "forward" => Some(0x10),
        _ => None,
    }
}

/// Look up the canonical name for a mouse button bitmask.
pub const fn mouse_button_name(mask: u8) -> Option<&'static str> {
    match mask {
        0x01 => Some("left"),
        0x02 => Some("right"),
        0x04 => Some("middle"),
        0x08 => Some("back"),
        0x10 => Some("forward"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_parse_and_format() {
        assert_eq!(
            Rgb::parse_hex("#22D3EE").unwrap(),
            Rgb::new(0x22, 0xD3, 0xEE)
        );
        assert_eq!(
            Rgb::parse_hex("ff00aa").unwrap(),
            Rgb::new(0xFF, 0x00, 0xAA)
        );
        assert_eq!(Rgb::parse_hex("  #000000 ").unwrap(), Rgb::OFF);
        assert_eq!(Rgb::new(0x22, 0xD3, 0xEE).to_hex(), "#22d3ee");
        assert_eq!(Rgb::parse_led_color("off").unwrap(), Rgb::OFF);
        assert_eq!(Rgb::parse_led_color("OFF").unwrap(), Rgb::OFF);
        assert_eq!(
            Rgb::parse_led_color("#112233").unwrap(),
            Rgb::new(0x11, 0x22, 0x33)
        );

        for bad in ["", "#12345", "#1234567", "gggggg", "+12345", "ééé", "off"] {
            assert!(Rgb::parse_hex(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn brightness_speed_and_slot_bounds() {
        for v in 0..=6 {
            assert_eq!(Brightness::new(v).unwrap().get(), v);
        }
        assert!(Brightness::new(7).is_err());
        assert_eq!(Brightness::clamped(99).get(), 6);

        for v in 0..=9 {
            assert_eq!(Speed::new(v).unwrap().get(), v);
        }
        assert!(Speed::new(10).is_err());
        assert_eq!(Speed::clamped(255).get(), 9);

        assert!(KeySlot::new(0).is_ok());
        assert!(KeySlot::new(158).is_ok());
        assert!(KeySlot::new(159).is_err());

        assert!(LedSlot::new(0).is_ok());
        assert!(LedSlot::new(143).is_ok());
        assert!(LedSlot::new(144).is_err());

        assert_eq!(WheelSlotIndex::from_one_based(1).unwrap().zero_based(), 0);
        assert_eq!(WheelSlotIndex::from_one_based(4).unwrap().zero_based(), 3);
        assert!(WheelSlotIndex::from_one_based(0).is_err());
        assert!(WheelSlotIndex::from_one_based(5).is_err());
        assert!(WheelSlotIndex::from_zero_based(4).is_err());
    }

    #[test]
    fn key_binding_bidirectional_parity() {
        let cases: &[(&str, [u8; 4], &str)] = &[
            ("default", [0x00, 0x00, 0x00, 0x00], "default"),
            ("reset", [0x00, 0x00, 0x00, 0x00], "default"),
            ("blank", [0x05, 0x03, 0x00, 0x00], "blank"),
            ("disable", [0x05, 0x03, 0x00, 0x00], "blank"),
            ("none", [0x05, 0x03, 0x00, 0x00], "blank"),
            ("f13", [0x02, 0x00, 0x68, 0x00], "f13"),
            ("F24", [0x02, 0x00, 0x73, 0x00], "f24"),
            ("ctrl+shift+t", [0x02, 0x03, 0x17, 0x00], "ctrl+shift+t"),
            (
                "lctrl+lshift+alt+win+escape",
                [0x02, 0x0F, 0x29, 0x00],
                "ctrl+shift+alt+super+esc",
            ),
            (
                "rctrl+rshift+ralt+rsuper+return",
                [0x02, 0xF0, 0x28, 0x00],
                "rctrl+rshift+ralt+rsuper+enter",
            ),
            ("0x68", [0x02, 0x00, 0x68, 0x00], "f13"),
            ("ctrl+0x99", [0x02, 0x01, 0x99, 0x00], "ctrl+0x99"),
            ("mouse:left", [0x01, 0x01, 0x01, 0x00], "mouse:left"),
            ("mouse:back", [0x01, 0x01, 0x08, 0x00], "mouse:back"),
            ("mouse:0x1f", [0x01, 0x01, 0x1F, 0x00], "mouse:0x1f"),
            (
                "consumer:0x0183",
                [0x03, 0x83, 0x01, 0x00],
                "consumer:0x0183",
            ),
            (
                "consumer:0x00cd",
                [0x03, 0xCD, 0x00, 0x00],
                "consumer:0x00cd",
            ),
            ("consumer:183", [0x03, 0xB7, 0x00, 0x00], "consumer:0x00b7"),
            ("raw:05020100", [0x05, 0x02, 0x01, 0x00], "raw:05020100"),
            ("raw:99887766", [0x99, 0x88, 0x77, 0x66], "raw:99887766"),
        ];

        for &(input, expected_bytes, expected_canon) in cases {
            let parsed = KeyBinding::parse(input).unwrap();
            assert_eq!(
                parsed.encode(),
                expected_bytes,
                "encode mismatch for {input}"
            );
            let decoded = KeyBinding::decode(expected_bytes);
            assert_eq!(decoded, parsed, "decode mismatch for {input}");
            assert_eq!(
                decoded.format_spec(),
                expected_canon,
                "format mismatch for {input}"
            );
            assert_eq!(
                KeyBinding::parse(expected_canon).unwrap(),
                decoded,
                "round-trip mismatch for {expected_canon}"
            );
        }

        // Verify F13..F24 extended flag
        for f in 13..=24 {
            let b = KeyBinding::parse(&format!("f{f}")).unwrap();
            assert!(b.is_extended_fn(), "f{f} should be extended fn");
        }
        assert!(!KeyBinding::parse("f12").unwrap().is_extended_fn());

        // Verify invalid specs fail cleanly
        for bad in [
            "",
            "   ",
            "not_a_key",
            "bogusmod+a",
            "raw:1234",
            "raw:zzzzzzzz",
            "consumer:0x10000",
            "consumer:nope",
            "mouse:999",
            "mouse:nope",
            "0x100",
            "0xzz",
            "+++",
        ] {
            assert!(
                KeyBinding::parse(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn light_mode_all_20_and_numeric_parse() {
        assert_eq!(LightMode::ALL.len(), 20);
        for (idx, mode) in LightMode::ALL.into_iter().enumerate() {
            assert_eq!(mode.preset_index(), idx);
            let expected_id = if idx == 19 { 0x80 } else { (idx + 1) as u8 };
            assert_eq!(mode.id(), expected_id);
            assert_eq!(LightMode::from_id(expected_id).unwrap(), mode);
            assert_eq!(LightMode::parse(mode.name()).unwrap(), mode);
            assert_eq!(LightMode::parse(&expected_id.to_string()).unwrap(), mode);
            assert_eq!(
                LightMode::parse(&format!("0x{expected_id:02x}")).unwrap(),
                mode
            );
        }
        assert_eq!(LightMode::parse("20").unwrap(), LightMode::UserDefine);
        assert_eq!(LightMode::from_id(20).unwrap(), LightMode::UserDefine);
        assert!(LightMode::from_wire_id(0x14).is_err());
        assert_eq!(
            LightMode::from_wire_id(0x80).unwrap(),
            LightMode::UserDefine
        );
        assert!(LightMode::parse("0").is_err());
        assert!(LightMode::parse("21").is_err());
        assert!(LightMode::parse("unknown").is_err());
    }

    #[test]
    fn light_record_decode_rejects_cli_alias_0x14() {
        let mut raw = LightRecord {
            mode: LightMode::UserDefine,
            color: Rgb::new(0x11, 0x22, 0x33),
            rainbow: false,
            brightness: Brightness::new(5).unwrap(),
            speed: Speed::new(5).unwrap(),
        }
        .encode_fresh();
        assert_eq!(
            LightRecord::decode(&raw).unwrap().mode,
            LightMode::UserDefine
        );

        // Corrupt wire byte 0x14 (decimal 20) must be rejected on raw flash decode
        raw[0] = 0x14;
        assert_eq!(
            LightRecord::decode(&raw).unwrap_err(),
            CodecError::UnknownLightMode("0x14".to_owned())
        );
    }

    #[test]
    fn light_record_and_wheel_roundtrip_against_backups() {
        let lighting = *include_bytes!("../../../../backups/lighting_0x12.bin");
        let active = read_active_lighting(&lighting).unwrap();
        assert_eq!(active.mode, LightMode::Static);
        for mode in LightMode::ALL {
            let rec = read_lighting_preset(&lighting, mode).unwrap();
            assert_eq!(rec.mode, mode);
            let off = mode.preset_index() * 16;
            let mut base = [0u8; 16];
            base.copy_from_slice(&lighting[off..off + 16]);
            assert_eq!(rec.encode(&base), base);
        }

        let wheel = *include_bytes!("../../../../backups/wheel_0x24.bin");
        for idx in WheelSlotIndex::ALL {
            let slot = read_wheel_slot(&wheel, idx).unwrap();
            let off = idx.zero_based() * 4;
            assert_eq!(slot.encode(), &wheel[off..off + 4]);
        }

        for (s, expected) in [
            ("volume", WheelFunc::Volume),
            ("0", WheelFunc::Volume),
            ("0x0", WheelFunc::Volume),
            ("task", WheelFunc::TaskSwitcher),
            ("scroll", WheelFunc::VerticalScroll),
            ("brightness", WheelFunc::Brightness),
            ("hscroll", WheelFunc::HorizontalScroll),
            ("horizontal-scroll", WheelFunc::HorizontalScroll),
            ("horizontal_scroll", WheelFunc::HorizontalScroll),
            ("horiz-scroll", WheelFunc::HorizontalScroll),
            ("func4", WheelFunc::HorizontalScroll),
            ("4", WheelFunc::HorizontalScroll),
            ("backlight", WheelFunc::KeyboardBacklight),
            ("kb-brightness", WheelFunc::KeyboardBacklight),
            ("kbd-brightness", WheelFunc::KeyboardBacklight),
            ("keyboard-brightness", WheelFunc::KeyboardBacklight),
            ("keyboard-backlight", WheelFunc::KeyboardBacklight),
            ("func5", WheelFunc::KeyboardBacklight),
            ("0x5", WheelFunc::KeyboardBacklight),
        ] {
            assert_eq!(WheelFunc::parse(s).unwrap(), expected);
        }
        assert_eq!(WheelFunc::HorizontalScroll.name(), "hscroll");
        assert_eq!(
            WheelFunc::HorizontalScroll.display_name(),
            "Horizontal Scroll"
        );
        assert_eq!(WheelFunc::KeyboardBacklight.name(), "backlight");
        assert_eq!(
            WheelFunc::KeyboardBacklight.display_name(),
            "Keyboard Backlight"
        );
        assert!(WheelFunc::parse("6").is_err());
        assert!(WheelFunc::parse("invalid").is_err());
    }

    #[test]
    fn top_and_fn_backups_decode_cleanly() {
        let top = *include_bytes!("../../../../backups/top_0x10.bin");
        // M1 (slot 17) = F13, CUT (slot 54) = F20, SELECT_ALL (slot 90) = F17
        assert_eq!(
            read_key_binding(&top, KeySlot::new(17).unwrap()).format_spec(),
            "f13"
        );
        assert_eq!(
            read_key_binding(&top, KeySlot::new(35).unwrap()).format_spec(),
            "f14"
        );
        assert_eq!(
            read_key_binding(&top, KeySlot::new(53).unwrap()).format_spec(),
            "f15"
        );
        assert_eq!(
            read_key_binding(&top, KeySlot::new(71).unwrap()).format_spec(),
            "f16"
        );
        assert_eq!(
            read_key_binding(&top, KeySlot::new(90).unwrap()).format_spec(),
            "f17"
        );
        assert_eq!(
            read_key_binding(&top, KeySlot::new(18).unwrap()).format_spec(),
            "f18"
        );
        assert_eq!(
            read_key_binding(&top, KeySlot::new(36).unwrap()).format_spec(),
            "f19"
        );
        assert_eq!(
            read_key_binding(&top, KeySlot::new(54).unwrap()).format_spec(),
            "f20"
        );

        let fn_layer = *include_bytes!("../../../../backups/fn_0x26.bin");
        // F1..F5 consumer codes
        assert_eq!(
            read_key_binding(&fn_layer, KeySlot::new(2).unwrap()).format_spec(),
            "consumer:0x0183"
        );
        assert_eq!(
            read_key_binding(&fn_layer, KeySlot::new(3).unwrap()).format_spec(),
            "consumer:0x00cd"
        );
        assert_eq!(
            read_key_binding(&fn_layer, KeySlot::new(4).unwrap()).format_spec(),
            "consumer:0x00b7"
        );
        assert_eq!(
            read_key_binding(&fn_layer, KeySlot::new(5).unwrap()).format_spec(),
            "consumer:0x00b6"
        );
        assert_eq!(
            read_key_binding(&fn_layer, KeySlot::new(6).unwrap()).format_spec(),
            "consumer:0x00b5"
        );
        // PRTSC (112) -> scrlk, PAUSE (115) -> insert
        assert_eq!(
            read_key_binding(&fn_layer, KeySlot::new(112).unwrap()).format_spec(),
            "scrlk"
        );
        assert_eq!(
            read_key_binding(&fn_layer, KeySlot::new(115).unwrap()).format_spec(),
            "insert"
        );
    }
}
