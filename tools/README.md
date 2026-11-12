# Tools

## Vendor firmware

```powershell
.\tools\fetch-vendor-firmware.ps1      # Windows
```

```sh
tools/fetch-vendor-firmware.sh         # Linux
```

This downloads keyboard firmware 1.13 and dongle firmware 1.05 into `work\fw\` (git-ignored)
and checks the SHA-256 sums. It also writes payload-only files for Ghidra.

## Ghidra (headless)

### Linux

Ghidra 12.2 and Temurin JDK 25 (x64) are unpacked in `~/.local/share/ghidra-tools`
(override with `$GHIDRA_TOOLS`). `run-ghidra.sh` sets `JAVA_HOME` itself:

```sh
tools/run-ghidra.sh --import                                   # import + analyse (~20 s)
tools/run-ghidra.sh C87Decompile.java work/out/main.txt 0x3002c602
```

The full log of the last run is in `work/out/ghidra-last.log`. If you unpack the Ghidra zip
with a tool that drops Unix permissions (e.g. Python's `zipfile`), restore the execute bit on
`support/*`, `ghidraRun` and `Ghidra/Features/*/os/linux_x86_64/*`.

### Windows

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
| `C87Setup.java` (pre) | Memory map (flash aliases `0x30002000`, `0x13002040`, `0x4D002000`, SRAM), reset handler, labels | – |
| `C87Survey.java` | Histogram of `lui` bases, flow targets outside mapped memory, mnemonic counts | `<out>` |
| `C87FindLui.java` | Lists `lui` instructions that match a prefix, with context | `<out> <hexPrefix> <bits> [ctx]` |
| `C87DumpRange.java` | Disassembly listing from an address | `<out> <startHex> <count>` |
| `C87Decompile.java` | Decompiles the functions that contain the given addresses (creates a function if none exists) | `<out> <addrHex>...` |
| `C87StringRefs.java` | Finds strings and the code that references them, across all flash aliases | `<out> <substring>...` |
| `C87FormatCallees.java` | Histogram of functions called with a format string in `a0` (finds printf-like helpers) | `<out>` |

The project opens in the Ghidra GUI too (`ghidraRun.bat`). Then you can browse it interactively.

## UART listener (Linux)

`uart-listen.py` logs what the keyboard prints on its `JP1` header. It opens the serial
port **read-only**, so it cannot send anything to the keyboard. It needs only the Python standard library.

```sh
tools/uart-listen.py                 # /dev/ttyUSB0 at 115200 baud until Ctrl+C
tools/uart-listen.py -b 921600
tools/uart-listen.py --sweep         # common rates in turn; power-cycle, then Enter for the next rate
tools/uart-listen.py --sweep --rates 57600,38400,19200,9600
```

Output goes to `work/uart/<time>-<baud>.bin` (raw bytes) and `.txt` (timestamped hex/ASCII).
Type a note and press Enter (e.g. `power on`) to put a timestamped marker in the log. On exit, the
script prints the driver's framing/break counters, so line activity shows up even at a wrong baud rate.
For access to `/dev/ttyUSB0`, your user must be in the `dialout` group. On Fedora Atomic, first copy the
group to `/etc/group`: `grep '^dialout:' /usr/lib/group | sudo tee -a /etc/group`, then run
`sudo usermod -aG dialout $USER` and log in again.
