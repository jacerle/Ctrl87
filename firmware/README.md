# CTRL87 open firmware

Rust firmware for the Focus Lab CTRL87 (NationalChip Sagitta SoC, T-Head RV32IMAFC core). The plan and milestones are in
[docs/firmware-plan.md](../docs/firmware-plan.md); the hardware facts it relies on are in [docs/hardware.md](../docs/hardware.md).

**Status:**

- **M1** was tested on the keyboard on 2026-11-13: it enumerates at full speed with the pid.codes test ID `1209:0001`.
- The current code is the **M2 diag** build (0.4). It **ran on the keyboard on 2026-11-13**, and everything below worked.
  Bank A was then restored to the vendor image. It contains:
  - the matrix scan by GPIO polling (M2), in both diode directions;
  - layer-0 HID reports;
  - a CDC-ACM console;
  - the 160 MHz + high-speed switch (M1b) as a console command.

  It has no lighting, display, motor or wireless.

| File | Contents |
|---|---|
| `link.x` | Runs everything from SRAM: code linked for the `0x3000` view, data for the `0x2000` view, loaded through the `0x1000` view |
| `src/rt.rs` | Entry stub, `.bss`, trap handler (recovers from faults in `probe_read` only), critical section, clock bookkeeping, `embassy-time` driver on `mtime`, panic handler |
| `src/soc.rs` | Clock gates, pinmux, pads, GPIO, eFuse read, the safe pin states, the USB prelude, soft reset |
| `src/clock.rs` | M1b: core voltage (PMU, eFuse trims, the regulator change in `wfi`), PLL and clock selectors for 160 MHz |
| `src/matrix.rs` | M2: pull calibration and the scan in both directions, with debouncing |
| `src/keymap.rs` | Default layer 0 as HID usages; the boot keyboard report |
| `src/console.rs` | Log ring buffer and the console commands |
| `src/usb.rs` | Wraps `embassy-usb-synopsys-otg`: DWC2 core reset and PHY set-up, endpoint numbers from GHWCFG1 (this core has IN-only endpoints 1–6 and OUT-only 7–12), OUT endpoints re-armed with EPENA; full speed unless switched to high speed |
| `src/main.rs` | USB sessions with a HID keyboard and a CDC-ACM console, run in a busy-polling loop without interrupts |

## Behaviour of the M2 diag build

- **At start-up:**
  - the tilt-motor and LED enables are driven low;
  - the 23 matrix lines become GPIO inputs;
  - the firmware reads their idle level with pad pull mode 3 (`0x300`), mode 4 (`0x100`) and no pull. It picks a mode that
    holds every line at the same level and drives the opposite level while scanning. The result is the first console line.
- **Every millisecond** it scans twice:
  1. it drives each row in turn and reads the columns;
  2. it drives each column in turn and reads the rows.

  Only one line is an output at a time. A key counts as down if either pass sees it. Releases are reported after 5 quiet
  scans. Each change is logged with the pass that saw it, which tells the diode direction.
- **Console output** waits until DTR has been up for 100 ms, so the host tty's echo during opening does not come back as input.
- **HID:** reports come from layer 0 ([docs/layout.md](../docs/layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13)), with no
  Fn layer. More than 12 keys down at once pauses the reports until all keys are up.
- **USB:**
  - full speed at the 24 MHz crystal clock until `hs` is given;
  - `hs` disconnects, switches to 160 MHz like the vendor, and reconnects at high speed. If the switch is refused, it reconnects
    at full speed. The steps are logged.

### Console commands

`tools/c87-console.py` finds the `ttyACM` device of `1209:0001`. Any serial terminal also works; the firmware echoes input.

| Command | What it does | Changes state? |
|---|---|---|
| `info` | clock, PMU, boot-mode and USB registers; measures `mtime` against the cycle counter | no |
| `efuse` | the 32 eFuse bytes (read sequence of the vendor) | no |
| `peek ADDR [LEN]`, `rom` | hex dump below `0x40000000`, faults shown as `--------`; `rom` = `peek 0 10000` | no |
| `reg ADDR` | one 32-bit read at any address (may have side effects on FIFO registers) | maybe |
| `scan` | pull calibration, key-down counts per direction, keys down | no |
| `log on/off`, `hid on/off` | key event log, HID reports | no |
| `hs` | M1b: core voltage level 8, PLL 160 MHz, USB reconnect at high speed | **yes** |
| `reboot` | soft reset through CSR `0x7E1`; boot-mode register untouched | **yes** |
| `loader` | `0xB0700008` = 3, then the soft reset (hypothesis: the ROM USB loader starts) | **yes** |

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
