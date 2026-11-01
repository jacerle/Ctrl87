# Tools

## Vendor firmware

```powershell
.\tools\fetch-vendor-firmware.ps1
```

This downloads keyboard firmware 1.13 and dongle firmware 1.05 into `work\fw\` (git-ignored)
and checks the SHA-256 sums. It also writes payload-only files for Ghidra.

## Ghidra (headless)

Prerequisites (see [AGENTS.md](../AGENTS.md)):
- Ghidra 12.2 in `%LOCALAPPDATA%\ghidra-tools\ghidra_12.2_PUBLIC`;
- JDK 25 configured through `JAVA_HOME_OVERRIDE` in `support\launch.properties`.

Import and analyse the keyboard application. This takes a few minutes and creates `work\ghidra\c87.gpr`:

```powershell
$g = "$env:LOCALAPPDATA\ghidra-tools\ghidra_12.2_PUBLIC\support\analyzeHeadless.bat"
& $g work\ghidra c87 -import work\fw\c87_app_0113_payload_at_0x10002000.bin -overwrite `
    -loader BinaryLoader -loader-baseAddr 0x10002000 -processor RISCV:LE:32:default -cspec gcc `
    -scriptPath tools\ghidra_scripts -preScript C87Setup.java
```

Run scripts against the analysed project without re-analysing:

```powershell
& $g work\ghidra c87 -process -noanalysis -readOnly -scriptPath tools\ghidra_scripts `
    -postScript C87Survey.java work\out\survey.txt
```

| Script | Purpose | Arguments |
|---|---|---|
| `C87Setup.java` (pre) | Memory map (flash alias `0x30002000`, SRAM), reset handler, labels | – |
| `C87Survey.java` | Histogram of `lui` bases, flow targets outside mapped memory, mnemonic counts | `<out>` |
| `C87FindLui.java` | Lists `lui` instructions that match a prefix, with context | `<out> <hexPrefix> <bits> [ctx]` |
| `C87DumpRange.java` | Disassembly listing from an address | `<out> <startHex> <count>` |

The project opens in the Ghidra GUI too (`ghidraRun.bat`). Then you can browse it interactively.
