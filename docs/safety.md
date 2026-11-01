# Safety and recovery

## Current status: no verified recovery path

**Do not flash anything except official vendor firmware through the official web driver**
until this document lists a verified way back.

### What we know

- Official firmware 1.13 is downloadable from the vendor and hash-checked (see [firmware-image.md](firmware-image.md)).
- The CTRL87 updates **in-application** ([update-protocol.md](update-protocol.md)). The
  vendor application itself receives and writes the new image.
- A boot stage probably occupies flash `0x10000000`–`0x10001FFF`. Vendor updates do not
  touch it. We have no copy of it, and the USB protocols we know of cannot read it.
- The image check is CRC-32 only, with no signature.

### Why replacing the application is risky

If a custom application replaces the vendor one, the vendor OTA receiver is gone. Unless
one of the following holds, we cannot return to the original firmware without opening the
keyboard:

1. Our firmware implements the same OTA receive protocol (`FF 64` / `FF 68` / `FF 70`). Then
   the official web driver can restore the vendor image.
2. The boot stage has its own recovery mode, e.g. a key held at power-on, or waiting for a
   download when the application CRC is bad. **Unknown.**
3. A hardware path exists, such as JTAG/cJTAG on the T-Head core or a ROM boot mode via a
   boot pin. **Unknown.** It needs the case opened and suitable tools (e.g. a T-Head CKLink-compatible probe).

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

## Proposed path to a verified way back

1. Static analysis of the vendor OTA receiver:
   - where it writes the image;
   - how it hands over to the boot stage;
   - what the boot stage checks: fields at `0x14`, `0x1C`, `0x24` and `0x34` in the ABIN header.
2. Static analysis of how the vendor app enters the boot stage, if it ever does, and whether
   the boot stage looks at a RAM/flash flag or a GPIO (key) at reset.
3. Low-risk experiment (needs the user's approval): flash a **vendor image with a trivial
   change**, e.g. a modified USB product string, with recomputed CRCs. The vendor OTA receiver
   stays intact, so the official tool can restore 1.13. This proves we can build images the
   boot stage accepts.
4. Before the first image with our own code: either build in the vendor-compatible OTA
   receiver, or prove a hardware recovery path, preferably both.
