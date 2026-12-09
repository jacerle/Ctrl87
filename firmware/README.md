# CTRL87 open firmware

Rust firmware for the Focus Lab CTRL87 (NationalChip Sagitta SoC, T-Head RV32IMAFC core). The plan and milestones are in
[docs/firmware-plan.md](../docs/firmware-plan.md); the hardware facts it relies on are in [docs/hardware.md](../docs/hardware.md).

**Status:**

- **M1** was tested on the keyboard on 2026-11-13: it enumerates at full speed with the pid.codes test ID `1209:0001`.
- **M2 diag** (0.4) ran on the keyboard on 2026-11-13: the matrix scan, the 160 MHz + high-speed switch and the clip-free
  flash loop all worked. Bank A was then restored to the vendor image.
- **M3** (`src/bin/m3`), a keyboard for daily use over USB and 2.4 GHz. **0.4–0.51** ran on the keyboard (0.51 in daily couch use with `radio gate on` and `power slow idle`); **0.53** shares `src/app/` with M4 and makes `radio gate on` and `power slow idle` the defaults (offline emulator verified).
- **M4** (`src/bin/rmk`), the same board support and `src/app/` features under [RMK](https://github.com/rmk-rs/rmk) 0.9 with Vial and **Bluetooth LE 5.0**. **0.1–0.14** ran on the keyboard (Vial edits, XIP, RMK storage, 2.4 GHz SmartRF + AFH, lighting/display/tilt/battery); **0.15–0.20** (2026-12-01, verified on silicon) add a clean-room RivieraWaves BLE 5.0 peripheral link layer (`src/ble_ll/`) feeding RMK's `_ble` (`trouble-host 0.8`) stack with HOGP keyboard/consumer/Caps Lock LED, Battery Service, 3 bonded slots (`Fn+1..3`), live USB/2.4G/BLE switching, and USB plug/unplug auto-switching ([below](#bluetooth-le--automatic-output-switching-m4-018020)).
- **RAM probe** (`src/bin/probe`): a USB console that the mask ROM's loader runs from SRAM (`tools/xloader.py run`), so
  nothing is written to flash. It is meant for the 2.4 GHz dongle, which has no verified way back once its flash holds
  code of ours ([docs/safety.md](../docs/safety.md)). **0.1 ran on the dongle on 2026-11-14 10:43** and enumerated at
  full speed; a replug brought the vendor firmware back. **0.2** (offline) adds `efuse` and the RF set-up with the
  synthesizer calibration; **0.3** the I/Q calibration, the SmartRF engine and a receiver (`radio rx`; ran on the
  dongle 2026-11-14 12:37); **0.4** time stamps and decoded fields in `radio rx`, and the engine's timer (received the keyboard's connect
  requests on 2026-11-14 13:17); **0.5** measures `mtime` against USB frames in `radio cal` (the dongle runs at about 96 MHz in
  the loader, not the assumed 24 MHz); **0.6** the SmartRF host role (`radio host`), checked in every build
  against a modelled keyboard (`tools/emu-vendor.py --srf-device`; the keyboard connected to it on 2026-11-14 13:47);
  **0.7** stays on each event's channel until 1 ms before the next event, where the keyboard sends its key reports
  between events, so they are answered at once instead of at the next event (100 ms later); ran on the dongle on
  2026-11-14 14:26 (all key reports answered between events).
  See [below](#ram-probe).

The board support is a library (`src/lib.rs`); each application is a binary on top of it.

| File | Contents |
|---|---|
| `link.x` | XIP-by-default linker script: the SRAM part (`.text`, `.sram.*`, `.data`, `.bss`, `.lowram`) linked for `0x3000`/`0x2000` and loaded via `0x1000`, followed immediately by `.xip` and `.xip.rodata` in flash (`0x13002000 + offset`, no padding gap) |
| `link/sram-common.x`, `link/<app>/sram-sections.x` | Shared and per-binary allowlists of mandatory root helpers and hot-loop/timing-critical code kept in SRAM |
| `link-ram.x` | The RAM probe: everything in SRAM from `0x20002980` (entered at `0x10002980`, where the loader's stage 1 jumps), at most up to `0x20011DB0`; no XIP part |
| `src/xip.rs` | The start-up that must not depend on XIP (`early_start`: safe pins, matrix, Esc check, check that the XIP window shows our image), `Cold` and `Hot` (futures polled from a function of their own in XIP or in SRAM, so a state machine is not inlined into its caller), the cache-miss benchmark (`probe_xip` in XIP vs `probe_sram` in SRAM) |
| `src/rt.rs` | Entry stub, `.bss`, stack watermark (`_start` fills the free stack with a pattern), trap handler (recovers from faults in `probe_read` only), critical section, clock bookkeeping, `embassy-time` driver on `mtime`, panic handler |
| `src/soc.rs` | Clock gates, pinmux, pads, GPIO, eFuse read, the safe pin states, the USB prelude, soft reset |
| `src/clock.rs` | Core voltage (PMU, eFuse trims, the regulator change in `wfi`), PLL and clock selectors for 160 MHz |
| `src/matrix.rs` | Matrix scan (columns drive, rows read) with the vendor's debounce |
| `src/keymap.rs` | The vendor's default layers 0 and 1 (Fn) as actions: key, consumer usage, Fn, vendor function |
| `src/flash.rs` | SPI NOR flash through the DWC_ssi controller ([docs/hardware.md](../docs/hardware.md#spi-flash-controller-dwc_ssi-2026-11-14)): reads through the cached XIP window, status/erase/program commands with the XIP set-up saved and restored, writes strictly limited to Bank A's last 40 KiB (`0x6E000`–`0x78000`: storage partition `0x70000`–`0x78000`, settings sector `0x6F000`, battery sector `0x6E000`; no Bank B write path), every write read back. The commands run from SRAM and block while the flash is busy |
| `src/console.rs` | Log ring buffer (3.75 KiB in `.lowram`), the console commands, the CDC-ACM console task; applications add commands through `console::App` |
| `src/usb.rs` | Wraps `embassy-usb-synopsys-otg` 0.4.0: DWC2 core reset and PHY set-up, endpoint numbers from GHWCFG1/2 (this core has IN-only endpoints 1–6 and OUT-only 7–12), OUT endpoints re-armed with EPENA, high-speed `bInterval` encoding, full speed unless the clock switch succeeded. Back-ports two upstream fixes made after 0.4.0: queued IN transfers are stopped properly on a bus reset (and when an endpoint is disabled or stalled), and control-transfer stages end on a bus reset. Logs bus events to the console |
| `src/app/` | Shared application layer for M3 and M4 (0.53 / M4 0.7): `link` (2.4 GHz SmartRF link, AFH, host battery, `radio gate on` default), `power` (`wfi` idle sleep + `power slow idle` default), `battery`, `backlight`, `dotmatrix`, `screen`, `alert`, `tilt`, and console helpers/selftests |
| `src/bin/m3/main.rs`, `keyboard.rs` | M3 (`0.53`): USB HID (boot + NKRO + consumer) and console wrapper over `ctrl87_fw::app` |
| `src/bin/rmk/main.rs` | M4 (`0.7`, RMK 0.9): the vendor keymap converted to RMK actions + `User(0..=26)` Vial custom keycodes, `Scanner` (`kscan`/GPIO), `radio_link` bridging `EXT_REPORT_CHANNEL` to `app::link`, RMK's USB transport + console + `app::poll_idle` |
| `src/bin/rmk/store.rs` | M4: the flash partition as a `NorFlash` for RMK's storage (yields between flash commands, waits while the tilt motor runs) |
| `src/bin/rmk/vial.json` | Vial keyboard definition (layout from [docs/layout.md](../docs/layout.md)); `build.rs` compresses it into the image |
| `src/bin/probe/main.rs` | The RAM probe: records the USB registers as the ROM left them, then a full-speed USB session with the console only; `efuse` and the `radio` commands (0.2, 0.3) |
| `src/radio.rs` | The radio in the vendor's SmartRF mode: clock, RF set-up, synthesizer and I/Q calibrations, packet engine, output power, channel, addresses, transmission and reception with the data-cache maintenance the DMA needs. Reconstructed from the dongle firmware access by access, with the keyboard's values (`Board`: early step, 200 µs receive window, +9 dBm with `0xB0700028`); `tools/compare-radio.py` checks the dongle's start in every probe build and the keyboard's two starts in every M3 build |
| `src/srf.rs` | The SmartRF device role (the keyboard's side of the link, fw 1.13): the pairing record from the vendor's KV store (read only), connect requests, connection events with hopping and retries, key reports at once between events, link loss and reconnect; polled, at most one exchange (about 0.3 ms) per call |
| `src/ble_ll/` | Clean-room RivieraWaves BLE 5.0 peripheral link layer (`hw.rs`, `ll.rs`, `hci.rs`): 4 KiB Exchange Memory in SRAM, hardware AES-128 & AES-CCM, chained `ADV_IND` + `SCAN_RSP`, `CS1` peripheral connection scheduling, LL control PDUs, and an H4 `HciBridge` exposed to `trouble-host` via `ExternalController<RivieraTransport, 4>` |

## Behaviour of M3

- **At start-up:**
  - the tilt-motor and LED enables are driven low;
  - the 23 matrix lines become GPIO inputs with pull-ups; the firmware checks that the 7 rows idle high;
  - the CPU switches to 160 MHz like the vendor (core voltage first). If the switch is refused (wrong chip ID in eFuse,
    or a clock already on the PLL), it stays at 24 MHz and USB runs at full speed;
  - (0.9) the key output: the radio if the vendor firmware's pairing record is there, else USB
    ([below](#24-ghz-through-the-vendor-dongle-m3-08-09)); the radio's start (two calibrations) runs before USB connects;
  - (0.10) at the polling loop's first pass: the battery ADC's set-up and calibration, pins 2 and 25 as GPIO inputs,
    and the battery history's first entry ([below](#battery-voltage-and-its-history-m3-010)).

  The results are the first console lines. If Esc is held right after the matrix set-up (0.5 on), before the clock
  switch and the radio, the firmware reboots into the ROM USB loader instead, like QMK's "bootmagic lite": a way to
  flash that does not need the console (tested with M4, 2026-11-14). A replug restarts the chip when it runs from USB
  power only (see Battery below).
- **Scan:** (0.18) the vendor's `kscan` block scans the matrix by default: M3 asks for it at start-up, and the polling
  loop's first scans switch to it once a GPIO scan finds no key closed ([below](#hardware-key-scan-kscan-m3-012)).
  The console's `scan gpio` goes back to the GPIO scan until the next reset. The GPIO scan (before 0.18 the only one
  after a reset): every millisecond, each column in turn is driven low for 15 µs and the rows are read. Since 0.11
  (and in M4 builds from then on: `src/matrix.rs` is shared), while no key is down all 16 columns are first driven low
  together for 15 µs and the rows read once; if no row follows, no key is closed and the per-column pass is skipped
  (see the idle sleep below). In both modes a press counts as soon as it is seen; a release after 7 ms without contact
  (the vendor's `0x38` ticks, see
  [docs/layout.md](../docs/layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13)).
- **Keymap:** the vendor's default layers 0 and 1. Holding Fn selects layer 1; each key keeps the action it got when pressed.
  Fn+F1–F12 send consumer usages (brightness, home, mail, calculator, media player, previous/play/next, mute, volume);
  Fn+`, . /` send PrtSc, ScrLk and Pause. Fn+4 and Fn+5 switch the key output to the radio or USB (0.9). Fn+B shows
  the battery gauge (0.21, [below](#the-display-by-itself-m3-021-023); ours: the vendor's Fn+B is a plain B, and
  RMK keeps that). Fn+Backspace, Fn+\, Fn+Enter, Fn+arrows and the logo's keys are fw 1.13's lighting keys (0.27,
  [below](#the-lighting-m3-025-027)). The other vendor functions (BLE, the display's modes and the like) do nothing.
- **USB (`1209:0001`, "CTRL87 M3 (test)"):**

  | Interface | Endpoint | Contents |
  |---|---|---|
  | 0 | EP 1 IN, 8 bytes | Boot keyboard (6 keys). Used when the host selects the boot protocol (a BIOS) or with `nkro off` |
  | 1 | EP 2 IN, 32 bytes | Report ID 1: NKRO keyboard (modifier byte + bitmap of usages `0x00`–`0xDF`); report ID 2: one consumer usage |
  | 2, 3 | EP 3 IN, EP 4 IN, EP 7 OUT | CDC-ACM console |

  Keys go to exactly one of the two keyboard reports; the other stays empty. A bus reset returns interface 0 to the report
  protocol. The interrupt endpoints have bInterval 1: the host polls every 125 µs at high speed and every 1 ms at full speed
  (the matrix is scanned every 1 ms in GPIO mode). Since 0.13 the report tasks rebuild a report only when the key state,
  the key output, `hid`, `nkro` or the protocol changed; before, they walked every key on every pass of the polling
  loop, which with USB as the key output cost about 2500 cycles per pass (19 450 instead of 28 100 passes/s, measured
  2026-11-15 on 0.10).
- **Full-speed hosts:** the descriptors are built before the speed is known. If high speed was offered but the host
  enumerates at full speed (a full-speed hub, dock or KVM), the firmware disconnects and reconnects with full-speed
  descriptors. That lasts until the next reset. Up to 0.23 this panicked (the full-speed session was built twice on
  one driver state), seen on 2026-11-17 when the PC restarted (its firmware or MokManager, inference); fixed in 0.24
  with an emulator check (`build-firmware.sh`, "full speed"; not yet run on the fix), not yet tried on silicon.
- **Remote wake-up:** the configuration descriptor offers it. If the host enabled it and suspends the bus, a key press wakes
  the host (tested from S3 on Linux, 2026-11-13; the root hub's `power/wakeup` must be `enabled` too). The key reports
  written during the suspend are dropped at the host's bus reset.
- **Battery:** the firmware does not control charging. Since 0.10 it measures the battery voltage like fw 1.13 and keeps
  a history in RAM ([below](#battery-voltage-and-its-history-m3-010)). Up to the idle sleep (0.9, 2026-11-15) it busy-polled at
  160 MHz; now, with the radio as the key output and no USB host active (cable out), the polling loop sleeps in `wfi`
  between its passes ([idle sleep](#24-ghz-through-the-vendor-dongle-m3-08-09)), but the CPU clock stays at 160 MHz and
  the radio on, so it still drains the battery faster than the vendor firmware (its current is not measured). Whether
  the chip stays powered from the battery with the cable unplugged depends on the power switch (a replug restarted it
  once), and whether the charger needs the SoC to charge is not known.
- **Console:** output waits until DTR has been up for 100 ms, so the host tty's echo during opening does not come back as
  input. The key event log is off by default, because anyone who can open the console could read what is typed. USB bus
  events (bus reset with speed, suspend, resume, remote wake-up, stopped transfers) are always logged, with the time since
  start in milliseconds.

### Shortcut keys (M3 0.28)

All on the Fn layer (Fn held) unless noted; the lighting keys are fw 1.13's.

| Keys | What it does | Since |
|---|---|---|
| Esc held while plugging in | Start the ROM loader instead of the firmware (for flashing); M4 0.53 on, when the start is a wake from deep sleep: Esc held 1.5 s | 0.5 |
| Fn+F1–F12 | Consumer keys: brightness, home, mail, calculator, media player, previous/play/next, mute, volume | 0.4 |
| Fn+` / Fn+. / Fn+/ | PrtSc / ScrLk / Pause | 0.4 |
| Fn+4 / Fn+5 | Key output over the 2.4 GHz dongle / over USB (RAM only) | 0.9 |
| Fn+B | Battery gauge on the display for 3 s | 0.21 |
| Fn+Backspace | Key lighting on/off; held 2 s: dismiss the crash alert (red pixel) | 0.27 (0.17) |
| Fn+\ | Next key mode: 1–20, custom (painted colours), 0 (dark); number and name on the display | 0.27, 0.28 |
| Fn+Enter | Next key colour: 8 colours, then the rainbow | 0.27 |
| Fn+Up / Fn+Down | Key brightness up / down (levels 1–5) | 0.25 |
| Fn+Right / Fn+Left | Key effect faster / slower (speed 0–4) | 0.27 |
| Fn+RShift | The five lights next to Esc on/off | 0.27 |
| Fn+; | Next mode for the lights next to Esc: 1–4, 5 = Esc's colour, 0 (dark); shown on the display | 0.27, 0.28 |
| Fn+' | Next colour for the lights next to Esc | 0.27 |
| Fn+= / Fn+- | Brightness of the lights next to Esc up / down | 0.27 |
| Fn+] / Fn+[ | Lights next to Esc faster / slower | 0.27 |
| Fn+PgDn | Display on/off | 0.35 |
| Display button (below the display's lower left corner) | Next display slot: `1..=N` from the Bank B Asset Partition, `0` dark | 0.35 |
| Fn+display button | Key Labels on the display on/off | 0.35 |
| Fn+PgUp | Next display colour (monochrome Display Slots and Key Labels) | 0.35 |
| Fn+Ins / Fn+Del | Display brightness up / down (levels 0–4) | 0.35 |
| Fn+Home / Fn+End | Display faster / slower (speed 0–4) | 0.35 |

A brightness or speed step that reaches its limit blinks the lights next to Esc white three times. Caps Lock lights
them white. Changes are saved in flash 5 s after the last one. Console-only settings (custom colours, `backlight
paint`) are in [Console commands](#console-commands).

### 2.4 GHz through the vendor dongle (M3 0.8, 0.9)

0.7 ran on the keyboard (2026-11-14 15:29) and connected to the real dongle, but lost sync about every 8 s. 0.8 fixed
both causes; on the keyboard (2026-11-15 05:57–06:03) it held the link with 0 failed events, but the first transmission
of an event was never answered. 0.9 makes the event delay a console setting (`radio delay`, default 850 µs instead of
150 µs), counts why transmissions go unanswered, starts the radio as the key output at start-up, switches the output
with Fn+4 / Fn+5 and sends media keys over the radio; it is checked in the emulator only, not yet on the keyboard. The
protocol is in [docs/hardware.md](../docs/hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14).

- **One key output at a time (0.9):** the radio or USB, never both, so the dongle and the cable can be on the same PC
  without doubled keys.
  - *At start-up* the radio when a valid pairing record is there (as fw 1.13 in 2.4 GHz mode), else USB. Nothing is
    stored: the firmware never writes the flash, and the vendor's own stored mode (`Switch_Mode`, read only) is USB
    and could only be changed by the vendor firmware, so it is not used.
  - *Fn+4* (vendor function `0x37`) or `radio on` switches to the radio, *Fn+5* (`0x38`) or `radio off` to USB, until
    the next reset; asking for the current output does nothing (as fw 1.13). Unlike fw 1.13, nothing restarts, and USB
    stays enumerated for the console in both.
  - *To the radio:* the radio starts (below) and from then on key reports go only there; the USB HID reports become
    empty (as with `hid off`), so held keys are released on USB first.
  - *To USB:* at once key reports go only to USB. The radio queues the releases (boot report and consumer usage),
    sends them and then the vendor's disconnect request (`10 02 00 00 00`, answered with `10 03 00 00 00`), and goes off
    (`radio: closed, disconnect answered; radio off`). Without an answer within 300 ms, or without a connection, it
    goes off anyway. Fn+4 during that time restarts the radio.
  - `radio` and `info` show the output and what set it (`output: radio (since start-up)`); every switch is logged.
- **The radio's start** reads the pairing record `/srf/pair_info` from the vendor firmware's KV store
  (`0xEE000`–`0xF0000`, only read). Without a valid record (magic, 20 bytes, correct XOR) the output stays USB with a
  message: pairing is not implemented, so the keyboard must have been paired with the dongle under the vendor firmware.
  Then the keyboard's radio start as fw 1.13 runs it (the early step once, the PHY start at 2 and at 4 Mbit/s on
  channel 24, +9 dBm; about two calibrations' time, during which the polling loop stops) and connect requests on
  channel 4 for 20 s. After that window, a key press starts a new one.
- **Connected:** a connection event about every 100 ms on the hopped channel (a 1-byte keep-alive when nothing is
  queued). As in fw 1.13, after an answered event the next one is due at the start of the answered transmission plus
  100 000 µs, plus the event delay (default 850 µs, `radio delay`) so that the dongle has hopped and listens on the
  new channel; the dongle re-anchors on our event packets, so the two sides follow each other. Since 0.39, after a
  failed event the next one is due at the failed one's due time plus 100 000 µs (fw 1.13 and M3 up to 0.38 took its
  last try, about 6 ms later; the dongle heard nothing and kept its own timing, so each failed event put us behind it,
  and dongle 1.05 was found 3 hops ahead, analysis-log.md 2026-11-23). Since 0.45, nothing is sent between events after
  a failed event (`failed != 0`) so a late between-events packet whose answer is lost on the downlink cannot push the
  dongle's hop ~98 ms late into a hop desync (and an empty keep-alive does not burn 92 ms of active retries on an
  interfered channel); when the next event uses the same RF channel (`44 → 44`), a failed event anchors on its last try
  plus 100 000 + `event_delay` so the dongle has hopped even if it heard the last try; and each consecutive failed event
  adds 3 tries to the next event (21, 24, 27, …) so it reaches past a downlink-loss-shifted hop plus dongle 1.05's
  aborted flag. Reports between events (only after an answered event) stop 1 ms before the
  dongle's expected hop (the next event less the event delay). A packet stays in flight, unchanged and under the same
  PID, until it is answered; only then does
  the PID advance and the next packet carry new content (the dongle drops new content under an old PID). After each
  connect the first packet is a keep-alive. The boot report of the held keys (modifiers and up to six keys, whatever
  `nkro` says; `12 0B` + 8 bytes) and, since 0.9, the consumer usage of the held media key (`12 0E` + the usage,
  little-endian, 0 when released; the dongle sends it as its consumer report ID 4) are queued on every change and sent
  at once, between events, on the last event's channel, where the dongle listens; up to 8 reports wait, and when full
  the newest of the same kind is replaced by the latest state. 16 failed events in a row lose the link; the keyboard
  then connects again.
- **The battery for the host (0.24):** the dongle passes the host's output reports on its interface 1 to the keyboard
  in its answers (`12 02 AA …`) and the keyboard's `12 AA …` packets back to that interface. M3 answers the vendor
  web driver's battery query as fw 1.13 does
  ([docs/hardware.md](../docs/hardware.md#battery-status-to-the-host-vendor-command-aa-30-static-2026-11-17)): `AA 10`
  starts a session, `AA 11` ends it, `AA 30` within one gives byte 8 = the charge (%) as the gauge shows it and byte
  9 = the charger state (0 on battery, 1 charging, 2 full); byte 7 = `0x55` when done, 15 when refused (outside a
  session, an unknown command, or no reading yet). The reply repeats the request's bytes 2–6 and goes out like a
  report (`12 AA` + 10 bytes). `radio` shows the requests answered and the last reply. The Linux driver
  [kernel/hid-rdmctmzt.c](../kernel/README.md) asks once a minute; `tools/vendor-battery.py` asks once.
- **Not over the radio:** more than six keys (the boot report then reports `ErrorRollOver`; fw 1.13 sends the rest as
  an NKRO bitmap, type `0C`), system control, the host's LED state (an answer's data is only recorded), and the
  vendor's deeper power saving (a lower clock, its sleep timer, stopping the link after an idle time): only the idle
  sleep below, with the CPU at 160 MHz and the radio on.
- **While the radio is the output** the USB HID reports stay empty and a key press does not wake a suspended USB host;
  the USB console and `loader` stay. Plugging or unplugging the cable changes nothing (neither does it in fw 1.13).
- **Idle sleep (`power`, 0.9, 2026-11-15, `src/bin/m3/power.rs`):** at the end of each pass the polling loop may sleep
  in `wfi` until the next matrix scan (at most 1 ms ahead) or the radio's next deadline, whichever comes first
  (`srf::Device::next_deadline`: 300 µs before the next connect request; 300 µs before the between-events window
  closes, i.e. 1.3 ms before the next event, where tuning ahead sets the synthesizer; after that 300 µs before the event
  itself, so tuning ahead and the event's first packet stay on time; never during an event, with a packet in flight,
  with reports queued or while closing). The radio's µs deadline is converted to
  `mtime` with the rate measured over the first 10 ms after each radio start (until then the radio keeps the loop
  awake). The machine timer ends the sleep: `mtimecmp` set, its CLIC enable (interrupt 7) and `mie.MTIE` set,
  `mstatus.MIE` left at 0 (no interrupt handler), `wfi`, then both enables cleared and `mtimecmp` at its maximum
  (`rt::sleep_until`). An early or spurious wake-up only costs a pass. This is the light sleep of fw 1.13: its idle
  hook (`0x1301A704`, registered at `0x1301AC24`) executes `wfi` with interrupts on while a list at `gp+484` sums to
  non-zero (probably wake locks, inference), and its 1 kHz OS tick (interrupt 7) ends it; otherwise it takes a deeper
  path (`0x1301A750`, not followed; `0x1301A9B8`, called from the context-save code at `0x1302A562`, writes a resume
  address `0x10002180` to the PMU before its `wfi` at `0x1301AA08`), which we do not use (static, 2026-11-15).
  - `auto` (default after a reset): sleep when no USB host is active, whichever output is selected (since M3 0.55 /
    M4 0.10; before, only with the radio as the key output) (no bus reset
    since start-up, or the bus suspended, which is what pulling the cable looks like: `usb: suspend`, confirmed
    2026-11-15; enumerating or configured
    and not suspended = active), and only from 3 s after start-up, so with the cable in the host has reset the bus
    first. With USB active the loop keeps busy-polling, as USB needs.
  - `power off`: never sleep; `power auto`: back to the default (RAM only, not stored).
  - `power test N` (1–3600 s): sleep for N seconds even with USB active or as the key output, then back to the mode
    (`power: test over, back to auto` in the log). Meant for a first test with the cable in: the console and USB keep
    working, at most 1 ms slower per step.
  - `power` (also in `info`) shows the mode, whether the last pass slept or why not, the sleeps, the share of `mtime`
    spent in `wfi` since start-up and since the last status, early wake-ups and the latest wake-up after its time,
    the passes that stayed awake by reason (`off`, `start-up wait`, `USB host active`, `radio
    busy`, `next wake-up too close`), the USB host state, the measured radio timer rate (nominal 160 000 `mtime` ticks
    per ms) and the CLIC interrupts enabled (each would end a sleep early).
  - **On the keyboard (2026-11-15 10:52–10:57):** the machine timer ends the `wfi` with `mstatus.MIE` = 0 (9950 sleeps
    in `power test 10`, no early wake-up, none later than its time by 1 µs or more). The loop spends about 65 % of
    the time in `wfi`, with USB active (the test) and with the cable out alike; most of the rest is the matrix scan's
    settle busy-wait (16 columns × 15 µs per 1 ms scan). The radio link was unaffected (0 failed events in 1501 with
    the cable out, latency mean 125 µs, max 746 µs).
  - **Quick scan (0.11, built offline, not flashed; 2026-11-15):** while no key is down, the scan drives all 16
    columns low at once for one settle time (`matrix::rows_closed`); a closed key pulls its row low through its diode
    whatever the other keys do, so all rows high means the per-column pass would find nothing, and it is skipped
    along with the debounce (nothing to release). An idle scan then busy-waits 15 µs instead of 240 µs, and the
    idle sleep gets the difference. While a key is down the scan is the per-column pass alone, as before (same
    settle, same debounce, same timing). `scan` counts the quick scans. Emulator (`build-firmware.sh m3`, radio
    run): the awake part of a 1 ms pass went from 6215 to 3493 instructions (74.7 % → 85.8 % of the pass in `wfi`),
    49.2 M instead of 43.3 M of the run's 100 M instructions slept. Expected on the keyboard with the cable out:
    about 85–88 % in `wfi` instead of 65 % (inference: 225 µs of the 350 µs awake per ms are gone).
  - **Slow sleeps (0.44, 2026-11-25; default `idle` since M3 0.53 / M4 0.7), `power slow off|xtal|pll|volt|idle`** (RAM only, `idle` after a reset since 0.53 / M4 0.7): a sleep of
    2 ms or more with no active USB host runs on the 24 MHz crystal (`clock::slow_sleep`): `xtal` the CPU only, `pll`
    also the PLL off (bit 27, relocked after the `wfi`), `volt` also core voltage level 6 (`+0x20` and regulator mode
    `0x2052`, back to level 8 and `0x3043` before the PLL), `idle` (0.45) lowers the voltage only after 30 s without a
    key event (and `pll` before that). In 0.45, `volt` wakes 400 µs (`clock::VOLT_MARGIN_US`) early so the voltage
    change and PLL relock finish before the deadline, then sleeps the rest at 160 MHz. The flash clock (ID 6) and ID 7 stay on the PLL, so nothing
    may read XIP meanwhile (`slow_sleep` is a `check-xip.py` root). The CLINT's `mtime` counts the CPU clock, so the
    wake-up time is scaled by 24/160 and `rt::mtime` adds the ticks it missed afterwards (`rt::mtime_adjust`).
    `power` shows `slow:` with the sleeps, CLINT ticks against `mcycle`, the time by `mtime` and by the radio timer,
    and the longest PLL relock and voltage change. **On the keyboard** (cable out about 2 min each, typing, then idle):
    CLINT ticks = `mcycle` (831 306 156 / 831 289 188 in `xtal`: `mtime` counts the CPU clock, confirmed); `mtime`
    and the radio timer agreed within 0.03 % in every mode (`pll`: 52 237 / 52 247 ms); PLL relock at most 166 cycles
    at 24 MHz (6.9 µs); voltage changes up to 8413 cycles (350 µs), and with `volt` the latest wake-up came 159 µs
    late (10–17 µs otherwise) and 3.1 % of events failed (`xtal` 2.4 %, `pll` 1.6 %); no link losses, typing normal
    in all three. What each mode saves is not measured yet (a USB power meter is coming). With a USB host active
    nothing is slowed, so a measurement needs the meter on a USB charger, not on the PC.
  - **PHY clock gating (0.45; default `on` since M3 0.53 / M4 0.7), `radio gate [on|off]`** (RAM only, `on` after a reset since 0.53 / M4 0.7): gates the radio PHY clock
    between transfers (`0xB0600104` = 0, `0xB06000C0` = saved & `0x521FFFFF`, as fw 1.13 `0x3000B8B4`), ungating before
    each TX, RX, and channel change. The SmartRF engine and its timer keep running.
- **Console:** `radio` and `info` show the state, the channel, the queue, the pairing record's addresses and counters
  (connect requests, connects, events answered/failed/skipped, reports at events and between events, retries, link
  losses, latency from queueing to the answer, the last host data), the events answered/failed per channel, and the
  results of the data packets' transmissions, all and an event's first only (`tries (all/first of an event): ok 0/0
  tx-timeout 0/0 rx-timeout 0/0 rx-engine-timeout 0/0 crc 0/0 invalid 0/0 pipe 0/0 type 0/0 pid 0/0 ok-previous-pid
  0/0; pid received minus sent: +1 0/0 +2 0/0 +3 0/0; last invalid status 0x0`). `ok` = answered with the PID sent;
  `ok-previous-pid` = answered with the PID before it, also accepted (the dongle's answer to a packet new to it;
  docs/hardware.md, "The PID rule"); `rx-timeout` = the 200 µs receive window ended with
  nothing received (status bit 18); `rx-engine-timeout`/`tx-timeout` = the engine did not finish within our bound;
  `crc` = received with status bit 1 (CRC bad); `invalid` = received without status bits 2, 4 or 6 for another reason
  (the last such status is shown); `pipe` = valid but not on pipe 0; `type` = empty or not type `0x12`; `pid` = type
  `0x12` with any other PID, counted by the difference. Connects, link losses and the end of a connect window
  are logged.
- **`radio log`** lists the last 64 events, oldest first, on the engine's µs timer:
  `E   1234567 us ch 16 pid 1 tries  1 late    30 anchor +0 latch +5 answer +80 first: ok`. Kind `E` = answered,
  `F` = failed, `B` = an event's packet answered between events (after a failed event; re-anchors), `S` = skipped (the
  loop was elsewhere). The time is when the event was due; `tries` = transmissions of the packet; `late` = µs from due
  to the first transmission (the polling loop's jitter, 26–50 µs on the keyboard); `anchor` = µs from the first
  transmission to the one the next event is timed from (0 when the first try was answered); `latch` =
  `0xA0200094` after the exchange minus the anchor (+4/+5 µs on the keyboard: it latches the transmit start; saturated
  at ±127); `answer` = the answer's `0xA02000A4` minus the anchor; `first` = what became of the event's first
  transmission, as in `radio` (`ok-previous-pid`, `rx-timeout`, `crc`, `pid(got 2)`, …; for `B` the failed event's).
  Healthy: all `E`; on the keyboard (2026-11-15) about 60 % `tries 1, first: ok-previous-pid`, the rest `tries 2,
  first: rx-timeout`, mostly on channel 16 and independent of `radio delay` (400–2000 µs).
- **`radio delay [US]`** shows or sets the event delay, 0–20 000 µs (default 850; not stored, so a reset restores the
  default). It applies from the next anchor on. The between-events window closes 1 ms before the dongle's expected hop
  (the next event less the delay), so a larger delay only shortens it.
- **The lead (0.40) and `radio lead [off|US]`:** dongle 1.05 drops the first packet it hears after each of its events
  without an answer (its aborted-reception flag, [docs/hardware.md](../docs/hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14),
  "Dongle 1.05's host, connected"), so up to 0.39 an event's first try was never answered and the retry, about
  311 µs later after the 200 µs receive window, carried every event (fw 1.13 loses its first packet the same way and
  retries after about 258 µs). Since 0.40 an event's packet goes out once with no receive window (the lead), and the
  first try follows `US` µs after that transmission's end (default 0 since 0.42, 30 before; 0–200; `off` = no lead;
  not stored). The lead
  is the packet in flight itself, same content and PID, so a dongle that does take it (`0x0102`, or 1.05 if
  something else took its flag) has the packet and answers the try as a duplicate, or the try is retried; nothing
  is lost or doubled. The disconnect request gets no lead. `radio lead` shows the setting and the leads sent, `radio`
  counts them (`leads`). With the lead on, `late` in `radio log` includes the lead (its transmission and the gap).
  **On the keyboard (2026-11-23, dongle 1.05):** first tries answered 0 % without the lead, about 60 % with it at
  any gap from 0 to 200 µs; from an event's due time to its answered try 532 µs without, 237 µs with 30 µs, 210 µs
  with 0 µs. In the other ~40 % of events the try after the lead is lost as well and the retry is answered
  (docs/analysis-log.md 2026-11-23 17:50–18:35).
  A second lead (0.41, `radio leads`, removed in 0.42) got the try answered in about 94 % of events, but added about
  100 µs to each, so the time to the answered try stayed the same (docs/analysis-log.md 2026-11-23 19:10–19:27).
- **`radio timer`** (radio on) measures the engine's µs timer and `mtime` against the USB (micro)frame counter over
  about 1 s and prints both errors in ppm, plus the engine against `mtime`.
- **Emulator test** (every `tools/build-firmware.sh m3` with the keyboard's flash dump and the venv): M3 in bank A of a
  copy of the dump runs in `tools/emu-vendor.py --srf-host --srf-host-fw 105` (dongle 1.05's link layer, since 0.40).
  It starts the radio at start-up (the dump has the pairing record), and `SRF_SELFTEST` poked to 1 adds test reports
  (every third one a consumer press or release). It must connect, have at least 8 events and 4 test reports answered
  between events, lose the link while the modelled dongle is deaf and connect again, get at least 2 consumer reports
  (`0E`) accepted, and, poked to 3, switch back to USB with the disconnect request answered; the lead must take the
  packet the modelled dongle drops after its events (the next answered packet on average less than 150 µs after it).
  Its two SmartRF starts must equal the vendor's write for write
  (`tools/compare-radio.py keyboard`). USB is never configured there, so the idle sleep is on from the self-test's start
  (it skips the start-up wait); `emu-vendor.py` models M3's `wfi` (interrupts off, only the machine timer enabled) by
  letting time jump to `mtimecmp`, so the radio's deadlines are tested with real sleeps (the `wfi` count and the
  instructions slept are in `emu-m3-srf.txt`). The smoke test (`tools/emu-firmware.py`, erased flash, so no pairing
  record) starts on USB. See [tools/README.md](../tools/README.md#m3s-24-ghz-link-in-the-emulator).
- **Assumptions to check on the keyboard:** that the dongle hears our answers' timing (we start the reception right after
  our packet, in software), that the events' jitter from the polling loop (a report or keep-alive goes out on the first
  pass after the event's time) stays within what the dongle accepts, and the data cache: images the bootloader starts
  probably run with it on, so `src/radio.rs` cleans and invalidates the DMA buffers' lines (untested on silicon).

### Battery voltage and its history (M3 0.10)

For measuring what the idle sleep saves: the battery voltage with the cable out, over hours, recorded by the firmware
itself (no console without the cable). `src/battery.rs` (library) and `src/bin/m3/battery.rs`.

- **The reading is fw 1.13's** ([docs/hardware.md](../docs/hardware.md#battery-voltage-adc-fw-113-static-2026-11-15)):
  SAR ADC at `0xB0300000` with its FIFO at `0xA8000000`, clock ID `0x19` (crystal ÷2), the vendor's analog set-up at
  `0xB5000038`–`0x44`, Vref = 1800 mV + the eFuse trim (bytes `0x1D`/`0x1E`; −4 on our keyboard, so 1796 mV), the
  vendor's self-calibration (two runs of 10 conversions on input 6, gain and offset to `+0x0C`), then per reading three
  conversions of input 8 with the first dropped: mV = (code 2 + code 3) · Vref >> 11. Only registers the vendor writes
  for this are written; every wait ends after 2 ms at most (`Error::Timeout`). The set-up runs at the first reading and
  the ADC stays on, as in fw 1.13 while it is awake. Deviation: a calibration whose two means are not in order is not
  written (`Order`), and the switches go back to 0 also after a failed run.
- **Charger pins**, set up at the first reading exactly as fw 1.13's main init does (`gpio_mode(2, 2)`: GPIO input
  without pull; `gpio_mode(25, 3)`: GPIO input with pull-up; not its pad bit 15 or the wake-up interrupt on pin 2).
  Pin 2 high = USB/charger power, pin 25 low = charge full (fw 1.13's use; the meanings are inferences).
- **`battery`**: one reading now (mV, the vendor's percentage for it, the three FIFO words, the time it took), the
  reference and trim, the calibration (gain/2048, offset, the two means and the expected 3931/164), the set-up time,
  the two pins, and the history's state (entries, next entry, deferrals for the radio, last and slowest reading,
  failed readings). The percentage is the vendor's table (`ctrl87_fw::battery::percent`, its bands and slopes as
  decoded), applied here to one reading; fw 1.13 applies it to a trimmed mean of 10 or 15.
- **History** (RAM only, cleared by any reset): one entry every 60 s, the first at the first pass of the polling loop,
  each the mean of 4 readings, with the time since start-up, the power mode (`off`, `auto`, `test`), the share of the
  time since the entry before spent in `wfi`, the USB state (`none` = no bus reset, `active`, `suspended`), the key
  output (`radio`/`usb`), pins 2/25 and how many of the 4 readings worked. 1024 entries (12 bytes each, in `.bss`) =
  about 17 hours; older ones are overwritten. `battery history` prints one line per entry, oldest first, ending with
  `battery history: end`:
  `   42   2520 s  3874 mV  wfi  64.8 %  auto  usb suspended  out radio  pins 01  ok 4`.
  `battery history clear` empties it. The first entry and a change between working and failing readings are also
  logged.
- **The radio comes first:** an entry is only taken when the radio is off or its next deadline
  (`srf::Device::next_deadline`) is at least 5 ms away; otherwise the next pass tries again (counted as deferrals).
  `battery` waits up to 1 s for the same, then reads anyway.
- **Cost:** in the emulator one reading is about 400 instructions (16 µs at its 24 MHz `mtime`; on the keyboard about
  2.5 µs of CPU at 160 MHz) plus the conversion time, which only the keyboard can show: three conversions with slot time
  400 at a 12 MHz ADC clock should take roughly 100–150 µs (inference). An entry is four readings, once a minute. The
  set-up with the calibration is about 2500 emulated instructions plus 20 short conversions. `battery` prints the
  measured times.
- **Emulator check** (every `tools/build-firmware.sh m3` with the venv): `tools/emu-firmware.py` models the SAR ADC
  and the FIFO (battery code 2230, calibration codes 3900/200, the first conversion of each run 0x800, the input
  number in bits 15:12, correction (raw + offset) · gain / 2048 when `+0x0C` bit 28 is set). The first history entry
  must log `3919 mV (4 of 4 readings)` with gain 2085, offset −39. In the radio test (`emu-vendor.py`, SAR not
  modelled) the readings fail with `Stuck` and the radio checks must still pass; that run also shows the keyboard's
  eFuse trim (−4, Vref 1796 mV).
- **On the keyboard (2026-11-15 11:32–11:42):** the readings work (0 failed, 130 µs each, set-up 196 µs, Vref 1796 mV,
  calibration means 4020/109, gain 1973, offset 59) and the radio is unaffected (5317 events, 0 failed). **`battery`
  is the cell voltage only with the cable out** (pin 2 = 0): on battery 4124 mV (full); with USB in, input 8 reads a
  power-path node, about 4.65 V when full and 4.45 V while charging
  ([docs/hardware.md](../docs/hardware.md#on-silicon-m3-010-2026-11-15-1132-cable-in)). For drain measurements use only
  history entries with `usb suspended`/`none` and pins `0x`. The scale is not yet checked against a meter.

### Hardware key scan, `kscan` (M3 0.12)

Built in 0.12, on silicon since 2026-11-16 06:06 (M3 0.14, `scan hw`: every key right, 98.6–99.0 % in `wfi` on
battery while typing; [docs/analysis-log.md](../docs/analysis-log.md)); **M3's scan mode after every reset since
0.18**. The goal is the idle sleep without the millisecond scan: the vendor's key-scan block scans by itself and wakes
the CPU with interrupt 45 when a key changes
([docs/hardware.md](../docs/hardware.md#the-kscan-controller-fw-113-static-2026-11-15)). `src/kscan.rs` (the block),
`src/matrix.rs` (the modes and the shared debounce), `src/rt.rs` (`sleep_until` with a second interrupt).

- **Modes:** M3 asks for `scan hw` (the vendor's pad pulls) at start-up, after the Esc check, which always scans by
  GPIO; RMK scans by GPIO after a reset. `scan hw [vendor|up|none] [S]` switches to the block, with
  `S` (1–3600) only for S seconds, then back to GPIO by itself (the way back for a test if the block's keys do not
  work and no other keyboard is at hand); `scan gpio` goes back at once. RAM only. The switch to the block waits until
  no key is down (its events are toggles from all keys open; and the Enter of the command is still held when it runs),
  and from GPIO mode until a quick scan finds no key closed (at start-up nothing is debounced yet, so a key held then
  delays the switch until it is let go); the way back releases every key down first (a key stuck under the block
  cannot hold it up; GPIO presses what is really held again). Both are logged (`scan: hw, …`, `scan: gpio`). The
  same commands work under M4 (RMK), which polls the block every millisecond.
- **Set-up** as fw 1.13 (`0x13032176`): the 23 pad registers are saved; pull bits as fw 1.13 leaves them (`vendor`:
  none, pad 16 pull mode 4; or all `up`/`none` for experiments); pad bit 15 cleared and the block's pin functions;
  clock ID `0x17` from the crystal ÷3 = 8 MHz; the block's registers with fw 1.13's values in its order (a scan every
  20 µs, 4 DMA buffers of 32 bytes in our SRAM, the filter time 80 000 ticks), `+0x103C` = the bus clock in MHz.
  `scan gpio` disables the block, gates its clock off, restores the 23 pad registers and sets the GPIO scan up again.
- **Events** are read from the polling loop, without an interrupt handler: the DMA status `+0x1010` (full buffers, and
  a partly filled one with its position in `+0x1014`; the read position per buffer is ours), one byte per event = row
  << 5 | kscan column, mapped with the vendor's column table (kscan columns 8–15 → key-index columns 15, 14, 13, 12, 8,
  9, 10, 11). Each event toggles the key's raw level (fw 1.13's reading). After a batch, `+0x18` bit 16 asks for the
  row words (`+0x1C` bit 16, `+0x3C` + 4 · row), which set every key's level again. The debounce is the GPIO scan's
  (press at once, release 7 ms after the key opened), now in µs instead of scans.
- **Bounces (0.38):** M3 0.37 could release a held key 7 ms after its press when a bounce's last edge was missed
  (Ctrl+Shift+V arrived as Ctrl+V; [docs/analysis-log.md](../docs/analysis-log.md) 2026-11-22). Now: (1) fw 1.13's
  lock-out: an event within 10 ms of the key's last change is dropped (`scan` counts them), so a bounce's later edges
  never flip the key; (2) row words read in a pass that also had events do not end the request, so the levels after
  the last event are always read; (3) a release that falls due is reported only once row words read after that time
  still show the key open (asked for then), so a release can come up to one row-word period (10 ms) later than 7 ms.
  `tools/build-firmware.sh` checks a held key whose bounce ends without an event byte (`emu-vendor.py --kscan` `!`
  changes, `--kscan-rows-period`).
- **Idle sleep:** with the block scanning, M3 polls it on every pass, and `power.rs` sleeps until the radio's deadline,
  a release that falls due (not one waiting for row words: they wake it with interrupt 45), or 100 ms, with interrupt
  45 enabled in the CLIC next to the machine timer (its pending bit cleared and the block's status checked before
  each `wfi`). `power` counts the sleeps that interrupt 45 ended.
- **`scan`** shows the mode, the GPIO counters, and for the block: events, bad bytes, events dropped by the lock-out,
  DMA reports (full, partial), row-word reports, keys the row words corrected, other status bits, the last row words.
- **`+0x38` measured (M3 0.18's `scan latency`, a test removed again in 0.19;
  [docs/analysis-log.md](../docs/analysis-log.md)):** fw 1.13 calls it its "filter time" (10 ms; the same 10 ms is its
  software lock-out per key). On silicon it is the period of the row-word report while `+0x18` bit 16 is on (1, 2, 5,
  10 and 100 ms measured at 8 000 … 800 000 ticks); event bytes were reported within one pass of the polling loop of
  landing in their buffer at every value. So it does not delay key events.
- **Emulator check** (`tools/build-firmware.sh m3`): `tools/emu-vendor.py --kscan` models the block (DMA buffers, status,
  row words, interrupt 45, a partial buffer reported 100 µs after its last event; validated against fw 1.13's own driver,
  which gets its key states from it). Since 0.18 M3 must switch to the block at start-up by itself (`SCAN_SELFTEST` = 1
  only turns the key log on); three scripted keys (kscan columns 2, 11 and 8, one with a 1 ms bounce) must come out as
  three presses and three releases at key-index columns 2, 12 and 15, and interrupt 45 must end idle sleeps; then
  `scan gpio` (3: pads restored, GPIO scan running) and `scan hw` again (5: the same pads as at start-up, a fourth key
  down and up). `tools/compare-kscan.py` then checks the set-up against fw 1.13's in the same emulator: the block's
  register writes and clock ID `0x17`'s in order and value (buffer addresses and the bus clock aside), the pads and pin
  functions equal at the enable. The other emulated M3 runs model the block without key changes (`--kscan ""`;
  `tools/emu-firmware.py` reads its status registers as 0).
- **On silicon (2026-11-16 06:06–06:15, M3 0.14 with `scan hw`):** events arrive and toggle as fw 1.13's driver reads
  them, the row words come (1297 reports, 0 keys corrected), interrupt 45 ends `wfi` without a handler (1797 sleeps).
  Since 17:58 the default (M3 0.18): 521 presses in a 3-minute key test, all right. `+0x38` is the row-word report
  period (above). Still open: whether the block holds an event back after the contact closes (no reference yet), the
  timing fields `+0x08`–`+0x14` and `+0x18`, the pulls the block needs, and the block's current at a 20 µs scan.

### Crash record, watchdog and alert (M3 0.17)

Before 0.17 a trap or panic halted the firmware for good: no keys over the radio or USB, until the SoC lost power
(cable out *and* power switch off). That is how the keyboard was found after the PC's power-on on 2026-11-16
([docs/analysis-log.md](../docs/analysis-log.md)). `src/crash.rs`, `src/wdt.rs`, `src/bin/m3/alert.rs`:

- **Crash record** (all applications): 104 bytes in `.noinit`, the 256 bytes of SRAM above the initial stack pointer
  (`0x20027F00`; nothing clears them: link.x), with a magic and a checksum. `crash::start`, the first call in `main`,
  reads how the previous run ended: a reset it asked for (`reboot`, `loader`, the Esc check), a **trap** (`mcause`,
  `mepc`, `mtval`, `ra`, `sp`), a **panic** (`sp`), or **no recorded end** (the watchdog, or a power loss that SRAM
  survived: the record still said "running"; its last heartbeat says when the firmware was last alive). Traps and
  panics also keep the first 8 code addresses found on the stack above `sp`: `work/fwbuild/*.nm` names them. The
  first ones are the call chain; later ones may be stale words from dead frames, and a call to a function that never
  returns leaves the address just past the caller's end (the next symbol). In the emulated panic test: the panicking
  function, then the polling loop's poll, then stale words. No record means a power-on. The panic's source location and
  message are not kept: they would cost about 11 KB of SRAM, more than the RMK build has. The first console lines say
  what the record found.
- **Trap and panic:** recorded, then `soc::system_reset`. `_trap` uses no stack (`t0` in `mscratch`) and calls the
  crash path on a fresh stack; a trap on the crash path resets without recording. All of it stays in SRAM
  (`tools/check-xip.py`).
- **Watchdog** (M3): the DW_apb_wdt at `0xB0000000` ([docs/hardware.md](../docs/hardware.md#watchdog-stage-2-static-2026-11-16)),
  a system reset at the first timeout. At start-up its clock rate is measured against `mtime` (once the counter reads
  a loaded value: right after the enable it may not) and the shortest timeout of at least 4 s is chosen (`2^(16 +
  TOP)` cycles; on the keyboard 24.0 MHz, top 11, 5592 ms). The polling loop feeds it every 250 ms, with the record's
  heartbeat. Its enable does not clear on the keyboard, so a reset into the ROM loader can only set the longest
  timeout (89 s) and restart it; the start-up does the same for one a reset left running (none so far). The reset
  itself stops it, and nothing in the ROM loader or NationalChip's stages restarts it, so a loader session has no
  time limit ([docs/hardware.md](../docs/hardware.md#watchdog-stage-2-static-2026-11-16), static).
- **Alert** (M3): each automatic restart (trap, panic, no recorded end) counts up the record's alert. While it is not
  zero, the display shows **`RST` over the cause** (`TRAP`, `PANC` = panic, `WDT` = no recorded end) in red for 5 s
  at start-up (0.23, [below](#the-display-by-itself-m3-021-023)), and afterwards, with USB power (charger pin 2), its
  **top-left pixel** lights red (`0x20 0 0`) until dismissed. Lighting it powers the whole LED chain, so on battery
  it stays dark after the text (0.17–0.22: the pixel for the first 5 s). **Dismiss** with **Fn+Backspace held 2 s**
  (the vendor's undecoded `v09`) or the console's `crash clear`. The alert lives in SRAM: a power-off clears it too.
  The first frame after the LED chain is powered is misread (the red pixel showed green), so `led::show` waits 10 ms
  after the enables and sends the first frame twice, 1 ms apart.
- **Emulator check** (`tools/build-firmware.sh m3`): three runs of `tools/emu-firmware.py` with `.noinit` carried
  over: a trap on purpose (its `mepc` must lie in `crash::test_trap`), a panic on purpose, each ending in a reset
  request; the third run must report the panic and an alert of 2, start the watchdog against the model's counter and
  start an LED frame (the restart picture).
- **On silicon (2026-11-16, [docs/analysis-log.md](../docs/analysis-log.md)):** `crash test trap` (mepc in
  `crash::test_trap`, `mtval` `0xC0001073`), `crash test panic` and `crash test hang` (reset 5.6 s later) all restart
  the keyboard and are recorded; the record survives soft resets, watchdog resets and a ROM-loader session; the pixel
  shows red and Fn+Backspace dismisses it. AON `+04`/`+78`/`+88` after a watchdog reset: `0x0`/`0x2`/`0x41`. The
  T-Head core's `mcause` carries CLIC state in bits 27–29 (`0x30000002`), so the cause is bits 11:0.

### The display by itself (M3 0.21, 0.23)

`src/bin/m3/screen.rs`. One picture at a time, most for a few seconds, then the LED chain goes off again
(`led::off`). A request waits while a picture of a higher rank shows (restart, then key output, then gauge) and
replaces one of the same or a lower rank. The crash alert's pixel waits meanwhile and is drawn again after.

- **Restart** (0.23): `RST` over the cause in red for 5 s at start-up while the crash alert is set (above).
- **Key output** (0.23): `2.4G` or `USB` in blue for 2 s after Fn+4 or Fn+5: the output in effect afterwards, also
  when it did not change or the radio could not start (no pairing record).
- **Battery gauge** (0.21), drawn by `display::gauge`, for 3 s:

```
#.#.#.#########.    rows 0-4: the antenna (key output = the 2.4 GHz radio) or a lightning bolt (USB power),
.###..#######.##              and a battery whose 7 inner columns fill with the charge
..#...#######.##
..#...#######.##
..#...#########.
................
................
..###.###.#.#...    rows 7-11: the charge in %, or FULL, CHG, ERR
..#.#.#.....#...
..###.###..#....
..#.#...#.#.....
..###.###.#.#...
```

- **When:** Fn+B; at start-up on battery; when USB power comes or goes (charger pin 2: the cable in or out); on
  battery once when the charge falls below 20 % (0.23; again after USB power). The gauge waits for a pass on which
  the radio is clear (a reading of 4 × 3 conversions, as the history's).
- **Low battery** (0.23, the user's wish): at **10 % or less** the gauge **stays on**, red, with the bolt while
  charging, until a charge takes the estimate above 10 % or the charger reports full. On battery it does not go off
  by itself (a cell that recovers a little at rest would make it blink). It is redrawn when the cell's reading changes
  (the history's, once a minute); other pictures show over it and it comes back after them. The console logs when it
  goes on and off. It costs the LED chain's power for as long as it shows (not measured). With USB power since
  start-up there is no estimate, so a keyboard started from an empty cell on the cable shows nothing of it.
- **The charge:** `battery::level`, a typical Li-ion curve from 4.20 V = 100 % to 3.30 V = 0 %, stretched (0.22) so
  that 4115 mV reads 100 % (this keyboard reads 4118–4129 mV just off the charger; on the plain curve 91 %, in 0.21),
  and since M3 0.51 smoothly rescaled (in tenths of a percent via `level_tenths`) so `SETTLED_MV` = `4090 mV` reads
  100 %. That covers the 4–6 h post-charge cell-relaxation drop observed in Runs A–C while keeping the 20 % and 10 %
  low-battery thresholds within 2–3 mV of before (`3688 mV` and `3651 mV`).
  Not the vendor's table (100 % above 3934 mV, so it would read 100 % for days). Neither the curve nor the ADC's
  scale is calibrated; 0 % at 3.30 V is untested. Examples: 4090 mV 100 %, 4068 mV 97 %, 3990 mV 85 %, 3900 mV 74 %.
- **The cell at rest (0.37):** on battery the cell voltage is the highest reading of the last 10 minutes (the
  history's on-battery entries and the reading now), because a load only pulls the cell down. Before 0.37 the gauge
  and the host's `AA 30` each used the latest single reading, and they swung between 88 and 94 % within minutes
  (2026-11-19; inference: the lighting, display and radio after key presses). The gauge, the low-battery gauge, `AA
  30`, the charge lead and the stored cell use it. Under a load for the whole 10 minutes it is the loaded cell.
- **With USB power** the ADC reads the charger's power-path node, not the cell. Since 0.22 the firmware takes the
  node's lead over the cell's last reading without USB power at the first reading 60 s after USB power came (in 0.21
  at once, which read about 90 mV high), shows the cell's last reading until then, and afterwards the node minus the
  lead as an estimate, at most 99 %, until the charger's pin 25 says full (`FULL`). The lead was 174–344 mV at four
  replugs (2026-11-15 to 2026-11-17); it probably falls with the charge current near the end, so the estimate runs low
  there (inference).
- **The stored cell reading (0.36):** the last cell reading without USB power goes to the battery sector (bank A
  `0x6E000`, `flash::battery_sector`): 16-byte records (`C87B`, mV, zero, CRC-32), appended, the sector erased when
  its 256 slots are full. Written once when USB power comes, and on battery when the cell is 10 mV or more from the
  stored value, at most every 30 min. At start-up the last valid record is the cell's last reading, so a start with USB
  power gives an estimate (before 0.36: `CHG`, and the host's battery query `AA 30` was refused). `battery` shows it
  (`stored: cell … mV (n of 256 slots used)`). Emulator check: stored on battery as record 1, read back at a start
  with USB power, nothing more written.
- **Colour:** green above 50 %, yellow 20–50 %, red below 20 %, each channel `0x10`.
- **Emulator check** (`tools/build-firmware.sh m3`): `LED_SELFTEST` = 7 draws the gauge for 3990 mV on battery with
  the radio: the frame must equal the picture above (85 %, 6 columns) in green, the rest of the chain dark. A run on
  battery (`emu-firmware.py --gpio-low 2`) with a cell code of 2050 (about 3600 mV) must switch the low gauge on and
  start a frame; the default run (USB power, about 3920 mV) must not.

### The lighting (M3 0.25, 0.27)

`src/bin/m3/backlight.rs` with `src/effects.rs`. Two zones: the 84 key LEDs (5–88) and the five lights next to Esc
(0–4, fw 1.13's "logo"), each with its own on/off, mode, level (1–5), speed (0–4) and colour (one of fw 1.13's 8, or
the hue wheel). **Off by default.** fw 1.13's lighting is described in [docs/lighting-fw113.md](../docs/lighting-fw113.md).

- **Keys** (fw 1.13's Fn layer, `keymap::VENDOR_LIGHT_*`/`VENDOR_LOGO_*`): Fn+Backspace keys on/off (on release; held
  2 s it dismisses the crash alert instead), Fn+\ next mode (1–20, then custom, then 0 = dark, then 1), Fn+Enter next
  colour (8 colours, then the wheel), Fn+Up/Fn+Down level, Fn+Right/Fn+Left faster/slower. The logo: Fn+RShift on/off,
  Fn+; next mode (0–4, then 5 = Esc's colour, 0.28), Fn+' colour, Fn+=/Fn+- level, Fn+]/Fn+[ speed. As in fw 1.13 a
  key does nothing while its zone is off, the colour key nothing in modes 2, 12 and custom (and logo mode 5), and a
  step that reaches a limit blinks LEDs 0–4 white three times (200 ms on, 200 ms off). Not included: fw 1.13's display
  modes (Fn+PgDn and so on) and its custom modes 1–5.
- **Mode on the display** (0.28): after Fn+\ or Fn+; the display shows the new mode's number (`L` before it for the
  logo) over a four-letter name of our own for 2 s, in white (`backlight::mode_label`, `screen.rs`): keys 0 `OFF`,
  1 `WAVE`, 2 `CYCL`, 3 `BRTH`, 4 `STAT`, 5 `REAC`, 6 `RIPL`, 7 `SPIN`, 8 `FALL`, 9 `SHOW`, 10 `FNTN`, 11 `WING`,
  12 `HUES`, 13 `RAIN`, 14 `TRIG`, 15 `SWEP`, 16 `PULS`, 17 `SNAK`, 18 `CROS`, 19 `TWIN`, 20 `DFLY`, custom `CUST`;
  logo `L0 OFF`, `L1 WAVE`, `L2 CYCL`, `L3 BRTH`, `L4 STAT`, `L5 ESC`.
- **Logo mode 5** (0.28, ours; fw 1.13 has none like it): the five lights show Esc's colour as the keys show it (its
  effect or custom colour, dark while the keys are off), at the logo's own level.
- **Modes** (`effects.rs`, 0.27): fw 1.13's 20 key modes and 4 logo modes, re-implemented from the analysis (none of
  its code); the **Lighting Tables** (hue wheel, breathing curve, key grid, serpentines, rings, spokes) are read at
  start-up from the validated Bank B `C87A` **Asset Partition** (`src/assets.rs`, [docs/asset-partition.md](../docs/asset-partition.md)),
  and every LED number in them is checked. Without a valid Asset Partition, modes 1–20 stay dark and the custom mode
  still works. The effects step once per elapsed millisecond (at most 100 per
  pass), each mode every speed + 2 ms as in fw 1.13. The reactive modes (5, 6, 14–16, 18, 20) take every key press,
  also over the radio. **Difference:** fw 1.13's intensity effects peak at `0x50`/256 of the colour; here at the full
  colour, so all modes are equally bright at a level. **Logo modes, 0.28:** fw 1.13 jumps from step to step (every 15
  logo ticks in modes 2 and 3, 60 ms at the slowest speed); ours blend towards the next step every millisecond, for the
  user's "like 2 frames per second" on 0.27 (no clear difference on silicon at level 2). The output has only as many
  levels per channel as the level's cap (17 at level 2, 33 at level 3), hence the dithering below.
- **Logo dithering** (0.29): while the lights next to Esc move (logo modes 1–3, and mode 5 while the keys move), each
  channel's value `c · cap / 255` is kept to 1/256 of an output step; a frame shows the whole steps and carries the
  rest to the next frame (first-order sigma-delta, `backlight::dither`), so over frames the output averages the exact
  value. Frames go out every 10 ms then (`DITHER_FRAME_MS`, as fast as the chain takes them), so a value between two
  steps alternates at up to 50 Hz; near a whole step the extra step comes rarely (1/16 of a step: one frame in 16).
  The five lights start with their remainders spread over the step, so they do not step up in the same frame; the
  channels of one light step together (no hue flicker). Not while Caps Lock covers the logo, not in the static
  mode 4, not for the keys. `backlight logo dither on|off` switches it for a comparison (RAM only, on after a start).
  **On silicon** (2026-11-17 16:57, the user): logo breathing at level 2, speed 4 is smooth, with no flicker; about
  85 frames/s go out.
- **Custom mode:** our per-key colours (0.25). On the console `backlight I[-J]|all R G B` (key LEDs 5–88) or
  `backlight paint R G B` (the custom mode comes on; every key pressed afterwards takes the colour and is not sent to the
  host, until Esc (not painted) or 60 s without a key; `backlight paint off` ends it). The key under a matrix position
  is `led::key_led`, confirmed on silicon for all 84 keys (2026-11-17).
- **Brightness:** a channel `c` (0–255) lights at `c · cap / 255`, with `cap` = `0x08`, `0x10`, `0x20`, `0x38`, `0x50`
  for levels 1–5; `0x50` is `led::MAX_LEVEL`, as bright as the vendor's effects go. The current at level 5 in white is
  not measured.
- **Caps Lock:** LEDs 0–4 white `0x50` while the host's Caps Lock is on, whatever the zones (fw 1.13's indicator);
  from the boot keyboard's output report on USB, from the dongle's host data `00 xx` over the radio.
- **Idle:** 60 s after the last key press everything lit fades to 25 %, after 120 s to dark (then the chain powers
  down), each over 1 s (`DIM_AFTER_S`, `OFF_AFTER_S`, `DIM_PERCENT`, `FADE_MS`; 0.30, before a jump) while the effects
  keep moving; during a fade every LED is dithered (as the logo above), so dim keys fade without steps. The next key
  press lights it again at once and is typed as usual. On silicon (0.30, 2026-11-17, the user): smooth, the
  animation carries on; the fade to dark is good.
- **Frames:** composed when a setting changed, every 20 ms (fw 1.13's rate; 10 ms while the logo dithers or a fade
  runs) while something moves, and when Caps Lock changed, only when the chain can take a frame at once
  (`led::ready`, so every dithered frame is shown); sent only when they differ; the idle sleep wakes for the next
  frame while something moves or fades (`backlight::wake_at`). `compose` runs from XIP (once per frame, 0.30).
- **On silicon** (0.25, 2026-11-17): five visibly brighter steps; a save takes 3 ms; the display's gauge over a lit
  backlight leaves the keys lit. Painting quickly (frames back to back) once left a stray blue pixel on the display:
  since **0.26** `led::show` keeps the line low for 1 ms between two frames (`LATCH_US`; the cause is an inference).
  **0.27 on silicon** (2026-11-17 16:11–16:25, the user): every mode, the reactive modes, colours, levels, speeds, the
  limit blinks, the logo keys, Caps Lock and idle dim/dark/wake worked; the lights next to Esc look stepped at slow
  speeds.
- **Stored in flash:** both zones and the custom colours, 5 s after the last change, on a pass with the radio's next
  deadline at least 25 ms away. The settings sector is the 4 KiB before RMK's storage (bank A `0x6F000`,
  `flash::settings_sector`), an append log of 8 records of `0x200` bytes. Format 3 (`C87L`, 3, `274 B`): flags (bit 0
  keys on, 1 keys wheel, 2 logo on, 3 logo wheel), per-zone level/mode/speed/colour, 2-byte display flags (bits 1–3
  legacy 3-bit slot), 8-bit Display Slot index (`0..=255`, byte 16), 84 × R G B (custom colours of LEDs 5–88), and
  zlib CRC-32. Format 2 (0.27: 3-bit display mode in bytes 14–15) and format 1 (0.25/0.26: `C87L`, 1, level, two zero
  bytes, 89 × R G B, CRC) are decoded for backward compatibility. At start-up the last valid record counts; the sector is
  erased when all 8 slots are used, and after a failed save (retried 60 s later). A power loss during that erase loses
  the settings (the lighting starts off), during a program only the change being written. RMK's storage
  (`0x70000`–`0x78000`) is not touched.
- **The chain:** the lighting, the display's pictures and the crash alert's pixel draw only their own LEDs. When one
  of them goes dark, the chain stays powered while another still shows something and goes off otherwise
  (`backlight::release`). `led off` on the console darkens everything, the lighting too, until its next change.
- **Size:** the effects (about 8 KB) and the lighting's cold paths (settings read, Fn keys, console helpers) run from
  XIP by default (`link.x`), leaving SRAM for the polling loop and 16 KiB stack reserve; the tables
  (1.7 KiB) stay in RAM.
- **Checks:** `tools/build-firmware.sh m3` in the emulator: the first start from an erased settings sector finds it
  empty and sends no LED frame; `BACKLIGHT_SELFTEST` = 1 turns the keys on in the custom mode at level 3 with LED 5
  orange and saves at once: the sector must hold exactly that format-2 record (CRC-32 checked against zlib), a start
  from that flash must read it back and start a frame, and a format-1 record must be read as the custom mode. The
  modes themselves were checked on the host only (2026-11-17): a throwaway harness ran `effects.rs` against the tables
  of the vendor file (every mode and speed for 10 minutes with random key events, overflow checks on, no panic) and
  rendered every mode's first 10 s for a look.

### Display Slots and Key Labels (`dotmatrix.rs`)

`src/app/dotmatrix.rs`: dynamic **Display Slots** (`0..=slot_count`) and **Key Labels**, read exclusively from the
validated Bank B `C87A` **Asset Partition** (`src/assets.rs`, [docs/asset-partition.md](../docs/asset-partition.md)).
Nothing of the vendor firmware is in our image, and the firmware never reads `0xFC000`–`0x100000` or raw fw 1.13 `ABIN`
banks.

- **Slots:** `0` dark, `1..=slot_count` loaded from the Bank B Asset Partition (`Mono` with optional `MONO_GRADIENT`,
  `Rgb565`, or `Rgb888`, per-frame millisecond delays with 0 ms fallback for multi-frame animations, optional `u16`
  frame-order table, and `REACTIVE_SPEED` typing speedup).
- **Keys** (fw 1.13's): Fn+PgDn on/off; the **display button** (capless, below the display's lower left corner,
  matrix (3,12)) next slot (`0..=slot_count`), only while on; Fn+PgUp next colour (8 colours, then the rainbow;
  suppressed in `REACTIVE_SPEED` slots); Fn+Ins / Fn+Del brightness (levels 0–4 = fw 1.13's 0–80); Fn+Home / Fn+End
  faster / slower (speed 0–4, default 2 = 1× nominal); Fn+display button key labels on/off.
- **Key labels** (off by default, the user's choice of 2026-11-18): a key press shows the Asset Partition's Key Label
  picture for that key index for 2 s from the first press (suppressed in `REACTIVE_SPEED` slots).
- **Sharing:** `screen.rs`'s pictures show over the slots, the crash alert keeps its pixel, and the idle dim and dark
  of the lighting apply. Frames go out at most every 20 ms, only when the picture changed.
- **Stored** in the lighting's format-3 record in `0x6F000` (bytes 14–15 flags, byte 16 8-bit slot index; format 2/1
  records decode cleanly, and an out-of-range saved slot falls back to slot 1 or 0 when no slots are loaded); `display`
  on the console shows and sets them.
- **Cost:** the per-frame and per-key code is in XIP; the per-pass check `dotmatrix::poll` is in SRAM.
- **Checks:** `tools/build-firmware.sh rmk`: `LED_SELFTEST` 9/11/13/15 render Rgb888, Rgb565 (with `0xFC000`–`0x100000`
  erased), Mono+`MONO_GRADIENT`+order+delays, and `REACTIVE_SPEED` slots from Bank B; negative Bank B checks verify
  graceful boot on empty, bad-CRC, bad-length, and bad-version partitions plus out-of-range slot fallback.

### The tilt (M3 0.32, 0.33)

One motor in the left piston lifts the back of the case; the right piston is passive. There is no end stop and no
sensor: with fw 1.13 the motor stalls at the end of travel for as long as a button is held (the user, 2026-11-17;
[docs/hardware.md](../docs/hardware.md#tilt-motor-2026-11-17)). Full travel takes about 18 s up and 15 s down. `src/motor.rs`
starts and stops it as fw 1.13 does, `src/bin/m3/tilt.rs` decides when.

- **Buttons:** the two tilt buttons to the right of the display, the upper one up (fw 1.13's vendor function `0x4F` at
  (3,15), PWM on pin 41), the lower one down (`0x50` at (3,14), pin 36), in both layers. They run the motor while held,
  within the run's limit. Pressing a tilt button while it runs stops it (fw 1.13 would drive both inputs); after that
  or after the limit, nothing runs until both buttons are up.
- **Limit (0.33):** an interval that surely holds the piston, in millionths of the travel, moved by each run's time at
  the travel times (`UP_MS` 18 s, `DOWN_MS` 15 s, measured; 0.33 had 16 s and 14.7 s). A run may last the time to the
  end from the far side of the interval plus `MARGIN_MS` (1 s). A run that lasts its whole limit is at the end, so the
  interval collapses there; every end re-zeroes the estimate. After a power-on the interval is the whole travel
  (limits 19 s up, 16 s down). 0.32 had a fixed 6 s per press instead.
- **Kept across restarts** in `.noinit` after the crash record, with a check word: at the start of a run the interval
  as it could be at the run's end, at the end of a run the exact one. A power loss forgets it.
- **Drive:** both enables (pins 40, 43) high, then PWM channel 1 (pin 41) or 2 (pin 36) at fw 1.13's 1 µs period with
  its compare at 90 % (24 and 21 ticks of the PWM clock, ID `0x0A`, set to the 24 MHz crystal). The speed matches fw
  1.13's (the user). Stop: both direction pins to GPIO low at once (the TC118S's standby), the channels off, the
  enables low. At start-up `soc::safe_pins` drives 36, 40, 41 and 43 low.
- **Log:** every run, e.g. `tilt: up ran 4873 ms, button released; position 30-100 %` or `… stopped at its 17000 ms
  limit (the end); position 100 %`; at start-up the position kept or not.
- **Not covered:** a hang of the polling loop while the motor runs leaves it running until the watchdog restarts the
  chip (about 5.6 s; the reset releases both direction pins and the TC118S pulls them low). Moving the piston with
  the vendor firmware or by hand makes the estimate wrong: `tilt forget`.
- **On silicon (0.32, 0.33, 2026-11-17):** the console runs and both buttons work, the 6 s limit stopped long holds, the
  PWM registers read as written (channel running, compare 21, period 24), and the speed is fw 1.13's. With 0.33 a
  17 s limit stopped a run up from an unknown position short of the top; the estimate then went to the top and back
  to flat with each hold released at the end.
- **Checks:** `tools/build-firmware.sh m3` in the emulator: the smoke test never drives an enable high and starts with
  the position unknown; `TILT_SELFTEST` = 1 runs the motor up for 2 ms as its button would, and the writes must show
  the enables, PWM channel 1 (period 24, compare 21) and the pin's function in that order, then the limit's stop by
  itself (pin low and back on GPIO, channel off, enables low) and the logged run.

### Console commands

`tools/c87-console.py` finds the `ttyACM` device of `1209:0001`. Any serial terminal also works; the firmware echoes input.

| Command | What it does | Changes state? |
|---|---|---|
| `info` | clock, PMU, boot-mode, HID and USB registers, stack watermark, polling loop rate; measures `mtime` against the cycle counter | no |
| `flash` | SPI flash JEDEC ID, status registers 1–3, controller registers (including wrapper `ver` `0xA1001000` and `wrap` `0xA1001084`), the storage partition; tests write enable (`06`) and disable (`04`), which change no flash content; each command starts with the I-cache invalidated | no |
| `efuse` | the 32 eFuse bytes (read sequence of the vendor) | no |
| `xip` | XIP code range, the window check, cache-miss cost of code and data (cycles cold/warm, XIP and SRAM), the remap unit's enable mask | no |
| `peek ADDR [LEN]`, `rom` | hex dump below `0x40000000`, faults shown as `--------`; `rom` = `peek 0 10000` | no |
| `reg ADDR` | one 32-bit read at any address (may have side effects on FIFO registers) | maybe |
| `scan` | idle row levels, scan and press counts, keys down; since M3 0.11 also the quick scans (no key closed with all columns driven, so the per-column pass was skipped); since 0.12 the mode and the `kscan` counters | no |
| `scan hw [vendor\|up\|none] [S]`, `scan gpio` | (0.12) the scan by the `kscan` block (for S seconds, or until `scan gpio`) or by GPIO ([above](#hardware-key-scan-kscan-m3-012)); after a reset M3 (0.18 on) scans by the block, RMK by GPIO | the scan mode, the 23 matrix pads and pin functions, the `kscan` block and its clock (RAM only) |
| `log on/off` | key event log (default off) | no |
| `crash` | the crash record: this start's number, the automatic restarts since the record began, the alert, the latest restart (trap registers, code addresses on the stack, or no recorded end), the AON registers at this start, the watchdog's state and registers ([above](#crash-record-watchdog-and-alert-m3-017)) | no |
| `crash clear` | dismiss the alert (as Fn+Backspace held 2 s) | the record's alert (SRAM) |
| `crash test trap\|panic\|hang` | crash on purpose: an illegal instruction, a panic, or interrupts off for ever (`hang` only while the watchdog runs); recorded, then the chip restarts | **yes** (restart) |
| `hid on/off`, `nkro on/off` | M3 only: HID reports, NKRO bitmap vs. the 6-key boot report | no |
| `power [auto\|off]`, `power test N`, `power cost`, `power slow off\|xtal\|pll\|volt\|idle` | (M3 0.9 / M4 0.7; default `idle` since 0.53 / M4 0.7): the idle sleep in `wfi` ([above](#24-ghz-through-the-vendor-dongle-m3-08-09)); `off` busy-polls, `test N` sleeps for N s even with USB active; without an argument the mode and counters. `cost`: cycles per call of an `mtime` read, CS, atomic load, division, `battery::poll` and `idle` check. `slow`: long sleeps without a USB host on the 24 MHz crystal (`pll`, `volt`, `idle` = `volt` after 30 s idle) | the sleep mode (RAM only) |
| `battery` | (M3 0.10 / M4 0.7): one battery reading through the SAR ADC with the vendor's percentage, reference, trim, calibration, charger pins 2/25, and history state ([above](#battery-voltage-and-its-history-m3-010)) | no (sets up ADC + pins 2/25 on first entry) |
| `battery history [clear]` | (M3 0.10 / M4 0.7): the history, one entry a minute since start-up, oldest first; `clear` empties it | `clear`: the history (RAM) |
| `led I[-J]\|all\|group\|keys\|display R G B`, `led pixel ROW COL R G B`, `led off`, `led delay N`, `led` | (M3 0.15 / M4 0.7): the LED chain through IODMA (`src/led.rs`; [docs/hardware.md](../docs/hardware.md#led-chain-and-iodma-fw-113-static-2026-11-15)): LEDs 0–4 five lights next to Esc, 5–88 keys, 89–280 display (`pixel`: row 0–11, column 0–15); each channel `0..=0x50` | pins 3, 4, 17, clock ID `0x16`, IODMA (RAM only) |
| `led text R G B LINE [LINE]`, `led image N R G B` | (M3 0.20 / M4 0.7): pictures on the display (`src/display.rs`), in one colour (`0..=0x50`), reading Key Labels from the Bank B `C87A` Asset Partition | as `led` |
| `backlight ...` | (M3 0.25 / M4 0.7): key + logo lighting (`on\|off\|level N\|mode N\|custom\|speed N\|colour N\|rainbow`, `logo ...`, `logo dither on\|off`, `paint R G B`, per-LED colours) saved in sector `0x6f000` | sector `0x6f000` (5 s later; not `logo dither`) |
| `display on\|off\|slot 0-N\|level 0-4\|speed 0-4\|colour 0-7\|colour rainbow\|labels on\|off`, `display` | (M3 0.35 / M4 0.7): dynamic Display Slots from the Bank B `C87A` Asset Partition (`0` dark, `1..=N` loaded slots) | sector `0x6f000` (5 s later) |
| `radio [on\|off]`, `radio log`, `radio timer`, `radio delay [US]`, `radio lead [off\|US]`, `radio gate [on\|off]`, `radio afh ...` | (M3 0.7 / M4 0.7; `gate on` default since 0.53 / M4 0.7): the 2.4 GHz link through the vendor dongle ([above](#24-ghz-through-the-vendor-dongle-m3-08-09)); without an argument the output, radio state, AFH state, and counters | radio registers/clock, `0xB0700028`, reads KV store (RAM only) |
| `tilt up\|down [MS]`, `tilt stop`, `tilt travel UP_MS DOWN_MS`, `tilt forget`, `tilt` | (M3 0.32 / M4 0.7): run or stop the tilt motor (PWM channel 1 + pins 40/43) with estimated travel limits | **yes: motor moves** (`up`/`down`) |
| `keymap` | M4 only: the storage partition, whether it was unreadable at start-up, flash operations at start-up and since, errors, the keymap's CRC | no |
| `keymap reset` | M4 only: erase the storage partition (keymap and all Vial settings), then soft reset: the defaults | **yes** (flash) |
| `reboot` | soft reset through CSR `0x7E1`; boot-mode register untouched | **yes** |
| `loader` | `0xB0700008` = 3, then the soft reset: the ROM USB loader starts (confirmed 2026-11-13) | **yes** |

The RAM probe answers `flash`, `xip`, `scan`, `log` and `crash` with "not available" (it overrides
`App::keyboard_command`, so that their code is not linked into it), and its
`info` adds the USB-related registers as the ROM left them. Since 0.2 it has `efuse` (read only) and, since 0.3:

| Command | What it does | Changes state? |
|---|---|---|
| `radio cal [4\|2] [rx\|tx]` | (0.5) first measures `mtime` against USB frames; then the vendor's SmartRF PHY start (default 4 Mbit/s, receive direction) on channel 24: radio clock on, RF set-up, synthesizer and I/Q calibrations, packet engine, +8 dBm; prints the 81 synthesizer values, the I/Q table, timeouts and the time taken | radio registers, radio clock, `0xB070002C` |
| `radio rx CH BASE P:X... [S]` | after `radio cal`: base address `BASE` and pipes `P` with prefixes `X` (hex), channel `CH`, start the engine's timer, then receive for `S` seconds (default 10); print each reception (time in µs and the engine's timer, status, length, pipe, PID, CRC, the payload) and at the end the timer ticks per elapsed time | radio registers; it does not transmit (the vendor's link layers answer in software, so the engine probably sends no acknowledgements by itself) |
| `radio host [S] [DELAY] [prev]` | after `radio cal` (4 Mbit/s): act as the paired dongle for `S` seconds (default 20): answer the keyboard's connect request on channel 4 (base `0xF5D7F4F2`, pipe 0 prefix `0x5D`) after `DELAY` µs (default 20), then follow the connection (base `0xAFA0CFA9`, BLE CSA #1 hops from the request) and answer each data packet with an empty data packet, with the received PID (`prev`: the previous packet's PID, as the dongle's code reads). (0.7) After an event's first packet it stays on that channel until 1 ms before the next event and answers the packets the keyboard sends between events (log kind `r`). The session blocks the USB polling loop; its log (up to 700 entries: time, kind, channel, PID, status, answer latency, payload) is printed afterwards, so read it with `--log` | radio registers; **transmits** (+8 dBm, like the dongle) |
| `radio off` | stop the engine, radio clock off (the vendor's stop values) | radio registers, radio clock |
| `radio regs` | the radio clock registers, the AON word `0xB07100CC`, and the register blocks `0xA0200000`, `0xA0208000`, `0xB4030000`, `0xB4040000`, `0xB4060000` | no (reads) |

For the paired dongle's own link: `radio cal`, then `radio rx 4 f5d7f4f2 0:5d 6:f4` (channel 4, the pairing base address,
pipe 0 with the prefix from this dongle's `pair_info`, pipe 6 with the pairing prefix;
[docs/hardware.md](../docs/hardware.md#smartrf-on-the-dongle-bring-up-phy-and-addressing-fw-0x0102-2026-11-14)).
As the dongle: `radio cal`, then `radio host 20` (read the log with `tools/c87-console.py --serial probe "radio cal"
"radio host 20" --log 40`). Listening to an established connection: `radio rx 16 afa0cfa9 0:5d` (also channels 44 and 68;
[docs/hardware.md](../docs/hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)).

## RAM probe

`tools/build-firmware.sh probe` builds `work/fwbuild/ctrl87-probe.bin`, a raw image (no `ABIN` header) linked by
`link-ram.x`. `tools/xloader.py run` uploads NationalChip's stage 1 unchanged and sends the probe in place of their stage 2;
stage 1 stores it at `0x20002980` and jumps to `0x10002980` ([docs/xloader-protocol.md](../docs/xloader-protocol.md#stage-1)).
The probe:

- keeps the clocks, the PMU and every pin except the USB pads as the ROM left them, and never touches the SPI flash
  controller; the eFuse is only read;
- records the USB-related registers before it changes anything (`info` lists them), soft-disconnects the ROM's
  `a700:0002`, and enumerates as `1209:0001` at full speed with the console only;
- `reboot` and `loader` reset the chip into the loader again, since the boot mode (3) that started the loader is still set.

The build runs it in the emulator with `--allow-writes`: the run fails if the probe writes any peripheral register
outside the USB start-up (USB clock, pinmux of pins 22/23 and the pad bit it sets, PHY, wrapper, DWC2) and the boot mode.
A second run pokes `RADIO_SELFTEST` (a radio start without a host) and allows the radio blocks, the SmartRF engine, the
radio clock and `0xB070002C` in addition. With the dongle's flash dump present, `tools/compare-radio.py` then runs the
probe and the vendor firmware in `tools/emu-vendor.py` and requires the same radio register writes, in the same order:
92 040 for the whole SmartRF start at 2 Mbit/s. The paired start at 4 Mbit/s (receive direction) was compared the same
way by hand (it needs an eFuse model) and is identical too.
A power loss ends it; on the bus-powered dongle, unplug and replug it, and its own firmware boots from flash.

**Size:** stage 1 loads at most up to `0x20011DB0`, 62 512 bytes. Probe 0.7 (2026-11-14) used 62 160; the crash
record and watchdog commands (2026-11-16) and later console code pushed it about 7.8 KB over, so it did not link
from then until 2026-11-23. Since then the keyboard-only console commands are left out of it, and it ends at
`0x20010450`, 6.5 KB below the limit.

```sh
tools/build-firmware.sh probe                       # -> work/fwbuild/ctrl87-probe.bin, emulator check
sudo tools/vendor-loader.py --dongle                # needs approval: dongle -> ROM loader
tools/xloader.py run work/fwbuild/ctrl87-probe.bin  # needs approval: run the probe from SRAM
tools/c87-console.py --serial probe info            # the keyboard may be 1209:0001 too; then unplug and replug
```

## Behaviour of M4 (RMK)

Since **0.7** (2026-11-27), M4 includes all M3 board features (`src/app/`: `kscan` by default, idle/`slow` sleep defaulting to `power slow idle`, watchdog + crash record + alert, 2.4 GHz SmartRF link with `radio gate on` by default + AFH + host battery + host LEDs, battery ADC + history + stored cell, LED chain + lighting/display modes + custom pictures, and tilt motor).

**0.8** (2026-11-27, offline) fixes three review findings: VIA's bulk keymap commands (`firmware/patches/rmk-0.9.0.patch`), Fn+F6 (`firmware/patches/rmk-types-0.4.0.patch`) and the full-speed fallback (below).

**0.10** (2026-11-27, offline) fixes the second review (`code-review.md`, [docs/analysis-log.md](../docs/analysis-log.md)): the flash commands take their bytes by value (H1), USB reports during a suspend are kept for the resume (H2), an unreadable storage is kept instead of erased (H3), and the medium findings (storage yields, `kscan` release confirmation, Vial remaps of held keys, macros that no longer block the keyboard, radio report queue, idle sleep with USB output). The M4 0.2/0.3 keymap migration is removed.

- **Keymap & Vial `customKeycodes`:** 4 layers. Layers 0 and 1 are the vendor's defaults, converted to RMK actions: Fn is `MO(1)`, consumer usages become RMK's consumer keys, and all M3 vendor/hotkey functions map to the 27 Vial `customKeycodes` `USER00`–`USER26` (`2.4G`, `USB`, `Batt`, key/logo lighting controls, display controls, tilt up/down). `vial.json` also includes the row-3 hardware buttons (`(3,12)` display button, `(3,14)` tilt up, `(3,15)` tilt down). Layers 2 and 3 are transparent. Because `RMK_BUILD_HASH` stayed `0x308d1ad9`, keyboards with pre-existing M4 0.4–0.6 storage keep their saved layers and can run `keymap reset` or bind `USER00..=USER26` in Vial.
- **Fn+F6 (0.8):** the vendor's consumer usage `0x183` (AL Consumer Control Configuration, usually the media player). RMK 0.9 / rmk-types 0.4 had no consumer key for it, and its `MediaSelect` (QMK `KC_MEDIA_SELECT`, VIA keycode `0xAF`) sent `0xB2` (Record). `firmware/patches/rmk-types-0.4.0.patch` adds `ConsumerKey::AlConsumerControlConfig` (`0x183`), last in the enum so stored keymaps keep their serialized indices, and makes `MediaSelect` send it, as QMK does (`AL_CC_CONFIG`). Vial shows the key as Media Select. A stored keymap from 0.7 or earlier still holds no action on Fn+F6 (that build stored `KC_NO`): set it to Media Select in Vial, or run `keymap reset`.
- **VIA bulk keymap commands (0.8):** RMK 0.9's `DynamicKeymapSetBuffer` read `size` as a number of keycodes instead of bytes, used the byte `offset` as a key index, and read the keycodes little-endian. A valid 28-byte request then read past the 32-byte report (a panic, so a restart) and wrote the wrong keys. `firmware/patches/rmk-0.9.0.patch` now treats offset and size as bytes of VIA's keymap buffer (2 bytes per keycode, layer/row/column order) and the keycodes as big-endian, as QMK does, for `DynamicKeymapGetBuffer` too; an odd offset or size, or a size above 28, is answered with `0xFF` (unhandled), and keys past the keymap's end are skipped. Not tried with a host tool yet.
- **Vial:** keyboard ID `a54b8e308e0715be`, definition `src/bin/rmk/vial.json`. Unlock: hold Esc and Enter. Keymap changes and Vial settings are saved in flash (`0x70000`–`0x78000`). Linux needs [tools/udev/70-ctrl87-vial.rules](../tools/udev/70-ctrl87-vial.rules); `tools/vial-probe.py` inspects the protocol/definition/keymap.
- **USB & 2.4 GHz switching:** USB enumerates with RMK's boot keyboard (interface 0, 6-key report, LED output), composite report (interface 1: mouse, consumer, system control), Vial interface (2), and CDC-ACM console (3, 4). When key output is switched to the 2.4 GHz dongle (`USER00` or `radio on`), `firmware/patches/rmk-0.9.0.patch` routes `send_hid_report`/`try_send_hid_report` via `EXT_REPORT_CHANNEL` (draining USB reports and queueing all-up USB releases if the host is configured or suspended; a suspended host gets them after its resume and is not woken for them) into `app::link`. **No NKRO** (RMK 0.9 has none).
- **Full-speed fallback (0.8):** when the host enumerates at full speed although high speed was offered (a full-speed hub, dock or KVM), the high-speed descriptors are invalid there (512-byte CDC bulk packets, `bInterval` in microframes). RMK's USB stack is built once, so M4 cannot rebuild the session as M3 does: it disconnects, leaves a request in `.noinit` (`usb::full_speed_at_next_start`, magic `FSLK` and its complement) and restarts. The next start takes the request, logs `160 MHz: …; USB full speed (the previous run found a full-speed link)` and offers full speed only; the start after that offers high speed again. Up to 0.7 the firmware only logged the full-speed link. Emulator check: `build-firmware.sh` ("full speed"); not yet tried on silicon.
- **Remote wake-up:** RMK requests it when a report is due while the USB bus is suspended (when USB is the key output). Since 0.10 the report is kept, not dropped: the first one (the wake key) and the newest of each kind are sent after the resume; if the bus is reset or disconnected instead, they are dropped. Reports keep draining meanwhile, so the keyboard never blocks behind a host that does not allow remote wake-up.
- **Macros (0.10, patch):** RMK 0.9 awaited a whole Vial macro, delays included, before it took the next key event, so a key released during a macro's delay reached the host late. The keyboard task now plays a macro step by step by deadline between key events, and the keys held meanwhile and the macro's keys share each report. Key events are still timestamped when they are processed, not when they were scanned.
- **Vial edits of held keys (0.10, patch):** RMK 0.9 remembered the layer a key was pressed on and looked its action up again at the release, so changing a held key (a modifier, `MO`) in Vial left the old action active. The release now uses the action the press used (up to 8 held keys changed at once; a ninth falls back to the old behaviour).
- **Size (0.10):** `.text 47368`, `.rodata 176`, `.data 6720`, `.bss 25548`, `.xip 235968`, `.xip.rodata 34300` (`0xd440` B SRAM copy, `0x50000` B image, `42,788` B emulated stack headroom above `.bss`), built with `opt-level = "z"`. RMK's tasks run from XIP (`xip::cold` around `run_all!`), the USB transport's join from SRAM. `info` shows the stack watermark.
- **Console:** on M4 0.18+ (`rmk` feature), diagnostic bring-up commands (`efuse`, `peek`, `reg`, `rom`, `flash`, `xip`, `scan`, `log`, `power`, `led`, `backlight`, `display`, `tilt`, and `radio` debug subcommands) are trimmed from `ctrl87-rmk` to fit bank A (`0x6e000`) alongside the BLE stack (they remain in `ctrl87-m3` / `ctrl87-probe`). `ctrl87-rmk` keeps `info`, `keymap [reset]`, `ble [on|off|slot 1-3|pair [1-3]]`, `radio [on|off]`, `battery`, `crash [clear]`, `reboot`, and `loader`.

### Bluetooth LE & automatic output switching (M4 0.18–0.20)

Since **0.18–0.20** (2026-12-01, verified end-to-end on silicon with BlueZ), M4 supports **Bluetooth LE 5.0** alongside USB and the 2.4 GHz SmartRF dongle:

- **Architecture:** Clean-room Rust BLE 5.0 peripheral link layer (`src/ble_ll/`) driving the SoC's CEVA RivieraWaves BLE core (`0xB400_0000`, 4 KiB Exchange Memory in SRAM, hardware AES-128 & AES-CCM) behind `bt_hci::controller::ExternalController<RivieraTransport, 4>` for RMK 0.9 `_ble` (`trouble-host 0.8`). `ble_transport` starts lazily on the first BLE activation so non-BLE boots avoid `trouble-host`'s one-time P-256 keygen (~60 ms at 160 MHz).
- **Profiles & services:** HOGP (keyboard, consumer/media keys, mouse, system control, Caps Lock LED feedback), Battery Service (fed from `app::battery` and republished immediately on BLE connect), and Device Information Service (`PnP ID 1209:0001`). **Just Works** bonding (3 slots, persisted in the existing `0x70000..0x78000` `sequential-storage` partition without disturbing Vial keymaps; `RMK_BUILD_HASH` stays `0x308d1ad9`). **Vial stays USB-only** (the BLE GATT host service is stripped on `riscv32` to save flash and RAM).
- **Static random BLE address:** Deterministic per-board address derived from chip eFuse (`ble_ll::default_addr()`), distinct from vendor fw 1.13's address so both firmwares can stay paired independently.
- **Mode switching (`Fn+1..5`):** Live switching without reboot; USB CDC console and Vial stay active whenever the USB-C cable is connected.
  - **`Fn+1` / `Fn+2` / `Fn+3`** (`USER27..=USER29`, `BT1`–`BT3`): short press switches key output to that BLE slot (reconnects to its saved bond, or advertises if empty); **holding for 3 seconds** clears that slot's bond and starts advertising for new Just Works pairing.
  - **`Fn+4`** (`USER00`): switches key output to the 2.4 GHz SmartRF dongle.
  - **`Fn+5`** (`USER01`): switches key output to USB wired.
- **USB plug/unplug automatic switching:**
  - When USB becomes `Configured` (cable plugged into a host), key output **automatically switches to USB** (cleanly closing any active 2.4 GHz / BLE output).
  - When USB is unplugged (no longer `Configured`), key output **automatically switches back to the last wireless mode** (either 2.4 GHz SmartRF or the last used BLE slot `BT1`–`BT3`, defaulting to 2.4 GHz if no BLE slot has been used since boot).
  - Pressing `Fn+1..4` while cabled explicitly overrides output to wireless (useful for testing or controlling a second device while charging/using the console) until the next USB replug.
- **Display & LEDs:** The dot-matrix display shows `BT1`, `BT2`, or `BT3` (and `PAIR` when clearing a bond to pair) on mode switch; Caps Lock LED reflects whichever output (USB, 2.4 GHz, or BLE HOGP) is active.
- **Footprint (0.20):** `.text 58.2 KiB`, `.bss 18.7 KiB` (`battery::ENTRIES` trimmed to 16 on RMK), `.xip 342.8 KiB`, `.xip.rodata 24.8 KiB`; image `0x6c000` bytes (8 KiB under bank A's `0x6e000` limit); `22.6 KiB` free stack before BLE, `10.4 KiB` free stack after full SMP P-256 bonding and GATT discovery.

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
- **Flash clock (M3 0.14, M4 0.5, 2026-11-15; untested on silicon):** the switch to 160 MHz now also moves clock ID 6,
  the flash controller's input clock, from the 24 MHz crystal to the PLL and sets the controller's receive sample
  delay to 2 (`flash::set_input_clock`), as fw 1.13 does: SCLK 80 MHz instead of 12 MHz with the same `BAUDR` 2. Until
  then a miss in XIP cost about 7.5 µs per 32-byte line; expected about 1–1.5 µs. Erase and program commands run at
  80 MHz as well, as the vendor's do. `flash` on the console shows `baudr` and `rx_dly`; `xip` the miss cost
  ([docs/hardware.md](../docs/hardware.md#the-vendors-flash-timing-at-160-mhz-fw-113-static-and-emulated-2026-11-15)).

### Settings storage (M4 0.4)

RMK's own storage (`storage` feature) keeps everything Vial can change: the keymap, macros, combos, forks, tap-hold
(morse) settings, the behaviour timings and the layout options. On the keyboard since 2026-11-14 08:23: the first start
took 2955 ms (8 erases, 1161 writes), a normal start reads the storage in 236 ms, and a key and a tap dance changed in
Vial survived a restart.

- **Where:** the last 32 KiB of the bank the firmware was booted from (bank A: `0x70000`–`0x78000`), 8 sectors, through
  `store::Partition`, a `NorFlash` adapter over `ctrl87_fw::flash` (`READ_SIZE` 1, `WRITE_SIZE` 4, `ERASE_SIZE` 4 KiB).
  The vendor settings and the other bank are never written ([docs/safety.md](../docs/safety.md#flash-writes-by-our-own-firmware-m4-02-on)).
- **Format:** RMK stores every setting as an item of a sequential-storage map (one item per key, about 1160 items with the
  defaults, about 6.5 KB). A Vial change appends an item; when a sector is full, the next one is erased and the live
  items of the oldest sector move on.
- **First start, and whenever RMK's `BUILD_HASH` changes:** RMK erases the partition and writes the default keymap and
  settings (in the emulator: 8 sector erases, 1161 writes, about 62000 reads). Published RMK 0.9 computes `BUILD_HASH`
  from the time at which its own crate was compiled, which reset the storage whenever the `rmk` crate was rebuilt from
  scratch. **Since 2026-11-15 we build RMK 0.9.0 with `patches/rmk-0.9.0.patch`** (`tools/build-firmware.sh` unpacks
  the published crate into `work/rmk-0.9.0`, checks its SHA-256 against `Cargo.lock`, applies the patch;
  `Cargo.toml` `[patch.crates-io]`): `BUILD_HASH` is `RMK_BUILD_HASH` from `.cargo/config.toml`, `0x308d1ad9`, the
  value the keyboard's storage has held since M4 0.4; the build fails without it. Change it to reset the storage on
  purpose (a new RMK storage format). RMK's main branch hashes its commit and features instead, so there every RMK
  update resets the storage. Since M4 0.8, rmk-types 0.4.0 is built the same way, with `patches/rmk-types-0.4.0.patch`
  in `work/rmk-types-0.4.0` (consumer usage `0x183`; its new `ConsumerKey` variant is last, so the storage format of
  every stored key is unchanged).
- **Every start:** RMK checks its valid marker, then reads and decodes every item once before using any (about 22000
  small reads, because the map has no key index and every lookup scans all items; 0.10 caches the page states and
  page pointers only: a key index for all items cost about 23 KB of stack). Reads go through the data cache: every
  write goes through `flash::erase_sector`/`program`, whose read-back leaves the written lines fresh (after an error
  they invalidate the whole range), and the partition's lines are invalidated once at start-up. The valid marker is
  written last when a storage is set up (0.10), so a set-up cut short is redone at the next start.
- **Unreadable storage (0.10):** if the marker or any item cannot be read or decoded, RMK keeps the partition as it is,
  runs with the default keymap and settings, and saves nothing (log `storage: … UNREADABLE, kept: …`, and `keymap`);
  `keymap reset` or VIA's EEPROM reset erases it. Up to 0.9 RMK erased the partition and rebooted, so a decode error
  wiped every Vial setting, and a read error that repeated kept the keyboard from enumerating. Data that is not RMK's
  at all (an erased partition, the old `C87K` records) reads as having no marker and is set up anew. Emulator check:
  `build-firmware.sh` ("an undecodable item kept untouched; no marker set up again").
- **Writes block** (from SRAM): no task runs while the flash erases a sector or programs a page. Since 0.10 the adapter
  yields after each erase and program and every 64 reads, so a compaction (which scans the map for every item it moves)
  no longer holds up the scan, USB and the radio for its whole length, and it waits while the tilt motor runs. The
  storage task, RMK's storage code, sequential-storage and the adapter run from XIP; the task is polled through
  `xip::Cold`. `keymap reset` locks the adapter before it erases, so the storage task cannot write into the erased
  partition before the reboot.
- **Reboot on RISC-V (patch, 2026-11-15):** RMK's `reboot_keyboard` had no RISC-V branch, so it did nothing. The patch
  calls `ctrl87_rmk_reboot` (`src/bin/rmk/main.rs`: USB disconnect, soft reset), so VIA's EEPROM reset and the
  `QK_CLEAR_EEPROM` key (the storage task erases, then reboots),
  and the `Reboot` and `Bootloader` keys now restart the chip. The `Bootloader` key restarts into our firmware, not the
  ROM loader (RMK has no bootloader for this chip).
- **Known RMK 0.9 limit:** the bulk keymap write (`DynamicKeymapSetBuffer`) drops changes when RMK's 4-entry flash queue
  is full (the Vial app sends single keys, which wait for the queue).
- **Console:** `keymap` shows the partition, whether it was unreadable, the flash operations at start-up (erases, writes, reads, time)
  and since then, flash errors, and the CRC-32 of the keymap after start-up (over the postcard encoding of all key
  actions, the old record payload). `keymap reset` erases the partition and reboots: the defaults.
- **Start-up log:** `storage: E sectors erased, W writes, R reads, N errors in T ms; keymap crc C` (plus `; UNREADABLE, …`).

M4 0.2 and 0.3 stored only the keymap, as full snapshots (`C87K` records) in a ring of the same 8 sectors, saved 2 s
after the last change (migrated into RMK's storage from 0.4 to 0.9; the migration is removed in 0.10, as no keyboard
holds such a record any more); RMK's storage did not fit into SRAM then (it made the image about 37 KB larger and needed about
27 KB more stack). With the storage code in XIP, 0.4 uses about 1 KB more SRAM code than 0.3.

## Build and flash

Build (see [tools/README.md](../tools/README.md#open-firmware-build-and-offline-smoke-test-linux)):

```sh
tools/build-firmware.sh m3     # -> work/fwbuild/ctrl87-m3-abin.bin
tools/build-firmware.sh rmk    # -> work/fwbuild/ctrl87-rmk-abin.bin
tools/build-firmware.sh probe  # -> work/fwbuild/ctrl87-probe.bin (RAM only, see above)
```

Writing the image to the keyboard needs the ROM loader and the user's approval for that specific write
([docs/safety.md](../docs/safety.md)). From the vendor firmware, enter the loader with `JP1` (`BOOT` + `RST`). While our firmware
runs, use its `loader` command instead:

```sh
tools/c87-console.py loader                                                                 # only from our firmware
tools/xloader.py write 0x2000 work/fwbuild/ctrl87-rmk-abin.bin --yes --reboot                # into bank A
tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes --reboot      # way back: vendor 1.13
```
