#!/usr/bin/env python3
"""Offline smoke test of a firmware ABIN image in an emulator (Unicorn, RV32). Nothing is sent to the keyboard.

It writes the whole image into the emulated flash at the boot bank (--bank, default bank A), then loads it like the
bootloader (the first hdr[0x1C] bytes to 0x10002000, SRAM aliased at 0x1000/0x2000/0x3000_0000, the boot bank's offset
in header word 0x38; the rest runs from the XIP window), starts at the entry point, fakes the few peripheral behaviours the start-up waits
for (DWC2 reset/flush bits, device mode), and prints every peripheral register write in order. It fails if the code
reaches the trap handler, runs into an unmapped address, or never settles into its polling loop.

The SPI flash is modelled too: the XIP window 0x13000000 holds a 1 MiB flash image (--flash, default all 0xFF), and
the DWC_ssi controller at 0xA1000000 answers the commands our driver sends (JEDEC ID, status, write enable/disable,
4 KiB erase, page program), with chip select held by 0xA1001080 or ending with each read command. Erase and program
change the flash image and the XIP window. The T-Head cache operations Unicorn does not know (`th.dcache.cpa`, `ipa`,
`cipa` by address, and `th.icache.iall`) are replaced by nops.
`mtime` advances by one tick per instruction, so tasks that wait for time run.

--poke ADDR=VALUE writes a byte once the firmware has settled, waits until the firmware changes it (a request it
has served), and repeats that --pokes times (M4 0.2/0.3 used it for keymap-store requests).
--log prints the text in the console's log ring at the end.
The SAR ADC (0xB0300000) and its result FIFO (0xA8000000) are modelled as far as src/battery.rs uses them (class
Sar): --sar-battery CODE is the battery input's raw code, --sar-cal A,B the calibration input's codes with the first and
the second reference switched on.
The key-scan block's status registers (0xB0801010 DMA, 0xB080001C block) read 0: it reports no key change (M3 0.18
starts it at start-up; tools/emu-vendor.py --kscan models it with key changes).
--ram ADDR runs a raw RAM image (the probe, tools/xloader.py run) instead: it is stored at ADDR (the SRAM data view)
and entered at ADDR - 0x10000000, like the loader's stage 1 does; the boot-mode register reads 3, as after the
vendor's 0xF0. --allow-writes START-END,... fails the run if the firmware writes any peripheral register outside
these ranges (END exclusive), the SPI flash controller included.

Crash record and watchdog (src/crash.rs, src/wdt.rs): the watchdog's counter (0xB0000008) counts down one per
instruction. --allow-trap lets a trap run its handler (Unicorn's exception is turned into the trap entry: mcause,
mepc, mtval, pc = mtvec) instead of stopping at it; with it, `soc::system_reset` (its `th.dcache.call`) ends the run as
"reset requested", which --expect-reset makes a success. --noinit-out FILE saves the 256 bytes of `.noinit` (0x20027F00,
the crash record) at the end, --noinit-in FILE loads them before the start: a second run then starts as after a reset
that kept SRAM.

  work/venv/bin/python tools/emu-firmware.py work/fwbuild/ctrl87-m3-abin.bin --trap 0x300020a4
Needs `pip install unicorn` (use a venv, e.g. work/venv).
"""
import argparse
import ctypes
import re
import struct
import sys

from unicorn import (UC_ARCH_RISCV, UC_HOOK_CODE, UC_HOOK_INTR, UC_HOOK_MEM_READ, UC_HOOK_MEM_UNMAPPED,
                     UC_HOOK_MEM_WRITE, UC_MODE_RISCV32, UC_PROT_ALL, Uc, UcError)
from unicorn.riscv_const import (UC_RISCV_REG_MCAUSE, UC_RISCV_REG_MCYCLE, UC_RISCV_REG_MEPC, UC_RISCV_REG_MTVAL,
                                 UC_RISCV_REG_MTVEC, UC_RISCV_REG_PC, UC_RISCV_REG_RA, UC_RISCV_REG_SP,
                                 UC_RISCV_REG_T0)

SRAM_SIZE = 0x40000
PERIPH = [(0xA0000000, 0x01000000), (0xB0000000, 0x06000000), (0xE0000000, 0x01000000)]
SSI, SSI_SIZE = 0xA1000000, 0x2000
XIP, FLASH_SIZE = 0x13000000, 0x100000
OTG = 0xB2000000
SAR, SAR_FIFO = 0xB0300000, 0xA8000000
GRSTCTL, GINTSTS, GHWCFG1, GHWCFG2, GHWCFG3, GHWCFG4 = (OTG + 0x10, OTG + 0x14, OTG + 0x44, OTG + 0x48, OTG + 0x4C,
                                                    OTG + 0x50)
WDT_CCVR = 0xB0000008
KSCAN_STATUS = (0xB0801010, 0xB080001C)
NOINIT, NOINIT_SIZE = 0x20027F00, 0x100
TH_DCACHE_CALL = 0x0010000B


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
    ap.add_argument("--flash", help="1 MiB flash image for the XIP window and the SPI flash model (default: erased)")
    ap.add_argument("--flash-out", help="write the flash image after the run to this file")
    ap.add_argument("--bank", type=lambda v: int(v, 0), default=0x2000,
                    help="flash offset of the boot bank, stored in header word 0x38 (default bank A, 0x2000)")
    ap.add_argument("--poke", help="ADDR=VALUE: byte to write after settling, until the firmware answers")
    ap.add_argument("--pokes", type=int, default=1, help="how many times to poke (default 1)")
    ap.add_argument("--log", action="store_true", help="print the console log ring's text at the end")
    ap.add_argument("--ram", type=lambda v: int(v, 0), help="run a raw RAM image stored at this address")
    ap.add_argument("--allow-writes", type=parse_ranges,
                    help="START-END,...: fail on peripheral writes outside these ranges (hex, END exclusive)")
    ap.add_argument("--sar-battery", type=lambda v: int(v, 0), default=2230,
                    help="raw code of the SAR ADC's battery input (default 2230)")
    ap.add_argument("--sar-cal", type=lambda v: [int(x, 0) for x in v.split(",")], default=[3900, 200],
                    help="A,B: raw codes of the calibration input with reference 1 or 2 switched on (default 3900,200)")
    ap.add_argument("--gpio-low", type=lambda v: [int(x, 0) for x in v.split(",")], default=[],
                    help="P,...: GPIO pins whose input reads low (default: every pin high; pin 2 low = no USB power)")
    ap.add_argument("--allow-trap", action="store_true",
                    help="run the trap handler instead of stopping at it; soc::system_reset ends the run")
    ap.add_argument("--expect-reset", action="store_true", help="succeed only if the firmware requests a reset")
    ap.add_argument("--noinit-in", help="load the 256 bytes of .noinit (the crash record) from this file first")
    ap.add_argument("--noinit-out", help="save the 256 bytes of .noinit at the end")
    args = ap.parse_args()

    img = open(args.image, "rb").read()
    if args.ram is None:
        entry, copy, load = struct.unpack_from("<I", img, 0x14)[0], struct.unpack_from("<I", img, 0x1C)[0], \
            struct.unpack_from("<I", img, 0x20)[0]
        patch_from = 0x40
    else:
        entry, copy, load, patch_from = args.ram - 0x10000000, len(img), args.ram, 0

    uc = Uc(UC_ARCH_RISCV, UC_MODE_RISCV32)
    sram = ctypes.create_string_buffer(SRAM_SIZE)
    for base in (0x10000000, 0x20000000, 0x30000000):
        uc.mem_map_ptr(base, SRAM_SIZE, UC_PROT_ALL, ctypes.addressof(sram))
    for base, size in PERIPH:
        uc.mem_map(base, size)
    uc.mem_map(SSI, SSI_SIZE)
    uc.mem_map(SAR_FIFO, 0x1000)
    flash = bytearray(open(args.flash, "rb").read() if args.flash else b"\xff" * FLASH_SIZE)
    assert len(flash) == FLASH_SIZE, "the flash image must be 1 MiB"
    code = bytearray(img)
    # th.dcache.cpa/ipa/cipa rs1 (0x0290000B/0x02A0000B/0x02B0000B | rs1 << 15) and th.icache.iall (0x0100000B) -> nop;
    # code is 2-byte aligned (compressed instructions).
    for i in range(patch_from, len(code) - 3, 2):
        if struct.unpack_from("<I", code, i)[0] & 0xFFF07FFF in (0x0290000B, 0x02A0000B, 0x02B0000B, 0x0100000B):
            struct.pack_into("<I", code, i, 0x00000013)
    uc.mem_map(XIP, FLASH_SIZE)
    if args.ram is None:
        flash[args.bank:args.bank + len(code)] = code
        code = code[:copy]
        struct.pack_into("<I", code, 0x38, args.bank)
        # Bootloader leaves the SPI flash controller enabled in XIP mode with controller-driven CS.
        for off, val in ((0x08, 1), (0x14, 2), (0xF0, 1), (0x1080, 1)):
            uc.mem_write(SSI + off, struct.pack("<I", val))
    else:
        uc.mem_write(0xB0700008, struct.pack("<I", 3))
    uc.mem_write(XIP, bytes(flash))
    uc.mem_write(load, bytes(code))
    if args.noinit_in:
        uc.mem_write(NOINIT, open(args.noinit_in, "rb").read()[:NOINIT_SIZE])
    spi = SpiFlash(uc, flash)
    sar = Sar(uc, args.sar_battery, *args.sar_cal)
    # GPIO inputs: every line idles high (pulled up), so the matrix sees no key; `--gpio-low` pulls some down.
    low = sum(1 << p for p in args.gpio_low)
    uc.mem_write(0xB0200020, struct.pack("<I", ~low & 0xFFFFFFFF))
    uc.mem_write(0xB0201020, struct.pack("<I", ~(low >> 32) & 0xFFFFFFFF))
    uc.mem_write(GHWCFG1, struct.pack("<I", args.ghwcfg1))
    uc.mem_write(GHWCFG2, struct.pack("<I", args.ghwcfg2))
    # The keyboard's values (console `info`, 2026-11-13): 0x9C8 words of FIFO RAM.
    uc.mem_write(GHWCFG3, struct.pack("<I", 0x09C806E8))
    uc.mem_write(GHWCFG4, struct.pack("<I", 0xDA10BA20))

    writes, stats = [], {"gintsts_reads": 0, "insns": 0, "min_sp": 0xFFFFFFFF, "pokes": 0, "answers": [],
                         "reset": None, "traps": []}
    forbidden = []
    poke = tuple(int(v, 0) for v in args.poke.split("=")) if args.poke else None

    def on_write(uc, access, addr, size, value, _):
        pc = uc.reg_read(UC_RISCV_REG_PC)
        if 0x20000000 <= addr < 0x20000000 + SRAM_SIZE:
            return
        if args.allow_writes is not None and not any(lo <= addr < hi for lo, hi in args.allow_writes):
            forbidden.append((pc, addr, value))
        if SSI <= addr < SSI + SSI_SIZE:
            spi.write(addr - SSI, value)
        else:
            if addr == SAR + 0xB8 and value == 1:
                sar.start()
            writes.append((pc, addr, value))

    def on_read(uc, access, addr, size, value, _):
        if XIP <= addr < XIP + FLASH_SIZE and spi.xip_disabled():
            spi.errors.append(f"XIP data read {addr:#010x} while flash busy/disabled at pc {uc.reg_read(UC_RISCV_REG_PC):#010x}")
        if SSI <= addr < SSI + SSI_SIZE:
            spi.read(addr - SSI)
        elif addr in (SAR + 0x14, SAR_FIFO + 0x14, SAR_FIFO + 0x18):
            sar.read(addr)
        elif addr == GRSTCTL:  # AHB idle; reset and FIFO flushes complete at once
            v = struct.unpack("<I", uc.mem_read(GRSTCTL, 4))[0]
            uc.mem_write(GRSTCTL, struct.pack("<I", (v & ~0x31) | 0x80000000 | (0x20000000 if v & 1 else 0)))
        elif addr == GINTSTS:
            stats["gintsts_reads"] += 1
            uc.mem_write(GINTSTS, struct.pack("<I", 0))  # device mode, nothing pending
        elif addr == WDT_CCVR:
            uc.mem_write(WDT_CCVR, struct.pack("<I", (0xFFFFFFFF - stats["insns"]) & 0xFFFFFFFF))
        elif addr in KSCAN_STATUS:
            uc.mem_write(addr, struct.pack("<I", 0))

    def on_code(uc, addr, size, _):
        if XIP <= addr < XIP + FLASH_SIZE and spi.xip_disabled():
            spi.errors.append(f"XIP fetch {addr:#010x} while flash busy/disabled")
        stats["insns"] += 1
        sp = uc.reg_read(UC_RISCV_REG_SP)
        if sp >= 0x20000000:  # once `_start` has set it
            stats["min_sp"] = min(stats["min_sp"], sp)
        if stats["insns"] % 64 == 0:  # let mcycle and mtime advance for the busy-wait delays
            uc.reg_write(UC_RISCV_REG_MCYCLE, uc.reg_read(UC_RISCV_REG_MCYCLE) + 64 * 50)
            mtime = struct.unpack("<Q", uc.mem_read(0xE000BFF8, 8))[0] + 64
            uc.mem_write(0xE000BFF8, struct.pack("<Q", mtime))
        if addr == args.trap and not args.allow_trap:
            print(f"TRAP reached after {stats['insns']} instructions")
            uc.emu_stop()
        if stats["gintsts_reads"] > 2000:
            if poke is None:
                uc.emu_stop()
            elif stats["insns"] % 64 == 0:
                value = uc.mem_read(poke[0], 1)[0]
                if stats["pokes"] and value != poke[1]:
                    stats["answers"].append(value)
                if not stats["pokes"] or value != poke[1]:
                    if stats["pokes"] == args.pokes:
                        uc.emu_stop()
                    else:
                        stats["pokes"] += 1
                        uc.mem_write(poke[0], bytes([poke[1]]))

    def on_unmapped(uc, access, addr, size, value, _):
        print(
            f"UNMAPPED access {addr:#010x} at pc {uc.reg_read(UC_RISCV_REG_PC):#010x} "
            f"(ra {uc.reg_read(UC_RISCV_REG_RA):#010x} sp {uc.reg_read(UC_RISCV_REG_SP):#010x} t0 {uc.reg_read(UC_RISCV_REG_T0):#010x})"
        )
        return False

    def on_intr(uc, intno, _):
        """With --allow-trap: `soc::system_reset` ends the run; any other exception enters the trap handler. Unicorn
        reports the pc after the faulting instruction; every instruction this handles is 4 bytes long."""
        pc = uc.reg_read(UC_RISCV_REG_PC) - 4
        word = struct.unpack("<I", uc.mem_read(pc, 4))[0]
        if word == TH_DCACHE_CALL:
            modes = [v for _, a, v in writes if a == 0xB0700008]
            stats["reset"] = (pc, modes[-1] if modes else None)
            uc.emu_stop()
            return
        stats["traps"].append((intno, pc, word))
        if len(stats["traps"]) > 4:
            uc.emu_stop()
            return
        uc.reg_write(UC_RISCV_REG_MCAUSE, intno)
        uc.reg_write(UC_RISCV_REG_MEPC, pc)
        uc.reg_write(UC_RISCV_REG_MTVAL, word if intno == 2 else 0)
        uc.reg_write(UC_RISCV_REG_PC, uc.reg_read(UC_RISCV_REG_MTVEC) & ~3)

    uc.hook_add(UC_HOOK_MEM_WRITE, on_write)
    uc.hook_add(UC_HOOK_MEM_READ, on_read)
    uc.hook_add(UC_HOOK_CODE, on_code)
    uc.hook_add(UC_HOOK_MEM_UNMAPPED, on_unmapped)
    if args.allow_trap:
        uc.hook_add(UC_HOOK_INTR, on_intr)

    # Unicorn does not know the T-Head th.icache.iall at the entry point; start right after it.
    start = entry + 4
    try:
        uc.emu_start(start, 0, count=args.max_insns)
    except UcError as e:
        modes = [v for _, a, v in writes if a == 0xB0700008]
        if modes:  # soc::system_reset: boot mode written, then th.dcache.call, which Unicorn does not know
            print(f"reset requested with boot mode {modes[-1]} (3 = ROM USB loader) at pc {uc.reg_read(UC_RISCV_REG_PC):#010x}")
        else:
            print(f"emulation error: {e} at pc {uc.reg_read(UC_RISCV_REG_PC):#010x}")
        sys.exit(1)
    finally:
        if args.noinit_out:
            open(args.noinit_out, "wb").write(bytes(uc.mem_read(NOINIT, NOINIT_SIZE)))
    for intno, pc, word in stats["traps"]:
        print(f"trap: exception {intno} at pc {pc:#010x} (instruction word {word:#010x})")
    if stats["reset"] is not None:
        pc, mode = stats["reset"]
        print(f"reset requested ({'boot mode unchanged' if mode is None else f'boot mode {mode}'}) at pc {pc:#010x}")
        if args.log:
            ring = bytes(uc.mem_read(0x20000000, 0x2000))
            for text in re.findall(rb"[\x20-\x7e]{8,}", ring):
                print(f"  log: {text.decode()}")
        sys.exit(0 if args.expect_reset else 1)
    if args.expect_reset:
        print("no reset requested")
        sys.exit(1)

    last = None
    for pc, addr, value in writes:
        key = (addr, value)
        if key != last:
            print(f"  pc {pc:#010x}  write {addr:#010x} = {value:#010x}")
        last = key
    if args.bss_end is not None:
        print(f"deepest stack pointer {stats['min_sp']:#010x}: {stats['min_sp'] - args.bss_end} bytes above the end of .bss")
    if poke:
        print(f"pokes {stats['pokes']}, answers {stats['answers']}")
    for line in spi.log:
        print(f"  flash: {line}")
    print(f"sar: {sar.runs} conversion runs, {sar.conversions} conversions")
    if args.log:
        ring = bytes(uc.mem_read(0x20000000, 0x2000))
        for text in re.findall(rb"[\x20-\x7e]{8,}", ring):
            print(f"  log: {text.decode()}")
    if spi.errors:
        print(f"flash model errors: {spi.errors}")
    if args.flash_out:
        open(args.flash_out, "wb").write(bytes(flash))
    for pc, addr, value in forbidden:
        print(f"FORBIDDEN write {addr:#010x} = {value:#010x} at pc {pc:#010x}")
    settled = stats["gintsts_reads"] > 2000 and not spi.errors and len(stats["answers"]) == (args.pokes if poke else 0)
    print(f"{stats['insns']} instructions, {len(writes)} peripheral writes, "
          f"{'settled in the USB polling loop' if settled else 'did NOT settle'}")
    sys.exit(0 if settled and not forbidden else 1)


def parse_ranges(s):
    ranges = []
    for part in s.split(","):
        lo, hi = (int(v, 16) for v in part.split("-"))
        if hi <= lo:
            raise ValueError(f"empty range {part}")
        ranges.append((lo, hi))
    return ranges


class SpiFlash:
    """The DWC_ssi registers our driver uses, and a SPI NOR flash behind them."""
    SR, DR, SSIENR, CTRLR0, CTRLR1, VER, CS, WRAP_STATUS = 0x28, 0x60, 0x08, 0x00, 0x04, 0x1000, 0x1080, 0x1084

    def __init__(self, uc, flash):
        self.uc, self.flash = uc, flash
        self.regs = {}
        self.tx, self.rx = [], []
        self.wel = False
        self.log, self.errors = [], []
        self.erases = self.programs = 0

    def xip_disabled(self):
        return self.regs.get(self.SSIENR, 1) == 0 or self.regs.get(self.CS, 1) == 2

    def write(self, off, value):
        self.regs[off] = value
        if off == self.CS:
            if value == 3 and self.tx:  # chip select released: the command ends
                self.command(self.tx)
                self.tx = []
        elif off == self.DR and self.regs.get(self.SSIENR, 1):
            self.tx.append(value & 0xFF)
            tmod = self.regs.get(self.CTRLR0, 0) >> 10 & 3
            if tmod == 3:  # EEPROM read: opcode out, NDF + 1 bytes in, chip select ends with it
                self.rx += self.response(self.tx, self.regs.get(self.CTRLR1, 0) + 1)
                self.tx = []
            elif tmod == 1 and self.regs.get(self.CS, 1) != 2:
                self.errors.append(f"transmit without chip select held: {self.tx}")
        elif off == self.SSIENR and value == 0:
            self.rx = []

    def read(self, off):
        if off == self.SR:  # transmit FIFO empty and not full, not busy, receive FIFO not empty if data waits
            self.uc.mem_write(SSI + off, struct.pack("<I", 0x6 | (0x8 if self.rx else 0)))
        elif off == self.DR:
            self.uc.mem_write(SSI + off, struct.pack("<I", self.rx.pop(0) if self.rx else 0))
        elif off == self.WRAP_STATUS:
            disabled = 0x8 if self.regs.get(self.SSIENR, 1) == 0 else 0
            self.uc.mem_write(SSI + off, struct.pack("<I", disabled))

    def response(self, cmd, n):
        op = cmd[0]
        if op == 0x9F:
            data = [0x85, 0x60, 0x14]
        elif op == 0x05:
            data = [0x02 if self.wel else 0x00]
        elif op == 0x35:
            data = [0x02]
        elif op == 0x15:
            data = [0x00]
        else:
            self.errors.append(f"unexpected read command {op:#04x}")
            data = []
        return (data + [0] * n)[:n]

    def command(self, cmd):
        op = cmd[0]
        if op == 0x06:
            self.wel = True
        elif op == 0x04:
            self.wel = False
        elif op in (0x20, 0x02):
            if not self.wel:
                self.errors.append(f"command {op:#04x} without write enable")
                return
            self.wel = False
            addr = cmd[1] << 16 | cmd[2] << 8 | cmd[3]
            if op == 0x20:
                addr &= ~0xFFF
                self.flash[addr:addr + 0x1000] = b"\xff" * 0x1000
                self.uc.mem_write(XIP + addr, bytes(self.flash[addr:addr + 0x1000]))
                self.erases += 1
                self.log.append(f"erase {addr:#07x}")
            else:
                data = cmd[4:]
                if (addr & 0xFF) + len(data) > 0x100:
                    self.errors.append(f"page program crosses a page: {addr:#x} + {len(data)}")
                for i, b in enumerate(data):
                    a = addr & ~0xFF | (addr + i) & 0xFF
                    self.flash[a] &= b
                    self.uc.mem_write(XIP + a, bytes([self.flash[a]]))
                self.programs += 1
                if self.programs <= 3 or self.programs % 100 == 0:
                    self.log.append(f"program #{self.programs} {addr:#07x} +{len(data)}")
        else:
            self.errors.append(f"unexpected command {bytes(cmd[:8]).hex()}")


class Sar:
    """The SAR ADC and its result FIFO as src/battery.rs uses them (docs/hardware.md, "Battery voltage ADC"). A start
    (+0xB8 = 1) queues +0xB4 conversions of slot 0 (+0x30 bits 15:0) at once: input 8 (the battery) gives `battery`,
    except the first conversion of each run, which gives 0x800 (the driver must drop it); input 6 gives `cal_a` while
    the switch +0x240 is set, else `cal_b`. With +0x0C bit 28 set the codes are corrected as (raw + offset) * gain /
    2048 (our inference of the hardware), so that a matching calibration leaves the battery code as it is. Each FIFO
    word carries the input number in bits 15:12 (made up: the driver must use bits 11:0 only). The FIFO status +0x14
    has bit 8 set while the FIFO is empty; SAR +0x14 bit 0 (done) is set once it is empty."""

    def __init__(self, uc, battery, cal_a, cal_b):
        self.uc, self.battery, self.cal_a, self.cal_b = uc, battery, cal_a, cal_b
        self.fifo = []
        self.runs = self.conversions = 0

    def reg(self, addr):
        return struct.unpack("<I", self.uc.mem_read(addr, 4))[0]

    def start(self):
        self.runs += 1
        slot = self.reg(SAR + 0x30) & 0xFFFF
        if not slot & 0x1000:
            return
        inp = slot & 0xF
        cal = self.reg(SAR + 0x0C)
        gain, offset = cal >> 16 & 0xFFF, (cal & 0x1FFF) - (0x2000 if cal & 0x1000 else 0)
        for i in range(self.reg(SAR + 0xB4)):
            if inp == 8:
                raw = 0x800 if i == 0 else self.battery
            elif inp == 6:
                raw = self.cal_a if self.reg(SAR + 0x240) else self.cal_b
            else:
                raw = 0
            if cal & 0x10000000:
                raw = min(max((raw + offset) * gain // 2048, 0), 0xFFF)
            self.fifo.append(inp << 12 | raw)
            self.conversions += 1

    def read(self, addr):
        if addr == SAR_FIFO + 0x18:
            value = self.fifo.pop(0) if self.fifo else 0
        else:
            value = 0 if self.fifo else (0x100 if addr == SAR_FIFO + 0x14 else 1)
        self.uc.mem_write(addr, struct.pack("<I", value))


if __name__ == "__main__":
    main()
