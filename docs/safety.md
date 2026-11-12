# Safety and recovery

## Current status: no verified recovery path

**Do not flash anything except official vendor firmware through the official web driver**
until this document lists a verified way back.

### What we know

- Official firmware 1.13 is downloadable from the vendor and hash-checked (see [firmware-image.md](firmware-image.md)).
- The CTRL87 updates **in-application** ([update-protocol.md](update-protocol.md)). The
  vendor application itself receives and writes the new image.
- A boot stage occupies flash `0x00000`–`0x02000` (8 KiB). Vendor updates do not touch it.
  **We have no copy of it, and no USB command can read it** (see [flash-map.md](flash-map.md)).
- The image check is CRC-32 only, with no signature. The application does **not** perform that
  check itself — the boot stage does.

### Why replacing the application is risky

If a custom application replaces the vendor one, the vendor OTA receiver is gone. Unless
one of the following holds, we cannot return to the original firmware without opening the
keyboard:

1. Our firmware implements the same OTA receive protocol (`FF 64` / `FF 68` / `FF 70`). Then
   the official web driver can restore the vendor image — **but only if the device still boots
   far enough to run our receiver.**
2. The boot stage has its own recovery mode, e.g. a key held at power-on, or waiting for a
   download when the application CRC is bad. **Unknown, and not determinable from software**,
   because the boot stage is not in any file we have.
3. A hardware path. **Promising (2026-11-01):** the main PCB has an unpopulated 1×6 header labelled
   `3V3 GND RST BOOT RX TX` next to the SoC `RDM8312B4`, plus an unpopulated `BOOT` push-button
   footprint (see [hardware.md](hardware.md)). That points
   to a ROM UART bootloader. If that loader can read flash, we can dump the whole flash,
   including the boot stage, before flashing anything. **Not yet verified**: the protocol is unknown,
   and it is not known whether reading is allowed.

The worst case is an image that passes the CRC check but crashes before USB comes up.
Option 1 does not help then. Only options 2 or 3 do.

## Rules

- Never send vendor commands or firmware to the keyboard without the user's explicit approval for that action.
- Before any write:
  - the USB-C cable must be secured (the connection has dropped out once);
  - use a short, good cable directly to the PC;
  - keep the battery charged;
  - do not touch the keyboard during the transfer.
- Keep `bcdDevice`/version reporting honest in our own images, so the web driver behaves predictably.
- **The power switch may not cut the battery** (observed 2026-11-12: key presses still arrived through the
  2.4 GHz dongle with the switch off and the case open). With the case open, treat the board as live. For
  work on `JP1`, and for a true cold boot, unplug the battery connectors `PH1`/`PH2`: pull on the connector
  body, not the wires, and keep the loose plugs apart and insulated.

## Proposed path to a verified way back

1. **Confirmed open:** the recovery behaviour lives in the boot stage, which no file contains
   and no USB command can read. A guaranteed way back therefore needs a **hardware flash dump**
   (SWD/JTAG/cJTAG on the T-Head core, or reading the NOR chip directly) **before** any custom
   flash. This requires opening the case and finding the debug port.
2. Static analysis of how the vendor app enters the boot stage, if it ever does, and whether
   the boot stage looks at a RAM/flash flag or a GPIO (key) at reset. (Limited: the boot stage
   itself is not available, so this can only find hints from the app side.)
3. Low-risk experiment (needs the user's approval): flash a **vendor image with a trivial
   change**, e.g. a modified USB product string, with recomputed CRCs. The vendor OTA receiver
   stays intact, so the official tool can restore 1.13. This proves we can build images the
   boot stage accepts.
4. Before the first image with our own code: either build in the vendor-compatible OTA
   receiver, or prove a hardware recovery path, preferably both.
