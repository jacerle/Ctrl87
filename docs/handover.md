# Handover: where we are and the options for the next step

Last updated 2026-11-12. This is a snapshot for picking the work up again. The underlying evidence is
in [analysis-log.md](analysis-log.md) and [hardware.md](hardware.md), and the rules are in [safety.md](safety.md).

## Goal of this phase

Get a **verified way back to the vendor firmware** before any custom flashing. That means reading the
boot stage (flash `0x00000`–`0x02000`), or the whole flash, out of the chip. No file and no USB command
contains it ([flash-map.md](flash-map.md)). The most promising route is the unpopulated UART header `JP1`
(`3V3 GND RST BOOT RX TX`) next to the SoC `RDM8312B4`.

## State (2026-11-12)

- **Equipment:** a CP2102 USB-UART module (3.3 V logic, possibly a clone without event-insertion mode) and a
  pogo-pin PCB clip. The clip is mechanically unstable in the open case: the internal cable is tight, and the
  tilt pistons are detached.
- **Adapter verified:** a loopback test (`TXD`↔`RXD`) echoed every byte. The logger is
  [`tools/uart-listen.py`](../tools/uart-listen.py). It is read-only, writes timestamped markers, and
  can sweep baud rates.
- **Passive listen on `JP1` pin 6 (`TX`):** nothing readable at 9600–115200. Only short bursts at USB
  unplug, which are electrical transients.
- **Confirmed statically:** the vendor application never prints. Its printf `FUN_3002f102` is an empty stub,
  and it is the only function that receives format strings. So the silence above is expected.
- **Not yet tested: a true cold boot.** In every run the keyboard kept running on battery; key presses arrived
  through the 2.4 GHz dongle. Plugging USB in did not restart it. Only the boot stage or a ROM loader could
  print at boot, and we have never listened at that moment.
- **The power switch may not cut the battery.** With the case open, treat the board as live (see [safety.md](safety.md)).
- **Tooling:** Ghidra 12.2 with JDK 25 runs on the Linux host ([tools/README.md](../tools/README.md)), via
  `tools/fetch-vendor-firmware.sh` and `tools/run-ghidra.sh --import` (about 20 s).

## Options

They are ordered by risk. "Active" means we drive a signal into the keyboard. Per [AGENTS.md](../AGENTS.md),
that needs the user's explicit approval for that specific action.

### A. Cold-boot listen with the batteries unplugged (passive)

- **Steps:** turn the switch off. Unplug the battery connectors `PH1` and `PH2`: pull on the plug body, not
  the wires, and keep the loose plugs apart and insulated. Connect adapter `GND`→`JP1` pin 2 and
  adapter `RXD`→`JP1` pin 6. Start `tools/uart-listen.py`, enter the marker `usb in`, and plug in the USB cable.
  Repeat with `--sweep`. If the line stays silent, also try pin 5.
- **Tells us:** whether the boot stage or ROM prints anything at power-on, and at which baud rate.
- **Risk:** low and mechanical only: the small battery plugs and their wires. Nothing is sent to the chip.
- **Expectation:** it may well be silent. The app is silent, and the boot stage is unknown.

### B. Measure idle levels (passive; needs a multimeter)

- **Steps:** with the keyboard running, measure against `GND` (pin 2): `3V3` (pin 1), `RST` (pin 3),
  `BOOT` (pin 4), `RX` (pin 5), `TX` (pin 6).
- **Tells us:** whether `RST` and `BOOT` are pulled up or down, i.e. which level asserts them, and whether `TX`/`RX`
  are driven or floating. This is a prerequisite for C and D.
- **Risk:** negligible. Keep the probe tips from bridging two neighbouring pins, especially pins 1 and 2.

### C. Reset through `RST` instead of unplugging the batteries (active)

- **Steps:** only if B shows `RST` ≈ 3.3 V at idle. Then connect `RST` (pin 3) to `GND` (pin 2) for about 0.5 s
  through a **~1 kΩ series resistor**, with the logger running.
- **Tells us:** the same as A, without touching the battery plugs.
- **Risks:** slipping and shorting pin 1 (`3V3`) to pin 2 (`GND`); the LDO `LD1117` is current-limited and
  probably survives a brief short. If the silkscreen is wrong and pin 3 is a driven output, the resistor
  limits the current to ≈ 3 mA. A reset during a settings write could corrupt the settings (not the firmware);
  keep the keyboard idle. **Needs approval.**

### D. Boot with `BOOT` asserted (active; this is the real goal)

- **Steps:** use the polarity found in B. Hold `BOOT` at its active level, through a ~1 kΩ resistor, while doing A or C.
  Listen on `TX`. If the chip answers or prints a prompt, identify the loader. A candidate is a NationalChip
  "gxdl"-style serial loader ([hardware.md](hardware.md)). Any **transmit** to the chip is a further,
  separate approval step.
- **Tells us:** whether a ROM UART loader exists, what protocol it speaks, and whether it can read flash. If it can read flash,
  this is the way to dump the boot stage.
- **Risk:** low for listening only. Transmitting is unknown until the protocol is understood. **Needs approval.**

## Recommended equipment

- **Multimeter** (needed for B, and before C/D).
- **USB logic analyser** (8 ch, 24 MHz, sigrok/PulseView). It shows the real waveform and baud rate on all
  `JP1` pins at once, so we no longer have to guess with the CP2102.
- **1×6 male pin header, 2.54 mm**, pressed (angled) or soldered into `JP1`, for a stable connection without the clip.
- A few **1 kΩ resistors** for C/D.

## Recommended order

1. **A** now, if you are comfortable unplugging the battery plugs. Otherwise wait for the multimeter and do **B** first.
2. **B** once a multimeter is available.
3. **C** if useful, then **D**. Each needs explicit approval.
4. In parallel, with no hardware: continue the static analysis in Ghidra (open questions in
   [analysis-log.md](analysis-log.md): flash driver, USB base, key-matrix GPIO).
