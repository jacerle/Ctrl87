#!/usr/bin/env python3
"""Run a vendor firmware image from a flash dump in an emulator and trace its peripheral accesses. Offline only: it
never talks to a device. Used to recover register sequences (clocks, RF set-up) that are hard to read statically.

The image boots the way the bootloader starts it (docs/flash-map.md): the bank's ABIN header (--bank, default bank A
at 0x2000) gives the copy (hdr[0x1C] bytes from bank + hdr[0x18] to hdr[0x20], bank offset into word 0x38) and the
entry hdr[0x14]. SRAM is mapped at its 0x1000/0x2000/0x3000_0000 views, the flash dump at the XIP window 0x13000000,
the mask-ROM dump (--rom) at 0, and the peripheral areas as plain memory. Instructions Unicorn lacks (XThead, the P
subset, T-Head CSRs) run in tools/thead_exec.py.

A peripheral register that the code polls is "answered": after --poll-limit reads of the same address from the same
instruction, the register is set to the next value of a fixed list (its inverse, all ones, zero, each single bit, a
few small numbers), so loops that wait for a bit, or for a small field value, end. The SPI flash controller is
modelled as in tools/emu-firmware.py, with the dongle's JEDEC ID by default. Interrupts are delivered from a small
CLIC model (enable and pending bytes at 0xE0801000, the machine timer from mtimecmp), so an RTOS scheduler runs;
peripheral interrupts only fire if the code itself sets their pending bit. `wfi` continues at once. The run ends
after --max-insns or when the code runs --idle-blocks blocks without touching a peripheral.

Output: every peripheral write in order, with the PC (only addresses inside --trace ranges if given), the polled
registers, and the last PC. Vendor code: keep traces in work/ (git-ignored); commit findings in our own words.

  work/venv/bin/python tools/emu-vendor.py work/xloader/dongle-flash-1.bin --trace a0200000-a0210000,b4000000-b4070000
Needs a venv with unicorn (work/venv).
"""
import argparse
import collections
import ctypes
import importlib.util
import os
import struct
import sys

from unicorn import (UC_ARCH_RISCV, UC_HOOK_BLOCK, UC_HOOK_INTR, UC_HOOK_MEM_READ, UC_HOOK_MEM_UNMAPPED,
                     UC_HOOK_MEM_WRITE, UC_MODE_RISCV32, UC_PROT_ALL, Uc, UcError)
from unicorn.riscv_const import (UC_RISCV_REG_MCAUSE, UC_RISCV_REG_MEPC, UC_RISCV_REG_MSTATUS, UC_RISCV_REG_MTVEC,
                                 UC_RISCV_REG_PC, UC_RISCV_REG_RA, UC_RISCV_REG_SP)

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import thead_exec  # noqa: E402

_spec = importlib.util.spec_from_file_location("emu_firmware", os.path.join(HERE, "emu-firmware.py"))
emu_firmware = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(emu_firmware)

SRAM_SIZE = 0x40000
XIP, XIP_SIZE = 0x13000000, 0x100000
SSI, SSI_SIZE = 0xA1000000, 0x2000
PERIPH = [(0xA0000000, 0x01000000), (0xA1002000, 0x00FFE000), (0xB0000000, 0x06000000), (0xE0000000, 0x01000000),
          (0xF0000000, 0x01000000)]
MTIME = 0xE000BFF8
MTIMECMP = 0xE0004000
CLIC_INT, CLIC_COUNT = 0xE0801000, 64
# Values tried in turn for a polled register: its inverse (a bit set or cleared), all ones, zero, then each single
# bit and a few small values (loops that wait for an exact field value).
ANSWERS = ([lambda w: ~w & 0xFFFFFFFF, lambda w: 0xFFFFFFFF, lambda w: 0]
           + [lambda w, b=b: 1 << b for b in range(32)] + [lambda w, v=v: v for v in (3, 5, 6, 7)])


class Flash(emu_firmware.SpiFlash):
    """The keyboard's flash model, answering with another JEDEC ID and accepting the QE set-up commands."""

    def __init__(self, uc, flash, jedec):
        super().__init__(uc, flash)
        self.jedec = jedec

    def response(self, cmd, n):
        if cmd[0] == 0x9F:
            return (list(self.jedec) + [0] * n)[:n]
        return super().response(cmd, n)

    def command(self, cmd):
        if cmd[0] in (0x01, 0x31, 0x50, 0x66, 0x99, 0xAB, 0xB9):  # status writes, resets, power: logged, no effect
            self.log.append(f"command {bytes(cmd[:4]).hex()}")
            return
        super().command(cmd)


def parse_ranges(s):
    out = []
    for part in s.split(","):
        lo, hi = (int(v, 16) for v in part.split("-"))
        out.append((lo, hi))
    return out


def clic_pending(uc, mtime):
    """The highest-numbered interrupt that is enabled and pending in the CLIC (4 bytes per interrupt at 0xE0801000:
    pending, enable, attributes, control). The machine timer (7) is pending while mtime >= mtimecmp."""
    table = uc.mem_read(CLIC_INT, 4 * CLIC_COUNT)
    timer_due = mtime >= struct.unpack("<Q", uc.mem_read(MTIMECMP, 8))[0]
    for n in range(CLIC_COUNT - 1, -1, -1):
        if table[4 * n + 1] & 1 and (table[4 * n] & 1 or (n == 7 and timer_due)):
            return n
    return None


def take_interrupt(uc, n, pc, csrs):
    """Interrupt entry in CLIC mode: mepc, mcause (with MPP and MPIE mirrored), MIE off; a vectored interrupt (attribute
    bit 0) jumps through the table at mtvt (CSR 0x307), the others to the common handler at mtvec. Pending bits other
    than the timer's are cleared on entry (edge behaviour; a simplification)."""
    ms = uc.reg_read(UC_RISCV_REG_MSTATUS)
    mpie = (ms >> 3) & 1
    uc.reg_write(UC_RISCV_REG_MSTATUS, (ms & ~0x88) | (mpie << 7) | (3 << 11))
    uc.reg_write(UC_RISCV_REG_MEPC, pc)
    uc.reg_write(UC_RISCV_REG_MCAUSE, 0x80000000 | (3 << 28) | (mpie << 27) | n)
    attr = uc.mem_read(CLIC_INT + 4 * n + 2, 1)[0]
    mtvt = csrs.get(0x307, 0)
    if n != 7:
        uc.mem_write(CLIC_INT + 4 * n, b"\0")
    if attr & 1:
        return struct.unpack("<I", uc.mem_read(mtvt + 4 * n, 4))[0]
    mtvec = uc.reg_read(UC_RISCV_REG_MTVEC) & ~0x3F
    # Unicorn drops writes of mtvec with mode 3 (CLIC); this firmware's table entry 0 is the same common handler.
    return mtvec or struct.unpack("<I", uc.mem_read(mtvt, 4))[0]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("flash", help="flash dump (the dongle's 256 KiB or the keyboard's 1 MiB)")
    ap.add_argument("--bank", type=lambda v: int(v, 0), default=0x2000)
    ap.add_argument("--rom", default=os.path.join(HERE, "..", "work", "rom", "rom-0-10000.bin"))
    ap.add_argument("--jedec", default="854012", help="JEDEC ID the flash model answers (default the dongle's Puya)")
    ap.add_argument("--trace", type=parse_ranges, help="START-END,... (hex): only print writes inside these ranges")
    ap.add_argument("--reads", action="store_true", help="also print reads inside the --trace ranges")
    ap.add_argument("--max-insns", type=int, default=50_000_000)
    ap.add_argument("--poll-limit", type=int, default=200)
    ap.add_argument("--idle-blocks", type=int, default=2_000_000)
    ap.add_argument("--set", action="append", default=[], metavar="ADDR=VALUE",
                    help="preset a peripheral word before the start (repeatable)")
    args = ap.parse_args()

    dump = open(args.flash, "rb").read()
    flash = bytearray(dump.ljust(XIP_SIZE, b"\xff"))
    hdr = flash[args.bank:args.bank + 0x40]
    if hdr[:4] != b"ABIN":
        sys.exit(f"no ABIN header at {args.bank:#x}")
    entry, src, copy, load = (struct.unpack_from("<I", hdr, o)[0] for o in (0x14, 0x18, 0x1C, 0x20))

    uc = Uc(UC_ARCH_RISCV, UC_MODE_RISCV32)
    sram = ctypes.create_string_buffer(SRAM_SIZE)
    for base in (0x10000000, 0x20000000, 0x30000000):
        uc.mem_map_ptr(base, SRAM_SIZE, UC_PROT_ALL, ctypes.addressof(sram))
    uc.mem_map(0, 0x10000)
    uc.mem_write(0, open(args.rom, "rb").read())
    uc.mem_map(XIP, XIP_SIZE)
    uc.mem_write(XIP, bytes(flash))
    uc.mem_map(SSI, SSI_SIZE)
    for base, size in PERIPH:
        uc.mem_map(base, size)
    image = bytearray(flash[args.bank + src:args.bank + src + copy])
    struct.pack_into("<I", image, 0x38, args.bank)
    uc.mem_write(load, bytes(image))
    for item in args.set:
        a, v = (int(x, 0) for x in item.split("="))
        uc.mem_write(a, struct.pack("<I", v))
    spi = Flash(uc, flash, bytes.fromhex(args.jedec))

    traced = (lambda a: True) if not args.trace else (lambda a: any(lo <= a < hi for lo, hi in args.trace))
    st = {"insns": 0, "idle": 0, "last_pc": 0, "unhandled": None}
    csrs = {0x7E1: 0x14}
    polls = collections.Counter()
    answered = collections.Counter()
    writes = collections.Counter()
    events = []

    def on_write(uc, access, addr, size, value, _):
        st["idle"] = 0
        if SSI <= addr < SSI + SSI_SIZE:
            spi.write(addr - SSI, value)
            return
        writes[addr & ~0xFFF] += 1
        if traced(addr):
            pc = uc.reg_read(UC_RISCV_REG_PC)
            events.append(f"{st['insns']:>10}  pc {pc:#010x}  W {addr:#010x} = {value:#010x} ({size})")

    def on_read(uc, access, addr, size, value, _):
        if SSI <= addr < SSI + SSI_SIZE:
            spi.read(addr - SSI)
            return
        if MTIME <= addr < MTIME + 8:
            return
        pc = uc.reg_read(UC_RISCV_REG_PC)
        key = (pc, addr & ~3)
        polls[key] += 1
        if polls[key] % args.poll_limit == 0:
            word = struct.unpack("<I", uc.mem_read(addr & ~3, 4))[0]
            n = answered[key]
            uc.mem_write(addr & ~3, struct.pack("<I", ANSWERS[n % len(ANSWERS)](word)))
            answered[key] += 1
        else:
            st["idle"] = 0
        if args.reads and traced(addr):
            v = int.from_bytes(uc.mem_read(addr, size), "little")
            events.append(f"{st['insns']:>10}  pc {pc:#010x}  R {addr:#010x} -> {v:#010x} ({size})")

    def on_block(uc, addr, size, _):
        st["insns"] += max(size // 3, 1)
        st["idle"] += 1
        st["last_pc"] = addr
        mt = struct.unpack("<Q", uc.mem_read(MTIME, 8))[0] + max(size // 3, 1)
        uc.mem_write(MTIME, struct.pack("<Q", mt))
        if st["insns"] > args.max_insns or st["idle"] > args.idle_blocks:
            uc.emu_stop()
        elif uc.reg_read(UC_RISCV_REG_MSTATUS) & 8:
            irq = clic_pending(uc, mt)
            if irq is not None:
                st["irq"] = irq
                uc.emu_stop()

    def on_intr(uc, intno, _):
        pc = uc.reg_read(UC_RISCV_REG_PC) - 4
        word = int.from_bytes(uc.mem_read(pc, 4), "little")
        nxt = thead_exec.execute(uc, word, csrs, pc) if intno == 2 else None
        if nxt is not None:
            uc.reg_write(UC_RISCV_REG_PC, nxt)
            return
        st["unhandled"] = (intno, pc, word, uc.reg_read(UC_RISCV_REG_MCAUSE))
        uc.emu_stop()

    def on_unmapped(uc, access, addr, size, value, _):
        st["unhandled"] = ("unmapped", uc.reg_read(UC_RISCV_REG_PC), addr, access)
        return False

    uc.hook_add(UC_HOOK_MEM_WRITE, on_write, begin=0x40000000, end=0xFFFFFFFF)
    uc.hook_add(UC_HOOK_MEM_READ, on_read, begin=0xA0000000, end=0xFFFFFFFF)
    uc.hook_add(UC_HOOK_BLOCK, on_block)
    uc.hook_add(UC_HOOK_INTR, on_intr)
    uc.hook_add(UC_HOOK_MEM_UNMAPPED, on_unmapped)

    pc = entry
    wfi = 0
    taken = collections.Counter()
    while True:
        st["irq"] = None
        try:
            uc.emu_start(pc, 0, count=0)
        except UcError as e:
            st["unhandled"] = st["unhandled"] or ("error", str(e))
        if st["unhandled"] or st["insns"] > args.max_insns or st["idle"] > args.idle_blocks:
            break
        pc = uc.reg_read(UC_RISCV_REG_PC)
        if st["irq"] is not None:
            pc = take_interrupt(uc, st["irq"], pc, csrs)
            taken[st["irq"]] += 1
            if taken[st["irq"]] <= 3:
                events.append(f"{st['insns']:>10}  interrupt {st['irq']} -> {pc:#010x}")
            continue
        # Unicorn ends the run at `wfi`; continue after it (an interrupt, if one is due, is taken at the next block).
        if int.from_bytes(uc.mem_read(pc, 4), "little") == 0x10500073:
            pc += 4
        elif int.from_bytes(uc.mem_read(pc - 4, 4), "little") != 0x10500073:
            st["unhandled"] = ("stopped", pc)
            break
        wfi += 1
        if wfi <= 3:
            events.append(f"{st['insns']:>10}  pc {pc - 4:#010x}  wfi")
    print("interrupts taken:", dict(taken), f"wfi {wfi}")
    for line in events:
        print(line)
    for line in spi.log:
        print(f"  flash: {line}")
    print("answered polls (pc, register, times):")
    for (p, a), n in sorted(answered.items(), key=lambda kv: -kv[1])[:40]:
        print(f"  pc {p:#010x}  {a:#010x}  {n}")
    print("writes per 4 KiB page:", ", ".join(f"{a:#x}:{n}" for a, n in sorted(writes.items())))
    if st["unhandled"]:
        end = st["unhandled"]
    elif st["insns"] > args.max_insns:
        end = "instruction limit"
    else:
        end = "idle (no peripheral access)"
    print(f"stopped: {end}; about {st['insns']} instructions; last block {st['last_pc']:#010x}; "
          f"sp {uc.reg_read(UC_RISCV_REG_SP):#010x} ra {uc.reg_read(UC_RISCV_REG_RA):#010x}")
    print("T-Head CSRs:", ", ".join(f"{k:#x}={v:#x}" for k, v in sorted(csrs.items())))


if __name__ == "__main__":
    main()
