# Handover: where we are and the options for the next step

Last updated 2026-11-13 (evening). This is a snapshot for picking the work up again. The underlying evidence is
in [analysis-log.md](analysis-log.md) and [hardware.md](hardware.md), and the rules are in [safety.md](safety.md).

## Goal of this phase

Get a **verified way back to the vendor firmware** before any custom flashing. The first half is done: the whole
flash, including the bootloader, has been read out through the chip's mask-ROM USB loader (2026-11-13). The second half
is to prove that a dump can be **written back** through the same loader.

## State (2026-11-13, evening)

- **Chip:** NationalChip **Sagitta** (confirmed: the boot ROM's `ID` command returns `Sagitta`). The vendor marking is `RDM8312B4`.
- **Full flash backup:** two identical 1 MiB dumps, `work/xloader/flash-1.bin` and `flash-2.bin` (git-ignored, vendor code).
  SHA-256 `a569e3d76299732ab596aa2806f75627b0f2f226431dc750a504be640a4f9969`. **Keep a copy outside the repo.**
- **Flash layout (from the dump):**
  - `0x0`: bootloader (`BINH`).
  - `0x1000`: `BENV`.
  - `0x2000`: bank A, the factory firmware.
  - `0x78000`: bank B, firmware 1.13 (active).
  - `0xEE000`+: settings.

  See [flash-map.md](flash-map.md).
- **Restore (write-back): not implemented or tested yet.** Until it is, only official firmware via the vendor web driver
  ([safety.md](safety.md)).
- **Tools:**
  - [`tools/xloader-dump.py`](../tools/xloader-dump.py) (`probe`, `dump`; read-only commands only).
  - [`tools/fetch-sagitta-boot.py`](../tools/fetch-sagitta-boot.py) downloads NationalChip's `bootx` v1.13.9 and extracts the RAM loader.
  - The udev rule [`tools/udev/70-ctrl87-xloader.rules`](../tools/udev/70-ctrl87-xloader.rules) is installed on the Linux host.
  - The protocol is in [xloader-protocol.md](xloader-protocol.md).
- **Equipment:** a pogo-pin clip on `JP1` with loose leads: green = `GND` (pin 2), brown = `RST` (pin 3), red = `BOOT`
  (pin 4), white = `TX` (pin 6) to the CP2102 `RXD`. The CP2102 and UART are no longer needed: the app and ROM never print.
  The clip is mechanically unstable in the open case.
- **Battery plugs:** too tight to pull safely. Not needed, because `RST` resets the chip.
- **The power switch may not cut the battery.** With the case open, treat the board as live.
- **Static analysis:**
  - The vendor app: Ghidra project `work/ghidra` (`tools/run-ghidra.sh`).
  - `bootx.exe` and the Sagitta stage 2: `work/ghidra-bootx` (projects `bootx` and `sagitta_s2`). The scratch scripts are in `work/ghidra_scratch/`.

## How to enter and leave the ROM loader

1. Keyboard on USB, case open, clip on `JP1`. Secure the USB cable.
2. **Enter:** twist red (`BOOT`) with green (`GND`), then tap brown (`RST`) against them for ~0.3 s. The LEDs go off, and
   `lsusb` shows `a700:0002 X X-Loader`.
3. Run a tool (each run needs the user's approval). For a new session with the ROM, tap `RST` again with `BOOT` still held.
4. **Leave:** untwist red, then tap brown against green. The keyboard comes back as `36b0:2009` with its settings.

## Options

They are ordered by risk. "Active" means we drive a signal into the keyboard. Per [AGENTS.md](../AGENTS.md),
that needs the user's explicit approval for that specific action.

### A0. Reboot through the factory-reset combo (tested 2026-11-13: does **not** reboot the chip)

- **Steps:** with the keyboard assembled, the USB cable in and wired mode on, hold Fn+Esc for about 5 s. The host kernel log
  (`journalctl -k`) shows whether USB disconnects and re-enumerates, i.e. whether the chip rebooted. If it does,
  repeat with the case open and `tools/uart-listen.py` running.
- **Tells us:** whether a reboot without unplugging the batteries is possible; then the same as A.
- **Risk:** erases the user settings (keymap, lighting, possibly the dongle/Bluetooth pairing). The firmware is
  not touched. A software reset may not run the same path as a power-on (ROM → boot stage), so silence here is
  weaker evidence than A.

### A. Cold-boot listen with the batteries unplugged (skipped)

The battery plugs `PH1`/`PH2` were too tight to pull safely (2026-11-13). C replaces this test.

### B. Measure idle levels (optional now; needs a multimeter)

- **Steps:** with the keyboard running, measure against `GND` (pin 2): `3V3` (pin 1), `RST` (pin 3),
  `BOOT` (pin 4), `RX` (pin 5), `TX` (pin 6).
- **Tells us:** whether `TX`/`RX` are driven or floating, and that the clip makes contact. C and D already showed
  that `RST` is active low and that `BOOT` is asserted by pulling it low.
- **Risk:** negligible. Keep the probe tips from bridging two neighbouring pins, especially pins 1 and 2.

### C. Reset through `RST` (done 2026-11-13: works)

- Shorting `RST` (pin 3) to `GND` (pin 2) for ~0.3 s reboots the SoC. The host sees a USB disconnect and
  re-enumeration about 1 s later. No UART output on pin 5 or pin 6.
- How we did it: a lead on clip pin 2 and a lead on clip pin 3, with free stripped ends. Their ends were tapped together
  away from the board, so nothing could slip onto pin 1. No resistor was at hand; ~1 kΩ in series is still preferable.
  Keep the keyboard idle (a reset during a settings write could corrupt the settings, not the firmware).

### D. Boot with `BOOT` asserted (done 2026-11-13: USB loader)

- `BOOT` (pin 4) twisted to `GND`, then `RST` tapped. The chip enumerates as `a700:0002` "X-Loader" (see
  [hardware.md](hardware.md)). The UART stays silent. Releasing `BOOT` and tapping `RST` returns to the app.
- Nothing has been sent to the loader.

### E. Identify the X-Loader protocol (done 2026-11-13: NationalChip boot ROM)

- `0xA700` is NationalChip's boot-ROM VID. Their tool `bootx` (open source in YodaOS) speaks a bulk-only protocol to
  `a700:0001`. Details and sources are in [hardware.md](hardware.md#jp1-behaviour-confirmed-2026-11-13).
- The vendor web driver uses WebHID only, so it does not use the loader.
- The ROM cannot read flash by itself. A dump needs a RAM program uploaded through the loader.
- Not yet searched: Chinese sites (CSDN, gitee) for `a700:0002` / "X-Loader" and NationalChip's newer documentation.

### F. First contact with the loader (done 2026-11-13: no answer to the LEO framing)

- We sent `bootx`'s old LEO-style `USBC` queries (`0xE0`/`0xE1`) with a first tool, now replaced. The frames were
  accepted, but nothing came back. The Sagitta ROM speaks a different, unframed protocol (see G).

### G. Read the flash through the ROM (done 2026-11-13)

- **G1 `probe`** (18:47): `HELLO`→`HI`, `INFO` = `01 00 FF FF`, `ID` = `Sagitta`. Nothing uploaded.
- **G2 `dump 0 0x100000`** (18:48 and 18:50): NationalChip's RAM loader uploaded; 1 MiB read in ~0.36 s, and the device confirmed
  the CRC. The two runs are identical. Bank B's payload equals the vendor 1.13 file. The keyboard works as before.

### H. Write-back (restore) path (next; offline first)

1. Offline: reconstruct `bootx`'s `dev_process_stage2_cmd_download` (stage-2 `download <offset> <length> …`) and the device side
   (stage 2 `0x1000A5C0`/`0x1000A77A`: probe, unlock, erase, program, CRC check). Add a `restore` mode to `xloader-dump.py`
   with a mandatory read-back verify.
2. Offline: analyse the bootloader (`BINH`, dump `0x0`–`0x1000`) for the bank selection and the `ABIN` checks.
3. With approval: a minimal write test on an erased sector (e.g. inside `0xC99A4`–`0xEE000`), then read back.
4. With approval: a full restore of `flash-1.bin`, then a read-back compare.
- **Risk:** a failed write can leave the app unbootable. The mask-ROM loader is unaffected, so the restore can be retried.

## Recommended equipment

- **~1 kΩ resistors** for `RST`/`BOOT` (preferable to the direct short used so far).
- **1×6 male pin header, 2.54 mm**, pressed (angled) or soldered into `JP1`, for a stable connection without the clip.
  An SMD tactile switch on the `BOOT` footprint is another option.
- **Multimeter** (B; confirms clip contact).
- **USB logic analyser** (8 ch, 24 MHz, sigrok/PulseView): no longer needed for the UART, but useful later (display, LEDs).

## Recommended order

1. Back up `work/xloader/flash-1.bin` outside the repo.
2. **H1/H2** offline.
3. **H3**, then **H4**, each with approval. After H4 passes, update [safety.md](safety.md) to "verified way back".
4. In parallel: continue the static analysis (flash driver, USB base, key-matrix GPIO).
