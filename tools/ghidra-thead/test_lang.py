#!/usr/bin/env python3
"""Checks the Ghidra language RISCV:LE:32:thead (tools/ghidra-thead) instruction by instruction.

1. Builds test cases for every XThead and P-subset instruction in the language, with expected results from the
   Python reference models below (written from the T-Head and P specifications).
2. Encodes the XThead cases with GNU as (podman image from tools/rv-disasm.sh), so the encodings are checked
   against binutils; the P cases are encoded by hand (binutils has no P extension).
3. Imports a blank binary with the language into a throw-away Ghidra project, and for each case checks Ghidra's
   disassembly text and emulates the instruction (TheadLangTest.java).

Needs the language installed (tools/ghidra-thead/install.sh), podman, and Ghidra + JDK 25 as for tools/run-ghidra.sh.
  python3 tools/ghidra-thead/test_lang.py
"""

import glob
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
IMAGE = "localhost/ctrl87-rvbinutils"
MARCH = "rv32imafc_zicsr_xtheadba_xtheadbb_xtheadbs_xtheadcmo_xtheadcondmov_xtheadint_xtheadmac_xtheadmemidx_xtheadmempair_xtheadsync"
M = 0xFFFFFFFF
DATA = 0x1F00  # 512 bytes of pattern data at 0x1F00..0x2100
PATTERN = bytes((i * 7 + 0x83) & 0xFF for i in range(512))

rnd = random.Random(87)


def sx(v, bits):
    v &= (1 << bits) - 1
    return v - (1 << bits) if v >> (bits - 1) else v


def mem(addr, n):
    return int.from_bytes(PATTERN[addr - DATA:addr - DATA + n], "little")


def clz(v):
    return 32 - (v & M).bit_length()


def r32():
    return rnd.choice([rnd.getrandbits(32), rnd.getrandbits(8), 0x80000000 | rnd.getrandbits(31), 0, M])


cases = []  # (asm line or None, word or None, expected text or None, inits, expects)


def case(asm, inits, expects, text=None, word=None):
    cases.append((asm, word, text, inits, expects))


MEMINIT = {f"m{DATA:x}": PATTERN.hex()}

# ---- XThead ----
for imm in range(4):
    a, b = r32(), r32()
    case(f"th.addsl a0,a1,a2,{imm}", {"a1": a, "a2": b}, {"a0": (a + (b << imm)) & M})
for imm in (0, 1, 13, 31):
    a = rnd.getrandbits(32)
    case(f"th.srri a0,a1,{imm}", {"a1": a}, {"a0": ((a >> imm) | (a << (32 - imm))) & M})
for msb, lsb in ((31, 0), (15, 0), (7, 0), (20, 4), (31, 31), (3, 3), (30, 1)):
    a = 0x80000000 | rnd.getrandbits(32)
    field = (a >> lsb) & ((1 << (msb - lsb + 1)) - 1)
    case(f"th.ext a0,a1,{msb},{lsb}", {"a1": a}, {"a0": sx(field, msb - lsb + 1) & M})
    case(f"th.extu a0,a1,{msb},{lsb}", {"a1": a}, {"a0": field})
for a in (0, M, 0x80000000, 0x0000FFFF, 0x00F00000):
    case("th.ff0 a0,a1", {"a1": a}, {"a0": clz(~a)})
    case("th.ff1 a0,a1", {"a1": a}, {"a0": clz(a)})
for a in (0x11223344, 0x00FF0080, 0):
    case("th.rev a0,a1", {"a1": a}, {"a0": int.from_bytes(a.to_bytes(4, "little"), "big")})
    case("th.tstnbz a0,a1", {"a1": a}, {"a0": sum(0xFF << (8 * i) for i in range(4) if not (a >> (8 * i)) & 0xFF)})
for imm in (0, 5, 31):
    a = rnd.getrandbits(32)
    case(f"th.tst a0,a1,{imm}", {"a1": a}, {"a0": (a >> imm) & 1})
for cond in (0, 5):
    case("th.mveqz a0,a1,a2", {"a0": 0x1111, "a1": 0x2222, "a2": cond}, {"a0": 0x2222 if cond == 0 else 0x1111})
    case("th.mvnez a0,a1,a2", {"a0": 0x1111, "a1": 0x2222, "a2": cond}, {"a0": 0x2222 if cond != 0 else 0x1111})
for _ in range(2):
    d, a, b = r32(), r32(), r32()
    case("th.mula a0,a1,a2", {"a0": d, "a1": a, "a2": b}, {"a0": (d + a * b) & M})
    case("th.muls a0,a1,a2", {"a0": d, "a1": a, "a2": b}, {"a0": (d - a * b) & M})
    case("th.mulah a0,a1,a2", {"a0": d, "a1": a, "a2": b}, {"a0": (d + sx(a, 16) * sx(b, 16)) & M})
    case("th.mulsh a0,a1,a2", {"a0": d, "a1": a, "a2": b}, {"a0": (d - sx(a, 16) * sx(b, 16)) & M})

loads = {"b": (1, True), "bu": (1, False), "h": (2, True), "hu": (2, False), "w": (4, False)}
for name, (size, signed) in loads.items():
    for imm in range(4):
        base, idx = 0x2000, rnd.randrange(0, 8) * size
        ea = base + (idx << imm)
        v = mem(ea, size)
        want = sx(v, 8 * size) & M if signed else v
        for op in ("lr", "lur"):
            mn = f"th.{op}{name}"
            case(f"{mn} a0,a1,a2,{imm}", dict(MEMINIT, a1=base, a2=idx), {"a0": want},
                 text=f"th.lr{name} a0,a1,a2,{imm}")
for name, size in (("b", 1), ("h", 2), ("w", 4)):
    for imm in range(4):
        base, idx, val = 0x2000, rnd.randrange(0, 8) * size, rnd.getrandbits(32)
        ea = base + (idx << imm)
        for op in ("sr", "sur"):
            case(f"th.{op}{name} a0,a1,a2,{imm}", dict(MEMINIT, a0=val, a1=base, a2=idx),
                 {f"m{ea:x}": (val & ((1 << 8 * size) - 1)).to_bytes(size, "little").hex()},
                 text=f"th.sr{name} a0,a1,a2,{imm}")

for name, (size, signed) in loads.items():
    for mode in ("ia", "ib"):
        for imm5, imm2 in ((-16, 3), (-1, 0), (3, 1), (15, 2)):
            base = 0x2000
            step = imm5 << imm2
            ea = base if mode == "ia" else base + step
            v = mem(ea, size)
            want = sx(v, 8 * size) & M if signed else v
            case(f"th.l{name}{mode} a0,(a1),{imm5},{imm2}", dict(MEMINIT, a1=base),
                 {"a0": want, "a1": (base + step) & M})
for name, size in (("b", 1), ("h", 2), ("w", 4)):
    for mode in ("ia", "ib"):
        for imm5, imm2 in ((-16, 3), (7, 2)):
            base, val = 0x2000, rnd.getrandbits(32)
            step = imm5 << imm2
            ea = base if mode == "ia" else base + step
            case(f"th.s{name}{mode} a0,(a1),{imm5},{imm2}", dict(MEMINIT, a0=val, a1=base),
                 {"a1": base + step, f"m{ea:x}": (val & ((1 << 8 * size) - 1)).to_bytes(size, "little").hex()})
for imm2 in range(4):
    ea = 0x2000 + (imm2 << 3)
    case(f"th.lwd a0,a2,(a1),{imm2},3", dict(MEMINIT, a1=0x2000), {"a0": mem(ea, 4), "a2": mem(ea + 4, 4)})
    case(f"th.swd a0,a2,(a1),{imm2},3", {"a0": 0x11223344, "a2": 0x55667788, "a1": 0x2000},
         {f"m{ea:x}": "4433221188776655"})
for asm in ("th.dcache.call", "th.dcache.iall", "th.dcache.ciall", "th.dcache.cpa a1", "th.dcache.ipa a1",
            "th.dcache.cipa a1", "th.icache.iall", "th.icache.ialls", "th.sync", "th.sync.s", "th.ipush", "th.ipop"):
    case(asm, {}, {})


# ---- P subset (hand-encoded; register numbers: a0=10 a1=11 a2=12 a3=13 a4=14 a5=15 a6=16 a7=17) ----
def p(f7, rs2, rs1, f3, rd):
    return (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | 0x77


for _ in range(3):
    x, y, acc = rnd.getrandbits(64), rnd.getrandbits(64), rnd.getrandbits(64)
    s = (x + y) & (2**64 - 1)
    case(None, dict(a2=x & M, a3=x >> 32, a6=y & M, a7=y >> 32), {"a4": s & M, "a5": s >> 32},
         text="add64 a4_a5,a2_a3,a6_a7", word=p(0x60, 16, 12, 1, 14))
    d = (x - y) & (2**64 - 1)
    case(None, dict(a2=x & M, a3=x >> 32, a6=y & M, a7=y >> 32), {"a4": d & M, "a5": d >> 32},
         text="sub64 a4_a5,a2_a3,a6_a7", word=p(0x61, 16, 12, 1, 14))
    a, b = r32(), r32()
    case(None, dict(a2=a, a6=b), {"a4": (a * b) & M, "a5": (a * b) >> 32},
         text="mulr64 a4_a5,a2,a6", word=p(0x78, 16, 12, 1, 14))
    t = (acc + a * b) & (2**64 - 1)
    case(None, dict(a2=a, a6=b, a4=acc & M, a5=acc >> 32), {"a4": t & M, "a5": t >> 32},
         text="umar64 a4_a5,a2,a6", word=p(0x52, 16, 12, 1, 14))
    case(None, dict(a1=a, a2=b), {"a0": min(sx(a, 32), sx(b, 32)) & M},
         text="minw a0,a1,a2", word=p(0x78, 12, 11, 0, 10))
    case(None, dict(a1=a, a2=b), {"a0": ((a & 0xFFFF) << 16) | (b & 0xFFFF)},
         text="pkbb16 a0,a1,a2", word=p(0x07, 12, 11, 1, 10))
    case(None, dict(a1=a), {"a0": ((a >> 8) & 0x00FF00FF) | ((a << 8) & 0xFF00FF00)},
         text="swap8 a0,a1", word=p(0x56, 0x18, 11, 0, 10))
for imm in (0, 8, 16, 31):
    x = rnd.getrandbits(64)
    case(None, dict(a2=x & M, a3=x >> 32), {"a0": (x >> imm) & M},
         text=f"wexti a0,a2_a3,{imm}", word=p(0x6F, imm, 12, 0, 10))
for imm in range(4):
    d, a = rnd.getrandbits(32), rnd.getrandbits(32)
    want = (d & ~(0xFF << 8 * imm) & M) | ((a & 0xFF) << 8 * imm)
    case(None, dict(a0=d, a1=a), {"a0": want}, text=f"insb a0,a1,{imm}", word=p(0x56, imm, 11, 0, 10))
for a in (0, 1, 0x80000000, 0x00010000):
    case(None, dict(a1=a), {"a0": clz(a)}, text="clz32 a0,a1", word=p(0x57, 0x19, 11, 0, 10))
# Words seen in the CTRL87 firmware (disassembly only).
for w, text in ((0xAC0786F7, "insb a3,a5,0"), (0xC0E61777, "add64 a4_a5,a2_a3,a4_a5"),
                (0xC2E51577, "sub64 a0_a1,a0_a1,a4_a5"), (0xF0AA1577, "mulr64 a0_a1,s4,a0"),
                (0xA4B71877, "umar64 a6_a7,a4,a1"), (0xF0F40577, "minw a0,s0,a5"),
                (0xDE870677, "wexti a2,a4_a5,8"), (0xAD8787F7, "swap8 a5,a5"), (0xAF9787F7, "clz32 a5,a5"),
                (0x0ED91977, "pkbb16 s2,s2,a3")):
    case(None, {}, {}, text=text, word=w)


def assemble(lines):
    with tempfile.TemporaryDirectory() as d:
        open(os.path.join(d, "t.s"), "w").write("\n".join(lines) + "\n")
        out = subprocess.run(
            ["podman", "run", "--rm", "-v", f"{d}:/w:z", IMAGE, "bash", "-c",
             f"cd /w && riscv64-linux-gnu-as -march={MARCH} -mabi=ilp32 -o t.o t.s && "
             "riscv64-linux-gnu-objdump -d -M no-aliases t.o"],
            check=True, capture_output=True, text=True).stdout
    res = []
    for line in out.splitlines():
        m = re.match(r"\s*[0-9a-f]+:\s+([0-9a-f]{8})\s+(\S+)\s*(\S*)", line)
        if m:
            res.append((int(m.group(1), 16), (m.group(2) + " " + m.group(3)).strip()))
    if len(res) != len(lines):
        sys.exit(f"assembler returned {len(res)} instructions for {len(lines)} lines")
    return res


def fmt(d):
    return ",".join(f"{k}={v}" if k.startswith("m") else f"{k}={v:x}" for k, v in d.items())


def main():
    asm_lines = [c[0] for c in cases if c[0]]
    encoded = iter(assemble(asm_lines))
    vectors = []
    for asm, word, text, inits, expects in cases:
        if asm:
            word, objdump_text = next(encoded)
            text = text or objdump_text
        vectors.append(f"{word:08x} | {text} | {fmt(inits)} | {fmt(expects)}")

    tools = os.environ.get("GHIDRA_TOOLS", os.path.expanduser("~/.local/share/ghidra-tools"))
    ghidra = sorted(glob.glob(f"{tools}/ghidra_*_PUBLIC"))[-1]
    jdk = sorted(glob.glob(f"{tools}/jdk-25*"))[-1]
    work = os.path.join(REPO, "work", "ghidra-thead-test")
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)
    open(f"{work}/vectors.txt", "w").write("\n".join(vectors) + "\n")
    open(f"{work}/blank.bin", "wb").write(bytes(0x4000))
    env = dict(os.environ, JAVA_HOME=jdk, PATH=f"{jdk}/bin:" + os.environ["PATH"])
    log = subprocess.run(
        [f"{ghidra}/support/analyzeHeadless", work, "t", "-import", f"{work}/blank.bin",
         "-loader", "BinaryLoader", "-loader-baseAddr", "0", "-processor", "RISCV:LE:32:thead", "-cspec", "gcc",
         "-noanalysis", "-deleteProject", "-scriptPath", HERE,
         "-postScript", "TheadLangTest.java", f"{work}/vectors.txt", f"{work}/results.txt"],
        env=env, capture_output=True, text=True)
    if not os.path.exists(f"{work}/results.txt"):
        print(log.stdout[-3000:], log.stderr[-2000:])
        sys.exit("Ghidra run failed (is the language installed? tools/ghidra-thead/install.sh)")
    results = open(f"{work}/results.txt").read().splitlines()
    for line in results:
        if not line.startswith("PASS"):
            print(line)
    print(f"{len(vectors)} cases")
    sys.exit(0 if results[-1].endswith("fail=0") else 1)


if __name__ == "__main__":
    main()
