#!/usr/bin/env python3
"""Offline smoke test of a firmware ABIN image in an emulator (Unicorn, RV32). Nothing is sent to the keyboard.

It loads the image like the bootloader (whole ABIN at 0x10002000, SRAM aliased at 0x1000/0x2000/0x3000_0000), starts
at the entry point, fakes the few peripheral behaviours the start-up waits for (DWC2 reset/flush bits, device mode),
and prints every peripheral register write in order. It fails if the code reaches the trap handler, runs into an
unmapped address, or never settles into its polling loop.

  work/venv/bin/python tools/emu-firmware.py work/fwbuild/ctrl87-m3-abin.bin --trap 0x300020a4
Needs `pip install unicorn` (use a venv, e.g. work/venv).
"""
import argparse
import ctypes
import struct
import sys

from unicorn import (UC_ARCH_RISCV, UC_HOOK_CODE, UC_HOOK_MEM_READ, UC_HOOK_MEM_UNMAPPED, UC_HOOK_MEM_WRITE,
                     UC_MODE_RISCV32, UC_PROT_ALL, Uc, UcError)
from unicorn.riscv_const import UC_RISCV_REG_MCYCLE, UC_RISCV_REG_PC, UC_RISCV_REG_SP

SRAM_SIZE = 0x40000
PERIPH = [(0xA0000000, 0x01000000), (0xB0000000, 0x06000000), (0xE0000000, 0x01000000)]
OTG = 0xB2000000
GRSTCTL, GINTSTS, GHWCFG1, GHWCFG2, GHWCFG3, GHWCFG4 = (OTG + 0x10, OTG + 0x14, OTG + 0x44, OTG + 0x48, OTG + 0x4C,
                                                    OTG + 0x50)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("image")
    ap.add_argument("--trap", type=lambda v: int(v, 0), required=True, help="address of the trap handler (_trap)")
    ap.add_argument("--max-insns", type=int, default=20_000_000)
    ap.add_argument("--bss-end", type=lambda v: int(v, 0),
                    help="end of .bss (__bss_end): report how much stack was left at the deepest point")
    ap.add_argument("--ghwcfg1", type=lambda v: int(v, 0), default=0x02AA9554,
                    help="endpoint directions to report (default: the keyboard's, IN 1-6, OUT 7-12)")
    ap.add_argument("--ghwcfg2", type=lambda v: int(v, 0), default=0x228F7152,
                    help="GHWCFG2 to report (default: the keyboard's, 12 device endpoints)")
    args = ap.parse_args()

    img = open(args.image, "rb").read()
    entry, copy, load = struct.unpack_from("<I", img, 0x14)[0], struct.unpack_from("<I", img, 0x1C)[0], \
        struct.unpack_from("<I", img, 0x20)[0]

    uc = Uc(UC_ARCH_RISCV, UC_MODE_RISCV32)
    sram = ctypes.create_string_buffer(SRAM_SIZE)
    for base in (0x10000000, 0x20000000, 0x30000000):
        uc.mem_map_ptr(base, SRAM_SIZE, UC_PROT_ALL, ctypes.addressof(sram))
    for base, size in PERIPH:
        uc.mem_map(base, size)
    uc.mem_write(load, img[:copy])
    # GPIO inputs: every line idles high (pulled up), so the matrix sees no key.
    uc.mem_write(0xB0200020, struct.pack("<I", 0xFFFFFFFF))
    uc.mem_write(0xB0201020, struct.pack("<I", 0xFFFFFFFF))
    uc.mem_write(GHWCFG1, struct.pack("<I", args.ghwcfg1))
    uc.mem_write(GHWCFG2, struct.pack("<I", args.ghwcfg2))
    # The keyboard's values (console `info`, 2026-11-13): 0x9C8 words of FIFO RAM.
    uc.mem_write(GHWCFG3, struct.pack("<I", 0x09C806E8))
    uc.mem_write(GHWCFG4, struct.pack("<I", 0xDA10BA20))

    writes, stats = [], {"gintsts_reads": 0, "insns": 0, "min_sp": 0xFFFFFFFF}

    def on_write(uc, access, addr, size, value, _):
        pc = uc.reg_read(UC_RISCV_REG_PC)
        if not (0x20000000 <= addr < 0x20000000 + SRAM_SIZE):
            writes.append((pc, addr, value))

    def on_read(uc, access, addr, size, value, _):
        if addr == GRSTCTL:  # AHB idle; reset and FIFO flushes complete at once
            v = struct.unpack("<I", uc.mem_read(GRSTCTL, 4))[0]
            uc.mem_write(GRSTCTL, struct.pack("<I", (v & ~0x31) | 0x80000000 | (0x20000000 if v & 1 else 0)))
        elif addr == GINTSTS:
            stats["gintsts_reads"] += 1
            uc.mem_write(GINTSTS, struct.pack("<I", 0))  # device mode, nothing pending

    def on_code(uc, addr, size, _):
        stats["insns"] += 1
        sp = uc.reg_read(UC_RISCV_REG_SP)
        if sp >= 0x20000000:  # once `_start` has set it
            stats["min_sp"] = min(stats["min_sp"], sp)
        if stats["insns"] % 64 == 0:  # let mcycle advance for the busy-wait delays
            uc.reg_write(UC_RISCV_REG_MCYCLE, uc.reg_read(UC_RISCV_REG_MCYCLE) + 64 * 50)
        if addr == args.trap:
            print(f"TRAP reached after {stats['insns']} instructions")
            uc.emu_stop()
        if stats["gintsts_reads"] > 2000:
            uc.emu_stop()

    def on_unmapped(uc, access, addr, size, value, _):
        print(f"UNMAPPED access {addr:#010x} at pc {uc.reg_read(UC_RISCV_REG_PC):#010x}")
        return False

    uc.hook_add(UC_HOOK_MEM_WRITE, on_write)
    uc.hook_add(UC_HOOK_MEM_READ, on_read)
    uc.hook_add(UC_HOOK_CODE, on_code)
    uc.hook_add(UC_HOOK_MEM_UNMAPPED, on_unmapped)

    # Unicorn does not know the T-Head th.icache.iall at the entry point; start right after it.
    start = entry + 4
    try:
        uc.emu_start(start, 0, count=args.max_insns)
    except UcError as e:
        print(f"emulation error: {e} at pc {uc.reg_read(UC_RISCV_REG_PC):#010x}")
        sys.exit(1)

    last = None
    for pc, addr, value in writes:
        key = (addr, value)
        if key != last:
            print(f"  pc {pc:#010x}  write {addr:#010x} = {value:#010x}")
        last = key
    if args.bss_end is not None:
        print(f"deepest stack pointer {stats['min_sp']:#010x}: {stats['min_sp'] - args.bss_end} bytes above the end of .bss")
    settled = stats["gintsts_reads"] > 2000
    print(f"{stats['insns']} instructions, {len(writes)} peripheral writes, "
          f"{'settled in the USB polling loop' if settled else 'did NOT settle'}")
    sys.exit(0 if settled else 1)


if __name__ == "__main__":
    main()
