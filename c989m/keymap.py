"""Physical keymap (159 slots) & per-key LED matrix (144 slots) for Cloud Nine C989M.

Both the 159-slot keymap tables (`0x10`/`0x11` Top layer, `0x26`/`0x27` Fn layer)
and the 144-slot per-key LED table (`0x12`/`0x13` bytes `512..1087`) share an
18-column row-major matrix stride (`slot = row * 18 + col`):

- Keymap: 159 slots = rows `0..7` (cols `0..17`) + row `8` (cols `0..14`).
- Per-key LEDs: 144 slots = rows `0..7` (cols `0..17`).

Hardware provenance (*Works On My Machine / YMMV*): every slot coordinate below
covering the 114 physical keys was proven on a single retail Cloud Nine C989M
unit (`0c45:8006`, firmware `v1.82.0.0`) via flashed keymap overrides,
``backups/*.bin`` table dumps, and live 6-color LED Hardware Tester batches.
Other production batches or the sibling `0c45:8009` PID have not been
hardware-tested by the author.
"""

from __future__ import annotations

import argparse
import dataclasses
import re
from typing import Any

KEYMAP_SLOTS = 159
LED_SLOTS = 144
MATRIX_COLS = 18  # 18-column row stride shared by keymap & LED tables (0c45:8006 v1.82)

_SLOT_SPEC_RE = re.compile(r"^slot_?(\d+)$", re.IGNORECASE)


@dataclasses.dataclass(frozen=True)
class SlotInfo:
    slot: int
    name: str
    row: int
    col: int
    section: str
    aliases: tuple[str, ...] = ()


# Master physical switch definitions shared across keymap (0..158) and LED (0..143)
# matrices. Tuple format: (slot, name, section, aliases).
#
# Non-obvious coordinates proven on the author's single 0c45:8006 / v1.82.0.0 unit
# (YMMV on other batches): KP_7..KP_9 = 50..52, BACKSLASH = 67, ENTER = 85,
# LEFT/DOWN/UP/RIGHT = 99..102, split spacebar LSPACE = 94 / RSPACE = 109.
_RAW_SLOTS: tuple[tuple[int, str, str, tuple[str, ...]], ...] = (
    # --- Row 0 (slots 0..17): Function row + M1 ---
    (1, "ESC", "function", ("ESCAPE",)),
    (2, "F1", "function", ()),
    (3, "F2", "function", ()),
    (4, "F3", "function", ()),
    (5, "F4", "function", ()),
    (6, "F5", "function", ()),
    (7, "F6", "function", ()),
    (8, "F7", "function", ()),
    (9, "F8", "function", ()),
    (10, "F9", "function", ()),
    (11, "F10", "function", ()),
    (12, "F11", "function", ()),
    (13, "F12", "function", ()),
    (17, "M1", "macro", ()),
    # --- Row 1 (slots 18..35): COPY + Number row + Numpad top + M2 ---
    (18, "COPY", "edit", ()),
    (19, "GRAVE", "number", ("TILDE", "BACKTICK")),
    (20, "1", "number", ("KEY_1",)),
    (21, "2", "number", ("KEY_2",)),
    (22, "3", "number", ("KEY_3",)),
    (23, "4", "number", ("KEY_4",)),
    (24, "5", "number", ("KEY_5",)),
    (25, "6", "number", ("KEY_6",)),
    (26, "7", "number", ("KEY_7",)),
    (27, "8", "number", ("KEY_8",)),
    (28, "9", "number", ("KEY_9",)),
    (29, "0", "number", ("KEY_0",)),
    (30, "MINUS", "number", ("DASH", "HYPHEN")),
    (31, "EQUAL", "number", ("EQUALS", "PLUS")),
    (32, "NUMLOCK", "numpad", ("NUM_LOCK", "NMLK", "KP_NUMLOCK")),
    (33, "KP_SLASH", "numpad", ("KP_DIV", "KP_DIVIDE", "NUM_SLASH", "NUMPAD_SLASH")),
    (34, "KP_ASTERISK", "numpad", ("KP_STAR", "KP_MUL", "KP_MULTIPLY", "NUM_ASTERISK", "NUMPAD_ASTERISK")),
    (35, "M2", "macro", ()),
    # --- Row 2 (slots 36..53): PASTE + QWERTY row + KP_7..9 + M3 ---
    (36, "PASTE", "edit", ()),
    (37, "TAB", "alpha", ()),
    (38, "Q", "alpha", ()),
    (39, "W", "alpha", ()),
    (40, "E", "alpha", ()),
    (41, "R", "alpha", ()),
    (42, "T", "alpha", ()),
    (43, "Y", "alpha", ()),
    (44, "U", "alpha", ()),
    (45, "I", "alpha", ()),
    (46, "O", "alpha", ()),
    (47, "P", "alpha", ()),
    (48, "LBRACKET", "alpha", ("LEFT_BRACKET", "LBRACK")),
    (49, "RBRACKET", "alpha", ("RIGHT_BRACKET", "RBRACK")),
    (50, "KP_7", "numpad", ("KP7", "NUM7", "NUMPAD_7")),
    (51, "KP_8", "numpad", ("KP8", "NUM8", "NUMPAD_8")),
    (52, "KP_9", "numpad", ("KP9", "NUM9", "NUMPAD_9")),
    (53, "M3", "macro", ()),
    # --- Row 3 (slots 54..71): CUT + Home row + BACKSLASH + KP_4..6 + M4 ---
    (54, "CUT", "edit", ()),
    (55, "CAPSLOCK", "alpha", ("CAPS", "CAPS_LOCK")),
    (56, "A", "alpha", ()),
    (57, "S", "alpha", ()),
    (58, "D", "alpha", ()),
    (59, "F", "alpha", ()),
    (60, "G", "alpha", ()),
    (61, "H", "alpha", ()),
    (62, "J", "alpha", ()),
    (63, "K", "alpha", ()),
    (64, "L", "alpha", ()),
    (65, "SEMICOLON", "alpha", ("SEMI",)),
    (66, "APOSTROPHE", "alpha", ("QUOTE", "APOS")),
    (67, "BACKSLASH", "alpha", ("BSLASH", "PIPE")),
    (68, "KP_4", "numpad", ("KP4", "NUM4", "NUMPAD_4")),
    (69, "KP_5", "numpad", ("KP5", "NUM5", "NUMPAD_5")),
    (70, "KP_6", "numpad", ("KP6", "NUM6", "NUMPAD_6")),
    (71, "M4", "macro", ()),
    # --- Row 4 (slots 72..89): LFN + Shift row + ENTER + KP_1..3 ---
    (72, "LFN", "bottom", ("LEFT_FN",)),
    (73, "LSHIFT", "alpha", ("LEFT_SHIFT", "LSH")),
    (74, "Z", "alpha", ()),
    (75, "X", "alpha", ()),
    (76, "C", "alpha", ()),
    (77, "V", "alpha", ()),
    (78, "B", "alpha", ()),
    (79, "N", "alpha", ()),
    (80, "M", "alpha", ()),
    (81, "COMMA", "alpha", ()),
    (82, "PERIOD", "alpha", ("DOT",)),
    (83, "SLASH", "alpha", ("FSLASH", "QUESTION")),
    (84, "RSHIFT", "alpha", ("RIGHT_SHIFT", "RSH")),
    (85, "ENTER", "alpha", ("RETURN", "RET")),
    (86, "KP_1", "numpad", ("KP1", "NUM1", "NUMPAD_1")),
    (87, "KP_2", "numpad", ("KP2", "NUM2", "NUMPAD_2")),
    (88, "KP_3", "numpad", ("KP3", "NUM3", "NUMPAD_3")),
    # --- Row 5 (slots 90..107): SELECT_ALL + Bottom row + Arrows (LEFT/DOWN/UP/RIGHT) + BACKSPACE + Numpad bottom ---
    (90, "SELECT_ALL", "edit", ("SELECTALL", "SEL_ALL", "SELALL")),
    (91, "LCTRL", "bottom", ("LEFT_CTRL", "CTRL", "LCONTROL")),
    (92, "LWIN", "bottom", ("LSUPER", "LEFT_WIN", "LEFT_SUPER", "SUPER", "WIN", "META", "LMETA")),
    (93, "LALT", "bottom", ("LEFT_ALT", "ALT")),
    (94, "LSPACE", "bottom", ("LEFT_SPACE", "SPACE_LEFT", "SPACE", "SPACEBAR")),
    (95, "RALT", "bottom", ("RIGHT_ALT", "ALTGR")),
    (96, "RFN", "bottom", ("FN", "RIGHT_FN", "FUNCTION")),
    (97, "MENU", "bottom", ("APP", "APPS", "APPLICATION", "CONTEXT")),
    (98, "RCTRL", "bottom", ("RIGHT_CTRL", "RCONTROL")),
    (99, "LEFT", "nav", ("ARROW_LEFT", "LEFT_ARROW")),
    (100, "DOWN", "nav", ("ARROW_DOWN", "DOWN_ARROW")),
    (101, "UP", "nav", ("ARROW_UP", "UP_ARROW")),
    (102, "RIGHT", "nav", ("ARROW_RIGHT", "RIGHT_ARROW")),
    (103, "BACKSPACE", "number", ("BS", "BKSP", "BKSPC")),
    (104, "KP_0", "numpad", ("KP0", "NUM0", "NUMPAD_0")),
    (105, "KP_DOT", "numpad", ("KPDOT", "KP_DECIMAL", "KP_PERIOD", "NUM_DOT", "NUMPAD_DOT")),
    (106, "KP_ENTER", "numpad", ("KPENTER", "NUM_ENTER", "NUMPAD_ENTER")),
    # --- Row 6 (slots 108..125): RSPACE + System (PRTSC/SCRLK/PAUSE) + Nav cluster + Numpad overflow ---
    (109, "RSPACE", "bottom", ("RIGHT_SPACE", "SPACE_RIGHT")),
    (112, "PRTSC", "nav", ("PRINT", "PRINTSCREEN", "PRINT_SCREEN", "PSCR", "FN_SCRLK")),
    (113, "SCRLK", "nav", ("SCROLLLOCK", "SCROLL_LOCK", "SLK")),
    (115, "PAUSE", "nav", ("BREAK", "PAUSE_BREAK", "FN_INSERT")),
    (116, "INSERT", "nav", ("INS",)),
    (117, "HOME", "nav", ()),
    (118, "PGUP", "nav", ("PAGEUP", "PAGE_UP")),
    (119, "DELETE", "nav", ("DEL",)),
    (120, "END", "nav", ()),
    (121, "PGDN", "nav", ("PAGEDOWN", "PAGE_DOWN")),
    (122, "KP_MINUS", "numpad", ("KP_SUB", "KP_SUBTRACT", "NUM_MINUS", "NUMPAD_MINUS")),
    (123, "KP_PLUS", "numpad", ("KP_ADD", "NUM_PLUS", "NUMPAD_PLUS")),
)

KEYMAP_SLOTS_INFO: dict[int, SlotInfo] = {}
KEYMAP_NAME_TO_SLOT: dict[str, int] = {}
KEYMAP_SLOT_TO_NAME: dict[int, str] = {}
KEYMAP_ALIASES: dict[str, str] = {}

LED_SLOTS_INFO: dict[int, SlotInfo] = {}
LED_NAME_TO_SLOT: dict[str, int] = {}
LED_SLOT_TO_NAME: dict[int, str] = {}
LED_ALIASES: dict[str, str] = {}

for _slot, _name, _section, _aliases in _RAW_SLOTS:
    _row, _col = divmod(_slot, MATRIX_COLS)
    _info = SlotInfo(
        slot=_slot,
        name=_name,
        row=_row,
        col=_col,
        section=_section,
        aliases=_aliases,
    )
    KEYMAP_SLOTS_INFO[_slot] = _info
    KEYMAP_NAME_TO_SLOT[_name] = _slot
    KEYMAP_SLOT_TO_NAME[_slot] = _name
    for _alias in _aliases:
        KEYMAP_ALIASES[_alias] = _name

    if _slot < LED_SLOTS:
        LED_SLOTS_INFO[_slot] = _info
        LED_NAME_TO_SLOT[_name] = _slot
        LED_SLOT_TO_NAME[_slot] = _name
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


def list_slots(kind: str = "keymap") -> list[SlotInfo]:
    """List mapped SlotInfo entries for 'keymap' or 'led' in slot order."""
    k = kind.strip().lower()
    if k == "keymap":
        info_map = KEYMAP_SLOTS_INFO
    elif k == "led":
        info_map = LED_SLOTS_INFO
    else:
        raise ValueError(f"Unknown slot kind '{kind}' (expected 'keymap' or 'led')")
    return [info_map[s] for s in sorted(info_map)]


def _format_single_report(kind: str, *, grid: bool) -> str:
    total_slots = KEYMAP_SLOTS if kind == "keymap" else LED_SLOTS
    info_map = KEYMAP_SLOTS_INFO if kind == "keymap" else LED_SLOTS_INFO
    title = (
        "Keymap Matrix (0x10 Top / 0x26 Fn)"
        if kind == "keymap"
        else "Per-Key LED Matrix (0x12 bytes 512..1087)"
    )

    items = [info_map[s] for s in sorted(info_map)]
    lines = [
        f"=== {title} ===",
        f"Total slots: {total_slots} | Mapped: {len(items)} | "
        f"Unmapped/empty: {total_slots - len(items)}",
    ]

    if grid:
        lines.append("Legend: NAME = mapped physical key, . = unmapped")
        num_rows = (total_slots + MATRIX_COLS - 1) // MATRIX_COLS
        header = "     " + "".join(f"c{c:<9d}" for c in range(MATRIX_COLS))
        lines.append(header.rstrip())
        for row in range(num_rows):
            cols = min(MATRIX_COLS, total_slots - row * MATRIX_COLS)
            cells: list[str] = []
            for col in range(cols):
                info = info_map.get(row * MATRIX_COLS + col)
                label = info.name[:9] if info is not None else "."
                cells.append(f"{label:<10s}")
            lines.append(f"r{row}:  " + "".join(cells).rstrip())
    else:
        lines.append(f"{'SLOT':>4s}  {'ROW,COL':<7s}  {'NAME':<12s}  {'SECTION':<8s}  ALIASES")
        for it in items:
            rc = f"r{it.row},c{it.col}"
            aliases = ", ".join(it.aliases)
            lines.append(f"{it.slot:4d}  {rc:<7s}  {it.name:<12s}  {it.section:<8s}  {aliases}".rstrip())
    return "\n".join(lines)


def format_matrix_report(kind: str = "both", *, grid: bool = False) -> str:
    """Format a human-readable report of the C989M keymap and/or LED matrix."""
    k = kind.strip().lower()
    if k not in ("keymap", "led", "both"):
        raise ValueError(f"Unknown report kind '{kind}' (expected 'keymap', 'led', or 'both')")

    sections: list[str] = []
    if k in ("keymap", "both"):
        sections.append(_format_single_report("keymap", grid=grid))
    if k in ("led", "both"):
        sections.append(_format_single_report("led", grid=grid))
    return "\n\n".join(sections)


def _format_lookup(spec: str, kind: str) -> str:
    k = kind.strip().lower()
    if k not in ("keymap", "led", "both"):
        raise ValueError(f"Unknown kind '{kind}' (expected 'keymap', 'led', or 'both')")

    lines: list[str] = []
    errors: list[str] = []
    targets: list[tuple[str, Any, dict[int, SlotInfo]]] = []
    if k in ("keymap", "both"):
        targets.append(("keymap:", resolve_key_slot, KEYMAP_SLOTS_INFO))
    if k in ("led", "both"):
        targets.append(("led:   ", resolve_led_slot, LED_SLOTS_INFO))

    for prefix, resolver, info_map in targets:
        try:
            slot = resolver(spec)
        except ValueError as exc:
            errors.append(str(exc))
            continue
        info = info_map.get(slot)
        row, col = divmod(slot, MATRIX_COLS)
        if info is not None:
            aliases = ", ".join(info.aliases) if info.aliases else "none"
            lines.append(
                f"{prefix} slot {info.slot} (r{info.row},c{info.col}) name={info.name} "
                f"section={info.section} aliases=[{aliases}]"
            )
        else:
            lines.append(f"{prefix} slot {slot} (r{row},c{col}) name=slot{slot} (unmapped)")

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
    print(format_matrix_report(kind=kind, grid=bool(getattr(args, "grid", False))))
