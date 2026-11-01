# Vendor firmware files and the ABIN image format

## Sources

The vendor web driver (`https://focuslab.rdmctmzt.com/`) has a device table in its JS bundle.
For the CTRL87 it contains:

| Device | Table key | Update file (relative to the driver URL) | Size | SHA-256 |
|---|---|---|---|---|
| Keyboard, fw 1.13 | `0x36B0_0x2009_48` | `fw-files/KeyBoard/36B0_2009_48/0113.bin` | 334 244 | `EDC811438AE9C2FCFF67963FF3028F3C02758CD0C6ADACF0A0531ACD25B2B33F` |
| 2.4G dongle, fw 1.05 | `0x36B0_0x2002_0` | `fw-files/KeyBoard/36b0_2002_0/0105.bin` | 74 304 | `9284B62360161696223CDED6F1031F3AD1B8FE2165EB337311B52F80BC70C350` |

`tools/fetch-vendor-firmware.ps1` downloads both files into `work/fw/`, checks the hashes, and
writes the bare payload (header removed) for Ghidra. The files are **not** committed (copyright).

The keyboard reported `bcdDevice 0x0113` after the user updated it on 2026-11-01. That means
the downloaded 1.13 file is the application that is actually on the device.

## ABIN header (64 bytes, little endian)

| Offset | Keyboard 1.13 | Dongle 1.05 | Meaning |
|---|---|---|---|
| `0x00` | `"ABIN"` | `"ABIN"` | Magic (confirmed) |
| `0x04` | `1` | `1` | Header version (hypothesis) |
| `0x08` | `0x6A9925C3` | `0x6A86ABAF` | Probably a Unix build timestamp (Sept 2026) |
| `0x0C` | `0x00051964` | `0x00012200` | Payload length = file length − 0x40 (confirmed) |
| `0x10` | `0x31E4E3F1` | `0x7EE82D03` | **CRC-32 (IEEE) of the payload** (confirmed by computation) |
| `0x14` | `0x10002180` | `0x10004180` | Unknown. Points to a small "zero memory" routine, not to the reset handler (`0x10002140`). |
| `0x18` | `0` | `0` | Unknown |
| `0x1C` | `0x0000C1E0` | `0x00008B80` | Unknown (size of something?) |
| `0x20` | `0x10002000` | `0x10004000` | **Load address** (confirmed: vector table and reset code fit) |
| `0x24` | `0x0A9925C3` | `0x0A86ABAF` | Related to `0x08` (top nibble differs). Unknown. |
| `0x34` | `0x00400105` | `0x00100005` | Unknown. Possibly the chip/hardware ID or version that the boot stage checks. |
| `0x3C` | `0x9EBB41EF` | `0x9CDE72B1` | **CRC-32 (IEEE) of header bytes `0x00`–`0x3B`** (confirmed by computation) |

Other bytes are zero. The payload is padded with `0x08` bytes at the end.

**There is no cryptographic signature**, only CRC-32. In principle we can produce images the
loader accepts. That is not yet tested, and the boot stage may still check other fields, such
as a chip ID or hardware version.

The dongle image loads at `0x10004000` (16 KiB boot stage). The keyboard image loads at `0x10002000` (8 KiB).
