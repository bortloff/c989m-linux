"""Encoding and decoding helpers for C989M lighting, Smart Wheel, and keymap entries."""

from __future__ import annotations

import re

_RGB_HEX_RE = re.compile(r"[0-9a-fA-F]{6}")
_HEX_USAGE_RE = re.compile(r"0[xX][0-9a-fA-F]+")

LIGHT_MODES: dict[str, int] = {
    "static": 0x01,
    "colorful": 0x02,
    "falling": 0x03,
    "glittering": 0x04,
    "breath": 0x05,
    "spectrum": 0x06,
    "volcano": 0x07,
    "scrolling": 0x08,
    "rolling": 0x09,
    "pinwheel": 0x0A,
    "explode": 0x0B,
    "launch": 0x0C,
    "ripples": 0x0D,
    "flowing": 0x0E,
    "sine": 0x0F,
    "tilt": 0x10,
    "shuttle": 0x11,
    "single-on": 0x12,
    "single-off": 0x13,
    "user": 0x80,
}
LIGHT_NAMES: dict[int, str] = {v: k for k, v in LIGHT_MODES.items()}

WHEEL_FUNCS: dict[str, int] = {
    "volume": 0,
    "task": 1,
    "scroll": 2,
    "brightness": 3,
    "hscroll": 4,
    "horizontal-scroll": 4,
    "horizontal_scroll": 4,
    "horiz-scroll": 4,
    "func4": 4,
    "backlight": 5,
    "kb-brightness": 5,
    "kbd-brightness": 5,
    "keyboard-brightness": 5,
    "keyboard-backlight": 5,
    "func5": 5,
}
WHEEL_NAMES: dict[int, str] = {
    0: "volume",
    1: "task",
    2: "scroll",
    3: "brightness",
    4: "hscroll",
    5: "backlight",
}

MOD_BITS: dict[str, int] = {
    "lctrl": 0x01,
    "ctrl": 0x01,
    "lshift": 0x02,
    "shift": 0x02,
    "lalt": 0x04,
    "alt": 0x04,
    "lsuper": 0x08,
    "super": 0x08,
    "win": 0x08,
    "rctrl": 0x10,
    "rshift": 0x20,
    "ralt": 0x40,
    "rsuper": 0x80,
}

_CANONICAL_MODS: tuple[tuple[int, str], ...] = (
    (0x01, "ctrl"),
    (0x02, "shift"),
    (0x04, "alt"),
    (0x08, "super"),
    (0x10, "rctrl"),
    (0x20, "rshift"),
    (0x40, "ralt"),
    (0x80, "rsuper"),
)

MOUSE_BUTTONS: dict[str, int] = {
    "left": 0x01,
    "right": 0x02,
    "middle": 0x04,
    "back": 0x08,
    "forward": 0x10,
}
MOUSE_BUTTON_NAMES: dict[int, str] = {v: k for k, v in MOUSE_BUTTONS.items()}

HID_KEYS: dict[str, int] = {
    **{chr(ord("a") + i): 0x04 + i for i in range(26)},
    **{str(i): 0x1E + i - 1 for i in range(1, 10)},
    "0": 0x27,
    "enter": 0x28,
    "return": 0x28,
    "esc": 0x29,
    "escape": 0x29,
    "backspace": 0x2A,
    "tab": 0x2B,
    "space": 0x2C,
    "minus": 0x2D,
    "equal": 0x2E,
    "lbracket": 0x2F,
    "rbracket": 0x30,
    "backslash": 0x31,
    "semicolon": 0x33,
    "apostrophe": 0x34,
    "grave": 0x35,
    "comma": 0x36,
    "period": 0x37,
    "slash": 0x38,
    "capslock": 0x39,
    **{f"f{i}": 0x3A + i - 1 for i in range(1, 13)},
    "print": 0x46,
    "prtsc": 0x46,
    "scrlk": 0x47,
    "scrolllock": 0x47,
    "pause": 0x48,
    "insert": 0x49,
    "home": 0x4A,
    "pgup": 0x4B,
    "pageup": 0x4B,
    "delete": 0x4C,
    "del": 0x4C,
    "end": 0x4D,
    "pgdn": 0x4E,
    "pagedown": 0x4E,
    "right": 0x4F,
    "left": 0x50,
    "down": 0x51,
    "up": 0x52,
    "numlock": 0x53,
    "kp_slash": 0x54,
    "kp_asterisk": 0x55,
    "kp_minus": 0x56,
    "kp_plus": 0x57,
    "kp_enter": 0x58,
    **{f"kp_{i}": 0x59 + i - 1 for i in range(1, 10)},
    "kp_0": 0x62,
    "kp_dot": 0x63,
    "menu": 0x65,
    **{f"f{i}": 0x68 + i - 13 for i in range(13, 25)},
    "lctrl": 0xE0,
    "lshift": 0xE1,
    "lalt": 0xE2,
    "lsuper": 0xE3,
    "rctrl": 0xE4,
    "rshift": 0xE5,
    "ralt": 0xE6,
    "rsuper": 0xE7,
}

# Canonical reverse map (first alias wins)
HID_KEY_NAMES: dict[int, str] = {}
for _name, _usage in HID_KEYS.items():
    HID_KEY_NAMES.setdefault(_usage, _name)


def parse_rgb(s: str) -> tuple[int, int, int]:
    raw = s.strip()
    h = raw[1:] if raw.startswith("#") else raw
    if not _RGB_HEX_RE.fullmatch(h):
        raise ValueError(f"Invalid RGB hex '{s}' (expected RRGGBB or #RRGGBB)")
    return int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16)


def format_rgb(r: int, g: int, b: int) -> str:
    return f"#{r:02x}{g:02x}{b:02x}"


def parse_mode(s: str | int) -> int:
    if isinstance(s, bool):
        raise ValueError(f"Unknown lighting mode '{s}'")
    if isinstance(s, int):
        val = s
        if val == 20:
            return 0x80
        if 1 <= val <= 19 or val == 0x80:
            return val
        raise ValueError(f"Unknown lighting mode '{s}'")
    key = s.strip().lower()
    if key in LIGHT_MODES:
        return LIGHT_MODES[key]
    val = int(key, 0)
    if val == 20:
        return 0x80
    if 1 <= val <= 19 or val == 0x80:
        return val
    raise ValueError(f"Unknown lighting mode '{s}'")


def parse_wheel_func(s: str | int) -> int:
    if isinstance(s, bool):
        raise ValueError(f"Wheel function must be 0..5 or a known name, got {s!r}")
    if isinstance(s, int):
        val = s
    else:
        key = s.strip().lower()
        val = WHEEL_FUNCS[key] if key in WHEEL_FUNCS else int(key, 0)
    if not (0 <= val <= 5):
        raise ValueError(f"Wheel function must be 0..5, got {val}")
    return val


def parse_key_spec(spec: str) -> bytes:
    s = spec.strip().lower()
    if s in ("default", "reset"):
        return b"\x00\x00\x00\x00"
    if s in ("blank", "disable", "none"):
        return b"\x05\x03\x00\x00"
    if s.startswith("raw:"):
        raw = bytes.fromhex(s[4:])
        if len(raw) != 4:
            raise ValueError("raw: expects exactly 4 bytes (8 hex chars)")
        return raw
    if s.startswith("consumer:"):
        code = int(s[9:], 0)
        if not (0 <= code <= 0xFFFF):
            raise ValueError(f"Consumer code out of range: {code}")
        return bytes([0x03, code & 0xFF, (code >> 8) & 0xFF, 0x00])
    if s.startswith("mouse:"):
        btn = s[6:].strip()
        if not btn:
            raise ValueError("Empty mouse button specification")
        mask = MOUSE_BUTTONS[btn] if btn in MOUSE_BUTTONS else int(btn, 0)
        if not (0 <= mask <= 0xFF):
            raise ValueError(f"Mouse mask out of range: {mask}")
        return bytes([0x01, 0x01, mask & 0xFF, 0x00])
    if not s:
        raise ValueError("Empty key specification")
    parts = [p.strip() for p in s.split("+")]
    if any(not p for p in parts):
        raise ValueError(f"Malformed key specification '{spec}'")
    mod = 0
    for p in parts[:-1]:
        if p not in MOD_BITS:
            raise ValueError(f"Unknown modifier '{p}'")
        mod |= MOD_BITS[p]
    last = parts[-1]
    if last.startswith("0x"):
        if not _HEX_USAGE_RE.fullmatch(last):
            raise ValueError(f"Invalid hex HID usage '{last}'")
        usage = int(last, 16)
        if not (0 <= usage <= 0xFF):
            raise ValueError(f"HID usage out of range (0x00..0xff): '{last}'")
    elif last in HID_KEYS:
        usage = HID_KEYS[last]
    else:
        raise ValueError(f"Unknown key '{last}'")
    return bytes([0x02, mod, usage, 0x00])


def format_key_spec(entry: bytes | bytearray) -> str:
    """Format a 4-byte keymap slot into a round-trippable key spec string."""
    b = bytes(entry)
    if len(b) != 4:
        raise ValueError(f"Expected 4-byte keymap entry, got {len(b)}")
    if b == b"\x00\x00\x00\x00":
        return "default"
    if b == b"\x05\x03\x00\x00":
        return "blank"
    if b[0] == 0x01 and b[1] == 0x01 and b[3] == 0x00:
        btn = MOUSE_BUTTON_NAMES.get(b[2], f"0x{b[2]:02x}")
        return f"mouse:{btn}"
    if b[0] == 0x02 and b[3] == 0x00:
        mods = [name for bit, name in _CANONICAL_MODS if b[1] & bit]
        key = HID_KEY_NAMES.get(b[2], f"0x{b[2]:02x}")
        return "+".join([*mods, key])
    if b[0] == 0x03 and b[3] == 0x00:
        code = b[1] | (b[2] << 8)
        return f"consumer:0x{code:04x}"
    return f"raw:{b.hex()}"
