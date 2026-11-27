# Plan: a first minimal own firmware

Status: 2026-11-14. M4 (RMK with Vial) runs on the keyboard; see the milestone table. M1, M1b and M2 work on the keyboard (M2 diag build): full speed, then 160 MHz and high speed; the matrix
scan types the right keys. Flashing no longer needs `JP1` while our firmware runs ([safety.md](safety.md)). M3 (daily-use
keyboard) works on the keyboard: all keys tried, the Fn layer and NKRO, at high speed. Based on static analysis of vendor fw 1.13 ([hardware.md](hardware.md),
[layout.md](layout.md), [flash-map.md](flash-map.md)). Every write to the keyboard needs the user's approval for that
specific action ([safety.md](safety.md)).

## Scope

The first firmware is a **wired USB keyboard only**: key matrix in, HID reports out. No wireless, per-key lighting, display,
tilt motor, battery handling or settings storage. Those come later ([wishlist.md](wishlist.md)).

It must also keep the hardware we do not drive in a safe state:

| Pins | Vendor "off" state | What we do |
|---|---|---|
| 40, 43 (tilt motor enables) | GPIO output, low | the same, first thing after reset |
| 36, 41 (tilt motor direction, PWM) | stopped PWM channels (init), pinmux code 8 after sleep | GPIO output, low, first thing after reset (since M3 0.32; the TC118S's standby) |
| 4, 17 (LED power enables, hypothesis) | GPIO output, low | the same |
| 3 (LED data) | IODMA | leave untouched |

These roles are inferred from the vendor code ([hardware.md](hardware.md#gpio-and-board-pins-fw-113-2026-11-13)). The motor
pins matter most: a motor that runs without a time limit can damage the tilt mechanism (wishlist T1).

## Boot contract (confirmed by the bootloader analysis)

- The image is an `ABIN` file ([firmware-image.md](firmware-image.md)) written to **bank A** (`0x2000`, at most `0x76000`
  bytes) with `bin_boot_ver` ≥ 2. Vendor 1.13 stays in bank B (`bin_boot_ver` 1) and boots again as soon as bank A is
  restored from the backup or made invalid.
- The bootloader checks only the magic, the header CRC and the payload CRC. It copies `hdr[0x1C]` bytes from the bank
  (header included) to `hdr[0x20]` and jumps to `hdr[0x14]`. It sets up the caches and the flash XIP (quad read) and nothing
  else that we know of: no watchdog, no clocks beyond the SPI controller.
- `tools/abin.py` already builds and checks such images; it needs a mode that wraps a raw binary instead of patching the
  vendor image.

**Memory layout for our image.** The simplest choice is an image that runs **entirely from SRAM**: `hdr[0x1C]` = the whole
image, so the bootloader copies everything and the code never depends on XIP or the remap unit (`0xF0200000`).

| Region | Address | Notes |
|---|---|---|
| Header + code copy | `0x10002000` (instruction alias) / `0x30002000` (code) / `0x20002000` (data) | The vendor enters through `0x1000xxxx` and runs from `0x3000xxxx`; `.data` is already in place after the copy, only `.bss` needs zeroing |
| SRAM end | `0x20028000` (vendor `sp` = `0x20027F00`) | Confirmed 2026-11-14; 152 KiB above the bootloader, plus its 8 KiB below `0x20002000` once it has jumped to us |
| Flash XIP | `0x13002000` = bank A, raw | In bank A the vendor remap is the identity, so code linked for `0x13002000` would also run without the remap, if the image grows |

## Code in XIP (stage 1, M4 0.3, 2026-11-14)

The RMK build no longer fits into SRAM with room to grow (M4 0.2 left about 5 KB of stack), so part of its code runs in
place from flash, as the vendor's does. Stage 1 moves only code that runs on events or once at start-up; the polling
loop's hot code stays in SRAM.

- **Image:** the SRAM part as before (the bootloader copies the header and this part, `hdr[0x1C]`), then the XIP part at
  the fixed image offset `0x28000`, which runs at `0x1302A000` (flash `0x2A000` in bank A). It may grow up to the keymap
  partition at flash `0x70000` (`link.x` asserts both limits). `abin.py wrap --copy-end` sets the copy length.
- **What goes there:** `firmware/link/<app>/xip-sections.x` lists input-section patterns per binary (v0-mangled names).
  For M4 0.3: everything after `xip::early_start` in `main` (the session start-up and the `block_on` loop), the Vial
  protocol, the keymap store except its polling task, postcard/serde, the USB descriptor builder and the console
  commands (polled through `xip::Cold`, a future whose `poll` is a function of its own in `.xip.text.cold`). About
  33 KB. The session itself (scan, RMK, USB driver, console task, store polling) is polled through `xip::Hot`, whose
  `poll` sits in `.sram.text.hot`, so its state machine is not inlined into `main_xip`. M3 has only its console commands
  (through `xip::Cold`) and the 1 KiB cache probe in XIP, about 9 KB.
- **What must stay in SRAM:** the start-up up to the Esc check and the XIP check (`xip::early_start`), the trap handler,
  the clock switch, the soft reset, and every function that reconfigures the SPI controller or waits for a busy flash
  (`flash::command_read`, `command_write`, `erase_sector`, `program`). Flash writes therefore block: the keyboard does not
  scan during an erase (tens of ms) or a page program (a few ms). If an erase or program fails part-way (a timeout), the
  driver still waits from SRAM until the flash is idle before it returns, and resets the chip if that does not happen
  within 10 s. `tools/check-xip.py` checks the call graph from these roots in every build and fails if one reaches XIP
  code or an indirect call it cannot resolve, or if `xip::Hot`'s poll is missing or in XIP.
- **Bank A only:** the XIP code is linked for bank A with the vendor's remap unit off. `early_start` compares the `ABIN`
  header seen through the XIP window with the SRAM copy and checks the boot bank; if either differs, it reboots into the
  ROM loader before anything runs from XIP.
- **Result:** SRAM code 114 KB → 84 KB. On the keyboard (2026-11-14 01:56) 0.3 boots, loads the stored keymap, saves
  Vial changes (including a sector erase), and leaves 34 KB of stack unused after a Vial session (0.2: 5 KB). A miss in
  XIP costs about 7.5 µs per 32-byte line; the polling loop runs at about 27300 passes/s
  ([hardware.md](hardware.md#executing-from-the-xip-window-measured-2026-11-14-m4-03)).
- **Next stages:** RMK's own storage (stage 2, below), then more code as needed, guided by the measurements. Retiming the
  flash clock like the vendor (clock ID 6 on the PLL) would make misses cheaper.
- **Loop-rate comparison:** `tools/build-firmware.sh rmk --all-sram` links the same code without the XIP patterns
  (`firmware/link/sram/xip-sections.x`); its `info` loop rate against the XIP build's shows what XIP costs on every pass.
  M4 0.3 fits that way with about 10 KB of stack at start-up (emulated); the images are kept as
  `work/fwbuild/ctrl87-rmk-0.3-sram-abin.bin` (SHA-256 `2cd40aa4…a0e0`) and `ctrl87-rmk-0.3-abin.bin` (`0ba0bce3…a435`,
  the image on the keyboard until 0.4). **Measured 2026-11-14:** all-SRAM 28180–28540 passes/s, XIP 27340: XIP costs
  about 3 % (about 200 cycles per pass). 0.4 does not fit into SRAM without XIP.

## Code in XIP (stage 2: RMK's storage, M4 0.4, 2026-11-14)

- RMK's `storage` feature on the same 32 KiB partition through a `NorFlash` adapter (`store::Partition`) over the
  blocking SRAM flash commands; details in [firmware/README.md](../firmware/README.md#settings-storage-m4-04).
- In XIP: the adapter, RMK's storage module and keymap loading, sequential-storage (patterns in
  `firmware/link/rmk/xip-sections.x`). The storage task is polled through `xip::Cold`, so the only XIP code on every pass
  is its idle check.
- **Sizes:** SRAM code 84.6 KB (0.3: 83.5 KB), XIP 58 KB (0.3: 33 KB); the emulated start-up leaves 24.7 KB of stack
  unused (0.3: 35.8 KB).
- **On the keyboard since 2026-11-14 08:23:** first start 2955 ms (8 erases, 1161 writes), normal start 236 ms (21912
  cached reads), no pause noticed while editing in Vial, 24196 bytes of stack never used after a Vial session, 29670
  passes/s.

## Code in XIP (stage 3: XIP-by-default before merging M3 into RMK, done 2026-11-27)

- **Why:** Bank A flash has plenty of room, but SRAM (160 KiB) was tight under the SRAM-by-default layout (M3 0.51 copied `0x1c840` bytes / 114.1 KiB into SRAM with only `3,808 B` of emulated stack headroom above `.bss`; RMK M4 0.5 copied `0x1a980` bytes / 106.4 KiB). Combining M3's features and RMK requires XIP-by-default.
- **Changes (`firmware/link.x`, `firmware/link/sram-common.x`, `firmware/link/<app>/sram-sections.x`, `tools/check-xip.py`, `tools/emu-firmware.py`):**
  1. Flipped `firmware/link.x` so `.text` and `.rodata` go into `.xip` and `.xip.rodata` by default, placed immediately after `_image_end_load` with no `0x28000` zero-padding gap. Replaced `link/*/xip-sections.x` and `--all-sram` (`CTRL87_ALL_SRAM`) with `link/sram-common.x` + `link/<app>/sram-sections.x` allowlists. Removed `profile.release-rmk` (`opt-level = "z"`) so RMK uses `release` (`opt-level = "s"`) without LLVM MachineOutliner stubs crossing SRAM/XIP.
  2. Made every mandatory SRAM root self-contained in `.sram.text.*` / `.sram.rodata.*`: split `clock::switch_to_160mhz_raw` (no `core::fmt` calls, formatting runs in XIP afterwards; `clock::Id` shrunk to 4 bytes; `PLL_CHECK_OFFSETS` in `.sram.rodata.clock`), put `flash::SAVED_REGS` / `OP_WREN`, `matrix::ROW_PINS_SRAM` / `COL_PINS_SRAM`, `soc::SAFE_PINS`, and `crash::NEW` in `.sram.rodata.*`, annotated `xip::probe_sram` as `.sram.text.probe`, split M3's `main` / `main_xip`, and wrapped M3's polling loop in `xip::hot` (`check-xip.py` requires `xip::Hot::poll` for both M3 and RMK). Removed the now-redundant `xip_bytes!` macro.
  3. Extended `tools/check-xip.py` (with unit tests in `tools/test_check_xip.py`) to track `auipc`/`lui`/`addi`/`mv`/loads/`raw_hi` and fail on any XIP `.rodata` load or pointer materialization from SRAM roots (except `xip::early_start` reading `__xip_start`/`__xip_end` and `flash::read_raw` / `xip::image_in_window` reading the XIP window below `__xip_start`) and disallowed all `core::fmt` indirect calls. Added `SpiFlash.xip_disabled()` in `tools/emu-firmware.py` to fail on any XIP fetch or read while the flash controller is disabled or CS is held low.
- **Result (emulator-verified, not yet flashed):**
  - **M3 0.52:** `.text 46,110 B`, `.rodata 176 B`, `.data 6,784 B`, `.bss 21,248 B`, `.xip 119,808 B`, `.xip.rodata 26,704 B`; SRAM copy `0xcfa0` (`51.9 KiB`, down from `114.1 KiB`), image `0x31000` bytes (down from `0x3d000`), emulated deepest SP `0x200249f0` (`67,408 B` above `.bss`, up from `3,808 B`).
  - **M4 0.6 (RMK):** `.text 25,958 B`, `.rodata 176 B`, `.data 1,216 B`, `.bss 4,428 B`, `.xip 147,200 B`, `.xip.rodata 15,672 B`; SRAM copy `0x6b20` (`26.8 KiB`, down from `106.4 KiB`), image `0x2f000` bytes (down from `0x38000`), emulated deepest SP `0x20021340` (`95,956 B` above `.bss`).

## Hardware bring-up sequence (from the vendor code)

1. **CPU**: set `mstatus.FS` (the vendor enables the FPU), set the T-Head CSR `0x7E1` bit 2 like the vendor, set `mtvec`
   (CLIC mode) and `mtvt`. The CLIC is at `0xE0800000` (64 interrupts; the vendor writes per-interrupt bytes at
   `0xE0801000` + 4·n).
2. **Clocks** (`0xB0600000`, [hardware.md](hardware.md#clock-controller-fw-113-2026-11-13)): replicate the vendor's early init
   `0x30002604` (sets `+0x14` bit 27, which the frequency getter treats as "PLL off"; clears a few divider registers) and the
   system clock init `0x30003430`/`0x300040F4`. Exact PLL and CPU frequency: open.
3. **Safe pin states** (table above), with the GPIO clock (ID `0x0D`) on.
4. **Key matrix.** Two options:
   - GPIO polling: rows and columns are known pads, and the GPIO registers are known. This is what RMK expects
     (`embedded-hal` pins). The diode direction is unknown, so the first test scans in both directions and reports which one
     sees keys. Driving one line at a time against pulled inputs cannot short anything.
   - The `kscan` block (`0xB0800000`, interrupt 45, clock ID `0x17`): lower power and what the vendor uses, but its register
     layout is only partly decoded.

   Start with GPIO polling.
5. **USB** ([hardware.md](hardware.md#usb-controller-synopsys-dwc2-confirmed)): clock ID `0x10` on (its register cleared first,
   like the vendor), pins 22/23 to pinmux
   function 1, `0xB220000C` low byte = `0x47`, then the DWC2 core init with the internal high-speed PHY (GUSBCFG bit 3, GCCFG
   bit 23, `0xB2100004 |= 3`), no VBUS sensing (B-valid override), interrupt 22. Read the FIFO depth from `GHWCFG3` at run
   time; the vendor uses `0x900` words.
6. **HID**: a boot-protocol keyboard first; NKRO and 8 kHz polling later.

For development use a test VID:PID such as `1209:0001` (pid.codes test PID), so the host never confuses our firmware with the
vendor's `36b0:2009`.

## Language and framework

**Recommendation: Rust, aiming at RMK, but reach the milestones below with a small Rust or C program first.**

- RMK needs an `embassy-usb-driver` implementation and `embedded-hal` pins. `embassy-usb-synopsys-otg` supports DWC2 with
  `PhyType::InternalHighSpeed` and a configurable FIFO depth. The Sagitta-specific PHY prelude (step 5) has to run before it,
  and we have to check which GUSBCFG/GCCFG bits the crate writes itself.
- Target `riscv32imafc-unknown-none-elf` (the vendor code uses atomics and the FPU). XThead and P instructions are not
  needed.
- Still to build for an embassy port: a time driver (CLINT `mtime` at `0xE000BFF8`, frequency unknown), CLIC interrupt
  handling, and the GPIO/USB glue. The executor itself is generic RISC-V.
- A C bring-up would follow the vendor's HAL structure more directly, and TinyUSB's `dwc2` driver is an alternative there. It
  is a detour if the goal is RMK.

**Toolchain (set up 2026-11-13).** The GNOME SDK's clang has no RISC-V backend and its `rustc` has no prebuilt `core` for
the target, so the build runs in a podman image with `rustup` ([tools/rust-env.sh](../tools/rust-env.sh),
[tools/build-firmware.sh](../tools/build-firmware.sh)). `tools/emu-firmware.py` runs the finished image in an emulator as a
smoke test. The code is in [firmware/](../firmware/README.md).

## Milestones

Each step is one image in bank A, written in the ROM loader after the user's approval, with the cable secured.

| # | Image | Success looks like | If it fails |
|---|---|---|---|
| M0 | Our boot stub: safe pin states, then an endless `wfi` loop | The keyboard stops enumerating (expected), and the motor and LEDs stay off | Restore bank A from the backup in the ROM loader |
| M1 | USB enumeration with an empty HID keyboard, **full speed** at 24 MHz. **Done 2026-11-13: it enumerates** ([analysis-log](analysis-log.md)) | `lsusb` shows `1209:0001` "CTRL87 M1 (test)", the kernel log shows a full-speed device | Restore bank A |
| M1b | The vendor's clock sequence to 160 MHz (PMU voltage first), then high speed. **Done 2026-11-13** (`hs` console command of the M2 diag build) | The kernel log shows a high-speed device | `RST`; restore bank A |
| M2 | Matrix scan by GPIO polling, both diode directions. **Done 2026-11-13:** columns drive, rows read, pull-ups (pad mode 3) | Keys produce reports; the log tells which direction works | Restore bank A |
| M3 | Full keymap layer 0 from [layout.md](layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13), Fn layer, NKRO and media keys, 160 MHz + high speed at start-up. **Done 2026-11-13** (0.2, [firmware/README.md](../firmware/README.md#behaviour-of-m3)) | Usable as a daily keyboard over USB | Restore bank A |
| M4 | RMK on top (if M1–M3 were done outside RMK). **0.1 runs on the keyboard since 2026-11-14:** RMK 0.9 with Vial, M3's scan and console ([firmware/README.md](../firmware/README.md#behaviour-of-m4-rmk)). **0.2** (on the keyboard since 2026-11-14) stores the keymap in flash; RMK's own storage does not fit into SRAM. **0.3** (on the keyboard since 2026-11-14 01:56) runs its event and start-up code from flash ([code in XIP](#code-in-xip-stage-1-m4-03-2026-11-14)). **0.4** (on the keyboard since 2026-11-14 08:23) uses RMK's own storage for all Vial settings ([stage 2](#code-in-xip-stage-2-rmks-storage-m4-04-2026-11-14)). **0.7** (built 2026-11-27, offline emulator verified) brings all M3 features (`kscan`, idle/slow sleep, watchdog/crash, 2.4 GHz link + AFH, battery ADC, lighting/display, tilt) and 27 Vial `customKeycodes` into RMK. Missing: NKRO and USB full-speed rebuild (RMK 0.9) | Vial or RMK configuration works | Restore bank A |

M0 has no positive signal of its own; it mainly proves the boot contract with our own linker layout. It can be merged
into M1.

**Way back, every time** (tested 2026-11-13, [safety.md](safety.md)): enter the ROM loader (`BOOT` to `GND`, tap `RST`), then
`tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes`. That puts the factory image (version 0) back
into bank A, so bank B (vendor 1.13) boots.

## Wireless strategy (decided 2026-11-14)

Both options below need our own code to drive the radio on the keyboard. They differ in the link protocol, and in
whether the dongle is flashed. Our recommendation, agreed with the user:

1. **Lab on the dongle, RAM only.** Bring up the radio on the 2.4 GHz dongle through `tools/xloader.py run`
   ([safety.md](safety.md#24-ghz-dongle-read-path-and-sector-write-and-restore-verified-2026-11-14)). Its flash is never
   written, and a replug restores the vendor firmware.
2. **Listen to the vendor link.** Use the same RAM code as a receiver, to observe the packets that vendor fw 1.13 on the
   keyboard exchanges with the dongle. This learns the vendor's SmartRF protocol from traffic, not only from the
   disassembly.
3. **Keyboard firmware speaks the vendor protocol** to the unmodified dongle. Users then never need to flash the dongle,
   which has no `BOOT` pad and no fallback. Stock and spare dongles work, the pairing survives, and the vendor keyboard
   firmware still works with the same dongle.
4. **Our own dongle firmware only if the vendor protocol blocks a real need,** and only with a proven loader entry.
   **Vial over the wireless link is not such a need**: the user configures over USB, which is used rarely.

1. ~~CPU and `mtime` frequencies.~~ The vendor runs at 160 MHz (PLL 24 × 20 / 3), and `mtime` counts at the system clock
   ([hardware.md](hardware.md#clock-frequencies-and-the-start-up-sequence-fw-113-2026-11-13-late)). Getting there needs the
   PMU voltage change, which M1 avoids by staying at 24 MHz; DWC2 needs an AHB clock of about 30 MHz or more for high speed.
   The full sequence is decoded ([hardware.md](hardware.md#the-switch-to-160-mhz-in-detail-fw-113-2026-11-13-night)); the
   M2 diag build measures `mtime` against the cycle counter.
2. Whether the mask ROM leaves anything enabled that our image must handle (a watchdog was not found in the bootloader).
3. The `kscan` register layout (only needed for low power).
4. Which GUSBCFG/GCCFG bits `embassy-usb-synopsys-otg` writes, and whether its non-DMA FIFO mode works on this core (the
   vendor uses DMA). Non-DMA mode works (M1–M3). Version 0.4.0 needs three fixes that upstream made later (OUT re-arm, IN
   transfers stopped on a bus reset, control stages ended on a bus reset); `firmware/src/usb.rs` back-ports them until a
   release has them.
5. ~~Where our firmware may store settings without touching the vendor records at `0xEE000`–`0xFD000`.~~ In the last
   32 KiB of its own bank (`0x70000`–`0x78000` for bank A), erased in the vendor layout (M4 0.2, 2026-11-14). The only free
   space outside both banks and the vendor settings is `0xFE000`–`0x100000` (2 sectors): too small for RMK's storage
   (about 7 KiB of keymap items plus a free sector), and a bank-local partition goes away with the bank's image. M4 0.4
   puts RMK's storage on the same 32 KiB (about 6.5 KB used with the defaults).
6. ~~A flash loop without the clip.~~ Done 2026-11-13 (from the vendor firmware too, with its HID command `0xF0` through
   `tools/vendor-loader.py`): our firmware's `loader` command (boot mode 3) plus stage 2's
   `download` and `reboot` replace both `JP1` steps. Every image we flash must keep a way into the loader (the `loader`
   command or an equivalent), or the next change needs `JP1` again.
7. The DWC2 core has one-way endpoints (1–6 IN, 7–12 OUT). Any USB stack, including RMK's, must pick endpoint numbers to match.
8. **SRAM is the limit.** M4 0.2 used about 125 KB of the 152 KiB above the bootloader. Stage 1 of code in XIP (M4 0.3,
   [above](#code-in-xip-stage-1-m4-03-2026-11-14)) moves about 33 KB of event and start-up code to flash; RMK's own
   storage, lighting, the display or wireless can follow the same way.
