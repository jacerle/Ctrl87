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
  Esc-at-start-up loader entry and moves the log ring to `.lowram`; 0.6 adds the board-support changes of M4 0.2 (the
  `flash` command, a smaller log ring, the stack watermark) and of M4 0.3 (the XIP start-up check, the `xip` command,
  the loop rate in `info`; only its console commands and the cache probe run from flash, about 9 KB). Neither has run on the keyboard yet.
- **M4** (`src/bin/rmk`), the same board support under [RMK](https://github.com/rmk-rs/rmk) 0.9 with Vial. **0.1 runs on
  the keyboard since 2026-11-14** (bank A): typing, the Fn layer, Vial (read and edit), remote wake-up, the Esc loader
  entry and the BIOS/UEFI set-up (boot protocol) work (see [below](#behaviour-of-m4-rmk)). **0.2 runs on the keyboard since
  2026-11-14 01:18:** it saves Vial keymap changes in flash ([keymap storage](#keymap-storage-m4-02)); a changed key survived a
  replug. **0.3 runs on the keyboard since 2026-11-14 01:56:** its event and start-up code runs from flash
  ([code in XIP](#code-in-xip-m4-03)); typing, Vial saves and the stored keymap work, and 34 KB of stack stay unused.
- Neither has lighting, display, motor or wireless.

The board support is a library (`src/lib.rs`); each application is a binary on top of it.

| File | Contents |
|---|---|
| `link.x` | The SRAM part (code linked for the `0x3000` view, data for the `0x2000` view, loaded through the `0x1000` view; `.lowram` in the bootloader's 8 KiB below the image) and the XIP part at image offset `0x28000` (runs at `0x1302A000`) |
| `link/<app>/xip-sections.x` | Per binary: which input sections (functions) go into the XIP part |
| `src/xip.rs` | The start-up that must not depend on XIP (`early_start`: safe pins, matrix, Esc check, check that the XIP window shows our image), `Cold` and `Hot` (futures polled from a function of their own in XIP or in SRAM, so a state machine is not inlined into its caller), the cache-miss benchmark |
| `src/rt.rs` | Entry stub, `.bss`, stack watermark (`_start` fills the free stack with a pattern), trap handler (recovers from faults in `probe_read` only), critical section, clock bookkeeping, `embassy-time` driver on `mtime`, panic handler |
| `src/soc.rs` | Clock gates, pinmux, pads, GPIO, eFuse read, the safe pin states, the USB prelude, soft reset |
| `src/clock.rs` | Core voltage (PMU, eFuse trims, the regulator change in `wfi`), PLL and clock selectors for 160 MHz |
| `src/matrix.rs` | Matrix scan (columns drive, rows read) with the vendor's debounce |
| `src/keymap.rs` | The vendor's default layers 0 and 1 (Fn) as actions: key, consumer usage, Fn, vendor function |
| `src/flash.rs` | SPI NOR flash through the DWC_ssi controller ([docs/hardware.md](../docs/hardware.md#spi-flash-controller-dwc_ssi-2026-11-14)): reads through the cached XIP window, status/erase/program commands with the XIP set-up saved and restored, writes only inside the boot bank's last 32 KiB, every write read back. The commands run from SRAM and block while the flash is busy |
| `src/console.rs` | Log ring buffer (3.75 KiB in `.lowram`), the console commands, the CDC-ACM console task; applications add commands through `console::App` |
| `src/usb.rs` | Wraps `embassy-usb-synopsys-otg` 0.4.0: DWC2 core reset and PHY set-up, endpoint numbers from GHWCFG1/2 (this core has IN-only endpoints 1–6 and OUT-only 7–12), OUT endpoints re-armed with EPENA, high-speed `bInterval` encoding, full speed unless the clock switch succeeded. Back-ports two upstream fixes made after 0.4.0: queued IN transfers are stopped properly on a bus reset (and when an endpoint is disabled or stalled), and control-transfer stages end on a bus reset. Logs bus events to the console |
| `src/bin/m3/main.rs` | M3: start-up, then the USB session: HID interfaces, console, scan and report tasks, remote wake-up, in a busy-polling loop without interrupts |
| `src/bin/m3/keyboard.rs` | M3: layer choice per key at press time; the boot, NKRO and consumer reports; the NKRO/consumer report descriptor |
| `src/bin/rmk/main.rs` | M4: the vendor keymap converted to RMK actions, the matrix scan as an RMK input device, RMK's USB transport plus our console, all in the same busy-polling loop |
| `src/bin/rmk/store.rs` | M4: keymap snapshots in the flash partition, loaded at start-up and saved after Vial changes |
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
| `info` | clock, PMU, boot-mode, HID and USB registers, stack watermark, polling loop rate; measures `mtime` against the cycle counter | no |
| `flash` | SPI flash JEDEC ID, status registers 1–3, controller registers, the storage partition; tests write enable (`06`) and disable (`04`), which change no flash content | no |
| `efuse` | the 32 eFuse bytes (read sequence of the vendor) | no |
| `xip` | XIP code range, the window check, cache-miss cost of code and data (cycles cold/warm, XIP and SRAM), the remap unit's enable mask | no |
| `peek ADDR [LEN]`, `rom` | hex dump below `0x40000000`, faults shown as `--------`; `rom` = `peek 0 10000` | no |
| `reg ADDR` | one 32-bit read at any address (may have side effects on FIFO registers) | maybe |
| `scan` | idle row levels, scan and press counts, keys down | no |
| `log on/off` | key event log (default off) | no |
| `hid on/off`, `nkro on/off` | M3 only: HID reports, NKRO bitmap vs. the 6-key boot report | no |
| `keymap` | M4 only: the keymap partition, the newest record, what was loaded, saves since start-up | no |
| `keymap save` | M4 only: save the keymap now, even if unchanged | **yes** (flash) |
| `keymap reset` | M4 only: erase the keymap partition, then soft reset: the default keymap | **yes** (flash) |
| `reboot` | soft reset through CSR `0x7E1`; boot-mode register untouched | **yes** |
| `loader` | `0xB0700008` = 3, then the soft reset: the ROM USB loader starts (confirmed 2026-11-13) | **yes** |

## Behaviour of M4 (RMK)

The same start-up (including Esc for the loader), scan, debounce and console as M3; RMK does the rest.

- **Keymap:** 4 layers. Layers 0 and 1 are the vendor's (as in M3), converted to RMK actions: Fn is `MO(1)`, consumer
  usages become RMK's consumer keys, vendor functions do nothing. RMK has no consumer usage `0x183` (AL Consumer Control
  Configuration), so Fn+F6 does nothing. Layers 2 and 3 are transparent, for the user.
- **Vial:** keyboard ID `a54b8e308e0715be`, definition `src/bin/rmk/vial.json` (the ANSI keys only). Unlock: hold Esc and
  Enter. Keymap changes are saved in flash (0.2 on, see below); macros, combos and the other Vial settings stay in RAM
  only. Linux needs
  [tools/udev/70-ctrl87-vial.rules](../tools/udev/70-ctrl87-vial.rules) for the Vial app or vial.rocks (tested in Chromium,
  also as a Flatpak); `tools/vial-probe.py` reads the protocol versions, the definition and the keymap.
- **USB (`1209:0001`, "CTRL87 RMK (test)", serial `vial:f64c2b3c;rmk:0.9.0`):** RMK's boot keyboard (interface 0, 6-key
  report, LED output), its composite report (interface 1: mouse, consumer, system control), the Vial interface (2), and our
  CDC-ACM console (3, 4). **No NKRO** (RMK 0.9 has none), and no full-speed fallback: RMK's USB stack is built once, so on a
  full-speed link the high-speed descriptors stay and the console logs it.
- **Remote wake-up:** RMK requests it when a report is due while the bus is suspended (tested from S3, 2026-11-14).
- **Size (0.3):** about 97 KB of code and data in SRAM plus about 33 KB of code in XIP, built with `opt-level = "z"`. The
  RMK future and its first poll live on the stack. `info` shows the stack that has never been used since start-up (the
  watermark). 0.2 (everything in SRAM, 125 KB) had 5596 of 25684 bytes unused on the keyboard after start-up and 4960 after
  a Vial session; 0.3 had 35100 of 55636 unused after start-up and 34464 after a Vial session (2026-11-14).
- **Console:** the same commands, without `hid` and `nkro`, plus `keymap`.

### Code in XIP (M4 0.3)

Details in [docs/firmware-plan.md](../docs/firmware-plan.md#code-in-xip-stage-1-m4-03-2026-11-14).

- `main` first calls `xip::early_start` (SRAM): safe pins, matrix, the Esc check, and a check that the XIP window at
  bank A shows our own image. Only then does `main_xip` (in flash) start the session. Booted from bank B, or with the
  vendor's remap unit active, the firmware reboots into the ROM loader instead.
- In flash: the session start-up and the `block_on` loop, the Vial protocol, the keymap store (except its polling task),
  postcard/serde, the USB descriptor builder and the console commands (`xip::Cold`). In SRAM: the session that is
  polled on every pass (`xip::Hot`: the scan, RMK's keyboard processing, the USB driver, the console task), the clock
  switch, the trap handler and the flash commands.
- Flash writes block: no task runs while the flash erases a sector (tens of ms) or programs a page (a few ms), so a
  keymap save pauses the scan briefly. The build fails if `tools/check-xip.py` finds a path from the flash commands or
  the start-up into XIP.
- `xip` on the console: the XIP range, whether the window shows our image, and the cycles for 1 KiB of code and 4 KiB of
  data after a cache invalidate and warm, from XIP and from SRAM. `info` shows the polling loop's passes per second.

### Keymap storage (M4 0.2)

RMK's own storage (`storage` feature: sequential-storage and postcard for every setting) does not fit: it made the image
about 37 KB larger and needed about 27 KB of stack, against 160 KiB of SRAM. So `src/bin/rmk/store.rs` stores only the
keymap:

- **Where:** the last 32 KiB of the bank the firmware was booted from (bank A: `0x70000`–`0x78000`), eight 4 KiB sectors
  used as a ring. The vendor settings and the other bank are never written ([docs/safety.md](../docs/safety.md#flash-writes-by-our-own-firmware-m4-02-on)).
- **Record:** a 20-byte header (magic `C87K`, sequence number, layers/rows/columns/format, payload length, CRC-32) and
  the postcard encoding of all 384 key actions (about 0.8 KB for the default keymap, at most 3.84 KB, so a record always
  fits into a sector). Records follow each other inside a sector; when the next one does not fit, the next sector is erased
  and the record goes there. The valid record with the highest sequence number wins; a record with a bad CRC (an
  interrupted write) is skipped, so the one before it stays in effect.
- **Saving:** every 250 ms the firmware encodes the live keymap and compares its CRC with the saved one. A change is saved
  once it has stayed the same for 2 s (a Vial layout file arrives as many single-key changes). Erase and program yield to
  the other tasks while the flash is busy. A start-up without a record does not write anything until the keymap changes.
- **Loading:** at start-up the newest record replaces the default keymap if its layout and format match and it decodes
  completely; otherwise the defaults stay. The start-up log says which (`keymap: stored record N` or `keymap: defaults`).
- **Resetting:** `keymap reset` erases the partition and reboots. A stored keymap also hides changes to the defaults in a
  newer firmware build, so reset after flashing one if the new defaults are wanted. Restoring bank A from the backup
  erases the partition too.

## Build and flash

Build (see [tools/README.md](../tools/README.md#open-firmware-build-and-offline-smoke-test-linux)):

```sh
tools/build-firmware.sh m3     # -> work/fwbuild/ctrl87-m3-abin.bin
tools/build-firmware.sh rmk    # -> work/fwbuild/ctrl87-rmk-abin.bin
tools/build-firmware.sh rmk --all-sram   # -> work/fwbuild/ctrl87-rmk-sram-abin.bin, for a loop-rate comparison
```

Writing the image to the keyboard needs the ROM loader and the user's approval for that specific write
([docs/safety.md](../docs/safety.md)). From the vendor firmware, enter the loader with `JP1` (`BOOT` + `RST`). While our firmware
runs, use its `loader` command instead:

```sh
tools/c87-console.py loader                                                                 # only from our firmware
tools/xloader.py write 0x2000 work/fwbuild/ctrl87-rmk-abin.bin --yes --reboot                # into bank A
tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes --reboot      # way back: vendor 1.13
```
