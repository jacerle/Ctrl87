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
| 36, 41 (tilt motor PWM) | pinmux mode 0 (code 8) | leave untouched, or set code 8 |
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
| M4 | RMK on top (if M1–M3 were done outside RMK). **0.1 runs on the keyboard since 2026-11-14:** RMK 0.9 with Vial, M3's scan and console ([firmware/README.md](../firmware/README.md#behaviour-of-m4-rmk)). Missing: flash storage for Vial changes, NKRO (not in RMK 0.9) | Vial or RMK configuration works | Restore bank A |

M0 has no positive signal of its own; it mainly proves the boot contract with our own linker layout. It can be merged
into M1.

**Way back, every time** (tested 2026-11-13, [safety.md](safety.md)): enter the ROM loader (`BOOT` to `GND`, tap `RST`), then
`tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes`. That puts the factory image (version 0) back
into bank A, so bank B (vendor 1.13) boots.

## Open questions that affect the plan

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
5. Where our firmware may store settings later without touching the vendor records at `0xEE000`–`0xFD000`.
6. ~~A flash loop without the clip.~~ Done 2026-11-13 (from the vendor firmware too, with its HID command `0xF0` through
   `tools/vendor-loader.py`): our firmware's `loader` command (boot mode 3) plus stage 2's
   `download` and `reboot` replace both `JP1` steps. Every image we flash must keep a way into the loader (the `loader`
   command or an equivalent), or the next change needs `JP1` again.
7. The DWC2 core has one-way endpoints (1–6 IN, 7–12 OUT). Any USB stack, including RMK's, must pick endpoint numbers to match.
