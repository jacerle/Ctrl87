#!/usr/bin/env python3
"""Check that the code which must not depend on the flash XIP window cannot reach it (docs/firmware-plan.md).

While the flash is busy (erase, program) or the SPI controller is reconfigured for a command, an instruction fetch
or data load from XIP fails. So the flash commands, and everything they call, must be in SRAM; so must the start-up up
to the Esc check (with the crash record's start), the trap handler and its crash path, the panic handler and the clock
switch. This script reads the disassembly and the symbol table of a firmware ELF, builds the static call graph (direct
jumps and calls, `auipc` or `lui` + `addi` followed by `jalr`; calls through the SRAM's 0x1000 instruction view count
as calls to the 0x3000 view), tracks XIP `.rodata` loads and pointer materialization, and fails if a root:

- is itself in XIP (a missing root is reported: every root is `#[inline(never)]`, so it is unused),
- reaches a function in XIP,
- reaches an unresolved indirect call,
- loads from or materializes a pointer into our XIP code/rodata (except `xip::early_start` reading `__xip_start` /
  `__xip_end`, and `flash::read_raw` / `xip::image_in_window` / the flash commands' `resync_xip` reading the XIP window
  below `__xip_start`).

  llvm-objdump -d --no-show-raw-insn fw.elf > fw.asm; llvm-nm -S -C -n --defined-only fw.elf > fw.nm
  tools/check-xip.py fw.asm fw.nm
Standard library only.
"""
import argparse
import bisect
import re
import sys

XIP = (0x13000000, 0x14000000)

# Every root is `#[inline(never)]` in the source, so a root that is missing from the ELF is unused (removed as dead
# code), not inlined. Zero unresolved indirect calls are allowed from any root.
ROOTS = [
    r"_trap",
    r"ctrl87_fw::xip::early_start",
    r"ctrl87_fw::soc::system_reset",
    r"ctrl87_fw::flash::command_read",
    r"ctrl87_fw::flash::command_write",
    r"ctrl87_fw::flash::erase_sector",
    r"ctrl87_fw::flash::program",
    r"ctrl87_fw::flash::set_input_clock(::.*)?",
    r"ctrl87_fw::clock::switch_to_160mhz_raw",
    r"ctrl87_fw::clock::slow_sleep",
    r"c87_crash_trap",
    r"__rustc::rust_begin_unwind",
    r"ctrl87_fw::crash::start",
]
# Must be in SRAM, but may call into XIP once the start-up checks are done (`main` calls `xip::early_start` first), or
# because they run on every pass of the polling loop (`xip::Hot`), or to benchmark SRAM vs XIP (`xip::probe_sram`).
SRAM_ONLY = [
    r"_entry",
    r"_start",
    r"main",
    r"ctrl87_fw::xip::probe_sram",
    r"<ctrl87_fw::xip::Hot<.*> as core::future::future::Future>::poll",
]
# Functions allowed to read the flash XIP window below `__xip_start` (e.g. the ABIN header in bank A). The flash
# commands read the window's first word once they have put the XIP set-up back (`flash::resync_xip`).
XIP_WINDOW_READERS = {
    "ctrl87_fw::flash::read_raw",
    "ctrl87_fw::xip::image_in_window",
    "ctrl87_fw::flash::command_read",
    "ctrl87_fw::flash::command_write",
}
JUMPS = {"jal", "j", "c.j", "c.jal", "beq", "bne", "blt", "bge", "bltu", "bgeu", "beqz", "bnez", "blez", "bgez",
         "bltz", "bgtz", "bgt", "ble", "bgtu", "bleu", "c.beqz", "c.bnez"}
LOADS = {"lb", "lh", "lw", "lbu", "lhu", "flw", "c.lw", "c.flw", "c.lwsp", "c.flwsp"}
STORES = {"sb", "sh", "sw", "fsw", "c.sw", "c.fsw", "c.swsp", "c.fswsp"}
NO_RD = re.compile(r"^(s[bhwd]|c\.s[wd]|fs[wd]|c\.fs[wd]|b|c\.b|j$|c\.j$|jr$|ret$|fence|ecall|ebreak|wfi|mret|nop|"
                   r"csrw|csrs|csrc|\.)")


def load_symbols(nm_path):
    syms = []
    linker = {}
    with open(nm_path) as f:
        for line in f:
            m = re.match(r"([0-9a-f]{8}) (?:([0-9a-f]{8}) )?([a-zA-Z]) (.*)$", line.rstrip("\n"))
            if not m:
                continue
            addr, size, kind, name = int(m.group(1), 16), int(m.group(2), 16) if m.group(2) else 0, m.group(3), m.group(4)
            if name in ("__xip_start", "__xip_rodata_start", "__xip_end"):
                linker[name] = addr
                continue
            if kind not in "tTW" or name.startswith((".L", "$")) or (name.startswith("__") and not name.startswith("__rustc::")):
                continue
            syms.append((addr, size, name))
    syms.sort()
    funcs = []
    for i, (addr, size, name) in enumerate(syms):
        if not size:
            nxt = next((a for a, _, _ in syms[i + 1:] if a > addr), addr + 4)
            size = nxt - addr
        if funcs and funcs[-1][0] == addr:
            continue
        funcs.append((addr, addr + size, name))
    xip_start = linker.get("__xip_start", XIP[0])
    xip_rodata_start = linker.get("__xip_rodata_start", xip_start)
    xip_end = linker.get("__xip_end", XIP[1])
    has_rodata = "__xip_rodata_start" in linker
    return funcs, (xip_start, xip_rodata_start, xip_end, has_rodata)


def parse_asm(asm_path):
    insns = []
    with open(asm_path) as f:
        for line in f:
            m = re.match(r"\s*([0-9a-f]+):\s+(\S+)\s*([^<#]*)", line)
            if m:
                insns.append((int(m.group(1), 16), m.group(2), [o.strip() for o in m.group(3).split(",") if o.strip()]))
    return insns


def sext20(v):
    v &= 0xFFFFF
    return v - 0x100000 if v & 0x80000 else v


def mem_operand(op):
    m = re.match(r"(-?0x[0-9a-f]+|-?\d+)?\((\w+)\)$", op)
    if m:
        return int(m.group(1) or "0", 0), m.group(2)
    return None


def analyze(asm_path, nm_path, require=()):
    funcs, (xip_start, xip_rodata_start, xip_end, has_rodata) = load_symbols(nm_path)
    starts = [f[0] for f in funcs]

    def func_at(addr):
        i = bisect.bisect_right(starts, addr) - 1
        return i if i >= 0 and addr < funcs[i][1] else None

    def in_xip(fi):
        return XIP[0] <= funcs[fi][0] < XIP[1]

    def xip_rodata_hi_candidate(val):
        return xip_rodata_start - 0x800 <= val < xip_end + 0x800

    calls = {}          # function index -> set of target function indices
    targets_out = {}    # function index -> set of target addresses outside any known function
    indirect = {}       # function index -> list of instruction addresses
    xip_data_refs = {}  # function index -> set of (pc, target_addr, kind)

    regs = {}
    raw_hi = {}
    for addr, mn, ops in parse_asm(asm_path):
        fi = func_at(addr)
        if fi is None:
            continue
        if addr == funcs[fi][0]:
            regs = {}
            raw_hi = {}

        if mn in ("auipc", "lui", "c.lui") and len(ops) == 2:
            base = addr if mn == "auipc" else 0
            val = (base + (sext20(int(ops[1], 0)) << 12)) & 0xFFFFFFFF
            regs[ops[0]] = val
            raw_hi[ops[0]] = val
            continue

        if mn in ("addi", "c.addi") and len(ops) >= 2:
            rd = ops[0]
            rs = ops[-2] if len(ops) == 3 else ops[0]
            if rs in regs:
                val = (regs[rs] + int(ops[-1], 0)) & 0xFFFFFFFF
                regs[rd] = val
                raw_hi.pop(rd, None)
                # `xip::early_start` reads `__xip_start` and `__xip_end` to check `end > start`.
                allowed_bound = funcs[fi][2] == "ctrl87_fw::xip::early_start" and val in (xip_start, xip_end)
                if xip_start <= val <= xip_end and not allowed_bound:
                    xip_data_refs.setdefault(fi, set()).add((addr, val, "ptr"))
            else:
                regs.pop(rd, None)
                raw_hi.pop(rd, None)
            continue

        if mn in ("mv", "c.mv") and len(ops) == 2:
            rd, rs = ops
            if rs in regs:
                regs[rd] = regs[rs]
            else:
                regs.pop(rd, None)
            if rs in raw_hi:
                raw_hi[rd] = raw_hi[rs]
            else:
                raw_hi.pop(rd, None)
            continue

        if mn in LOADS and len(ops) == 2:
            mo = mem_operand(ops[1])
            if mo is not None:
                off, rs = mo
                if rs in regs:
                    val = (regs[rs] + off) & 0xFFFFFFFF
                    allowed = funcs[fi][2] in XIP_WINDOW_READERS and val < xip_start
                    if XIP[0] <= val < XIP[1] and not allowed:
                        xip_data_refs.setdefault(fi, set()).add((addr, val, "load"))
            regs.pop(ops[0], None)
            raw_hi.pop(ops[0], None)
            continue

        target = None
        is_call_or_jump = False
        if mn in ("jalr", "jr", "c.jr", "c.jalr"):
            mo = mem_operand(ops[-1]) if ops else None
            off, rs = mo if mo is not None else (0, ops[-1] if ops else "ra")
            # The machine outliner calls its functions with t0 as the link register; they return with `jr t0`.
            is_return = mn in ("jr", "c.jr") and (rs == "ra" or (rs == "t0" and funcs[fi][2].startswith("OUTLINED_")))
            if rs in regs:
                target = (regs[rs] + off) & 0xFFFFFFFF
            elif not is_return:
                indirect.setdefault(fi, []).append(addr)
            if mn in ("jalr", "c.jalr"):
                is_call_or_jump = True
        elif mn == "ret":
            pass
        elif mn in JUMPS and ops and re.fullmatch(r"0x[0-9a-f]+", ops[-1]):
            target = int(ops[-1], 16)
            if mn in ("jal", "c.jal", "j", "c.j"):
                is_call_or_jump = True
        else:
            # Any other instruction consuming a page-aligned upper immediate into `.xip.rodata` (e.g. `add`, `sw`, `beqz`).
            src_ops = ops if mn in STORES or NO_RD.match(mn) else ops[1:]
            for op in src_ops:
                mo = mem_operand(op)
                r = mo[1] if mo is not None else op
                if r in raw_hi and xip_rodata_hi_candidate(raw_hi[r]):
                    xip_data_refs.setdefault(fi, set()).add((addr, raw_hi[r], "hi"))

        # A call may pass a page-aligned `.xip.rodata` address directly in an argument register (`a0`-`a7`).
        if is_call_or_jump:
            for r in ("a0", "a1", "a2", "a3", "a4", "a5", "a6", "a7"):
                if r in raw_hi and xip_rodata_hi_candidate(raw_hi[r]):
                    xip_data_refs.setdefault(fi, set()).add((addr, raw_hi[r], "arg"))

        if target is not None:
            if 0x10000000 <= target < 0x10040000:  # SRAM instruction view -> the code view the symbols use
                target += 0x20000000
            ti = func_at(target)
            if ti is None:
                targets_out.setdefault(fi, set()).add(target)
            elif ti != fi:
                calls.setdefault(fi, set()).add(ti)

        if ops and not NO_RD.match(mn) and mn != "auipc":
            regs.pop(ops[0], None)
            raw_hi.pop(ops[0], None)
        if is_call_or_jump and mn in ("jal", "c.jal", "jalr", "c.jalr"):
            for caller_saved in ("ra", "t0", "t1", "t2", "t3", "t4", "t5", "t6",
                                 "a0", "a1", "a2", "a3", "a4", "a5", "a6", "a7"):
                regs.pop(caller_saved, None)
                raw_hi.pop(caller_saved, None)

    errors, missing, reached_all = [], [], set()
    for pattern in ROOTS:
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
                for pc, val, kind in sorted(xip_data_refs.get(fi, ())):
                    errors.append(f"{funcs[r][2]} accesses XIP data ({kind}) {val:#x} at {pc:#x}: {chain}")
                for a in indirect.get(fi, ()):
                    errors.append(f"{funcs[r][2]}: unresolved indirect call at {a:#x}: {chain}")
                for t in sorted(calls.get(fi, ())):
                    if t not in parent:
                        parent[t] = fi
                        stack.append(t)
            reached_all |= set(parent)

    for pattern in require:
        if not any(re.fullmatch(pattern, f[2]) for f in funcs):
            errors.append(f"required function {pattern!r} not found")
    for pattern in SRAM_ONLY:
        for i, f in enumerate(funcs):
            if re.fullmatch(pattern, f[2]) and in_xip(i):
                errors.append(f"{f[2]} must be in SRAM")

    xip_code_bytes = sum(f[1] - f[0] for i, f in enumerate(funcs) if in_xip(i))
    xip_rodata_bytes = max(0, xip_end - xip_rodata_start) if has_rodata else 0
    return errors, missing, reached_all, funcs, xip_code_bytes, xip_rodata_bytes


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("asm")
    ap.add_argument("nm")
    ap.add_argument("-v", "--verbose", action="store_true", help="list every function reached from the roots")
    ap.add_argument("--require", action="append", default=[], metavar="REGEX",
                    help="a function (demangled name) that must exist in this binary, e.g. the xip::Hot poll")
    args = ap.parse_args()

    errors, missing, reached_all, funcs, xip_code_bytes, xip_rodata_bytes = analyze(args.asm, args.nm, args.require)
    ro_note = f", {xip_rodata_bytes} bytes of rodata in XIP" if xip_rodata_bytes else ""
    print(f"check-xip: {len(reached_all)} functions reachable from {len(ROOTS)} roots, all in SRAM" if not errors else
          "check-xip: FAILED", f"({xip_code_bytes} bytes of code{ro_note})")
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
