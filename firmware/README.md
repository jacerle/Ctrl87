# CTRL87 open firmware

Rust firmware for the Focus Lab CTRL87 (NationalChip Sagitta SoC, T-Head RV32IMAFC core). The plan and milestones are in
[docs/firmware-plan.md](../docs/firmware-plan.md); the hardware facts it relies on are in [docs/hardware.md](../docs/hardware.md).

**Status:**

- **M1** was tested on the keyboard on 2026-11-13: it enumerates at full speed with the pid.codes test ID `1209:0001`.
- **M2 diag** (0.4) ran on the keyboard on 2026-11-13: the matrix scan, the 160 MHz + high-speed switch and the clip-free
  flash loop all worked. Bank A was then restored to the vendor image.
- The current code is **M3** (0.4), a keyboard for daily use over USB. **It runs on the keyboard since 2026-11-13**: high
  speed at 160 MHz, all keys tried, the Fn layer (F1–F12 consumer keys, PrtSc), NKRO and remote wake-up from S3 work.
  (0.1 had wrong pads for columns 8–15; 0.2 and 0.3 hung after a resume, see `src/usb.rs`.) It has no lighting, display,
  motor, wireless or settings storage.

| File | Contents |
|---|---|
| `link.x` | Runs everything from SRAM: code linked for the `0x3000` view, data for the `0x2000` view, loaded through the `0x1000` view |
| `src/rt.rs` | Entry stub, `.bss`, trap handler (recovers from faults in `probe_read` only), critical section, clock bookkeeping, `embassy-time` driver on `mtime`, panic handler |
| `src/soc.rs` | Clock gates, pinmux, pads, GPIO, eFuse read, the safe pin states, the USB prelude, soft reset |
| `src/clock.rs` | Core voltage (PMU, eFuse trims, the regulator change in `wfi`), PLL and clock selectors for 160 MHz |
| `src/matrix.rs` | Matrix scan (columns drive, rows read) with the vendor's debounce |
| `src/keymap.rs` | The vendor's default layers 0 and 1 (Fn) as actions: key, consumer usage, Fn, vendor function |
| `src/keyboard.rs` | Layer choice per key at press time; the boot, NKRO and consumer reports; the NKRO/consumer report descriptor |
| `src/console.rs` | Log ring buffer and the console commands |
| `src/usb.rs` | Wraps `embassy-usb-synopsys-otg` 0.4.0: DWC2 core reset and PHY set-up, endpoint numbers from GHWCFG1/2 (this core has IN-only endpoints 1–6 and OUT-only 7–12), OUT endpoints re-armed with EPENA, high-speed `bInterval` encoding, full speed unless the clock switch succeeded. Back-ports two upstream fixes made after 0.4.0: queued IN transfers are stopped properly on a bus reset (and when an endpoint is disabled or stalled), and control-transfer stages end on a bus reset. Logs bus events to the console |
| `src/main.rs` | Start-up, then the USB session: HID interfaces, console, scan and report tasks, remote wake-up, in a busy-polling loop without interrupts |

## Behaviour of M3

- **At start-up:**
  - the tilt-motor and LED enables are driven low;
  - the 23 matrix lines become GPIO inputs with pull-ups; the firmware checks that the 7 rows idle high;
  - the CPU switches to 160 MHz like the vendor (core voltage first). If the switch is refused (wrong chip ID in eFuse,
    or a clock already on the PLL), it stays at 24 MHz and USB runs at full speed.

  Both results are the first console lines.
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
| `log on/off`, `hid on/off`, `nkro on/off` | key event log (default off), HID reports, NKRO bitmap vs. the 6-key boot report | no |
| `reboot` | soft reset through CSR `0x7E1`; boot-mode register untouched | **yes** |
| `loader` | `0xB0700008` = 3, then the soft reset: the ROM USB loader starts (confirmed 2026-11-13) | **yes** |

## Build and flash

Build (see [tools/README.md](../tools/README.md#open-firmware-build-and-offline-smoke-test-linux)):

```sh
tools/build-firmware.sh        # -> work/fwbuild/ctrl87-fw-abin.bin
```

Writing the image to the keyboard needs the ROM loader and the user's approval for that specific write
([docs/safety.md](../docs/safety.md)). From the vendor firmware, enter the loader with `JP1` (`BOOT` + `RST`). While our firmware
runs, use its `loader` command instead:

```sh
tools/c87-console.py loader                                                                 # only from our firmware
tools/xloader.py write 0x2000 work/fwbuild/ctrl87-fw-abin.bin --yes --reboot                 # into bank A
tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes --reboot      # way back: vendor 1.13
```
