"""Unit tests for c989m.protocol locking, sysfs discovery/verification, NACK, and write gates."""

from __future__ import annotations

import errno
import fcntl
import os
import pathlib
import stat
import struct
import tempfile
import threading
import time
import unittest
from unittest import mock

from c989m.protocol import (
    DEVICE_INFO_CHUNKS,
    HIDIOCGFEATURE_65,
    HIDIOCSFEATURE_65,
    HidrawDevice,
    MemoryDevice,
    OP_READ_DEVICE_INFO,
    TABLES,
    VID_PID,
    _is_valid_if00_rdesc,
    atomic_write_bytes,
    atomic_write_text,
    build_device_info_block,
    checksum16,
    default_lock_path,
    find_hidraw_if0,
    hid_lock,
    verify_hidraw_device,
)

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
BACKUPS_DIR = REPO_ROOT / "backups"


def _make_rdesc(sig: bytes = b"\x2a\x65\x00", length: int = 79) -> bytes:
    buf = bytearray(length)
    if length >= 62 and len(sig) == 3:
        buf[59:62] = sig
    return bytes(buf)


def _create_fake_hidraw(
    sysfs_root: pathlib.Path,
    hidraw_name: str,
    *,
    vid_pid: str = VID_PID,
    iface: str = "00",
    rdesc: bytes | None = None,
    create_iface: bool = True,
) -> pathlib.Path:
    usb_iface = sysfs_root / "devices" / f"usb_{hidraw_name}" / f"1-1:1.{iface}"
    hid_dev = usb_iface / f"0003:{vid_pid}.0001"
    hid_dev.mkdir(parents=True, exist_ok=True)
    (hid_dev / "uevent").write_text(
        f"DRIVER=hid-generic\nHID_ID=0003:{vid_pid}\nHID_NAME=SONiX USB-Keyboard\n",
        encoding="utf-8",
    )
    if create_iface:
        (usb_iface / "bInterfaceNumber").write_text(f"{iface}\n", encoding="utf-8")
    if rdesc is not None:
        (hid_dev / "report_descriptor").write_bytes(rdesc)

    hidraw_dir = sysfs_root / "class" / "hidraw" / hidraw_name
    hidraw_dir.mkdir(parents=True, exist_ok=True)
    os.symlink(hid_dev, hidraw_dir / "device")
    return hidraw_dir


class _FakeSonixIoctl:
    """Fake fcntl.ioctl responder simulating SONiX HID Feature Reports."""

    def __init__(self, responses: list[bytes]) -> None:
        self._responses = list(responses)
        self.sent: list[bytes] = []

    def __call__(self, _fd: int, req: int, buf: bytearray, _mutate: bool = True) -> int:
        if req == HIDIOCSFEATURE_65:
            self.sent.append(bytes(buf[1:]))
            return len(buf)
        if req == HIDIOCGFEATURE_65:
            if not self._responses:
                raise AssertionError("Unexpected HIDIOCGFEATURE_65 read with no queued response")
            resp = self._responses.pop(0)
            assert len(resp) == 64
            buf[0] = 0x00
            buf[1:65] = resp
            return len(buf)
        raise AssertionError(f"Unexpected ioctl request: 0x{req:x}")


def _pkt(*head: int) -> bytes:
    return bytes(head).ljust(64, b"\x00")


class TestDescriptorAndDiscovery(unittest.TestCase):
    def test_is_valid_if00_rdesc(self) -> None:
        self.assertTrue(_is_valid_if00_rdesc(_make_rdesc(b"\x2a\x65\x00", 79)))
        self.assertTrue(_is_valid_if00_rdesc(_make_rdesc(b"\x2a\xff\x00", 79)))
        self.assertFalse(_is_valid_if00_rdesc(_make_rdesc(b"\x2a\x66\x00", 79)))
        self.assertFalse(_is_valid_if00_rdesc(_make_rdesc(b"\x2a\x65\x00", 78)))
        self.assertFalse(_is_valid_if00_rdesc(_make_rdesc(b"\x2a\x65\x00", 80)))

    def test_find_hidraw_if0_numeric_sort_and_rdesc_and_oserror_resilience(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            sysfs = pathlib.Path(tmp) / "sys"
            # Disappearing / broken hidraw0 entry (dangling symlink to uevent) must not crash scan
            broken_dev = sysfs / "class" / "hidraw" / "hidraw0" / "device"
            broken_dev.mkdir(parents=True, exist_ok=True)
            os.symlink(sysfs / "does-not-exist", broken_dev / "uevent")

            # Wrong descriptor on hidraw1 (same generic SONiX VID:PID & if00, but not 79B C989M)
            _create_fake_hidraw(sysfs, "hidraw1", iface="00", rdesc=b"\x05\x01" * 32)
            # Wrong interface on hidraw2 (if01)
            _create_fake_hidraw(sysfs, "hidraw2", iface="01", rdesc=_make_rdesc(b"\x2a\x65\x00"))
            # Valid C989M on hidraw10 (lexicographically before hidraw3!)
            _create_fake_hidraw(sysfs, "hidraw10", iface="00", rdesc=_make_rdesc(b"\x2a\xff\x00"))
            # Valid C989M on hidraw3 (numerically before hidraw10!)
            _create_fake_hidraw(sysfs, "hidraw3", iface="00", rdesc=_make_rdesc(b"\x2a\x65\x00"))

            self.assertEqual(find_hidraw_if0(sysfs_root=str(sysfs)), "/dev/hidraw3")

    def test_find_hidraw_if0_raises_when_only_non_matching_boards_exist(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            sysfs = pathlib.Path(tmp) / "sys"
            _create_fake_hidraw(sysfs, "hidraw1", vid_pid="00001234:00005678", iface="00")
            _create_fake_hidraw(sysfs, "hidraw2", iface="00", rdesc=_make_rdesc(b"\x2a\x66\x00"))
            with self.assertRaises(RuntimeError):
                find_hidraw_if0(sysfs_root=str(sysfs))

    def test_verify_hidraw_device_accepts_valid_and_rejects_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            sysfs = pathlib.Path(tmp) / "sys"
            _create_fake_hidraw(sysfs, "hidraw4", iface="00", rdesc=_make_rdesc(b"\x2a\x65\x00"))
            _create_fake_hidraw(sysfs, "hidraw5", iface="00", rdesc=_make_rdesc(b"\x2a\xff\x00"))
            _create_fake_hidraw(sysfs, "hidraw6", iface="01", rdesc=_make_rdesc(b"\x2a\x65\x00"))
            _create_fake_hidraw(sysfs, "hidraw7", vid_pid="00001111:00002222", iface="00")
            _create_fake_hidraw(sysfs, "hidraw8", iface="00", rdesc=b"\x00" * 64)

            verify_hidraw_device("/dev/hidraw4", sysfs_root=str(sysfs))
            verify_hidraw_device("/dev/hidraw5", sysfs_root=str(sysfs))

            for bad_path in ("/dev/hidraw6", "/dev/hidraw7", "/dev/hidraw8", "/dev/hidraw99", "/tmp/not_hidraw"):
                with self.subTest(bad_path=bad_path):
                    with self.assertRaises(ValueError) as ctx:
                        verify_hidraw_device(bad_path, sysfs_root=str(sysfs))
                    self.assertIn("--force-device", str(ctx.exception))

    def test_hidraw_open_enforces_verification_unless_force_device(self) -> None:
        with mock.patch("c989m.protocol.verify_hidraw_device", side_effect=ValueError("bad --force-device")) as m_ver:
            with mock.patch("c989m.protocol.os.open") as m_open:
                with self.assertRaises(ValueError):
                    HidrawDevice.open("/dev/hidraw99", force_device=False)
                m_ver.assert_called_once_with("/dev/hidraw99")
                m_open.assert_not_called()

        with mock.patch("c989m.protocol.verify_hidraw_device") as m_ver:
            with mock.patch("c989m.protocol.os.open", return_value=42) as m_open:
                dev = HidrawDevice.open("/dev/hidraw99", force_device=True)
                self.assertEqual(dev.fd, 42)
                self.assertEqual(dev.path, "/dev/hidraw99")
                m_ver.assert_not_called()
                m_open.assert_called_once_with("/dev/hidraw99", os.O_RDWR)


class TestHidLockAndAtomicWrite(unittest.TestCase):
    def test_default_lock_path_precedence(self) -> None:
        with mock.patch.dict(
            os.environ,
            {"C989M_LOCK_FILE": "/custom/my.lock", "XDG_RUNTIME_DIR": "/run/user/999"},
            clear=False,
        ):
            self.assertEqual(default_lock_path(), "/custom/my.lock")

        with mock.patch.dict(
            os.environ,
            {"C989M_LOCK_FILE": "", "XDG_RUNTIME_DIR": "/run/user/999"},
            clear=False,
        ):
            self.assertEqual(default_lock_path(), "/run/user/999/c989mctl.lock")

        with mock.patch.dict(
            os.environ,
            {"C989M_LOCK_FILE": "", "XDG_RUNTIME_DIR": ""},
            clear=False,
        ):
            self.assertEqual(default_lock_path(), f"/tmp/c989mctl-{os.geteuid()}.lock")

    def test_hid_lock_timeout_concurrency_and_lock_held_bypass(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            lock_file = pathlib.Path(tmp) / "sub" / "c989mctl.lock"

            # First acquisition creates parent dir and lock file with 0600 permissions
            with mock.patch.dict(os.environ, {"C989M_LOCK_HELD": ""}, clear=False):
                with hid_lock(str(lock_file), timeout=1.0):
                    self.assertTrue(lock_file.is_file())
                    mode = stat.S_IMODE(lock_file.stat().st_mode)
                    self.assertEqual(mode, 0o600)

            # Hold lock externally on a separate open file description -> hid_lock times out
            ext_fd = os.open(str(lock_file), os.O_RDWR)
            try:
                fcntl.flock(ext_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)

                with mock.patch.dict(os.environ, {"C989M_LOCK_HELD": ""}, clear=False):
                    with self.assertRaises(TimeoutError):
                        with hid_lock(str(lock_file), timeout=0.08):
                            pass

                # C989M_LOCK_HELD=1 skips locking and does NOT deadlock
                with mock.patch.dict(os.environ, {"C989M_LOCK_HELD": "1"}, clear=False):
                    entered = False
                    with hid_lock(str(lock_file), timeout=0.05):
                        entered = True
                    self.assertTrue(entered)

                # Releasing external lock after 0.06s lets waiter acquire
                def _release() -> None:
                    time.sleep(0.06)
                    fcntl.flock(ext_fd, fcntl.LOCK_UN)

                t = threading.Thread(target=_release)
                t.start()
                try:
                    with mock.patch.dict(os.environ, {"C989M_LOCK_HELD": ""}, clear=False):
                        acquired = False
                        with hid_lock(str(lock_file), timeout=1.0):
                            acquired = True
                        self.assertTrue(acquired)
                finally:
                    t.join(timeout=2.0)
            finally:
                os.close(ext_fd)

    def test_hid_lock_rejects_symlink_with_o_nofollow(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            real_target = pathlib.Path(tmp) / "real.txt"
            real_target.write_text("keep", encoding="utf-8")
            link_path = pathlib.Path(tmp) / "link.lock"
            os.symlink(real_target, link_path)

            with mock.patch.dict(os.environ, {"C989M_LOCK_HELD": ""}, clear=False):
                with self.assertRaises(OSError) as ctx:
                    with hid_lock(str(link_path), timeout=0.1):
                        pass
                self.assertEqual(ctx.exception.errno, errno.ELOOP)

    def test_atomic_write_bytes_and_text_fsync_and_cleanup(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = pathlib.Path(tmp) / "nested" / "data.bin"
            with mock.patch("c989m.protocol.os.fsync", wraps=os.fsync) as m_fsync:
                atomic_write_bytes(target, b"hello-bytes")
                m_fsync.assert_called_once()
            self.assertEqual(target.read_bytes(), b"hello-bytes")

            atomic_write_text(target, "utf8-text")
            self.assertEqual(target.read_text(encoding="utf-8"), "utf8-text")

            # Failure during os.replace preserves existing file and cleans up temp file
            with mock.patch("c989m.protocol.os.replace", side_effect=OSError("disk full")):
                with self.assertRaises(OSError):
                    atomic_write_bytes(target, b"new-content")
            self.assertEqual(target.read_text(encoding="utf-8"), "utf8-text")
            self.assertEqual([p.name for p in target.parent.iterdir()], ["data.bin"])


class TestWriteValidationAndNack(unittest.TestCase):
    def test_memory_device_rejects_invalid_payloads_before_mutating(self) -> None:
        dev = MemoryDevice.from_backup_dir(BACKUPS_DIR)
        orig_lighting = bytes(dev.read_table(TABLES["lighting"].read_op))
        orig_wheel = bytes(dev.read_table(TABLES["wheel"].read_op))
        orig_top = bytes(dev.read_table(TABLES["top"].read_op))

        bad_lighting = bytearray(orig_lighting)
        bad_lighting[320] = 0xFF  # illegal non-zero padding
        with self.assertRaises(ValueError):
            dev.write_table(TABLES["lighting"].write_op, bytes(bad_lighting))
        self.assertEqual(bytes(dev.read_table(TABLES["lighting"].read_op)), orig_lighting)
        self.assertEqual(dev.writes, [])

        bad_wheel = bytearray(orig_wheel)
        bad_wheel[0] = 9  # out of 0..5 range
        with self.assertRaises(ValueError):
            dev.write_table(TABLES["wheel"].write_op, bytes(bad_wheel))
        self.assertEqual(bytes(dev.read_table(TABLES["wheel"].read_op)), orig_wheel)
        self.assertEqual(dev.writes, [])

        bad_top = bytearray(orig_top)
        bad_top[638:640] = b"\x00\x00"  # missing aa 55 tail
        with self.assertRaises(ValueError):
            dev.write_table(TABLES["top"].write_op, bytes(bad_top))
        self.assertEqual(bytes(dev.read_table(TABLES["top"].read_op)), orig_top)
        self.assertEqual(dev.writes, [])

    def test_hidraw_write_table_rejects_invalid_payload_before_session(self) -> None:
        bad_wheel = bytearray(64)
        bad_wheel[0] = 9
        bad_wheel[62:64] = b"\xaa\x55"

        dev = HidrawDevice(fd=99, path="/dev/hidraw0")
        with mock.patch("c989m.protocol.fcntl.ioctl") as m_ioctl:
            with self.assertRaises(ValueError) as ctx:
                dev.write_table(TABLES["wheel"].write_op, bytes(bad_wheel))
            self.assertIn("validation failed", str(ctx.exception))
            m_ioctl.assert_not_called()

    def test_hidraw_read_nack_tightened_vs_real_data(self) -> None:
        dev = HidrawDevice(fd=99, path="/dev/hidraw0")
        with tempfile.TemporaryDirectory() as tmp:
            lock_env = {"C989M_LOCK_FILE": str(pathlib.Path(tmp) / "test.lock"), "C989M_LOCK_HELD": ""}

            # 1) Genuine NACK packet: 04 16 00 ff followed by 60 zero bytes -> raises RuntimeError
            fake_nack = _FakeSonixIoctl([
                _pkt(0x04, 0x18, 0x00, 0x01),
                _pkt(0x04, 0x16, 0x00, 0xFF),
            ])
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_nack), \
                 mock.patch("c989m.protocol.time.sleep"):
                with self.assertRaises(RuntimeError) as ctx:
                    dev.read_table(0x16)
                self.assertIn("NACK", str(ctx.exception))

            # 2) Real settings table starting with 04 16 00 ff AND aa 55 tail -> NOT a false NACK!
            settings_payload = bytearray(64)
            settings_payload[0:4] = b"\x04\x16\x00\xff"
            settings_payload[62:64] = b"\xaa\x55"
            csum = checksum16(settings_payload)
            verify_pkt = bytearray(_pkt(0x04, 0x02, 0x00, 0x01))
            struct.pack_into("<H", verify_pkt, 4, csum)

            fake_ok = _FakeSonixIoctl([
                _pkt(0x04, 0x18, 0x00, 0x01),
                bytes(settings_payload),
                bytes(verify_pkt),
            ])
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_ok), \
                 mock.patch("c989m.protocol.time.sleep"):
                got = dev.read_table(0x16)
                self.assertEqual(bytes(got), bytes(settings_payload))

    def test_hidraw_write_table_happy_path_and_checksum_abort(self) -> None:
        wheel_bytes = (BACKUPS_DIR / TABLES["wheel"].filename).read_bytes()
        csum = checksum16(wheel_bytes)
        verify_ok = bytearray(_pkt(0x04, 0x02, 0x00, 0x01))
        struct.pack_into("<H", verify_ok, 4, csum)

        dev = HidrawDevice(fd=99, path="/dev/hidraw0")
        with tempfile.TemporaryDirectory() as tmp:
            lock_env = {"C989M_LOCK_FILE": str(pathlib.Path(tmp) / "test.lock"), "C989M_LOCK_HELD": ""}

            # Happy path commits 04 f0
            fake_ok = _FakeSonixIoctl([
                _pkt(0x04, 0x18, 0x00, 0x01),
                _pkt(0x04, 0x25, 0x00, 0x01),
                bytes(verify_ok),
                _pkt(0x04, 0xF0, 0x00, 0x01),
            ])
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_ok), \
                 mock.patch("c989m.protocol.time.sleep"):
                dev.write_table(0x25, wheel_bytes)
            self.assertEqual(fake_ok.sent[-1][:2], b"\x04\xf0")

            # Checksum mismatch aborts BEFORE 04 f0
            verify_bad = bytearray(_pkt(0x04, 0x02, 0x00, 0x01))
            struct.pack_into("<H", verify_bad, 4, (csum + 1) & 0xFFFF)
            fake_bad = _FakeSonixIoctl([
                _pkt(0x04, 0x18, 0x00, 0x01),
                _pkt(0x04, 0x25, 0x00, 0x01),
                bytes(verify_bad),
            ])
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_bad), \
                 mock.patch("c989m.protocol.time.sleep"):
                with self.assertRaises(RuntimeError) as ctx:
                    dev.write_table(0x25, wheel_bytes)
                self.assertIn("checksum mismatch", str(ctx.exception))
            self.assertFalse(any(p[:2] == b"\x04\xf0" for p in fake_bad.sent))

    def test_cold_boot_leading_ack_and_verify_echo_retry_on_tables_and_04_05(self) -> None:
        top_bytes = (BACKUPS_DIR / TABLES["top"].filename).read_bytes()
        top_chunks = [top_bytes[i * 64 : (i + 1) * 64] for i in range(10)]
        top_verify = bytearray(_pkt(0x04, 0x02, 0x00, 0x01))
        struct.pack_into("<H", top_verify, 4, checksum16(top_bytes))

        info_bytes = build_device_info_block(0x0182)
        info_chunks = [info_bytes[:64], info_bytes[64:128]]
        info_verify = bytearray(_pkt(0x04, 0x02, 0x00, 0x01))
        struct.pack_into("<H", info_verify, 4, checksum16(info_bytes))

        dev = HidrawDevice(fd=99, path="")
        with tempfile.TemporaryDirectory() as tmp:
            lock_env = {"C989M_LOCK_FILE": str(pathlib.Path(tmp) / "test.lock"), "C989M_LOCK_HELD": ""}

            # 1) Cold-boot 04 05 with leading ACK + 2 transient 04 02 00 00 echoes -> succeeds directly via 04 05
            fake_cold_info = _FakeSonixIoctl([
                _pkt(0x04, 0x18, 0x00, 0x01),
                _pkt(0x04, OP_READ_DEVICE_INFO, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, DEVICE_INFO_CHUNKS),
                *info_chunks,
                _pkt(0x04, 0x02, 0x00, 0x00),
                _pkt(0x04, 0x02, 0x00, 0x00),
                bytes(info_verify),
            ])
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_cold_info), \
                 mock.patch("c989m.protocol.time.sleep"):
                report = dev.read_device_info()
            self.assertEqual(report.bcd_version, 0x0182)
            self.assertEqual(report.source, "04 05")

            # 2) Cold-boot 04 10 (10 chunks) with leading ACK + 1 transient 04 02 00 00 echo -> reads all 10 real chunks
            fake_cold_top = _FakeSonixIoctl([
                _pkt(0x04, 0x18, 0x00, 0x01),
                _pkt(0x04, 0x10, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 10),
                *top_chunks,
                _pkt(0x04, 0x02, 0x00, 0x00),
                bytes(top_verify),
            ])
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_cold_top), \
                 mock.patch("c989m.protocol.time.sleep"):
                got_top = dev.read_table(0x10)
            self.assertEqual(bytes(got_top), top_bytes)

            # 3) 3+ consecutive 04 02 00 00 echoes exhaust retries and raise RuntimeError
            fake_stuck = _FakeSonixIoctl([
                _pkt(0x04, 0x18, 0x00, 0x01),
                *info_chunks,
                _pkt(0x04, 0x02, 0x00, 0x00),
                _pkt(0x04, 0x02, 0x00, 0x00),
                _pkt(0x04, 0x02, 0x00, 0x00),
            ])
            with mock.patch.dict(os.environ, lock_env, clear=False), \
                 mock.patch("c989m.protocol.fcntl.ioctl", side_effect=fake_stuck), \
                 mock.patch("c989m.protocol.time.sleep"):
                with self.assertRaises(RuntimeError) as ctx:
                    dev.read_device_info()
                self.assertIn("04 02", str(ctx.exception))


if __name__ == "__main__":
    unittest.main()
