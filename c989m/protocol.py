"""Low-level HID Feature Report transport and table definitions for Cloud Nine C989M.

Hardware provenance (*Works On My Machine / YMMV*): every runtime opcode
(`04 18` / `04 <op>` / `04 02` / `04 f0` / `04 05`), table size, chunk count and
internal NOR flash offset (`0x9000..0xA6BF`) in this module was proven on a
single retail Cloud Nine C989M unit (`0c45:8006` `if00`, firmware `v1.82.0.0`),
plus its SONiX `SN32F248B` Mask-ROM ISP recovery enumeration (`0c45:7040`).
Other production batches or the sibling `0c45:8009` PID are untested.
"""

from __future__ import annotations

import contextlib
import dataclasses
import errno
import fcntl
import glob
import math
import os
import pathlib
import struct
import tempfile
import threading
import time
from typing import Iterator, Protocol

VID_SONIX = 0x0C45
PID_C989M = 0x8006
PID_C989M_ALT = 0x8009  # Sibling C989 PID accepted in firmware descriptors (untested by author)
PID_SONIX_BOOTROM = 0x7040  # Cold-boot SN32F248B Mask-ROM ISP recovery PID

VID_PID = "00000C45:00008006"
VID_PID_BOOTROM = "00000C45:00007040"

MODE_RUNTIME = "runtime"  # 0c45:8006 if00 runtime keyboard firmware
MODE_BOOTROM = "bootrom_recovery"  # 0c45:7040 if00 SONiX Mask-ROM ISP

# Read-only `04 05` Device Info block @ internal flash 0x9000 (2 x 64 B chunks).
OP_READ_DEVICE_INFO = 0x05
DEVICE_INFO_CHUNKS = 2
DEVICE_INFO_HEADER = b"\x40\x30\x00\x00"


@dataclasses.dataclass(frozen=True)
class TableSpec:
    name: str
    filename: str
    read_op: int
    write_op: int
    chunks: int
    tail_offset: int | None  # Offset of 0xAA 0x55 tail, or None for per-record tails (lighting)

    @property
    def size(self) -> int:
        return self.chunks * 64


TABLES: dict[str, TableSpec] = {
    "top": TableSpec("top", "top_0x10.bin", 0x10, 0x11, 10, 638),
    "lighting": TableSpec("lighting", "lighting_0x12.bin", 0x12, 0x13, 18, None),
    "settings": TableSpec("settings", "settings_0x16.bin", 0x16, 0x17, 1, 62),
    "wheel": TableSpec("wheel", "wheel_0x24.bin", 0x24, 0x25, 1, 62),
    "fn": TableSpec("fn", "fn_0x26.bin", 0x26, 0x27, 10, 638),
}

TABLES_BY_READ_OP: dict[int, TableSpec] = {t.read_op: t for t in TABLES.values()}
TABLES_BY_WRITE_OP: dict[int, TableSpec] = {t.write_op: t for t in TABLES.values()}
TABLES_BY_FILENAME: dict[str, TableSpec] = {t.filename: t for t in TABLES.values()}

# Expected 64-byte chunk counts per opcode (hard guardrail against flash overrun)
TABLE_CHUNKS: dict[int, int] = {}
for _spec in TABLES.values():
    TABLE_CHUNKS[_spec.read_op] = _spec.chunks
    TABLE_CHUNKS[_spec.write_op] = _spec.chunks


def _ioc(direction: int, ioc_type: str, nr: int, size: int) -> int:
    return (direction << 30) | (size << 16) | (ord(ioc_type) << 8) | nr


HIDIOCSFEATURE_65 = _ioc(3, "H", 0x06, 65)
HIDIOCGFEATURE_65 = _ioc(3, "H", 0x07, 65)


def checksum16(payload: bytes | bytearray) -> int:
    """Return the SONiX 16-bit little-endian byte sum."""
    return sum(payload) & 0xFFFF


def format_bcd(bcd: int) -> str:
    """Format a 16-bit BCD firmware version (``0x0182`` -> ``"1.82"``)."""
    return f"{(bcd >> 8) & 0xFF:x}.{bcd & 0xFF:02x}"


@dataclasses.dataclass(frozen=True)
class DeviceInfoReport:
    """Parsed `04 05` Device Info block (`0x9000..0x907F`) and/or USB `bcdDevice`."""

    header: bytes
    vid: int
    pid: int
    bcd_version: int
    usb_bcd_device: int | None = None
    source: str = "04 05"  # "04 05" (HID Device Info) or "bcdDevice" (sysfs fallback)

    @property
    def bcd_version_str(self) -> str:
        return format_bcd(self.bcd_version)

    @property
    def usb_bcd_mismatch(self) -> bool:
        return self.usb_bcd_device is not None and self.usb_bcd_device != self.bcd_version

    def to_json_dict(self) -> dict[str, object]:
        return {
            "mode": MODE_RUNTIME,
            "vid": self.vid,
            "pid": self.pid,
            "bcd_version": self.bcd_version,
            "bcd_version_str": self.bcd_version_str,
            "usb_bcd_device": self.usb_bcd_device,
            "source": self.source,
        }


def build_device_info_block(
    bcd_version: int = 0x0182,
    *,
    vid: int = VID_SONIX,
    pid: int = PID_C989M,
) -> bytes:
    """Build a 128-byte `04 05` Device Info block (v1.82 default)."""
    head = DEVICE_INFO_HEADER + struct.pack("<HHH", vid, pid, bcd_version) + b"\xff\xff"
    return head.ljust(DEVICE_INFO_CHUNKS * 64, b"\x00")


def parse_device_info_block(data: bytes | bytearray, usb_bcd_device: int | None = None) -> DeviceInfoReport:
    """Validate and parse a 128-byte `04 05` Device Info block."""
    raw = bytes(data)
    if len(raw) != DEVICE_INFO_CHUNKS * 64:
        raise RuntimeError(
            f"04 05 Device Info expected {DEVICE_INFO_CHUNKS * 64}B, got {len(raw)}B"
        )
    if raw[:4] != DEVICE_INFO_HEADER:
        raise RuntimeError(
            f"04 05 Device Info header {raw[:4].hex()} != expected {DEVICE_INFO_HEADER.hex()}"
        )
    vid, pid, bcd = struct.unpack_from("<HHH", raw, 4)
    return DeviceInfoReport(
        header=raw[:4],
        vid=vid,
        pid=pid,
        bcd_version=bcd,
        usb_bcd_device=usb_bcd_device,
        source="04 05",
    )


def default_lock_path() -> str:
    """Return the canonical shared HID lock file path.

    Precedence (shared with Rust c989m-core and Hyprland hooks):
    1. ``C989M_LOCK_FILE`` if set and non-empty
    2. ``<XDG_RUNTIME_DIR>/c989mctl.lock`` if ``XDG_RUNTIME_DIR`` is set and non-empty
    3. ``/tmp/c989mctl-<euid>.lock``
    """
    override = os.environ.get("C989M_LOCK_FILE", "")
    if override:
        return override
    xdg_runtime = os.environ.get("XDG_RUNTIME_DIR", "")
    if xdg_runtime:
        return os.path.join(xdg_runtime, "c989mctl.lock")
    return f"/tmp/c989mctl-{os.geteuid()}.lock"


_LOCK_STATE = threading.local()


def _held_locks() -> dict[str, int]:
    held = getattr(_LOCK_STATE, "held", None)
    if held is None:
        held = {}
        _LOCK_STATE.held = held
    return held


def hid_lock_held(lock_path: str | None = None) -> bool:
    """Return True if the current thread already holds ``hid_lock`` on ``lock_path``."""
    key = os.path.abspath(lock_path or default_lock_path())
    return _held_locks().get(key, 0) > 0


@contextlib.contextmanager
def hid_lock(
    lock_path: str | None = None,
    timeout: float | None = None,
) -> Iterator[None]:
    """Acquire an exclusive, re-entrant flock around a HID transaction.

    Skipped when ``C989M_LOCK_HELD=1`` is set in the environment (for example
    when invoked under ``hypr/c989m-hook.sh`` which already holds the lock).

    Re-entrant within the same thread (``SR-11``): an outer ``with hid_lock():``
    spanning pre-flash backup -> ISP flash -> USB re-enumeration -> 5-table
    restore keeps the *same* ``flock`` descriptor held, and nested per-table
    ``read_table``/``write_table`` transactions become no-ops instead of
    deadlocking or dropping the lock mid-update.
    """
    if os.environ.get("C989M_LOCK_HELD") == "1":
        yield
        return

    path = lock_path or default_lock_path()
    key = os.path.abspath(path)
    held = _held_locks()
    if held.get(key, 0) > 0:
        held[key] += 1
        try:
            yield
        finally:
            held[key] -= 1
        return

    if timeout is None:
        raw_timeout = os.environ.get("C989M_LOCK_TIMEOUT") or "5"
        try:
            timeout_s = float(raw_timeout)
        except ValueError as exc:
            raise ValueError(
                f"Invalid C989M_LOCK_TIMEOUT value {raw_timeout!r}"
            ) from exc
    else:
        timeout_s = float(timeout)
    if not math.isfinite(timeout_s) or timeout_s < 0:
        raise ValueError(f"Lock timeout must be a finite number >= 0, got {timeout_s!r}")

    parent = os.path.dirname(os.path.abspath(path))
    if parent:
        os.makedirs(parent, exist_ok=True)

    flags = os.O_CREAT | os.O_RDWR | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags, 0o600)
    acquired = False
    try:
        deadline = time.monotonic() + timeout_s
        while True:
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                acquired = True
                break
            except OSError as exc:
                if exc.errno not in (errno.EAGAIN, errno.EWOULDBLOCK):
                    raise
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError(
                        f"Timed out after {timeout_s:g}s waiting for HID lock {path}"
                    ) from exc
                time.sleep(min(0.02, remaining))
        held[key] = 1
        try:
            yield
        finally:
            held.pop(key, None)
    finally:
        if acquired:
            try:
                fcntl.flock(fd, fcntl.LOCK_UN)
            except OSError:
                pass
        os.close(fd)


def atomic_write_bytes(path: pathlib.Path, data: bytes) -> None:
    """Atomically write bytes to ``path`` using temp file + fsync + os.replace."""
    target = pathlib.Path(path)
    if target.exists() and target.is_dir():
        raise IsADirectoryError(f"Target path is a directory: {target}")
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp_path: str | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="wb",
            dir=str(target.parent),
            prefix=f".{target.name}.",
            suffix=".tmp",
            delete=False,
        ) as tmp:
            tmp_path = tmp.name
            tmp.write(data)
            tmp.flush()
            os.fsync(tmp.fileno())
        os.replace(tmp_path, target)
        tmp_path = None
    finally:
        if tmp_path is not None:
            try:
                os.unlink(tmp_path)
            except OSError:
                pass


def atomic_write_text(path: pathlib.Path, text: str, encoding: str = "utf-8") -> None:
    """Atomically write text to ``path`` using temp file + fsync + os.replace."""
    atomic_write_bytes(path, text.encode(encoding))


def _is_valid_if00_rdesc(raw: bytes) -> bool:
    """Verify the 79-byte Cloud Nine C989M interface 00 HID report descriptor signature."""
    return len(raw) == 79 and raw[59:62] in (b"\x2a\x65\x00", b"\x2a\xff\x00")


def _hidraw_sort_key(uevent_path: str) -> tuple[int, int, str]:
    name = os.path.basename(os.path.dirname(os.path.dirname(uevent_path)))
    if name.startswith("hidraw") and name[6:].isdigit():
        return (0, int(name[6:]), name)
    return (1, 0, name)


def _scan_hidraw_if0(sysfs_root: str, vid_pid: str, *, check_rdesc: bool) -> str | None:
    pattern = os.path.join(sysfs_root, "class", "hidraw", "hidraw*", "device", "uevent")
    for uevent in sorted(glob.glob(pattern), key=_hidraw_sort_key):
        try:
            with open(uevent, "r", encoding="utf-8", errors="ignore") as f:
                if vid_pid not in f.read().upper():
                    continue
            hidraw_name = os.path.basename(os.path.dirname(os.path.dirname(uevent)))
            dev_dir = os.path.realpath(os.path.dirname(uevent))
            iface_file = os.path.join(os.path.dirname(dev_dir), "bInterfaceNumber")
            if not os.path.exists(iface_file):
                continue
            with open(iface_file, "r", encoding="utf-8") as f:
                if f.read().strip() != "00":
                    continue
            rdesc_file = os.path.join(dev_dir, "report_descriptor")
            if check_rdesc and os.path.exists(rdesc_file):
                try:
                    with open(rdesc_file, "rb") as rf:
                        rdesc = rf.read()
                except OSError:
                    rdesc = None
                if rdesc is not None and not _is_valid_if00_rdesc(rdesc):
                    continue
            return f"/dev/{hidraw_name}"
        except OSError:
            continue
    return None


def find_hidraw_if0(sysfs_root: str = "/sys") -> str:
    """Locate the /dev/hidraw* node for Cloud Nine C989M runtime interface 00 (0c45:8006)."""
    found = _scan_hidraw_if0(sysfs_root, VID_PID, check_rdesc=True)
    if found is None:
        raise RuntimeError("C989M (0c45:8006) interface 00 not found under /dev/hidraw*")
    return found


def find_bootrom_hidraw_if0(sysfs_root: str = "/sys") -> str:
    """Locate the /dev/hidraw* node for SONiX SN32F248B Mask-ROM ISP (0c45:7040) if00."""
    found = _scan_hidraw_if0(sysfs_root, VID_PID_BOOTROM, check_rdesc=False)
    if found is None:
        raise RuntimeError("SONiX Mask-ROM ISP (0c45:7040) interface 00 not found under /dev/hidraw*")
    return found


def read_usb_bcd_device(dev_path: str, sysfs_root: str = "/sys") -> int | None:
    """Return the USB ``bcdDevice`` (e.g. ``0x0182``) for a hidraw node via sysfs, or None."""
    basename = os.path.basename(os.path.realpath(dev_path))
    sys_dev_link = os.path.join(sysfs_root, "class", "hidraw", basename, "device")
    try:
        hid_dir = os.path.realpath(sys_dev_link)
        usb_device_dir = os.path.dirname(os.path.dirname(hid_dir))
        with open(os.path.join(usb_device_dir, "bcdDevice"), "r", encoding="utf-8") as f:
            raw = f.read().strip()
        return int(raw, 16) if raw else None
    except (OSError, ValueError):
        return None


@dataclasses.dataclass(frozen=True)
class DiscoveredDevice:
    """Result of dual-PID discovery (runtime 0c45:8006 vs BootROM 0c45:7040)."""

    path: str
    mode: str
    vid: int
    pid: int
    usb_bcd_device: int | None = None


def discover_c989m_device(sysfs_root: str = "/sys") -> DiscoveredDevice:
    """Discover runtime ``0c45:8006`` if00 first, then Mask-ROM ``0c45:7040`` if00."""
    runtime = _scan_hidraw_if0(sysfs_root, VID_PID, check_rdesc=True)
    if runtime is not None:
        return DiscoveredDevice(
            path=runtime,
            mode=MODE_RUNTIME,
            vid=VID_SONIX,
            pid=PID_C989M,
            usb_bcd_device=read_usb_bcd_device(runtime, sysfs_root),
        )
    bootrom = _scan_hidraw_if0(sysfs_root, VID_PID_BOOTROM, check_rdesc=False)
    if bootrom is not None:
        return DiscoveredDevice(path=bootrom, mode=MODE_BOOTROM, vid=VID_SONIX, pid=PID_SONIX_BOOTROM)
    raise RuntimeError(
        "Neither C989M runtime (0c45:8006) nor SONiX Mask-ROM ISP (0c45:7040) "
        "interface 00 found under /dev/hidraw*"
    )


def verify_hidraw_device(dev_path: str, sysfs_root: str = "/sys") -> None:
    """Verify an explicit /dev/hidraw* path belongs to a Cloud Nine C989M if00."""
    real_dev = os.path.realpath(dev_path)
    basename = os.path.basename(real_dev)
    sys_dev_link = os.path.join(sysfs_root, "class", "hidraw", basename, "device")
    if not basename.startswith("hidraw") or not os.path.exists(sys_dev_link):
        raise ValueError(
            f"Cannot verify hidraw device '{dev_path}' (no sysfs entry at {sys_dev_link}); "
            "pass --force-device to override"
        )

    dev_dir = os.path.realpath(sys_dev_link)
    uevent_file = os.path.join(dev_dir, "uevent")
    try:
        with open(uevent_file, "r", encoding="utf-8", errors="ignore") as f:
            uevent_text = f.read()
    except OSError as exc:
        raise ValueError(
            f"Cannot read sysfs uevent for '{dev_path}' ({uevent_file}: {exc}); "
            "pass --force-device to override"
        ) from exc
    if VID_PID not in uevent_text.upper():
        raise ValueError(
            f"Device '{dev_path}' does not match C989M VID:PID ({VID_PID}); "
            "pass --force-device to override"
        )

    iface_file = os.path.join(os.path.dirname(dev_dir), "bInterfaceNumber")
    try:
        with open(iface_file, "r", encoding="utf-8") as f:
            iface = f.read().strip()
    except OSError as exc:
        raise ValueError(
            f"Cannot read USB interface number for '{dev_path}' ({iface_file}: {exc}); "
            "pass --force-device to override"
        ) from exc
    if iface != "00":
        raise ValueError(
            f"Device '{dev_path}' is USB interface '{iface}', expected interface '00'; "
            "pass --force-device to override"
        )

    rdesc_file = os.path.join(dev_dir, "report_descriptor")
    if os.path.exists(rdesc_file):
        try:
            with open(rdesc_file, "rb") as rf:
                rdesc = rf.read()
        except OSError:
            rdesc = None
        if rdesc is not None and not _is_valid_if00_rdesc(rdesc):
            raise ValueError(
                f"Device '{dev_path}' HID report descriptor ({len(rdesc)}B) does not match "
                "Cloud Nine C989M if00 signature (expected 79B); pass --force-device to override"
            )


def _pkt(*head: int) -> bytes:
    return bytes(head).ljust(64, b"\x00")


def _set_feature(fd: int, data64: bytes) -> None:
    if len(data64) != 64:
        raise ValueError(f"Expected 64-byte feature packet, got {len(data64)}")
    fcntl.ioctl(fd, HIDIOCSFEATURE_65, bytearray(b"\x00" + data64), True)
    time.sleep(0.02)


def _get_feature(fd: int) -> bytes:
    buf = bytearray(65)
    fcntl.ioctl(fd, HIDIOCGFEATURE_65, buf, True)
    time.sleep(0.02)
    return bytes(buf[1:])


VERIFY_ECHO_MAX_RETRIES = 2
VERIFY_ECHO_RETRY_DELAY_S = 0.025


def _open_session(fd: int) -> None:
    _set_feature(fd, _pkt(0x04, 0x18))
    r = _get_feature(fd)
    if r[:4] == b"\x04\x18\x00\xff":
        _set_feature(fd, _pkt(0x04, 0x18))
        r = _get_feature(fd)
    if r[:4] != b"\x04\x18\x00\x01":
        raise RuntimeError(f"Session open (04 18) failed: {r[:8].hex()}")


def _read_op_chunks(fd: int, read_op: int, chunks: int) -> bytearray:
    """Select ``04 <read_op>`` and read ``chunks`` 64-byte payload packets.

    Handles the ``v1.82.0.0`` cold-boot quirk where the first read after power-on
    (before any ``04 02`` verify completes) emits an explicit 64-byte ACK packet
    (``04 <op> 00 01 00 00 00 00 <chunks> 00...``) ahead of chunk 0.
    """
    _set_feature(fd, _pkt(0x04, read_op, 0, 0, 0, 0, 0, 0, chunks))
    expected_ack = _pkt(0x04, read_op, 0, 1, 0, 0, 0, 0, chunks)
    first = _get_feature(fd)
    if (
        first[:2] == bytes([0x04, read_op])
        and first[3] == 0xFF
        and all(b == 0 for b in first[4:64])
    ):
        raise RuntimeError(f"Read 04 {read_op:02x} NACK: {first[:8].hex()}")

    if first == expected_ack:
        data = bytearray()
        remaining = chunks
    else:
        data = bytearray(first)
        remaining = chunks - 1

    for _ in range(remaining):
        data.extend(_get_feature(fd))
    return data


def _send_and_read_verify(fd: int) -> bytes:
    """Send ``04 02`` and poll ``GET_REPORT``, retrying up to 2 times if the MCU
    briefly echoes the unprocessed ``04 02 00 00...`` command buffer.
    """
    verify_cmd = _pkt(0x04, 0x02)
    _set_feature(fd, verify_cmd)
    reply = _get_feature(fd)
    for _ in range(VERIFY_ECHO_MAX_RETRIES):
        if reply != verify_cmd:
            break
        time.sleep(VERIFY_ECHO_RETRY_DELAY_S)
        reply = _get_feature(fd)
    return reply


class C989MDevice(Protocol):
    """Transport interface for reading and writing C989M flash tables."""

    def read_table(self, read_op: int) -> bytearray: ...
    def write_table(self, write_op: int, payload: bytes) -> None: ...


class HidrawDevice:
    """Real Linux /dev/hidraw* transport for Cloud Nine C989M if00."""

    def __init__(self, fd: int, path: str = "") -> None:
        self.fd = fd
        self.path = path

    @classmethod
    def open(cls, path: str | None = None, *, force_device: bool = False) -> "HidrawDevice":
        if path is not None:
            if not force_device:
                verify_hidraw_device(path)
            dev_path = path
        else:
            dev_path = find_hidraw_if0()
        fd = os.open(dev_path, os.O_RDWR)
        return cls(fd, dev_path)

    def close(self) -> None:
        if self.fd >= 0:
            os.close(self.fd)
            self.fd = -1

    def __enter__(self) -> "HidrawDevice":
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()

    def read_table(self, read_op: int) -> bytearray:
        if read_op not in TABLES_BY_READ_OP:
            raise ValueError(f"Unsupported read opcode: 0x{read_op:02x}")
        chunks = TABLE_CHUNKS[read_op]
        with hid_lock():
            _open_session(self.fd)
            data = _read_op_chunks(self.fd, read_op, chunks)
            r = _send_and_read_verify(self.fd)
            if r[:4] != b"\x04\x02\x00\x01":
                raise RuntimeError(f"Read verify (04 02) failed: {r[:8].hex()}")
            got = struct.unpack_from("<H", r, 4)[0]
            exp = checksum16(data)
            if got != exp:
                raise RuntimeError(
                    f"Read checksum mismatch on 04 {read_op:02x}: dev=0x{got:04x} local=0x{exp:04x}"
                )
            return data

    def read_device_info(self) -> DeviceInfoReport:
        """Read the 128-byte `04 05` Device Info block with `04 02` checksum verification.

        Records sysfs USB ``bcdDevice`` as a cross-check; falls back to it alone if
        the `04 05` exchange fails but ``bcdDevice`` is available.
        """
        usb_bcd = read_usb_bcd_device(self.path) if self.path else None
        try:
            with hid_lock():
                _open_session(self.fd)
                data = _read_op_chunks(self.fd, OP_READ_DEVICE_INFO, DEVICE_INFO_CHUNKS)
                r = _send_and_read_verify(self.fd)
                if r[:4] != b"\x04\x02\x00\x01":
                    raise RuntimeError(f"Read verify (04 02) failed on 04 05: {r[:8].hex()}")
                got = struct.unpack_from("<H", r, 4)[0]
                exp = checksum16(data)
                if got != exp:
                    raise RuntimeError(
                        f"Read checksum mismatch on 04 05: dev=0x{got:04x} local=0x{exp:04x}"
                    )
            return parse_device_info_block(data, usb_bcd_device=usb_bcd)
        except (RuntimeError, OSError):
            if usb_bcd is None:
                raise
            return DeviceInfoReport(
                header=b"",
                vid=VID_SONIX,
                pid=PID_C989M,
                bcd_version=usb_bcd,
                usb_bcd_device=usb_bcd,
                source="bcdDevice",
            )

    def write_table(self, write_op: int, payload: bytes) -> None:
        if write_op not in TABLES_BY_WRITE_OP:
            raise ValueError(f"Unsupported write opcode: 0x{write_op:02x}")
        spec = TABLES_BY_WRITE_OP[write_op]
        expected_chunks = TABLE_CHUNKS[write_op]
        if len(payload) != expected_chunks * 64:
            raise ValueError(
                f"Refusing write to 04 {write_op:02x}: expected {expected_chunks * 64}B, got {len(payload)}B"
            )
        from c989m.restore import validate_table_payload

        res = validate_table_payload(spec.name, payload)
        if not res.valid:
            raise ValueError(
                f"Refusing write to {spec.name} (04 {write_op:02x}): validation failed: {'; '.join(res.errors)}"
            )

        exp_sum = checksum16(payload)
        with hid_lock():
            _open_session(self.fd)
            _set_feature(self.fd, _pkt(0x04, write_op, 0, 0, 0, 0, 0, 0, expected_chunks))
            r = _get_feature(self.fd)
            if r[:4] != bytes([0x04, write_op, 0x00, 0x01]):
                raise RuntimeError(f"Write select (04 {write_op:02x}) failed: {r[:8].hex()}")

            for i in range(expected_chunks):
                _set_feature(self.fd, payload[i * 64 : (i + 1) * 64])

            r = _send_and_read_verify(self.fd)
            if r[:4] != b"\x04\x02\x00\x01":
                raise RuntimeError(
                    f"Write verify (04 02) failed on 04 {write_op:02x}: {r[:8].hex()} (commit aborted)"
                )
            got_sum = struct.unpack_from("<H", r, 4)[0]
            if got_sum != exp_sum:
                raise RuntimeError(
                    f"Write checksum mismatch: dev=0x{got_sum:04x} local=0x{exp_sum:04x} (commit aborted)"
                )

            _set_feature(self.fd, _pkt(0x04, 0xF0))
            r = _get_feature(self.fd)
            if r[:4] != b"\x04\xf0\x00\x01":
                raise RuntimeError(f"Commit (04 f0) failed: {r[:8].hex()}")


class MemoryDevice:
    """In-memory mock C989M device enforcing identical table-size guardrails."""

    def __init__(
        self,
        tables_by_name: dict[str, bytes | bytearray] | None = None,
        *,
        bcd_version: int = 0x0182,
        usb_bcd_device: int | None = 0x0182,
    ) -> None:
        self._tables: dict[int, bytearray] = {}
        self.reads: list[int] = []
        self.writes: list[tuple[int, bytes]] = []
        self.device_info_block = build_device_info_block(bcd_version)
        self.usb_bcd_device = usb_bcd_device
        self.device_info_reads = 0
        for name, spec in TABLES.items():
            if tables_by_name and name in tables_by_name:
                raw = bytes(tables_by_name[name])
                if len(raw) != spec.size:
                    raise ValueError(f"Table '{name}' expected {spec.size}B, got {len(raw)}B")
                self._tables[spec.read_op] = bytearray(raw)
            else:
                buf = bytearray(spec.size)
                if spec.tail_offset is not None:
                    buf[spec.tail_offset : spec.tail_offset + 2] = b"\xaa\x55"
                else:
                    for i in range(20):
                        buf[i * 16] = 0x80 if i == 19 else (i + 1)
                        buf[i * 16 + 14 : i * 16 + 16] = b"\xaa\x55"
                    for i in range(144):
                        buf[512 + i * 4] = 0x80
                    buf[1088:1104] = buf[0:16]
                self._tables[spec.read_op] = buf

    @classmethod
    def from_backup_dir(cls, backup_dir: str | pathlib.Path) -> "MemoryDevice":
        root = pathlib.Path(backup_dir)
        loaded: dict[str, bytes] = {}
        for name, spec in TABLES.items():
            p = root / spec.filename
            if p.exists():
                loaded[name] = p.read_bytes()
        return cls(loaded)

    def read_table(self, read_op: int) -> bytearray:
        if read_op not in TABLES_BY_READ_OP:
            raise ValueError(f"Unsupported read opcode: 0x{read_op:02x}")
        self.reads.append(read_op)
        return bytearray(self._tables[read_op])

    def read_device_info(self) -> DeviceInfoReport:
        """Serve the `04 05` Device Info block (v1.82 by default)."""
        self.device_info_reads += 1
        return parse_device_info_block(self.device_info_block, usb_bcd_device=self.usb_bcd_device)

    def write_table(self, write_op: int, payload: bytes) -> None:
        if write_op not in TABLES_BY_WRITE_OP:
            raise ValueError(f"Unsupported write opcode: 0x{write_op:02x}")
        spec = TABLES_BY_WRITE_OP[write_op]
        if len(payload) != spec.size:
            raise ValueError(
                f"Refusing write to 04 {write_op:02x}: expected {spec.size}B, got {len(payload)}B"
            )
        from c989m.restore import validate_table_payload

        res = validate_table_payload(spec.name, payload)
        if not res.valid:
            raise ValueError(
                f"Refusing write to {spec.name} (04 {write_op:02x}): validation failed: {'; '.join(res.errors)}"
            )
        data = bytes(payload)
        self._tables[spec.read_op] = bytearray(data)
        self.writes.append((write_op, data))
