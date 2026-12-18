"""Low-level HID Feature Report transport and table definitions for Cloud Nine C989M."""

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
import time
from typing import Iterator, Protocol

VID_PID = "00000C45:00008006"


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


@contextlib.contextmanager
def hid_lock(
    lock_path: str | None = None,
    timeout: float | None = None,
) -> Iterator[None]:
    """Acquire an exclusive flock around a single HID table transaction.

    Skipped when ``C989M_LOCK_HELD=1`` is set in the environment (for example
    when invoked under ``hypr/c989m-hook.sh`` which already holds the lock).
    """
    if os.environ.get("C989M_LOCK_HELD") == "1":
        yield
        return

    path = lock_path or default_lock_path()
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
        yield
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


def find_hidraw_if0(sysfs_root: str = "/sys") -> str:
    """Locate the /dev/hidraw* node for Cloud Nine C989M interface 00."""
    pattern = os.path.join(sysfs_root, "class", "hidraw", "hidraw*", "device", "uevent")
    for uevent in sorted(glob.glob(pattern), key=_hidraw_sort_key):
        try:
            with open(uevent, "r", encoding="utf-8", errors="ignore") as f:
                if VID_PID not in f.read().upper():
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
            if os.path.exists(rdesc_file):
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
    raise RuntimeError("C989M (0c45:8006) interface 00 not found under /dev/hidraw*")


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


def _open_session(fd: int) -> None:
    _set_feature(fd, _pkt(0x04, 0x18))
    r = _get_feature(fd)
    if r[:4] == b"\x04\x18\x00\xff":
        _set_feature(fd, _pkt(0x04, 0x18))
        r = _get_feature(fd)
    if r[:4] != b"\x04\x18\x00\x01":
        raise RuntimeError(f"Session open (04 18) failed: {r[:8].hex()}")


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
            _set_feature(self.fd, _pkt(0x04, read_op, 0, 0, 0, 0, 0, 0, chunks))
            first = _get_feature(self.fd)
            if (
                first[:2] == bytes([0x04, read_op])
                and first[3] == 0xFF
                and all(b == 0 for b in first[4:64])
            ):
                raise RuntimeError(f"Read 04 {read_op:02x} NACK: {first[:8].hex()}")

            data = bytearray(first)
            for _ in range(chunks - 1):
                data.extend(_get_feature(self.fd))

            _set_feature(self.fd, _pkt(0x04, 0x02))
            r = _get_feature(self.fd)
            if r[:4] != b"\x04\x02\x00\x01":
                raise RuntimeError(f"Read verify (04 02) failed: {r[:8].hex()}")
            got = struct.unpack_from("<H", r, 4)[0]
            exp = checksum16(data)
            if got != exp:
                raise RuntimeError(
                    f"Read checksum mismatch on 04 {read_op:02x}: dev=0x{got:04x} local=0x{exp:04x}"
                )
            return data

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

            _set_feature(self.fd, _pkt(0x04, 0x02))
            r = _get_feature(self.fd)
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

    def __init__(self, tables_by_name: dict[str, bytes | bytearray] | None = None) -> None:
        self._tables: dict[int, bytearray] = {}
        self.reads: list[int] = []
        self.writes: list[tuple[int, bytes]] = []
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
