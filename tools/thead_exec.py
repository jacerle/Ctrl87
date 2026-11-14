"""Executes the instructions that Unicorn's RV32 does not know, for running vendor code (tools/emu-vendor.py).

- XThead (custom-0, major opcode 0x0B): Ba, Bb, Bs, CondMov, Mac, MemIdx, MemPair, and the cache, sync and interrupt
  stack instructions (treated as no-ops). Encodings as in GNU binutils, semantics from the T-Head extension
  specification (https://github.com/T-head-Semi/thead-extension-spec).
- The P-extension subset the vendor firmware uses (major opcode 0x77; see tools/ghidra-thead/README.md).
- CSR instructions on CSRs Unicorn rejects (T-Head's 0x7C0-0x7FF, the CLIC's 0x307/0x345/0xFB1, ...): kept in a dict.

`execute(uc, word, csrs, pc)` returns the address of the next instruction (pc + 4, or mepc after `th.ipop`), or None
if it does not know the word. tools/test_thead_exec.py checks it against the vectors of
tools/ghidra-thead/test_lang.py (encoded by binutils).
"""

from unicorn import UcError
from unicorn.riscv_const import (UC_RISCV_REG_MCAUSE, UC_RISCV_REG_MEPC, UC_RISCV_REG_MSTATUS, UC_RISCV_REG_SP,
                                 UC_RISCV_REG_X0)

M = 0xFFFFFFFF
# th.ipush / th.ipop frame, from sp - 4 downwards (XTheadInt): mcause, mepc, then these registers.
INT_FRAME_REGS = [1, 5, 6, 7, 10, 11, 12, 13, 14, 15, 16, 17, 28, 29, 30, 31]
# Memory accesses made here bypass Unicorn's memory hooks. A caller that traces or models peripherals sets these:
# on_load(uc, addr, size) runs before a load (it may change the memory), on_store(uc, addr, size, value) after a store.
on_load = None
on_store = None


def sx(v, bits):
    v &= (1 << bits) - 1
    return v - (1 << bits) if v >> (bits - 1) else v


def clz(v):
    return 32 - (v & M).bit_length()


class Regs:
    def __init__(self, uc):
        self.uc = uc

    def __getitem__(self, i):
        return 0 if i == 0 else self.uc.reg_read(UC_RISCV_REG_X0 + i) & M

    def __setitem__(self, i, v):
        if i:
            self.uc.reg_write(UC_RISCV_REG_X0 + i, v & M)


class AccessError(Exception):
    """A load or store here hit unmapped memory; `addr` is the address. Nothing was changed."""

    def __init__(self, addr):
        super().__init__(f"unmapped access at {addr:#010x}")
        self.addr = addr


def load(uc, addr, size, signed):
    addr &= M
    if on_load:
        on_load(uc, addr, size)
    try:
        v = int.from_bytes(uc.mem_read(addr, size), "little")
    except UcError:
        raise AccessError(addr) from None
    return sx(v, 8 * size) & M if signed else v


def store(uc, addr, size, value):
    addr &= M
    value &= (1 << 8 * size) - 1
    try:
        uc.mem_write(addr, value.to_bytes(size, "little"))
    except UcError:
        raise AccessError(addr) from None
    if on_store:
        on_store(uc, addr, size, value)


# funct5 of the MemIdx group -> (size, signed) for loads (funct3 4); stores (funct3 5) use the size only.
INDEXED = {0b00000: (1, True), 0b10000: (1, False), 0b00100: (2, True), 0b10100: (2, False), 0b01000: (4, False),
           0b11000: (4, False)}
UNSIGNED_INDEX = {0b00010: (1, True), 0b10010: (1, False), 0b00110: (2, True), 0b10110: (2, False),
                  0b01010: (4, False), 0b11010: (4, False)}
INCREMENT = {0b00011: (1, True, "ia"), 0b00001: (1, True, "ib"), 0b10011: (1, False, "ia"), 0b10001: (1, False, "ib"),
             0b00111: (2, True, "ia"), 0b00101: (2, True, "ib"), 0b10111: (2, False, "ia"), 0b10101: (2, False, "ib"),
             0b01011: (4, False, "ia"), 0b01001: (4, False, "ib"), 0b11011: (4, False, "ia"), 0b11001: (4, False, "ib")}


def int_push(uc):
    sp = uc.reg_read(UC_RISCV_REG_SP) & M
    words = [uc.reg_read(UC_RISCV_REG_MCAUSE), uc.reg_read(UC_RISCV_REG_MEPC)] + [Regs(uc)[i] for i in INT_FRAME_REGS]
    for n, v in enumerate(words, 1):
        store(uc, sp - 4 * n, 4, v)
    uc.reg_write(UC_RISCV_REG_SP, (sp - 4 * len(words)) & M)


def int_pop(uc):
    """Restore the th.ipush frame, then return like mret: MIE = MPIE, MPIE = 1, continue at mepc."""
    top = (uc.reg_read(UC_RISCV_REG_SP) + 72) & M
    words = [load(uc, top - 4 * n, 4, False) for n in range(1, 19)]
    uc.reg_write(UC_RISCV_REG_MCAUSE, words[0])
    uc.reg_write(UC_RISCV_REG_MEPC, words[1])
    r = Regs(uc)
    for i, v in zip(INT_FRAME_REGS, words[2:]):
        r[i] = v
    uc.reg_write(UC_RISCV_REG_SP, top)
    ms = uc.reg_read(UC_RISCV_REG_MSTATUS)
    ms = (ms & ~0x8) | ((ms >> 4) & 0x8) | 0x80
    uc.reg_write(UC_RISCV_REG_MSTATUS, ms)
    return words[1]


def xthead(uc, w):
    """Returns True if handled, or ("jump", address) for th.ipop."""
    r = Regs(uc)
    rd, f3, rs1, rs2 = (w >> 7) & 31, (w >> 12) & 7, (w >> 15) & 31, (w >> 20) & 31
    f5, imm2, f7 = w >> 27, (w >> 25) & 3, w >> 25
    if f3 == 0:
        if w == 0x0040000B:
            int_push(uc)
        elif w == 0x0050000B:
            return ("jump", int_pop(uc))
        return True  # cache and sync instructions: no architectural effect we model
    if f3 == 1:
        a, b = r[rs1], r[rs2]
        if f5 == 0:
            r[rd] = a + (b << imm2)
        elif w >> 26 == 0b000100:
            sh = (w >> 20) & 31
            r[rd] = ((a >> sh) | (a << (32 - sh))) if sh else a
        elif w >> 26 == 0b100010:
            r[rd] = (a >> ((w >> 20) & 31)) & 1
        elif f7 == 0b0010000:
            r[rd] = r[rd] + a * b
        elif f7 == 0b0010001:
            r[rd] = r[rd] - a * b
        elif f7 == 0b0010100:
            r[rd] = r[rd] + sx(a, 16) * sx(b, 16)
        elif f7 == 0b0010101:
            r[rd] = r[rd] - sx(a, 16) * sx(b, 16)
        elif f7 == 0b0100000:
            if b == 0:
                r[rd] = a
        elif f7 == 0b0100001:
            if b != 0:
                r[rd] = a
        elif f7 == 0b1000000 and rs2 == 0:
            r[rd] = sum(0xFF << (8 * i) for i in range(4) if not (a >> (8 * i)) & 0xFF)
        elif f7 == 0b1000001 and rs2 == 0:
            r[rd] = int.from_bytes(a.to_bytes(4, "little"), "big")
        elif f7 == 0b1000010 and rs2 == 0:
            r[rd] = clz(~a)
        elif f7 == 0b1000011 and rs2 == 0:
            r[rd] = clz(a)
        else:
            return False
        return True
    if f3 in (2, 3):
        msb, lsb = (w >> 26) & 63, (w >> 20) & 63
        if msb < lsb or msb > 31:
            return False
        field = (r[rs1] >> lsb) & ((1 << (msb - lsb + 1)) - 1)
        r[rd] = sx(field, msb - lsb + 1) if f3 == 2 else field
        return True
    if f3 in (4, 5):
        is_load = f3 == 4
        if f5 == 0b11100:  # th.lwd / th.swd: rd and rs2 are the pair, offset imm2 << 3
            ea = r[rs1] + (imm2 << 3)
            if is_load:
                lo, hi = load(uc, ea, 4, False), load(uc, ea + 4, 4, False)
                r[rd], r[rs2] = lo, hi
            else:
                store(uc, ea, 4, r[rd])
                store(uc, ea + 4, 4, r[rs2])
            return True
        if f5 in INDEXED or f5 in UNSIGNED_INDEX:
            size, signed = INDEXED.get(f5) or UNSIGNED_INDEX[f5]
            idx = r[rs2] if f5 in INDEXED else r[rs2]  # RV32: zero-extending the index changes nothing
            ea = r[rs1] + (idx << imm2)
            if is_load:
                r[rd] = load(uc, ea, size, signed)
            else:
                store(uc, ea, size, r[rd])
            return True
        if f5 in INCREMENT:
            size, signed, mode = INCREMENT[f5]
            step = sx(rs2, 5) << imm2
            base = r[rs1]
            ea = base if mode == "ia" else base + step
            if is_load:
                v = load(uc, ea, size, signed)
                r[rs1] = base + step
                r[rd] = v
            else:
                store(uc, ea, size, r[rd])
                r[rs1] = base + step
            return True
    return False


def p_subset(uc, w):
    r = Regs(uc)
    rd, f3, rs1, rs2, f7 = (w >> 7) & 31, (w >> 12) & 7, (w >> 15) & 31, (w >> 20) & 31, w >> 25

    def pair(i):
        return r[i] | r[i + 1] << 32

    def set_pair(i, v):
        r[i], r[i + 1] = v & M, (v >> 32) & M

    if f3 == 1 and f7 == 0x60:
        set_pair(rd, pair(rs1) + pair(rs2))
    elif f3 == 1 and f7 == 0x61:
        set_pair(rd, pair(rs1) - pair(rs2))
    elif f3 == 1 and f7 == 0x78:
        set_pair(rd, r[rs1] * r[rs2])
    elif f3 == 1 and f7 == 0x52:
        set_pair(rd, pair(rd) + r[rs1] * r[rs2])
    elif f3 == 0 and f7 == 0x78:
        r[rd] = min(sx(r[rs1], 32), sx(r[rs2], 32))
    elif f3 == 1 and f7 == 0x07:
        r[rd] = ((r[rs1] & 0xFFFF) << 16) | (r[rs2] & 0xFFFF)
    elif f3 == 0 and f7 == 0x56 and rs2 == 0x18:
        a = r[rs1]
        r[rd] = ((a >> 8) & 0x00FF00FF) | ((a << 8) & 0xFF00FF00)
    elif f3 == 0 and f7 == 0x56 and rs2 < 4:
        r[rd] = (r[rd] & ~(0xFF << 8 * rs2)) | ((r[rs1] & 0xFF) << 8 * rs2)
    elif f3 == 0 and f7 == 0x6F:
        r[rd] = pair(rs1) >> rs2
    elif f3 == 0 and f7 == 0x57 and rs2 == 0x19:
        r[rd] = clz(r[rs1])
    else:
        return False
    return True


def csr(uc, w, csrs):
    r = Regs(uc)
    rd, f3, rs1, num = (w >> 7) & 31, (w >> 12) & 7, (w >> 15) & 31, w >> 20
    if f3 in (0, 4):
        return False
    old = csrs.get(num, 0)
    src = rs1 if f3 >= 5 else r[rs1]  # immediate forms take the 5-bit field
    op = f3 & 3
    if op == 1:
        new = src
    elif op == 2:
        new = old | src
    else:
        new = old & ~src
    if op == 1 or rs1 != 0:
        csrs[num] = new & M
    r[rd] = old
    return True


def execute(uc, word, csrs, pc):
    opcode = word & 0x7F
    if opcode == 0x0B:
        done = xthead(uc, word)
    elif opcode == 0x77:
        done = p_subset(uc, word)
    elif opcode == 0x73:
        done = csr(uc, word, csrs)
    else:
        done = False
    if isinstance(done, tuple):
        return done[1]
    return (pc + 4) & M if done else None
