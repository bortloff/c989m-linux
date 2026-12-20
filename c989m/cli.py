"""Unified CLI entrypoint for Cloud Nine C989M (c989mctl)."""

from __future__ import annotations

import argparse
import os
import pathlib
import sys
from typing import Sequence

from c989m import __version__
from c989m.codec import (
    LIGHT_NAMES,
    WHEEL_NAMES,
    format_key_spec,
    format_rgb,
    parse_key_spec,
    parse_mode,
    parse_rgb,
    parse_wheel_func,
)
from c989m.firmware import (
    bootrom_guidance_lines,
    cmd_firmware,
    register_subcommand as register_firmware_subcommand,
)
from c989m.keymap import (
    KEYMAP_SLOTS,
    LED_SLOTS,
    cmd_keys,
    key_slot_label,
    led_slot_label,
    register_subcommand as register_keys_subcommand,
    resolve_key_slot,
    resolve_led_slot,
)
from c989m.probe import (
    cmd_probe,
    probe_needs_device,
    register_subcommand as register_probe_subcommand,
)
from c989m.profile import (
    cmd_profile,
    profile_needs_device,
    register_subcommand as register_profile_subcommand,
)
from c989m.protocol import (
    MODE_BOOTROM,
    C989MDevice,
    HidrawDevice,
    TABLES,
    TableSpec,
    atomic_write_bytes,
    discover_c989m_device,
)
from c989m.restore import (
    cmd_restore,
    register_subcommand as register_restore_subcommand,
    validate_table_payload,
)


def _firmware_status_line(dev: C989MDevice) -> str:
    reader = getattr(dev, "read_device_info", None)
    if reader is None:
        return "Firmware: unknown (transport lacks 04 05 Device Info)"
    try:
        info = reader()
    except (RuntimeError, OSError) as exc:
        return f"Firmware: unknown (04 05 read failed: {exc})"
    line = f"Firmware: {info.bcd_version_str} (BCD 0x{info.bcd_version:04X})"
    if info.source != "04 05":
        line += " [USB bcdDevice fallback]"
    elif info.usb_bcd_mismatch:
        line += f" [USB bcdDevice 0x{info.usb_bcd_device:04X} differs]"
    return line


def cmd_status(dev: C989MDevice, _args: argparse.Namespace) -> int:
    print(_firmware_status_line(dev))
    light = dev.read_table(TABLES["lighting"].read_op)
    act = light[1088:1104]
    mode_id = act[0]
    mode_name = LIGHT_NAMES.get(mode_id, f"0x{mode_id:02x}")
    lit = sum(1 for i in range(512, 1088, 4) if light[i + 1 : i + 4] != b"\x00\x00\x00")
    print(
        f"Lighting: mode={mode_name} (0x{mode_id:02x}) color={format_rgb(act[1], act[2], act[3])} "
        f"rainbow={act[8]} brightness={act[9]} speed={act[10]} per_key_lit={lit}/{LED_SLOTS}"
    )

    wheel = dev.read_table(TABLES["wheel"].read_op)
    wparts = []
    for i in range(4):
        f_id, r, g, b = wheel[i * 4 : i * 4 + 4]
        wparts.append(f"{i + 1}:{WHEEL_NAMES.get(f_id, str(f_id))}({format_rgb(r, g, b)})")
    print("Smart Wheel: " + "  ".join(wparts))

    top = dev.read_table(TABLES["top"].read_op)
    overrides = []
    for idx in range(KEYMAP_SLOTS):
        entry = bytes(top[idx * 4 : idx * 4 + 4])
        if entry != b"\x00\x00\x00\x00":
            label = key_slot_label(idx)
            overrides.append(f"{label}={format_key_spec(entry)}")
    print(f"Top Layer overrides ({len(overrides)}): " + (", ".join(overrides) if overrides else "none"))

    fn = dev.read_table(TABLES["fn"].read_op)
    fn_bindings = []
    for idx in range(KEYMAP_SLOTS):
        entry = bytes(fn[idx * 4 : idx * 4 + 4])
        if entry not in (b"\x00\x00\x00\x00", b"\x05\x03\x00\x00"):
            label = key_slot_label(idx)
            fn_bindings.append(f"{label}={format_key_spec(entry)}")
    print(f"Fn Layer active bindings ({len(fn_bindings)}): " + (", ".join(fn_bindings) if fn_bindings else "none"))
    return 0


def cmd_rgb(dev: C989MDevice, args: argparse.Namespace) -> int:
    data = dev.read_table(TABLES["lighting"].read_op)
    orig = bytes(data)
    mode_id = parse_mode(args.mode) if args.mode is not None else data[1088]
    if not (1 <= mode_id <= 19 or mode_id == 0x80):
        raise ValueError(
            f"Invalid lighting mode id 0x{mode_id:02x} at offset 1088 "
            "(expected 0x01..0x13 or 0x80)"
        )
    idx = 19 if mode_id == 0x80 else (mode_id - 1)
    off = idx * 16
    rec = bytearray(data[off : off + 16])
    rec[0] = mode_id
    if args.color is not None:
        rec[1], rec[2], rec[3] = parse_rgb(args.color)
        if args.rainbow is None:
            rec[8] = 0
    if args.rainbow is not None:
        rec[8] = 1 if args.rainbow else 0
    if args.brightness is not None:
        if not (0 <= args.brightness <= 6):
            raise ValueError("Brightness must be 0..6")
        rec[9] = args.brightness
    if args.speed is not None:
        if not (0 <= args.speed <= 9):
            raise ValueError("Speed must be 0..9")
        rec[10] = args.speed
    rec[14:16] = b"\xaa\x55"

    data[off : off + 16] = rec
    data[1088:1104] = rec
    payload = bytes(data)
    if payload != orig:
        dev.write_table(TABLES["lighting"].write_op, payload)
        prefix = "Applied lighting"
    else:
        prefix = "Lighting unchanged (0 writes)"
    print(
        f"{prefix}: mode={LIGHT_NAMES.get(mode_id, hex(mode_id))} "
        f"color={format_rgb(rec[1], rec[2], rec[3])} rainbow={rec[8]} bri={rec[9]} spd={rec[10]}"
    )
    return 0


def cmd_perkey(dev: C989MDevice, args: argparse.Namespace) -> int:
    data = dev.read_table(TABLES["lighting"].read_op)
    orig = bytes(data)
    if args.clear:
        for i in range(LED_SLOTS):
            data[512 + i * 4 : 512 + i * 4 + 4] = b"\x80\x00\x00\x00"
    if args.fill is not None:
        r, g, b = parse_rgb(args.fill)
        for i in range(LED_SLOTS):
            data[512 + i * 4 : 512 + i * 4 + 4] = bytes([0x80, r, g, b])
    updated_labels: list[str] = []
    for item in args.set or []:
        if ":" not in item:
            raise ValueError(f"Expected KEY_OR_SLOT:RRGGBB, got '{item}'")
        slot_s, col_s = item.split(":", 1)
        slot = resolve_led_slot(slot_s)
        if col_s.strip().lower() == "off":
            r, g, b = 0, 0, 0
        else:
            r, g, b = parse_rgb(col_s)
        data[512 + slot * 4 : 512 + slot * 4 + 4] = bytes([0x80, r, g, b])
        updated_labels.append(f"{led_slot_label(slot)}={format_rgb(r, g, b)}")

    if not args.no_activate:
        rec = bytearray(data[304:320])
        rec[0] = 0x80
        if args.brightness is not None:
            if not (0 <= args.brightness <= 6):
                raise ValueError("Brightness must be 0..6")
            rec[9] = args.brightness
        rec[14:16] = b"\xaa\x55"
        data[304:320] = rec
        data[1088:1104] = rec

    payload = bytes(data)
    suffix = f" ({', '.join(updated_labels)})" if updated_labels else ""
    if payload != orig:
        dev.write_table(TABLES["lighting"].write_op, payload)
        print(f"Per-key lighting updated{suffix}.")
    else:
        print(f"Per-key lighting unchanged{suffix} (0 writes).")
    return 0


def cmd_wheel(dev: C989MDevice, args: argparse.Namespace) -> int:
    if not (1 <= args.slot <= 4):
        raise ValueError("Smart Wheel slot must be 1..4")
    data = dev.read_table(TABLES["wheel"].read_op)
    orig = bytes(data)
    off = (args.slot - 1) * 4
    if args.func is not None:
        data[off] = parse_wheel_func(args.func)
    if args.color is not None:
        r, g, b = parse_rgb(args.color)
        data[off + 1 : off + 4] = bytes([r, g, b])
    data[62:64] = b"\xaa\x55"
    payload = bytes(data)
    f_id, r, g, b = payload[off : off + 4]
    if payload != orig:
        dev.write_table(TABLES["wheel"].write_op, payload)
        print(
            f"Smart Wheel slot {args.slot} -> func={WHEEL_NAMES.get(f_id, f_id)} "
            f"color={format_rgb(r, g, b)}"
        )
    else:
        print(
            f"Smart Wheel slot {args.slot} unchanged (0 writes): "
            f"func={WHEEL_NAMES.get(f_id, f_id)} color={format_rgb(r, g, b)}"
        )
    return 0


def cmd_remap(dev: C989MDevice, args: argparse.Namespace) -> int:
    spec = TABLES["top"] if args.layer == "top" else TABLES["fn"]
    slot = resolve_key_slot(args.slot)
    entry = parse_key_spec(args.to)
    data = dev.read_table(spec.read_op)
    orig = bytes(data)
    data[slot * 4 : slot * 4 + 4] = entry
    data[638:640] = b"\xaa\x55"
    payload = bytes(data)
    label = key_slot_label(slot)
    if payload != orig:
        dev.write_table(spec.write_op, payload)
        print(f"Remapped {args.layer} slot {slot} ({label}) -> {format_key_spec(entry)} ({entry.hex()})")
    else:
        print(
            f"Keymap {args.layer} slot {slot} ({label}) unchanged (0 writes): "
            f"{format_key_spec(entry)} ({entry.hex()})"
        )
    return 0


def cmd_backup(dev: C989MDevice, args: argparse.Namespace) -> int:
    out_dir = pathlib.Path(args.dir).expanduser()
    snapshots: list[tuple[TableSpec, bytes]] = []
    for name, spec in TABLES.items():
        raw = bytes(dev.read_table(spec.read_op))
        res = validate_table_payload(name, raw)
        if not res.valid:
            raise ValueError(
                f"Refusing to write backup: table '{name}' (04 {spec.read_op:02x}) "
                f"failed validation: {'; '.join(res.errors)}"
            )
        snapshots.append((spec, raw))

    out_dir.mkdir(parents=True, exist_ok=True)
    for spec, raw in snapshots:
        path = out_dir / spec.filename
        atomic_write_bytes(path, raw)
        print(f"Saved {len(raw):4d}B -> {path}")
    return 0


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(prog="c989mctl", description="Cloud Nine C989M Linux controller")
    ap.add_argument("-V", "--version", action="version", version=f"%(prog)s {__version__}")
    ap.add_argument("-d", "--device", help="Override /dev/hidrawX path")
    ap.add_argument(
        "--force-device",
        action="store_true",
        help="Bypass sysfs VID:PID, interface, and descriptor verification for --device",
    )
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser(
        "status",
        help="Read firmware version, lighting, Smart Wheel, and Top/Fn layer bindings",
    )

    p_rgb = sub.add_parser("rgb", help="Set global lighting mode, color, brightness, or speed")
    p_rgb.add_argument("-m", "--mode", help="Mode name (static, breath, spectrum, user, ...) or 1..19")
    p_rgb.add_argument("-c", "--color", help="Hex RGB color (e.g. 00ffcc or #00ffcc)")
    p_rgb.add_argument("-b", "--brightness", type=int, help="Brightness 0..6 (0=off)")
    p_rgb.add_argument("-s", "--speed", type=int, help="Animation speed 0..9")
    p_rgb.add_argument("-r", "--rainbow", type=int, choices=[0, 1], help="Full-spectrum toggle (0 or 1)")

    p_pk = sub.add_parser("perkey", help="Edit per-key LED table (144 slots) and activate User mode")
    p_pk.add_argument("--clear", action="store_true", help="Turn off all 144 per-key LEDs first")
    p_pk.add_argument("--fill", help="Fill all 144 per-key LEDs with RRGGBB first")
    p_pk.add_argument(
        "--set",
        action="append",
        metavar="KEY_OR_SLOT:RRGGBB",
        help="Set LED by key name (W, ESC, M1, ...) or slot 0..143 (use slot0..slot9 for raw numeric slots 0..9; repeatable)",
    )
    p_pk.add_argument("-b", "--brightness", type=int, help="User-mode brightness 0..6")
    p_pk.add_argument("--no-activate", action="store_true", help="Update per-key table without switching to user mode")

    p_wh = sub.add_parser("wheel", help="Configure Smart Wheel slot 1..4")
    p_wh.add_argument("slot", type=int, help="Wheel mode slot (1..4)")
    p_wh.add_argument(
        "-f",
        "--func",
        help="Function: volume, task, scroll, brightness, hscroll, backlight, or 0..5",
    )
    p_wh.add_argument("-c", "--color", help="Ring LED hex color RRGGBB")

    p_rm = sub.add_parser("remap", help="Read-modify-write a single key slot on Top or Fn layer")
    p_rm.add_argument(
        "slot",
        help="Key name (M1..M4, COPY, ESC, CAPSLOCK, ...) or index 0..158 (use slot0..slot9 for raw numeric slots 0..9)",
    )
    p_rm.add_argument("to", help="Target: f13, ctrl+shift+x, mouse:back, consumer:0x0192, blank, default, raw:XXXXXXXX")
    p_rm.add_argument("-l", "--layer", choices=["top", "fn"], default="top")

    p_bk = sub.add_parser("backup", help="Dump all 5 onboard flash tables locally")
    p_bk.add_argument("dir", nargs="?", default="~/.config/c989m/backup")

    register_restore_subcommand(sub)
    register_keys_subcommand(sub)
    register_profile_subcommand(sub)
    register_probe_subcommand(sub)
    register_firmware_subcommand(sub)
    return ap


def _needs_device(args: argparse.Namespace) -> bool:
    if args.cmd in ("keys", "firmware"):
        return False
    if args.cmd == "restore" and getattr(args, "validate_only", False):
        return False
    if args.cmd == "profile":
        return profile_needs_device(args)
    if args.cmd == "probe":
        return probe_needs_device(args)
    return True


def dispatch(args: argparse.Namespace, dev: C989MDevice | None) -> int:
    if args.cmd == "keys":
        cmd_keys(None, args)
        return 0
    if args.cmd == "restore":
        return cmd_restore(dev, args)
    if args.cmd == "profile":
        return cmd_profile(dev, args)
    if args.cmd == "probe":
        return cmd_probe(dev, args)
    if args.cmd == "firmware":
        return cmd_firmware(dev, args)

    if dev is None:
        raise RuntimeError(f"Device connection is required for '{args.cmd}'")

    handlers = {
        "status": cmd_status,
        "rgb": cmd_rgb,
        "perkey": cmd_perkey,
        "wheel": cmd_wheel,
        "remap": cmd_remap,
        "backup": cmd_backup,
    }
    return handlers[args.cmd](dev, args)


def run_cli(argv: Sequence[str] | None = None, *, device: C989MDevice | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if not _needs_device(args):
        return dispatch(args, device if args.cmd == "firmware" else None)

    if device is not None:
        return dispatch(args, device)

    if args.cmd == "status" and args.device is None:
        found = discover_c989m_device()
        if found.mode == MODE_BOOTROM:
            print("\n".join(bootrom_guidance_lines()))
            return 0

    with HidrawDevice.open(args.device, force_device=args.force_device) as dev:
        return dispatch(args, dev)


def main(argv: Sequence[str] | None = None, *, device: C989MDevice | None = None) -> int:
    try:
        return run_cli(argv, device=device)
    except BrokenPipeError:
        try:
            sys.stdout.flush()
        except BrokenPipeError:
            try:
                devnull = os.open(os.devnull, os.O_WRONLY)
                try:
                    os.dup2(devnull, sys.stdout.fileno())
                finally:
                    os.close(devnull)
            except (OSError, ValueError):
                pass
        return 0
    except KeyboardInterrupt:
        print("c989mctl: interrupted.", file=sys.stderr)
        return 130
    except EOFError:
        print("c989mctl: error: unexpected end of input.", file=sys.stderr)
        return 1
    except PermissionError as exc:
        print(
            f"c989mctl: error: {exc}\n"
            "Hint: install udev/70-c989m.rules (e.g. to /etc/udev/rules.d/70-c989m.rules) "
            "and reload udev rules, then replug the keyboard.",
            file=sys.stderr,
        )
        return 1
    except (ValueError, OSError, RuntimeError) as exc:
        print(f"c989mctl: error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
