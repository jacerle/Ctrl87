#!/usr/bin/env python3
"""Check that the code which must not depend on the flash XIP window cannot reach it (docs/firmware-plan.md).

While the flash is busy (erase, program) or the SPI controller is reconfigured for a command, an instruction fetch
from XIP fails. So the flash commands, and everything they call, must be in SRAM; so must the start-up up to the Esc
check (with the crash record's start), the trap handler and its crash path, the panic handler and the clock switch.
This script reads the disassembly and the symbol table of a firmware
ELF, builds the static call graph (direct jumps and calls, `auipc` or `lui` + `addi` followed by `jalr`; calls through
the SRAM's 0x1000 instruction view count as calls to the 0x3000 view), and fails if a root:

- is itself in XIP (a missing root is reported: every root is `#[inline(never)]`, so it is unused),
- reaches a function in XIP,
- reaches an indirect call it cannot resolve (except the `core::fmt` dispatch allowed for the clock switch, whose
  formatting writes into a `console::Line`).

  llvm-objdump -d --no-show-raw-insn fw.elf > fw.asm; llvm-nm -S -C -n --defined-only fw.elf > fw.nm
  tools/check-xip.py fw.asm fw.nm
Standard library only.
"""
import argparse
import bisect
import re
import sys

XIP = (0x13000000, 0x14000000)

# (name regex, indirect calls through core::fmt allowed). Every root is `#[inline(never)]` in the source, so a root
# that is missing from the ELF is unused (removed as dead code), not inlined.
ROOTS = [
    (r"_trap", False),
    (r"ctrl87_fw::xip::early_start", False),
    (r"ctrl87_fw::soc::system_reset", False),
    (r"ctrl87_fw::flash::command_read", False),
    (r"ctrl87_fw::flash::command_write", False),
    (r"ctrl87_fw::flash::erase_sector", False),
    (r"ctrl87_fw::flash::program", False),
    (r"ctrl87_fw::clock::switch_to_160mhz", True),
    (r"ctrl87_fw::clock::slow_sleep", False),
    (r"c87_crash_trap", False),
    (r"__rustc::rust_begin_unwind", False),
    (r"ctrl87_fw::crash::start", False),
]
# Must be in SRAM, but may call into XIP once the start-up checks are done (`main` calls `xip::early_start` first), or
# because they run on every pass of the polling loop (`xip::Hot`).
SRAM_ONLY = [r"_entry", r"_start", r"main", r"<ctrl87_fw::xip::Hot<.*> as core::future::future::Future>::poll"]
FMT = re.compile(r"(^core::fmt::|as core::fmt::)")
JUMPS = {"jal", "j", "c.j", "c.jal", "beq", "bne", "blt", "bge", "bltu", "bgeu", "beqz", "bnez", "blez", "bgez",
         "bltz", "bgtz", "bgt", "ble", "bgtu", "bleu", "c.beqz", "c.bnez"}
NO_RD = re.compile(r"^(s[bhwd]|c\.s[wd]|fs[wd]|c\.fs[wd]|b|c\.b|j$|c\.j$|jr$|ret$|fence|ecall|ebreak|wfi|mret|nop|"
                   r"csrw|csrs|csrc|\.)")


def load_functions(nm_path):
    syms = []
    for line in open(nm_path):
        m = re.match(r"([0-9a-f]{8}) (?:([0-9a-f]{8}) )?([tTW]) (.*)$", line.rstrip("\n"))
        if not m or m.group(4).startswith((".L", "$")) or m.group(4).startswith("__") and \
                not m.group(4).startswith("__rustc::"):
            continue
        syms.append((int(m.group(1), 16), int(m.group(2), 16) if m.group(2) else 0, m.group(4)))
    syms.sort()
    funcs = []
    for i, (addr, size, name) in enumerate(syms):
        if not size:
            nxt = next((a for a, _, _ in syms[i + 1:] if a > addr), addr + 4)
            size = nxt - addr
        if funcs and funcs[-1][0] == addr:
            continue
        funcs.append((addr, addr + size, name))
    return funcs


def parse_asm(asm_path):
    insns = []
    for line in open(asm_path):
        m = re.match(r"\s*([0-9a-f]+):\s+(\S+)\s*([^<#]*)", line)
        if m:
            insns.append((int(m.group(1), 16), m.group(2), [o.strip() for o in m.group(3).split(",") if o.strip()]))
    return insns


def sext20(v):
    v &= 0xFFFFF
    return v - 0x100000 if v & 0x80000 else v


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("asm")
    ap.add_argument("nm")
    ap.add_argument("-v", "--verbose", action="store_true", help="list every function reached from the roots")
    ap.add_argument("--require", action="append", default=[], metavar="REGEX",
                    help="a function (demangled name) that must exist in this binary, e.g. the xip::Hot poll")
    args = ap.parse_args()

    funcs = load_functions(args.nm)
    starts = [f[0] for f in funcs]

    def func_at(addr):
        i = bisect.bisect_right(starts, addr) - 1
        return i if i >= 0 and addr < funcs[i][1] else None

    calls = {}       # function index -> set of target function indices
    targets_out = {}  # function index -> set of target addresses outside any known function
    indirect = {}    # function index -> list of instruction addresses
    auipc = {}
    for addr, mn, ops in parse_asm(args.asm):
        fi = func_at(addr)
        if fi is None:
            continue
        if addr == funcs[fi][0]:
            auipc = {}
        target = None
        if mn in ("auipc", "lui", "c.lui") and len(ops) == 2:
            base = addr if mn == "auipc" else 0
            auipc[ops[0]] = (base + (sext20(int(ops[1], 0)) << 12)) & 0xFFFFFFFF
            continue
        if mn in ("addi", "c.addi") and len(ops) >= 2 and ops[0] in auipc and ops[-2 if len(ops) == 3 else 0] == ops[0]:
            auipc[ops[0]] = (auipc[ops[0]] + int(ops[-1], 0)) & 0xFFFFFFFF
            continue
        if mn in ("jalr", "jr", "c.jr", "c.jalr"):
            m = re.match(r"(-?0x[0-9a-f]+|-?\d+)?\((\w+)\)$", ops[-1]) if ops else None
            off, rs = (int(m.group(1) or "0", 0), m.group(2)) if m else (0, ops[-1] if ops else "ra")
            # The machine outliner calls its functions with t0 as the link register; they return with `jr t0`.
            is_return = mn in ("jr", "c.jr") and (rs == "ra" or (rs == "t0" and funcs[fi][2].startswith("OUTLINED_")))
            if rs in auipc:
                target = (auipc[rs] + off) & 0xFFFFFFFF
            elif not is_return:
                indirect.setdefault(fi, []).append(addr)
        elif mn == "ret":
            pass
        elif mn in JUMPS and ops and re.fullmatch(r"0x[0-9a-f]+", ops[-1]):
            target = int(ops[-1], 16)
        if target is not None:
            if 0x10000000 <= target < 0x10040000:  # SRAM instruction view -> the code view the symbols use
                target += 0x20000000
            ti = func_at(target)
            if ti is None:
                targets_out.setdefault(fi, set()).add(target)
            elif ti != fi:
                calls.setdefault(fi, set()).add(ti)
        if ops and not NO_RD.match(mn) and mn != "auipc":
            auipc.pop(ops[0], None)

    def in_xip(fi):
        return XIP[0] <= funcs[fi][0] < XIP[1]

    errors, notes, missing, reached_all = [], [], [], set()
    for pattern, allow_fmt in ROOTS:
        roots = [i for i, f in enumerate(funcs) if re.fullmatch(pattern, f[2])]
        if not roots:
            missing.append(pattern)
            continue
        for r in roots:
            stack, parent = [r], {r: None}
            while stack:
                fi = stack.pop()
                path = []
                p = fi
                while p is not None:
                    path.append(funcs[p][2])
                    p = parent[p]
                chain = " <- ".join(path[:6])
                if in_xip(fi):
                    errors.append(f"{funcs[r][2]} reaches XIP code {funcs[fi][0]:#x}: {chain}")
                    continue
                for t in sorted(targets_out.get(fi, ())):
                    if XIP[0] <= t < XIP[1]:
                        errors.append(f"{funcs[r][2]} jumps into XIP at {t:#x}: {chain}")
                for a in indirect.get(fi, ()):
                    if allow_fmt and FMT.search(funcs[fi][2]):
                        notes.append(f"indirect call at {a:#x} in {funcs[fi][2]} (core::fmt dispatch, allowed)")
                    else:
                        errors.append(f"{funcs[r][2]}: unresolved indirect call at {a:#x}: {chain}")
                for t in sorted(calls.get(fi, ())):
                    if t not in parent:
                        parent[t] = fi
                        stack.append(t)
            reached_all |= set(parent)
    for pattern in args.require:
        if not any(re.fullmatch(pattern, f[2]) for f in funcs):
            errors.append(f"required function {pattern!r} not found")
    for pattern in SRAM_ONLY:
        for i, f in enumerate(funcs):
            if re.fullmatch(pattern, f[2]) and in_xip(i):
                errors.append(f"{f[2]} must be in SRAM")

    xip_bytes = sum(f[1] - f[0] for i, f in enumerate(funcs) if in_xip(i))
    print(f"check-xip: {len(reached_all)} functions reachable from {len(ROOTS)} roots, all in SRAM" if not errors else
          "check-xip: FAILED", f"({xip_bytes} bytes of code in XIP; {len(set(notes))} allowed fmt dispatch sites)")
    if args.verbose:
        for i in sorted(reached_all, key=lambda i: funcs[i][0]):
            print(f"  {funcs[i][0]:#010x} {funcs[i][2][:120]}")
    if missing:
        print("  not in this binary (unused): " + ", ".join(missing))
    for e in dict.fromkeys(errors):
        print("  " + e)
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
