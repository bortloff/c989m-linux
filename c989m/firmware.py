"""Pure-stdlib firmware inspector, SR-7..SR-11 gates & SONiX SN32F248B Mask-ROM ISP engine.

Ingests the official Windows updater ``.exe`` (PE32/PE32+ ``.rsrc``
``RT_RCDATA/4011`` PKZIP -> UTF-16LE ``Settings\\UISettings.ini`` ->
``Settings\\FWFiles\\SN32F240B_32.hex``), standalone Intel HEX (``I32HEX``) or a
raw ``65,536 B`` ``.bin`` entirely in memory with zero external processes and
zero temporary files (Python 3.11+ standard library only).

Hardware provenance (*Works On My Machine / YMMV*): the internal NOR flash map
(``0x0000..0xFFFF``, ``1,024 x 64 B`` pages, erased cell value ``0x00``), the OEM
Enter-ISP magic (``AA 42 89 5A FF 71 62 CC``), the ``0x7855`` halfword checksum and
the SN32F248B (Chip ID ``0x00000320``) Mask-ROM ISP sequence were proven on a
single retail Cloud Nine C989M unit (``0c45:8006``, firmware ``v1.82.0.0``, BootROM
``0c45:7040``). Other production batches or the sibling ``0c45:8009`` PID have not
been hardware-tested by the author.
"""

from __future__ import annotations

import argparse
import contextlib
import dataclasses
import datetime
import errno
import fcntl
import hashlib
import io
import json
import math
import os
import pathlib
import signal
import struct
import sys
import threading
import time
import zipfile
import zlib
from typing import Any, Callable, Protocol

from c989m.protocol import (
    C989MDevice,
    DEVICE_INFO_HEADER,
    HIDIOCGFEATURE_65,
    HIDIOCSFEATURE_65,
    MODE_BOOTROM,
    MODE_RUNTIME,
    PID_C989M,
    PID_C989M_ALT,
    PID_SONIX_BOOTROM,
    TABLES,
    VID_SONIX,
    DeviceInfoReport,
    format_bcd,
    hid_lock,
)
from c989m.restore import (
    CANONICAL_TABLES,
    RestoreReport,
    restore_backups,
    validate_backup_source,
    validate_table_payload,
)

# ---------------------------------------------------------------------------
# Constants (single-unit provenance: 0c45:8006 v1.82.0.0 / 0c45:7040 BootROM)
# ---------------------------------------------------------------------------

FIRMWARE_IMAGE_SIZE = 65_536  # 64 KiB internal NOR = 1,024 x 64 B pages
FIRMWARE_PAGE_SIZE = 64
FIRMWARE_TOTAL_PAGES = FIRMWARE_IMAGE_SIZE // FIRMWARE_PAGE_SIZE
MAX_ZIP_ENTRY_BYTES = 4 * 1024 * 1024
CHIP_NAME = "SN32F248B"

OEM_ENTER_ISP_MAGIC = bytes([0xAA, 0x42, 0x89, 0x5A, 0xFF, 0x71, 0x62, 0xCC])  # @0x149C in v1.82
SONIX_CS1_FOOTER_LE = b"\x55\x55\xaa\xaa"  # CodeSecurity=1 word 0xAAAA5555 @ 0xFFFC..0xFFFF
TAIL_MAGIC = b"\xaa\x55"
FACTORY_TABLE_TAIL_OFFSETS: tuple[int, ...] = (
    0x90BE,  # settings_0x16 tail
    0x933E,  # top_0x10 tail
    0x978E,  # lighting_0x12 active record tail (unbooted factory v1.82 HEX uses 0x97BE region tail)
    0xA3FE,  # hardware macros 0x14 tail
    0xA43E,  # wheel_0x24 tail
    0xA6BE,  # fn_0x26 tail (immediately below upper M0 code at 0xA6C0)
)
FACTORY_LIGHTING_REGION_TAIL_OFFSET = 0x97BE  # end of 0x9340..0x97BF in factory v1.82 HEX
# Factory runtime table locations inside the 64 KiB image (v1.82 flash map).
FACTORY_TABLE_OFFSETS: dict[str, int] = {
    "settings": 0x9080,
    "top": 0x90C0,
    "lighting": 0x9340,
    "wheel": 0xA400,
    "fn": 0xA440,
}
DEVICE_INFO_OFFSET = 0x9000

ISP_BOOTROM_ACK = 0xFAFAFAFA
ISP_CHIP_ID_SN32F248B = 0x00000320
ISP_SECURITY_LOCKED_MP = 0xAA55
ISP_SECURITY_CS1_CMD = 0x5A5A
ISP_FLASH_PAGE_COUNT = 0x0400
ISP_CMD_HEADER = b"\xaa\x55\x00"
ISP_ENTER_DELAY_S = 0.025  # bx 0x1FFF0301 in-place Mask-ROM transition (10..50 ms)
ISP_HANDSHAKE_DELAY_S = 0.010
ISP_CODE_OPT_PRE_DELAY_S = 0.020
ISP_ERASE_DELAY_S = 0.010
ISP_ERASE_TIMEOUT_S = 5.0
ISP_PAGE_PACING_S = 0.008  # >= 8 ms post-write pacing per 64 B page
ISP_REPLY_TIMEOUT_S = 1.0
REBOOT_SETTLE_S = 0.5
REENUM_TIMEOUT_S = 10.0
REENUM_POLL_S = 0.25
BOOTROM_REOPEN_TIMEOUT_S = 3.0

RT_RCDATA = 10
RES_ID_PACKAGE_ZIP = 4011  # 0x0FAB: embedded PKZIP archive
RES_ID_ENCRYPTION_FLAG = 4012  # 0x0FAC: m_bEnableEncryption (must be 0x00)
UISETTINGS_MEMBER = "Settings\\UISettings.ini"
DEFAULT_FW_MEMBER = "Settings\\FWFiles\\SN32F240B_32.hex"
EXPECTED_CHECK_DEVICE_CMD = "AA42895AFF7162CC"

FORMAT_PE32_EXE = "pe32_exe"
FORMAT_INTEL_HEX = "intel_hex"
FORMAT_RAW_BIN = "raw_bin"

# Verified v1.82 vectors (0x00 gap fill).
V182_HALFWORD_CHECKSUM16 = 0x7855
V182_SHA256 = "f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d"

PHASE_BACKING_UP = "backing_up_tables"
PHASE_ENTERING_ISP = "entering_isp"
PHASE_HANDSHAKE_ERASE = "handshaking_and_erasing"
PHASE_PROGRAMMING = "programming"
PHASE_VERIFYING = "verifying_checksum"
PHASE_REBOOT_RESTORE = "rebooting_and_restoring"
FIRMWARE_PHASES: tuple[tuple[str, str], ...] = (
    (PHASE_BACKING_UP, "Back up 5 runtime tables to disk (fsync)"),
    (PHASE_ENTERING_ISP, "Enter SONiX Mask-ROM ISP mode"),
    (PHASE_HANDSHAKE_ERASE, "Verify SN32F248B (0x0320) & erase 64 KiB NOR flash"),
    (PHASE_PROGRAMMING, "Stream 1,024 x 64 B firmware pages"),
    (PHASE_VERIFYING, "Verify Mask-ROM 16-bit halfword checksum"),
    (PHASE_REBOOT_RESTORE, "Reboot 0c45:8006, verify version & restore 5 tables"),
)

ProgressFn = Callable[[str, int, int], None]
SleepFn = Callable[[float], None]

# ---------------------------------------------------------------------------
# Errors
# ---------------------------------------------------------------------------


class FirmwareError(RuntimeError):
    """Base class for firmware ingestion, validation and ISP errors."""


class UnsupportedFormatError(FirmwareError):
    pass


class EncryptedContainerError(FirmwareError):
    pass


class PeParseError(FirmwareError):
    pass


class ZipExtractError(FirmwareError):
    pass


class IntelHexError(FirmwareError):
    pass


class HexAddressOverflowError(IntelHexError):
    pass


class ValidationFailedError(FirmwareError):
    def __init__(self, errors: list[str]) -> None:
        super().__init__("Firmware image failed SR-7 validation: " + "; ".join(errors))
        self.errors = list(errors)


class IspTransferError(FirmwareError):
    """Low-level ISP transport failure before mass-erase (flash untouched)."""


class IspHandshakeError(FirmwareError):
    pass


class ChipIdMismatchError(IspHandshakeError):
    def __init__(self, actual: int) -> None:
        super().__init__(
            f"ISP Chip ID mismatch: expected 0x{ISP_CHIP_ID_SN32F248B:08X} (SN32F248B), "
            f"got 0x{actual:08X} — aborted before erase"
        )
        self.actual = actual


class SecurityLockedError(IspHandshakeError):
    def __init__(self, security: int) -> None:
        super().__init__(
            f"MCU reported locked MP security halfword 0x{security:04X} — aborted before erase"
        )
        self.security = security


class HeldInBootRomError(FirmwareError):
    """Post-``0x05`` failure: ``0x07`` reboot withheld so the MCU stays in Mask-ROM ISP (SR-10)."""

    def __init__(
        self,
        detail: str,
        *,
        expected_checksum: int,
        actual_checksum: int | None = None,
        backup_dir: pathlib.Path | None = None,
    ) -> None:
        actual = "none" if actual_checksum is None else f"0x{actual_checksum:04X}"
        super().__init__(
            f"Held in Mask-ROM ISP mode (0x07 reboot withheld): {detail} "
            f"(expected checksum 0x{expected_checksum:04X}, got {actual})"
        )
        self.detail = detail
        self.expected_checksum = expected_checksum
        self.actual_checksum = actual_checksum
        self.backup_dir = backup_dir


class IspEraseError(HeldInBootRomError):
    """ISP ``0x05`` unlock/mass-erase NACK (flash state unknown; ``0x07`` withheld)."""


class ReenumerationTimeoutError(FirmwareError):
    pass


# ---------------------------------------------------------------------------
# Checksums & hashing
# ---------------------------------------------------------------------------


def halfword_checksum16(image: bytes | bytearray) -> int:
    """SONiX Mask-ROM 16-bit little-endian HALFWORD wrapping sum (``0x7855`` on v1.82).

    NOT the 8-bit byte sum used by runtime ``04 02``.
    """
    data = bytes(image)
    if len(data) % 2:
        data += b"\x00"
    total = sum(struct.unpack(f"<{len(data) // 2}H", data))
    return total & 0xFFFF


def sha256_hex(data: bytes | bytearray) -> str:
    return hashlib.sha256(bytes(data)).hexdigest()


# ---------------------------------------------------------------------------
# PE32 / PE32+ .rsrc extraction (bounds-checked, stdlib struct only)
# ---------------------------------------------------------------------------


def _u16(raw: bytes, off: int, what: str) -> int:
    if off < 0 or off + 2 > len(raw):
        raise PeParseError(f"truncated PE32 file reading {what} at 0x{off:X}")
    return struct.unpack_from("<H", raw, off)[0]


def _u32(raw: bytes, off: int, what: str) -> int:
    if off < 0 or off + 4 > len(raw):
        raise PeParseError(f"truncated PE32 file reading {what} at 0x{off:X}")
    return struct.unpack_from("<I", raw, off)[0]


@dataclasses.dataclass(frozen=True)
class _Section:
    name: str
    virtual_size: int
    virtual_address: int
    raw_size: int
    raw_ptr: int


class _PeImage:
    def __init__(self, raw: bytes) -> None:
        self.raw = raw
        if raw[:2] != b"MZ":
            raise PeParseError("missing MZ DOS header")
        e_lfanew = _u32(raw, 0x3C, "e_lfanew")
        if raw[e_lfanew : e_lfanew + 4] != b"PE\x00\x00":
            raise PeParseError(f"missing PE\\0\\0 signature at e_lfanew=0x{e_lfanew:X}")
        coff = e_lfanew + 4
        num_sections = _u16(raw, coff + 2, "NumberOfSections")
        opt_size = _u16(raw, coff + 16, "SizeOfOptionalHeader")
        opt = coff + 20
        magic = _u16(raw, opt, "OptionalHeader.Magic")
        if magic == 0x010B:
            num_rva_off, dd_off = opt + 92, opt + 96
        elif magic == 0x020B:
            num_rva_off, dd_off = opt + 108, opt + 112
        else:
            raise PeParseError(f"unsupported Optional Header magic 0x{magic:04X}")
        num_rva = _u32(raw, num_rva_off, "NumberOfRvaAndSizes")
        if num_rva < 3 or dd_off + 3 * 8 > opt + opt_size:
            raise PeParseError("PE32 Optional Header has no resource DataDirectory[2]")
        self.rsrc_rva = _u32(raw, dd_off + 16, "DataDirectory[2].VirtualAddress")
        self.rsrc_size = _u32(raw, dd_off + 20, "DataDirectory[2].Size")
        if self.rsrc_rva == 0 or self.rsrc_size == 0:
            raise PeParseError("PE32 file has no .rsrc resource directory")
        if num_sections == 0 or num_sections > 96:
            raise PeParseError(f"implausible PE32 section count {num_sections}")
        sec_off = opt + opt_size
        self.sections: list[_Section] = []
        for i in range(num_sections):
            base = sec_off + i * 40
            if base + 40 > len(raw):
                raise PeParseError("truncated PE32 section table")
            name = raw[base : base + 8].rstrip(b"\x00").decode("ascii", "replace")
            vsize, vaddr, rsize, rptr = struct.unpack_from("<IIII", raw, base + 8)
            self.sections.append(_Section(name, vsize, vaddr, rsize, rptr))
        self.rsrc_off = self.rva_to_offset(self.rsrc_rva, min(16, self.rsrc_size))

    def rva_to_offset(self, rva: int, size: int) -> int:
        for sec in self.sections:
            span = max(sec.virtual_size, sec.raw_size)
            if sec.virtual_address <= rva and rva + size <= sec.virtual_address + span:
                delta = rva - sec.virtual_address
                if delta + size > sec.raw_size:
                    raise PeParseError(
                        f"RVA 0x{rva:X}+{size} lies outside raw data of section {sec.name!r}"
                    )
                off = sec.raw_ptr + delta
                if off + size > len(self.raw):
                    raise PeParseError(f"RVA 0x{rva:X}+{size} maps beyond end of file")
                return off
        raise PeParseError(f"RVA 0x{rva:X} not mapped by any PE32 section")

    def _dir_entries(self, rel: int) -> list[tuple[int, bool, int]]:
        if rel + 16 > self.rsrc_size:
            raise PeParseError(f".rsrc directory at +0x{rel:X} out of bounds")
        off = self.rsrc_off + rel
        named = _u16(self.raw, off + 12, "NumberOfNamedEntries")
        ids = _u16(self.raw, off + 14, "NumberOfIdEntries")
        count = named + ids
        if rel + 16 + count * 8 > self.rsrc_size:
            raise PeParseError(f".rsrc directory at +0x{rel:X} has out-of-bounds entries")
        entries: list[tuple[int, bool, int]] = []
        for i in range(count):
            name, target = struct.unpack_from("<II", self.raw, off + 16 + i * 8)
            if name & 0x80000000:
                continue  # named entry (string) — not used by RT_RCDATA/4011/4012
            is_dir = bool(target & 0x80000000)
            entries.append((name & 0xFFFF, is_dir, target & 0x7FFFFFFF))
        return entries

    def rcdata(self, res_id: int) -> bytes:
        types = {i: (d, t) for i, d, t in self._dir_entries(0)}
        if RT_RCDATA not in types or not types[RT_RCDATA][0]:
            raise PeParseError("PE32 .rsrc has no RT_RCDATA directory")
        names = {i: (d, t) for i, d, t in self._dir_entries(types[RT_RCDATA][1])}
        if res_id not in names or not names[res_id][0]:
            raise PeParseError(f"PE32 .rsrc missing RT_RCDATA/{res_id}")
        langs = self._dir_entries(names[res_id][1])
        if not langs or langs[0][1]:
            raise PeParseError(f"PE32 .rsrc RT_RCDATA/{res_id} has no language data entry")
        entry_rel = langs[0][2]
        if entry_rel + 16 > self.rsrc_size:
            raise PeParseError(f"RT_RCDATA/{res_id} data entry out of bounds")
        data_rva, data_size = struct.unpack_from("<II", self.raw, self.rsrc_off + entry_rel)
        if data_size > len(self.raw):
            raise PeParseError(f"RT_RCDATA/{res_id} size {data_size} exceeds file size")
        off = self.rva_to_offset(data_rva, data_size)
        return self.raw[off : off + data_size]


def extract_pe_rcdata(raw: bytes, res_id: int) -> bytes:
    """Return raw bytes of ``RT_RCDATA/<res_id>`` (first language) from a PE32/PE32+ file."""
    return _PeImage(bytes(raw)).rcdata(res_id)


# ---------------------------------------------------------------------------
# PKZIP + UISettings.ini
# ---------------------------------------------------------------------------


def _norm_member(name: str) -> str:
    return name.replace("\\", "/").strip("/").lower()


def _read_zip_member(zf: zipfile.ZipFile, info: zipfile.ZipInfo) -> bytes:
    if info.flag_bits & 0x1:
        raise ZipExtractError(f"encrypted ZIP entry '{info.filename}' is not supported")
    if info.file_size > MAX_ZIP_ENTRY_BYTES:
        raise ZipExtractError(
            f"Firmware ZIP entry '{info.filename}' exceeds {MAX_ZIP_ENTRY_BYTES}-byte safety cap"
        )
    try:
        with zf.open(info) as fh:
            data = fh.read(MAX_ZIP_ENTRY_BYTES + 1)  # CRC-32 verified by zipfile at EOF
    except (zipfile.BadZipFile, zlib.error, EOFError, NotImplementedError, RuntimeError) as exc:
        raise ZipExtractError(f"ZIP entry '{info.filename}' failed to extract: {exc}") from exc
    if len(data) > MAX_ZIP_ENTRY_BYTES:
        raise ZipExtractError(
            f"Firmware ZIP entry '{info.filename}' exceeds {MAX_ZIP_ENTRY_BYTES}-byte safety cap"
        )
    if zlib.crc32(data) & 0xFFFFFFFF != info.CRC:
        raise ZipExtractError(f"ZIP entry '{info.filename}' CRC-32 mismatch")
    return data


def decode_ini_text(raw: bytes) -> str:
    """Decode UISettings.ini (UTF-16LE with FF FE BOM, fallback UTF-8)."""
    if raw.startswith(b"\xff\xfe"):
        return raw[2:].decode("utf-16-le", "replace")
    if raw.startswith(b"\xfe\xff"):
        return raw[2:].decode("utf-16-be", "replace")
    if raw.startswith(b"\xef\xbb\xbf"):
        return raw[3:].decode("utf-8", "replace")
    if len(raw) >= 4 and raw[1] == 0 and raw[3] == 0:
        return raw.decode("utf-16-le", "replace")
    return raw.decode("utf-8", "replace")


def parse_ini(text: str) -> dict[str, dict[str, str]]:
    """Tolerant INI parser: ``{section_lower: {key_lower: value}}`` (first value wins)."""
    out: dict[str, dict[str, str]] = {"": {}}
    section = ""
    for line in text.splitlines():
        line = line.strip()
        if not line or line[0] in ";#":
            continue
        if line.startswith("[") and "]" in line:
            section = line[1 : line.index("]")].strip().lower()
            out.setdefault(section, {})
            continue
        if "=" in line:
            key, value = line.split("=", 1)
            out.setdefault(section, {}).setdefault(key.strip().lower(), value.strip())
    return out


def _ini_lookup(ini: dict[str, dict[str, str]], key: str, prefer: str | None = None) -> str | None:
    k = key.lower()
    if prefer is not None and k in ini.get(prefer.lower(), {}):
        return ini[prefer.lower()][k]
    for values in ini.values():
        if k in values:
            return values[k]
    return None


@dataclasses.dataclass
class ParsedFirmware:
    container_format: str
    image: bytes
    source_member: str | None = None
    start_linear_address: int | None = None
    ui_chip_name: str | None = None
    check_device_cmd: str | None = None
    warnings: list[str] = dataclasses.field(default_factory=list)


def extract_firmware_from_zip(zip_bytes: bytes) -> ParsedFirmware:
    """Extract and decode the I32HEX firmware member referenced by UISettings.ini."""
    if not zip_bytes.startswith(b"PK\x03\x04"):
        raise ZipExtractError("RT_RCDATA/4011 is not a PKZIP archive (missing PK\\x03\\x04)")
    try:
        zf = zipfile.ZipFile(io.BytesIO(zip_bytes))
    except (zipfile.BadZipFile, zlib.error, EOFError, ValueError) as exc:
        raise ZipExtractError(f"invalid PKZIP archive: {exc}") from exc
    with zf:
        members = {_norm_member(i.filename): i for i in zf.infolist() if not i.is_dir()}
        warnings: list[str] = []
        ui_chip: str | None = None
        check_cmd: str | None = None
        fw_name = DEFAULT_FW_MEMBER
        ini_info = members.get(_norm_member(UISETTINGS_MEMBER))
        if ini_info is not None:
            ini = parse_ini(decode_ini_text(_read_zip_member(zf, ini_info)))
            ui_chip = _ini_lookup(ini, "ChipName")
            check_cmd = _ini_lookup(ini, "CheckDeviceCmd")
            fw_name = _ini_lookup(ini, "FWName", prefer="SpecialPID") or DEFAULT_FW_MEMBER
        else:
            warnings.append(f"{UISETTINGS_MEMBER} not found in package; using {DEFAULT_FW_MEMBER}")
        if check_cmd is not None:
            norm_cmd = "".join(check_cmd.split()).upper().replace("0X", "")
            if norm_cmd != EXPECTED_CHECK_DEVICE_CMD:
                warnings.append(
                    f"UISettings CheckDeviceCmd {check_cmd!r} != expected {EXPECTED_CHECK_DEVICE_CMD}"
                )

        target = _norm_member(fw_name)
        info = members.get(target) or members.get(f"settings/fwfiles/{target.rsplit('/', 1)[-1]}")
        if info is None:
            base = target.rsplit("/", 1)[-1]
            candidates = [i for n, i in members.items() if n.rsplit("/", 1)[-1] == base]
            if len(candidates) != 1:
                raise ZipExtractError(f"firmware member '{fw_name}' not found in package")
            info = candidates[0]
        payload = _read_zip_member(zf, info)

    if payload.lstrip(b"\xef\xbb\xbf \t\r\n").startswith(b":"):
        image, sla = decode_i32hex_64k(payload)
    elif len(payload) == FIRMWARE_IMAGE_SIZE:
        image, sla = bytes(payload), None
    else:
        raise UnsupportedFormatError(f"package member '{info.filename}' is neither I32HEX nor 64 KiB .bin")
    return ParsedFirmware(
        container_format=FORMAT_PE32_EXE,
        image=image,
        source_member=info.filename.replace("/", "\\"),
        start_linear_address=sla,
        ui_chip_name=ui_chip,
        check_device_cmd=check_cmd,
        warnings=warnings,
    )


# ---------------------------------------------------------------------------
# I32HEX decoder (0x00 gap fill — NEVER 0xFF)
# ---------------------------------------------------------------------------


def decode_i32hex_64k(text: str | bytes | bytearray) -> tuple[bytes, int | None]:
    """Decode Intel HEX onto a **0x00-prefilled** 64 KiB buffer.

    Erased SN32F248B NOR cells read ``0x00`` and the vendor updater memsets
    ``0x00`` across ``0x0000..0xFFFF``; a ``0xFF`` fill yields checksum ``0x6B87``
    instead of the verified ``0x7855`` on v1.82.
    Returns ``(image, start_linear_address)``.
    """
    if isinstance(text, (bytes, bytearray)):
        try:
            text = bytes(text).decode("ascii")
        except UnicodeDecodeError as exc:
            raise IntelHexError(f"non-ASCII byte in Intel HEX at offset {exc.start}") from exc
    text = text.lstrip("\ufeff")
    buf = bytearray(FIRMWARE_IMAGE_SIZE)  # 0x00 fill (SN32F248B erased NOR state)
    upper = 0
    seen_eof = False
    data_records = 0
    start_linear: int | None = None
    for lineno, line in enumerate(text.splitlines(), start=1):
        line = line.strip()
        if not line:
            continue
        if seen_eof:
            raise IntelHexError(f"line {lineno}: record after End-Of-File (0x01)")
        if not line.startswith(":"):
            raise IntelHexError(f"line {lineno}: missing ':' record start")
        body = line[1:]
        if len(body) % 2:
            raise IntelHexError(f"line {lineno}: odd number of hex digits")
        try:
            rec = bytes.fromhex(body)
        except ValueError as exc:
            raise IntelHexError(f"line {lineno}: invalid hex digits") from exc
        if len(rec) < 5:
            raise IntelHexError(f"line {lineno}: record too short")
        count = rec[0]
        if len(rec) != count + 5:
            raise IntelHexError(
                f"line {lineno}: byte count {count} does not match record length {len(rec) - 5}"
            )
        if sum(rec) & 0xFF:
            raise IntelHexError(f"line {lineno}: line checksum mismatch")
        addr = (rec[1] << 8) | rec[2]
        rtype = rec[3]
        data = rec[4 : 4 + count]
        if rtype == 0x00:
            abs_addr = (upper << 16) + addr
            if abs_addr + count > FIRMWARE_IMAGE_SIZE:
                raise HexAddressOverflowError(
                    f"Intel HEX record at 0x{abs_addr:04X} ({count} B) exceeds 64 KiB flash boundary"
                )
            buf[abs_addr : abs_addr + count] = data
            data_records += 1
        elif rtype == 0x01:
            if count != 0:
                raise IntelHexError(f"line {lineno}: End-Of-File record with data")
            seen_eof = True
        elif rtype == 0x04:
            if count != 2:
                raise IntelHexError(f"line {lineno}: Extended Linear Address must carry 2 bytes")
            upper = (data[0] << 8) | data[1]
        elif rtype == 0x05:
            if count != 4:
                raise IntelHexError(f"line {lineno}: Start Linear Address must carry 4 bytes")
            start_linear = struct.unpack(">I", data)[0]
        elif rtype in (0x02, 0x03):
            raise IntelHexError(
                f"line {lineno}: legacy segment record type 0x{rtype:02X} is not supported"
            )
        else:
            raise IntelHexError(f"line {lineno}: unknown record type 0x{rtype:02X}")
    if not seen_eof:
        raise IntelHexError("missing End-Of-File (0x01) record")
    if data_records == 0:
        raise IntelHexError("Intel HEX file contains no data records")
    return bytes(buf), start_linear


# ---------------------------------------------------------------------------
# Container auto-detection
# ---------------------------------------------------------------------------


def parse_firmware_bytes(raw: bytes | bytearray) -> ParsedFirmware:
    """Auto-detect ``.exe`` (MZ) / ``.hex`` (':') / raw 64 KiB ``.bin`` and decode in memory."""
    data = bytes(raw)
    if data[:2] == b"MZ":
        pe = _PeImage(data)
        flag = pe.rcdata(RES_ID_ENCRYPTION_FLAG)
        if not flag or flag[0] != 0x00:
            raise EncryptedContainerError(
                "Encrypted PE32 firmware container (RT_RCDATA/4012 != 0x00) is not supported"
            )
        return extract_firmware_from_zip(pe.rcdata(RES_ID_PACKAGE_ZIP))
    if len(data) == FIRMWARE_IMAGE_SIZE and data[:1] != b":":
        return ParsedFirmware(container_format=FORMAT_RAW_BIN, image=data)
    if data.lstrip(b"\xef\xbb\xbf \t\r\n").startswith(b":"):
        image, sla = decode_i32hex_64k(data)
        return ParsedFirmware(container_format=FORMAT_INTEL_HEX, image=image, start_linear_address=sla)
    raise UnsupportedFormatError(
        f"Unsupported firmware container format: expected .exe (MZ), Intel HEX (':') or "
        f"exact {FIRMWARE_IMAGE_SIZE}-byte .bin, got {len(data)} bytes"
    )


# ---------------------------------------------------------------------------
# SR-7 structural & authenticity validator
# ---------------------------------------------------------------------------


@dataclasses.dataclass
class FirmwareInspection:
    valid: bool
    container_format: str
    source_member: str | None
    chip_name: str
    image_size: int
    usb_vid: int | None
    usb_pid: int | None
    bcd_version: int | None
    sha256: str
    halfword_checksum16: int
    initial_sp: int
    reset_handler: int
    start_linear_address: int | None
    vectors_ok: bool
    descriptor_ok: bool
    enter_isp_magic_ok: bool
    factory_tails_ok: bool
    cs1_footer_ok: bool
    errors: list[str]
    warnings: list[str]

    @property
    def bcd_version_str(self) -> str | None:
        return None if self.bcd_version is None else format_bcd(self.bcd_version)

    def to_json_dict(self) -> dict[str, Any]:
        """JSON fields matching ``c989m_core::firmware::FirmwareInspection`` (+ ``bcd_version_str``)."""
        return {
            "valid": self.valid,
            "container_format": self.container_format,
            "source_member": self.source_member,
            "chip_name": self.chip_name,
            "image_size": self.image_size,
            "usb_vid": self.usb_vid,
            "usb_pid": self.usb_pid,
            "bcd_version": self.bcd_version,
            "bcd_version_str": self.bcd_version_str,
            "sha256": self.sha256,
            "halfword_checksum16": self.halfword_checksum16,
            "initial_sp": self.initial_sp,
            "reset_handler": self.reset_handler,
            "start_linear_address": self.start_linear_address,
            "vectors_ok": self.vectors_ok,
            "descriptor_ok": self.descriptor_ok,
            "enter_isp_magic_ok": self.enter_isp_magic_ok,
            "factory_tails_ok": self.factory_tails_ok,
            "cs1_footer_ok": self.cs1_footer_ok,
            "errors": list(self.errors),
            "warnings": list(self.warnings),
        }


def scan_c989m_usb_descriptor(image: bytes) -> tuple[int, int, int] | None:
    """Find an 18-byte USB Device Descriptor for 0c45:8006 / 0c45:8009 -> ``(vid, pid, bcd)``."""
    prefix = bytes([0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40]) + struct.pack("<H", VID_SONIX)
    start = 0
    while True:
        idx = image.find(prefix, start)
        if idx < 0 or idx + 18 > len(image):
            return None
        pid, bcd = struct.unpack_from("<HH", image, idx + 10)
        if pid in (PID_C989M, PID_C989M_ALT):
            return VID_SONIX, pid, bcd
        start = idx + 1


def validate_firmware_image(
    image: bytes | bytearray,
    allow_custom_firmware: bool = False,
    *,
    container_format: str = FORMAT_RAW_BIN,
    source_member: str | None = None,
    start_linear_address: int | None = None,
) -> FirmwareInspection:
    """Run all 6 SR-7 structural & authenticity checks against a decoded image."""
    img = bytes(image)
    errors: list[str] = []
    warnings: list[str] = []

    if len(img) != FIRMWARE_IMAGE_SIZE:
        errors.append(
            f"SR-7.1: expected exact {FIRMWARE_IMAGE_SIZE}-byte (64 KiB) image, got {len(img)} bytes"
        )

    initial_sp = struct.unpack_from("<I", img, 0)[0] if len(img) >= 4 else 0
    reset_handler = struct.unpack_from("<I", img, 4)[0] if len(img) >= 8 else 0
    sp_ok = (initial_sp & 0b11) == 0 and 0x2000_0100 <= initial_sp <= 0x2000_2000
    reset_ok = (reset_handler & 1) == 1 and 0x0000_00C1 <= reset_handler <= 0x0000_FFFB
    vectors_ok = sp_ok and reset_ok
    if not vectors_ok:
        errors.append(
            f"SR-7.2: invalid ARMv6-M vector table (Initial_SP=0x{initial_sp:08X}, "
            f"Reset_Handler=0x{reset_handler:08X})"
        )

    desc = scan_c989m_usb_descriptor(img)
    descriptor_ok = desc is not None
    if desc is None:
        errors.append("SR-7.3: missing Cloud Nine C989M (0c45:8006 / 0c45:8009) USB Device Descriptor")
    elif len(img) >= DEVICE_INFO_OFFSET + 10 and img[DEVICE_INFO_OFFSET : DEVICE_INFO_OFFSET + 4] == DEVICE_INFO_HEADER:
        b_vid, b_pid, b_bcd = struct.unpack_from("<HHH", img, DEVICE_INFO_OFFSET + 4)
        if b_vid != VID_SONIX or b_pid not in (PID_C989M, PID_C989M_ALT) or b_bcd != desc[2]:
            descriptor_ok = False
            errors.append(
                f"SR-7.3: 0x9000 Device Info ({b_vid:04x}:{b_pid:04x} BCD 0x{b_bcd:04X}) "
                f"disagrees with USB descriptor BCD 0x{desc[2]:04X}"
            )

    enter_isp_magic_ok = OEM_ENTER_ISP_MAGIC in img
    if not enter_isp_magic_ok:
        errors.append(
            "SR-7.4: missing C989 OEM Enter-ISP magic (AA 42 89 5A FF 71 62 CC) in firmware code"
        )

    def _has_factory_tail(off: int) -> bool:
        if img[off : off + 2] == TAIL_MAGIC:
            return True
        if off == 0x978E and img[FACTORY_LIGHTING_REGION_TAIL_OFFSET : FACTORY_LIGHTING_REGION_TAIL_OFFSET + 2] == TAIL_MAGIC:
            return True
        return False

    factory_tails_ok = len(img) == FIRMWARE_IMAGE_SIZE and all(
        _has_factory_tail(off) for off in FACTORY_TABLE_TAIL_OFFSETS
    )
    if not factory_tails_ok:
        if allow_custom_firmware:
            warnings.append(
                "SR-7.5: factory 0xAA 0x55 config table tails missing (allowed via allow_custom_firmware)"
            )
        else:
            errors.append(
                "SR-7.5: missing factory 0xAA 0x55 tail markers across 0x9080..0xA6BF config tables"
            )

    cs1_footer_ok = len(img) == FIRMWARE_IMAGE_SIZE and img[0xFFFC:0x10000] == SONIX_CS1_FOOTER_LE
    if not cs1_footer_ok:
        errors.append("SR-7.6: missing SONiX CS1 Code Security footer (55 55 AA AA) at 0xFFFC..0xFFFF")

    return FirmwareInspection(
        valid=not errors,
        container_format=container_format,
        source_member=source_member,
        chip_name=CHIP_NAME,
        image_size=len(img),
        usb_vid=desc[0] if desc else None,
        usb_pid=desc[1] if desc else None,
        bcd_version=desc[2] if desc else None,
        sha256=sha256_hex(img),
        halfword_checksum16=halfword_checksum16(img) if len(img) == FIRMWARE_IMAGE_SIZE else 0,
        initial_sp=initial_sp,
        reset_handler=reset_handler,
        start_linear_address=start_linear_address,
        vectors_ok=vectors_ok,
        descriptor_ok=descriptor_ok,
        enter_isp_magic_ok=enter_isp_magic_ok,
        factory_tails_ok=factory_tails_ok,
        cs1_footer_ok=cs1_footer_ok,
        errors=errors,
        warnings=warnings,
    )


def inspect_firmware_bytes(
    raw: bytes | bytearray, allow_custom_firmware: bool = False
) -> tuple[FirmwareInspection, bytes | None]:
    """Inspect ``.exe`` / ``.hex`` / ``.bin`` bytes fully offline; image returned iff valid."""
    parsed = parse_firmware_bytes(raw)
    insp = validate_firmware_image(
        parsed.image,
        allow_custom_firmware,
        container_format=parsed.container_format,
        source_member=parsed.source_member,
        start_linear_address=parsed.start_linear_address,
    )
    insp.warnings = list(parsed.warnings) + insp.warnings
    return insp, (parsed.image if insp.valid else None)


def inspect_firmware_file(
    path: str | os.PathLike[str], allow_custom_firmware: bool = False
) -> tuple[FirmwareInspection, bytes | None]:
    p = pathlib.Path(path).expanduser()
    size = p.stat().st_size
    if size > 64 * 1024 * 1024:
        raise UnsupportedFormatError(f"firmware file {p} is implausibly large ({size} bytes)")
    return inspect_firmware_bytes(p.read_bytes(), allow_custom_firmware)


# ---------------------------------------------------------------------------
# Durable fsync 5-table backup writer (SR-9)
# ---------------------------------------------------------------------------


def default_fw_backup_root() -> pathlib.Path:
    state = os.environ.get("XDG_STATE_HOME", "")
    base = (
        pathlib.Path(state)
        if (state and os.path.isabs(state))
        else pathlib.Path.home() / ".local" / "state"
    )
    return base / "c989m" / "fw-backups"


def _fsync_dir(path: pathlib.Path) -> None:
    fd = os.open(str(path), os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _durable_write(target: pathlib.Path, data: bytes) -> None:
    tmp = target.with_name(f".{target.name}.{os.getpid()}.tmp")
    fd = os.open(str(tmp), os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
    try:
        try:
            view = memoryview(data)
            while view:
                written = os.write(fd, view)
                view = view[written:]
            os.fsync(fd)
        finally:
            os.close(fd)
        os.replace(tmp, target)
    except BaseException:
        with contextlib.suppress(OSError):
            os.unlink(tmp)
        raise


def write_fw_backup(
    tables: dict[str, bytes | bytearray],
    root: str | os.PathLike[str] | None = None,
    *,
    now: datetime.datetime | None = None,
) -> pathlib.Path:
    """Validate (SR-3) and durably persist all 5 runtime tables before ISP entry (SR-9).

    Writes ``<root>/<YYYYMMDD-HHMMSS>/<table>.bin`` via sibling temp file + ``fsync``
    + atomic ``os.replace``, then ``fsync``s the snapshot and root directories.
    """
    missing = [name for name in CANONICAL_TABLES if name not in tables]
    if missing:
        raise ValueError(f"Refusing firmware backup: missing table(s) {', '.join(missing)}")
    for name in CANONICAL_TABLES:
        res = validate_table_payload(name, tables[name])
        if not res.valid:
            raise ValueError(
                f"Refusing firmware backup: table '{name}' failed validation: {'; '.join(res.errors)}"
            )
    base = pathlib.Path(root).expanduser() if root is not None else default_fw_backup_root()
    base.mkdir(parents=True, exist_ok=True, mode=0o700)
    stamp = (now or datetime.datetime.now()).strftime("%Y%m%d-%H%M%S")
    target = base / stamp
    suffix = 1
    while True:
        try:
            target.mkdir(mode=0o700)
            break
        except FileExistsError:
            target = base / f"{stamp}-{suffix}"
            suffix += 1
    for name in CANONICAL_TABLES:
        _durable_write(target / TABLES[name].filename, bytes(tables[name]))
    _fsync_dir(target)
    _fsync_dir(base)
    return target


def latest_fw_backup(root: str | os.PathLike[str] | None = None) -> pathlib.Path | None:
    """Return the newest complete ``fw-backups/<timestamp>/`` snapshot, or None."""
    base = pathlib.Path(root).expanduser() if root is not None else default_fw_backup_root()
    if not base.is_dir():
        return None
    snaps = sorted(
        (p for p in base.iterdir() if p.is_dir() and all((p / TABLES[n].filename).is_file() for n in CANONICAL_TABLES)),
        key=lambda p: p.name,
    )
    return snaps[-1] if snaps else None


# ---------------------------------------------------------------------------
# Signal deferral across erase-to-verify
# ---------------------------------------------------------------------------


class DeferSignals:
    """Defer delivery of ``signals`` (default SIGINT/SIGTERM) until the block exits."""

    def __init__(self, *signums: int) -> None:
        self.signums = signums or (signal.SIGINT, signal.SIGTERM)
        self.pending: list[int] = []
        self._previous: dict[int, Any] = {}
        self._active = False

    def _handler(self, signum: int, _frame: Any) -> None:
        self.pending.append(signum)

    def __enter__(self) -> "DeferSignals":
        if threading.current_thread() is threading.main_thread():
            self._active = True
            for sig in self.signums:
                self._previous[sig] = signal.signal(sig, self._handler)
        return self

    def __exit__(self, exc_type: Any, _exc: Any, _tb: Any) -> None:
        if not self._active:
            return
        for sig, prev in self._previous.items():
            signal.signal(sig, prev)
        self._active = False
        if self.pending and exc_type is None:
            signal.raise_signal(self.pending[0])


# ---------------------------------------------------------------------------
# ISP transports
# ---------------------------------------------------------------------------


class IspTransport(Protocol):
    initial_mode: str

    def send_isp_feature(self, data64: bytes, post_delay: float) -> None: ...
    def get_isp_feature(self, timeout: float) -> bytes: ...
    def reopen_bootrom_if_needed(self) -> None: ...
    def close(self) -> None: ...


def _isp_cmd(opcode: int, *payload: int) -> bytes:
    return (bytes([opcode]) + ISP_CMD_HEADER + bytes(payload)).ljust(FIRMWARE_PAGE_SIZE, b"\x00")


_DROPPED_ERRNOS = (errno.ENODEV, errno.EPIPE, errno.EIO, errno.ESHUTDOWN, errno.ENOENT)


class HidrawIspTransport:
    """Linux ``/dev/hidraw*`` ISP transport (64 B Feature Report ID 0x00 on if00)."""

    def __init__(
        self,
        fd: int,
        path: str,
        mode: str,
        *,
        owns_fd: bool = False,
        sysfs_root: str = "/sys",
    ) -> None:
        self.fd = fd
        self.path = path
        self.initial_mode = mode
        self.owns_fd = owns_fd
        self.sysfs_root = sysfs_root
        self.reopened = False

    @classmethod
    def open_bootrom(cls, path: str | None = None, *, sysfs_root: str = "/sys") -> "HidrawIspTransport":
        from c989m.protocol import find_bootrom_hidraw_if0

        dev_path = path or find_bootrom_hidraw_if0(sysfs_root)
        fd = os.open(dev_path, os.O_RDWR)
        return cls(fd, dev_path, MODE_BOOTROM, owns_fd=True, sysfs_root=sysfs_root)

    def _raw_send(self, data64: bytes) -> None:
        fcntl.ioctl(self.fd, HIDIOCSFEATURE_65, bytearray(b"\x00" + data64), True)

    def send_isp_feature(self, data64: bytes, post_delay: float) -> None:
        if len(data64) != FIRMWARE_PAGE_SIZE:
            raise ValueError(f"Expected 64-byte ISP packet, got {len(data64)}")
        try:
            self._raw_send(data64)
        except OSError as exc:
            if exc.errno not in _DROPPED_ERRNOS or self.initial_mode != MODE_RUNTIME or self.reopened:
                raise
            self.reopen_bootrom_if_needed()
            self._raw_send(data64)
        time.sleep(post_delay)

    def get_isp_feature(self, timeout: float) -> bytes:
        deadline = time.monotonic() + max(timeout, 0.0)
        while True:
            buf = bytearray(FIRMWARE_PAGE_SIZE + 1)
            try:
                fcntl.ioctl(self.fd, HIDIOCGFEATURE_65, buf, True)
                return bytes(buf[1:])
            except OSError as exc:
                if exc.errno not in (errno.EPIPE, errno.ETIMEDOUT, errno.EAGAIN) or time.monotonic() >= deadline:
                    raise
                time.sleep(0.01)

    def reopen_bootrom_if_needed(self) -> None:
        """Re-open ``0c45:7040`` only if the kernel dropped the ``0c45:8006`` handle."""
        from c989m.protocol import find_bootrom_hidraw_if0

        deadline = time.monotonic() + BOOTROM_REOPEN_TIMEOUT_S
        while True:
            try:
                path = find_bootrom_hidraw_if0(self.sysfs_root)
                fd = os.open(path, os.O_RDWR)
                break
            except (RuntimeError, OSError):
                if time.monotonic() >= deadline:
                    raise IspTransferError(
                        "Kernel dropped 0c45:8006 after Enter-ISP and 0c45:7040 did not appear"
                    ) from None
                time.sleep(0.05)
        if self.owns_fd:
            with contextlib.suppress(OSError):
                os.close(self.fd)
        self.fd, self.path, self.owns_fd, self.reopened = fd, path, True, True

    def close(self) -> None:
        if self.owns_fd and self.fd >= 0:
            with contextlib.suppress(OSError):
                os.close(self.fd)
        self.fd = -1


class MockIspDevice:
    """Deterministic wire-accurate SN32F248B Mask-ROM ISP simulator with injectable faults."""

    def __init__(
        self,
        mode: str = MODE_RUNTIME,
        *,
        code_option: int = 0x0000,
        wrong_chip_id: int | None = None,
        locked_security_aa55: bool = False,
        erase_nack: bool = False,
        fail_at_chunk: int | None = None,
        corrupt_completion_checksum: bool = False,
        reenum_timeout: bool = False,
        drop_handle_after_enter: bool = False,
    ) -> None:
        self.initial_mode = mode
        self.in_bootrom = mode == MODE_BOOTROM
        self.code_option = code_option
        self.flash = bytearray(FIRMWARE_IMAGE_SIZE)
        self.armed_pages = 0
        self.pages_received = 0
        self.pending_reply: bytes | None = None
        self.rebooted = False
        self.closed = False
        self.handle_dropped = False
        self.reopen_count = 0
        self.sent: list[bytes] = []
        self.delays: list[float] = []
        self.events: list[str] = []
        self.wrong_chip_id = wrong_chip_id
        self.locked_security_aa55 = locked_security_aa55
        self.erase_nack = erase_nack
        self.fail_at_chunk = fail_at_chunk
        self.corrupt_completion_checksum = corrupt_completion_checksum
        self.reenum_timeout = reenum_timeout
        self.drop_handle_after_enter = drop_handle_after_enter

    # -- convenience views --------------------------------------------------
    @property
    def opcodes(self) -> list[int]:
        """Opcodes of non-page command packets in send order."""
        return [int(ev.split(":", 1)[1], 16) for ev in self.events if ev.startswith("cmd:")]

    def sent_reboot(self) -> bool:
        return 0x07 in self.opcodes

    # -- IspTransport -------------------------------------------------------
    def send_isp_feature(self, data64: bytes, post_delay: float) -> None:
        if len(data64) != FIRMWARE_PAGE_SIZE:
            raise ValueError(f"Expected 64-byte ISP packet, got {len(data64)}")
        if self.closed:
            raise IspTransferError("MockIspDevice: send on closed handle")
        if self.handle_dropped:
            raise OSError(errno.ENODEV, "MockIspDevice: 0c45:8006 handle dropped")
        data = bytes(data64)
        if not self.in_bootrom:
            if data[:8] == OEM_ENTER_ISP_MAGIC and not any(data[8:]):
                self.sent.append(data)
                self.delays.append(post_delay)
                self.events.append("enter_isp")
                self.in_bootrom = True
                self.pending_reply = None
                if self.drop_handle_after_enter:
                    self.handle_dropped = True
                return
            raise IspTransferError("MockIspDevice: ISP packet received before OEM Enter-ISP magic")

        self.sent.append(data)
        self.delays.append(post_delay)
        if self.armed_pages and self.pages_received < self.armed_pages:
            if self.fail_at_chunk == self.pages_received:
                raise IspTransferError(f"Simulated chunk transfer failure at page {self.pages_received}")
            start = self.pages_received * FIRMWARE_PAGE_SIZE
            self.flash[start : start + FIRMWARE_PAGE_SIZE] = data
            self.pages_received += 1
            self.events.append(f"page:{self.pages_received - 1}")
            if self.pages_received == self.armed_pages:
                csum = halfword_checksum16(self.flash)
                if self.corrupt_completion_checksum:
                    csum ^= 0xFFFF
                self.pending_reply = (
                    bytes([0x05]) + ISP_CMD_HEADER + struct.pack("<IH", ISP_BOOTROM_ACK, csum)
                ).ljust(FIRMWARE_PAGE_SIZE, b"\x00")
            return

        opcode = data[0]
        if data[1:4] != ISP_CMD_HEADER:
            raise IspTransferError(f"MockIspDevice: bad ISP header {data[:4].hex()}")
        self.events.append(f"cmd:{opcode:02x}")
        if opcode == 0x01:
            chip = ISP_CHIP_ID_SN32F248B if self.wrong_chip_id is None else self.wrong_chip_id
            sec = ISP_SECURITY_LOCKED_MP if self.locked_security_aa55 else 0x0000
            self.pending_reply = (
                bytes([0x01]) + ISP_CMD_HEADER + struct.pack("<IIHH", ISP_BOOTROM_ACK, chip, self.code_option, sec)
            ).ljust(FIRMWARE_PAGE_SIZE, b"\x00")
        elif opcode == 0x03:
            self.code_option = struct.unpack_from("<H", data, 4)[0]
            self.cs_cmd = struct.unpack_from("<H", data, 6)[0]
            self.pending_reply = None
        elif opcode == 0x05:
            reply = bytearray(bytes([0x05]) + ISP_CMD_HEADER)
            if self.erase_nack:
                self.armed_pages = 0
            else:
                self.flash[:] = bytes(FIRMWARE_IMAGE_SIZE)
                start, count = struct.unpack_from("<IH", data, 4)
                self.erase_start = start
                self.armed_pages = count
                reply += struct.pack("<I", ISP_BOOTROM_ACK)
            self.pages_received = 0
            self.pending_reply = bytes(reply).ljust(FIRMWARE_PAGE_SIZE, b"\x00")
        elif opcode == 0x07:
            self.rebooted = True
            self.in_bootrom = False
            self.armed_pages = 0
            self.pending_reply = None
        else:
            raise IspTransferError(f"Unexpected MockIspDevice opcode 0x{opcode:02X}")

    def get_isp_feature(self, timeout: float) -> bytes:
        del timeout
        self.events.append("get")
        if self.pending_reply is None:
            raise IspTransferError("MockIspDevice: no pending ISP reply")
        reply, self.pending_reply = self.pending_reply, None
        return reply

    def reopen_bootrom_if_needed(self) -> None:
        self.reopen_count += 1
        self.handle_dropped = False
        self.in_bootrom = True
        self.events.append("reopen_7040")

    def close(self) -> None:
        self.closed = True

    # -- simulated post-0x07 runtime ---------------------------------------
    def runtime_device(self) -> Any:
        """Return a ``MemoryDevice`` booted from the flashed image's factory tables."""
        from c989m.protocol import MemoryDevice

        if not self.rebooted or self.reenum_timeout:
            raise RuntimeError("C989M (0c45:8006) interface 00 not found under /dev/hidraw*")
        tables: dict[str, bytes] = {}
        for name, off in FACTORY_TABLE_OFFSETS.items():
            raw = bytes(self.flash[off : off + TABLES[name].size])
            if validate_table_payload(name, raw).valid:
                tables[name] = raw
        bcd = struct.unpack_from("<H", self.flash, DEVICE_INFO_OFFSET + 8)[0]
        if self.flash[DEVICE_INFO_OFFSET : DEVICE_INFO_OFFSET + 4] != DEVICE_INFO_HEADER:
            desc = scan_c989m_usb_descriptor(bytes(self.flash))
            bcd = desc[2] if desc else 0
        return MemoryDevice(tables, bcd_version=bcd, usb_bcd_device=bcd)


# ---------------------------------------------------------------------------
# SN32F248B ISP state machine
# ---------------------------------------------------------------------------


@dataclasses.dataclass(frozen=True)
class IspHandshake:
    chip_id: int
    code_option: bytes
    security: int


def _wrap_pre_erase(exc: Exception) -> FirmwareError:
    if isinstance(exc, FirmwareError):
        return exc
    return IspTransferError(f"ISP transport error: {exc}")


def isp_enter_from_runtime(isp: IspTransport) -> None:
    """Send the OEM Enter-ISP magic on runtime if00 (``bx 0x1FFF0301`` in place)."""
    try:
        isp.send_isp_feature(OEM_ENTER_ISP_MAGIC.ljust(FIRMWARE_PAGE_SIZE, b"\x00"), ISP_ENTER_DELAY_S)
    except OSError as exc:
        # The MCU may jump into Mask-ROM before completing the SET_REPORT status stage.
        if exc.errno not in _DROPPED_ERRNOS + (errno.ETIMEDOUT,):
            raise _wrap_pre_erase(exc) from exc


def isp_handshake(isp: IspTransport) -> IspHandshake:
    """ISP Step 1 (``0x01``): BootROM ACK + Chip-ID gate (SR-8.2)."""
    cmd = _isp_cmd(0x01)
    try:
        try:
            isp.send_isp_feature(cmd, ISP_HANDSHAKE_DELAY_S)
        except OSError as exc:
            if exc.errno not in _DROPPED_ERRNOS:
                raise
            isp.reopen_bootrom_if_needed()
            isp.send_isp_feature(cmd, ISP_HANDSHAKE_DELAY_S)
        rx = isp.get_isp_feature(ISP_REPLY_TIMEOUT_S)
    except (OSError, FirmwareError) as exc:
        raise _wrap_pre_erase(exc) from exc
    if len(rx) < 16 or rx[:4] != bytes([0x01]) + ISP_CMD_HEADER:
        raise IspHandshakeError(f"ISP 0x01 handshake echo mismatch: {rx[:8].hex()}")
    ack, chip = struct.unpack_from("<II", rx, 4)
    if ack != ISP_BOOTROM_ACK:
        raise IspHandshakeError(f"ISP 0x01 BootROM ACK 0x{ack:08X} != 0x{ISP_BOOTROM_ACK:08X}")
    if chip != ISP_CHIP_ID_SN32F248B:
        raise ChipIdMismatchError(chip)
    security = struct.unpack_from("<H", rx, 14)[0]
    if security == ISP_SECURITY_LOCKED_MP:
        raise SecurityLockedError(security)
    return IspHandshake(chip_id=chip, code_option=bytes(rx[12:14]), security=security)


def isp_set_code_option(isp: IspTransport, code_option: bytes, sleep: SleepFn = time.sleep) -> None:
    """ISP Step 2 (``0x03``): preserve CodeOption[15:0] and set CS1 ``0x5A5A`` (SET_REPORT only)."""
    sleep(ISP_CODE_OPT_PRE_DELAY_S)
    cs = struct.pack("<H", ISP_SECURITY_CS1_CMD)
    isp.send_isp_feature(_isp_cmd(0x03, code_option[0], code_option[1], cs[0], cs[1]), ISP_HANDSHAKE_DELAY_S)


def isp_erase(isp: IspTransport, expected_checksum: int, backup_dir: pathlib.Path | None = None) -> None:
    """ISP Step 3 (``0x05``): unlock, mass-erase 64 KiB and arm ``0x0400`` pages."""
    cmd = _isp_cmd(0x05, *struct.pack("<IH", 0, ISP_FLASH_PAGE_COUNT))
    try:
        isp.send_isp_feature(cmd, ISP_ERASE_DELAY_S)
        rx = isp.get_isp_feature(ISP_ERASE_TIMEOUT_S)
    except (OSError, FirmwareError) as exc:
        raise IspEraseError(
            f"ISP 0x05 mass-erase transfer failed: {exc}",
            expected_checksum=expected_checksum,
            backup_dir=backup_dir,
        ) from exc
    want = bytes([0x05]) + ISP_CMD_HEADER + struct.pack("<I", ISP_BOOTROM_ACK)
    if rx[:8] != want:
        raise IspEraseError(
            f"ISP 0x05 mass-erase NACK ({rx[:8].hex()})",
            expected_checksum=expected_checksum,
            backup_dir=backup_dir,
        )


def isp_program_and_verify(
    isp: IspTransport,
    image: bytes,
    expected_checksum: int,
    *,
    on_progress: ProgressFn | None = None,
    backup_dir: pathlib.Path | None = None,
) -> int:
    """ISP Steps 4–5: stream 1,024 raw 64 B pages then gate on the completion checksum.

    Any failure raises :class:`HeldInBootRomError` — the caller must NOT send ``0x07``.
    """
    try:
        for page in range(FIRMWARE_TOTAL_PAGES):
            chunk = image[page * FIRMWARE_PAGE_SIZE : (page + 1) * FIRMWARE_PAGE_SIZE]
            isp.send_isp_feature(chunk, ISP_PAGE_PACING_S)
            if on_progress is not None:
                on_progress(PHASE_PROGRAMMING, page + 1, FIRMWARE_TOTAL_PAGES)
    except (OSError, FirmwareError) as exc:
        raise HeldInBootRomError(
            f"page transfer failed: {exc}", expected_checksum=expected_checksum, backup_dir=backup_dir
        ) from exc
    if on_progress is not None:
        on_progress(PHASE_VERIFYING, 0, 1)
    try:
        rx = isp.get_isp_feature(ISP_REPLY_TIMEOUT_S)
    except (OSError, FirmwareError) as exc:
        raise HeldInBootRomError(
            f"completion GET_REPORT failed: {exc}", expected_checksum=expected_checksum, backup_dir=backup_dir
        ) from exc
    want = bytes([0x05]) + ISP_CMD_HEADER + struct.pack("<I", ISP_BOOTROM_ACK)
    if len(rx) < 10 or rx[:8] != want:
        raise HeldInBootRomError(
            f"completion report header mismatch ({rx[:8].hex()})",
            expected_checksum=expected_checksum,
            backup_dir=backup_dir,
        )
    actual = struct.unpack_from("<H", rx, 8)[0]
    if actual != expected_checksum:
        raise HeldInBootRomError(
            "Mask-ROM halfword checksum mismatch",
            expected_checksum=expected_checksum,
            actual_checksum=actual,
            backup_dir=backup_dir,
        )
    if on_progress is not None:
        on_progress(PHASE_VERIFYING, 1, 1)
    return actual


def isp_reboot(isp: IspTransport) -> None:
    """ISP Step 6 (``0x07``): reboot into the freshly verified firmware (SET_REPORT only)."""
    isp.send_isp_feature(_isp_cmd(0x07), 0.0)


def flash_image_in_bootrom(
    isp: IspTransport,
    image: bytes,
    expected_checksum: int,
    *,
    on_progress: ProgressFn | None = None,
    backup_dir: pathlib.Path | None = None,
    sleep: SleepFn = time.sleep,
) -> int:
    """Run ISP ``0x01`` → ``0x03`` → ``0x05`` → 1,024 pages → checksum gate (no ``0x07``)."""
    if len(image) != FIRMWARE_IMAGE_SIZE:
        raise ValueError(f"ISP image must be exactly {FIRMWARE_IMAGE_SIZE} bytes")
    if on_progress is not None:
        on_progress(PHASE_HANDSHAKE_ERASE, 0, 3)
    hs = isp_handshake(isp)
    if on_progress is not None:
        on_progress(PHASE_HANDSHAKE_ERASE, 1, 3)
    with DeferSignals(signal.SIGINT, signal.SIGTERM):
        try:
            isp_set_code_option(isp, hs.code_option, sleep)
        except (OSError, FirmwareError) as exc:
            raise IspTransferError(f"ISP 0x03 CodeOption write failed: {exc}") from exc
        if on_progress is not None:
            on_progress(PHASE_HANDSHAKE_ERASE, 2, 3)
        isp_erase(isp, expected_checksum, backup_dir)
        if on_progress is not None:
            on_progress(PHASE_HANDSHAKE_ERASE, 3, 3)
        return isp_program_and_verify(
            isp, image, expected_checksum, on_progress=on_progress, backup_dir=backup_dir
        )


# ---------------------------------------------------------------------------
# 10-stage update / recovery pipeline
# ---------------------------------------------------------------------------


@dataclasses.dataclass
class FirmwareUpdateOptions:
    factory_defaults: bool = False
    restore_from: pathlib.Path | None = None
    allow_custom_firmware: bool = False
    dry_run: bool = False
    backup_root: pathlib.Path | None = None


@dataclasses.dataclass
class FirmwareUpdateReport:
    initial_mode: str
    target_version: int | None
    verified_version: int | None
    usb_bcd_device: int | None
    halfword_checksum16: int
    sha256: str
    pages_written: int
    backup_dir: pathlib.Path | None
    restored_tables: list[str]
    unchanged_tables: list[str]
    simulated: bool
    plan: list[str]
    warnings: list[str]


@dataclasses.dataclass
class FirmwareHardware:
    """Live (or mocked) hardware handles needed by the firmware pipeline."""

    mode: str
    path: str
    runtime_device: C989MDevice | None
    open_isp: Callable[[], IspTransport]
    reopen_runtime: Callable[[], C989MDevice]
    usb_bcd_device: int | None = None
    closers: list[Callable[[], None]] = dataclasses.field(default_factory=list)

    def close(self) -> None:
        while self.closers:
            with contextlib.suppress(Exception):
                self.closers.pop()()


def _poll_runtime(
    reopen_runtime: Callable[[], C989MDevice],
    sleep: SleepFn,
    timeout: float = REENUM_TIMEOUT_S,
    interval: float = REENUM_POLL_S,
) -> C989MDevice:
    attempts = max(1, math.ceil(timeout / interval) + 1)
    last: Exception | None = None
    for attempt in range(attempts):
        try:
            return reopen_runtime()
        except (RuntimeError, OSError, ValueError) as exc:
            last = exc
            if attempt + 1 < attempts:
                sleep(interval)
    raise ReenumerationTimeoutError(
        f"Timed out after {int(timeout * 1000)} ms waiting for C989M (0c45:8006) to re-enumerate: {last}"
    )


def build_update_plan(inspection: FirmwareInspection, mode: str, opts: FirmwareUpdateOptions) -> list[str]:
    ver = inspection.bcd_version_str or "?"
    root = opts.backup_root or default_fw_backup_root()
    steps: list[str] = []
    if mode == MODE_RUNTIME:
        steps.append(f"1. Read, validate (SR-3) & fsync-back up 5 tables -> {root}/<YYYYMMDD-HHMMSS>/")
        steps.append("2. Send OEM Enter-ISP magic AA 42 89 5A FF 71 62 CC on 0c45:8006 if00 (25 ms)")
    else:
        src = f"validated backup {opts.restore_from}" if opts.restore_from else "none (factory tables from image)"
        steps.append(f"1. Cold BootROM recovery (0c45:7040): skip runtime backup; restore source: {src}")
        steps.append("2. Begin directly at ISP 0x01 on 0c45:7040 if00")
    steps.append("3. ISP 0x01 (Chip ID 0x00000320, sec != 0xAA55) -> 0x03 (CodeOption + CS1 0x5A5A) -> 0x05 erase 0x0400 pages")
    steps.append("4. Stream 1,024 x 64 B raw pages (>= 8 ms pacing)")
    steps.append(
        f"5. Verify Mask-ROM halfword checksum 0x{inspection.halfword_checksum16:04X} "
        "(withhold 0x07 and stay in BootROM on mismatch)"
    )
    if mode == MODE_RUNTIME and not opts.factory_defaults:
        restore = "restore all 5 backed-up tables (read-back verified)"
    elif mode == MODE_BOOTROM and opts.restore_from:
        restore = f"restore 5 tables from {opts.restore_from} (read-back verified)"
    else:
        restore = "leave factory default tables active"
    steps.append(f"6. 0x07 reboot -> poll 0c45:8006 -> verify v{ver} via 04 05 / bcdDevice -> {restore}")
    return steps


def run_firmware_update(
    image: bytes,
    inspection: FirmwareInspection,
    hw: FirmwareHardware,
    opts: FirmwareUpdateOptions | None = None,
    *,
    on_progress: ProgressFn | None = None,
    sleep: SleepFn = time.sleep,
    lock_cm: Callable[[], contextlib.AbstractContextManager[Any]] = hid_lock,
    now: datetime.datetime | None = None,
) -> FirmwareUpdateReport:
    """Execute the full SR-7..SR-11 firmware update / BootROM recovery pipeline."""
    opts = opts or FirmwareUpdateOptions()
    if not inspection.valid:
        raise ValidationFailedError(inspection.errors)
    img = bytes(image)
    if len(img) != FIRMWARE_IMAGE_SIZE or sha256_hex(img) != inspection.sha256:
        raise FirmwareError("firmware image bytes do not match the SR-7 inspection")
    expected = halfword_checksum16(img)
    plan = build_update_plan(inspection, hw.mode, opts)
    warnings: list[str] = []
    report = FirmwareUpdateReport(
        initial_mode=hw.mode,
        target_version=inspection.bcd_version,
        verified_version=None,
        usb_bcd_device=None,
        halfword_checksum16=expected,
        sha256=inspection.sha256,
        pages_written=0,
        backup_dir=None,
        restored_tables=[],
        unchanged_tables=[],
        simulated=opts.dry_run,
        plan=plan,
        warnings=warnings,
    )

    def progress(phase: str, done: int, total: int) -> None:
        if on_progress is not None:
            on_progress(phase, done, total)

    with lock_cm():  # SR-11: one flock spanning backup -> ISP -> reboot -> restore
        tables: dict[str, bytes] = {}
        restore_source: pathlib.Path | None = None
        if hw.mode == MODE_RUNTIME:
            if hw.runtime_device is None:
                raise FirmwareError("runtime device handle required in 0c45:8006 mode")
            progress(PHASE_BACKING_UP, 0, len(CANONICAL_TABLES))
            for idx, name in enumerate(CANONICAL_TABLES, start=1):
                raw = bytes(hw.runtime_device.read_table(TABLES[name].read_op))
                res = validate_table_payload(name, raw)
                if not res.valid:
                    raise ValueError(
                        f"Refusing firmware update: live table '{name}' failed validation (SR-3): "
                        f"{'; '.join(res.errors)}"
                    )
                tables[name] = raw
                progress(PHASE_BACKING_UP, idx, len(CANONICAL_TABLES))
        elif hw.mode == MODE_BOOTROM:
            if opts.restore_from is not None:
                staged = validate_backup_source(opts.restore_from)
                found = {name for name, _p, _d, _v in staged}
                missing = [n for n in CANONICAL_TABLES if n not in found]
                bad = [f"{n}: {'; '.join(v.errors)}" for n, _p, _d, v in staged if not v.valid]
                if missing or bad:
                    raise ValueError(
                        f"--restore-from {opts.restore_from} is incomplete or invalid (SR-3): "
                        + "; ".join(([f"missing {', '.join(missing)}"] if missing else []) + bad)
                    )
                restore_source = pathlib.Path(opts.restore_from).expanduser()
            elif not opts.factory_defaults:
                warnings.append("BootROM recovery without --restore-from: factory default tables will be active")
        else:
            raise FirmwareError(f"unknown device mode {hw.mode!r}")

        if opts.dry_run:
            return report

        if hw.mode == MODE_RUNTIME:
            report.backup_dir = write_fw_backup(tables, opts.backup_root, now=now)  # SR-9 before magic
            restore_source = None if opts.factory_defaults else report.backup_dir

        isp = hw.open_isp()
        try:
            if hw.mode == MODE_RUNTIME:
                progress(PHASE_ENTERING_ISP, 0, 1)
                isp_enter_from_runtime(isp)
                progress(PHASE_ENTERING_ISP, 1, 1)
            # Defer SIGINT/SIGTERM from erase through the 0x07 reboot send so an interrupt
            # never lands between a verified flash and the reboot (nested deferral inside
            # flash_image_in_bootrom hands pending signals to this outer scope).
            with DeferSignals(signal.SIGINT, signal.SIGTERM):
                flash_image_in_bootrom(
                    isp, img, expected, on_progress=progress, backup_dir=report.backup_dir, sleep=sleep
                )
                report.pages_written = FIRMWARE_TOTAL_PAGES
                progress(PHASE_REBOOT_RESTORE, 0, 3)
                isp_reboot(isp)
        finally:
            isp.close()

        sleep(REBOOT_SETTLE_S)
        dev = _poll_runtime(hw.reopen_runtime, sleep)
        progress(PHASE_REBOOT_RESTORE, 1, 3)
        reader = getattr(dev, "read_device_info", None)
        if reader is not None:
            try:
                info: DeviceInfoReport = reader()
                report.verified_version = info.bcd_version
                report.usb_bcd_device = info.usb_bcd_device
            except (RuntimeError, OSError) as exc:
                warnings.append(f"post-flash 04 05 version read failed: {exc}")
        if report.verified_version is not None and report.verified_version != inspection.bcd_version:
            warnings.append(
                f"post-flash version {format_bcd(report.verified_version)} != image "
                f"{inspection.bcd_version_str}"
            )
        progress(PHASE_REBOOT_RESTORE, 2, 3)
        if restore_source is not None:
            rr: RestoreReport = restore_backups(dev, restore_source, verify_readback=True)
            report.restored_tables = rr.restored_tables
            report.unchanged_tables = rr.skipped_tables
        progress(PHASE_REBOOT_RESTORE, 3, 3)
    return report


# ---------------------------------------------------------------------------
# Live hardware wiring
# ---------------------------------------------------------------------------


def open_firmware_hardware(device_path: str | None = None, *, sysfs_root: str = "/sys") -> FirmwareHardware:
    """Discover runtime ``0c45:8006`` or BootROM ``0c45:7040`` and build pipeline handles."""
    from c989m.protocol import (
        HidrawDevice,
        discover_c989m_device,
        find_hidraw_if0,
        read_usb_bcd_device,
        verify_hidraw_device,
    )

    if device_path is not None:
        try:
            verify_hidraw_device(device_path, sysfs_root)
            mode = MODE_RUNTIME
        except ValueError:
            from c989m.protocol import find_bootrom_hidraw_if0

            if os.path.realpath(device_path) != os.path.realpath(find_bootrom_hidraw_if0(sysfs_root)):
                raise
            mode = MODE_BOOTROM
        path = device_path
        usb_bcd = read_usb_bcd_device(path, sysfs_root) if mode == MODE_RUNTIME else None
    else:
        found = discover_c989m_device(sysfs_root)
        mode, path, usb_bcd = found.mode, found.path, found.usb_bcd_device

    hw: FirmwareHardware
    closers: list[Callable[[], None]] = []

    def reopen_runtime() -> C989MDevice:
        dev = HidrawDevice.open(find_hidraw_if0(sysfs_root))
        closers.append(dev.close)
        return dev

    if mode == MODE_RUNTIME:
        runtime = HidrawDevice.open(path, force_device=True)
        closers.append(runtime.close)
        hw = FirmwareHardware(
            mode=MODE_RUNTIME,
            path=path,
            runtime_device=runtime,
            open_isp=lambda: HidrawIspTransport(runtime.fd, path, MODE_RUNTIME, sysfs_root=sysfs_root),
            reopen_runtime=reopen_runtime,
            usb_bcd_device=usb_bcd,
            closers=closers,
        )
    else:
        hw = FirmwareHardware(
            mode=MODE_BOOTROM,
            path=path,
            runtime_device=None,
            open_isp=lambda: HidrawIspTransport.open_bootrom(path, sysfs_root=sysfs_root),
            reopen_runtime=reopen_runtime,
            closers=closers,
        )
    return hw


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

BOOTROM_STATUS_LINE = "Status: SONiX SN32F248B Mask-ROM ISP Recovery Mode (0c45:7040)"


def bootrom_guidance_lines() -> list[str]:
    return [
        BOOTROM_STATUS_LINE,
        "The keyboard is attached in SONiX Mask-ROM ISP mode (no runtime firmware running).",
        "Recover it with:",
        "  c989mctl firmware update <C989_FW_Upgrade_V1.82.exe> [--restore-from DIR]",
        f"Newest pre-flash backup snapshots live under {default_fw_backup_root()}/<YYYYMMDD-HHMMSS>/",
    ]


def firmware_needs_device(_args: argparse.Namespace) -> bool:
    """The firmware subcommands manage their own dual-PID discovery."""
    return False


def register_subcommand(subparsers: Any) -> argparse.ArgumentParser:
    """Register ``c989mctl firmware {version,inspect,update}``."""
    p_fw = subparsers.add_parser(
        "firmware",
        help="SN32F248B firmware version, offline inspection & update / 0c45:7040 recovery",
        description=(
            "Firmware tools for the Cloud Nine C989M (SONiX SN32F248B). Proven on a single "
            "0c45:8006 v1.82.0.0 unit — Works On My Machine / YMMV."
        ),
    )
    fw_sub = p_fw.add_subparsers(dest="fw_cmd", required=True)

    p_ver = fw_sub.add_parser("version", help="Read live firmware version (04 05 + USB bcdDevice)")
    p_ver.add_argument("--json", action="store_true", help="Emit machine-readable JSON")

    p_insp = fw_sub.add_parser(
        "inspect", help="Offline SR-7 inspection of a .exe / .hex / .bin firmware file (zero USB I/O)"
    )
    p_insp.add_argument("file", metavar="FILE", help="C989_FW_Upgrade_V1.82.exe, *.hex, or 64 KiB *.bin")
    p_insp.add_argument(
        "--allow-custom-firmware",
        action="store_true",
        help="Downgrade missing factory 0xAA 0x55 table tails (SR-7.5) to a warning",
    )
    p_insp.add_argument("--json", action="store_true", help="Emit machine-readable JSON")

    p_up = fw_sub.add_parser(
        "update", help="Flash firmware via SONiX Mask-ROM ISP (runtime 0c45:8006 or recovery 0c45:7040)"
    )
    p_up.add_argument("file", metavar="FILE", help="C989_FW_Upgrade_V1.82.exe, *.hex, or 64 KiB *.bin")
    p_up.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate image + live tables / restore folder and print the plan (zero writes, zero ISP packets)",
    )
    p_up.add_argument(
        "--factory-defaults",
        action="store_true",
        help="Do not restore the 5 tables after flashing (pre-flash backup is still written)",
    )
    p_up.add_argument(
        "--restore-from",
        metavar="DIR",
        default=None,
        help="Backup folder to restore after 0c45:7040 BootROM recovery",
    )
    p_up.add_argument(
        "--allow-custom-firmware",
        action="store_true",
        help="Allow images lacking factory 0xAA 0x55 table tails (SR-7.5)",
    )
    p_up.add_argument("--yes", action="store_true", help="Skip the interactive confirmation prompt")
    return p_fw


def _hex_or_none(value: int | None, width: int) -> str:
    return "n/a" if value is None else f"0x{value:0{width}X}"


def format_inspection(insp: FirmwareInspection, path: str) -> str:
    def mark(ok: bool) -> str:
        return "OK  " if ok else "FAIL"

    usb = (
        f"{insp.usb_vid:04x}:{insp.usb_pid:04x}"
        if insp.usb_vid is not None and insp.usb_pid is not None
        else "not found"
    )
    lines = [
        f"File:            {path}",
        f"Container:       {insp.container_format}"
        + (f" ({insp.source_member})" if insp.source_member else ""),
        f"MCU:             {insp.chip_name}",
        f"Image size:      {insp.image_size} bytes",
        f"USB descriptor:  {usb}",
        f"Firmware:        {insp.bcd_version_str or 'unknown'}"
        + (f" (BCD {_hex_or_none(insp.bcd_version, 4)})" if insp.bcd_version is not None else ""),
        f"Halfword sum16:  0x{insp.halfword_checksum16:04X}",
        f"SHA-256:         {insp.sha256}",
        f"Initial_SP:      0x{insp.initial_sp:08X}",
        f"Reset_Handler:   0x{insp.reset_handler:08X}",
        "SR-7 checks:",
        f"  [{mark(insp.image_size == FIRMWARE_IMAGE_SIZE)}] SR-7.1 exact 65,536-byte image",
        f"  [{mark(insp.vectors_ok)}] SR-7.2 ARMv6-M Initial_SP & Thumb Reset_Handler",
        f"  [{mark(insp.descriptor_ok)}] SR-7.3 C989M USB descriptor (0c45:8006/8009) + 0x9000 BCD",
        f"  [{mark(insp.enter_isp_magic_ok)}] SR-7.4 OEM Enter-ISP magic AA 42 89 5A FF 71 62 CC",
        f"  [{mark(insp.factory_tails_ok)}] SR-7.5 6 factory 0xAA 0x55 table tails",
        f"  [{mark(insp.cs1_footer_ok)}] SR-7.6 CS1 footer 55 55 AA AA @ 0xFFFC",
        f"Result:          {'VALID' if insp.valid else 'BLOCKED (SR-7 failed)'}",
    ]
    lines += [f"WARN: {w}" for w in insp.warnings]
    lines += [f"ERROR: {e}" for e in insp.errors]
    return "\n".join(lines)


def _cmd_inspect(args: argparse.Namespace) -> int:
    try:
        insp, _img = inspect_firmware_file(args.file, bool(args.allow_custom_firmware))
    except FirmwareError as exc:
        if args.json:
            print(json.dumps({"valid": False, "errors": [str(exc)], "warnings": []}, indent=2))
            return 1
        raise
    if args.json:
        print(json.dumps(insp.to_json_dict(), indent=2))
    else:
        print(format_inspection(insp, args.file))
    return 0 if insp.valid else 1


def _cmd_version(dev: C989MDevice | None, args: argparse.Namespace) -> int:
    hw: FirmwareHardware | None = None
    try:
        if dev is None:
            hw = open_firmware_hardware(getattr(args, "device", None))
            if hw.mode == MODE_BOOTROM:
                if args.json:
                    print(
                        json.dumps(
                            {
                                "mode": MODE_BOOTROM,
                                "vid": VID_SONIX,
                                "pid": PID_SONIX_BOOTROM,
                                "bcd_version": None,
                                "bcd_version_str": None,
                                "usb_bcd_device": None,
                                "source": None,
                            },
                            indent=2,
                        )
                    )
                else:
                    print("\n".join(bootrom_guidance_lines()))
                return 0
            dev = hw.runtime_device
        reader = getattr(dev, "read_device_info", None)
        if reader is None:
            raise RuntimeError("device transport does not support 04 05 Device Info")
        info: DeviceInfoReport = reader()
        if args.json:
            print(json.dumps(info.to_json_dict(), indent=2))
            return 0
        print(f"Firmware: {info.bcd_version_str} (BCD 0x{info.bcd_version:04X})")
        print(f"USB: {info.vid:04x}:{info.pid:04x} (if00) · MCU {CHIP_NAME}")
        print(f"USB bcdDevice: {_hex_or_none(info.usb_bcd_device, 4)}")
        print("Source: " + ("04 05 Device Info @ 0x9000" if info.source == "04 05" else "sysfs bcdDevice fallback"))
        if info.usb_bcd_mismatch:
            print(
                f"WARN: 04 05 BCD 0x{info.bcd_version:04X} disagrees with USB bcdDevice "
                f"0x{info.usb_bcd_device:04X}"
            )
        return 0
    finally:
        if hw is not None:
            hw.close()


def _print_progress_factory() -> ProgressFn:
    state = {"phase": None, "last_page": 0}
    labels = dict(FIRMWARE_PHASES)
    order = [p for p, _l in FIRMWARE_PHASES]

    def cb(phase: str, done: int, total: int) -> None:
        if phase != state["phase"]:
            state["phase"] = phase
            print(f"[{order.index(phase) + 1}/6] {labels[phase]}", flush=True)
        if phase == PHASE_PROGRAMMING and (done - state["last_page"] >= 128 or done == total):
            state["last_page"] = done
            print(f"      page {done}/{total}", flush=True)

    return cb


def _confirm(prompt: str) -> bool:
    answer = input(prompt)
    return answer.strip().lower() in ("y", "yes")


def _cmd_update(dev: C989MDevice | None, args: argparse.Namespace) -> int:
    if getattr(args, "force_device", False):
        raise ValueError("--force-device is not allowed for firmware update")
    insp, image = inspect_firmware_file(args.file, bool(args.allow_custom_firmware))
    print(format_inspection(insp, args.file))
    if not insp.valid or image is None:
        print("Refusing to flash: firmware image failed SR-7 validation (zero USB packets sent).")
        return 1
    opts = FirmwareUpdateOptions(
        factory_defaults=bool(args.factory_defaults),
        restore_from=pathlib.Path(args.restore_from).expanduser() if args.restore_from else None,
        allow_custom_firmware=bool(args.allow_custom_firmware),
        dry_run=bool(args.dry_run),
    )
    if not opts.dry_run and not args.yes and not sys.stdin.isatty():
        raise ValueError("Refusing firmware update from non-interactive stdin without --yes")

    if dev is None:
        hw = open_firmware_hardware(getattr(args, "device", None))
    else:
        injected: C989MDevice = dev

        def _no_isp() -> IspTransport:
            raise FirmwareError("no ISP transport available for an injected runtime device")

        hw = FirmwareHardware(
            mode=MODE_RUNTIME,
            path="",
            runtime_device=injected,
            open_isp=_no_isp,
            reopen_runtime=lambda: injected,
        )
    try:
        if hw.mode == MODE_RUNTIME and opts.restore_from is not None:
            raise ValueError("--restore-from is only used for 0c45:7040 BootROM recovery")
        mode_desc = "0c45:8006 runtime" if hw.mode == MODE_RUNTIME else "0c45:7040 Mask-ROM ISP recovery"
        print(f"\nDevice: {mode_desc}")
        if opts.dry_run:
            report = run_firmware_update(image, insp, hw, opts)
            print("[DRY-RUN] Plan (zero disk writes, zero ISP packets):")
            for step in report.plan:
                print(f"  {step}")
            for w in report.warnings:
                print(f"WARN: {w}")
            return 0

        print("Plan:")
        for step in build_update_plan(insp, hw.mode, opts):
            print(f"  {step}")
        print("Do not unplug the keyboard during firmware programming (~10 s).")
        if not args.yes and not _confirm(f"Flash firmware v{insp.bcd_version_str} now? [y/N] "):
            print("Aborted (zero writes).")
            return 1
        report = run_firmware_update(image, insp, hw, opts, on_progress=_print_progress_factory())
    except HeldInBootRomError as exc:
        print(f"\nHELD IN BOOTROM: {exc}", file=sys.stderr)
        print(
            "The 0x07 reboot was withheld so the SN32F248B stays in Mask-ROM ISP mode (0c45:7040).\n"
            "Retry with: c989mctl firmware update <FILE>"
            + (f" --restore-from {exc.backup_dir}" if exc.backup_dir else ""),
            file=sys.stderr,
        )
        return 2
    finally:
        hw.close()

    ver = format_bcd(report.verified_version) if report.verified_version is not None else "unknown"
    print(f"Firmware update complete: now running v{ver} (checksum 0x{report.halfword_checksum16:04X}).")
    if report.backup_dir is not None:
        print(f"Pre-flash backup preserved at {report.backup_dir}")
    if report.restored_tables or report.unchanged_tables:
        print(
            f"Restored tables: {', '.join(report.restored_tables) or 'none'}; "
            f"unchanged: {', '.join(report.unchanged_tables) or 'none'}"
        )
    for w in report.warnings:
        print(f"WARN: {w}")
    return 0


def cmd_firmware(dev: C989MDevice | None, args: argparse.Namespace) -> int:
    """Execute a ``c989mctl firmware`` subcommand."""
    action = args.fw_cmd
    if action == "inspect":
        return _cmd_inspect(args)
    if action == "version":
        return _cmd_version(dev, args)
    if action == "update":
        return _cmd_update(dev, args)
    raise ValueError(f"Unknown firmware subcommand '{action}'")


__all__ = [
    "CHIP_NAME",
    "DeferSignals",
    "FIRMWARE_IMAGE_SIZE",
    "FirmwareError",
    "FirmwareHardware",
    "FirmwareInspection",
    "FirmwareUpdateOptions",
    "FirmwareUpdateReport",
    "HeldInBootRomError",
    "HidrawIspTransport",
    "MockIspDevice",
    "cmd_firmware",
    "decode_i32hex_64k",
    "extract_pe_rcdata",
    "halfword_checksum16",
    "inspect_firmware_bytes",
    "inspect_firmware_file",
    "parse_firmware_bytes",
    "register_subcommand",
    "run_firmware_update",
    "validate_firmware_image",
    "write_fw_backup",
]
