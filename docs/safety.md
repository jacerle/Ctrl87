# Safety and recovery

## Current status: full flash backup exists; write-back not yet tested

**2026-11-13:** the whole 1 MiB flash, including the bootloader, was read twice through the mask-ROM USB loader
(`JP1` `BOOT` + `RST`, [xloader-protocol.md](xloader-protocol.md)). The two dumps are identical (SHA-256
`a569e3d7…4f9969`). The loader is in mask ROM, so flash content cannot break it. The same NationalChip RAM loader can also
write flash (`download`), so a full restore is very likely possible. **It is not yet tested by us.**

**Until a restore has been tested, do not flash anything except official vendor firmware through the official web driver.**
Keep copies of `work/xloader/flash-1.bin` outside the repo (it contains vendor code, so it must not be committed).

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
3. A hardware path. **Read path verified (2026-11-13):** the unpopulated header `JP1`
   (`3V3 GND RST BOOT RX TX`) next to the SoC `RDM8312B4` (see [hardware.md](hardware.md)) works as follows.
   Holding `BOOT` at `GND` while tapping `RST` to `GND` starts a **USB loader** ("X-Loader", `a700:0002`, vendor-specific
   bulk interface). Releasing `BOOT` and tapping `RST` again returns to the vendor app unchanged. It is in mask ROM or the
   boot stage. VID `0xA700` is NationalChip's boot-ROM VID, so it is very likely in **mask ROM**. It then survives any flash
   content, and it is the recovery path we need. **Not yet verified:** that our chip speaks the known `bootx` protocol,
   and that it accepts an uploaded RAM program (needed for both dumping and rewriting flash).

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
  2.4 GHz dongle with the switch off and the case open). With the case open, treat the board as live. The
  battery plugs `PH1`/`PH2` are very tight, so do not force them. To reboot the chip, short `JP1` `RST` (pin 3) to
  `GND` (pin 2) briefly instead (confirmed 2026-11-13). Make the contact between loose lead ends away from the board,
  so nothing can slip onto `3V3` (pin 1). A ~1 kΩ series resistor is preferable.

## Proposed path to a verified way back

1. **Confirmed open:** the recovery behaviour lives in the boot stage, which no file contains
   and no USB command to the app can read. A guaranteed way back therefore needs a **flash dump**
   **before** any custom flash. The best candidate is now the `JP1` USB loader (point 3 above). Next, identify
   its protocol, offline first. Any transfer to it needs the user's approval for that specific action.
2. Static analysis of how the vendor app enters the boot stage, if it ever does, and whether
   the boot stage looks at a RAM/flash flag or a GPIO (key) at reset. (Limited: the boot stage
   itself is not available, so this can only find hints from the app side.)
3. Low-risk experiment (needs the user's approval): flash a **vendor image with a trivial
   change**, e.g. a modified USB product string, with recomputed CRCs. The vendor OTA receiver
   stays intact, so the official tool can restore 1.13. This proves we can build images the
   boot stage accepts.
4. Before the first image with our own code: either build in the vendor-compatible OTA
   receiver, or prove a hardware recovery path, preferably both.
