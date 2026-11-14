#!/usr/bin/env python3
"""Offline tests for tools/abin.py with synthetic images (no vendor files needed).
  python3 tools/test_abin.py
"""

import os
import struct
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import abin  # noqa: E402


def make_abin(payload, ver):
    hdr = bytearray(abin.HDR)
    hdr[:4] = abin.ABIN_MAGIC
    struct.pack_into("<I", hdr, 0x0C, len(payload))
    struct.pack_into("<I", hdr, 0x24, ver)
    return bytes(abin.seal(hdr + payload))


def make_flash(a, b):
    flash = bytearray(b"\xff" * 0x100000)
    benv = bytearray(0x1000)
    benv[:4] = abin.BENV_MAGIC
    struct.pack_into("<III", benv, 4, 1, 0x2000, 0x78000)
    struct.pack_into("<I", benv, 0xFFC, abin.zlib.crc32(benv[:0xFFC]))
    flash[0x1000:0x2000] = benv
    flash[0x2000:0x2000 + len(a)] = a
    flash[0x78000:0x78000 + len(b)] = b
    return flash


class AbinTest(unittest.TestCase):
    payload = b"\x13\x00\x00\x00" * 64 + b"\0Ctrl 87\0Ctrl 87 BT1\0" + b"\x08" * 11

    def test_build_patches_whole_string_and_reseals(self):
        img, changes = abin.build(make_abin(self.payload, 7), 2, [(b"Ctrl 87", b"C87-dev")], 0x1000)
        self.assertEqual(abin.check_abin(img), [])
        self.assertEqual(len(img) % 0x1000, 0)
        self.assertEqual(abin.word(img, 0x24), 2)
        self.assertIn(b"\0C87-dev\0Ctrl 87 BT1\0", img)
        self.assertEqual(len(changes), 1)

    def test_check_detects_corruption(self):
        img = bytearray(make_abin(self.payload, 1))
        img[0x50] ^= 1
        self.assertEqual(abin.check_abin(img), ["payload CRC-32 mismatch"])

    def test_select_mirrors_bootloader(self):
        a0, a2, b1 = make_abin(self.payload, 0), make_abin(self.payload, 2), make_abin(self.payload, 1)
        self.assertEqual(abin.select(make_flash(a0, b1))[0], "B")
        self.assertEqual(abin.select(make_flash(a2, b1))[0], "A")
        self.assertEqual(abin.select(make_flash(b1, b1))[0], "A")  # tie goes to A
        broken = bytearray(a2)
        broken[0x60] ^= 1
        self.assertEqual(abin.select(make_flash(broken, b1))[0], "B")
        flash = make_flash(a2, b1)
        flash[0x1000] = 0
        self.assertIsNone(abin.select(flash)[0])

    def test_wrap_builds_sram_image_that_boots_in_bank_a(self):
        img = abin.wrap(b"\x13\x00\x00\x00" * 5, 0x10002040, 0x10002000, 2, 0x1000)
        self.assertEqual(abin.check_abin(img), [])
        self.assertEqual(len(img), 0x1000)
        self.assertEqual(abin.word(img, 0x0C), 0x20)  # payload padded to 16 bytes
        self.assertEqual(abin.word(img, 0x1C), 0x60)  # copy = header + payload
        self.assertEqual((abin.word(img, 0x14), abin.word(img, 0x18), abin.word(img, 0x20)), (0x10002040, 0, 0x10002000))
        self.assertEqual(abin.select(make_flash(img, make_abin(self.payload, 1)))[0], "A")

    def test_wrap_copies_only_the_sram_part(self):
        payload = b"\x13\x00\x00\x00" * 8 + b"\0" * 0x28000 + b"\x01" * 0x20  # SRAM part, gap, XIP part
        img = abin.wrap(payload, 0x10002040, 0x10002000, 2, 0x1000, copy_end=0x10002059)
        self.assertEqual(abin.check_abin(img), [])
        self.assertEqual(abin.word(img, 0x1C), 0x60)  # header + SRAM part, rounded up to 16
        self.assertEqual(abin.word(img, 0x0C), len(payload))
        with self.assertRaises(ValueError):
            abin.wrap(payload, 0x10002040, 0x10002000, 2, 0, copy_end=0x10002000)

    def test_wrap_rejects_bad_entry_and_oversize(self):
        with self.assertRaises(ValueError):
            abin.wrap(b"\0" * 16, 0x10002000 + 0x60, 0x10002000, 2, 0)
        with self.assertRaises(ValueError):
            abin.wrap(b"\0" * 0x30000, 0x10002040, 0x10002000, 2, 0)


if __name__ == "__main__":
    unittest.main()
