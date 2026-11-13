# Handover: where we are and the options for the next step

Last updated 2026-11-13, night (end of the third session that day). This is a snapshot for picking the work up
again. The underlying evidence is in [analysis-log.md](analysis-log.md) and [hardware.md](hardware.md), and the rules are in
[safety.md](safety.md).

## Goal of this phase

Done: a **verified way back to the vendor firmware** (the whole flash is backed up, writes and restores through the mask-ROM
loader are tested, and an image we built has booted from bank A), and the static analysis needed to **plan a first minimal own
firmware**. The plan is in [firmware-plan.md](firmware-plan.md): a wired USB keyboard only, in bank A, with vendor 1.13 kept in
bank B as the fallback.

The current phase: **our own firmware**. M1 (USB enumeration at full speed) works on the keyboard (2026-11-13). The **M2 diag**
build is written: M2 matrix scan, M1b as a console command, and a soft reset and a test for entering the ROM loader without
the clip. It has not run on the keyboard yet.

## Results of the 2026-11-13 night session (all offline)

- **Soft reset and boot mode** ([hardware.md](hardware.md#reset-and-boot-mode-fw-113-2026-11-13-night)):
  - The vendor resets the chip through CSR `0x7E1` (bits 1:0 = `10`), after writing 3 to `0xB0700008`. That register survives
    the reset; NationalChip's stage 2 clears it after programming, and `bootx`'s changelog calls it `boot_mode`.
  - **Hypothesis: boot mode 3 starts the ROM USB loader without `BOOT`.** That would make the flash loop clip-free.
- **The 160 MHz sequence in full** ([hardware.md](hardware.md#the-switch-to-160-mhz-in-detail-fw-113-2026-11-13-night)):
  PMU voltage functions and eFuse trims, the regulator change in `wfi`, PLL, dividers and glitch-free source switching.
- **M2 diag firmware** ([firmware/README.md](../firmware/README.md)): built (40 KiB), passes the emulator smoke test, and
  was reviewed independently. Host tool: [`tools/c87-console.py`](../tools/c87-console.py).

## Next session: plan

The keyboard runs vendor 1.13 from bank B; the flash matches the backup except the app's own settings records. The `JP1`
leads stay connected (the user's choice) until there is a USB-only way to flash.

**Quick start:** as before. Check the Ghidra language (`tools/ghidra-thead/install.sh` if
`riscv.thead.sla` is missing), then use `tools/run-ghidra.sh` with `C87Decompile.java`, `C87Xrefs.java`, `C87CallArgs.java`
(constant arguments at call sites) and `C87PeriphRefs.java` (peripheral addresses per function).

**Test the M2 diag build** (each step needs the user's approval; secure the cable first). While our firmware runs, the
CTRL87 types only through our layer 0, so keep another input device at hand.

1. ROM loader (`BOOT` + `RST`), then `tools/xloader.py write 0x2000 work/fwbuild/ctrl87-fw-abin.bin --yes`. Release `BOOT`,
   tap `RST`. Expect `1209:0001` "CTRL87 M2 diag (test)" with a HID keyboard and a `ttyACM` port.
2. Read-only: `tools/c87-console.py info efuse scan`. The first line shows the pull calibration.
3. **M2:** `tools/c87-console.py "hid off"`, then `tools/c87-console.py --log 30` while pressing keys in each row. The log
   shows the key index and which drive direction saw it. Then `hid on` and type into a text editor.
4. Read-only: `tools/c87-console.py --dump work/rom/rom.bin rom` (mask ROM, stays in `work/`). The ROM code would show how
   it reads `0xB0700008`.
5. **M1b:** `tools/c87-console.py hs`. Expect a disconnect, then `new high-speed USB device` in the kernel log, and the
   `hs:` log line on the console. If it hangs: tap `RST` (the firmware starts at 24 MHz again).
6. `tools/c87-console.py reboot`: expect a re-enumeration as `1209:0001` without touching `JP1`.
7. Last, `tools/c87-console.py loader`. Two outcomes:
   - `a700:0002` appears: the hypothesis holds. Run the way back below, which runs a `download` and so clears the boot mode.
   - Our firmware comes back instead: run `info` to see whether `0xB0700008` kept the 3.
8. **Way back:** in the ROM loader, `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes`, then
   tap `RST`. If the loader comes back after `RST`, the boot mode is still set. A successful `download` clears it, for
   example a rewrite of the erased sector `0xD0000` with `0xFF` (see [safety.md](safety.md)).

Then: **M3** (full keymap with the Fn layer). If step 7 works, also add stage 2's `reboot` to `xloader.py`, so that a whole
flash cycle needs no clip.

Optional, independent: the `kscan` register layout, the LED data format on the IODMA stream, the display interface.

Record findings in [hardware.md](hardware.md) and [analysis-log.md](analysis-log.md) as usual, confirmed versus hypothesis.

## State (end of 2026-11-13)

- **Chip:** NationalChip **Sagitta** (confirmed: the boot ROM's `ID` command returns `Sagitta`). The vendor marking is `RDM8312B4`.
- **Full flash backup:** two identical 1 MiB dumps, `work/xloader/flash-1.bin` and `flash-2.bin` (git-ignored, vendor code).
  SHA-256 `a569e3d76299732ab596aa2806f75627b0f2f226431dc750a504be640a4f9969`. A copy is in `~/Documents/ctrl87-backup/`.
- **Flash layout (from the dump):**
  - `0x0`: bootloader (`BINH`).
  - `0x1000`: `BENV`.
  - `0x2000`: bank A, the factory firmware.
  - `0x78000`: bank B, firmware 1.13 (active).
  - `0xEE000`+: settings.

  See [flash-map.md](flash-map.md), which now also describes the bootloader's boot flow.
- **Bootloader (H2, done offline):** checks only `ABIN` magic, header CRC and payload CRC (no chip ID, no signature), boots the
  valid bank with the higher `bin_boot_ver`, and has no recovery mode. It hangs if `BENV` or both banks are invalid.
- **Write path (H1, done offline):** stage-2 `download` erases every 4 KiB sector the range touches, then programs, then
  checks a CRC of the received data. It does not read back. See [xloader-protocol.md](xloader-protocol.md#flash-write-stage-2-download).
- **Restore (write-back): tested on the keyboard (2026-11-13): one sector (H3/H4) and a whole bank in both directions (I).** Restoring any region from the backup is
  `tools/xloader.py restore work/xloader/flash-1.bin [--range …]` in the ROM loader ([safety.md](safety.md)).
- **Tools:**
  - [`tools/xloader.py`](../tools/xloader.py) (renamed from `xloader-dump.py`): `probe`, `dump`, `write`, `restore`.
    `write` and `restore` accept only 4 KiB-aligned ranges, refuse `0x0`–`0x2000` without `--allow-boot-area`, ask for
    confirmation unless `--yes`, and read the range back and compare. `restore` rewrites only the sectors that differ.
  - [`tools/test_xloader.py`](../tools/test_xloader.py): offline tests against a simulated stage 2.
  - [`tools/rv-disasm.sh`](../tools/rv-disasm.sh): GNU objdump with the XThead extensions, in podman (a second opinion next
    to Ghidra; it does not know the P instructions).
  - [`tools/fetch-sagitta-boot.py`](../tools/fetch-sagitta-boot.py) downloads NationalChip's `bootx` v1.13.9 and extracts the RAM loader.
  - The udev rule [`tools/udev/70-ctrl87-xloader.rules`](../tools/udev/70-ctrl87-xloader.rules) is installed on the Linux host.
- **Memory layout:** the app's first `0xC1E0` bytes run from SRAM (`0x3000xxxx`), the rest from flash at `0x13002000`+, which
  the app remaps to its bank (unit at `0xF0200000`). The Ghidra project `work/ghidra` was re-imported with this layout
  (2026-11-13). Code addresses in older notes come from the old project (`work/ghidra-v1-payload`); convert them as described
  in [hardware.md](hardware.md#memory-map).
- **`tools/abin.py`:** checks and builds `ABIN` images like the bootloader sees them, and predicts the boot bank.
- **Hardware found by static analysis (2026-11-13):**
  - Key matrix: hardware key-scan block at `0xB0800000`, **7 rows × 16 columns**. The pins are listed in
    [hardware.md](hardware.md#key-matrix-from-the-apps-kscan-configuration-fw-113).
  - Pinmux at `0xB0900000`/`0xB0910000`.
  - USB DWC2 at `0xB2000000`.
- **Equipment:** a pogo-pin clip on `JP1` with loose leads: green = `GND` (pin 2), brown = `RST` (pin 3), red = `BOOT`
  (pin 4), white = `TX` (pin 6) to the CP2102 `RXD`. The CP2102 and UART are no longer needed: the app and ROM never print.
  The clip is mechanically unstable in the open case.
- **Battery plugs:** too tight to pull safely. Not needed, because `RST` resets the chip.
- **The power switch may not cut the battery.** With the case open, treat the board as live.
- **Static analysis:**
  - The vendor app: Ghidra project `work/ghidra` (`tools/run-ghidra.sh`), with the language `RISCV:LE:32:thead`
    ([tools/ghidra-thead](../tools/ghidra-thead/README.md); install once with `tools/ghidra-thead/install.sh`). It decodes the
    T-Head and P instructions with semantics, so the decompiler output is usable. 1562 functions.
  - `bootx.exe` and the Sagitta stage 2: `work/ghidra-bootx` (projects `bootx` and `sagitta_s2`). The scratch scripts are in `work/ghidra_scratch/`.
  - XThead-aware disassembly: `work/out/s2.asm` (stage 2 at `0x10002800`), `work/out/binh.asm` (bootloader at `0x10000000`),
    `work/out/bankB_hdr_at_10002000.asm` (1.13 with its header at `0x10002000`).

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

### H. Write-back (restore) path

1. **Done offline (2026-11-13):** host side `dev_process_stage2_cmd_download` and device side `0x1000AF2C` reconstructed
   ([xloader-protocol.md](xloader-protocol.md#flash-write-stage-2-download)). (`0x1000A5C0`/`0x1000A77A` turned out to be
   `serialdown`.) `write` and `restore` added to [`tools/xloader.py`](../tools/xloader.py), with read-back verification.
2. **Done offline (2026-11-13):** bootloader analysed ([flash-map.md](flash-map.md#boot-flow-bootloader-binh-confirmed-by-disassembly-2026-11-13)).
3. **Done 2026-11-13 19:43 (approved): write test on one erased sector.** `0xD0000`–`0xD1000` lies in the erased gap after
   bank B (`0xC99A4`–`0xEE000`). Nothing reads it, and an OTA into bank B would erase it first.
   ```sh
   python3 -c "import sys; sys.stdout.buffer.write(b'CTRL87 write test 2026-11-13\n'.ljust(256, b'.') * 16)" > work/xloader/test-4k.bin
   tools/xloader.py write 0xD0000 work/xloader/test-4k.bin --yes
   ```
   Result: `download OK` (erase + program in 44 ms), `verify OK`. The keyboard then booted normally as `36b0:2009`, fw 1.13.
4. **Done 2026-11-13 19:45 (approved): restore that sector from the backup.**
   ```sh
   tools/xloader.py restore work/xloader/flash-1.bin --range 0xD0000:0xD1000 --yes
   ```
   Result: one differing sector found at `0xD0000`, rewritten and verified. A full dump at 19:46
   (`work/xloader/flash-3-after-h4.bin`) matches the backup except one 64-byte settings record that the app appended at
   `0xF0040` (bytes that were `0xFF` before).
5. Optional later: a `restore` of the whole image without `--range`. It rewrites only differing sectors. Any changes to the
   settings since 2026-11-13 18:50 are reverted, so look at the listed runs first (run without `--yes`, or `dump` and diff).
- **Risk:** a failed write leaves the written range erased or half-written. Neither test touches the bootloader, `BENV` or a
  bank, so the keyboard still boots. The mask-ROM loader is unaffected, so any write can be retried.

### I. First own image: 1.13 with a changed USB product string, in bank A (done 2026-11-13 20:01: boots)

- Image: `work/xloader/c87-0113-dev-bankA.bin` = vendor 1.13 with iProduct `"Ctrl 87"` → `"C87-dev"`, `bin_boot_ver` 2, CRCs
  recomputed, padded to `0x52000` bytes. Rebuild with
  `tools/abin.py build work/fw/c87_keyboard_0113.bin work/xloader/c87-0113-dev-bankA.bin --boot-ver 2 --replace "Ctrl 87=C87-dev" --pad 0x1000`.
  `tools/abin.py select work/xloader/flash-1.bin --bank-a work/xloader/c87-0113-dev-bankA.bin` predicts that bank A boots.
- Write (in the ROM loader; overwrites the factory image in bank A, which is in the backup):
  `tools/xloader.py write 0x2000 work/xloader/c87-0113-dev-bankA.bin --yes`
- Expected: after leaving the loader, `lsusb -v -d 36b0:2009` / the kernel log shows `Product: C87-dev`, and the keyboard
  works as before. Bank B (1.13) is untouched. Settings are shared, and the firmware is the same.
- It proves: a whole-bank write, an image we built passes the bootloader, the bank choice by `bin_boot_ver`, and the app's
  remap for bank A.
- Way back: `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes` puts the factory image (version 0)
  back in bank A, so bank B (version 1) boots again.
- If the image hung (it should not), the same restore applies. If its CRC were wrong, the bootloader would simply boot bank B.
- **Result:** written and verified in 2.5 s. After the reset, the kernel log showed `Product: C87-dev`, and the keyboard works.
  Then (20:03) the way back was run: bank A was restored from the backup and verified, and the keyboard boots vendor 1.13 from
  bank B again (`Product: Ctrl 87`). **The flash is back to the backup state**, apart from the app's own settings records.

## Recommended equipment

- **~1 kΩ resistors** for `RST`/`BOOT` (preferable to the direct short used so far).
- **1×6 male pin header, 2.54 mm**, pressed (angled) or soldered into `JP1`, for a stable connection without the clip.
  An SMD tactile switch on the `BOOT` footprint is another option.
- **Multimeter** (B; confirms clip contact).
- **USB logic analyser** (8 ch, 24 MHz, sigrok/PulseView): no longer needed for the UART, but useful later (display, LEDs).

## Recommended order

1. ~~Back up `work/xloader/flash-1.bin` outside the repo.~~ Done (`~/Documents/ctrl87-backup/`).
2. ~~**H1/H2** offline.~~ Done.
3. ~~**H3**, then **H4**.~~ Done; [safety.md](safety.md) now says "verified way back".
4. ~~Re-import the app in Ghidra; trace the bank remap.~~ Done.
5. ~~**I** (first own image in bank A).~~ Done; it boots.
6. ~~SLEIGH extension for XThead; USB base; key-matrix pins.~~ Done (2026-11-13).
7. ~~Keymap, GPIO, USB init, clocks; firmware plan.~~ Done (2026-11-13 evening).
8. ~~M2 diag firmware (M2, M1b command, reset/boot-mode test).~~ Written 2026-11-13 night.
9. Next: see [Next session: plan](#next-session-plan) at the top.
