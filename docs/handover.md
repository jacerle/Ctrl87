# Handover: where we are and the next steps

Last updated 2026-11-17, about 05:35. Dated details and evidence are in [analysis-log.md](analysis-log.md), hardware facts
in [hardware.md](hardware.md), the rules and ways back in [safety.md](safety.md), the firmware in
[firmware/README.md](../firmware/README.md). The longer history of this file (plans and status lines up to
2026-11-16 18:30) is in git: `git show a8ac779:docs/handover.md`.

## Where things are now

- **Keyboard: M3 0.18 in bank A** (`0x2000`–`0x31000`, SHA-256 `67cc2d10…0d9`, flashed 2026-11-16 17:58; `.nm`/`.asm`
  in `work/fwbuild/m3-0.18/`). The `kscan` block scans from start-up (`scan gpio` goes back to the GPIO scan until a
  reset); the radio through the vendor dongle is the key output (Fn+5 = USB, Fn+4 = radio, RAM only); idle sleep
  (`power auto`); battery history in RAM; watchdog on (5592 ms); crash record (start 14 at 18:19 on 2026-11-16, alert
  0, no restart since); LEDs off unless the crash alert is set. Cable in since 2026-11-17 05:22 (charging).
- **Bank B: vendor 1.13.** RMK's storage `0x70000`–`0x78000` holds the user's Vial settings (CapsLock = Win, J =
  `TD0`), untouched since RMK 0.4.
- **Battery runs A, B, C are done** (copies `work/console/run-a-…`, `run-b-…`, `run-c-power-auto-kscan-20261116.txt`).
  Over 4087–4122 mV: A (`power off`) −7.1, B (`power auto`, GPIO scan) −5.3, C (`power auto`, `kscan` block) −5.9
  mV/h; idle stretches B −3.8, C −4.1 mV/h at the same voltages. So 99 % `wfi` (B 65 %) did not lower the drain, but
  B (0.10) and C (0.18) also differ in the flash clock (PLL since 0.14), the `kscan` block's own clock, and the radio's
  retries (0.9 against 2.5 per event, environment): analysis-log.md, 2026-11-16 18:42–2026-11-17 05:22.
- **Built, not flashed:**
  - **M3 0.20** (`work/fwbuild/m3-0.20/`, `410a3300…1f10`): 0.19 plus text and fw 1.13's images on the display (`led
    text`, `led image`); all emulator checks pass.
  - M3 0.19 (`work/fwbuild/m3-0.19/`, `d1ca053f…b247`): 0.18 without the `kscan` latency probe; 0.20 includes it.
  - **M4 0.5** (`work/fwbuild/rmk-0.5/ctrl87-rmk-abin.bin`, `e6eda94f…1102`, `0x37000` bytes): RMK with the flash
    clock of M3 0.14.
- **Dongle:** vendor firmware `0x0102`, unchanged, in the PC.
- Builds overwrite `work/fwbuild/ctrl87-<app>-abin.bin`; keep a copy per version in `work/fwbuild/<app>-<version>/`
  (M3 0.10–0.20, RMK 0.5 are there).

## Next steps, in order

Everything on the keyboard needs the user's approval for that action and the cable secured ([AGENTS.md](../AGENTS.md)).

1. **Flash M3 0.20 and test the display** (approval, cable secured):
   `tools/c87-console.py loader`, `tools/xloader.py write 0x2000 work/fwbuild/m3-0.20/ctrl87-m3-abin.bin --yes
   --reboot`, `tools/c87-console.py info crash`; then `led text 0x10 0 0 M3 0.20`, `led text 0 0x10 0 abcd 1234`,
   `led image 0 0x10 0x10 0x10` (ESC), `led image 17 0 0x10 0` (a large 1), `led image 96 1 1 1` (a range error),
   `led off`. Check: upright, centred, nothing off by one, the keys dark. Back to 0.18: write
   `work/fwbuild/m3-0.18/ctrl87-m3-abin.bin` the same way.
2. **Decide what the display should show by itself** (a design choice for the user): for example the battery level
   or the key output (radio/USB) for a few seconds after Fn+4/Fn+5 or a key combination, or the crash alert as text.
   The LED chain costs power on battery, so short and on demand.
3. **The `kscan` key latency against the contact:** needs a logic analyser on a row and a column line (the GPIO
   input registers read all matrix pins 0 while the block scans).
4. **Open, not urgent:**
   - the cause of the morning hang of 2026-11-16 (the crash record will tell next time, below);
   - the one-off USB typing stop at 05:23 on 2026-11-16 after `radio off` (not reproduced);
   - the `kscan` timing fields `+0x08`–`+0x14` (constants in fw 1.13; only by experiment);
   - channel 16's failed first tries on the radio; a distance test with the cable out;
   - the battery scale against a voltmeter (optional);
   - a direct check that a loader session has no watchdog limit (statically answered: none; [analysis-log.md](analysis-log.md)).
5. **Battery life, deferred** (the user, 2026-11-17: not now, but to follow later; details in
   [analysis-log.md](analysis-log.md#open-questions), item 9). The large consumers are probably not the `kscan` block
   or the flash clock (a few % each at most, inference; 65 kHz for `kscan` dropped, fw 1.13 does not use it):
   1. **The 160 MHz PLL runs all the time,** also while the core sleeps. fw 1.13's deeper idle path (`0x1301A750`,
      not followed) writes the regulator mode to the PMU and sets a resume address; that kind of sleep could cut the
      drain several times.
   2. **The radio block between events:** check whether we gate its clock and synthesizer between events or leave
      them on (several mA if on).
   3. **The vendor's way with the matrix in sleep** (inference): the rows as wake-up pins (`0x1303212A`, AON wake
      masks) and no scanning at all.
   First a way to measure current (a USB-C power meter with the cell full, or a multimeter in series with the cell),
   so each variant takes minutes instead of a night; also run C's 1.3 % failed radio events and 1085 ms latency peak
   (B 0.4 %, 151 ms), and compare idle stretches, not the first hours after an unplug (the cell relaxes).
6. **M4 (RMK)** whenever RMK is tried next:
   - flash M4 0.5 as in step 1: the storage must be read without a reset (log `storage: 0 sectors erased, 0
     writes`), the start faster than 0.4's 236 ms, `xip` and `info` (0.4: 29 670 passes/s);
   - from Vial: the `Reboot` and `QK_CLEAR_EEPROM` keys, the tap dance on J, a macro and a combo;
   - whether the battery charges under our firmware;
   - M3's later work is not in RMK yet: the `kscan` block, the idle sleep, the watchdog and crash record, the radio,
     the LEDs and the display;
   - NKRO and consumer usage `0x183` are missing in RMK 0.9 (its `MediaSelect` sends `0xB2`): candidates upstream;
   - the full-speed fallback (RMK's USB stack is built once; it would need a flag that survives the soft reset);
     untested behind a USB 1.1 hub (this PC has none).
   RMK is built with `firmware/patches/rmk-0.9.0.patch`: its storage `BUILD_HASH` is fixed at `0x308d1ad9`, so a new
   image keeps the storage; changing `RMK_BUILD_HASH` in `firmware/.cargo/config.toml` resets it on purpose, `keymap
   reset` erases it ([firmware/README.md](../firmware/README.md#settings-storage-m4-04)).
7. **Radio and dongle, optional:** listen on channels 16/44/68 with the RAM probe on the dongle; the BLE block's clock
   ID and version registers; the vendor's long press on Fn+1–4 (pairing?). **Our own firmware on the dongle is not
   safe** (no known `BOOT` pad, so an image that hangs before its loader entry bricks it; [safety.md](safety.md)).
8. Ideas: decode the vendor functions in layer 1; a released `embassy-usb-synopsys-otg` would let us drop the two
   back-ported DWC2 fixes in `firmware/src/usb.rs`.

## If the keyboard stops

It restarts by itself after 5.6 s (watchdog), or after a power cycle. Then at once `tools/c87-console.py crash` and
the first console lines; name the code addresses with the running version's `.nm` in `work/fwbuild/m3-<version>/`. A
power-off (cable out *and* switch off) loses the record. A red top-left display pixel marks an automatic restart;
dismiss it with Fn+Backspace held 2 s or `crash clear`.

## Ways back and quick start

- **Into the ROM loader** while our firmware runs: `tools/c87-console.py loader`, or unplug, hold Esc and plug in (the
  Esc check runs before the watchdog start and the clock switch). While vendor 1.13 runs: `sudo
  tools/vendor-loader.py` (its HID command `0xF0`; only in wired mode, Fn+5). After a loader entry without a write,
  boot mode 3 stays until a write or a power loss ([safety.md](safety.md)).
- **Write our image:** `tools/xloader.py write 0x2000 work/fwbuild/<app>-<version>/ctrl87-<app>-abin.bin --yes
  --reboot` (reads back and verifies; log in `work/xloader/`).
- **Vendor 1.13:** in the loader, `tools/xloader.py write 0x2000 work/xloader/ff-4k.bin --yes --reboot` (erases bank
  A's first sector, so bank B boots; RMK's storage stays), or `tools/xloader.py restore work/xloader/flash-1.bin
  --range 0x2000:0x78000 --yes --reboot` (also erases RMK's storage). Vendor 1.13's modes: Fn+4 = 2.4 GHz, Fn+5 =
  wired; in 2.4 GHz mode it is not on USB.
- **RMK 0.4 exactly as it was:** `tools/xloader.py restore work/xloader/flash-rmk04.bin --range 0x2000:0x70000 --yes
  --reboot`.
- **The whole flash as delivered:** `work/xloader/flash-1.bin` (`a569e3d7…`); copies in `~/Documents/ctrl87-backup/`.
- **Build:** `tools/build-firmware.sh m3` (or `rmk`); it runs all emulator checks.

## ROM loader through `JP1` (only if no firmware runs)

Case open, clip on `JP1` (green = `GND` pin 2, brown = `RST` pin 3, red = `BOOT` pin 4; the clip is unstable, secure
the cable). **Enter:** twist red with green, then tap brown against them for about 0.3 s: `lsusb` shows `a700:0002
X-Loader`; one session per entry (tap `RST` again for a new one). **Leave:** untwist red, tap brown against green, or
use `--reboot` on the `xloader.py` run after untwisting red. The power switch may not cut the battery: treat the open
board as live; the battery plugs are too tight to pull.

## Equipment wanted

- ~1 kΩ resistors for `RST`/`BOOT`; a 1×6 pin header (2.54 mm) for `JP1` instead of the clip.
- A USB logic analyser (8 channels, 24 MHz, sigrok/PulseView): the `kscan` latency (step 4), the LED and display
  timing.
- A multimeter (the battery scale; clip contact).
