# CTRL87 open firmware

Rust firmware for the Focus Lab CTRL87 (NationalChip Sagitta SoC, T-Head RV32IMAFC core). The plan and milestones are in
[docs/firmware-plan.md](../docs/firmware-plan.md); the hardware facts it relies on are in [docs/hardware.md](../docs/hardware.md).

**Status:**

- **M1** was tested on the keyboard on 2026-11-13: it enumerates at full speed with the pid.codes test ID `1209:0001`.
- **M2 diag** (0.4) ran on the keyboard on 2026-11-13: the matrix scan, the 160 MHz + high-speed switch and the clip-free
  flash loop all worked. Bank A was then restored to the vendor image.
- **M3** (`src/bin/m3`), a keyboard for daily use over USB with our own keyboard logic. **0.4 ran on the keyboard on
  2026-11-13**: high speed at 160 MHz, all keys tried, the Fn layer (F1–F12 consumer keys, PrtSc), NKRO and remote wake-up
  from S3 work. (0.1 had wrong pads for columns 8–15; 0.2 and 0.3 hung after a resume, see `src/usb.rs`.) 0.5 adds the
  Esc-at-start-up loader entry and moves the log ring to `.lowram`; it has not run on the keyboard yet.
- **M4** (`src/bin/rmk`), the same board support under [RMK](https://github.com/rmk-rs/rmk) 0.9 with Vial. **0.1 runs on
  the keyboard since 2026-11-14** (bank A): typing, the Fn layer, Vial (read and edit), remote wake-up, the Esc loader
  entry and the BIOS/UEFI set-up (boot protocol) work (see [below](#behaviour-of-m4-rmk)).
- Neither has lighting, display, motor, wireless or settings storage.

The board support is a library (`src/lib.rs`); each application is a binary on top of it.

| File | Contents |
|---|---|
| `link.x` | Runs everything from SRAM: code linked for the `0x3000` view, data for the `0x2000` view, loaded through the `0x1000` view; `.lowram` in the bootloader's 8 KiB below the image |
| `src/rt.rs` | Entry stub, `.bss`, trap handler (recovers from faults in `probe_read` only), critical section, clock bookkeeping, `embassy-time` driver on `mtime`, panic handler |
| `src/soc.rs` | Clock gates, pinmux, pads, GPIO, eFuse read, the safe pin states, the USB prelude, soft reset |
| `src/clock.rs` | Core voltage (PMU, eFuse trims, the regulator change in `wfi`), PLL and clock selectors for 160 MHz |
| `src/matrix.rs` | Matrix scan (columns drive, rows read) with the vendor's debounce |
| `src/keymap.rs` | The vendor's default layers 0 and 1 (Fn) as actions: key, consumer usage, Fn, vendor function |
| `src/console.rs` | Log ring buffer (in `.lowram`), the console commands, the CDC-ACM console task; applications add commands through `console::App` |
| `src/usb.rs` | Wraps `embassy-usb-synopsys-otg` 0.4.0: DWC2 core reset and PHY set-up, endpoint numbers from GHWCFG1/2 (this core has IN-only endpoints 1–6 and OUT-only 7–12), OUT endpoints re-armed with EPENA, high-speed `bInterval` encoding, full speed unless the clock switch succeeded. Back-ports two upstream fixes made after 0.4.0: queued IN transfers are stopped properly on a bus reset (and when an endpoint is disabled or stalled), and control-transfer stages end on a bus reset. Logs bus events to the console |
| `src/bin/m3/main.rs` | M3: start-up, then the USB session: HID interfaces, console, scan and report tasks, remote wake-up, in a busy-polling loop without interrupts |
| `src/bin/m3/keyboard.rs` | M3: layer choice per key at press time; the boot, NKRO and consumer reports; the NKRO/consumer report descriptor |
| `src/bin/rmk/main.rs` | M4: the vendor keymap converted to RMK actions, the matrix scan as an RMK input device, RMK's USB transport plus our console, all in the same busy-polling loop |
| `src/bin/rmk/vial.json` | Vial keyboard definition (layout from [docs/layout.md](../docs/layout.md)); `build.rs` compresses it into the image |

## Behaviour of M3

- **At start-up:**
  - the tilt-motor and LED enables are driven low;
  - the 23 matrix lines become GPIO inputs with pull-ups; the firmware checks that the 7 rows idle high;
  - the CPU switches to 160 MHz like the vendor (core voltage first). If the switch is refused (wrong chip ID in eFuse,
    or a clock already on the PLL), it stays at 24 MHz and USB runs at full speed.

  Both results are the first console lines. If Esc is held at that point (0.5 on), the firmware reboots into the ROM USB
  loader instead, like QMK's "bootmagic lite": a way to flash that does not need the console (tested with M4, 2026-11-14). A replug restarts the chip
  when it runs from USB power only (see Battery below).
- **Scan:** every millisecond, each column in turn is driven low for 15 µs and the rows are read. A press counts at the first
  scan that sees it; a release after 7 ms without contact (the vendor's `0x38` ticks, see
  [docs/layout.md](../docs/layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13)).
- **Keymap:** the vendor's default layers 0 and 1. Holding Fn selects layer 1; each key keeps the action it got when pressed.
  Fn+F1–F12 send consumer usages (brightness, home, mail, calculator, media player, previous/play/next, mute, volume);
  Fn+`, . /` send PrtSc, ScrLk and Pause. Vendor functions (lighting, wireless and the like) do nothing.
- **USB (`1209:0001`, "CTRL87 M3 (test)"):**

  | Interface | Endpoint | Contents |
  |---|---|---|
  | 0 | EP 1 IN, 8 bytes | Boot keyboard (6 keys). Used when the host selects the boot protocol (a BIOS) or with `nkro off` |
  | 1 | EP 2 IN, 32 bytes | Report ID 1: NKRO keyboard (modifier byte + bitmap of usages `0x00`–`0xDF`); report ID 2: one consumer usage |
  | 2, 3 | EP 3 IN, EP 4 IN, EP 7 OUT | CDC-ACM console |

  Keys go to exactly one of the two keyboard reports; the other stays empty. A bus reset returns interface 0 to the report
  protocol. The interrupt endpoints have bInterval 1: the host polls every 125 µs at high speed and every 1 ms at full speed
  (the matrix is scanned every 1 ms either way).
- **Full-speed hosts:** the descriptors are built before the speed is known. If high speed was offered but the host
  enumerates at full speed (a full-speed hub, dock or KVM), the firmware disconnects and reconnects with full-speed
  descriptors. That lasts until the next reset (untested: there was no USB 1.1 hub to try it with).
- **Remote wake-up:** the configuration descriptor offers it. If the host enabled it and suspends the bus, a key press wakes
  the host (tested from S3 on Linux, 2026-11-13; the root hub's `power/wakeup` must be `enabled` too). The key reports
  written during the suspend are dropped at the host's bus reset.
- **Battery:** the firmware does nothing about the battery and never sleeps; it busy-polls at 160 MHz. Whether the chip stays
  powered from the battery with the cable unplugged depends on the power switch (a replug restarted it once), and whether
  the charger needs the SoC to charge is not known.
- **Console:** output waits until DTR has been up for 100 ms, so the host tty's echo during opening does not come back as
  input. The key event log is off by default, because anyone who can open the console could read what is typed. USB bus
  events (bus reset with speed, suspend, resume, remote wake-up, stopped transfers) are always logged, with the time since
  start in milliseconds.

### Console commands

`tools/c87-console.py` finds the `ttyACM` device of `1209:0001`. Any serial terminal also works; the firmware echoes input.

| Command | What it does | Changes state? |
|---|---|---|
| `info` | clock, PMU, boot-mode, HID and USB registers; measures `mtime` against the cycle counter | no |
| `efuse` | the 32 eFuse bytes (read sequence of the vendor) | no |
| `peek ADDR [LEN]`, `rom` | hex dump below `0x40000000`, faults shown as `--------`; `rom` = `peek 0 10000` | no |
| `reg ADDR` | one 32-bit read at any address (may have side effects on FIFO registers) | maybe |
| `scan` | idle row levels, scan and press counts, keys down | no |
| `log on/off` | key event log (default off) | no |
| `hid on/off`, `nkro on/off` | M3 only: HID reports, NKRO bitmap vs. the 6-key boot report | no |
| `reboot` | soft reset through CSR `0x7E1`; boot-mode register untouched | **yes** |
| `loader` | `0xB0700008` = 3, then the soft reset: the ROM USB loader starts (confirmed 2026-11-13) | **yes** |

## Behaviour of M4 (RMK)

The same start-up (including Esc for the loader), scan, debounce and console as M3; RMK does the rest.

- **Keymap:** 4 layers. Layers 0 and 1 are the vendor's (as in M3), converted to RMK actions: Fn is `MO(1)`, consumer
  usages become RMK's consumer keys, vendor functions do nothing. RMK has no consumer usage `0x183` (AL Consumer Control
  Configuration), so Fn+F6 does nothing. Layers 2 and 3 are transparent, for the user.
- **Vial:** keyboard ID `a54b8e308e0715be`, definition `src/bin/rmk/vial.json` (the ANSI keys only). Unlock: hold Esc and
  Enter. Changes are kept in RAM only: there is no flash storage yet, so a restart returns to the defaults. Linux needs
  [tools/udev/70-ctrl87-vial.rules](../tools/udev/70-ctrl87-vial.rules) for the Vial app or vial.rocks (tested in Chromium,
  also as a Flatpak); `tools/vial-probe.py` reads the protocol versions, the definition and the keymap.
- **USB (`1209:0001`, "CTRL87 RMK (test)", serial `vial:f64c2b3c;rmk:0.9.0`):** RMK's boot keyboard (interface 0, 6-key
  report, LED output), its composite report (interface 1: mouse, consumer, system control), the Vial interface (2), and our
  CDC-ACM console (3, 4). **No NKRO** (RMK 0.9 has none), and no full-speed fallback: RMK's USB stack is built once, so on a
  full-speed link the high-speed descriptors stay and the console logs it.
- **Remote wake-up:** RMK requests it when a report is due while the bus is suspended (tested from S3, 2026-11-14).
- **Size:** about 113 KB of code and data, built with `opt-level = "z"`. The emulator's start-up path leaves about 22 KB of the
  stack unused; the RMK future (about 17.6 KB) lives on the stack.
- **Console:** the same commands, without `hid` and `nkro`.

## Build and flash

Build (see [tools/README.md](../tools/README.md#open-firmware-build-and-offline-smoke-test-linux)):

```sh
tools/build-firmware.sh m3     # -> work/fwbuild/ctrl87-m3-abin.bin
tools/build-firmware.sh rmk    # -> work/fwbuild/ctrl87-rmk-abin.bin
```

Writing the image to the keyboard needs the ROM loader and the user's approval for that specific write
([docs/safety.md](../docs/safety.md)). From the vendor firmware, enter the loader with `JP1` (`BOOT` + `RST`). While our firmware
runs, use its `loader` command instead:

```sh
tools/c87-console.py loader                                                                 # only from our firmware
tools/xloader.py write 0x2000 work/fwbuild/ctrl87-rmk-abin.bin --yes --reboot                # into bank A
tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes --reboot      # way back: vendor 1.13
```
