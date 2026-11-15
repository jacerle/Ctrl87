#!/usr/bin/env python3
"""Compare the key-scan block's set-up in our firmware (firmware/src/kscan.rs, M3's `scan hw`) with the vendor firmware's,
both run in tools/emu-vendor.py. Offline only: nothing is sent to a device.

OURS_TRACE is an emu-vendor.py trace of our keyboard firmware switching to the block (tools/build-firmware.sh m3 makes it:
M3 with SCAN_SELFTEST poked, --trace with the ranges in TRACE); fw 1.13 is run here from VENDOR_KBD_DUMP (the keyboard's
dump with 1.13 in bank A, work/emu-vendor/kbd-113-bankA.bin) with the same ranges. Up to each firmware's block enable
(the first write of +0x28 with bit 0 set) it compares:
- the block's register writes (0xB0800000-0xB0802000), in order: equal, except the 4 DMA buffer addresses (ours are
  elsewhere in SRAM; they must be 32-byte aligned SRAM offsets) and +0x103C (the bus clock in MHz, from the CPU clock:
  fw 1.13's run reports 80, our firmware stays at 24 MHz in the emulator);
- the writes of clock ID 0x17's register 0xB06000E8, in order;
- the values the 23 matrix pads (0xB0730100 + 4 pin), their two pinmux registers each and 0xB0700010 have then.

  work/venv/bin/python tools/compare-kscan.py work/fwbuild/emu-m3-kscan.txt work/emu-vendor/kbd-113-bankA.bin
"""
import argparse
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
BLOCK, BLOCK_END = 0xB0800000, 0xB0802000
CLOCK = 0xB06000E8
PADS, PINMUX_EXT, PINMUX_FUNC, SYS_PAD_CTRL = 0xB0730100, 0xB0900000, 0xB0910000, 0xB0700010
TRACE = "b0800000-b0802000,b0730100-b07301b4,b0900000-b09000b4,b0910000-b09100b4,b0700010-b0700014,b06000e8-b06000ec"
PINS = [38, 37, 34, 32, 31, 30, 29] + [16, 11, 10, 14, 15, 26, 27, 28, 18, 19, 20, 21, 13, 12, 1, 0]
VENDOR = ["--jedec", "856014", "--efuse", "128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613",
          "--set", "0xA8000014=0x101", "--time-scale", "20", "--max-insns", "300000", "--trace", TRACE]


def until_enable(text):
    """The traced writes up to and including the block enable."""
    out = []
    for a, v in re.findall(r" W (0x[0-9a-f]+) = (0x[0-9a-f]+)", text):
        a, v = int(a, 16), int(v, 16)
        out.append((a, v))
        if a == BLOCK + 0x28 and v & 1:
            return out
    sys.exit("kscan comparison: no block enable (+0x28 bit 0) in the trace")


def block(seq):
    """The block's writes, with the buffer addresses and the bus clock replaced by a placeholder (checked here)."""
    out = []
    for a, v in seq:
        if not BLOCK <= a < BLOCK_END:
            continue
        if a in [BLOCK + 0x1018 + 8 * i for i in range(4)]:
            if v & 0x1F or v >= 0x40000:
                sys.exit(f"kscan comparison: DMA buffer address {v:#x} at {a:#x} is not a 32-byte aligned SRAM offset")
            v = "buffer"
        elif a == BLOCK + 0x103C:
            v = "bus MHz"
        out.append((a, v))
    return out


def state(seq):
    regs = [PADS + 4 * p for p in PINS] + [PINMUX_EXT + 4 * p for p in PINS] + [PINMUX_FUNC + 4 * p for p in PINS]
    last = dict(seq)
    return {a: last.get(a, 0) for a in regs + [SYS_PAD_CTRL]}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("ours", help="emu-vendor.py trace of our firmware with --trace " + TRACE)
    ap.add_argument("dump", help="the keyboard's dump with vendor firmware 1.13 in bank A")
    args = ap.parse_args()
    ours = until_enable(open(args.ours).read())
    vendor_text = subprocess.run([sys.executable, "-W", "ignore", os.path.join(HERE, "emu-vendor.py"), args.dump]
                                 + VENDOR, capture_output=True, text=True, check=True).stdout
    vendor = until_enable(vendor_text)
    for name, v, o in [("block register", block(vendor), block(ours)),
                       ("clock 0xb06000e8", [w for w in vendor if w[0] == CLOCK], [w for w in ours if w[0] == CLOCK])]:
        for i, (a, b) in enumerate(zip(v, o)):
            if a != b:
                sys.exit(f"kscan comparison: {name} write {i} differs: vendor {a[0]:#x} = {a[1]}, ours {b[0]:#x} = {b[1]}")
        if len(v) != len(o):
            sys.exit(f"kscan comparison: {len(v)} vendor {name} writes, {len(o)} ours")
    sv, so = state(vendor), state(ours)
    diff = [f"{a:#x}: vendor {sv[a]:#x}, ours {so[a]:#x}" for a in sv if sv[a] != so[a]]
    if diff:
        sys.exit("kscan comparison: pads or pinmux differ at the block enable:\n  " + "\n  ".join(diff))
    print(f"kscan comparison: the block's set-up ({len(block(ours))} writes) and clock ID 0x17 "
          f"({sum(1 for w in ours if w[0] == CLOCK)} writes) equal fw 1.13's in order and value (buffer addresses and "
          f"bus MHz aside); pads, pinmux and 0xB0700010 equal at the enable")


if __name__ == "__main__":
    main()
