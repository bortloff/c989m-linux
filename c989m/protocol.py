"""Low-level HID Feature Report transport and table definitions for Cloud Nine C989M."""

from __future__ import annotations

import dataclasses
import fcntl
import glob
import os
import pathlib
import struct
import time
from typing import Protocol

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


def find_hidraw_if0() -> str:
    """Locate the /dev/hidraw* node for Cloud Nine C989M interface 00."""
    for uevent in sorted(glob.glob("/sys/class/hidraw/hidraw*/device/uevent")):
        with open(uevent, "r", encoding="utf-8", errors="ignore") as f:
            if VID_PID not in f.read().upper():
                continue
        hidraw_name = uevent.split("/")[4]
        dev_dir = os.path.realpath(os.path.dirname(uevent))
        iface_file = os.path.join(os.path.dirname(dev_dir), "bInterfaceNumber")
        if os.path.exists(iface_file):
            with open(iface_file, "r", encoding="utf-8") as f:
                if f.read().strip() == "00":
                    return f"/dev/{hidraw_name}"
    raise RuntimeError("C989M (0c45:8006) interface 00 not found under /dev/hidraw*")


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
    def open(cls, path: str | None = None) -> "HidrawDevice":
        dev_path = path or find_hidraw_if0()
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
        _open_session(self.fd)
        _set_feature(self.fd, _pkt(0x04, read_op, 0, 0, 0, 0, 0, 0, chunks))
        first = _get_feature(self.fd)
        if first[:2] == bytes([0x04, read_op]) and first[3] == 0xFF:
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
        expected_chunks = TABLE_CHUNKS[write_op]
        if len(payload) != expected_chunks * 64:
            raise ValueError(
                f"Refusing write to 04 {write_op:02x}: expected {expected_chunks * 64}B, got {len(payload)}B"
            )

        exp_sum = checksum16(payload)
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
        data = bytes(payload)
        self._tables[spec.read_op] = bytearray(data)
        self.writes.append((write_op, data))
