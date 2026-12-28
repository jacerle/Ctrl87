# Tools

## Firmware build and test tips

- **Execute `tools/rust-env.sh <cmd>`, do not `source` it:** it runs commands inside the pinned Rust podman container (or host Rust when `CTRL87_USE_HOST_RUST=1`).
- **`CTRL87_EMU_GROUPS` is comma-separated:** e.g. `CTRL87_EMU_GROUPS=smoke,backlight tools/build-firmware.sh rmk` (not space-separated). Use `CTRL87_SKIP_BUILD=1` to run additional emulator groups without rebuilding.
- **Wireless console logs:** `tools/c87-console.py info` drains the buffered wireless session log on connect (saved to `work/console/<date>.txt`); `tools/radio-session.py` (or `tools/radio-session.py --drain` for one-shot drain + summary) summarizes each AFH/channel-map stretch (duration, per-stretch mean/max latency, and AFH trigger). Read-only commands on `ctrl87-rmk` are `info` and `crash` (`radio afh` / `radio log` are M3-only).
- **Flashing Bank A (`ctrl87-rmk`, requires explicit user approval & secure USB-C cable):**
  `tools/c87-console.py loader && sleep 2 && tools/xloader.py write 0x2000 work/fwbuild/ctrl87-rmk-abin.bin --yes --reboot`, then `sleep 3 && tools/c87-console.py info` to verify boot.
- **Updating `firmware/patches/rmk-0.9.0.patch`:** edit inside `work/rmk-0.9.0` and run `tools/update-rmk-patch.sh` (diffs against the cached crate and verifies `git apply --check`).
- **Toggleable diagnostics (`CTRL87_DIAG_FEATURES`):** `firmware/Cargo.toml` defines `diag-crash` (`crash` console command), `diag-logs` (`console::log` / `log_line` boot/status logs), `diag-console` (bring-up subcommands `power test`, `radio synth`, `radio reset`), and `diag-all`. Override with `CTRL87_DIAG_FEATURES=none` (~3.1 KiB Bank A XIP saved) or a comma-separated subset like `CTRL87_DIAG_FEATURES=diag-crash tools/build-firmware.sh rmk`. The flashed image reports its active flags via `info` (`diag: crash,logs,console` or `none`).
- **Toggleable user features (`CTRL87_DISABLE_FEATURES`):** `firmware/Cargo.toml` defines `feat-ble`, `feat-radio`, `feat-display`, `feat-backlight`, and `feat-spectrum` (all enabled by default via `feat-all`). Disable a comma-separated subset to free Bank A XIP for `diag-*` builds, e.g. `CTRL87_DIAG_FEATURES=diag-all CTRL87_DISABLE_FEATURES=ble tools/build-firmware.sh rmk`. The flashed image reports its compiled-in user features via `info` (`feat: ble,radio,display,backlight,spectrum` or `none`), which `ctrl87-companion` (GTK and Android) reads to grey out disabled sections.

## Vendor firmware

```powershell
.\tools\fetch-vendor-firmware.ps1      # Windows
```

```sh
tools/fetch-vendor-firmware.sh         # Linux
```

This downloads keyboard firmware 1.13 and dongle firmware 1.05 into `work\fw\` (git-ignored)
and checks the SHA-256 sums. It also writes payload-only files (header removed). The current Ghidra import uses the
whole file instead, header included.

## Ghidra (headless)

### Linux

Ghidra 12.2 and Temurin JDK 25 (x64) are unpacked in `~/.local/share/ghidra-tools`
(override with `$GHIDRA_TOOLS`). `run-ghidra.sh` sets `JAVA_HOME` itself:

```sh
tools/ghidra-thead/install.sh                                  # once: the RISCV:LE:32:thead language
tools/run-ghidra.sh --import                                   # import + analyse (~30 s)
tools/run-ghidra.sh C87Decompile.java work/out/main.txt 0x3000269a
```

The import loads the whole update file `work/fw/c87_keyboard_0113.bin` (header included) at `0x13002000`, and `C87Setup.java`
adds the SRAM copy at `0x30002000` and its aliases (see [docs/hardware.md](../docs/hardware.md#memory-map)). The project before
2026-11-13 (payload at `0x10002000`, all code addresses `0x40` off) is kept as `work/ghidra-v1-payload`.

The project uses the language `RISCV:LE:32:thead` from [ghidra-thead/](ghidra-thead/README.md), which adds the T-Head XThead
instructions and the P-extension subset the firmware uses (Ghidra's stock RISC-V language mis-decodes both). After
auto-analysis, `C87PostAnalysis.java` creates the functions that analysis misses: tail-jump targets (such as `main`) and
function-pointer table entries that start with a stack-frame prologue.

The full log of the last run is in `work/out/ghidra-last.log`. If you unpack the Ghidra zip
with a tool that drops Unix permissions (e.g. Python's `zipfile`), restore the execute bit on
`support/*`, `ghidraRun` and `Ghidra/Features/*/os/linux_x86_64/*`.

### Windows

Prerequisites (see [AGENTS.md](../AGENTS.md)):
- Ghidra 12.2 in `%LOCALAPPDATA%\ghidra-tools\ghidra_12.2_PUBLIC`;
- JDK 25 configured through `JAVA_HOME_OVERRIDE` in `support\launch.properties`.
- the language `RISCV:LE:32:thead` installed (see [ghidra-thead/README.md](ghidra-thead/README.md)).

Import and analyse the keyboard application. This takes a few minutes and creates `work\ghidra\c87.gpr`:

```powershell
$g = "$env:LOCALAPPDATA\ghidra-tools\ghidra_12.2_PUBLIC\support\analyzeHeadless.bat"
& $g work\ghidra c87 -import work\fw\c87_keyboard_0113.bin -overwrite `
    -loader BinaryLoader -loader-baseAddr 0x13002000 -processor RISCV:LE:32:thead -cspec gcc `
    -scriptPath tools\ghidra_scripts -preScript C87Setup.java -postScript C87PostAnalysis.java
```

Run scripts against the analysed project without re-analysing:

```powershell
& $g work\ghidra c87 -process -noanalysis -readOnly -scriptPath tools\ghidra_scripts `
    -postScript C87Survey.java work\out\survey.txt
```

| Script | Purpose | Arguments |
|---|---|---|
| `C87PostAnalysis.java` (post) | Functions at tail-jump targets and at function-pointer entries with a prologue; discards ones that run into bad instructions | – |
| `C87Setup.java` (pre) | Memory map (flash `0x13002000`; SRAM copy at `0x30002000`, `0x10002000`, `0x20002000`; SRAM), `gp`, reset handler, vector table | – |
| `C87Survey.java` | Histogram of `lui` bases, flow targets outside mapped memory, mnemonic counts | `<out>` |
| `C87FindLui.java` | Lists `lui` instructions that match a prefix, with context | `<out> <hexPrefix> <bits> [ctx]` |
| `C87DumpRange.java` | Disassembly listing from an address | `<out> <startHex> <count>` |
| `C87Decompile.java` | Decompiles the functions that contain the given addresses (creates a function if none exists) | `<out> <addrHex>...` |
| `C87StringRefs.java` | Finds strings and the code that references them, in all views, including `lui`/`addi` pairs Ghidra missed | `<out> <substring>...` |
| `C87FormatCallees.java` | Histogram of functions called with a format string in `a0` (finds printf-like helpers) | `<out>` |
| `C87FlowsInto.java` | Lists call/jump targets inside an address range (e.g. calls into the boot stage or ROM) | `<out> <loHex> <hiHex>` |
| `C87PeriphRefs.java` | Per function, the peripheral addresses it references (only where Ghidra resolved a constant address) | `<out> [<loHex> <hiHex>]` |
| `C87CallArgs.java` | Every call site of the given functions, with the instructions just before the call (constant arguments) | `<out> <ctx> <funcHex>...` |
| `C87Xrefs.java` | References to an address in all views of the image | `<out> <addrHex>...` |

The project opens in the Ghidra GUI too (`ghidraRun.bat`). Then you can browse it interactively.

## RISC-V disassembly with the XThead extensions (Linux)

`rv-disasm.sh` disassembles a raw binary with GNU objdump, a second opinion next to Ghidra,
with `-march` including the XThead extensions. binutils runs in a podman image (`localhost/ctrl87-rvbinutils`, Fedora's
`binutils-riscv64-linux-gnu`), which the script builds on first use.

```sh
tools/rv-disasm.sh work/nationalchip/v1139/sagitta_stage2.bin 0x10002800 work/out/s2.asm
head -c 4096 work/xloader/flash-1.bin > work/xloader/binh.bin
tools/rv-disasm.sh work/xloader/binh.bin 0x10000000 work/out/binh.asm
```

Data regions come out as nonsense instructions. Read the output around addresses you already know. objdump knows no
P-extension instructions; they appear as `.insn 4, 0x...77`.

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

## Key matrix and keymap

`c87-keymap.py` prints the firmware's 7 × 16 key matrix (pads per column and row) and the four default keymap layers from the
vendor update file. With `--dump`, it also compares the live layers in a flash dump (`0xF1000`–`0xF4000`) with the defaults.
It only reads files. See [docs/layout.md](../docs/layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13).

```sh
tools/c87-keymap.py work/fw/c87_keyboard_0113.bin --dump work/xloader/flash-1.bin
```

## Display pictures and animations

`c87-display-images.py` extracts fw 1.13's display pictures (key labels, status pictures) and the frames of display
modes 1–3, plus the custom picture and GIF frames (defaults from the firmware; the user's own from a flash dump), and
renders them as PNG contact sheets, one PNG per image, and APNG animations. It only reads the input and writes into the
output directory; the output is vendor artwork, so keep it under `work/`. Where the data is and how to find it in
another version: [docs/display-fw113.md](../docs/display-fw113.md).

```sh
tools/c87-display-images.py list   work/fw/c87_keyboard_0113.bin
tools/c87-display-images.py render work/xloader/flash-1.bin work/display-flash1 [--scale 24]
```

## Open firmware: build and offline smoke test (Linux)

The firmware in [`firmware/`](../firmware/README.md) is Rust for `riscv32imafc-unknown-none-elf`, pinned in
`firmware/rust-toolchain.toml` (`1.100.0`). Locally, `rust-env.sh` builds and runs a podman image
(`localhost/ctrl87-rust:<channel>` from `docker.io/library/rust:<channel>-slim` plus the target and `llvm-tools`,
caching crates in `work/cargo`); setting `CTRL87_USE_HOST_RUST=1` runs host `rustup`/`llvm-tools` directly (used in CI).

```sh
tools/rust-env.sh cargo build --release      # any command, run in firmware/
tools/build-firmware.sh m3                   # M3 -> work/fwbuild/ctrl87-m3-abin.bin, check the bank choice, smoke test
tools/build-firmware.sh rmk                  # M4 (RMK) -> work/fwbuild/ctrl87-rmk-abin.bin
tools/build-firmware.sh probe                # RAM probe -> work/fwbuild/ctrl87-probe.bin (raw, for xloader.py run)
python3 -m venv work/venv && work/venv/bin/pip install -r tools/requirements-emu.txt   # once, pinned unicorn
```

`build-firmware.sh` runs `cargo build` (profile `release`), `llvm-objcopy` (SRAM + XIP), `check-xip.py`,
`abin.py wrap` (entry = `_entry` in the `0x1000` view; `--copy-end` = SRAM part), `test-abin-entry.py`, `abin.py select`
against `work/xloader/flash-1.bin` when present, and the `emu-firmware.py` test groups (parallelized by default up to
`CTRL87_EMU_JOBS`, default `nproc`). Optional env vars for CI/selective runs: `CTRL87_REQUIRE_EMU=1` (fail if `unicorn`
is missing or mismatches `tools/requirements-emu.txt`), `CTRL87_SKIP_BUILD=1` (reuse `work/fwbuild/`), and
`CTRL87_EMU_GROUPS=all|smoke|<comma-list>` (`backlight`, `crash`, `storage`, `stored-cell`, `low-battery`, `tilt`).
For packaging GitHub Releases, `tools/release-manifest.py` verifies `v<semver>` tags against `VERSION` in
`firmware/src/bin/rmk/main.rs` and generates `manifest.json` + `SHA256SUMS` (see [docs/release-manifest.md](../docs/release-manifest.md));
run its regression tests with `python3 tools/test-release-manifest.py`.
For both `m3` and `rmk`, when `work/xloader/flash-1.bin` exists it also runs the shared hardware and 2.4 GHz link checks (`emu-vendor.py`, [below](#m3s-24-ghz-link-in-the-emulator), using `--idle-blocks 20000000` so `rmk`'s XIP storage scan does not trip the idle-block limit).
`probe` builds the RAM probe ([firmware/README.md](../firmware/README.md#ram-probe)) with `firmware/link-ram.x`: a raw
image for `0x20002980` without an `ABIN` header, no XIP check and no bank check. Its emulator run uses `--ram` and
`--allow-writes` (below), so the build fails if the probe writes a register outside the USB start-up. A second run pokes
the radio self-test and allows the radio registers too, and `compare-radio.py` (below) checks the radio sequence
against the vendor's.

`check-xip.py` reads the disassembly and the symbol table (`work/fwbuild/<name>.asm`, `.nm`) and checks that the code
which must not depend on the XIP window (the flash commands, `xip::early_start`, the trap handler, the clock switch, the
soft reset) cannot reach XIP code, XIP `.rodata`, or an unresolved indirect call; the build stops otherwise
([firmware-plan.md](../docs/firmware-plan.md#code-in-xip-stage-3-xip-by-default-before-merging-m3-into-rmk-done-2026-11-27)). `-v` lists the functions it reached.

`emu-firmware.py` writes the image into the emulated flash at the boot bank and runs it in Unicorn (RV32) with SRAM
mapped at all three views and the XIP part in the flash window, reports the keyboard's GHWCFG1–4
and idle-high matrix rows, fakes the DWC2 reset/flush and device-mode bits, and prints every peripheral register write in order
(`work/fwbuild/emu-<app>.txt`). It fails if the code traps, touches unmapped memory or never settles into its USB polling
loop. With `--bss-end` it reports the deepest stack pointer, i.e. how much of the stack the start-up path left unused. It
does not emulate USB itself, so it proves the start-up path and the register sequence, not enumeration.

It also models the SPI flash: the XIP window holds a 1 MiB image (`--flash FILE`, default erased; `--flash-out FILE` saves
it afterwards), and the DWC_ssi registers answer the commands our driver sends (JEDEC ID, status, write enable/disable,
4 KiB erase, page program; a write command without the chip select held, or without write enable, is an error). The boot
bank's offset goes into header word `0x38` (`--bank`, default `0x2000`). `--poke ADDR=VALUE` writes a byte once the
firmware has settled and waits until the firmware answers by changing it (`--pokes N` repeats that); `--log` prints the
console log ring. For the RMK build (M4 0.4 on), `build-firmware.sh` checks RMK's storage with four runs (about 3 minutes
in total): the smoke test on an erased flash must set up the storage (8 sectors erased, no error); a second start on that
flash must only read (no erase, no write) and log the same keymap CRC; a copy of that flash whose first item no longer
decodes (an unknown value variant with its CRC fixed up) must be kept byte for byte, logged as `UNREADABLE`, with the
default keymap; and a copy whose valid marker is removed (its CRC zeroed) must be set up again (since M4 0.10; up to
0.9 the last two runs checked the migration of an M4 0.2/0.3 keymap record). The logs are `work/fwbuild/emu-rmk*.txt`.

The SAR ADC (`0xB0300000`) and its result FIFO (`0xA8000000`) are modelled too, as far as `firmware/src/battery.rs` uses
them: a start queues the conversions at once, the battery input (8) reads `--sar-battery CODE` (default 2230) except
the first conversion of each run (`0x800`, which the driver must drop), the calibration input (6) reads A or B of
`--sar-cal A,B` (default 3900,200) by the switch `+0x240`, and with `+0x0C` bit 28 set the codes are corrected as
(raw + offset) · gain / 2048 (our inference of the hardware). For M3, `build-firmware.sh` requires the first battery
history entry to log 3919 mV with gain 2085 and offset −39 ([firmware/README.md](../firmware/README.md#battery-voltage-and-its-history-m3-010)).

`--ram ADDR` runs a raw RAM image instead (the probe): it is stored at `ADDR` and entered at `ADDR - 0x10000000`, as the
loader's stage 1 does, with the boot-mode register reading 3. `--allow-writes START-END,...` (hex, end exclusive) fails the
run on any peripheral write outside the ranges, writes to the SPI flash controller included.

```sh
B=work/fwbuild; T=0x$(cat $B/ctrl87-rmk.trap)
work/venv/bin/python tools/emu-firmware.py $B/ctrl87-rmk-abin.bin --trap $T --log --max-insns 400000000 \
  --flash-out /tmp/flash.bin                                                               # sets up the storage, ~1 min
work/venv/bin/python tools/emu-firmware.py $B/ctrl87-rmk-abin.bin --trap $T --log --flash /tmp/flash.bin  # reads it
```

## Vendor firmware in the emulator (Linux)

`emu-vendor.py` runs a vendor image from a flash dump the way the bootloader starts it, and prints its peripheral
writes in order with the PC. It is an analysis tool for register sequences that are hard to follow statically (clock
set-up, the RF init); it never talks to a device. Vendor code and traces stay in `work/`.

```sh
work/venv/bin/python tools/emu-vendor.py work/xloader/dongle-flash-1.bin > work/emu-vendor/dongle.txt
work/venv/bin/python tools/emu-vendor.py work/xloader/dongle-flash-1.bin --trace a0200000-a0210000,b4000000-b4070000
work/venv/bin/python tools/test_thead_exec.py     # checks the instruction helper below (needs podman)
```

- Memory: SRAM at its three views, the dump in the XIP window, the mask-ROM dump at 0 (`--rom`, default
  `work/rom/rom-0-10000.bin`), the peripheral areas as plain memory. The SPI flash is the model from `emu-firmware.py`,
  answering the dongle's JEDEC ID (`--jedec`).
- **Polled registers are answered:** after `--poll-limit` reads (default 200) of one register from one instruction, the
  register takes the next value of a fixed list (its inverse, all ones, zero, each single bit, a few small numbers).
  Values the code computes from register reads (calibration results) are therefore meaningless; the order and the
  constant values of the writes are real.
- **Interrupts:** a small CLIC model (enable and pending bytes at `0xE0801000`, the machine timer from `mtimecmp`)
  delivers interrupts in vectored or common-handler mode, so RT-Thread's scheduler runs. Pending bits other than the
  timer's are cleared on entry. Peripheral interrupts only fire if the code sets their pending bit itself. `wfi`
  continues at once, except with interrupts globally off and the machine timer the only enabled interrupt (M3's idle
  sleep, `rt::sleep_until`): then `mtime` and the instruction count (and with it the engine timer) jump to `mtimecmp`.
- The run ends after `--max-insns` (default 50 million, about 2–3 minutes) or after `--idle-blocks` blocks without a
  peripheral access. `--set ADDR=VALUE` presets a register; `--reads` also prints reads in the `--trace` ranges.
- `--efuse HEX` models the eFuse reader with 32 given bytes. The dongle's flash driver and KV store refuse to start
  without a valid chip ID there (byte 1 = `0x83`), so pass the keyboard's bytes as a stand-in until the dongle's own are
  known.
- `--watch ADDR,...` logs calls to those functions (a0–a3, ra) and their return value, plus 16 bytes at the first
  argument at return.
- `--irq N:PERIOD[:ADDR=VALUE,...]` presets registers and sets interrupt N pending every PERIOD instructions, for example
  `60:20000:a0200010=20,a0200190=1`, a SmartRF "done" without a valid packet.
- `--time-scale K` advances `mtime` and `mcycle` by K per instruction, so RTOS timeouts and busy-wait delays expire
  sooner.
- `--read-seq ADDR:N:VALUE` makes a register read 0 N times, then VALUE, over and over, the same for every reading
  instruction (used to give two implementations the same status register). `--no-answer START-END,...` never treats
  reads there as polling (code that reads registers through one shared helper looks like a polling loop).
- `--ram ADDR --image FILE` runs a raw RAM image of ours (the probe) instead of the dump's bank, entered as the loader's
  stage 1 enters it, with boot mode 3; `--poke ADDR=VALUE@INSNS` writes a byte at an instruction count.
- `--log` prints the console log ring of our images at the end (SRAM `0x20000000`, as `emu-firmware.py --log`).
- `--dump ADDR:LEN` (repeatable) prints LEN bytes of memory at the end.
- `--kscan T:+K,T:-K,...` adds a model of the key-scan block `kscan` (`0xB0800000`, class `Kscan`;
  [docs/hardware.md](../docs/hardware.md#the-kscan-controller-fw-113-static-2026-11-15)): key index K (row × 16 +
  column) pressed (`+`) or released (`-`) T µs of engine time after the block's first enable (`''`: the model without
  key changes). Each change becomes one event byte (row << 5 | kscan column, through the inverse of the vendor's column
  table) in the current DMA buffer; a full buffer sets its DMA status bit, a partly filled one bit 4 after
  `--kscan-timeout` µs (default 100, a guess) with the position in `+0x1014`; enabling `+0x18` bit 16 raises `+0x1C`
  bit 16 with the key levels in the row words; every new status bit sets interrupt 45 pending. The µs timer
  `0xB0101014` (fw 1.13's 10 ms toggle filter) then runs on the engine timer, and M3's idle sleep may have interrupt 45
  enabled next to the machine timer: the model runs on through the sleep and ends it when it raises the interrupt. The
  summary lists each change and counts the events, the changes while the block was off, and the sleeps interrupt 45
  ended. Checked against fw 1.13's own driver (2026-11-15, `--time-scale 20`, keys 18, 28 and 31 and a 2 ms tap of key
  32): its key table `0x2001B594` and its count of keys down (`0x2000E660`) end as the script leaves the keys.
- A polled register only counts as polled while its reads follow each other within 2000 instructions. The CLINT is never
  answered, and an answered register gets its old value back as soon as other code reads it.
- Loads and stores executed by `thead_exec` are passed to the same hooks, so they are traced and modelled too.
- Unknown peripheral pages (above `0x40000000`) are mapped as plain memory on first access and listed at the end.
- The flash model also handles the vendor driver's receive-only quad reads (`0x6B`, TMOD 2, the address as one word),
  the data-register window `0x60`–`0xEC` and chip select through SER/SSIENR. The vendor's quad page program (`0x32`) is
  logged and dropped, not applied.
- `--dump-tx` prints the DMA buffer, channel and address registers at every SmartRF transmit start
  (`0xA0200008` = 2). The end of the output lists all registers, which helps to find where a run stalls.
- `--srf-host [ADDR:GEN]` models a paired SmartRF host (the dongle) for a device image
  ([docs/hardware.md](../docs/hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)):
  - every transmission ends with a "done" interrupt after `--srf-delay` instructions (default 200), and the
    host logs the packet;
  - the next reception gets the host's answer: connect, disconnect and pair responses (the pair record uses the host
    address and generator word `ADDR:GEN`, default the dongle's), or a 1-byte data packet with the PID the host stored
    last (see the PID rule below); without an answer it ends as "done without a valid packet" when the device's receive
    window runs out (`0xA0200074` bits 23:8, µs; 200 for the keyboard), or after `--srf-delay` if that is later. The
    answer starts `--srf-host-turnaround` µs (default 20) after the device's packet, or when the device starts
    receiving if that is later; `0xA02000A4` latches it;
  - the engine's timer is modelled: `0xA0200090` counts `--srf-time-scale` µs per instruction (default
    `--time-scale`; a fraction is allowed), and a compare value in `0xA02000A8` raises status bit 14 and is latched in
    `0xA0200094`. With `--srf-latch tx` (default) `0xA0200094` also latches every transmit start, which makes fw 1.13
    re-anchor its events on its own packets (`--srf-latch compare`: only the compare; hypothesis either way). Status
    bits are cleared by writing them to `0xA0200014`.
  - **The host's link layer and timing**, as the dongle's code (`0x0102`) does it, read statically. Not connected, it
    listens only on channel 4 at the pairing address and answers connect, disconnect and pair requests. A connect
    request gives the interval, the first-event delay, the missed-event limit (16) and the hop parameters (BLE CSA #1,
    4 Mbit/s channels); the first event is timed from the start of the connect response. Connected, the host runs its
    own event timer: at each timer event it aborts the running reception, counts its missed-event counter up, hops,
    listens on the new channel until the next timer event (whether this event was answered or not), and sets the next
    timer event to the timer + `--srf-host-latency` (default 20 µs, assumed) + the interval. A data packet with header
    bit 6 (an event-start packet, the keyboard's `52`) on that channel at any time before the next timer event resets
    the counter and re-times the next event as anchor + interval: `--srf-host-anchor tx` (default; the start of the
    host's answer, as the dongle reads `0xA0200094` after its answer's transmit start), `rx` (the start of the
    device's packet) or `grid` (no re-timing and no latency: a strict grid). Every event-start packet does it, retries
    and packets that come early on the previous event's channel too. Packets without bit 6 (reports between events,
    also a report sent as an event's packet) are answered but time nothing. The link is lost when the counter exceeds
    the limit, i.e. after 16 events without an event-start packet. `--srf-host-window EARLY[:LATE]` overrides the
    window (default `0:next`): the host hops EARLY µs before its event time, and an event-start packet more than LATE
    µs after it is answered but not counted. `--srf-host-ppm N` makes the host's clock run N ppm fast (negative: slow)
    against the engine timer. **The PID rule**, as the dongle does it: a data packet is answered with the PID the host
    stored last, and only after the answer has gone out is the packet's own PID stored (dongle `0x3000A33C`–`0x3000A344`
    transmit with state bits 17:16, `0x3000A3A8`–`0x3000A3C8` store; confirmed on hardware, docs/hardware.md "The PID
    rule"). A packet new to the host is therefore answered with the previous PID, a retransmission with its own. A
    data packet with the PID of the last accepted one is answered but its payload dropped (dongle
    `0x3000A24E`). The stored PID starts at 0 (inference: zeroed RAM) and is kept across reconnects (no dongle code
    clears state bits 17:16 other than the store at `0x3000A3B0`; inference from the static read).
  - **`--srf-host-fw 105`** follows dongle 1.05 instead of `0x0102` (static, docs/hardware.md "Dongle 1.05's host,
    connected"): the first packet the host hears after each of its events is dropped unanswered (1.05's
    aborted-reception flag; after a link loss the first connect request too); a data packet is new if nothing is stored
    (after a connect) or its PID is the stored one + 1, and is answered with its own PID; the stored PID is a duplicate
    (answered empty, payload dropped); any other PID gets no answer. An answered event-start packet, or the first
    answered data packet after a host event, times the next event at the start of that packet + the interval (the
    dongle's latch less `txen_sync_offset_us`, 26 µs at 4 Mbit/s); otherwise the next event is the last one + the
    interval, with no latency. `--srf-host-anchor` and `--srf-host-latency` do not apply. The summary adds the line
    `srf host 1.05:` (packets dropped by the flag, and how long after a dropped packet the next answered one came).
  - Loss injection (default none): `--srf-loss-up P` loses that fraction of the device's packets the host would have
    heard; `--srf-loss-down P` loses that fraction of the host's answers on the way to the device, after the host has
    accepted the packet, so the device's retry repeats the PID. The draws are seeded (`--srf-seed`, default 1), so a
    run is repeatable. A lost connect response leaves the host connected and the device asking again on channel 4,
    unheard until the host gives the link up (16 events).
  - The run prints which anchor, window, clock offset and losses are used, and at the end the line `srf host:`
    (connects and reconnects; events with and without an event-start packet, event-start packets again and too late;
    packets heard between events; packets not heard: out of window (before the first event), wrong channel, wrong
    address, deaf, ignored; answers with the previous PID; duplicate-PID drops, the key reports among them, and those
    whose payload differed from the accepted packet under that PID, i.e. data lost to the PID rule; injected losses;
    link losses; disconnects),
    `srf host event timing:` (when each event's first event-start packet came, relative to the host's event time) and
    `srf host payload types` (accepted data payloads by byte 1, the report type the dongle dispatches on: `0x0b`
    keyboard, `0x0e` consumer, …).
    The trace lines `host …` show each counted event, each missed event, every connect and link loss, and every
    duplicate-PID drop (lost payloads marked `LOST`).
  - The emulated CPU runs at one instruction per `--srf-time-scale` µs, so the code's own delay between its timer and
    its transmit start is in that scale: at 1 µs per instruction it is milliseconds, more than the window. Use
    `--srf-time-scale 0.05` (20 instructions per µs) for timing studies: M3's polling loop takes about 780 emulated
    instructions per pass and about 36 µs on the keyboard (28 000 passes/s), and fw 1.13's delay from its event timer
    to its transmit start (about 1200 instructions) then comes out at about 60 µs, as its 100.06 ms events on air
    suggest. It needs 20 million instructions per simulated second.
  - `--srf-host-off START-END` makes the host deaf from `START` to `END` µs of engine time, as if the dongle were
    unplugged. Add `--no-answer a0200000-a0210000`: otherwise the device's interrupt handler, which reads the status
    register many times while it retries, gets that register "answered" as polled and the link layer derails.
- `--srf-device` is the mirror image, for a host image (the probe's `radio host`, self-test value `0x48`): a modelled
  keyboard sends its connect request every 1352 µs on channel 4 until an answer starts within `--srf-window` µs
  (default 200), then one data packet per connection event (every 100 ms, BLE CSA #1 hops from index 10, increment 5,
  the keyboard's map), retried until answered with its PID. Key reports (`12 0B` + a boot report; a press every
  230 ms, released 45 ms later) are sent like fw 1.13 sends them: at once, between events, on the last event's
  channel, retried until answered, unless the next event is less than 171 µs away; otherwise with the next event. A
  reception of the image gets the first packet that falls into its timeout (`0xA0200074` bits 23:8) on its channel and
  address. Times are engine timer µs, so use `--time-scale 1`; the summary line `srf device:` counts connects, events,
  reports between events and at events, rejected and late answers, and `srf device key latency:` gives the time from a
  report to its answer. `tools/build-firmware.sh probe` runs it and requires a connection with at least 8 events, at
  least 4 answered reports and a maximum key latency under 10 ms.

```sh
# The keyboard's fw 1.13 in 2.4 GHz mode: kbd-113-bankA.bin = the keyboard's dump with 1.13 in bank A (no remap unit).
#   ... kbd-113-bankA.bin --jedec 856014 --efuse $EF --set 0xA8000014=0x101 --poke 2000e52c=1@231120 --dump-tx \
#       --time-scale 20 --irq 60:20000:a0200010=20,a0200190=1
# The same, connected to the modelled dongle (connect request, response, then one connection event per interval):
#   ... kbd-113-bankA.bin --jedec 856014 --efuse $EF --set 0xA8000014=0x101 --poke 2000e52c=1@231120 \
#       --time-scale 20 --srf-host --trace a0200024-a0200028 --watch 0x30008e46 --max-insns 30000000
# Link loss and reconnection: the host deaf from 115 s to 125 s of engine time (the link is up from about 106 s).
#   ... the same with --srf-host-off 115000000-125000000 --no-answer a0200000-a0210000 --max-insns 8000000
EF=128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613   # the keyboard's eFuse (console `efuse`)
work/venv/bin/python tools/emu-vendor.py work/xloader/dongle-flash-1.bin --efuse $EF --max-insns 40000000 \
  --time-scale 20 --trace a0200000-a0210000 --irq 60:20000:a0200010=20,a0200190=1
```

`thead_exec.py` executes what Unicorn's RV32 lacks, from its invalid-instruction hook:
- XThead Ba/Bb/Bs/CondMov/Mac/MemIdx/MemPair, with the cache and sync instructions as no-ops;
- `th.ipush`/`th.ipop` with the XTheadInt frame (mcause, mepc and 16 caller-saved registers);
- the P-extension subset;
- CSRs Unicorn rejects (T-Head's, the CLIC's `mtvt`), kept in a dictionary.

`test_thead_exec.py` runs the instruction vectors of `ghidra-thead/test_lang.py` through it (the XThead cases encoded by
GNU as) plus an `th.ipush`/`th.ipop` round trip.

`compare-radio.py` compares the SmartRF PHY starts of our firmware and the vendor firmware, both in `emu-vendor.py`.
Both runs get the same fixed read sequences for the status registers the calibrations wait on, and no radio register is
answered as polled (`--no-answer`). It compares the writes to the radio blocks, the SmartRF engine, the radio clock,
`0xB0700028` (the keyboard's power stage) and `0xB070002C` in each start window, from the radio clock on to the next
engine idle, and fails at the first difference or a missing window.

- `dongle` runs our RAM probe (its radio self-test) and the dongle's vendor firmware (its own first SmartRF start,
  2 Mbit/s) and compares the one window. `build-firmware.sh probe` runs it when `work/xloader/dongle-flash-1.bin`
  exists (about 12 s). It found two real porting mistakes, and a deliberately wrong constant (write 39) as well.
- `keyboard` takes an existing `emu-vendor.py` trace of our keyboard firmware (made with the same trace ranges and
  read sequences) and runs the keyboard's vendor firmware 1.13 (`work/emu-vendor/kbd-113-bankA.bin`, poked into
  2.4 GHz mode). The vendor runs the start twice, at 2 Mbit/s at boot and at 4 Mbit/s when it enters 2.4 GHz mode
  (about 1.42 M instructions); both traces must have exactly these two windows, compared window by window (about 5 s).

```sh
work/venv/bin/python tools/compare-radio.py dongle work/fwbuild/ctrl87-probe.bin work/fwbuild/ctrl87-probe.nm \
  work/xloader/dongle-flash-1.bin
work/venv/bin/python tools/compare-radio.py keyboard OURS_TRACE work/emu-vendor/kbd-113-bankA.bin
```

`radio-hop-offset.py` tells how many hops the dongle is ahead of M3 on the 2.4 GHz link, from `radio log` (M3's
console): with `--capture S` it reads the log every 4 s for S seconds (the 64-entry log covers about 6.5 s, so no
event is lost), or it reads saved outputs. It fits our channel sequence to BLE CSA #1 and, per window of events, finds
the offset d for which exactly the answered events have the same channel d hops ahead. Healthy: 0 hops, no failed
events. With dongle 1.05 and M3 0.38 it found 3 hops after about 15 min (docs/analysis-log.md 2026-11-23).

```sh
tools/radio-hop-offset.py --capture 120
```

`compare-kscan.py OURS_TRACE VENDOR_KBD_DUMP` compares the key-scan block's set-up of our firmware (`src/kscan.rs`)
with fw 1.13's, both in `emu-vendor.py`: OURS_TRACE is a trace of our firmware switching to the block (made by
`build-firmware.sh m3`, `work/fwbuild/emu-m3-kscan.txt`); fw 1.13 is run from the keyboard dump with the same trace
ranges (300 000 instructions, about 2 s). Up to each one's block enable it requires the block's register writes and
those of clock ID `0x17` (`0xB06000E8`) to be equal in order and value, except the four DMA buffer addresses (ours must
be 32-byte aligned SRAM offsets) and `+0x103C` (the bus clock in MHz), and the 23 matrix pads, their pinmux registers
and `0xB0700010` to hold the same values at the enable.

### M3 and RMK 2.4 GHz link and hardware checks in the emulator

`build-firmware.sh m3` and `build-firmware.sh rmk` (with `work/xloader/flash-1.bin` and the venv) both run the SmartRF device role (`src/app/link.rs`, `src/srf.rs`) against the modelled dongle in `emu-vendor.py` (for `rmk`, also copying pre-formatted storage from `emu-flash.bin` into `0x70000..0x78000` and shifting poke instruction timestamps past RMK's storage load):

- M3's `ABIN` image goes into bank A of a copy of the keyboard's flash dump (`work/fwbuild/emu-m3-flash-srf.bin`), so the
  vendor's KV store with the pairing record is there, and boots as the bootloader starts it. So M3 starts the radio as
  its key output at start-up, before USB.
- `--poke <SRF_SELFTEST>=1@1000000` (the address from `ctrl87-m3.nm`): M3 keeps the radio (it does not start it a
  second time, so the trace has exactly two SmartRF starts) and replaces the matrix by test reports (a press every
  230 ms from 30 ms after the first event, each released 45 ms later, every third one the consumer usage `0xE9`), so
  they fall between connection events. `--poke <SRF_SELFTEST>=3@95000000` switches the output back to USB as Fn+5 does:
  the releases, then the disconnect request.
- `--srf-host --srf-host-fw 105 --srf-host-off 1500000-3500000 --time-scale 1 --srf-time-scale 0.05` (dongle 1.05's
  link layer since M3 0.40; before, `0x0102`'s): one instruction is 0.05 µs of engine time (connection events every 2
  million instructions). M3's polling loop takes about 780 emulated instructions per pass and about 36 µs on the
  keyboard (28 000 passes/s at 160 MHz), so its own delays around the radio come out about as on silicon. The
  modelled dongle runs its own event timer and checks channel and timing, so the run checks M3's event timing as well
  as the protocol logic. It is deaf from 1.5 s to 3.5 s.
- Register models: the keyboard's DWC2 configuration and eFuse; GPIO inputs high except pin 25 (the charger reports
  full, so the battery query below has an answer without an ADC model; without the high inputs every key reads pressed
  and M3 enters the ROM loader, Esc held); `--read-seq b2000014:1:0`, so GINTSTS reads 0 (the plain-memory model cannot
  clear its write-1-to-clear bits, so USB events would repeat for ever and starve the polling loop); `--no-answer`
  over the GPIO, radio and SmartRF registers; the calibrations' read sequences of `compare-radio.py`.
- `--log` prints M3's log ring: `output: …`, `radio: connected`, `radio: link lost …`, every fourth test press
  `srf selftest: …`, each with M3's counters, and `radio: closed …`. The build requires: connected; before the loss at
  least 8 events and 4 test reports answered between events (the counters in the link-lost line); the link lost and
  connected again (`connects 2`); events answered after that; at least 2 consumer reports (`0x0e`) in
  `srf host payload types`; `output: USB (self-test)` and then `radio: closed, disconnect answered`; and the lead: at
  least 8 packets dropped by the modelled flag, the next answered packet on average less than 150 µs after one (`srf
  host 1.05:`; M3 0.39, which has no lead, retried about 405 µs later). Output: `work/fwbuild/emu-m3-srf.txt`.
- `--srf-host-data US:HEX` (M3 0.24): after the reconnect the modelled dongle carries the host's vendor requests in its
  answers (`02 AA 30 …` outside a session, then `AA 10`, `AA 30`, `AA 11`), as the dongle passes output reports on its
  interface 1; `srf host vendor replies` must show M3's four replies exactly: refused (`0f`), started (`55`), 100 %
  full (`55 64 02`), ended (`55`).
- The same trace up to the first transmission is `work/fwbuild/emu-m3-radio.txt`: M3's two SmartRF starts. With
  `work/emu-vendor/kbd-113-bankA.bin` present, `compare-radio.py keyboard` compares them with the vendor's.

## Console of our own firmware (Linux)

`c87-console.py` talks to the CDC-ACM console of our firmware (`1209:0001`, see
[firmware/README.md](../firmware/README.md#console-commands)). It finds the `ttyACM` device by VID:PID and needs the `dialout` group.
Everything it receives is appended to `work/console/<date>.txt`. Standard library only.

```sh
tools/c87-console.py                                   # interactive
tools/c87-console.py info efuse scan                   # run commands, print the answers
tools/c87-console.py --dump work/rom/rom.bin rom       # mask-ROM dump as a binary file (stops at the first fault)
tools/c87-console.py "log on" --log 30                 # key event log (off by default) for 30 s
tools/c87-console.py --serial probe info               # the RAM probe on the dongle, while the keyboard is 1209:0001 too
```

With several `1209:0001` consoles present (our keyboard firmware and the RAM probe), it refuses to guess; pick one with
`--serial` (the probe's is `probe`) or `--port`.

`reboot` and `loader` change the keyboard's state (as did `hs` in the M2 diag build), and so does `keymap reset` in the
RMK build (it erases the storage; M4 0.2/0.3 also had `keymap save`); send them only with approval ([docs/safety.md](../docs/safety.md)).
The ROM dump is NationalChip code: keep it in `work/` (git-ignored).

## Battery drain from `battery history`

`battery-report.py` reads one or more console logs containing our firmware's `battery history` dump
([firmware/README.md](../firmware/README.md#battery-voltage-and-its-history-m3-010)) and reports the drain of each
on-battery stretch, so runs with different power modes (A: `power off`, B: `power auto`) can be compared. It only reads
files, and the text may hold other console and log lines. A file with several dumps uses the last one unless `--all`
is given. Standard library only.

```sh
tools/battery-report.py work/console/2026-11-15.txt
tools/battery-report.py a.txt b.txt --from-mv 3700 --to-mv 4100 --csv work/battery.csv
tools/battery-report.py - < work/console/2026-11-15.txt
```

Only entries with pin 2 = 0 (no USB power) and `ok` > 0 are cell voltages: with the cable in, the ADC reads a
power-path node (4.45–4.65 V). Consecutive cell entries about 60 s apart form a segment; a gap or a reset starts a new
one. Each segment reports its time span, start/end mV, the vendor percentage there (the `BANDS`/`percent` table from
`firmware/src/battery.rs`, mirrored in Python), the power modes seen, the mean `wfi` share, the entries used, a
least-squares slope in mV/h with its standard error, and the simple (end − start)/duration. The first entry of a segment
may still be partly plugged (its `wfi` share is partial): it is kept and flagged, and left out of the slope unless
`--keep-first` is given. `--from-mv`/`--to-mv` restrict the slope to a voltage window, so runs are compared on the same
part of the non-linear Li-ion curve. With several segments the tool ends with a comparison table (mode, mV/h, h per
100 mV, mean `wfi`); `--csv` writes every parsed entry with its segment and whether it went into the slope.

`python3 tools/test_battery_report.py` runs the offline tests with synthetic histories.

## Battery through the vendor channel (Linux)

`vendor-battery.py` asks the keyboard for its battery once, with the vendor web driver's query on HID interface 1
(`AA 10`, `AA 30`, `AA 11`; [docs/hardware.md](../docs/hardware.md#battery-status-to-the-host-vendor-command-aa-30-static-2026-11-17)),
through the dongle (default) or, with `--keyboard`, over USB to vendor fw 1.13 in wired mode. It prints each answer
with its delay and the result (`battery: 100 %, full`); other input reports (the dongle's `AA D0`) are shown and
skipped. It finds the hidraw node as `vendor-loader.py` does and checks its report descriptor. The kernel driver in
[kernel/](../kernel/README.md) sends the same query. For access without sudo (also for `vendor-loader.py`):

```sh
sudo cp tools/udev/70-ctrl87-vendor.rules /etc/udev/rules.d/
sudo udevadm control --reload
sudo udevadm trigger
```

## Vial queries (Linux)

`vial-probe.py` sends only read commands to the Vial interface (usage page `0xFF60`) of the RMK build (`1209:0001`): the VIA
and Vial protocol versions, the keyboard ID, the compressed keyboard definition (checked against
`firmware/src/bin/rmk/vial.json`), the unlock state and keys, and the keymap of layers 0 and 1 as VIA keycodes. It needs
access to the hidraw node; install Vial's standard rule once (it also lets the Vial app and vial.rocks work):

```sh
sudo cp tools/udev/70-ctrl87-vial.rules /etc/udev/rules.d/
sudo udevadm control --reload
sudo udevadm trigger
```

## ABIN images: check, build, predict the boot bank

`abin.py` mirrors the bootloader's checks ([docs/flash-map.md](../docs/flash-map.md#boot-flow-bootloader-binh-confirmed-by-disassembly-2026-11-13)).
It only reads and writes files; it never talks to the keyboard. Standard library only.

```sh
tools/abin.py info work/fw/c87_keyboard_0113.bin                  # header fields and the bootloader's verdict
tools/abin.py select work/xloader/flash-1.bin                     # which bank boots from a flash dump
tools/abin.py build work/fw/c87_keyboard_0113.bin out.bin --boot-ver 2 --replace "Ctrl 87=C87-dev" --pad 0x1000
tools/abin.py select work/xloader/flash-1.bin --bank-a out.bin    # the same, with out.bin placed in bank A
tools/abin.py wrap fw.bin fw-abin.bin --entry 0x10002040          # our own firmware: header + raw binary
python3 tools/test_abin.py                                        # offline tests
```

`wrap` puts a header in front of a raw binary that is linked for the load address + `0x40` (default load `0x10002000`), with
copy length = the whole image, so the bootloader copies everything into SRAM. Defaults: `bin_boot_ver` 2, padding to 4 KiB.

`--replace` changes one whole C string in the payload to another of the same length. `build` then recomputes the payload
and header CRCs. `--pad 0x1000` pads with `0xFF` so `xloader.py write` accepts the file.

## USB loader: flash dump, write and restore (Linux)

`xloader.py` talks to the NationalChip Sagitta USB boot ROM ("X-Loader", `a700:0002`). The ROM starts when `JP1`
`BOOT` is held at `GND` while `RST` is tapped (see [docs/hardware.md](../docs/hardware.md)). The protocol is in
[docs/xloader-protocol.md](../docs/xloader-protocol.md). The tool **sends** commands and, except for `probe`, uploads NationalChip's
RAM loader, so each run needs the user's approval. The only stage-2 commands it sends are `dump` and `download`.
Standard library only (usbfs).

```sh
tools/fetch-sagitta-boot.py                       # once: download bootx v1.13.9, extract the loader into work/nationalchip/
tools/xloader.py probe                            # ROM handshake, INFO and ID only; nothing is uploaded
tools/xloader.py dump 0 0x100000 work/xloader/flash.bin
tools/xloader.py write 0xED000 ff-4k.bin          # WRITES: <= 4 KiB only (>4 KiB spills into 0xEE000 vendor KV)
tools/xloader.py restore work/xloader/flash-1.bin # WRITES: only the 4 KiB sectors that differ, then verify
tools/xloader.py restore work/xloader/flash-1.bin --range 0xED000:0xEE000
tools/xloader.py dump 0 0x40000 work/xloader/dongle-flash-1.bin    # dongle (256 KiB, dumped 2026-11-14)
tools/xloader.py run work/fwbuild/ctrl87-probe.bin                # our RAM probe in place of stage 2; no flash access
```

`run` uploads stage 1 unchanged, then sends a raw RAM image of ours through `DOWNLOAD_STAGE2` to `0x20002980`; stage 1
always jumps to `0x10002980` afterwards ([docs/xloader-protocol.md](../docs/xloader-protocol.md#stage-1)). It refuses an
`ABIN` flash image and any image that reaches past `0x20011DB0` (the end of NationalChip's own stage 2; the ROM keeps data
higher up while stage 1 receives). It then waits up to 10 s for `1209:0001` with serial `probe` to enumerate. No stage-2
command is sent and the flash is never accessed, so a power loss restores the device's own firmware. **Tested on the
dongle 2026-11-14 10:43:** the probe enumerated within a second; a replug brought back `36b0:2002`.

`--reboot` (with `write` or `restore`) sends stage 2's `reboot` at the end, so the chip resets without an `RST` tap. Together
with our firmware's `loader` command this is a flash cycle without `JP1` ([docs/safety.md](../docs/safety.md)):

```sh
tools/c87-console.py loader                                       # our firmware -> ROM loader (boot mode 3)
sudo tools/vendor-loader.py                                       # or: vendor fw 1.13 -> ROM loader (its HID command 0xF0)
tools/xloader.py write 0x2000 work/fwbuild/ctrl87-rmk-abin.bin --yes --reboot
```

Holding Esc while our firmware starts (from 0.5 of M3 and M4 0.1 on) also reboots into the ROM loader, like QMK's "bootmagic
lite"; this does not need the console.

`vendor-loader.py` finds the hidraw node of interface 1 of `36b0:2009`, refuses to send anything unless its report descriptor
is exactly fw 1.13's, asks for confirmation unless `--yes` is given, sends the 64-byte report `F0 00 …` and waits up to 5 s for
`a700:0002`. It needs root because the hidraw nodes are root-only. Tested 2026-11-13.

With `--dongle` it targets the 2.4 GHz dongle (`36b0:2002`) instead. It requires its interface 1 descriptor (vendor page `0xFF60`
with 32-byte reports, as read from sysfs on 2026-11-14), sends the 32-byte report `F0 00 …` (written as `00 F0 00×31`), prints
the first input report within 0.5 s, and waits for `a700:0002` the same way. In the dongle image 1.05 this is handler
`0x1300E8B4`, the same reset into boot mode 3 as the keyboard's. **Tested 2026-11-14 on the installed firmware
(`bcdDevice 0x0102`):** the reply is a full 32-byte input report starting `80` (the rest is stale buffer content), and
`a700:0002` appears within a second. Both targets refuse unless exactly one hidraw node matches, and refuse if `a700:0002` is
already present. The bus-powered dongle leaves boot mode 3 when it is unplugged and replugged (tested 2026-11-14), so no
`download` is needed to get out. The ROM answers one session per entry: replug and send `0xF0` again before each
`xloader.py` run.

`write` and `restore` erase whole 4 KiB sectors, so they accept only 4 KiB-aligned ranges. They refuse the boot area
`0x0`–`0x2000` (`BINH`, `BENV`) unless `--allow-boot-area` is given, and they ask for confirmation unless `--yes` is given.
`restore` lists the differing ranges before it writes. Both assume the keyboard's 1 MiB flash unless `--flash-size` says
otherwise. `restore` refuses an image whose size is not the flash size. For the dongle, pass `--flash-size 0x40000` (256 KiB,
confirmed by the dump). Stage 2 also refuses a `download` past the size in its own part table.
`dump` takes any length up to 16 MiB. Reading past the end is harmless but returns stale data: stage 2 ignores the failed
read and resends the last good 8 KiB block. If the loader
was entered through boot mode 3 (not `BOOT`), the mode stays set after `probe` or `dump` alone. Then a reset returns to the
loader, including `--reboot` after a `restore` that found nothing to write. The closing log line says which case applies:
after a successful `download` in the session, stage 2 has cleared the boot mode, and the next reset or replug boots the
firmware.
`python3 tools/test_xloader.py` runs the offline tests against a simulated stage 2.

`fetch-sagitta-boot.py` pins both the zip and the extracted loader by SHA-256. Every step is logged to
`work/xloader/<time>-<mode>.txt`. When done, or if a step fails, release `BOOT` and tap `RST` to return to the keyboard
firmware (dongle: unplug and replug it). For access without sudo, install the udev rule once:

```sh
sudo cp tools/udev/70-ctrl87-xloader.rules /etc/udev/rules.d/
sudo udevadm control --reload
```

The rule applies the next time the loader enumerates.

## FNIRSI FNB48P USB power meter (`fnb48p.py`)

`tools/fnb48p.py` reads live 100 Hz voltage, current, power, D+/D−, and temperature samples from an FNIRSI FNB48P
(`2e3c:0049`) over its dedicated **Micro-USB `PC` port** (standard library only, via `/dev/hidraw*`). No button press
is needed on the meter.

### One-time udev rule (Linux)

```sh
sudo cp tools/udev/70-fnirsi-fnb48p.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw
```

### Wiring (keep the meter's `PD COM` switch **OFF**)

1. **Telemetry link (always):** Micro-USB data cable from the Linux PC to the FNB48P's side **`PC`** port (powers the
   meter separately so its own screen draw does not bias the reading).
2. **Measurement path (`IN` → `OUT` → keyboard):**
   - **Option A (interactive console / flashing / A-B tests):** connect the PC to the FNB48P's **`IN`** port (USB-A male
     plug or USB-C `IN`), and the keyboard to **`OUT`**. Both `c87-console.py` and `xloader.py` work normally, but the
     active 480 MHz USB 2.0 PHY stays powered and `power auto` stays awake unless `power test` is used.
   - **Option B (true no-USB-host sleep floor):** connect a dumb 5 V USB wall charger or power bank to **`IN`**, and the
     keyboard to **`OUT`**. `D+/D−` read ~3.3 V (no USB host), so `power auto` enters `power slow idle` naturally while
     the PC still reads live 100 Hz telemetry over the `PC` port (fixed in M4 0.48: moving from a PC without rebooting
     clears `USB_RESET` on VBUS loss and drops straight to `14.36 mA` `slow=idle`).

### Usage & battery caveats

```sh
python3 tools/fnb48p.py --seconds 15 --label "M4-0.47 2.4G idle"
python3 tools/fnb48p.py --seconds 30 --settle 2.0 --csv work/power.csv
```

- **Wait for 100 % full (0 mA charging):** the keyboard's 8000 mAh Li-ion charger draws up to ~350–500 mA while
  charging, and its constant-voltage top-off tail tapers slowly (`99 %, charging`). Unplugging and re-plugging resets
  the charger IC's termination latch, triggering a brief (~5–10 min) top-off even at 100 %.
- When comparing modes while charging is still tapering, bracket tests with a start and end baseline and subtract the
  linear taper slope (mA/min). Once `battery` / `tools/vendor-battery.py` reports `100 %, full`, bus current drops to
  the exact steady-state board draw (~18–38 mA with LEDs off).
