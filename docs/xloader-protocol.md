# NationalChip Sagitta USB boot protocol ("X-Loader", `a700:0002`)

Reconstructed by static analysis of NationalChip's flash tool `bootx` v1.13.9 (Windows x64 build with symbols and DWARF;
see [hardware.md](hardware.md#jp1-behaviour-confirmed-2026-11-13) for where it comes from). The relevant code is its
"nt" path: `bootcommand_nt` and the `dev_process_*` functions. Implemented in [`tools/xloader-dump.py`](../tools/xloader-dump.py).

**Status: tested on the CTRL87 up to the ROM `INFO`/`ID` step only (see the analysis log).** The later steps follow
`bootx` and a simulated device, not yet the real chip.

## Entry and transport

- Hold `JP1` `BOOT` (pin 4) at `GND` and tap `RST` (pin 3) to `GND`. The ROM enumerates as `a700:0002`
  "X-Loader": high speed, one vendor interface, bulk OUT `0x07`, bulk IN `0x81`.
- `bootx` uses libusb for the Sagitta, and HID only for "Lynx" (`a700:0003`). Every `dev_write` is one raw bulk OUT transfer.
  There is **no** CBW/CSW framing. (The older LEO ROMs, `a700:0001`, use mass-storage-style `USBC` wrappers; the
  Sagitta ROM ignores those, which matches our first test.)
- All tokens are ASCII without a terminator. `bootx` reads exact lengths; a byte-stream reader is safer.

## Common shapes

- **Command** (ROM and stage 1): one length byte, the command name; the device answers `ACK`.
- **Result**: `SUCC`, or `FAIL` followed by a length byte and a reason string.
- **Stage-2 command**: one length byte and a text command line, with no `ACK`.

## Sequence

| Step | Host → device | Device → host |
|---|---|---|
| Handshake | `HELLO` (repeat about every 10 ms until answered) | `HI` |
| | `GO` | |
| `INFO` | command `INFO` | `ACK`, `04`, 4 info bytes, `SUCC` |
| `ID` | command `ID` | `ACK`, length byte, chip name (`Sagitta`), `SUCC` |
| `CONFIG` | UART only (sets the baud rate). Skipped over USB for the Sagitta | |
| `START` | command `START` | `ACK` |
| | `01 00 00 00 0C 00 00 00` | `HEAD` |
| | 12 bytes: stage-1 length, load address, CRC-32 (from the loader header) | `BODY` |
| | stage 1 (one transfer) | `SUCC` |
| `BOOT` | command `BOOT` | `ACK`, a result (`bootx` ignores it) |
| Stage 1 up | | `SPL` |
| | `ACK` | |
| `GET_VERSION` | command `GET_VERSION` | `ACK`, `04`, 4 version bytes, `SUCC` |
| `SPL_CONFIG` | command `SPL_CONFIG`, `10`, 16 bytes (first word = UART baud rate; unused over USB) | `CONFIG` |
| | `OK` | `DONE`, `SUCC` |
| `DOWNLOAD_STAGE2` | command `DOWNLOAD_STAGE2`, 16 bytes: stage-2 load address, length, byte sum, chunk size `0x10000` | |
| | for each chunk: | `GOON` |
| | chunk (≤ 64 KiB) | |
| | | `SUCC` |
| Stage 2 up | | `BOOT` |
| | `ACK` | |

## Loader container (`toob`)

The loader is a 32-byte header followed by stage 1 and stage 2. All fields are little-endian 32-bit words.

| Offset | Field | Sagitta value |
|---|---|---|
| `0x00` | magic `toob` (`0x626F6F74`) | |
| `0x04` | version/flags | `0x80200100` |
| `0x08` | stage-1 length | `0x2800` |
| `0x0C` | stage-1 load address | `0x20000000` |
| `0x10` | stage-2 load address | `0x20002800` |
| `0x14` | stage-2 length | `0xF5B0` |
| `0x18` | stage-1 CRC-32 (zlib) | |
| `0x1C` | stage-2 byte sum | |

Stage 2 is linked for the SRAM instruction alias `0x10002800` (its vector table points to `0x1000xxxx`, `gp` = `0x20011DB0`).
It is a small command shell (`boot>`) with these commands:
- `dump`, `serialdump`: read flash;
- `download`, `serialdown`, `flash erase|eraseall`: write and erase flash;
- `otp`;
- `reboot`.

## Flash dump (stage 2)

1. Host sends the stage-2 command `dump <offset> <length> 8192` (decimal).
2. Device sends `READY`.
3. For each 8 KiB block, the device sends `START`, then the data, then `FINSH`.
4. Host sends the CRC-32 (zlib) of all data as 4 bytes. The device compares it and sends `SUCC` or `FAIL`.

The device-side `dump` handler (stage 2 `0x1000AC96`) probes the SPI flash and reads it. It does not call the write-protect unlock,
erase or program routines. Those are reached only from the download paths (`0x1000A5C0`/`0x1000A77A`). The flash
probe (`0x10006F2C`) sends `0x9F` (read JEDEC ID) and reads status register 2 (`0x35`). Whether it ever sets the QE bit
is not decoded (XThead instructions stop Ghidra there). Even if it does, that changes no data.

## Leaving

Release `BOOT` and tap `RST`. Stage 2's `reboot` command exists, but our tool does not use it.
