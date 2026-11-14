#!/usr/bin/env python3
"""Checks tools/thead_exec.py in Unicorn against the instruction vectors of tools/ghidra-thead/test_lang.py: the XThead
cases are encoded by GNU as (podman image of tools/rv-disasm.sh), the P cases by hand; expected results come from
test_lang's reference models. Needs a venv with unicorn (work/venv) and podman.
  work/venv/bin/python tools/test_thead_exec.py
"""

import os
import sys

from unicorn import UC_ARCH_RISCV, UC_HOOK_INTR, UC_MODE_RISCV32, Uc
from unicorn.riscv_const import UC_RISCV_REG_PC, UC_RISCV_REG_X0

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "ghidra-thead"))
import test_lang  # noqa: E402
import thead_exec  # noqa: E402

ABI = {n: i for i, n in enumerate("zero ra sp gp tp t0 t1 t2 s0 s1 a0 a1 a2 a3 a4 a5 a6 a7 "
                                   "s2 s3 s4 s5 s6 s7 s8 s9 s10 s11 t3 t4 t5 t6".split())}
CODE = 0x8000


def run_case(word, inits, expects):
    uc = Uc(UC_ARCH_RISCV, UC_MODE_RISCV32)
    uc.mem_map(0, 0x10000)
    uc.mem_write(test_lang.DATA, test_lang.PATTERN)
    uc.mem_write(CODE, word.to_bytes(4, "little"))
    for k, v in inits.items():
        if k.startswith("m"):
            uc.mem_write(int(k[1:], 16), bytes.fromhex(v))
        else:
            uc.reg_write(UC_RISCV_REG_X0 + ABI[k], v)
    handled = []

    def on_intr(uc, intno, _):
        pc = uc.reg_read(UC_RISCV_REG_PC) - 4  # Unicorn reports the address after the illegal 4-byte instruction
        w = int.from_bytes(uc.mem_read(pc, 4), "little")
        nxt = thead_exec.execute(uc, w, {}, pc)
        handled.append(nxt == pc + 4)
        uc.reg_write(UC_RISCV_REG_PC, pc + 4)
        uc.emu_stop()

    uc.hook_add(UC_HOOK_INTR, on_intr)
    uc.emu_start(CODE, CODE + 4, count=1)
    if handled != [True]:
        return f"not handled ({handled})"
    for k, v in expects.items():
        if k.startswith("m"):
            want = bytes.fromhex(v)
            got = bytes(uc.mem_read(int(k[1:], 16), len(want)))
            if got != want:
                return f"{k}: got {got.hex()}, want {v}"
        else:
            got = uc.reg_read(UC_RISCV_REG_X0 + ABI[k]) & 0xFFFFFFFF
            if got != v:
                return f"{k}: got {got:#x}, want {v:#x}"
    return None


def main():
    encoded = iter(test_lang.assemble([c[0] for c in test_lang.cases if c[0]]))
    fails = n = 0
    for asm, word, text, inits, expects in test_lang.cases:
        if asm:
            word, text = next(encoded)
        if not asm and not expects and not inits:
            continue  # disassembly-only P words
        if text in ("th.ipush", "th.ipop"):
            continue  # checked as a pair below
        n += 1
        err = run_case(word, inits, expects)
        if err:
            fails += 1
            print(f"FAIL {word:08x} {text}: {err}")
    err = interrupt_frame_round_trip()
    n += 1
    if err:
        fails += 1
        print(f"FAIL th.ipush/th.ipop: {err}")
    print(f"{n} cases, {fails} failed")
    sys.exit(1 if fails else 0)


def interrupt_frame_round_trip():
    """th.ipush stores mcause, mepc and the 16 caller-saved registers below sp; th.ipop restores them and returns to
    mepc with MIE = MPIE."""
    from unicorn.riscv_const import UC_RISCV_REG_MCAUSE, UC_RISCV_REG_MEPC, UC_RISCV_REG_MSTATUS, UC_RISCV_REG_SP
    uc = Uc(UC_ARCH_RISCV, UC_MODE_RISCV32)
    uc.mem_map(0, 0x10000)
    regs = {i: 0x1000 + i for i in thead_exec.INT_FRAME_REGS}
    for i, v in regs.items():
        uc.reg_write(UC_RISCV_REG_X0 + i, v)
    uc.reg_write(UC_RISCV_REG_SP, 0x4000)
    uc.reg_write(UC_RISCV_REG_MCAUSE, 0x80000007)
    uc.reg_write(UC_RISCV_REG_MEPC, 0x1234)
    uc.reg_write(UC_RISCV_REG_MSTATUS, 0x1880)  # MPP = M, MPIE = 1, MIE = 0
    if thead_exec.execute(uc, 0x0040000B, {}, 0x100) != 0x104:
        return "th.ipush not handled"
    if uc.reg_read(UC_RISCV_REG_SP) != 0x4000 - 72:
        return f"sp after th.ipush {uc.reg_read(UC_RISCV_REG_SP):#x}"
    if int.from_bytes(uc.mem_read(0x4000 - 4, 4), "little") != 0x80000007:
        return "mcause not at sp - 4"
    for i in regs:
        uc.reg_write(UC_RISCV_REG_X0 + i, 0)
    uc.reg_write(UC_RISCV_REG_MEPC, 0)
    if thead_exec.execute(uc, 0x0050000B, {}, 0x200) != 0x1234:
        return "th.ipop did not return to mepc"
    bad = [i for i, v in regs.items() if uc.reg_read(UC_RISCV_REG_X0 + i) != v]
    if bad or uc.reg_read(UC_RISCV_REG_SP) != 0x4000 or not uc.reg_read(UC_RISCV_REG_MSTATUS) & 8:
        return f"registers {bad} or sp or MIE not restored"
    return None


if __name__ == "__main__":
    main()
