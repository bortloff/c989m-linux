"""Declarative TOML/JSON profile loader, diff-only planner, flasher, and exporter for C989M."""

from __future__ import annotations

import argparse
import dataclasses
import json
import pathlib
import re
import tomllib
from typing import Any, Literal

from c989m.codec import (
    LIGHT_NAMES,
    WHEEL_FUNCS,
    WHEEL_NAMES,
    format_key_spec,
    format_rgb,
    parse_key_spec,
    parse_mode,
    parse_rgb,
    parse_wheel_func,
)
from c989m.keymap import (
    KEYMAP_SLOTS,
    LED_SLOTS,
    key_slot_label,
    led_slot_label,
    resolve_key_slot,
    resolve_led_slot,
)
from c989m.protocol import C989MDevice, TABLES, atomic_write_text
from c989m.restore import validate_table_payload

_TOP_LEVEL_KEYS = frozenset({"meta", "lighting", "wheel", "keymap", "settings"})
_META_KEYS = frozenset({"name", "description"})
_LIGHTING_KEYS = frozenset({"mode", "color", "brightness", "speed", "rainbow", "per_key"})
_PER_KEY_KEYS = frozenset({"base", "activate", "brightness", "keys"})
_WHEEL_SLOT_KEYS = frozenset({"func", "color"})
_KEYMAP_KEYS = frozenset({"top", "fn"})
_LAYER_STRUCT_KEYS = frozenset({"base", "bindings"})
_SETTINGS_KEYS = frozenset({"raw_hex", "bytes"})

_TOML_BARE_KEY_RE = re.compile(r"^[A-Za-z0-9_-]+$")
_VALID_EXPORT_TABLES = frozenset({"lighting", "wheel", "top", "fn", "settings"})
_EXPORT_ORDER = ("lighting", "wheel", "top", "fn", "settings")


@dataclasses.dataclass(frozen=True)
class ProfileMeta:
    name: str | None = None
    description: str | None = None


@dataclasses.dataclass(frozen=True)
class PerKeySpec:
    base: Literal["keep", "clear", "fill"] = "keep"
    base_color: tuple[int, int, int] | None = None
    activate: bool | None = None
    brightness: int | None = None
    keys: dict[int, tuple[int, int, int]] = dataclasses.field(default_factory=dict)


@dataclasses.dataclass(frozen=True)
class LightingSpec:
    mode: int | None = None
    color: tuple[int, int, int] | None = None
    brightness: int | None = None
    speed: int | None = None
    rainbow: bool | None = None
    per_key: PerKeySpec | None = None


@dataclasses.dataclass(frozen=True)
class WheelSlotSpec:
    func: int | None = None
    color: tuple[int, int, int] | None = None


@dataclasses.dataclass(frozen=True)
class LayerSpec:
    base: Literal["keep", "default"] = "keep"
    bindings: dict[int, bytes] = dataclasses.field(default_factory=dict)


@dataclasses.dataclass(frozen=True)
class KeymapSpec:
    top: LayerSpec | None = None
    fn: LayerSpec | None = None


@dataclasses.dataclass(frozen=True)
class SettingsSpec:
    raw_bytes: bytes | None = None  # 62 mutable bytes (0..61)
    byte_overrides: dict[int, int] = dataclasses.field(default_factory=dict)


@dataclasses.dataclass(frozen=True)
class Profile:
    meta: ProfileMeta | None = None
    lighting: LightingSpec | None = None
    wheel: dict[int, WheelSlotSpec] | None = None  # keys 1..4
    keymap: KeymapSpec | None = None
    settings: SettingsSpec | None = None

    @property
    def referenced_tables(self) -> list[str]:
        tables: list[str] = []
        if self.lighting is not None:
            tables.append("lighting")
        if self.wheel is not None:
            tables.append("wheel")
        if self.keymap is not None and self.keymap.top is not None:
            tables.append("top")
        if self.keymap is not None and self.keymap.fn is not None:
            tables.append("fn")
        if self.settings is not None:
            tables.append("settings")
        return tables


@dataclasses.dataclass(frozen=True)
class TableChange:
    table: str
    read_op: int
    write_op: int
    changed: bool
    changed_bytes: int
    summary: list[str]
    current: bytes
    target: bytes


@dataclasses.dataclass(frozen=True)
class ProfilePlan:
    profile: Profile
    changes: list[TableChange]

    @property
    def tables_to_write(self) -> list[TableChange]:
        return [c for c in self.changes if c.changed]

    @property
    def tables_unchanged(self) -> list[TableChange]:
        return [c for c in self.changes if not c.changed]

    @property
    def has_changes(self) -> bool:
        return any(c.changed for c in self.changes)


@dataclasses.dataclass(frozen=True)
class ApplyResult:
    plan: ProfilePlan
    written_tables: list[str]
    skipped_tables: list[str]
    dry_run: bool
    verified: bool


def _require_mapping(val: Any, ctx: str) -> dict[str, Any]:
    if not isinstance(val, dict):
        raise ValueError(f"{ctx} must be a mapping/table, got {type(val).__name__}")
    return val


def _check_unknown_keys(d: dict[str, Any], allowed: frozenset[str], ctx: str) -> None:
    unknown = sorted(str(k) for k in d.keys() if k not in allowed)
    if unknown:
        raise ValueError(
            f"Unknown key(s) in {ctx}: {', '.join(unknown)} "
            f"(allowed: {', '.join(sorted(allowed))})"
        )


def _require_str(val: Any, ctx: str) -> str:
    if not isinstance(val, str):
        raise ValueError(f"{ctx} must be a string, got {type(val).__name__}")
    return val


def _require_bool(val: Any, ctx: str) -> bool:
    if not isinstance(val, bool):
        raise ValueError(f"{ctx} must be a boolean, got {type(val).__name__}")
    return val


def _require_int(val: Any, ctx: str, lo: int, hi: int) -> int:
    if isinstance(val, bool) or not isinstance(val, int):
        raise ValueError(f"{ctx} must be an integer in {lo}..{hi}, got {type(val).__name__}")
    if not (lo <= val <= hi):
        raise ValueError(f"{ctx} must be in {lo}..{hi}, got {val}")
    return val


def _parse_rainbow(val: Any, ctx: str) -> bool:
    if isinstance(val, bool):
        return val
    if isinstance(val, int):
        if val in (0, 1):
            return bool(val)
        raise ValueError(f"{ctx} must be boolean or 0/1, got {val}")
    raise ValueError(f"{ctx} must be boolean or 0/1, got {type(val).__name__}")


def _parse_profile_mode(val: Any, ctx: str) -> int:
    if isinstance(val, bool) or not isinstance(val, (str, int)):
        raise ValueError(f"{ctx} must be a mode name or integer, got {type(val).__name__}")
    try:
        return parse_mode(val)
    except ValueError as exc:
        raise ValueError(f"{ctx}: {exc}") from exc


def _parse_profile_wheel_func(val: Any, ctx: str) -> int:
    if isinstance(val, bool) or not isinstance(val, (str, int)):
        raise ValueError(f"{ctx} must be a wheel function name or integer 0..5, got {type(val).__name__}")
    if isinstance(val, str):
        low = val.strip().lower()
        if low == "func4":
            return 4
        if low == "func5":
            return 5
    try:
        return parse_wheel_func(val)
    except ValueError as exc:
        raise ValueError(f"{ctx}: {exc}") from exc


def _parse_led_color(val: Any, ctx: str) -> tuple[int, int, int]:
    s = _require_str(val, ctx)
    if s.strip().lower() == "off":
        return (0, 0, 0)
    try:
        return parse_rgb(s)
    except ValueError as exc:
        raise ValueError(f"{ctx}: {exc}") from exc


def _parse_meta(raw: Any) -> ProfileMeta:
    d = _require_mapping(raw, "meta")
    _check_unknown_keys(d, _META_KEYS, "meta")
    name = _require_str(d["name"], "meta.name") if "name" in d else None
    description = _require_str(d["description"], "meta.description") if "description" in d else None
    return ProfileMeta(name=name, description=description)


def _parse_per_key(raw: Any) -> PerKeySpec:
    d = _require_mapping(raw, "lighting.per_key")
    _check_unknown_keys(d, _PER_KEY_KEYS, "lighting.per_key")

    base_kind: Literal["keep", "clear", "fill"] = "keep"
    base_color: tuple[int, int, int] | None = None
    if "base" in d:
        raw_base = _require_str(d["base"], "lighting.per_key.base").strip()
        low = raw_base.lower()
        if low == "keep":
            base_kind = "keep"
        elif low == "clear":
            base_kind = "clear"
        else:
            try:
                base_color = parse_rgb(raw_base)
            except ValueError as exc:
                raise ValueError(
                    f"lighting.per_key.base must be 'keep', 'clear', or '#RRGGBB', got '{raw_base}'"
                ) from exc
            base_kind = "fill"

    activate = _require_bool(d["activate"], "lighting.per_key.activate") if "activate" in d else None
    brightness = (
        _require_int(d["brightness"], "lighting.per_key.brightness", 0, 6)
        if "brightness" in d
        else None
    )

    keys: dict[int, tuple[int, int, int]] = {}
    if "keys" in d:
        raw_keys = _require_mapping(d["keys"], "lighting.per_key.keys")
        for k, v in raw_keys.items():
            if isinstance(k, bool) or not isinstance(k, (str, int)):
                raise ValueError(f"lighting.per_key.keys key '{k}' must be a key name or slot index")
            try:
                slot = resolve_led_slot(k)
            except ValueError as exc:
                raise ValueError(f"lighting.per_key.keys['{k}']: {exc}") from exc
            if slot in keys:
                raise ValueError(f"lighting.per_key.keys has duplicate entry for LED slot {slot} ('{k}')")
            keys[slot] = _parse_led_color(v, f"lighting.per_key.keys['{k}']")

    return PerKeySpec(
        base=base_kind,
        base_color=base_color,
        activate=activate,
        brightness=brightness,
        keys=keys,
    )


def _parse_lighting(raw: Any) -> LightingSpec:
    d = _require_mapping(raw, "lighting")
    _check_unknown_keys(d, _LIGHTING_KEYS, "lighting")

    mode = _parse_profile_mode(d["mode"], "lighting.mode") if "mode" in d else None
    color: tuple[int, int, int] | None = None
    if "color" in d:
        s = _require_str(d["color"], "lighting.color")
        try:
            color = parse_rgb(s)
        except ValueError as exc:
            raise ValueError(f"lighting.color: {exc}") from exc
    brightness = (
        _require_int(d["brightness"], "lighting.brightness", 0, 6) if "brightness" in d else None
    )
    speed = _require_int(d["speed"], "lighting.speed", 0, 9) if "speed" in d else None
    rainbow = _parse_rainbow(d["rainbow"], "lighting.rainbow") if "rainbow" in d else None
    per_key = _parse_per_key(d["per_key"]) if "per_key" in d else None

    return LightingSpec(
        mode=mode,
        color=color,
        brightness=brightness,
        speed=speed,
        rainbow=rainbow,
        per_key=per_key,
    )


def _parse_wheel(raw: Any) -> dict[int, WheelSlotSpec]:
    d = _require_mapping(raw, "wheel")
    slots: dict[int, WheelSlotSpec] = {}
    for k, v in d.items():
        if isinstance(k, bool):
            raise ValueError("wheel slot key must be '1'..'4'")
        if isinstance(k, int):
            slot = k
        elif isinstance(k, str):
            try:
                slot = int(k.strip(), 10)
            except ValueError as exc:
                raise ValueError(f"Invalid wheel slot '{k}' (expected '1'..'4')") from exc
        else:
            raise ValueError(f"Invalid wheel slot '{k}' (expected '1'..'4')")
        if not (1 <= slot <= 4):
            raise ValueError(f"Wheel slot {slot} out of range (expected 1..4)")
        if slot in slots:
            raise ValueError(f"Duplicate wheel slot {slot}")

        sd = _require_mapping(v, f"wheel.{slot}")
        _check_unknown_keys(sd, _WHEEL_SLOT_KEYS, f"wheel.{slot}")
        func = (
            _parse_profile_wheel_func(sd["func"], f"wheel.{slot}.func") if "func" in sd else None
        )
        color: tuple[int, int, int] | None = None
        if "color" in sd:
            s = _require_str(sd["color"], f"wheel.{slot}.color")
            try:
                color = parse_rgb(s)
            except ValueError as exc:
                raise ValueError(f"wheel.{slot}.color: {exc}") from exc
        slots[slot] = WheelSlotSpec(func=func, color=color)
    return slots


def _parse_layer(raw: Any, ctx: str) -> LayerSpec:
    d = _require_mapping(raw, ctx)
    base: Literal["keep", "default"] = "keep"

    if "base" in d or "bindings" in d:
        _check_unknown_keys(d, _LAYER_STRUCT_KEYS, ctx)
        if "base" in d:
            b = _require_str(d["base"], f"{ctx}.base").strip().lower()
            if b not in ("keep", "default"):
                raise ValueError(f"{ctx}.base must be 'keep' or 'default', got '{d['base']}'")
            base = b  # type: ignore[assignment]
        raw_bindings = _require_mapping(d["bindings"], f"{ctx}.bindings") if "bindings" in d else {}
        bind_ctx = f"{ctx}.bindings"
    else:
        raw_bindings = d
        bind_ctx = ctx

    bindings: dict[int, bytes] = {}
    for k, v in raw_bindings.items():
        if isinstance(k, bool) or not isinstance(k, (str, int)):
            raise ValueError(f"{bind_ctx} key '{k}' must be a key name or slot index")
        try:
            slot = resolve_key_slot(k)
        except ValueError as exc:
            raise ValueError(f"{bind_ctx}['{k}']: {exc}") from exc
        if slot in bindings:
            raise ValueError(f"{bind_ctx} has duplicate entry for keymap slot {slot} ('{k}')")
        spec_str = _require_str(v, f"{bind_ctx}['{k}']")
        try:
            bindings[slot] = parse_key_spec(spec_str)
        except ValueError as exc:
            raise ValueError(f"{bind_ctx}['{k}']: {exc}") from exc

    return LayerSpec(base=base, bindings=bindings)


def _parse_keymap(raw: Any) -> KeymapSpec:
    d = _require_mapping(raw, "keymap")
    _check_unknown_keys(d, _KEYMAP_KEYS, "keymap")
    top = _parse_layer(d["top"], "keymap.top") if "top" in d else None
    fn = _parse_layer(d["fn"], "keymap.fn") if "fn" in d else None
    return KeymapSpec(top=top, fn=fn)


def _parse_settings(raw: Any) -> SettingsSpec:
    d = _require_mapping(raw, "settings")
    _check_unknown_keys(d, _SETTINGS_KEYS, "settings")

    raw_bytes: bytes | None = None
    if "raw_hex" in d:
        s = _require_str(d["raw_hex"], "settings.raw_hex")
        cleaned = re.sub(r"\s+", "", s)
        if len(cleaned) not in (124, 128):
            raise ValueError(
                f"settings.raw_hex must be 124 or 128 hex chars (62 or 64 bytes), got {len(cleaned)}"
            )
        try:
            parsed = bytes.fromhex(cleaned)
        except ValueError as exc:
            raise ValueError(f"settings.raw_hex contains invalid hex: {exc}") from exc
        raw_bytes = parsed[:62]

    byte_overrides: dict[int, int] = {}
    if "bytes" in d:
        raw_map = _require_mapping(d["bytes"], "settings.bytes")
        for k, v in raw_map.items():
            if isinstance(k, bool):
                raise ValueError("settings.bytes index must be an integer 0..61")
            if isinstance(k, int):
                idx = k
            elif isinstance(k, str):
                try:
                    idx = int(k.strip(), 0)
                except ValueError as exc:
                    raise ValueError(
                        f"settings.bytes index '{k}' must be an integer 0..61"
                    ) from exc
            else:
                raise ValueError(f"settings.bytes index '{k}' must be an integer 0..61")
            if not (0 <= idx <= 61):
                raise ValueError(f"settings.bytes index {idx} out of range (0..61)")
            if idx in byte_overrides:
                raise ValueError(f"settings.bytes has duplicate entry for index {idx}")
            byte_overrides[idx] = _require_int(v, f"settings.bytes['{k}']", 0, 255)

    return SettingsSpec(raw_bytes=raw_bytes, byte_overrides=byte_overrides)


def parse_profile_dict(raw: dict[str, Any]) -> Profile:
    """Validate and parse a raw profile dictionary into a typed Profile."""
    d = _require_mapping(raw, "profile")
    _check_unknown_keys(d, _TOP_LEVEL_KEYS, "profile")

    meta = _parse_meta(d["meta"]) if "meta" in d else None
    lighting = _parse_lighting(d["lighting"]) if "lighting" in d else None
    wheel = _parse_wheel(d["wheel"]) if "wheel" in d else None
    keymap = _parse_keymap(d["keymap"]) if "keymap" in d else None
    settings = _parse_settings(d["settings"]) if "settings" in d else None

    return Profile(
        meta=meta,
        lighting=lighting,
        wheel=wheel,
        keymap=keymap,
        settings=settings,
    )


def load_profile(path: str | pathlib.Path, fmt: str | None = None) -> Profile:
    """Load and validate a declarative profile from a .toml or .json file."""
    p = pathlib.Path(path).expanduser()
    if fmt is None:
        ext = p.suffix.lower()
        if ext == ".toml":
            resolved_fmt = "toml"
        elif ext == ".json":
            resolved_fmt = "json"
        else:
            raise ValueError(
                f"Cannot infer profile format from extension '{p.suffix}' for {p}; "
                "specify fmt='toml' or fmt='json'"
            )
    else:
        resolved_fmt = fmt.strip().lower()
        if resolved_fmt not in ("toml", "json"):
            raise ValueError(f"Unsupported profile format '{fmt}' (expected 'toml' or 'json')")

    text = p.read_text(encoding="utf-8")
    if resolved_fmt == "toml":
        try:
            raw = tomllib.loads(text)
        except tomllib.TOMLDecodeError as exc:
            raise ValueError(f"Invalid TOML in {p}: {exc}") from exc
    else:
        try:
            raw = json.loads(text)
        except json.JSONDecodeError as exc:
            raise ValueError(f"Invalid JSON in {p}: {exc}") from exc

    return parse_profile_dict(raw)


def _mode_offset(mode_id: int) -> int:
    if mode_id == 0x80:
        return 19 * 16
    if 1 <= mode_id <= 19:
        return (mode_id - 1) * 16
    raise ValueError(f"Invalid lighting mode id 0x{mode_id:02x}")


def _apply_lighting_record_fields(
    rec: bytearray,
    mode_id: int,
    *,
    color: tuple[int, int, int] | None,
    rainbow: bool | None,
    brightness: int | None,
    speed: int | None,
) -> None:
    rec[0] = mode_id
    if color is not None:
        rec[1], rec[2], rec[3] = color
        if rainbow is None:
            rec[8] = 0
    if rainbow is not None:
        rec[8] = 1 if rainbow else 0
    if brightness is not None:
        rec[9] = brightness
    if speed is not None:
        rec[10] = speed
    rec[14:16] = b"\xaa\x55"


def _build_lighting_target(current: bytes, spec: LightingSpec) -> tuple[bytes, list[str]]:
    target = bytearray(current)
    per_key = spec.per_key
    has_mode_fields = any(
        x is not None for x in (spec.mode, spec.color, spec.brightness, spec.speed, spec.rainbow)
    )
    will_activate_user = per_key is not None and (
        per_key.activate is True or (spec.mode is None and per_key.activate is not False)
    )

    if spec.mode is not None:
        off = _mode_offset(spec.mode)
        rec = bytearray(target[off : off + 16])
        _apply_lighting_record_fields(
            rec,
            spec.mode,
            color=spec.color,
            rainbow=spec.rainbow,
            brightness=spec.brightness,
            speed=spec.speed,
        )
        target[off : off + 16] = rec
        target[1088:1104] = rec
    elif has_mode_fields and not will_activate_user:
        active_mode = target[1088]
        off = _mode_offset(active_mode)
        rec = bytearray(target[off : off + 16])
        _apply_lighting_record_fields(
            rec,
            active_mode,
            color=spec.color,
            rainbow=spec.rainbow,
            brightness=spec.brightness,
            speed=spec.speed,
        )
        target[off : off + 16] = rec
        target[1088:1104] = rec

    if per_key is not None:
        if per_key.base == "clear":
            for i in range(LED_SLOTS):
                target[512 + i * 4 : 512 + i * 4 + 4] = b"\x80\x00\x00\x00"
        elif per_key.base == "fill":
            assert per_key.base_color is not None
            r, g, b = per_key.base_color
            fill_entry = bytes([0x80, r, g, b])
            for i in range(LED_SLOTS):
                target[512 + i * 4 : 512 + i * 4 + 4] = fill_entry

        for slot, (r, g, b) in per_key.keys.items():
            target[512 + slot * 4 : 512 + slot * 4 + 4] = bytes([0x80, r, g, b])

        if will_activate_user:
            rec = bytearray(target[304:320])
            user_brightness = (
                per_key.brightness if per_key.brightness is not None else spec.brightness
            )
            if spec.mode is None:
                _apply_lighting_record_fields(
                    rec,
                    0x80,
                    color=spec.color,
                    rainbow=spec.rainbow,
                    brightness=user_brightness,
                    speed=spec.speed,
                )
            else:
                _apply_lighting_record_fields(
                    rec,
                    0x80,
                    color=None,
                    rainbow=None,
                    brightness=user_brightness,
                    speed=None,
                )
            target[304:320] = rec
            target[1088:1104] = rec
        elif per_key.brightness is not None:
            rec = bytearray(target[304:320])
            _apply_lighting_record_fields(
                rec,
                0x80,
                color=None,
                rainbow=None,
                brightness=per_key.brightness,
                speed=None,
            )
            target[304:320] = rec
            if target[1088] == 0x80:
                target[1088:1104] = rec

    target_bytes = bytes(target)
    return target_bytes, _diff_lighting(current, target_bytes)


def _format_mode_label(mode_id: int) -> str:
    return LIGHT_NAMES.get(mode_id, f"0x{mode_id:02x}")


def _diff_lighting(current: bytes, target: bytes) -> list[str]:
    summary: list[str] = []
    old_act = current[1088:1104]
    new_act = target[1088:1104]
    if old_act != new_act:
        if old_act[0] != new_act[0]:
            summary.append(
                f"active.mode: {_format_mode_label(old_act[0])} -> {_format_mode_label(new_act[0])}"
            )
        if old_act[1:4] != new_act[1:4]:
            summary.append(
                f"active.color: {format_rgb(*old_act[1:4])} -> {format_rgb(*new_act[1:4])}"
            )
        if old_act[8] != new_act[8]:
            summary.append(f"active.rainbow: {bool(old_act[8])} -> {bool(new_act[8])}")
        if old_act[9] != new_act[9]:
            summary.append(f"active.brightness: {old_act[9]} -> {new_act[9]}")
        if old_act[10] != new_act[10]:
            summary.append(f"active.speed: {old_act[10]} -> {new_act[10]}")
        if old_act[14:16] != new_act[14:16]:
            summary.append(
                f"active.tail: {old_act[14:16].hex()} -> {new_act[14:16].hex()}"
            )

    active_mode = new_act[0]
    if not (1 <= active_mode <= 19 or active_mode == 0x80):
        raise ValueError(
            f"Invalid active lighting mode id 0x{active_mode:02x} at offset 1088 "
            "(expected 0x01..0x13 or 0x80)"
        )
    active_idx = 19 if active_mode == 0x80 else (active_mode - 1)
    for idx in range(20):
        off = idx * 16
        old_rec = current[off : off + 16]
        new_rec = target[off : off + 16]
        if old_rec != new_rec:
            if idx == active_idx and old_act != new_act:
                continue
            mname = _format_mode_label(new_rec[0])
            summary.append(
                f"preset[{mname}]: color={format_rgb(*new_rec[1:4])} "
                f"rainbow={bool(new_rec[8])} brightness={new_rec[9]} speed={new_rec[10]}"
            )

    changed_leds: list[tuple[int, bytes, bytes]] = []
    for slot in range(LED_SLOTS):
        off = 512 + slot * 4
        old_e = current[off : off + 4]
        new_e = target[off : off + 4]
        if old_e != new_e:
            changed_leds.append((slot, old_e, new_e))

    if changed_leds:
        if len(changed_leds) <= 24:
            for slot, old_e, new_e in changed_leds:
                label = led_slot_label(slot)
                summary.append(
                    f"per_key[{label}]: {format_rgb(*old_e[1:4])} -> {format_rgb(*new_e[1:4])}"
                )
        else:
            # Summarize bulk changes concisely while highlighting individual target colors
            by_target: dict[str, int] = {}
            for _slot, _old_e, new_e in changed_leds:
                c = format_rgb(*new_e[1:4])
                by_target[c] = by_target.get(c, 0) + 1
            parts = [f"{cnt} -> {col}" for col, cnt in sorted(by_target.items(), key=lambda kv: -kv[1])]
            summary.append(f"per_key: {len(changed_leds)} LED(s) changed ({', '.join(parts)})")

    return summary


def _build_wheel_target(
    current: bytes, slots: dict[int, WheelSlotSpec]
) -> tuple[bytes, list[str]]:
    target = bytearray(current)
    for slot, spec in sorted(slots.items()):
        off = (slot - 1) * 4
        if spec.func is not None:
            target[off] = spec.func
        if spec.color is not None:
            target[off + 1 : off + 4] = bytes(spec.color)
    target[62:64] = b"\xaa\x55"

    target_bytes = bytes(target)
    summary: list[str] = []
    for slot in range(1, 5):
        off = (slot - 1) * 4
        old_e = current[off : off + 4]
        new_e = target_bytes[off : off + 4]
        if old_e != new_e:
            old_f = WHEEL_NAMES.get(old_e[0], str(old_e[0]))
            new_f = WHEEL_NAMES.get(new_e[0], str(new_e[0]))
            summary.append(
                f"slot {slot}: {old_f}({format_rgb(*old_e[1:4])}) -> "
                f"{new_f}({format_rgb(*new_e[1:4])})"
            )
    if current[62:64] != target_bytes[62:64]:
        summary.append(f"tail: {current[62:64].hex()} -> {target_bytes[62:64].hex()}")
    return target_bytes, summary


def _build_keymap_target(current: bytes, layer: LayerSpec) -> tuple[bytes, list[str]]:
    target = bytearray(current)
    if layer.base == "default":
        target[0 : KEYMAP_SLOTS * 4] = b"\x00" * (KEYMAP_SLOTS * 4)
    for slot, entry in layer.bindings.items():
        target[slot * 4 : slot * 4 + 4] = entry
    target[638:640] = b"\xaa\x55"

    target_bytes = bytes(target)
    summary: list[str] = []
    for slot in range(KEYMAP_SLOTS):
        off = slot * 4
        old_e = current[off : off + 4]
        new_e = target_bytes[off : off + 4]
        if old_e != new_e:
            label = key_slot_label(slot)
            slot_desc = label if label == f"slot{slot}" else f"{label} (slot {slot})"
            summary.append(
                f"{slot_desc}: {format_key_spec(old_e)} -> {format_key_spec(new_e)}"
            )
    if current[638:640] != target_bytes[638:640]:
        summary.append(f"tail: {current[638:640].hex()} -> {target_bytes[638:640].hex()}")
    return target_bytes, summary


def _build_settings_target(current: bytes, spec: SettingsSpec) -> tuple[bytes, list[str]]:
    target = bytearray(current)
    if spec.raw_bytes is not None:
        target[0:62] = spec.raw_bytes
    for idx, val in spec.byte_overrides.items():
        target[idx] = val
    target[62:64] = b"\xaa\x55"

    target_bytes = bytes(target)
    summary: list[str] = []
    for idx in range(62):
        if current[idx] != target_bytes[idx]:
            summary.append(f"byte[{idx}]: 0x{current[idx]:02x} -> 0x{target_bytes[idx]:02x}")
    if current[62:64] != target_bytes[62:64]:
        summary.append(f"tail: {current[62:64].hex()} -> {target_bytes[62:64].hex()}")
    return target_bytes, summary


def _make_table_change(
    table: str, current: bytes, target: bytes, summary: list[str]
) -> TableChange:
    spec = TABLES[table]
    changed = current != target
    changed_bytes = sum(1 for a, b in zip(current, target) if a != b)
    return TableChange(
        table=table,
        read_op=spec.read_op,
        write_op=spec.write_op,
        changed=changed,
        changed_bytes=changed_bytes,
        summary=summary,
        current=current,
        target=target,
    )


def plan_profile(dev: C989MDevice, profile: Profile) -> ProfilePlan:
    """Read only the tables referenced by profile and compute exact byte-level diffs."""
    changes: list[TableChange] = []

    if profile.lighting is not None:
        current = bytes(dev.read_table(TABLES["lighting"].read_op))
        target, summary = _build_lighting_target(current, profile.lighting)
        changes.append(_make_table_change("lighting", current, target, summary))

    if profile.wheel is not None:
        current = bytes(dev.read_table(TABLES["wheel"].read_op))
        target, summary = _build_wheel_target(current, profile.wheel)
        changes.append(_make_table_change("wheel", current, target, summary))

    if profile.keymap is not None and profile.keymap.top is not None:
        current = bytes(dev.read_table(TABLES["top"].read_op))
        target, summary = _build_keymap_target(current, profile.keymap.top)
        changes.append(_make_table_change("top", current, target, summary))

    if profile.keymap is not None and profile.keymap.fn is not None:
        current = bytes(dev.read_table(TABLES["fn"].read_op))
        target, summary = _build_keymap_target(current, profile.keymap.fn)
        changes.append(_make_table_change("fn", current, target, summary))

    if profile.settings is not None:
        current = bytes(dev.read_table(TABLES["settings"].read_op))
        target, summary = _build_settings_target(current, profile.settings)
        changes.append(_make_table_change("settings", current, target, summary))

    return ProfilePlan(profile=profile, changes=changes)


def apply_profile(
    dev: C989MDevice,
    profile: Profile,
    *,
    dry_run: bool = False,
    verify_readback: bool = True,
) -> ApplyResult:
    """Apply profile to device, flashing ONLY tables with actual byte differences."""
    plan = plan_profile(dev, profile)
    written_tables: list[str] = []
    skipped_tables: list[str] = []

    if not dry_run:
        for change in plan.changes:
            if change.changed:
                val = validate_table_payload(change.table, change.target)
                if not val.valid:
                    raise ValueError(
                        f"Refusing to apply profile: table '{change.table}' "
                        f"(04 {change.write_op:02x}) failed validation: {'; '.join(val.errors)}"
                    )

    for change in plan.changes:
        if not change.changed:
            skipped_tables.append(change.table)
            continue
        if dry_run:
            continue

        dev.write_table(change.write_op, change.target)
        if verify_readback:
            readback = bytes(dev.read_table(change.read_op))
            if readback != change.target:
                first_diff = next(
                    (i for i, (a, b) in enumerate(zip(readback, change.target)) if a != b),
                    -1,
                )
                diff_count = sum(1 for a, b in zip(readback, change.target) if a != b)
                raise RuntimeError(
                    f"Readback verification failed for table '{change.table}' "
                    f"(0x{change.read_op:02x}): {diff_count} byte(s) differ, "
                    f"first mismatch at offset {first_diff}"
                )
        written_tables.append(change.table)

    return ApplyResult(
        plan=plan,
        written_tables=written_tables,
        skipped_tables=skipped_tables,
        dry_run=dry_run,
        verified=(verify_readback and not dry_run),
    )


def format_plan(plan: ProfilePlan) -> str:
    """Format a human-readable diff summary for a ProfilePlan."""
    lines: list[str] = []
    meta = plan.profile.meta
    if meta is not None and (meta.name or meta.description):
        header = meta.name or "(unnamed profile)"
        if meta.description:
            header += f" — {meta.description}"
        lines.append(f"Profile: {header}")

    if not plan.changes:
        lines.append("Profile references no tables (0 reads, 0 writes).")
        return "\n".join(lines)

    for change in plan.changes:
        if change.changed:
            lines.append(
                f"[FLASH] {change.table} (write 0x{change.write_op:02x}, "
                f"{change.changed_bytes}B changed):"
            )
            for item in change.summary:
                lines.append(f"  - {item}")
        else:
            lines.append(f"[SKIP]  {change.table} (unchanged)")

    to_write = plan.tables_to_write
    unchanged = plan.tables_unchanged
    if to_write:
        names = ", ".join(c.table for c in to_write)
        lines.append(
            f"Summary: {len(to_write)} table(s) to flash ({names}), "
            f"{len(unchanged)} unchanged."
        )
    else:
        lines.append(f"Summary: 0 tables to flash ({len(unchanged)} unchanged).")

    return "\n".join(lines)


def _export_key_slot_name(slot: int) -> str:
    label = key_slot_label(slot)
    try:
        if resolve_key_slot(label) == slot:
            return label
    except ValueError:
        pass
    return str(slot)


def _export_led_slot_name(slot: int) -> str:
    label = led_slot_label(slot)
    try:
        if resolve_led_slot(label) == slot:
            return label
    except ValueError:
        pass
    return str(slot)


def _normalize_export_tables(tables: list[str] | None) -> tuple[list[str], bool]:
    if tables is None:
        return list(_EXPORT_ORDER), False
    selected: list[str] = []
    seen: set[str] = set()
    for raw in tables:
        name = raw.strip().lower()
        if name == "keymap":
            expanded = ("top", "fn")
        elif name in _VALID_EXPORT_TABLES:
            expanded = (name,)
        else:
            raise ValueError(
                f"Unknown table '{raw}' for export "
                f"(allowed: {', '.join(_EXPORT_ORDER)}, keymap)"
            )
        for t in expanded:
            if t not in seen:
                seen.add(t)
                selected.append(t)
    return selected, True


def export_profile_dict(
    dev: C989MDevice, tables: list[str] | None = None
) -> dict[str, Any]:
    """Read current device tables and return a round-trippable profile dict."""
    selected, explicit = _normalize_export_tables(tables)
    out: dict[str, Any] = {}

    if "lighting" in selected:
        data = bytes(dev.read_table(TABLES["lighting"].read_op))
        act = data[1088:1104]
        mode_id = act[0]
        if not (1 <= mode_id <= 19 or mode_id == 0x80):
            raise ValueError(
                f"Invalid active lighting mode id 0x{mode_id:02x} at offset 1088 "
                "(expected 0x01..0x13 or 0x80)"
            )
        lighting: dict[str, Any] = {
            "mode": LIGHT_NAMES.get(mode_id, mode_id),
            "color": format_rgb(act[1], act[2], act[3]),
            "brightness": int(act[9]),
            "speed": int(act[10]),
            "rainbow": bool(act[8]),
        }
        lit_keys: dict[str, str] = {}
        for slot in range(LED_SLOTS):
            off = 512 + slot * 4
            r, g, b = data[off + 1], data[off + 2], data[off + 3]
            if r or g or b:
                lit_keys[_export_led_slot_name(slot)] = format_rgb(r, g, b)

        if mode_id == 0x80 or lit_keys:
            per_key: dict[str, Any] = {
                "base": "clear",
                "activate": mode_id == 0x80,
                "keys": lit_keys,
            }
            lighting["per_key"] = per_key
        out["lighting"] = lighting

    if "wheel" in selected:
        data = bytes(dev.read_table(TABLES["wheel"].read_op))
        wheel: dict[str, Any] = {}
        known_named_funcs = set(WHEEL_FUNCS.values())
        for i in range(4):
            f_id, r, g, b = data[i * 4 : i * 4 + 4]
            func_val: str | int = WHEEL_NAMES[f_id] if f_id in known_named_funcs else int(f_id)
            wheel[str(i + 1)] = {
                "func": func_val,
                "color": format_rgb(r, g, b),
            }
        out["wheel"] = wheel

    keymap_out: dict[str, Any] = {}
    for layer_name in ("top", "fn"):
        if layer_name not in selected:
            continue
        data = bytes(dev.read_table(TABLES[layer_name].read_op))
        bindings: dict[str, str] = {}
        for slot in range(KEYMAP_SLOTS):
            entry = data[slot * 4 : slot * 4 + 4]
            if entry != b"\x00\x00\x00\x00":
                bindings[_export_key_slot_name(slot)] = format_key_spec(entry)
        keymap_out[layer_name] = {
            "base": "default",
            "bindings": bindings,
        }
    if keymap_out:
        out["keymap"] = keymap_out

    if "settings" in selected:
        data = bytes(dev.read_table(TABLES["settings"].read_op))
        body = data[:62]
        if any(body) or explicit:
            out["settings"] = {"raw_hex": body.hex()}

    return out


def _toml_escape_str(s: str) -> str:
    out: list[str] = ['"']
    for ch in s:
        code = ord(ch)
        if ch == "\\":
            out.append("\\\\")
        elif ch == '"':
            out.append('\\"')
        elif ch == "\b":
            out.append("\\b")
        elif ch == "\t":
            out.append("\\t")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\f":
            out.append("\\f")
        elif ch == "\r":
            out.append("\\r")
        elif code < 0x20 or code == 0x7F:
            out.append(f"\\u{code:04x}")
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


def _toml_key(key: str) -> str:
    if _TOML_BARE_KEY_RE.match(key):
        return key
    return _toml_escape_str(key)


def _toml_value(val: Any) -> str:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, int):
        return str(val)
    if isinstance(val, float):
        return repr(val)
    if isinstance(val, str):
        return _toml_escape_str(val)
    if isinstance(val, (list, tuple)):
        return "[" + ", ".join(_toml_value(x) for x in val) + "]"
    if isinstance(val, dict):
        items = ", ".join(f"{_toml_key(str(k))} = {_toml_value(v)}" for k, v in val.items())
        return "{ " + items + " }" if items else "{}"
    raise TypeError(f"Unsupported TOML value type: {type(val).__name__}")


def _emit_toml_table(path: list[str], table: dict[str, Any], blocks: list[str]) -> None:
    scalars: list[tuple[str, Any]] = []
    subtables: list[tuple[str, dict[str, Any]]] = []
    for k, v in table.items():
        ks = str(k)
        if isinstance(v, dict):
            subtables.append((ks, v))
        else:
            scalars.append((ks, v))

    if path and (scalars or not subtables):
        header = ".".join(_toml_key(part) for part in path)
        lines = [f"[{header}]"]
        for k, v in scalars:
            lines.append(f"{_toml_key(k)} = {_toml_value(v)}")
        blocks.append("\n".join(lines))
    elif not path and scalars:
        lines = [f"{_toml_key(k)} = {_toml_value(v)}" for k, v in scalars]
        blocks.append("\n".join(lines))

    for k, sub in subtables:
        _emit_toml_table([*path, k], sub, blocks)


def dump_profile_toml(data: dict[str, Any]) -> str:
    """Serialize a profile dictionary into clean, readable TOML."""
    if not isinstance(data, dict):
        raise ValueError(f"Expected dict for TOML serialization, got {type(data).__name__}")
    blocks: list[str] = []
    _emit_toml_table([], data, blocks)
    return ("\n\n".join(blocks) + "\n") if blocks else ""


def dump_profile_json(data: dict[str, Any]) -> str:
    """Serialize a profile dictionary into indented JSON."""
    if not isinstance(data, dict):
        raise ValueError(f"Expected dict for JSON serialization, got {type(data).__name__}")
    return json.dumps(data, indent=2) + "\n"


def profile_needs_device(args: argparse.Namespace) -> bool:
    """Return True if the selected profile subcommand requires a live C989M device."""
    return getattr(args, "profile_cmd", None) != "validate"


def register_subcommand(subparsers: argparse._SubParsersAction[Any]) -> argparse.ArgumentParser:
    """Register the `profile` CLI subcommand tree on an argparse subparsers action."""
    p_prof = subparsers.add_parser(
        "profile",
        help="Validate, diff, apply, or export declarative TOML/JSON profiles",
    )
    prof_sub = p_prof.add_subparsers(dest="profile_cmd", required=True)

    p_val = prof_sub.add_parser("validate", help="Validate a profile file offline")
    p_val.add_argument("file", help="Path to a .toml or .json profile file")
    p_val.add_argument(
        "--format",
        dest="fmt",
        choices=["toml", "json"],
        default=None,
        help="Override format detection from filename extension",
    )

    p_diff = prof_sub.add_parser(
        "diff", help="Diff a profile against the device (0 flash writes)"
    )
    p_diff.add_argument("file", help="Path to a .toml or .json profile file")
    p_diff.add_argument(
        "--format",
        dest="fmt",
        choices=["toml", "json"],
        default=None,
        help="Override format detection from filename extension",
    )

    p_apply = prof_sub.add_parser(
        "apply", help="Apply a profile, flashing only tables that actually changed"
    )
    p_apply.add_argument("file", help="Path to a .toml or .json profile file")
    p_apply.add_argument(
        "--format",
        dest="fmt",
        choices=["toml", "json"],
        default=None,
        help="Override format detection from filename extension",
    )
    p_apply.add_argument(
        "--dry-run",
        action="store_true",
        help="Compute and display diff without writing to flash",
    )
    p_apply.add_argument(
        "--no-verify",
        action="store_true",
        help="Skip readback verification after flashing changed tables",
    )

    p_exp = prof_sub.add_parser(
        "export", help="Export current device configuration as a TOML or JSON profile"
    )
    p_exp.add_argument(
        "--format",
        dest="fmt",
        choices=["toml", "json"],
        default="toml",
        help="Output format (default: toml)",
    )
    p_exp.add_argument(
        "-o",
        "--output",
        default=None,
        help="Write exported profile to path instead of stdout",
    )
    p_exp.add_argument(
        "--table",
        dest="tables",
        action="append",
        choices=["lighting", "wheel", "top", "fn", "settings", "keymap"],
        help="Limit export to specific table(s) (repeatable)",
    )

    return p_prof


def cmd_profile(dev: C989MDevice | None, args: argparse.Namespace) -> int:
    """Execute a `profile` CLI subcommand."""
    action = args.profile_cmd
    fmt = getattr(args, "fmt", None)

    if action == "validate":
        profile = load_profile(args.file, fmt=fmt)
        tables = ", ".join(profile.referenced_tables) if profile.referenced_tables else "none"
        label = profile.meta.name if (profile.meta and profile.meta.name) else str(args.file)
        print(f"Valid profile '{label}' (tables: {tables})")
        return 0

    if dev is None:
        raise RuntimeError(f"Device connection is required for 'profile {action}'")

    if action == "diff":
        profile = load_profile(args.file, fmt=fmt)
        plan = plan_profile(dev, profile)
        print(format_plan(plan))
        return 0

    if action == "apply":
        profile = load_profile(args.file, fmt=fmt)
        result = apply_profile(
            dev,
            profile,
            dry_run=bool(getattr(args, "dry_run", False)),
            verify_readback=not bool(getattr(args, "no_verify", False)),
        )
        print(format_plan(result.plan))
        if result.dry_run:
            print("Dry run complete: 0 table(s) written.")
        elif result.written_tables:
            ver = " (verified)" if result.verified else ""
            print(
                f"Applied: flashed {len(result.written_tables)} table(s) "
                f"({', '.join(result.written_tables)}){ver}, "
                f"skipped {len(result.skipped_tables)} unchanged."
            )
        else:
            print("No changes needed: 0 table(s) written.")
        return 0

    if action == "export":
        out_fmt = fmt or "toml"
        data = export_profile_dict(dev, tables=getattr(args, "tables", None))
        text = dump_profile_toml(data) if out_fmt == "toml" else dump_profile_json(data)
        output_path = getattr(args, "output", None)
        if output_path:
            out_file = pathlib.Path(output_path).expanduser()
            atomic_write_text(out_file, text)
            print(f"Exported {out_fmt.upper()} profile -> {out_file}")
        else:
            print(text, end="")
        return 0

    raise ValueError(f"Unknown profile subcommand '{action}'")
