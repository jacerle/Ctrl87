# Ghidra language `RISCV:LE:32:thead`

Ghidra's RISC-V language does not know the T-Head vendor instructions that the CTRL87's core (NationalChip Sagitta, a
T-Head E9xx-class RV32 core) uses. It decodes them as `custom0` placeholders that, for example, never write `rd`, so
decompiled data flow is wrong. It also decodes the P extension under the wrong major opcode, so flow stops at the 64-bit
helper instructions the compiler emits. This directory adds a language variant that fixes both. Ghidra's own files stay
unchanged; the install script only adds files.

| File | What |
|---|---|
| `riscv.xthead.sinc` | XTheadBa/Bb/Bs/CondMov/Mac/MemIdx/MemPair/Cmo/Sync/Int, RV32, with p-code semantics |
| `riscv.rvp-subset.sinc` | The P-extension (draft 0.9.x, opcode `0x77`) instructions that the firmware uses: `add64`, `sub64`, `mulr64`, `umar64`, `minw`, `wexti`, `insb`, `swap8`, `clz32`, `pkbb16`. 64-bit operands are register pairs, shown as `a4_a5`. |
| `riscv.thead.slaspec` | Ghidra's RV32 `ilp32d` language without `riscv.rv32p.sinc` and `riscv.custom.sinc`, plus the two files above |
| `riscv.thead.ldefs` | Language `RISCV:LE:32:thead` (compiler `gcc`, Ghidra's `RV32.pspec`/`riscv32-fp.cspec`) |
| `install.sh` | Copies the files into `Ghidra/Processors/RISCV/data/languages` and compiles them with `support/sleigh`; `--remove` undoes it |
| `test_lang.py`, `TheadLangTest.java` | Instruction-level test (below) |

## Install and use

```sh
tools/ghidra-thead/install.sh          # once per Ghidra installation, and after editing the .sinc files
tools/run-ghidra.sh --import           # the CTRL87 project uses RISCV:LE:32:thead
```

On Windows, copy the four language files into `%LOCALAPPDATA%\ghidra-tools\ghidra_12.2_PUBLIC\Ghidra\Processors\RISCV\data\languages`
and run `support\sleigh.bat` on `riscv.thead.slaspec` there (not tested).

## Test

```sh
python3 tools/ghidra-thead/test_lang.py
```

It needs podman (for GNU binutils, as `tools/rv-disasm.sh`) and the installed language. For about 230 cases it:

1. encodes each XThead instruction with GNU `as` 2.47, so the bit patterns are checked against binutils (the P
   instructions are encoded by hand, because binutils has no P extension);
2. checks Ghidra's disassembly text against objdump's (or the expected text for P);
3. emulates the instruction in Ghidra with set register and memory values, and compares the result with a Python
   reference model written from the specifications.

It also disassembles the P-extension words found in the CTRL87 firmware. A run ends with `TOTAL pass=N fail=0`.

## Where the definitions come from

- XThead: encodings from GNU binutils (`riscv64-linux-gnu-as -march=..._xtheadba_xtheadbb_...`), semantics from the T-Head
  extension specification, <https://github.com/T-head-Semi/thead-extension-spec>.
- P: the funct7/funct3 values match Ghidra's own (older) `riscv.rv32p.sinc`, but with major opcode `0x77` and the
  one-operand sub-opcode in bits 24:20. Each instruction was identified from its use in the firmware; see the entry of
  2026-11-13 in [docs/analysis-log.md](../../docs/analysis-log.md). P instructions the firmware does not use are left out.

Not covered: XThead floating-point memory-indexed instructions (`th.flrw` …), RV64-only instructions, and the rest of
the P extension. Unknown custom-0 or OP-P words show up as bad instructions.
