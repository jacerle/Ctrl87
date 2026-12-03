#!/usr/bin/env python3
"""Automated regression test for ABIN entry-point validation in tools/abin.py and tools/xloader.py.

Ensures that wrapping or flashing an open-firmware image with `_start` (0x10002052) instead of `_entry` (0x10002040)
is rejected immediately, while valid open-firmware images (0x10002040) and vendor images (0x10002180) are accepted.
"""
import pathlib
import struct
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import abin  # noqa: E402
import xloader  # noqa: E402


def make_open_payload(size=0x200):
    buf = bytearray(size)
    # `_entry` starts with `th.icache.iall` (0x0100000B) at payload offset 0 (0x10002040).
    struct.pack_into("<I", buf, 0x00, abin.TH_ICACHE_IALL)
    # `_start` sits 0x12 bytes later (`csrci mstatus, 8`).
    struct.pack_into("<I", buf, 0x12, 0x30047073)
    return bytes(buf)


def main():
    payload = make_open_payload()

    # 1. Valid open-firmware entry point (0x10002040) must succeed.
    good = abin.wrap(payload, entry=0x10002040, load=0x10002000, boot_ver=2, pad=0x1000)
    assert not abin.check_abin(good), abin.check_abin(good)
    assert not abin.check_entry(good), abin.check_entry(good)

    # 2. Wrapping with `_start` (0x10002052) instead of `_entry` must fail.
    try:
        abin.wrap(payload, entry=0x10002052, load=0x10002000, boot_ver=2, pad=0x1000)
    except ValueError as e:
        assert "skips the _entry trampoline" in str(e), f"unexpected error: {e}"
    else:
        raise AssertionError("abin.wrap unexpectedly accepted _start (0x10002052)!")

    # 3. A pre-built ABIN image with entry patched to 0x10002052 must be rejected by both check_entry and xloader.
    bad = bytearray(good)
    struct.pack_into("<I", bad, 0x14, 0x10002052)
    bad = abin.seal(bad)
    assert not abin.check_abin(bad)
    assert abin.check_entry(bad), "check_entry failed to reject 0x10002052"
    try:
        xloader.write_session(None, lambda *_: None, 0x2000, bytes(bad), lambda: True)
    except xloader.ProtocolError as e:
        assert "refusing to flash invalid ABIN image" in str(e), f"unexpected error: {e}"
    else:
        raise AssertionError("xloader.write_session unexpectedly accepted bad entry point!")


    # 3b. `restore_session` on a 1 MiB image containing a bad ABIN in bank A must reject before touching USB.
    full = bytearray(b"\xff" * 0x100000)
    full[0x2000:0x2000 + len(bad)] = bad
    try:
        xloader.restore_session(None, lambda *_: None, bytes(full), 0x2000, 0x70000, lambda: True)
    except xloader.ProtocolError as e:
        assert "refusing to restore invalid ABIN" in str(e), f"unexpected error: {e}"
    else:
        raise AssertionError("xloader.restore_session unexpectedly accepted bad entry point!")
    # 4. Vendor-style image (does not start with th.icache.iall; entry 0x10002180) must still pass.
    vendor_payload = bytearray(0x300)
    struct.pack_into("<I", vendor_payload, 0x140, 0x1000C197)
    vendor = abin.wrap(bytes(vendor_payload), entry=0x10002180, load=0x10002000, boot_ver=1, pad=0x1000)
    assert not abin.check_entry(vendor), abin.check_entry(vendor)

    # 5. If a built image exists in work/fwbuild/ctrl87-rmk-abin.bin, verify it too.
    built = ROOT / "work/fwbuild/ctrl87-rmk-abin.bin"
    if built.exists():
        img = built.read_bytes()
        assert not abin.check_abin(img), abin.check_abin(img)
        assert not abin.check_entry(img), abin.check_entry(img)

    print("test-abin-entry: OK")


if __name__ == "__main__":
    main()
