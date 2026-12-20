"""Offline unit tests for c989m.firmware and v1.1 c989m.protocol extensions.

100% offline: synthesizes PE32/PE32+ .rsrc + DEFLATE PKZIP + I32HEX fixtures
and exercises MockIspDevice + MemoryDevice + fake sysfs trees in memory with
zero /dev/hidraw* opens. Includes an optional auto-detected vector check when
C989_FW_Upgrade_V1.82.exe is present locally (skipping cleanly when absent).
"""

from __future__ import annotations

import contextlib
import datetime
import errno
import fcntl
import io
import json
import os
import pathlib
import signal
import struct
import tempfile
import unittest
import zipfile
import zlib
from unittest import mock

from c989m import firmware as fw
from c989m.cli import main as cli_main
from c989m.protocol import (
    DEVICE_INFO_CHUNKS,
    DEVICE_INFO_HEADER,
    HIDIOCGFEATURE_65,
    HIDIOCSFEATURE_65,
    HidrawDevice,
    MODE_BOOTROM,
    MODE_RUNTIME,
    MemoryDevice,
    OP_READ_DEVICE_INFO,
    PID_C989M,
    PID_C989M_ALT,
    PID_SONIX_BOOTROM,
    TABLES,
    VID_PID,
    VID_PID_BOOTROM,
    VID_SONIX,
    build_device_info_block,
    checksum16,
    discover_c989m_device,
    find_bootrom_hidraw_if0,
    hid_lock,
    hid_lock_held,
)

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUPS_DIR = REPO_ROOT / "backups"


# ---------------------------------------------------------------------------
# Synthetic 64 KiB image, I32HEX, PKZIP & PE32 / PE32+ builders
# ---------------------------------------------------------------------------


def make_synthetic_64k_image(*, pid: int = PID_C989M, bcd_version: int = 0x0182) -> bytearray:
    """Construct a deterministic 65,536-byte image satisfying all 6 SR-7 checks.

    Leaves 0xE660..0xFFFB unpopulated (0x00) just like genuine C989M v1.82 so
    the I32HEX 0x00-vs-0xFF gap-fill trap can omit that range cleanly.
    """
    buf = bytearray(fw.FIRMWARE_IMAGE_SIZE)
    # ARMv6-M vector table @ 0x0000
    buf[0:4] = struct.pack("<I", 0x2000_1658)
    buf[4:8] = struct.pack("<I", 0x0000_5B41)
    # Deterministic thumb-like code pattern in lower & upper code regions
    for off in range(0x0100, 0x0200, 2):
        struct.pack_into("<H", buf, off, (0x4600 + ((off >> 1) & 0xFF)) & 0xFFFF)
    for off in range(0xA6C0, 0xA740, 2):
        struct.pack_into("<H", buf, off, (0xB500 + ((off >> 1) & 0x7F)) & 0xFFFF)
    # OEM Enter-ISP magic @ 0x149C
    buf[0x149C:0x14A4] = fw.OEM_ENTER_ISP_MAGIC
    # Embedded 18-byte USB 2.0 Device Descriptor @ 0x5EF2
    buf[0x5EF2:0x5F04] = (
        bytes([0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40])
        + struct.pack("<HHH", VID_SONIX, pid, bcd_version)
        + bytes([0x01, 0x02, 0x00, 0x01])
    )
    # 0x9000 Device Info block
    buf[0x9000:0x900C] = (
        DEVICE_INFO_HEADER
        + struct.pack("<HHH", VID_SONIX, pid, bcd_version)
        + b"\xff\xff"
    )
    # All 6 factory config table 0xAA 0x55 tails (0x90BE..0xA6BE)
    for off in fw.FACTORY_TABLE_TAIL_OFFSETS:
        buf[off : off + 2] = fw.TAIL_MAGIC
    # SONiX CS1 footer @ 0xFFFC..0xFFFF (0xE660..0xFFFB remains 0x00!)
    buf[0xFFFC:0x10000] = fw.SONIX_CS1_FOOTER_LE
    return buf


def _ihex_line(rtype: int, addr: int, data: bytes) -> str:
    body = bytes([len(data), (addr >> 8) & 0xFF, addr & 0xFF, rtype]) + data
    csum = (-sum(body)) & 0xFF
    return f":{body.hex().upper()}{csum:02X}"


def encode_sparse_i32hex(image: bytes | bytearray, *, sla: int = 0x0000_00C1) -> str:
    """Encode a 64 KiB image as sparse I32HEX, omitting all-zero 16-byte rows (incl. 0xE660..0xFFFB)."""
    assert len(image) == fw.FIRMWARE_IMAGE_SIZE
    lines = [_ihex_line(0x04, 0x0000, b"\x00\x00")]
    # Always emit vector row 0x0000..0x0010, non-zero rows below 0xFFFC, and exact 4B CS1 footer @ 0xFFFC
    for addr in range(0, 0xFFF0, 16):
        chunk = bytes(image[addr : addr + 16])
        if addr == 0 or any(chunk):
            lines.append(_ihex_line(0x00, addr, chunk))
    if any(image[0xFFF0:0xFFFC]):
        lines.append(_ihex_line(0x00, 0xFFF0, bytes(image[0xFFF0:0xFFFC])))
    lines.append(_ihex_line(0x00, 0xFFFC, bytes(image[0xFFFC:0x10000])))
    lines.append(_ihex_line(0x05, 0x0000, struct.pack(">I", sla)))
    lines.append(_ihex_line(0x01, 0x0000, b""))
    return "\r\n".join(lines) + "\r\n"


def make_synthetic_pkzip(
    hex_text: str,
    *,
    fw_name_in_ini: str = "SN32F240B_32.hex",
    member_path: str = "Settings\\FWFiles\\SN32F240B_32.hex",
    check_cmd: str = "AA42895AFF7162CC",
) -> bytes:
    ini_text = (
        "[UISettings]\r\n"
        f"CheckDeviceCmd={check_cmd}\r\n"
        "[SpecialPID0]\r\n"
        "VID=0x0C45\r\n"
        "PID=0x8006\r\n"
        "ChipName=SN32F24xB\r\n"
        f"FWName={fw_name_in_ini}\r\n"
    )
    ini_bytes = b"\xff\xfe" + ini_text.encode("utf-16-le")
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("Settings\\UISettings.ini", ini_bytes)
        zf.writestr(member_path, hex_text.encode("ascii"))
    return buf.getvalue()


def make_synthetic_pe_exe(
    zip_bytes: bytes,
    *,
    enc_flag: bytes = b"\x00",
    pe64: bool = False,
) -> bytes:
    """Build a minimal bounds-valid PE32 (0x010B) or PE32+ (0x020B) containing .rsrc RT_RCDATA/4011 & 4012."""
    e_lfanew = 0x80
    rsrc_rva = 0x2000
    rsrc_raw_ptr = 0x200

    # 3-level .rsrc layout:
    # +0x00: Root dir (1 ID entry: RT_RCDATA=10 -> +0x18)            [24 B]
    # +0x18: Type dir (2 ID entries: 4011 -> +0x38, 4012 -> +0x50)   [32 B]
    # +0x38: Name 4011 lang dir (1 ID entry: 0x0409 -> data +0x68)   [24 B]
    # +0x50: Name 4012 lang dir (1 ID entry: 0x0409 -> data +0x78)   [24 B]
    # +0x68: DataEntry 4011 (16 B) -> payload @ +0x88
    # +0x78: DataEntry 4012 (16 B) -> payload @ +0x88 + aligned(len(zip_bytes))
    data_4011_rel = 0x88
    data_4012_rel = data_4011_rel + ((len(zip_bytes) + 3) & ~3)
    rsrc_tree = bytearray(data_4012_rel + len(enc_flag))

    # Root dir @ +0x00
    struct.pack_into("<HH", rsrc_tree, 0x00 + 12, 0, 1)
    struct.pack_into("<II", rsrc_tree, 0x00 + 16, fw.RT_RCDATA, 0x80000000 | 0x18)
    # Type dir @ +0x18
    struct.pack_into("<HH", rsrc_tree, 0x18 + 12, 0, 2)
    struct.pack_into("<II", rsrc_tree, 0x18 + 16, fw.RES_ID_PACKAGE_ZIP, 0x80000000 | 0x38)
    struct.pack_into("<II", rsrc_tree, 0x18 + 24, fw.RES_ID_ENCRYPTION_FLAG, 0x80000000 | 0x50)
    # Lang dir for 4011 @ +0x38
    struct.pack_into("<HH", rsrc_tree, 0x38 + 12, 0, 1)
    struct.pack_into("<II", rsrc_tree, 0x38 + 16, 0x0409, 0x68)
    # Lang dir for 4012 @ +0x50
    struct.pack_into("<HH", rsrc_tree, 0x50 + 12, 0, 1)
    struct.pack_into("<II", rsrc_tree, 0x50 + 16, 0x0409, 0x78)
    # IMAGE_RESOURCE_DATA_ENTRY 4011 @ +0x68 & 4012 @ +0x78
    struct.pack_into("<IIII", rsrc_tree, 0x68, rsrc_rva + data_4011_rel, len(zip_bytes), 0, 0)
    struct.pack_into("<IIII", rsrc_tree, 0x78, rsrc_rva + data_4012_rel, len(enc_flag), 0, 0)

    rsrc_tree[data_4011_rel : data_4011_rel + len(zip_bytes)] = zip_bytes
    rsrc_tree[data_4012_rel : data_4012_rel + len(enc_flag)] = enc_flag
    rsrc_vsize = len(rsrc_tree)
    while len(rsrc_tree) % 0x200:
        rsrc_tree.append(0)
    rsrc_raw_size = len(rsrc_tree)

    opt_size = 240 if pe64 else 224
    opt = bytearray(opt_size)
    struct.pack_into("<H", opt, 0, 0x020B if pe64 else 0x010B)
    num_rva_off, dd_off = (108, 112) if pe64 else (92, 96)
    struct.pack_into("<I", opt, num_rva_off, 16)
    struct.pack_into("<II", opt, dd_off + 16, rsrc_rva, rsrc_vsize)

    coff = struct.pack("<HHIIIHH", 0x8664 if pe64 else 0x014C, 1, 0, 0, 0, opt_size, 0x0102)
    sec = bytearray(40)
    sec[0:5] = b".rsrc"
    struct.pack_into("<IIII", sec, 8, rsrc_vsize, rsrc_rva, rsrc_raw_size, rsrc_raw_ptr)

    exe = bytearray(rsrc_raw_ptr + rsrc_raw_size)
    exe[0:2] = b"MZ"
    struct.pack_into("<I", exe, 0x3C, e_lfanew)
    pos = e_lfanew
    exe[pos : pos + 4] = b"PE\x00\x00"
    pos += 4
    exe[pos : pos + len(coff)] = coff
    pos += len(coff)
    exe[pos : pos + len(opt)] = opt
    pos += len(opt)
    exe[pos : pos + len(sec)] = sec
    exe[rsrc_raw_ptr : rsrc_raw_ptr + rsrc_raw_size] = rsrc_tree
    return bytes(exe)


def _create_fake_sysfs_hidraw(
    sysfs_root: pathlib.Path,
    hidraw_name: str,
    *,
    vid_pid: str = VID_PID,
    iface: str = "00",
    rdesc: bytes | None = None,
    bcd_device_hex: str | None = "0182",
) -> pathlib.Path:
    usb_dev = sysfs_root / "devices" / f"usb_{hidraw_name}"
    usb_iface = usb_dev / f"1-1:1.{iface}"
    hid_dev = usb_iface / f"0003:{vid_pid}.0001"
    hid_dev.mkdir(parents=True, exist_ok=True)
    (hid_dev / "uevent").write_text(
        f"DRIVER=hid-generic\nHID_ID=0003:{vid_pid}\n", encoding="utf-8"
    )
    (usb_iface / "bInterfaceNumber").write_text(f"{iface}\n", encoding="utf-8")
    if bcd_device_hex is not None:
        (usb_dev / "bcdDevice").write_text(f"{bcd_device_hex}\n", encoding="utf-8")
    if rdesc is not None:
        (hid_dev / "report_descriptor").write_bytes(rdesc)
    hidraw_dir = sysfs_root / "class" / "hidraw" / hidraw_name
    hidraw_dir.mkdir(parents=True, exist_ok=True)
    os.symlink(hid_dev, hidraw_dir / "device")
    return hidraw_dir


def _make_79b_rdesc() -> bytes:
    buf = bytearray(79)
    buf[59:62] = b"\x2a\xff\x00"
    return bytes(buf)


# ---------------------------------------------------------------------------
# Tests: Protocol 04 05, dual-PID discovery, and re-entrant hid_lock (SR-11)
# ---------------------------------------------------------------------------


class TestProtocolDeviceInfoDiscoveryAndLock(unittest.TestCase):
    def test_protocol_constants(self) -> None:
        self.assertEqual(PID_C989M_ALT, 0x8009)
        self.assertEqual(PID_SONIX_BOOTROM, 0x7040)
        self.assertEqual(OP_READ_DEVICE_INFO, 0x05)
        self.assertEqual(DEVICE_INFO_CHUNKS, 2)
        self.assertEqual(DEVICE_INFO_HEADER, b"\x40\x30\x00\x00")

    def test_hidraw_read_device_info_happy_path_mismatch_and_sysfs_fallback(self) -> None:
        block = build_device_info_block(0x0182)
        exp_sum = checksum16(block)
        session_ack = b"\x04\x18\x00\x01".ljust(64, b"\x00")
        verify_ack = (b"\x04\x02\x00\x01" + struct.pack("<H", exp_sum)).ljust(64, b"\x00")

        with tempfile.TemporaryDirectory() as tmp:
            sysfs = pathlib.Path(tmp) / "sys"
            _create_fake_sysfs_hidraw(
                sysfs, "hidraw2", rdesc=_make_79b_rdesc(), bcd_device_hex="0182"
            )
            lock_env = {
                "C989M_LOCK_FILE": str(pathlib.Path(tmp) / "t.lock"),
                "C989M_LOCK_HELD": "",
            }
            responses = [session_ack, block[:64], block[64:], verify_ack]
            sent: list[bytes] = []

            def fake_ioctl(_fd: int, req: int, buf: bytearray, _m: bool = True) -> int:
                if req == HIDIOCSFEATURE_65:
                    sent.append(bytes(buf[1:]))
                elif req == HIDIOCGFEATURE_65:
                    buf[0] = 0
                    buf[1:65] = responses.pop(0)
                return len(buf)

            dev = HidrawDevice(99, "/dev/hidraw2")
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_ioctl), \
                 mock.patch("c989m.protocol.time.sleep"), \
                 mock.patch("c989m.protocol.read_usb_bcd_device", return_value=0x0182):
                info = dev.read_device_info()

            self.assertEqual(info.vid, VID_SONIX)
            self.assertEqual(info.pid, PID_C989M)
            self.assertEqual(info.bcd_version, 0x0182)
            self.assertEqual(info.bcd_version_str, "1.82")
            self.assertEqual(info.usb_bcd_device, 0x0182)
            self.assertFalse(info.usb_bcd_mismatch)
            self.assertEqual(info.source, "04 05")
            self.assertEqual(sent[1][:9], bytes([0x04, 0x05, 0, 0, 0, 0, 0, 0, 2]))

            # Fallback to sysfs bcdDevice when 04 05 NACKs
            nack = bytes([0x04, 0x05, 0x00, 0xFF]).ljust(64, b"\x00")
            responses = [session_ack, nack]
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_ioctl), \
                 mock.patch("c989m.protocol.time.sleep"), \
                 mock.patch("c989m.protocol.read_usb_bcd_device", return_value=0x0182):
                fb = dev.read_device_info()
            self.assertEqual(fb.source, "bcdDevice")
            self.assertEqual(fb.bcd_version, 0x0182)

            # Without sysfs bcdDevice, bad 04 02 checksum raises RuntimeError
            bad_verify = (b"\x04\x02\x00\x01" + struct.pack("<H", exp_sum ^ 0xFFFF)).ljust(64, b"\x00")
            responses = [session_ack, block[:64], block[64:], bad_verify]
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_ioctl), \
                 mock.patch("c989m.protocol.time.sleep"), \
                 mock.patch("c989m.protocol.read_usb_bcd_device", return_value=None):
                with self.assertRaises(RuntimeError):
                    dev.read_device_info()

    def test_dual_pid_discovery_prefers_runtime_and_detects_bootrom_7040(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            sysfs = pathlib.Path(tmp) / "sys"
            # Only BootROM 0c45:7040 present (if01 ignored, if00 selected)
            _create_fake_sysfs_hidraw(
                sysfs, "hidraw1", vid_pid=VID_PID_BOOTROM, iface="01", bcd_device_hex=None
            )
            _create_fake_sysfs_hidraw(
                sysfs, "hidraw2", vid_pid=VID_PID_BOOTROM, iface="00", bcd_device_hex=None
            )
            self.assertEqual(find_bootrom_hidraw_if0(str(sysfs)), "/dev/hidraw2")
            disc_boot = discover_c989m_device(str(sysfs))
            self.assertEqual(disc_boot.mode, MODE_BOOTROM)
            self.assertEqual(disc_boot.pid, PID_SONIX_BOOTROM)
            self.assertEqual(disc_boot.path, "/dev/hidraw2")

            # Add runtime 0c45:8006 on hidraw4 -> runtime wins
            _create_fake_sysfs_hidraw(
                sysfs, "hidraw4", vid_pid=VID_PID, iface="00", rdesc=_make_79b_rdesc(), bcd_device_hex="0182"
            )
            disc_rt = discover_c989m_device(str(sysfs))
            self.assertEqual(disc_rt.mode, MODE_RUNTIME)
            self.assertEqual(disc_rt.pid, PID_C989M)
            self.assertEqual(disc_rt.path, "/dev/hidraw4")
            self.assertEqual(disc_rt.usb_bcd_device, 0x0182)

        with tempfile.TemporaryDirectory() as empty_tmp:
            with self.assertRaises(RuntimeError):
                discover_c989m_device(str(pathlib.Path(empty_tmp) / "sys"))

    def test_reentrant_transaction_spanning_hid_lock_sr11(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            lock_file = pathlib.Path(tmp) / "c989mctl.lock"
            with mock.patch.dict(os.environ, {"C989M_LOCK_HELD": ""}, clear=False):
                self.assertFalse(hid_lock_held(str(lock_file)))
                with hid_lock(str(lock_file), timeout=1.0):
                    self.assertTrue(hid_lock_held(str(lock_file)))

                    # Independent file description sees lock held
                    probe_fd = os.open(str(lock_file), os.O_RDWR)
                    try:
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(probe_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)

                        # Nested hid_lock in same thread does NOT deadlock AND does NOT drop outer flock on exit!
                        with hid_lock(str(lock_file), timeout=0.05):
                            self.assertTrue(hid_lock_held(str(lock_file)))

                        self.assertTrue(hid_lock_held(str(lock_file)))
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(probe_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    finally:
                        os.close(probe_fd)

                # Once outer hid_lock exits, flock is released cleanly
                self.assertFalse(hid_lock_held(str(lock_file)))
                probe_fd2 = os.open(str(lock_file), os.O_RDWR)
                try:
                    fcntl.flock(probe_fd2, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    fcntl.flock(probe_fd2, fcntl.LOCK_UN)
                finally:
                    os.close(probe_fd2)


# ---------------------------------------------------------------------------
# Tests: PE32 / PE32+ / PKZIP / I32HEX (0x00 vs 0xFF trap) & SR-7 validator
# ---------------------------------------------------------------------------


class TestFirmwareContainersAndSr7(unittest.TestCase):
    def test_synthetic_pe32_pe64_zip_i32hex_and_bin_parity_and_0x00_vs_0xff_trap(self) -> None:
        raw_bin = bytes(make_synthetic_64k_image())
        hex_text = encode_sparse_i32hex(raw_bin)
        zip_bytes = make_synthetic_pkzip(hex_text)
        pe32_bytes = make_synthetic_pe_exe(zip_bytes, pe64=False)
        pe64_bytes = make_synthetic_pe_exe(zip_bytes, pe64=True)

        insp_bin, img_bin = fw.inspect_firmware_bytes(raw_bin)
        insp_hex, img_hex = fw.inspect_firmware_bytes(hex_text.encode("ascii"))
        insp_exe, img_exe = fw.inspect_firmware_bytes(pe32_bytes)
        insp_exe64, img_exe64 = fw.inspect_firmware_bytes(pe64_bytes)

        for insp in (insp_bin, insp_hex, insp_exe, insp_exe64):
            self.assertTrue(insp.valid, f"Unexpected SR-7 errors: {insp.errors}")
            self.assertEqual(insp.bcd_version, 0x0182)
            self.assertEqual(insp.bcd_version_str, "1.82")
            self.assertEqual(insp.chip_name, "SN32F248B")

        self.assertEqual(insp_bin.container_format, "raw_bin")
        self.assertEqual(insp_hex.container_format, "intel_hex")
        self.assertEqual(insp_exe.container_format, "pe32_exe")
        self.assertEqual(insp_exe.source_member, "Settings\\FWFiles\\SN32F240B_32.hex")
        self.assertEqual(insp_exe.start_linear_address, 0x0000_00C1)

        # Byte-for-byte, SHA-256, and halfword_checksum16 parity across .bin, .hex, PE32, and PE32+
        self.assertEqual(img_bin, raw_bin)
        self.assertEqual(img_hex, raw_bin)
        self.assertEqual(img_exe, raw_bin)
        self.assertEqual(img_exe64, raw_bin)
        self.assertEqual(insp_bin.sha256, insp_exe.sha256)
        self.assertEqual(insp_bin.halfword_checksum16, insp_exe.halfword_checksum16)

        # 0x00 vs 0xFF gap-fill trap: filling unpopulated 0xE660..0xFFFB with 0xFF changes halfword sum!
        ff_trap = bytearray(raw_bin)
        ff_trap[0xE660:0xFFFC] = b"\xff" * (0xFFFC - 0xE660)
        self.assertEqual(raw_bin[0xE660:0xFFFC], b"\x00" * (0xFFFC - 0xE660))
        sum_00 = fw.halfword_checksum16(raw_bin)
        sum_ff = fw.halfword_checksum16(ff_trap)
        self.assertNotEqual(sum_00, sum_ff)
        gap_halfwords = (0xFFFC - 0xE660) // 2  # 3,278 halfwords of 0xFFFF == -1 mod 65536
        self.assertEqual((sum_00 - gap_halfwords) & 0xFFFF, sum_ff)

    def test_rejects_encrypted_pe_corrupt_zip_crc_oversize_zip_and_bad_i32hex(self) -> None:
        raw_bin = bytes(make_synthetic_64k_image())
        hex_text = encode_sparse_i32hex(raw_bin)
        zip_bytes = make_synthetic_pkzip(hex_text)

        # RT_RCDATA/4012 != 0x00 -> EncryptedContainerError
        enc_exe = make_synthetic_pe_exe(zip_bytes, enc_flag=b"\x01")
        with self.assertRaises(fw.EncryptedContainerError):
            fw.inspect_firmware_bytes(enc_exe)

        # Truncated PE header -> PeParseError
        with self.assertRaises(fw.PeParseError):
            fw.inspect_firmware_bytes(b"MZ" + b"\x00" * 16)

        # Corrupt ZIP payload byte -> CRC-32 mismatch -> ZipExtractError
        bad_zip = bytearray(zip_bytes)
        pk_data_idx = zip_bytes.index(b"Settings\\FWFiles\\SN32F240B_32.hex") + 40
        bad_zip[pk_data_idx] ^= 0xFF
        with self.assertRaises(fw.ZipExtractError):
            fw.inspect_firmware_bytes(make_synthetic_pe_exe(bytes(bad_zip)))

        # > 4 MiB ZIP entry -> ZipExtractError
        huge_buf = io.BytesIO()
        with zipfile.ZipFile(huge_buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("Settings\\FWFiles\\SN32F240B_32.hex", b":00" * (fw.MAX_ZIP_ENTRY_BYTES // 2))
        with self.assertRaises(fw.ZipExtractError):
            fw.inspect_firmware_bytes(make_synthetic_pe_exe(huge_buf.getvalue()))

        # I32HEX errors: missing ':', bad checksum, segment 0x02/0x03, >64K overflow, data after EOF, missing EOF
        with self.assertRaises(fw.IntelHexError):
            fw.decode_i32hex_64k("00000001FF\n")
        with self.assertRaises(fw.IntelHexError):
            fw.decode_i32hex_64k(":040000001122334400\n:00000001FF\n")
        with self.assertRaises(fw.IntelHexError):
            fw.decode_i32hex_64k(_ihex_line(0x02, 0, b"\x00\x00") + "\n:00000001FF\n")
        with self.assertRaises(fw.IntelHexError):
            fw.decode_i32hex_64k(_ihex_line(0x03, 0, b"\x00\x00\x00\x00") + "\n:00000001FF\n")
        with self.assertRaises(fw.HexAddressOverflowError):
            fw.decode_i32hex_64k(
                _ihex_line(0x04, 0, b"\x00\x01")
                + "\n"
                + _ihex_line(0x00, 0x0000, b"\x11\x22")
                + "\n:00000001FF\n"
            )
        with self.assertRaises(fw.IntelHexError):
            fw.decode_i32hex_64k(
                _ihex_line(0x00, 0, b"\x00") + "\n:00000001FF\n" + _ihex_line(0x00, 1, b"\x00")
            )
        with self.assertRaises(fw.IntelHexError):
            fw.decode_i32hex_64k(_ihex_line(0x00, 0, b"\x11\x22"))
        with self.assertRaises(fw.IntelHexError):
            fw.decode_i32hex_64k(":00000001FF\n")

    def test_all_six_sr7_checks_and_allow_custom_firmware(self) -> None:
        base = make_synthetic_64k_image()

        # Sibling PID 0c45:8009 is accepted by SR-7.3
        alt = make_synthetic_64k_image(pid=PID_C989M_ALT)
        self.assertTrue(fw.validate_firmware_image(alt).valid)

        # SR-7.1: wrong byte length
        r1 = fw.validate_firmware_image(base[:-1])
        self.assertFalse(r1.valid)
        self.assertTrue(any("SR-7.1" in e for e in r1.errors))

        # SR-7.2: unaligned Initial_SP and even Reset_Handler
        bad_sp = bytearray(base)
        struct.pack_into("<I", bad_sp, 0, 0x2000_1659)
        r2a = fw.validate_firmware_image(bad_sp)
        self.assertFalse(r2a.valid)
        self.assertFalse(r2a.vectors_ok)

        bad_rst = bytearray(base)
        struct.pack_into("<I", bad_rst, 4, 0x0000_5B40)
        r2b = fw.validate_firmware_image(bad_rst)
        self.assertFalse(r2b.valid)
        self.assertFalse(r2b.vectors_ok)

        # SR-7.3: foreign USB PID & 0x9000 BCD disagreement
        bad_pid = bytearray(base)
        struct.pack_into("<H", bad_pid, 0x5EF2 + 10, 0x9999)
        r3a = fw.validate_firmware_image(bad_pid)
        self.assertFalse(r3a.valid)
        self.assertFalse(r3a.descriptor_ok)

        bad_9000 = bytearray(base)
        struct.pack_into("<H", bad_9000, 0x9008, 0x0109)
        r3b = fw.validate_firmware_image(bad_9000)
        self.assertFalse(r3b.valid)
        self.assertFalse(r3b.descriptor_ok)

        # SR-7.4: missing OEM Enter-ISP magic
        bad_magic = bytearray(base)
        bad_magic[0x149C:0x14A4] = b"\x00" * 8
        r4 = fw.validate_firmware_image(bad_magic)
        self.assertFalse(r4.valid)
        self.assertFalse(r4.enter_isp_magic_ok)

        # SR-7.5: missing any of the 6 factory table tails (blocked unless allow_custom_firmware=True)
        for off in fw.FACTORY_TABLE_TAIL_OFFSETS:
            with self.subTest(tail_offset=hex(off)):
                no_tail = bytearray(base)
                no_tail[off : off + 2] = b"\x00\x00"
                r5_strict = fw.validate_firmware_image(no_tail, allow_custom_firmware=False)
                self.assertFalse(r5_strict.valid)
                self.assertFalse(r5_strict.factory_tails_ok)

                r5_custom = fw.validate_firmware_image(no_tail, allow_custom_firmware=True)
                self.assertTrue(r5_custom.valid)
                self.assertFalse(r5_custom.factory_tails_ok)
                self.assertTrue(any("SR-7.5" in w for w in r5_custom.warnings))

        # SR-7.6: missing CS1 55 55 AA AA footer @ 0xFFFC
        bad_cs1 = bytearray(base)
        bad_cs1[0xFFFC:0x10000] = b"\x00\x00\x00\x00"
        r6 = fw.validate_firmware_image(bad_cs1)
        self.assertFalse(r6.valid)
        self.assertFalse(r6.cs1_footer_ok)

    def test_inspect_json_field_parity(self) -> None:
        pe_bytes = make_synthetic_pe_exe(
            make_synthetic_pkzip(encode_sparse_i32hex(make_synthetic_64k_image()))
        )
        with tempfile.TemporaryDirectory() as tmp:
            exe_path = pathlib.Path(tmp) / "fw.exe"
            exe_path.write_bytes(pe_bytes)
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cli_main(["firmware", "inspect", "--json", str(exe_path)])
        self.assertEqual(rc, 0)
        data = json.loads(buf.getvalue())
        required_keys = {
            "valid",
            "container_format",
            "source_member",
            "chip_name",
            "image_size",
            "usb_vid",
            "usb_pid",
            "bcd_version",
            "bcd_version_str",
            "sha256",
            "halfword_checksum16",
            "initial_sp",
            "reset_handler",
            "start_linear_address",
            "vectors_ok",
            "descriptor_ok",
            "enter_isp_magic_ok",
            "factory_tails_ok",
            "cs1_footer_ok",
            "errors",
            "warnings",
        }
        self.assertEqual(set(data.keys()), required_keys)
        self.assertTrue(data["valid"])
        self.assertEqual(data["container_format"], "pe32_exe")
        self.assertEqual(data["chip_name"], "SN32F248B")
        self.assertEqual(data["bcd_version_str"], "1.82")


# ---------------------------------------------------------------------------
# Tests: Durable fsync backup (SR-9), DeferSignals & ISP state machine (SR-8..SR-11)
# ---------------------------------------------------------------------------


class TestBackupSignalsAndIspEngine(unittest.TestCase):
    def test_write_fw_backup_fsyncs_files_and_dirs_and_respects_xdg_state_home(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        tables = {name: bytes(dev.read_table(spec.read_op)) for name, spec in TABLES.items()}

        with tempfile.TemporaryDirectory() as tmp:
            abs_xdg = str(pathlib.Path(tmp) / "xdg_state")
            with mock.patch.dict(os.environ, {"XDG_STATE_HOME": abs_xdg}, clear=False):
                self.assertEqual(
                    fw.default_fw_backup_root(),
                    pathlib.Path(abs_xdg) / "c989m" / "fw-backups",
                )
            # Relative XDG_STATE_HOME is ignored per XDG spec
            with mock.patch.dict(os.environ, {"XDG_STATE_HOME": "relative/path"}, clear=False):
                self.assertTrue(fw.default_fw_backup_root().is_absolute())
                self.assertNotIn("relative/path", str(fw.default_fw_backup_root()))

            root = pathlib.Path(tmp) / "fw-backups"
            fixed_now = datetime.datetime(2026, 12, 20, 10, 55, 7)
            with mock.patch("c989m.firmware.os.fsync", wraps=os.fsync) as m_fsync:
                snap = fw.write_fw_backup(tables, root, now=fixed_now)
            self.assertEqual(snap.name, "20261220-105507")
            # 5 temp files + snapshot dir + root dir = 7 fsync calls
            self.assertGreaterEqual(m_fsync.call_count, 7)
            for name, spec in TABLES.items():
                self.assertEqual((snap / spec.filename).read_bytes(), tables[name])
            self.assertEqual(fw.latest_fw_backup(root), snap)

            # Corrupt table fails SR-3 before creating a new snapshot directory
            bad_tables = dict(tables)
            bad_tables["wheel"] = b"\x00" * 64
            with self.assertRaises(ValueError):
                fw.write_fw_backup(bad_tables, root, now=datetime.datetime(2026, 12, 20, 11, 0, 0))
            self.assertFalse((root / "20261220-110000").exists())

    def test_defer_signals_defers_sigint_until_exit(self) -> None:
        orig_int = signal.getsignal(signal.SIGINT)
        orig_term = signal.getsignal(signal.SIGTERM)
        reached_after_signal = False
        with self.assertRaises(KeyboardInterrupt):
            with fw.DeferSignals(signal.SIGINT, signal.SIGTERM):
                signal.raise_signal(signal.SIGINT)
                reached_after_signal = True
        self.assertTrue(reached_after_signal)
        self.assertIs(signal.getsignal(signal.SIGINT), orig_int)
        self.assertIs(signal.getsignal(signal.SIGTERM), orig_term)

    def test_hot_8006_update_preserves_custom_tables_and_holds_lock_across_reenum(self) -> None:
        img = bytes(make_synthetic_64k_image(bcd_version=0x0182))
        insp, _ = fw.inspect_firmware_bytes(img)
        self.assertTrue(insp.valid)

        # Customize user runtime tables (custom keymap + WASD lighting + wheel from backups/)
        pre_dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        expected_tables = {
            name: bytes(pre_dev.read_table(spec.read_op)) for name, spec in TABLES.items()
        }

        mock_isp = fw.MockIspDevice(MODE_RUNTIME, code_option=0xA5C3)
        post_holders: list[MemoryDevice] = []
        backup_existed_before_enter_isp: list[bool] = []

        with tempfile.TemporaryDirectory() as tmp:
            backup_root = pathlib.Path(tmp) / "fw-backups"
            lock_file = pathlib.Path(tmp) / "c989mctl.lock"

            orig_send = mock_isp.send_isp_feature

            def spy_send(data64: bytes, post_delay: float) -> None:
                if data64[:8] == fw.OEM_ENTER_ISP_MAGIC:
                    # SR-9: 5-table backup MUST already exist on disk before Enter-ISP magic!
                    snap = fw.latest_fw_backup(backup_root)
                    backup_existed_before_enter_isp.append(snap is not None)
                    # SR-11: outer hid_lock MUST be held during ISP transition!
                    self.assertTrue(hid_lock_held(str(lock_file)))
                orig_send(data64, post_delay)

            mock_isp.send_isp_feature = spy_send  # type: ignore[method-assign]

            def reopen_rt() -> MemoryDevice:
                self.assertTrue(hid_lock_held(str(lock_file)))
                rt = mock_isp.runtime_device()
                post_holders.append(rt)
                return rt

            hw = fw.FirmwareHardware(
                mode=MODE_RUNTIME,
                path="/dev/hidraw3",
                runtime_device=pre_dev,
                open_isp=lambda: mock_isp,
                reopen_runtime=reopen_rt,
            )
            phases_seen: list[str] = []
            with mock.patch.dict(os.environ, {"C989M_LOCK_HELD": ""}, clear=False):
                report = fw.run_firmware_update(
                    img,
                    insp,
                    hw,
                    fw.FirmwareUpdateOptions(backup_root=backup_root),
                    on_progress=lambda ph, _d, _t: phases_seen.append(ph),
                    sleep=lambda _s: None,
                    lock_cm=lambda: hid_lock(str(lock_file), timeout=1.0),
                )

            self.assertEqual(backup_existed_before_enter_isp, [True])
            self.assertEqual(mock_isp.opcodes, [0x01, 0x03, 0x05, 0x07])
            self.assertEqual(mock_isp.code_option, 0xA5C3)
            self.assertEqual(mock_isp.cs_cmd, 0x5A5A)
            self.assertEqual(mock_isp.pages_received, 1024)
            self.assertEqual(bytes(mock_isp.flash), img)
            self.assertTrue(all(d >= 0.008 for d in mock_isp.delays[4:1028]))
            self.assertEqual(report.pages_written, 1024)
            self.assertEqual(report.verified_version, 0x0182)
            self.assertIsNotNone(report.backup_dir)
            self.assertEqual(len(post_holders), 1)
            post_dev = post_holders[0]
            for name, spec in TABLES.items():
                self.assertEqual(bytes(post_dev.read_table(spec.read_op)), expected_tables[name])

    def test_hot_8006_handle_drop_reopens_7040_and_factory_defaults_skips_restore(self) -> None:
        img = bytes(make_synthetic_64k_image(bcd_version=0x0182))
        insp, _ = fw.inspect_firmware_bytes(img)
        pre_dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        mock_isp = fw.MockIspDevice(MODE_RUNTIME, drop_handle_after_enter=True)
        post_holders: list[MemoryDevice] = []

        with tempfile.TemporaryDirectory() as tmp:
            backup_root = pathlib.Path(tmp) / "fw-backups"
            hw = fw.FirmwareHardware(
                mode=MODE_RUNTIME,
                path="/dev/hidraw3",
                runtime_device=pre_dev,
                open_isp=lambda: mock_isp,
                reopen_runtime=lambda: (post_holders.append(mock_isp.runtime_device()) or post_holders[-1]),
            )
            report = fw.run_firmware_update(
                img,
                insp,
                hw,
                fw.FirmwareUpdateOptions(factory_defaults=True, backup_root=backup_root),
                sleep=lambda _s: None,
                lock_cm=contextlib.nullcontext,
            )
            self.assertEqual(mock_isp.reopen_count, 1)
            # SR-9: pre-flash disk backup is STILL written even with --factory-defaults!
            self.assertIsNotNone(report.backup_dir)
            assert report.backup_dir is not None
            self.assertTrue((report.backup_dir / "top_0x10.bin").is_file())
            self.assertEqual(report.restored_tables, [])
            # Post-reboot device still has factory blank top layer (no overrides restored)
            self.assertEqual(post_holders[0].writes, [])

    def test_cold_7040_bootrom_recovery_and_restore_from_dir(self) -> None:
        img = bytes(make_synthetic_64k_image(bcd_version=0x0182))
        insp, _ = fw.inspect_firmware_bytes(img)
        mock_isp = fw.MockIspDevice(MODE_BOOTROM)
        post_holders: list[MemoryDevice] = []

        hw = fw.FirmwareHardware(
            mode=MODE_BOOTROM,
            path="/dev/hidraw6",
            runtime_device=None,
            open_isp=lambda: mock_isp,
            reopen_runtime=lambda: (post_holders.append(mock_isp.runtime_device()) or post_holders[-1]),
        )
        report = fw.run_firmware_update(
            img,
            insp,
            hw,
            fw.FirmwareUpdateOptions(restore_from=BACKUPS_DIR),
            sleep=lambda _s: None,
            lock_cm=contextlib.nullcontext,
        )
        self.assertNotIn("enter_isp", mock_isp.events)
        self.assertEqual(mock_isp.opcodes, [0x01, 0x03, 0x05, 0x07])
        self.assertEqual(report.verified_version, 0x0182)
        for name, spec in TABLES.items():
            self.assertEqual(
                bytes(post_holders[0].read_table(spec.read_op)),
                (BACKUPS_DIR / spec.filename).read_bytes(),
            )

    def test_sr8_pre_erase_gates_sr10_hold_in_bootrom_without_0x07_and_retry(self) -> None:
        img = bytes(make_synthetic_64k_image(bcd_version=0x0182))
        insp, _ = fw.inspect_firmware_bytes(img)

        # SR-8.2a: wrong Chip ID aborts BEFORE 0x05 mass-erase
        bad_chip = fw.MockIspDevice(MODE_BOOTROM, wrong_chip_id=0x0000_0240)
        hw_chip = fw.FirmwareHardware(
            mode=MODE_BOOTROM,
            path="/dev/hidraw6",
            runtime_device=None,
            open_isp=lambda: bad_chip,
            reopen_runtime=bad_chip.runtime_device,
        )
        with self.assertRaises(fw.ChipIdMismatchError):
            fw.run_firmware_update(img, insp, hw_chip, sleep=lambda _s: None, lock_cm=contextlib.nullcontext)
        self.assertEqual(bad_chip.opcodes, [0x01])
        self.assertFalse(bad_chip.sent_reboot())

        # SR-8.2b: security == 0xAA55 aborts BEFORE 0x05 mass-erase
        locked = fw.MockIspDevice(MODE_BOOTROM, locked_security_aa55=True)
        hw_lock = fw.FirmwareHardware(
            mode=MODE_BOOTROM,
            path="/dev/hidraw6",
            runtime_device=None,
            open_isp=lambda: locked,
            reopen_runtime=locked.runtime_device,
        )
        with self.assertRaises(fw.SecurityLockedError):
            fw.run_firmware_update(img, insp, hw_lock, sleep=lambda _s: None, lock_cm=contextlib.nullcontext)
        self.assertEqual(locked.opcodes, [0x01])
        self.assertFalse(locked.sent_reboot())

        # SR-10a: erase NACK withholds 0x07
        nack_isp = fw.MockIspDevice(MODE_BOOTROM, erase_nack=True)
        hw_nack = fw.FirmwareHardware(
            mode=MODE_BOOTROM,
            path="/dev/hidraw6",
            runtime_device=None,
            open_isp=lambda: nack_isp,
            reopen_runtime=nack_isp.runtime_device,
        )
        with self.assertRaises(fw.HeldInBootRomError):
            fw.run_firmware_update(img, insp, hw_nack, sleep=lambda _s: None, lock_cm=contextlib.nullcontext)
        self.assertFalse(nack_isp.sent_reboot())
        self.assertTrue(nack_isp.in_bootrom)

        # SR-10b: mid-stream chunk failure withholds 0x07
        chunk_isp = fw.MockIspDevice(MODE_BOOTROM, fail_at_chunk=512)
        hw_chunk = fw.FirmwareHardware(
            mode=MODE_BOOTROM,
            path="/dev/hidraw6",
            runtime_device=None,
            open_isp=lambda: chunk_isp,
            reopen_runtime=chunk_isp.runtime_device,
        )
        with self.assertRaises(fw.HeldInBootRomError):
            fw.run_firmware_update(img, insp, hw_chunk, sleep=lambda _s: None, lock_cm=contextlib.nullcontext)
        self.assertFalse(chunk_isp.sent_reboot())
        self.assertTrue(chunk_isp.in_bootrom)

        # SR-10c: completion checksum mismatch withholds 0x07, leaves MCU in BootROM, and retry succeeds!
        retry_isp = fw.MockIspDevice(MODE_RUNTIME, corrupt_completion_checksum=True)
        pre_dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        with tempfile.TemporaryDirectory() as tmp:
            backup_root = pathlib.Path(tmp) / "fw-backups"
            hw_retry = fw.FirmwareHardware(
                mode=MODE_RUNTIME,
                path="/dev/hidraw3",
                runtime_device=pre_dev,
                open_isp=lambda: retry_isp,
                reopen_runtime=retry_isp.runtime_device,
            )
            with self.assertRaises(fw.HeldInBootRomError) as ctx:
                fw.run_firmware_update(
                    img,
                    insp,
                    hw_retry,
                    fw.FirmwareUpdateOptions(backup_root=backup_root),
                    sleep=lambda _s: None,
                    lock_cm=contextlib.nullcontext,
                )
            self.assertFalse(retry_isp.sent_reboot())
            self.assertTrue(retry_isp.in_bootrom)
            saved_backup = ctx.exception.backup_dir
            self.assertIsNotNone(saved_backup)

            # Clear transient fault and retry directly in BootROM restoring saved_backup
            retry_isp.closed = False
            retry_isp.corrupt_completion_checksum = False
            retry_isp.initial_mode = MODE_BOOTROM
            hw_boot = fw.FirmwareHardware(
                mode=MODE_BOOTROM,
                path="/dev/hidraw6",
                runtime_device=None,
                open_isp=lambda: retry_isp,
                reopen_runtime=retry_isp.runtime_device,
            )
            rep = fw.run_firmware_update(
                img,
                insp,
                hw_boot,
                fw.FirmwareUpdateOptions(restore_from=saved_backup),
                sleep=lambda _s: None,
                lock_cm=contextlib.nullcontext,
            )
            self.assertTrue(retry_isp.sent_reboot())
            self.assertEqual(rep.verified_version, 0x0182)

    def test_dry_run_sends_zero_isp_packets_and_writes_zero_files(self) -> None:
        img = bytes(make_synthetic_64k_image(bcd_version=0x0182))
        insp, _ = fw.inspect_firmware_bytes(img)
        pre_dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        mock_isp = fw.MockIspDevice(MODE_RUNTIME)

        with tempfile.TemporaryDirectory() as tmp:
            backup_root = pathlib.Path(tmp) / "fw-backups"
            hw = fw.FirmwareHardware(
                mode=MODE_RUNTIME,
                path="/dev/hidraw3",
                runtime_device=pre_dev,
                open_isp=lambda: mock_isp,
                reopen_runtime=mock_isp.runtime_device,
            )
            rep = fw.run_firmware_update(
                img,
                insp,
                hw,
                fw.FirmwareUpdateOptions(dry_run=True, backup_root=backup_root),
                sleep=lambda _s: None,
                lock_cm=contextlib.nullcontext,
            )
            self.assertTrue(rep.simulated)
            self.assertEqual(rep.pages_written, 0)
            self.assertIsNone(rep.backup_dir)
            self.assertFalse(backup_root.exists())
            self.assertEqual(mock_isp.sent, [])


# ---------------------------------------------------------------------------
# Auto-detected optional local C989_FW_Upgrade_V1.82.exe vector check
# ---------------------------------------------------------------------------


class TestOptionalLocalV182ExeVector(unittest.TestCase):
    def test_local_v182_vendor_exe_if_present(self) -> None:
        env_exe = os.environ.get("C989M_V182_EXE", "")
        exe_path = pathlib.Path(env_exe) if env_exe else (REPO_ROOT / "C989_FW_Upgrade_V1.82.exe")
        if not exe_path.is_file():
            self.skipTest(f"{exe_path} not present locally (clean skip on public CI)")

        raw = exe_path.read_bytes()
        flag = fw.extract_pe_rcdata(raw, fw.RES_ID_ENCRYPTION_FLAG)
        zip_blob = fw.extract_pe_rcdata(raw, fw.RES_ID_PACKAGE_ZIP)
        self.assertEqual(flag, b"\x00")
        self.assertEqual(len(zip_blob), 77_579)

        with zipfile.ZipFile(io.BytesIO(zip_blob)) as zf:
            hex_raw = zf.read("Settings\\FWFiles\\SN32F240B_32.hex")
        self.assertEqual(len(hex_raw), 165_959)
        self.assertEqual(zlib.crc32(hex_raw) & 0xFFFFFFFF, 0x1AC14E3C)

        insp, image = fw.inspect_firmware_bytes(raw)
        self.assertTrue(insp.valid, f"SR-7 errors on genuine v1.82: {insp.errors}")
        assert image is not None
        self.assertEqual(insp.container_format, "pe32_exe")
        self.assertEqual(insp.source_member, "Settings\\FWFiles\\SN32F240B_32.hex")
        self.assertEqual(insp.chip_name, "SN32F248B")
        self.assertEqual(insp.image_size, 65_536)
        self.assertEqual(insp.usb_vid, 0x0C45)
        self.assertEqual(insp.usb_pid, 0x8006)
        self.assertEqual(insp.bcd_version, 0x0182)
        self.assertEqual(insp.bcd_version_str, "1.82")
        self.assertEqual(insp.initial_sp, 0x2000_1658)
        self.assertEqual(insp.reset_handler, 0x0000_5B41)
        self.assertEqual(insp.start_linear_address, 0x0000_00C1)
        self.assertEqual(insp.halfword_checksum16, 0x7855)
        self.assertEqual(
            insp.sha256,
            "f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d",
        )

        # Verify 0xFF gap-fill trap on genuine SN32F240B_32.hex yields 0x6B87 instead of 0x7855!
        ff_image = bytearray(image)
        ff_image[0xE660:0xFFFC] = b"\xff" * (0xFFFC - 0xE660)
        self.assertEqual(fw.halfword_checksum16(ff_image), 0x6B87)


if __name__ == "__main__":
    unittest.main()
