#!/usr/bin/env python3
"""Offline tests for tools/xloader.py against a simulated Sagitta stage 2 (no hardware needed).

The fake device follows the stage-2 handlers as disassembled (docs/xloader-protocol.md): download
erases every 4 KiB sector the range touches before it sends READY, and programming can only clear
bits, as on NOR flash.
  python3 tools/test_xloader.py
"""

import os
import struct
import sys
import unittest
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import xloader  # noqa: E402

SIZE = xloader.FLASH_SIZE


class FakeStage2:
    def __init__(self, flash, fail_unlock=False):
        self.flash = bytearray(flash)
        self.fail_unlock = fail_unlock
        self.commands = []
        self.rx = bytearray()
        self.out = bytearray()
        self.gen = self._shell()
        self.need = next(self.gen)

    def feed(self, data):
        self.rx += data
        while len(self.rx) >= self.need:
            chunk = bytes(self.rx[:self.need])
            del self.rx[:self.need]
            self.need = self.gen.send(chunk)

    def _fail(self, reason):
        self.out += b"FAIL" + bytes([len(reason)]) + reason

    def _shell(self):
        while True:
            n = (yield 1)[0]
            line = (yield n).decode()
            self.commands.append(line)
            name, off, length, each = line.split()
            off, length, each = int(off), int(length), int(each)
            if name == "dump":
                self.out += b"READY"
                crc = 0
                for pos in range(off, off + length, each):
                    data = bytes(self.flash[pos:min(pos + each, off + length)])
                    self.out += b"START" + data + b"FINSH"
                    crc = zlib.crc32(data, crc)
                got = struct.unpack("<I", (yield 4))[0]
                self.out += b"SUCC" if got == crc else b"FAIL\x10data crc failed!"
            elif name == "download":
                if self.fail_unlock:
                    self._fail(b"unlock write protect error!")
                    continue
                for s in range(off & ~0xFFF, off + length, 0x1000):
                    self.flash[s:s + 0x1000] = b"\xff" * 0x1000
                self.out += b"READY"
                crc = 0
                for pos in range(off, off + length, each):
                    n = min(each, off + length - pos)
                    self.out += b"START"
                    data = yield n
                    for i, b in enumerate(data):
                        self.flash[pos + i] &= b
                    crc = zlib.crc32(data, crc)
                    self.out += b"FINSH"
                got = struct.unpack("<I", (yield 4))[0]
                if got == crc:
                    self.out += b"SUCC"
                else:
                    self._fail(b"check crc failed")


class FakeStage1:
    """Stage 1's DOWNLOAD_STAGE2 handler (0x10000798): load address, length, byte sum and chunk size, then GOON and
    one chunk at a time into SRAM, then SUCC if the byte sum matches."""

    def __init__(self):
        self.sram = {}
        self.rx = bytearray()
        self.out = bytearray()
        self.gen = self._run()
        self.need = next(self.gen)

    feed = FakeStage2.feed

    def _run(self):
        name = (yield (yield 1)[0]).decode()
        assert name == "DOWNLOAD_STAGE2", name
        self.out += b"ACK"
        load, length, byte_sum, chunk = struct.unpack("<IIII", (yield 16))
        data = bytearray()
        while len(data) < length:
            self.out += b"GOON"
            data += yield min(chunk, length - len(data))
        self.sram[load] = bytes(data)
        self.out += b"SUCC" if sum(data) & 0xFFFFFFFF == byte_sum else b"FAIL\x04csum"
        while True:
            yield 1


class FakeUsb(xloader.Usb):
    def __init__(self, dev):
        self.dev = dev
        self.rx = bytearray()
        self.log = lambda msg: None

    def write(self, data, timeout_ms=5000, quiet=False):
        self.dev.feed(bytes(data))

    def _fill(self, timeout_ms):
        n = len(self.dev.out)
        self.rx += self.dev.out
        self.dev.out.clear()
        return n


def image_with(base, changes):
    img = bytearray(base)
    for off, data in changes:
        img[off:off + len(data)] = data
    return bytes(img)


class XloaderTest(unittest.TestCase):
    def setUp(self):
        self.base = image_with(b"\xff" * SIZE, [(0x0, b"BINH" * 0x400), (0x2000, os.urandom(0x4000)),
                                                (0xEE000, os.urandom(0x2000))])
        self.log = lambda msg: None

    def session(self, flash, **kw):
        dev = FakeStage2(flash, **kw)
        return dev, FakeUsb(dev)

    def test_write_programs_sector_and_verifies(self):
        dev, u = self.session(self.base)
        pattern = bytes(range(256)) * 16
        xloader.write_session(u, self.log, 0xD0000, pattern, lambda: True)
        self.assertEqual(bytes(dev.flash), image_with(self.base, [(0xD0000, pattern)]))
        self.assertIn("cleared boot mode 3", xloader.leave_hint(u))
        self.assertIn("No download", xloader.leave_hint(FakeUsb(dev)))

    def test_restore_rewrites_only_differing_sectors(self):
        current = image_with(self.base, [(0xD0010, b"\x00" * 4), (0xD1FF0, b"\x00" * 32), (0xEF000, b"\x12" * 3)])
        dev, u = self.session(current)
        runs = xloader.restore_session(u, self.log, self.base, 0, SIZE, lambda: True)
        self.assertEqual(runs, [(0xD0000, 0x3000), (0xEF000, 0x1000)])
        self.assertEqual(bytes(dev.flash), self.base)
        self.assertEqual([c.split()[0] for c in dev.commands], ["dump", "download", "download", "dump"])

    def test_restore_refuses_boot_area_without_flag(self):
        current = image_with(self.base, [(0x1000, b"BENV")])
        dev, u = self.session(current)
        with self.assertRaises(ValueError):
            xloader.restore_session(u, self.log, self.base, 0, SIZE, lambda: True)
        self.assertEqual(bytes(dev.flash), current)
        self.assertEqual(len(dev.commands), 1)

    def test_unaligned_write_is_refused(self):
        for off, length in ((0xD0010, 0x1000), (0xD0000, 0x800)):
            with self.assertRaises(ValueError):
                xloader.check_write_range(off, length)

    def test_device_failure_reason_is_reported(self):
        dev, u = self.session(self.base, fail_unlock=True)
        with self.assertRaisesRegex(xloader.ProtocolError, "unlock write protect error"):
            xloader.write_session(u, self.log, 0xD0000, b"\0" * 0x1000, lambda: True)
        self.assertEqual(bytes(dev.flash), self.base)

    def test_small_flash_bounds_writes(self):
        small = 0x40000
        xloader.check_write_range(0x3F000, 0x1000, flash_size=small)
        with self.assertRaises(ValueError):
            xloader.check_write_range(0x40000, 0x1000, flash_size=small)
        with self.assertRaises(ValueError):  # the keyboard default still allows 1 MiB, no more
            xloader.check_write_range(0x100000, 0x1000)
        xloader.check_write_range(0xFF000, 0x1000)

    def test_restore_small_flash_and_size_mismatch(self):
        small = 0x40000
        base = self.base[:small]
        dev, u = self.session(image_with(base, [(0x3E010, b"\x00" * 4)]))
        runs = xloader.restore_session(u, self.log, base, 0, small, lambda: True, flash_size=small)
        self.assertEqual(runs, [(0x3E000, 0x1000)])
        self.assertEqual(bytes(dev.flash), base)
        dev, u = self.session(base)
        with self.assertRaises(ValueError):  # a 256 KiB image against the default 1 MiB flash
            xloader.restore_session(u, self.log, base, 0, small, lambda: True)
        self.assertEqual(dev.commands, [])

    def test_ram_image_goes_to_the_stage1_jump_target(self):
        dev = FakeStage1()
        image = os.urandom(0x12345)  # more than one 64 KiB chunk
        xloader.download_stage2(FakeUsb(dev), self.log, xloader.RAM_LOAD, image)
        self.assertEqual(dev.sram, {0x20002980: image})

    def test_ram_image_limits(self):
        xloader.check_ram_image(b"\x0b\x00\x00\x01" * ((0x20011DB0 - 0x20002980) // 4))
        for bad in (b"", b"\0" * (0x20011DB0 - 0x20002980 + 4), b"ABIN" + bytes(0x100)):
            with self.assertRaises(ValueError):
                xloader.check_ram_image(bad)


if __name__ == "__main__":
    unittest.main()
