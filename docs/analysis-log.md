# Analysis log

## 2026-10-31 – first look (read-only)

- USB identity read from Windows: `36B0:2009`, product `Ctrl 87`, three HID interfaces.
- Downloaded the vendor web-driver bundle and found the device table, update files and protocols.
- Downloaded keyboard firmware 1.13 and dongle firmware 1.05. Strings show RT-Thread, NimBLE
  ("Apus NimBLE"), SmartRF 2.4G, and project path `apps/RDM8312B4_C87`.
- The keyboard stopped responding to key presses once. Re-seating the USB-C plug **on the
  keyboard side** fixed it. The user later found a 3-minute sleep setting and a wake problem,
  which firmware 1.13 appears to fix.

## 2026-11-01 – image format, update protocol, Ghidra

- ABIN header decoded:
  - payload CRC-32 and header CRC-32 confirmed;
  - load address `0x10002000`;
  - no signature.
- Corrected an earlier assumption. The CTRL87 updates **in-application** (keyboard-8k
  protocol `FF 64`/`FF 68`/`FF 70`), not through the `0x33FF` IAP bootloader. That one is used by other products.
- Ghidra 12.2 headless setup:
  - payload imported at `0x10002000`;
  - byte-mapped alias at `0x30002000`;
  - SRAM at `0x20000000`.
- Reset handler found at `0x10002140`:
  - `gp = 0x2000E1A0`, `sp = 0x20027EC0`;
  - CLIC mode;
  - `mtvt = 0x10002000`;
  - executes `th.icache.iall`, so the core is a T-Head XuanTie.
- `lui` survey: frequent bases at `0xA02…`, `0xB0…`–`0xB5…`, `0xE000…`/`0xE080…`, `0xF000…`, and rodata at `0x1304…`–`0x1305…`.
- **USB controller is Synopsys DWC2** (`GSNPSID` checks `0x4F54300A`/`0x4F54430A`, `GRSTCTL` soft-reset sequence).

## 2026-11-01 (cont.) – step 1: where does an update get written?

Goal: find where the vendor app writes a new image, and what the boot stage checks.

- Decompiled the flash driver. The low-level NOR primitives are at image offset `0x3B98`
  (erase+program) and `0x39F6` (read). The wrappers are `FUN_10024cde`/`FUN_1001a656`
  (program) and `FUN_10023b22` (read).
- **Exhaustively xref'd the erase/program primitive. Every resolved caller writes only to the
  config region `0xEE000`–`0xFD000`:**
  - `0xEE000`–`0xF0000`: EasyFlash KV store (settings).
  - `0xF0000+`: 64-byte append-log records (keymap/per-key config).
  - `0xFA000`: `AA 55` config block. `0xFD000`: lighting/profile records.
- **No caller programs the ~334 KiB image region.** So the app does not stage/write the image
  with a primitive reachable by direct xref.
- **The app never validates the ABIN image.** The `"ABIN"` magic constant `0x4E494241` is
  absent from the image, and no header-CRC code was found. The boot stage must do that check.
- **No flash read-out command exists** in the vendor HID protocol (version query returns small
  fixed buffers only).
- Documented the flash map in [flash-map.md](flash-map.md).

**Conclusion (important):** the recovery behaviour lives in the **boot stage** (flash
`0x00000`–`0x02000`), which is in no file we have and cannot be read over USB. A guaranteed way
back to stock therefore needs a **hardware flash dump before any custom flashing**. Updated
[safety.md](safety.md) accordingly.

## 2026-11-01 (cont.) – quick-start card and a PCB photo

- Quick-start card: Fn+Shift+I opens the web driver. Fn+(marked key) toggles "key input
  mapping". There is no bootloader or recovery combo. The URL is referenced from the key handler `FUN_10007fca`.
- A frame from a third-party review video shows a diode matrix, per-key LEDs, an FPC cable to
  another board, a 2×5 pin header, and four round pads that may be test points. See
  [hardware.md](hardware.md). The frame is not stored in the repo, for copyright reasons.
- The case is not open yet. The user needs a Phillips screwdriver of about size PH0–PH2.

## 2026-11-01 (cont.) – full-resolution PCB photos

- Read the 1×6 header next to the QFN: `3V3 GND RST BOOT RX TX` (RST/BOOT medium confidence). It is a
  UART ISP header, not SWD/JTAG.
- The SOP-8 `U4` is a DC-DC converter (3.3 µH inductor `L5`), not flash.
- QFN marking is still unreadable. Retakes requested.
- Planned next probe (read-only): passive UART listen on the board's TX at power-on.

## 2026-11-01 (cont.) – phone photos: chip identified

- **SoC marking: `RDM8312B4`** (`U2`), lot `N26MAY26`. It matches the firmware path `apps/RDM8312B4_C87`.
- 24.000 MHz crystal `Y1`, and an `RF1` label at the board edge (antenna feed?).
- Header `JP1` labels confirmed: `3V3 GND RST BOOT RX TX`. There is also an **unpopulated `BOOT` button footprint**.
- USB/power daughterboard: USB-C, FPC `CON1`, motor connectors `M1`/`M2`, and two battery connectors
  `PH1`/`PH2` (`B- N B+`). Battery: 2 × 4000 mAh.

## 2026-11-12 – feature wishlist

- Wrote down the features we want in [wishlist.md](wishlist.md). These include battery reporting and charge
  limiting, tilt protection, display and lighting, and the wireless modes. Each item notes the hardware facts it depends on.
- Hypothesis: no USB-PD controller has been seen on the daughterboard, so the port should draw only
  5 V from any compliant USB-C charger. Not checked yet (CC resistors).
- Many wishlist items depend on the radio. RMK supports BLE only on chips with a usable BLE
  controller, and the `RDM8312B4` is not one of them. A wired-only first version is likely.

## 2026-11-12 – UART probe equipment

- A CP2102 USB-UART module and a pogo-pin PCB clip arrived for the passive listen on `JP1`.
- Added [tools/uart-listen.py](../tools/uart-listen.py). It is a read-only serial logger that can sweep baud rates.
- The development host is now Linux (Fedora Atomic). The `cp210x` driver is built in.
- First passive listen (GND + `JP1` pin 6 `TX` → adapter RXD, 115200 baud, three runs with power cycles):
  **0 bytes**. Two later runs (pin assignment unclear) also gave 0 bytes. Caveat: the logger did not
  yet set `INPCK`. Without it, the Linux `cp210x` driver does not enable event mode, so breaks and
  framing-error bytes are dropped. "No transitions at all" is therefore likely, but not proven.
  The logger now sets `INPCK` and prints the driver's frame/overrun/parity/brk counters. (`cp210x` does
  not count ordinary received bytes.)
- Loopback test (adapter `TXD`↔`RXD` jumpered, keyboard not connected, 115200 baud): all bytes echoed
  back. The adapter, driver and logger work, so the silence comes from the keyboard side. Not yet
  determined whether the cause is bad clip contact, the wrong pin, or a vendor firmware that does not print.
- After rewiring (adapter RXD → `JP1` pin 6), one run caught a short burst: 8 bytes in ~150 ms
  (`00 00 00 ff 00 dd 00 fc`). The `00` bytes came about every 38 ms, with no framing errors counted. The user's
  action at that moment is unknown, so this may be a power-on glitch, clip contact, or data at another baud
  rate. The logger now supports timestamped markers (Enter) so that events can be correlated.
- Controlled run with markers: **nothing at power-on**. About 3 s after the `off` marker, i.e. at
  **power-off**, came the same pattern: `00 fe 00 ff 00 fc 00 fe 00 90`, a `00`+byte pair every ~37 ms.
  A second power-on also gave nothing. Hypothesis: each pair is one character at a **lower** baud rate
  (at 115200, a long start bit reads as `00`, and the rest of the character as a second byte), sent
  as the supply decays or at shutdown. Next step: repeat at lower rates. Note: cheap (possibly
  counterfeit) CP2102s lack event-insertion mode, so the driver's framing counters may stay at 0 on this module.
- Sweep 57600/38400/19200/9600, with one power cycle per rate:
  - 57600: one dense ~16 ms burst of ~60 unreadable bytes about 3.4 s after power-on (the user was
    adjusting the clip during this run), plus the familiar `00`-pair pattern twice (once with the marker `av`).
  - 38400, 19200, 9600: **nothing at all**, not even at power-off.

  That **weakens the "lower baud rate" hypothesis**. A real character at those rates would have shown up. The bursts are more
  likely electrical transients or clip contact. So far there is **no evidence that the vendor firmware
  prints anything** on `JP1` TX. The clip setup is mechanically unstable (tight internal cable, tilt
  pistons detached), so results are not yet trustworthy.
- **Important correction (power state):** in all runs the keyboard was "powered on" by plugging USB
  into the same PC, with the batteries connected and the power switch off (the switch is not reachable
  with the case open this way). The keyboard enumerated on USB only once (19:24:30, while the CP2102 was not
  wired to the clip). Yet the user saw key presses arrive in the terminal during the wired runs. They came
  through the **2.4 GHz dongle** (`36b0:2002`, plugged in all day), not the cable. Conclusions:
  - The SoC **was running** with the CP2102 wired to `JP1` pin 6 and GND. The clip did not hold it in reset.
  - **No UART output during normal operation, including key presses** (at 115200; at 57600 only
    unreadable bursts). The vendor firmware is probably silent on this pin at runtime (still a hypothesis).
  - We have probably **never captured a cold boot**. The keyboard seems to keep running on battery with
    the switch off and/or disconnected, so plugging USB in likely only starts charging. Whether there is a
    boot banner is still unknown. A true power-on needs the batteries disconnected (`PH1`/`PH2`) and power from USB only.
  - The `00`-pair bursts at unplug are probably transients from the charger or rail.
- Planned next: a stable connection (a pin header pressed or soldered into `JP1`) and a cheap logic analyser
  (sigrok/PulseView) to see the real waveform on the pins. A multimeter is needed to measure idle levels
  (TX driven or floating, BOOT polarity) before any active BOOT/RST experiment.

## 2026-11-12 (cont.) – Ghidra on Linux: why `JP1` is silent

- Moved the static analysis to the Linux host: `tools/fetch-vendor-firmware.sh`, `tools/run-ghidra.sh`,
  Ghidra 12.2 + Temurin JDK 25 (both SHA-256-checked).
- **The vendor app's printf is an empty stub** (`FUN_3002f102`: spills the varargs and returns 0). It
  is the only function that receives format strings (70 call sites, found with the new `C87FormatCallees.java`).
  This includes the boot banner in `main` (`0x3002c602`) and the CPU exception dump. No baud-rate
  constants were found. **Conclusion: the app never prints on the UART.** That explains the silent `JP1` TX. The
  bursts at USB unplug are electrical, not data. A cold-boot listen can therefore only show output from the
  boot stage or a ROM loader, which run before the app.
- Evaluated "REA" (`morluto/rea`, MCP bridge to Ghidra/Hopper). It is not usable here: its docs say raw
  RISC-V images and raw flash load profiles are not supported, and its RISC-V lane accepts only ELF with known ISA
  extensions (not XThead). The link the user found (`NabilRFG12/Reverse-Engineer-anything`) is an unofficial copy.
- Found a fourth flash view at `0x4D000000` (calls `0x4D00xxxx` = function entries at `0x3000xxxx`).
  Added it to `C87Setup.java`; `main`'s clock-query calls now decompile.

## Open questions

Highest priority first:

1. **Boot stage:** dump flash `0x00000`–`0x02000` via hardware (debug port or NOR chip) to learn
   the recovery path and the exact ABIN header checks. This is now the top blocker for reversibility.
2. **Debug port:** is JTAG/cJTAG/SWD exposed on the PCB? (Needs the case opened.) Which probe?
   `JP1` is a UART header (`3V3 GND RST BOOT RX TX`), and the app prints nothing on it. Next: does the
   chip talk on `JP1` with `BOOT` held at reset? First measure `BOOT`'s idle level (multimeter), then
   wire the pin; that is an active experiment that needs approval.
3. **Flash:** total size and the exact low-level NOR erase/program register sequence (the
   primitives call into code we mapped at image offset `0x3B98`/`0x39F6`; trace their register use).
4. **USB:** DWC2 base address, high speed vs full speed, PHY, FIFO configuration.
5. **Key matrix:** GPIO block, and which pins are rows and columns.
6. **Peripherals:** GPIO, pinmux, clocks/reset, timers, UART console, SPI/I2C for the display and LEDs, tilt-motor driver.
7. **Chip identity:** the exact NationalChip part. Read the package marking.
8. **Ghidra:** add a SLEIGH language for the T-Head XThead custom-0 instructions (now `custom0*`).
9. **Wishlist-driven hardware questions** (see [wishlist.md](wishlist.md)):
   - Charger IC (is `U5` `LP5314` the charger?). Can the SoC enable or disable charging, and read a charge-status pin?
   - Battery voltage sensing: which ADC channel, and the divider ratio. Is the NTC (`N` pin) wired to the SoC or only to the charger?
   - CC pull-down resistors on the USB-C port.
   - Tilt mechanism: end-stop switches, a position sensor, or motor current sensing?
   - The display driver and bus, the per-key LED type, and how the Esc LED is driven.
   - Radio: can BLE and 2.4 GHz be driven without the vendor's proprietary stacks?
