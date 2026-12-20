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
peripheral interrupts only fire if the code itself sets their pending bit. `wfi` continues at once, except with
interrupts globally off and only the machine timer enabled (M3's idle sleep): then time jumps to mtimecmp. The run ends
after --max-insns or when the code runs --idle-blocks blocks without touching a peripheral. --srf-host adds a model
of a paired SmartRF host (the dongle) that ends transmissions, answers the device and runs the engine's timer; once
connected it keeps its own event schedule, receive windows and channel, so a device's timing can lose the link.

Output: every peripheral write in order, with the PC (only addresses inside --trace ranges if given), the polled
registers, and the last PC; with --log, the console log ring of our own images (M3 in a keyboard dump). Vendor code:
keep traces in work/ (git-ignored); commit findings in our own words.

  work/venv/bin/python tools/emu-vendor.py work/xloader/dongle-flash-1.bin --trace a0200000-a0210000,b4000000-b4070000
Needs a venv with unicorn (work/venv).
"""
import argparse
import collections
import ctypes
import importlib.util
import os
import random
import re
import struct
import sys

from unicorn import (UC_ARCH_RISCV, UC_HOOK_BLOCK, UC_HOOK_INTR, UC_HOOK_MEM_READ,
                     UC_HOOK_MEM_UNMAPPED, UC_HOOK_MEM_WRITE, UC_MODE_RISCV32, UC_PROT_ALL, Uc, UcError)
from unicorn.riscv_const import (UC_RISCV_REG_MCAUSE, UC_RISCV_REG_MCYCLE, UC_RISCV_REG_MEPC, UC_RISCV_REG_MSTATUS, UC_RISCV_REG_MTVEC,
                                 UC_RISCV_REG_PC, UC_RISCV_REG_RA, UC_RISCV_REG_SP, UC_RISCV_REG_X0)

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import thead_exec  # noqa: E402

_spec = importlib.util.spec_from_file_location("emu_firmware", os.path.join(HERE, "emu-firmware.py"))
emu_firmware = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(emu_firmware)

SRAM_SIZE = 0x40000
XIP, XIP_SIZE = 0x13000000, 0x100000
SSI, SSI_SIZE = 0xA1000000, 0x2000
PERIPH = [(0xA0000000, 0x01000000), (0xA1002000, 0x00FFE000), (0xA2000000, 0x0E000000), (0xB0000000, 0x06000000),
          (0xE0000000, 0x01000000),
          (0xF0000000, 0x01000000)]
MTIME = 0xE000BFF8
MTIMECMP = 0xE0004000
CLIC_INT, CLIC_COUNT = 0xE0801000, 64
CLINT = 0xE0000000  # mtimecmp and mtime: never answered as a polled register
POLL_GAP = 2000  # instructions between two reads of one register that still count as one polling loop
EFUSE = 0xB0C00000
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
        if cmd[0] == 0x32:  # the vendor's quad page program is not decoded: logged, not applied
            self.log.append(f"quad page program dropped ({len(cmd)} bytes sent)")
            return
        if cmd[0] in (0x01, 0x31, 0x50, 0x66, 0x99, 0xAB, 0xB9):  # status writes, resets, power: logged, no effect
            self.log.append(f"command {bytes(cmd[:4]).hex()}")
            return
        super().command(cmd)

    def write(self, off, value):
        # The data register is a window: every offset in 0x60-0xEC is the same FIFO.
        if 0x60 <= off < 0xF0:
            off = self.DR
        tmod = self.regs.get(self.CTRLR0, 0) >> 10 & 3
        if off == self.DR and tmod == 2 and self.regs.get(self.SSIENR, 1):
            # Receive-only transfer (the vendor's quad reads): the instruction, then the address as one word, then
            # NDF + 1 data bytes come back.
            self.tx.append(value)
            if len(self.tx) == 2:
                op, addr = self.tx[0] & 0xFF, self.tx[1] & 0xFFFFFF
                n = self.regs.get(self.CTRLR1, 0) + 1
                if op in (0x03, 0x0B, 0x3B, 0x6B, 0xBB, 0xEB):
                    self.rx += list(self.flash[addr:addr + n])
                    self.reads = getattr(self, "reads", 0) + 1
                else:
                    self.errors.append(f"unexpected receive-only command {op:#04x}")
                self.tx = []
            return
        # Our driver holds chip select with 0xA1001080 = 2; the vendor's selects through SER and ends a command by
        # disabling the controller. Status and ID reads (one opcode, EEPROM mode) work the same in both.
        vendor_cs = self.regs.get(self.CS) != 2
        if off == self.DR and vendor_cs and self.regs.get(self.SSIENR, 1):
            if not (tmod == 3 and not self.tx and value & 0xFF in (0x9F, 0x05, 0x35, 0x15)):
                self.tx.append(value & 0xFF)
                return
        if off == self.SSIENR and value == 0 and self.tx and vendor_cs:
            self.command(self.tx)
            self.tx = []
        super().write(off, value)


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


def csa1_channel(chmap, index):
    """RF channel of an unmapped channel index under BLE channel selection #1 at 4 Mbit/s (docs/hardware.md): an index
    outside the 40-bit map is replaced by the (index mod used-count)-th used index."""
    used = [i for i in range(40) if chmap[i // 8] >> (i % 8) & 1]
    mapped = index if index in used else used[index % len(used)]
    return ((mapped >> 1) + 1) * 4


def srf_host_answer(pkt, pipe, pid, host_addr, gen):
    """The answer of a paired SmartRF host (dongle fw 0x0102, srf_link_layer_host.c) to a device's packet, as
    (payload, pid, pipe), or None. Byte 0 is the link-layer header: bits 4:0 the type (0x10 control, 0x11 pairing,
    0x12 data), bit 7 a mode flag the host follows. Control and pairing packets carry an opcode word at bytes 1-4."""
    if not pkt:
        return None
    kind = pkt[0] & 0x1F
    op = int.from_bytes(pkt[1:5], "little") if len(pkt) >= 5 else None
    if kind == 0x10 and op == 0 and pipe == 0:  # connect request -> connect response (20 bytes, 0x130118B4)
        return bytes([0x10]) + (1).to_bytes(4, "little") + bytes(15), 0, 0
    if kind == 0x10 and op == 2:  # disconnect request -> disconnect response (5 bytes, 0x13011962)
        return bytes([0x10]) + (3).to_bytes(4, "little"), 0, 0
    if kind == 0x11 and op == 0 and pipe == 6 and len(pkt) >= 9:  # pair request -> pair response (0x13011EB2)
        dev = int.from_bytes(pkt[5:9], "little")
        info = struct.pack("<5I", 0xF180D485, dev, host_addr, gen, dev ^ host_addr ^ gen)
        return bytes([0x11]) + (1).to_bytes(4, "little") + info, 0, 6
    if kind == 0x12:  # data -> empty data packet (1 byte); the caller replaces the PID with the stored one
        return bytes([0x12 | (pkt[0] & 0x80)]), pid, 0
    return None


class Kscan:
    """The key-scan block `kscan` at 0xB0800000 (docs/hardware.md, "The kscan controller") in its DMA mode, as far as
    fw 1.13's driver and firmware/src/kscan.rs use it, with scripted key changes (--kscan). Each change is one event
    byte, row << 5 | kscan column, written by "DMA" into the current buffer (+0x1018 + 8 i: SRAM offset, +0x101C + 8 i:
    length; +0x1038 = buffers - 1); a full buffer sets DMA status bit i (+0x1010, write 1 to clear) and the next
    buffer follows; a partly filled one sets bit 4 after --kscan-timeout us, with the position in +0x1014 (bytes << 16
    | buffer). Hypotheses, as fw 1.13's driver reads them: an event toggles the key; +0x18 bit 16 (enable) makes the
    block raise +0x1C bit 16 (cleared by writing it to +0x20) at its next scan, with the current key levels in the row
    words +0x3C + 4 row (bit = kscan column). Every new status bit sets interrupt 45 pending in the CLIC. Times are the
    emulator's microseconds (the engine timer), from the block's first enable (+0x28 bit 0 and +0x1004 bit 0).
    A change written `T:+K!` / `T:-K!` changes the key's level without an event byte (a lost edge). With rows_period
    (--kscan-rows-period) the block raises +0x1C bit 16 only at the next multiple of that period from its first enable,
    as measured on silicon for +0x38 (docs/hardware.md); the row words stay live."""

    BASE, SIZE, IRQ = 0xB0800000, 0x2000, 45
    # Key-index column -> kscan column: fw 1.13's table at 0x2000C204 maps kscan columns 8-15 to key-index columns
    # 15, 14, 13, 12, 8, 9, 10, 11 (docs/layout.md); this is its inverse.
    KCOL = list(range(8)) + [12, 13, 14, 15, 11, 10, 9, 8]

    def __init__(self, uc, script, timeout_us, rows_period=0):
        self.uc = uc
        self.script = sorted(script)
        self.timeout_us = timeout_us
        self.rows_period = rows_period
        self.row_due = None
        self.down = set()
        self.status = self.state = 0
        self.buf = self.pos = 0
        self.t0 = self.timeout_at = None
        self.r18 = self.r28 = self.r1004 = 0
        self.log = []
        self.delivered = self.missed = self.silent = self.wakes = 0

    @staticmethod
    def parse(spec):
        """`T:+K` / `T:-K`, comma-separated: key index K (row * 16 + column) pressed or released at T us; a trailing
        `!` makes the change silent (no event byte)."""
        out = []
        for item in spec.split(","):
            t, k = item.split(":")
            silent = k.endswith("!")
            out.append((int(t), int(k[1:].rstrip("!"), 0), k[0] == "+", silent))
        return out

    def reg(self, off):
        return struct.unpack("<I", self.uc.mem_read(self.BASE + off, 4))[0]

    def enabled(self):
        return self.r28 & 1 and self.r1004 & 1

    def irq(self):
        self.uc.mem_write(CLIC_INT + 4 * self.IRQ, b"\1")

    def rows(self):
        words = [0] * 12
        for k in self.down:
            words[k // 16] |= 1 << self.KCOL[k % 16]
        return words

    def on_write(self, off, value, now):
        """Before the CPU's write lands; the registers the model owns are restored in on_read."""
        if off == 0x18:
            self.r18 = value
            if not value & 0x10000:
                self.row_due = None
            elif self.row_due is None and self.rows_period and self.t0 is not None:
                self.row_due = self.t0 + ((now - self.t0) // self.rows_period + 1) * self.rows_period
        elif off == 0x28:
            self.r28 = value
        elif off == 0x1004:
            if value & 1 and not self.r1004 & 1:
                self.buf = self.pos = 0
                self.timeout_at = None
            self.r1004 = value
        elif off == 0x1010:
            self.status &= ~value
        elif off == 0x20:
            self.state &= ~value
        if self.t0 is None and self.enabled():
            self.t0 = now
            self.log.append(f"kscan: enabled at {now} us")

    def on_read(self, off):
        value = None
        if off == 0x1010:
            value = self.status
        elif off == 0x1014:
            value = self.pos << 16 | self.buf
        elif off == 0x1C:
            value = self.state
        elif 0x3C <= off < 0x3C + 4 * 12:
            value = self.rows()[(off - 0x3C) // 4]
        if value is not None:
            self.uc.mem_write(self.BASE + off, struct.pack("<I", value))

    def next_due(self):
        """The next model time (us) at which step() has something to do, or None."""
        due = []
        if self.t0 is not None and self.script:
            due.append(self.t0 + self.script[0][0])
        if self.row_due is not None:
            due.append(self.row_due)
        if self.timeout_at is not None:
            due.append(self.timeout_at)
        return min(due) if due else None

    def step(self, now):
        if self.r18 & 0x10000 and self.enabled() and not self.state & 0x10000 and \
                (self.row_due is None or self.row_due <= now):
            self.state |= 0x10000
            self.row_due = None
            self.irq()
        while self.t0 is not None and self.script and self.t0 + self.script[0][0] <= now:
            t, k, down, silent = self.script.pop(0)
            if down == (k in self.down):
                sys.exit(f"--kscan: key {k} is already {'down' if down else 'up'} at {t} us")
            (self.down.add if down else self.down.discard)(k)
            what = f"kscan: {now - self.t0} us: key {k} {'down' if down else 'up'}"
            if not self.enabled():
                self.missed += 1
                self.log.append(f"{what}, block off: no event")
                continue
            if silent:
                self.silent += 1
                self.log.append(f"{what}, silent: no event byte")
                continue
            byte = (k // 16) << 5 | self.KCOL[k % 16]
            self.log.append(f"{what}, event byte {byte:#04x} into buffer {self.buf} at {self.pos}")
            self.event(byte, now)
        if self.timeout_at is not None and self.timeout_at <= now:
            self.timeout_at = None
            if self.pos:
                self.status |= 0x10
                self.irq()

    def event(self, byte, now):
        n = (self.reg(0x1038) & 3) + 1
        addr = 0x20000000 | self.reg(0x1018 + 8 * self.buf) & 0x0FFFFFFF
        size = self.reg(0x101C + 8 * self.buf) or 0x20
        self.uc.mem_write(addr + self.pos, bytes([byte]))
        self.delivered += 1
        self.pos += 1
        if self.pos >= size:
            self.status |= 1 << self.buf
            self.buf, self.pos = (self.buf + 1) % n, 0
            self.timeout_at = None
            self.irq()
        else:
            self.timeout_at = now + self.timeout_us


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
    ap.add_argument("--watch", type=lambda s: [int(v, 16) for v in s.split(",")], default=[],
                    help="ADDR,... (hex): log every entry with a0-a3 and ra, and the return value in a0")
    ap.add_argument("--efuse", type=bytes.fromhex,
                    help="32 eFuse bytes (hex) for a model of the reader at 0xB0C00000 (default: polled answers)")
    ap.add_argument("--time-scale", type=int, default=1,
                    help="mtime ticks and mcycle cycles per emulated instruction (default 1, as at one instruction per "
                         "cycle); larger values let timeouts and busy-wait delays expire sooner")
    ap.add_argument("--ram", type=lambda v: int(v, 0),
                    help="run a raw RAM image (our probe) stored at this address instead of the flash dump's bank, "
                         "entered like the loader's stage 1 enters it, with boot mode 3")
    ap.add_argument("--image", help="the raw RAM image for --ram")
    ap.add_argument("--poke", action="append", default=[], metavar="ADDR=VALUE@INSNS",
                    help="write a byte at an instruction count (repeatable)")
    ap.add_argument("--no-answer", type=parse_ranges, default=[],
                    help="START-END,... (hex): never answer reads here as polled (registers read by shared helpers)")
    ap.add_argument("--read-seq", action="append", default=[], metavar="ADDR:N:VALUE",
                    help="the register reads 0 N times, then VALUE once, and again (repeatable); replaces the polled "
                         "answers for it, the same for every reading instruction")
    ap.add_argument("--dump-tx", action="store_true",
                    help="at every SmartRF transmit start (0xA0200008 = 2), print the DMA buffer, the channel, base "
                         "address and the pipe registers")
    ap.add_argument("--irq", action="append", default=[], metavar="N:PERIOD[:ADDR=VALUE,...]",
                    help="every PERIOD instructions, preset the registers and set interrupt N pending (repeatable); "
                         "e.g. 60:20000:a0200010=20,a0200190=1 for a SmartRF 'done' without a valid packet")
    ap.add_argument("--srf-host", nargs="?", const="ed31ac4a:afa0cfa9", metavar="ADDR:GEN",
                    help="model a paired SmartRF host (the dongle) for a device image: every transmission gets its "
                         "'done' interrupt, and the next reception gets the host's answer (or a 'done' without a "
                         "valid packet): connect and disconnect responses, a pair response with the host address and "
                         "generator word ADDR:GEN (hex, default the dongle's), and a 1-byte acknowledgement with the "
                         "PID the host stored last (the previous packet's) for data packets. Once connected, the host "
                         "keeps its own event schedule "
                         "(see the --srf-host-* options): a packet is only heard on the expected channel, within an "
                         "event's receive window or between events on the last answered event's channel")
    ap.add_argument("--srf-host-off", type=lambda s: tuple(int(v) for v in s.split("-")), metavar="START-END",
                    help="--srf-host: the host hears nothing from START to END us on the engine timer (decimal), as if "
                         "it were unplugged; for checking that the device gives the link up and connects again")
    ap.add_argument("--srf-host-fw", choices=("0102", "105"), default="0102",
                    help="--srf-host: the dongle firmware whose link layer the host follows (default 0102). 105: the "
                         "first packet heard after each host event is dropped unanswered (1.05's aborted-reception "
                         "flag), answers carry the received PID (only stored + 1 is new, the stored PID a duplicate, "
                         "any other PID dropped unanswered; nothing stored after a connect), and the next event is "
                         "timed from the start of every answered event-start packet and of the first answered packet "
                         "after a host event, with no latency (--srf-host-anchor and --srf-host-latency do not apply)")
    ap.add_argument("--srf-host-anchor", choices=("rx", "tx", "grid"), default="tx",
                    help="--srf-host: what an event-start packet (header bit 6) re-times the host's next event from "
                         "(next = anchor + interval): rx = the start of the device's packet, tx = the start of the "
                         "host's answer (default; the dongle reads 0xA0200094 after its answer's transmit start), "
                         "grid = no re-timing, events every interval exactly")
    ap.add_argument("--srf-host-turnaround", type=int, default=20, metavar="US",
                    help="--srf-host: the host's answer goes out this many us after the start of the device's packet, "
                         "or when the device starts receiving if that is later (default 20, probe 0.6/0.7's answer "
                         "delay, which fw 1.13 accepted on air)")
    ap.add_argument("--srf-host-latency", type=int, default=20, metavar="US",
                    help="--srf-host: us from the host's event timer to its reading of the time for the next one "
                         "(next = timer + latency + interval when no event-start packet re-times it; default 20, "
                         "assumed, not measured; not used with --srf-host-anchor grid)")
    ap.add_argument("--srf-host-window", default="0:next", metavar="EARLY[:LATE]",
                    help="--srf-host: us before its event time at which the host hops to the event's channel, and "
                         "us after it within which an event-start packet still counts as the event's packet; 'next' "
                         "= until the next event (default 0:next, the dongle's code); a single number is used for "
                         "both sides. The host listens on the event's channel until the next event in every case")
    ap.add_argument("--srf-host-ppm", type=float, default=0.0,
                    help="--srf-host: the host's clock runs this many ppm fast against the emulator's engine timer "
                         "(negative: slow)")
    ap.add_argument("--srf-loss-up", type=float, default=0.0, metavar="P",
                    help="--srf-host: fraction of the device's packets that the host would hear but loses (default 0)")
    ap.add_argument("--srf-loss-down", type=float, default=0.0, metavar="P",
                    help="--srf-host: fraction of the host's answers that the device does not receive (default 0); the "
                         "host has already accepted the packet, so the device's retry repeats its PID")
    ap.add_argument("--srf-bad-ch", default="", metavar="CH:P,...",
                    help="--srf-host: per-RF-channel uplink loss probability CH:P,... (e.g. 16:0.9,44:0.9)")
    ap.add_argument("--srf-seed", type=int, default=1,
                    help="--srf-host: seed of the loss draws (default 1), so a run is repeatable")
    ap.add_argument("--srf-host-data", action="append", default=[], metavar="US:HEX",
                    help="--srf-host: from US on the engine timer (decimal), the answer to the device's next new data "
                         "packet carries this host data after its header (header bit 5 set, as from the dongle's answer "
                         "queue), once; e.g. 02aa10 is an output report AA 10 on the dongle's interface 1 (repeatable, "
                         "in order). The device's vendor replies (data payloads 12 AA ...) are printed at the end")
    ap.add_argument("--srf-time-scale", type=float,
                    help="engine timer (0xA0200090) us per instruction (default --time-scale; may be a fraction): "
                         "e.g. 0.05 = the CPU runs 20 instructions per us, so the code's own delays around the radio "
                         "come out near the silicon's, while --time-scale keeps the RTOS tick fast")
    ap.add_argument("--srf-latch", choices=("tx", "compare"), default="tx",
                    help="--srf-host: what the engine's 0xA0200094 latches: tx = the compare time and every transmit "
                         "start (default; fits fw 1.13's events every 100.06-100.32 ms on air, hypothesis), compare = "
                         "only the compare time")
    ap.add_argument("--srf-delay", type=int, default=200,
                    help="instructions from a transmit or receive start to its interrupt under --srf-host, and from a "
                         "transmit start to its end under --srf-device")
    ap.add_argument("--srf-device", action="store_true",
                    help="model the paired keyboard (a SmartRF device) for a host image (the probe's `radio host`): "
                         "connect requests every 1352 us on channel 4 until a valid connect response, then one data "
                         "packet per connection event on the hopped channel, retried until answered with its PID, and "
                         "key reports sent at once between events on the last event's channel (the summary gives "
                         "their latency); times on the engine timer (use --time-scale 1)")
    ap.add_argument("--srf-window", type=int, default=200,
                    help="--srf-device: us after a packet within which the answer must start (the keyboard's receive "
                         "timeout is 200 us)")
    ap.add_argument("--log", action="store_true",
                    help="our images: print the text in the console's log ring (SRAM 0x20000000, as "
                         "tools/emu-firmware.py --log) at the end")
    ap.add_argument("--kscan", metavar="T:+K,T:-K,...",
                    help="model the key-scan block kscan (class Kscan) with these key changes: key index K (row * 16 + "
                         "column; decimal or 0x) pressed (+) or released (-) T us (engine timer) after the block's "
                         "first enable; '' for the model without key changes. Also runs the us timer 0xB0101014 on "
                         "the engine timer and lets M3's idle sleep wake on interrupt 45")
    ap.add_argument("--kscan-timeout", type=int, default=100, metavar="US",
                    help="--kscan: us after an event until a partly filled DMA buffer is reported (status bit 4; "
                         "default 100, a guess: the silicon's value is not known)")
    ap.add_argument("--kscan-rows-period", type=int, default=0, metavar="US",
                    help="--kscan: raise the row-word report only at multiples of this period from the block's first "
                         "enable (silicon: the +0x38 period, 10 000 under fw 1.13); default 0: at the next step")
    ap.add_argument("--dump", action="append", default=[], metavar="ADDR:LEN",
                    help="print LEN bytes of memory at ADDR (hex) at the end (repeatable)")
    ap.add_argument("--dump-iodma", action="store_true",
                    help="snapshot --dump regions when IODMA starts (0xB0D00004=1) and print the last complete snapshot")
    args = ap.parse_args()
    engine_scale = args.srf_time_scale if args.srf_time_scale is not None else args.time_scale

    dump = open(args.flash, "rb").read()
    flash = bytearray(dump.ljust(XIP_SIZE, b"\xff"))
    if args.ram is None:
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
    if args.ram is None:
        image = bytearray(flash[args.bank + src:args.bank + src + copy])
        struct.pack_into("<I", image, 0x38, args.bank)
        uc.mem_write(load, bytes(image))
    else:
        entry = args.ram - 0x10000000
        uc.mem_write(args.ram, open(args.image, "rb").read())
        uc.mem_write(0xB0700008, struct.pack("<I", 3))
    pokes = sorted((int(at), int(a, 16), int(v, 0)) for a, rest in (p.split("=") for p in args.poke)
                   for v, at in [rest.split("@")])
    for item in args.set:
        a, v = (int(x, 0) for x in item.split("="))
        uc.mem_write(a, struct.pack("<I", v))
    spi = Flash(uc, flash, bytes.fromhex(args.jedec))
    kscan = Kscan(uc, Kscan.parse(args.kscan) if args.kscan else [], args.kscan_timeout, args.kscan_rows_period) \
        if args.kscan is not None else None

    traced = (lambda a: True) if not args.trace else (lambda a: any(lo <= a < hi for lo, hi in args.trace))
    read_seq = {int(a, 16): [int(n), int(v, 16), 0] for a, n, v in (x.split(":") for x in args.read_seq)}
    injected = []
    for spec in args.irq:
        parts = spec.split(":")
        regs = [tuple(int(x, 16) for x in kv.split("=")) for kv in parts[2].split(",")] if len(parts) > 2 else []
        injected.append({"n": int(parts[0]), "period": int(parts[1]), "next": int(parts[1]), "regs": regs})
    st = {"insns": 0, "idle": 0, "last_pc": 0, "unhandled": None}
    srf = None
    bad_ch = (
        {int(c): float(p) for item in args.srf_bad_ch.split(",") if item for c, p in [item.split(":")]}
        if args.srf_bad_ch else {}
    )
    fw105 = args.srf_host_fw == "105"
    if args.srf_host:
        host_addr, gen = (int(x, 16) for x in args.srf_host.split(":"))
        srf = {"role": "host", "mode": None, "due": None, "answer": None, "crc": 0x3A5C11, "host": (host_addr, gen),
               "timer_events": 0, "link": None, "last_pid": 0, "pending": None, "stats": collections.Counter(),
               "offsets": [], "logged": 0, "last_payload": None, "rng": random.Random(args.srf_seed),
               "types": collections.Counter(), "host_data": sorted((int(us), bytes.fromhex(h)) for us, h in
                                                                  (d.split(":") for d in args.srf_host_data)),
               "vendor": [], "aborted": False, "invalidated_at": None, "after_invalid": []}
        early, _, late = args.srf_host_window.partition(":")
        late = late or early
        srf["window"] = (int(early), None if late == "next" else int(late))
        if fw105:
            timing = ("next event = the start of the device's anchoring packet + interval (dongle 1.05: its latch "
                      "less txen_sync_offset_us), else the last event + interval; the first packet heard after each "
                      "event is dropped (aborted-reception flag)")
        else:
            timing = (f"next event = {args.srf_host_anchor} anchor + interval "
                      + {"rx": "(anchor: the start of the device's event-start packet)",
                         "tx": f"(anchor: the answer's start, {args.srf_host_turnaround} us after the device's "
                               "event-start packet or when it starts receiving if later)",
                         "grid": "(a strict grid)"}[args.srf_host_anchor]
                      + (f", without one timer + {args.srf_host_latency} us + interval"
                         if args.srf_host_anchor != "grid" else ""))
        print(f"srf host (dongle {args.srf_host_fw}): {timing}; window -{srf['window'][0]}/"
              f"+{'next event' if late == 'next' else late} us; clock {args.srf_host_ppm:+g} ppm; injected loss up "
              f"{args.srf_loss_up:g} down {args.srf_loss_down:g} (seed {args.srf_seed})")
    elif args.srf_device:
        srf = {"role": "device", "mode": None, "due": None, "timer_events": 0, "phase": "connecting", "sent": None,
               "index": 10, "hop": 5, "map": bytes.fromhex("4000100001"), "seq": 0, "event": 0, "tries": 0,
               "failed": 0, "stats": collections.Counter(), "deliver": None, "cur_ch": None,
               "keys": collections.deque(), "key_t": 1 << 40, "key_down": False, "key_latency": []}
    csrs = {0x7E1: 0x14}
    polls = collections.Counter()
    last_read = {}
    restore = {}  # register -> (pc of the polling loop, value before it was answered)
    answered = collections.Counter()
    writes = collections.Counter()
    events = []
    mapped_late = []
    dump_specs = [(int(a, 16), int(n, 16)) for a, n in (s.split(":") for s in args.dump)]
    iodma_dumps = {}

    def on_write(uc, access, addr, size, value, _):
        st["idle"] = 0
        restore.pop(addr & ~3, None)
        if SSI <= addr < SSI + SSI_SIZE:
            spi.write(addr - SSI, value)
            if args.trace and traced(addr):
                events.append(f"{st['insns']:>10}  pc {uc.reg_read(UC_RISCV_REG_PC):#010x}  W {addr:#010x} = "
                              f"{value:#010x} ({size})")
            return
        writes[addr & ~0xFFF] += 1
        if kscan is not None and Kscan.BASE <= addr < Kscan.BASE + Kscan.SIZE:
            kscan.on_write(addr - Kscan.BASE, value, srf_time())
        if srf is not None and addr == 0xA0200008:
            # 2 = transmit, 1 = receive; anything else (0xC) stops the engine. The buffer and the DMA registers may
            # be written after the start, so the packet is read when the interrupt is due.
            srf["mode"] = {2: "tx", 1: "rx"}.get(value)
            srf["due"] = st["insns"] + args.srf_delay if srf["mode"] else None
            if srf["role"] == "device" and srf["mode"] == "rx":
                srf_device_arm()
            if srf["mode"] == "tx":
                srf["tx_start"] = srf_time()
                if srf["role"] == "host" and args.srf_latch == "tx":
                    uc.mem_write(0xA0200094, struct.pack("<I", srf_now()))
            if srf["role"] == "host" and srf["mode"] == "rx":
                srf["rx_start"] = srf_time()
                if srf["answer"] is None:
                    # Nothing to receive: the reception ends when the device's receive window (0xA0200074 bits
                    # 23:8, us) runs out, as on air, not after --srf-delay.
                    window = struct.unpack("<I", uc.mem_read(0xA0200074, 4))[0] >> 8 & 0xFFFF
                    srf["due"] = st["insns"] + max(args.srf_delay, int(-(-window // engine_scale)))
        if srf is not None and addr == 0xA0200014:
            # Acknowledge: clear the written status bits (the register reads 0, see on_read).
            status = struct.unpack("<I", uc.mem_read(0xA0200010, 4))[0]
            uc.mem_write(0xA0200010, struct.pack("<I", status & ~value))
        if args.dump_tx and addr == 0xA0200008 and value == 2:
            word = lambda a: struct.unpack("<I", uc.mem_read(a, 4))[0]
            buf, n = 0x20000000 | word(0xA0208018), word(0xA020801C)
            data = bytes(uc.mem_read(buf, min(n, 255)))
            events.append(f"{st['insns']:>10}  TX ch {word(0xA0200134) & 0xFF} base {word(0xA0200024):#010x} "
                          f"a0200048 {word(0xA0200048):#x} a0200020 {word(0xA0200020):#010x} "
                          f"{n} bytes @{buf:#010x}: {data.hex(' ')}")
        if args.dump_iodma and addr == 0xB0D00004 and value == 1:
            for a, n in dump_specs:
                iodma_dumps[(a, n)] = bytes(uc.mem_read(a, n))
        if traced(addr):
            pc = uc.reg_read(UC_RISCV_REG_PC)
            events.append(f"{st['insns']:>10}  pc {pc:#010x}  W {addr:#010x} = {value:#010x} ({size})")

    def on_read(uc, access, addr, size, value, _):
        if SSI <= addr < SSI + SSI_SIZE:
            spi.read(addr - SSI)
            return
        if MTIME <= addr < MTIME + 8 or CLINT <= addr < CLINT + 0x10000:
            return
        if srf is not None and addr & ~3 == 0xA0200090:
            uc.mem_write(0xA0200090, struct.pack("<I", srf_now()))
            return
        if srf is not None and addr & ~3 == 0xA0200014:
            uc.mem_write(0xA0200014, bytes(4))
            return
        if kscan is not None and (Kscan.BASE <= addr < Kscan.BASE + Kscan.SIZE or addr & ~3 == 0xB0101014):
            st["idle"] = 0
            if addr & ~3 == 0xB0101014:
                uc.mem_write(0xB0101014, struct.pack("<I", srf_now()))
            else:
                kscan.on_read((addr & ~3) - Kscan.BASE)
            if args.reads and traced(addr):
                v = int.from_bytes(uc.mem_read(addr, size), "little")
                events.append(f"{st['insns']:>10}  pc {uc.reg_read(UC_RISCV_REG_PC):#010x}  R {addr:#010x} -> "
                              f"{v:#010x} ({size})")
            return
        if addr & ~3 in read_seq:
            n, value, count = read_seq[addr & ~3]
            uc.mem_write(addr & ~3, struct.pack("<I", value if count == n else 0))
            read_seq[addr & ~3][2] = 0 if count == n else count + 1
            return
        if any(lo <= addr < hi for lo, hi in args.no_answer):
            return
        if args.efuse and EFUSE <= addr < EFUSE + 0x14:
            # Reader as our soc::efuse_read drives it: control (+0) with the byte address in bits 8:4 and start in
            # bit 0 (done at once), status (+8) ready (bit 8) and idle, data (+0xC).
            ctrl = struct.unpack("<I", uc.mem_read(EFUSE, 4))[0]
            uc.mem_write(EFUSE, struct.pack("<I", ctrl & ~1))
            uc.mem_write(EFUSE + 8, struct.pack("<I", 0x100))
            uc.mem_write(EFUSE + 0xC, struct.pack("<I", args.efuse[(ctrl >> 4) & 0x1F]))
            return
        pc = uc.reg_read(UC_RISCV_REG_PC)
        key = (pc, addr & ~3)
        # A register answered for one polling loop gets its value back when other code reads it.
        if addr & ~3 in restore and restore[addr & ~3][0] != pc:
            uc.mem_write(addr & ~3, struct.pack("<I", restore.pop(addr & ~3)[1]))
        # A polling loop reads the same register again soon; reads further apart start a new count.
        if st["insns"] - last_read.get(key, -1 << 40) > POLL_GAP:
            polls[key] = 0
        last_read[key] = st["insns"]
        polls[key] += 1
        if polls[key] % args.poll_limit == 0:
            word = struct.unpack("<I", uc.mem_read(addr & ~3, 4))[0]
            restore.setdefault(addr & ~3, (pc, word))
            n = answered[key]
            uc.mem_write(addr & ~3, struct.pack("<I", ANSWERS[n % len(ANSWERS)](word)))
            answered[key] += 1
        else:
            st["idle"] = 0
        if args.reads and traced(addr):
            v = int.from_bytes(uc.mem_read(addr, size), "little")
            events.append(f"{st['insns']:>10}  pc {pc:#010x}  R {addr:#010x} -> {v:#010x} ({size})")

    # --srf-host, the host's link layer as far as timing goes (dongle 0x0102, srf_link_layer_host.c, transport
    # 0x3000AD4E; docs/hardware.md). Not connected, it listens on channel 4 at the pairing address and answers connect,
    # disconnect and pair requests. A connect request gives the interval, the first-event delay, the missed-event limit
    # and the hop parameters. Connected, it runs its own event timer on its own clock (--srf-host-ppm), as the
    # dongle's code does: at each timer event (EARLY us before its time with --srf-host-window) it aborts the running
    # reception, counts the missed-event counter up, hops and listens on the new channel until the next timer event,
    # whatever happens; the next timer event is set to timer + latency + interval. A data packet with header bit 6 (an
    # event-start packet) on that channel, within LATE us of the event time (default: any time before the next event),
    # resets the counter and re-times the next event from the anchor (--srf-host-anchor); every such packet does,
    # retries too. The link is lost when the counter exceeds the request's limit (16). Packets without bit 6 (reports
    # between events) are answered but time nothing. A data packet is answered with the PID the host stored last, and
    # only then is its own PID stored (dongle 0x3000A33C-0x3000A344 transmit with state bits 17:16, 0x3000A3A8-
    # 0x3000A3C8 store; docs/hardware.md "The PID rule"): a new packet gets the previous PID, a retransmission its own.
    # One with the stored PID is answered, but its payload is dropped (dongle 0x3000A24E). The stored PID starts at 0
    # (inference: zeroed RAM) and survives reconnects: no code clears state bits 17:16 except the store at 0x3000A3B0.
    # --srf-host-fw 105 follows dongle 1.05 instead (docs/hardware.md, "Dongle 1.05's host, connected"): its event
    # (0x3000A5FE) stops the running reception through 0x3000ACD4, which flags it as aborted (gp+0x18D), and the radio
    # interrupt 0x3000ADB8 then zeroes the status of the next reception, so the first packet heard after each event is
    # dropped unanswered (connect requests after a link loss too). Data packets follow 1.05's PID rule (0x3000A6AA-
    # 0x3000A88A): nothing stored (after a connect) or the stored PID + 1 is new (stored, answered with its own PID, with
    # host data if any); the stored PID is a duplicate (answered empty, payload dropped); any other PID is dropped
    # unanswered. An answered data packet with header bit 6, or the first answered one after a host event, re-times the
    # next event to its latch less txen_sync_offset_us + interval (transport 0x3000B188 event 13), i.e. the start of the
    # device's packet + interval, and resets the counter; a timer event sets the next one to its own time + interval
    # (event 12). The first event comes the first-event delay after the start of the connect response (event 7).
    def host_clock(t):
        """The host's clock at engine time t."""
        return t + t * args.srf_host_ppm / 1e6

    def host_log(line, always=False):
        if always or srf["logged"] < 400:
            srf["logged"] += not always
            events.append(f"{st['insns']:>10}  host {line}")

    def host_hop(link):
        link["ech"] = csa1_channel(link["map"], link["index"])
        link["index"] = (link["index"] + link["hop"]) % 37

    def host_advance(d):
        """Run the host's event timer up to its clock time d."""
        link = srf["link"]
        while link is not None and d >= link["e"] - srf["window"][0]:
            if link["n"] >= 0 and not link["got"]:
                srf["stats"]["events missed"] += 1
                host_log(f"missed event {link['n']} on ch {link['ch']} (at {link['start']:.0f})", True)
            link["missed"] += 1
            if link["missed"] > link["limit"]:
                srf["stats"]["link losses"] += 1
                host_log(f"gave the link up: missed-event counter {link['missed']} (host clock {d:.0f})", True)
                srf["link"] = link = None
                break
            link["n"] += 1
            link["ch"], link["start"], link["got"] = link["ech"], link["e"], False
            host_hop(link)
            if fw105:
                srf["aborted"] = link["first_valid"] = True
                link["e"] += link["T"]
            else:
                link["e"] += link["T"] + (args.srf_host_latency if args.srf_host_anchor != "grid" else 0)

    def dropped_aborted(what, t):
        """--srf-host-fw 105: the first packet heard after a host event is dropped unanswered (the aborted flag)."""
        if not srf["aborted"]:
            return False
        srf["aborted"] = False
        srf["invalidated_at"] = t
        srf["stats"]["dropped by the aborted flag"] += 1
        host_log(f"dropped by the aborted flag (the first packet after the host's event) {what}")
        return True

    def lost_up(what, ch=None):
        """--srf-loss-up / --srf-bad-ch: the host would hear this packet, but it is lost on the way (deterministic, --srf-seed)."""
        p = max(args.srf_loss_up, bad_ch.get(ch, 0.0) if ch is not None else 0.0)
        if p and srf["rng"].random() < p:
            srf["stats"]["lost up"] += 1
            host_log(f"lost (--srf-loss-up) {what}")
            return True
        return False

    def host_hear(pkt, pipe, pid, ch, base, t):
        """The host's answer to a device packet that started at engine time t, or None if it does not hear it."""
        stats = srf["stats"]
        d = host_clock(t)
        host_advance(d)
        link = srf["link"]
        what = f"at {t} ch {ch} pipe {pipe} pid {pid}: {pkt.hex(' ')}"
        kind = pkt[0] & 0x1F if pkt else None
        if args.srf_host_off and args.srf_host_off[0] <= t < args.srf_host_off[1]:
            stats["deaf (--srf-host-off)"] += 1
            host_log(f"off, missed {what}")
            return None
        if link is None:
            if ch != CONNECT_CH or base != PAIR_BASE:
                stats["wrong channel" if ch != CONNECT_CH else "wrong address"] += 1
                host_log(f"not connected, listens on ch {CONNECT_CH} at {PAIR_BASE:#010x}; missed {what}")
                return None
            if fw105 and dropped_aborted(what, t):
                return None
            if lost_up(what):
                return None
            answer = srf_host_answer(pkt, pipe, pid, *srf["host"])
            if answer is None or kind == 0x12:
                stats["ignored (not connected)"] += 1
                host_log(f"not connected, ignored {what}")
                return None
            if answer[0][:5] == bytes([0x10, 1, 0, 0, 0]) and len(pkt) >= 20:
                link = {"T": int.from_bytes(pkt[5:9], "little"), "first": int.from_bytes(pkt[9:11], "little"),
                        "limit": pkt[12] or 16, "index": pkt[13], "hop": pkt[14], "map": pkt[15:20], "n": -1,
                        "missed": 0, "ch": None, "start": None, "got": False, "first_valid": False}
                host_hop(link)
                # Timed from the response's start once it is known (1.05: 0xA0200094 + the first-event delay).
                from_response = fw105 or args.srf_host_anchor != "rx"
                link["e"] = d + link["first"] + (args.srf_host_turnaround if from_response else 0)
                if from_response:
                    srf["pending"] = (link, link["first"])
                srf["link"] = link
                if fw105:  # 1.05 starts with nothing stored; 0x0102 keeps its stored PID and payload (see above)
                    srf["last_pid"] = srf["last_payload"] = None
                stats["connects"] += 1
                stats["reconnects"] += stats["connects"] > 1
                host_log(f"connected by the request {what}; first event on ch {link['ech']}", True)
            else:
                host_log(f"heard {what}")
            srf["invalidated_at"] = None  # only data packets that follow a dropped one are timed
            return answer
        if base != srf["host"][1]:
            stats["wrong address"] += 1
            host_log(f"wrong address {base:#010x}, missed {what}")
            return None
        if link["n"] < 0:
            stats["out of window"] += 1
            host_log(f"not listening yet (first event at {link['e']:.0f} on ch {link['ech']}); missed {what}")
            return None
        if ch != link["ch"]:
            stats["wrong channel"] += 1
            host_log(f"listens on ch {link['ch']} (event {link['n']}); missed {what}")
            return None
        if fw105 and dropped_aborted(what, t):
            return None
        if lost_up(what, ch):
            return None
        answer = srf_host_answer(pkt, pipe, pid, *srf["host"])
        note = ""
        if kind == 0x12:
            report = len(pkt) >= 2 and pkt[1] == 0x0B
            stored = srf["last_pid"]
            if fw105:
                answer = (answer[0], pid, answer[2])  # 1.05 answers with the PID received
                if stored is not None and pid not in (stored, (stored + 1) & 3):
                    stats["other-PID drops"] += 1
                    host_log(f"dropped {what} (PID neither the stored {stored} nor the next: no answer)", True)
                    return None
            else:
                answer = (answer[0], stored, answer[2])
                if pid != stored:
                    stats["answers with the previous PID"] += 1
                    note = f" (answered with the previous PID {stored})"
            if stored is not None and pid == stored:
                stats["duplicate-PID drops"] += 1
                stats["dropped key reports"] += report
                if pkt == srf["last_payload"] or srf["last_payload"] is None:
                    note = " (same PID as the last accepted packet: answered with it, dropped as a retry)"
                else:
                    stats["dropped new payloads"] += 1
                    stats["lost key reports"] += report
                    note = (f" (same PID as the last accepted packet {srf['last_payload'].hex(' ')}, other payload: "
                            "answered, payload dropped and LOST)")
            else:
                srf["last_pid"], srf["last_payload"] = pid, pkt
                stats["key reports"] += report
                if len(pkt) >= 2:  # what the dongle forwards (dongle 0x1300BEDC): 0x0B keyboard, 0x0E consumer, ...
                    srf["types"][pkt[1]] += 1
                if len(pkt) >= 2 and pkt[1] == 0xAA:  # to the dongle's interface 1 (dongle 0x1300BDD8)
                    srf["vendor"].append(pkt[1:])
                    note += f" (vendor reply {pkt[1:].hex(' ')})"
                if srf["host_data"] and srf["host_data"][0][0] <= t:
                    data = srf["host_data"].pop(0)[1]
                    answer = (bytes([answer[0][0] | 0x20]) + data, answer[1], answer[2])
                    note += f" (answered with host data {data.hex(' ')})"
            if srf["invalidated_at"] is not None:
                after = t - srf["invalidated_at"]
                srf["after_invalid"].append(after)
                srf["invalidated_at"] = None
                note += f" ({after} us after the dropped packet)"
        offset = d - link["start"]
        counted = False
        if kind == 0x12 and (pkt[0] & 0x40 or fw105 and link["first_valid"]):
            if srf["window"][1] is not None and offset > srf["window"][1]:
                stats["late event-start packets"] += 1
                note += f" (event-start packet {offset:+.0f} us after event {link['n']}: too late, not counted)"
            else:
                counted = not link["got"]
                if counted:
                    stats["events ok"] += 1
                    srf["offsets"].append(offset)
                else:
                    stats["event-start packets again"] += 1
                note += f" (event {link['n']}{'' if counted else ' again'}, {offset:+.0f} us)"
                link["got"], link["missed"] = True, 0
                if fw105:
                    link["first_valid"] = False
                    link["e"] = d + link["T"]
                else:
                    if args.srf_host_anchor != "grid":
                        anchor = d + (args.srf_host_turnaround if args.srf_host_anchor == "tx" else 0)
                        link["e"] = anchor + link["T"]
                    if args.srf_host_anchor == "tx":
                        srf["pending"] = (link, link["T"])
        else:
            stats["between events"] += 1
        if kind == 0x10 and pkt[1:5] == (2).to_bytes(4, "little"):
            srf["link"] = None
            stats["disconnects"] += 1
            note += " (disconnect request)"
        host_log(f"heard {what}{note}",
                 counted or "drop" in note or pkt[1:2] in (b"\x0b", b"\xaa") or "host data" in note)
        return answer

    def srf_interrupt():
        """--srf-host: end the current transmission or reception with SmartRF interrupt 60. Status bit 5 = done;
        a valid reception also has bits 2, 4 and 6 (the device's RX callback requires them)."""
        word = lambda a: struct.unpack("<I", uc.mem_read(a, 4))[0]
        put = lambda a, v: uc.mem_write(a, struct.pack("<I", v))
        status = lambda bits: put(0xA0200010, word(0xA0200010) | bits)
        buf = 0x20000000 | (word(0xA0208018) & 0x0FFFFFFF)
        ch, base = word(0xA0200134) & 0xFF, word(0xA0200024)
        if srf["mode"] == "tx":
            pkt = bytes(uc.mem_read(buf, word(0xA020801C) & 0xFF))
            pipe, pid = max(word(0xA0200048).bit_length() - 1, 0), (word(0xA020018C) >> 1) & 3
            srf["pending"] = None
            srf["answer"] = host_hear(pkt, pipe, pid, ch, base, srf["tx_start"])
            status(0x20)
            put(0xA0200190, 0)
        elif srf["answer"]:
            data, pid, pipe = srf["answer"]
            # The answer starts after the host's turnaround, but not before the device listens (with the default
            # --srf-delay a modelled transmission lasts 200 us, much longer than on air).
            sent = max(srf["tx_start"] + args.srf_host_turnaround, srf["rx_start"])
            if srf["pending"] is not None and srf["pending"][0] is srf["link"]:
                link, offset = srf["pending"]
                link["e"] = host_clock(sent) + offset
            srf["pending"] = None
            if args.srf_loss_down and srf["rng"].random() < args.srf_loss_down:
                # The host has accepted the packet and answered; the device does not get the answer.
                srf["stats"]["lost down"] += 1
                put(0xA0200114, 0)
                put(0xA0200190, 1)
                status(0x20)
                host_log(f"answer at {sent} lost (--srf-loss-down) on ch {ch} pid {pid}: {data.hex(' ')}")
                srf["answer"] = None
                srf["mode"] = srf["due"] = None
                uc.mem_write(CLIC_INT + 4 * 60, b"\1")
                return
            uc.mem_write(buf, data)
            srf["crc"] = (srf["crc"] * 0x343FD + 0x269EC3) & 0xFFFFFF
            put(0xA0200114, len(data) << 16 | pipe << 1)
            put(0xA0200190, pid << 1)
            put(0xA020005C, srf["crc"])
            put(0xA02000A4, sent & 0xFFFFFFFF)
            status(0x74)
            host_log(f"answered at {sent} ch {ch} pipe {pipe} pid {pid}: {data.hex(' ')}")
        else:
            put(0xA0200114, 0)
            put(0xA0200190, 1)
            status(0x20)
            host_log(f"silent on ch {ch} (done without a valid packet)")
        srf["answer"] = None if srf["mode"] == "rx" else srf["answer"]
        srf["mode"] = srf["due"] = None
        uc.mem_write(CLIC_INT + 4 * 60, b"\1")

    # --srf-device: the keyboard's side. Its transmissions are scheduled on the engine timer; a reception of the image
    # gets the first one that falls into its timeout and matches its channel, base address and pipe 0 prefix.
    # Key reports (a press and its release, `12 0B` + an 8-byte boot report, as on air) come at their own times, not
    # on the event grid. Like fw 1.13 (srf_send_data 0x30009CC4 -> link-layer event 5 -> 0x3000A4D6), the keyboard
    # sends a queued report at once on the channel of its last event, retrying until it is answered, as long as its
    # next event is at least 171 us away (0x3000AE6E); otherwise the report goes out at the next event.
    PAIR_BASE, CONN_BASE, REQUEST_PERIOD, RETRY_US, AIR_US = 0xF5D7F4F2, 0xAFA0CFA9, 1352, 300, 60
    CONNECT_CH = 4

    def dev_hop_channel():
        return csa1_channel(srf["map"], srf["index"])

    def dev_keys(upto):
        """Queue the key reports due up to `upto`: a press every 230 ms, released 45 ms later."""
        while srf["key_t"] <= upto:
            press = not srf["key_down"]
            key = 4 + srf["stats"]["presses"] % 20 if press else 0
            srf["keys"].append((srf["key_t"], bytes([0x12, 0x0B, 0, 0, key, 0, 0, 0, 0, 0])))
            srf["stats"]["presses"] += press
            srf["key_down"] = press
            srf["key_t"] += 45000 if press else 185000

    def dev_packets(now):
        """The device's next transmissions at or after `now`, in time order: (time, channel, base, payload, pid,
        kind, key time), kind "event" or "between"; key time is the report's time, or None for a keep-alive or a
        request. A report between events is retried continuously, so its time is when the image starts listening."""
        if srf["phase"] == "connecting":
            t = -(-now // REQUEST_PERIOD) * REQUEST_PERIOD
            req = bytes([0x10]) + bytes(4) + (100000).to_bytes(4, "little") + (65000).to_bytes(2, "little")
            req += bytes([0x0F, 0x10, srf["index"], srf["hop"]]) + srf["map"]
            return [(t, 4, PAIR_BASE, req, 0, "event", None)]
        dev_keys(srf["event"])
        head = srf["keys"][0] if srf["keys"] else None
        out = []
        if head is not None and srf["cur_ch"] is not None and max(now, head[0]) + 171 <= srf["event"]:
            out.append((max(now, head[0]), srf["cur_ch"], CONN_BASE, head[1], srf["seq"], "between", head[0]))
        t = max(now, srf["event"] + srf["tries"] * RETRY_US)
        if head is not None and head[0] <= srf["event"]:
            out.append((t, dev_hop_channel(), CONN_BASE, head[1], srf["seq"], "event", head[0]))
        else:
            out.append((t, dev_hop_channel(), CONN_BASE, bytes([0x52]), srf["seq"], "event", None))
        return out

    def dev_expire(now):
        """Account for a packet the image did not answer in time: the device retries, or gives the event up. A report
        sent between events is simply sent again."""
        sent = srf["sent"]
        if sent is None or now <= sent[0] + args.srf_window:
            return
        srf["sent"] = None
        if srf["phase"] == "connected" and sent[2] == "between":
            srf["stats"]["unanswered between"] += 1
        elif srf["phase"] == "connected":
            srf["tries"] += 1
            srf["stats"]["unanswered"] += 1
            if srf["tries"] > 20:
                dev_end_event(False)

    def dev_end_event(ok):
        srf["cur_ch"] = dev_hop_channel()
        srf["index"] = (srf["index"] + srf["hop"]) % 37
        srf["event"] += 100000
        srf["tries"] = 0
        srf["failed"] = 0 if ok else srf["failed"] + 1
        if srf["failed"] >= 16:
            srf["phase"] = "connecting"
            events.append(f"{st['insns']:>10}  device gave the link up")

    def srf_device_arm():
        word = lambda a: struct.unpack("<I", uc.mem_read(a, 4))[0]
        now = srf_now()
        dev_expire(now)
        # Events whose transmissions all passed while the image was not listening there.
        while srf["phase"] == "connected" and srf["sent"] is None and now > srf["event"] + 21 * RETRY_US:
            dev_end_event(False)
        timeout = word(0xA0200074) >> 8 & 0xFFFF
        ch_now = word(0xA0200134) & 0xFF
        listening = word(0xA0200024) in (PAIR_BASE, CONN_BASE) and word(0xA020004C) & 1 and \
            word(0xA0200028) & 0xFF == 0x5D
        srf["deliver"] = None
        srf["due"] = st["insns"] + max(int(-(-timeout // engine_scale)), 1)
        for t, ch, base, payload, pid, kind, key_t in dev_packets(now):
            if listening and ch == ch_now and base == word(0xA0200024) and t + AIR_US <= now + timeout:
                srf["deliver"] = (t + AIR_US, ch, payload, pid, kind, key_t)
                srf["due"] = st["insns"] + int(-(-(t + AIR_US - now) // engine_scale))
                break

    def srf_device_done():
        word = lambda a: struct.unpack("<I", uc.mem_read(a, 4))[0]
        put = lambda a, v: uc.mem_write(a, struct.pack("<I", v))
        status = lambda bits: put(0xA0200010, word(0xA0200010) | bits)
        buf = 0x20000000 | (word(0xA0208018) & 0x0FFFFFFF)
        now = srf_now()
        if srf["mode"] == "rx":
            if srf["deliver"]:
                t, ch, payload, pid, kind, key_t = srf["deliver"]
                uc.mem_write(buf, payload)
                put(0xA0200114, len(payload) << 16)
                put(0xA0200190, pid << 1 | 1)
                put(0xA020005C, 0x0073C1)
                put(0xA02000A4, t)
                status(0x2175)
                srf["sent"] = (t, payload, kind, key_t)
                srf["stats"]["sent"] += 1
                if srf["stats"]["sent"] <= 60:
                    events.append(f"{st['insns']:>10}  device sent at {t} us ch {ch} pid {pid} ({kind}): "
                                  f"{payload.hex(' ')}")
            else:
                status(0x40120)
        else:
            pkt = bytes(uc.mem_read(buf, word(0xA020801C) & 0xFF))
            pid, pipe = (word(0xA020018C) >> 1) & 3, max(word(0xA0200048).bit_length() - 1, 0)
            sent = srf["sent"]
            start = srf["tx_start"]
            late = sent is None or start - sent[0] > args.srf_window
            line = (f"{st['insns']:>10}  device heard at {start} us ch {word(0xA0200134) & 0xFF} pipe {pipe} pid {pid}"
                    f" flag {word(0xA020018C) & 1}: {pkt.hex(' ')}")
            if sent is not None:
                line += f" ({start - sent[0]} us after its packet)"
            if late:
                srf["stats"]["late"] += 1
                line += " LATE"
            elif srf["phase"] == "connecting":
                if pkt[:5] == bytes([0x10, 1, 0, 0, 0]) and len(pkt) == 20 and pipe == 0:
                    srf.update(phase="connected", event=sent[0] + 65000, seq=0, tries=0, failed=0, cur_ch=None,
                               keys=collections.deque(), key_t=sent[0] + 95000, key_down=False)
                    srf["stats"]["connects"] += 1
                    line += " -> connected"
                else:
                    line += " (not a connect response)"
            elif pkt[:1] in (b"\x12", b"\x92") and pid == srf["seq"]:
                srf["seq"] = (srf["seq"] + 1) & 3
                if sent[3] is not None:
                    srf["keys"].popleft()
                    srf["key_latency"].append(start - sent[3])
                    srf["stats"]["reports between" if sent[2] == "between" else "reports at events"] += 1
                if sent[2] == "event":
                    srf["stats"]["events"] += 1
                    dev_end_event(True)
            else:
                srf["tries"] += sent[2] == "event"
                srf["stats"]["rejected"] += 1
                line += f" REJECTED (wanted pid {srf['seq']})"
            srf["sent"] = None
            if srf["stats"]["heard"] < 60 or "REJ" in line or "LATE" in line and srf["stats"]["late"] < 20:
                events.append(line)
            srf["stats"]["heard"] += 1
            status(0x20)
        srf["mode"] = srf["due"] = None

    def srf_time():
        """The SmartRF engine's time (0xA0200090) in us, unwrapped: --srf-time-scale us per instruction."""
        return int(st["insns"] * engine_scale)

    def srf_now():
        """The engine's time counter as the register reads it."""
        return srf_time() & 0xFFFFFFFF

    def srf_timer():
        """--srf-host: the engine's compare timer. With interrupt bit 14 enabled (0xA020000C) and a compare value in
        0xA02000A8 that the counter has reached, latch it in 0xA0200094 and raise status bit 14."""
        word = lambda a: struct.unpack("<I", uc.mem_read(a, 4))[0]
        due = word(0xA02000A8)
        if not word(0xA020000C) & 0x4000 or due == 0xFFFFFFFF or (srf_now() - due) & 0xFFFFFFFF >= 0x80000000:
            return
        uc.mem_write(0xA0200094, struct.pack("<I", due))
        uc.mem_write(0xA02000A8, struct.pack("<I", 0xFFFFFFFF))
        uc.mem_write(0xA0200010, struct.pack("<I", word(0xA0200010) | 0x4000))
        uc.mem_write(CLIC_INT + 4 * 60, b"\1")
        srf["timer_events"] += 1
        if srf["timer_events"] <= 20:
            events.append(f"{st['insns']:>10}  srf timer at {due:#x}")

    def on_block(uc, addr, size, _):
        st["insns"] += max(size // 3, 1)
        st["idle"] += 1
        st["last_pc"] = addr
        mt = struct.unpack("<Q", uc.mem_read(MTIME, 8))[0] + max(size // 3, 1) * args.time_scale
        uc.mem_write(MTIME, struct.pack("<Q", mt))
        uc.reg_write(UC_RISCV_REG_MCYCLE, (uc.reg_read(UC_RISCV_REG_MCYCLE) + max(size // 3, 1) * args.time_scale)
                     & 0xFFFFFFFF)
        while pokes and st["insns"] >= pokes[0][0]:
            _, a, v = pokes.pop(0)
            uc.mem_write(a, bytes([v]))
            events.append(f"{st['insns']:>10}  poke {a:#010x} = {v:#x}")
        for item in injected:
            if st["insns"] >= item["next"]:
                item["next"] = st["insns"] + item["period"]
                for a, v in item["regs"]:
                    uc.mem_write(a, struct.pack("<I", v))
                uc.mem_write(CLIC_INT + 4 * item["n"], b"\1")
        if srf is not None and srf["due"] is not None and st["insns"] >= srf["due"]:
            srf_interrupt() if srf["role"] == "host" else srf_device_done()
        if srf is not None:
            srf_timer()
        if kscan is not None:
            kscan.step(srf_time())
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
        for _attempt in range(3):
            try:
                nxt = thead_exec.execute(uc, word, csrs, pc) if intno == 2 else None
                break
            except thead_exec.AccessError as e:
                if not map_on_demand(e.addr):
                    st["unhandled"] = ("thead_exec", hex(pc), hex(word), hex(e.addr))
                    uc.emu_stop()
                    return
        else:
            nxt = None
        if nxt is not None:
            uc.reg_write(UC_RISCV_REG_PC, nxt)
            return
        st["unhandled"] = (intno, pc, word, uc.reg_read(UC_RISCV_REG_MCAUSE))
        uc.emu_stop()

    def map_on_demand(addr):
        """Map an unknown peripheral page (64 KiB) as plain memory; anything below 0x40000000 is a real fault."""
        if addr < 0x40000000:
            return False
        page = addr & ~0xFFFF
        uc.mem_map(page, 0x10000)
        mapped_late.append(page)
        return True

    def on_unmapped(uc, access, addr, size, value, _):
        if map_on_demand(addr):
            return True
        st["unhandled"] = ("unmapped", hex(uc.reg_read(UC_RISCV_REG_PC)), hex(addr), access)
        return False

    uc.hook_add(UC_HOOK_MEM_WRITE, on_write, begin=0x40000000, end=0xFFFFFFFF)
    uc.hook_add(UC_HOOK_MEM_READ, on_read, begin=0xA0000000, end=0xFFFFFFFF)
    uc.hook_add(UC_HOOK_BLOCK, on_block)
    uc.hook_add(UC_HOOK_INTR, on_intr)
    uc.hook_add(UC_HOOK_MEM_UNMAPPED, on_unmapped)

    returns = {}  # return address -> watched function

    def on_watch(uc, addr, size, _):
        if addr in args.watch:
            a = [uc.reg_read(UC_RISCV_REG_X0 + 10 + i) for i in range(4)]
            ra = uc.reg_read(UC_RISCV_REG_RA)
            returns[ra] = (addr, a[0])
            events.append(f"{st['insns']:>10}  call {addr:#010x}({', '.join(f'{v:#x}' for v in a)}) from {ra:#010x}")
        if addr in returns:
            fn, a0 = returns.pop(addr)
            try:  # if the first argument was a buffer, show it as it is now
                buf = " [a0] " + bytes(uc.mem_read(a0, 16)).hex(" ")
            except Exception:
                buf = ""
            events.append(f"{st['insns']:>10}  ret  {fn:#010x} -> {uc.reg_read(UC_RISCV_REG_X0 + 10):#x}{buf}")

    if args.watch:
        uc.hook_add(UC_HOOK_BLOCK, on_watch)  # function entries and return addresses both start a block

    # Loads and stores executed by thead_exec (th.lrw, th.srw, ...) do not reach Unicorn's hooks: forward them.
    thead_exec.on_load = lambda uc, a, size: on_read(uc, None, a, size, 0, None) if a >= 0xA0000000 else None
    thead_exec.on_store = lambda uc, a, size, v: on_write(uc, None, a, size, v, None) if a >= 0x40000000 else None

    def wfi_sleep():
        """A `wfi` with interrupts globally off and the machine timer the only enabled interrupt, not yet pending (M3's
        idle sleep, firmware/src/rt.rs `sleep_until`), lasts until mtime reaches mtimecmp: time jumps there (mtime, and
        the instruction count with the engine timer; mcycle stops, as a clock-gated core's would). With --kscan,
        interrupt 45 may be enabled too: the model then runs through the sleep (key changes, DMA timeouts) and the sleep
        ends early when it raises the interrupt. Any other `wfi` continues at once (the model cannot tell when another
        interrupt would come). Returns the instructions skipped."""
        if uc.reg_read(UC_RISCV_REG_MSTATUS) & 8:
            return 0
        table = uc.mem_read(CLIC_INT, 4 * CLIC_COUNT)
        enabled = [n for n in range(CLIC_COUNT) if table[4 * n + 1] & 1]
        if enabled not in ([7], [7, Kscan.IRQ] if kscan is not None else [7]) or any(table[4 * n] & 1 for n in enabled):
            return 0
        mt = struct.unpack("<Q", uc.mem_read(MTIME, 8))[0]
        due = struct.unpack("<Q", uc.mem_read(MTIMECMP, 8))[0]
        if due <= mt:
            return 0
        start = st["insns"]
        end = min(start + -(-(due - mt) // args.time_scale), args.max_insns + 1)
        if pokes and pokes[0][0] > start:
            end = min(end, pokes[0][0])
        if Kscan.IRQ in enabled:
            if kscan.r18 & 0x10000 and kscan.enabled() and not kscan.state & 0x10000 and kscan.row_due is None:
                return 0
            while (at := kscan.next_due()) is not None:
                n = max(int(-(-(at - srf_time()) // engine_scale)), 1)
                if st["insns"] + n >= end:
                    break
                st["insns"] += n
                kscan.step(srf_time())
                if uc.mem_read(CLIC_INT + 4 * Kscan.IRQ, 1)[0] & 1:
                    kscan.wakes += 1
                    end = st["insns"]
                    break
        st["insns"] = max(end, st["insns"])
        uc.mem_write(MTIME, struct.pack("<Q", mt + (st["insns"] - start) * args.time_scale))
        return st["insns"] - start

    pc = entry
    wfi = slept = 0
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
        skip = wfi_sleep()
        slept += skip
        if wfi <= 3:
            events.append(f"{st['insns']:>10}  pc {pc - 4:#010x}  wfi" + (f", slept {skip} instructions" if skip else ""))
    print("interrupts taken:", dict(taken), f"wfi {wfi} (sleeping until mtimecmp: {slept} instructions)")
    if kscan is not None:
        for line in kscan.log:
            print(line)
        print(f"kscan: {kscan.delivered} events delivered, {kscan.missed} key changes while the block was off, "
              f"{len(kscan.script)} not reached; {kscan.wakes} idle sleeps ended by interrupt 45; keys down at the "
              f"end {sorted(kscan.down)}; {kscan.silent} silent changes")
    for a, n in dump_specs:
        raw = iodma_dumps[(a, n)] if (args.dump_iodma and (a, n) in iodma_dumps) else bytes(uc.mem_read(a, n))
        print(f"dump {a:#010x}: {raw.hex(' ')}")
    if srf is not None and srf["role"] == "device":
        print("srf device:", dict(srf["stats"]), f"phase {srf['phase']}")
        lat = srf["key_latency"]
        if lat:
            print(f"srf device key latency: {len(lat)} reports, mean {sum(lat) // len(lat)} us, max {max(lat)} us")
    if srf is not None and srf["role"] == "host":
        host_advance(host_clock(srf_time()))
        s, off = srf["stats"], srf["offsets"]
        late = "next event" if srf["window"][1] is None else srf["window"][1]
        print(f"srf host: dongle {args.srf_host_fw}, anchor {'1.05' if fw105 else args.srf_host_anchor}, window "
              f"-{srf['window'][0]}/+{late} us, clock "
              f"{args.srf_host_ppm:+g} ppm; connects {s['connects']} (reconnects {s['reconnects']}), events ok "
              f"{s['events ok']} missed {s['events missed']}, event-start packets again "
              f"{s['event-start packets again']}, too late {s['late event-start packets']}, between events "
              f"{s['between events']}; not heard: out "
              f"of window {s['out of window']}, wrong channel {s['wrong channel']}, wrong address "
              f"{s['wrong address']}, deaf {s['deaf (--srf-host-off)']}, ignored {s['ignored (not connected)']}; "
              f"answers with the previous PID {s['answers with the previous PID']}; "
              f"duplicate-PID drops {s['duplicate-PID drops']} (key reports {s['dropped key reports']}; with another "
              f"payload than the accepted packet, i.e. lost: {s['dropped new payloads']}, key reports "
              f"{s['lost key reports']}), key reports accepted {s['key reports']}; injected losses up "
              f"{s['lost up']} down {s['lost down']}; link losses {s['link losses']}, disconnects {s['disconnects']}; "
              f"{'connected' if srf['link'] else 'not connected'} at the end")
        if off:
            print(f"srf host event timing: {len(off)} events' first event-start packets, {min(off):+.0f} to "
                  f"{max(off):+.0f} us from the host's event time, mean {sum(off) / len(off):+.0f} us")
        if fw105:
            after = srf["after_invalid"]
            print(f"srf host 1.05: {s['dropped by the aborted flag']} packets dropped by the aborted flag (the first "
                  f"after a host event); {len(after)} answered packets followed one"
                  + (f", {min(after)} to {max(after)} us after it (mean {sum(after) // len(after)} us)" if after else "")
                  + f"; other-PID drops {s['other-PID drops']}")
        print("srf host payload types (accepted data payloads by byte 1): "
              + (", ".join(f"{t:#04x} {n}" for t, n in sorted(srf["types"].items())) or "none"))
        print("srf host vendor replies: " + (" | ".join(v.hex(" ") for v in srf["vendor"]) or "none"))
    for line in events:
        print(line)
    for line in spi.log:
        print(f"  flash: {line}")
    for line in spi.errors[:20]:
        print(f"  flash model error: {line}")
    print("answered polls (pc, register, times):")
    for (p, a), n in sorted(answered.items(), key=lambda kv: -kv[1])[:40]:
        print(f"  pc {p:#010x}  {a:#010x}  {n}")
    if mapped_late:
        print("peripheral pages mapped on first access:", ", ".join(hex(p) for p in mapped_late))
    print("writes per 4 KiB page:", ", ".join(f"{a:#x}:{n}" for a, n in sorted(writes.items())))
    if args.log:
        for text in re.findall(rb"[\x20-\x7e]{8,}", bytes(uc.mem_read(0x20000000, 0x2000))):
            print(f"  log: {text.decode()}")
    if st["unhandled"]:
        end = st["unhandled"]
    elif st["insns"] > args.max_insns:
        end = "instruction limit"
    else:
        end = "idle (no peripheral access)"
    print(f"stopped: {end}; about {st['insns']} instructions; last block {st['last_pc']:#010x}; "
          f"sp {uc.reg_read(UC_RISCV_REG_SP):#010x} ra {uc.reg_read(UC_RISCV_REG_RA):#010x}")
    names = "zero ra sp gp tp t0 t1 t2 s0 s1 a0 a1 a2 a3 a4 a5 a6 a7 s2 s3 s4 s5 s6 s7 s8 s9 s10 s11 t3 t4 t5 t6".split()
    print("registers:", " ".join(f"{n}={uc.reg_read(UC_RISCV_REG_X0 + i):#x}" for i, n in enumerate(names) if i))
    print("T-Head CSRs:", ", ".join(f"{k:#x}={v:#x}" for k, v in sorted(csrs.items())))
    table = uc.mem_read(CLIC_INT, 4 * CLIC_COUNT)
    print(f"mtime {struct.unpack('<Q', uc.mem_read(MTIME, 8))[0]:#x}, mtimecmp "
          f"{struct.unpack('<Q', uc.mem_read(MTIMECMP, 8))[0]:#x}, mstatus {uc.reg_read(UC_RISCV_REG_MSTATUS):#x}, "
          f"enabled interrupts {[n for n in range(CLIC_COUNT) if table[4 * n + 1] & 1]}, "
          f"pending {[n for n in range(CLIC_COUNT) if table[4 * n] & 1]}")


if __name__ == "__main__":
    main()
