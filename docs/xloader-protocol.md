# NationalChip Sagitta USB boot protocol ("X-Loader", `a700:0002`)

Reconstructed by static analysis of NationalChip's flash tool `bootx` v1.13.9 (Windows x64 build with symbols and DWARF;
see [hardware.md](hardware.md#jp1-behaviour-confirmed-2026-11-13) for where it comes from). The relevant code is its
"nt" path: `bootcommand_nt` and the `dev_process_*` functions. The device side comes from disassembling the RAM loader's
stage 2 with [`tools/rv-disasm.sh`](../tools/rv-disasm.sh) (GNU objdump with the XThead extensions; Ghidra stops at them).
Implemented in [`tools/xloader.py`](../tools/xloader.py).

**Status:** the ROM handshake, the loader upload, stage-2 `dump` and stage-2 `download` all work on the CTRL87 (2026-11-13;
`download` tested on one 4 KiB sector, with read-back verification). On the 2.4 GHz dongle, `probe` and `dump` work too
(2026-11-14; no `download` yet). [`tools/test_xloader.py`](../tools/test_xloader.py) tests the host side against a simulated
device.

## Entry and transport

- Hold `JP1` `BOOT` (pin 4) at `GND` and tap `RST` (pin 3) to `GND`. The ROM enumerates as `a700:0002`
  "X-Loader": high speed, one vendor interface, bulk OUT `0x07`, bulk IN `0x81`. Boot mode 3 in `0xB0700008` has the same
  effect without `BOOT` (keyboard and dongle, through the vendor's HID command `0xF0`; see [safety.md](safety.md)).
- **One `HELLO` session per ROM start** (confirmed on the dongle 2026-11-14; the keyboard procedure already re-enters the
  loader for every session): after a session ends (for example a `probe`), the ROM answers no further `HELLO` until the chip
  is reset into the loader again.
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
It is a small command shell (`boot>`). Its command table at `0x1000FA70` has 28-byte entries (name, maximum argument count,
repeatable flag, handler, short help, long help, completion). The short help texts of `dump` and `download` are swapped in the
table; the handlers are not.

| Command | Handler | What it does |
|---|---|---|
| `dump`, `dump1` | `0x1000AC96` (flash 0 / 1) | Read flash to the host |
| `download`, `download1` | `0x1000AF2C` (flash 0 / 1) | Erase, then program flash from the host |
| `serialdump`, `serialdown` | `0x1000A80C`, `0x1000A52C` | The same over the UART (`~sta~`/`~fin~` framing) |
| `flash` / `flash1` | `0x1000A510` / `0x1000A51E` | `erase`, `eraseall`, `lock`, `unlock`, `status`, `otp …` (output probably goes to the UART only) |
| `reboot` | `0x1000AB28` | Watchdog reset |
| `wdt`, `help`, `?` | | |

### Shell loop

The loop at `0x1000AB3C` sends `BOOT`, expects `ACK`, then repeats: read one length byte (at most 64) and the command line,
run it, and answer `SUCC`, or `FAIL` + a length byte + the reason string. So one session can run several commands in a row.
A command line may also hold several commands separated by `;`.

## Flash dump (stage 2)

1. Host sends the stage-2 command `dump <offset> <length> 8192` (decimal).
2. Device sends `READY`.
3. For each 8 KiB block, the device sends `START`, then the data, then `FINSH`.
4. Host sends the CRC-32 (zlib) of all data as 4 bytes. The device compares it and sends `SUCC` or `FAIL`.

The device-side `dump` handler (stage 2 `0x1000AC96`) probes the SPI flash and reads it. It does not call the write-protect unlock,
erase or program routines. Those are reached only from the download paths (`0x1000AF2C`, and `0x1000A5C0`/`0x1000A77A` for
`serialdown`). The flash probe (`0x10006F2C`) sends `0x9F` (read JEDEC ID) and reads status register 2 (`0x35`).

**Reading past the end** (dongle, 256 KiB flash, 2026-11-14): a `dump 0 524288` succeeded (CRC matched), and every 8 KiB block
above `0x40000` equals the last 8 KiB of the flash (`0x3E000`–`0x40000`). It is neither a mirror of offset 0 nor erased.
Whether stage 2 clamps the address to the size it detected or the chip does this is a hypothesis.

## Flash write (stage-2 `download`)

Host side (`bootx` `dev_process_stage2_cmd_download`) and device side (stage 2 `0x1000AF2C`):

1. Host sends `download <offset> <length> 8192` (decimal).
2. Device probes the flash, then runs the write-protect unlock (`ops+72`). On error it answers `FAIL` with a reason, e.g.
   `unlock write protect error!`, `spi flash program error, exceed flash size`, `Erase failed!`.
3. Device **erases the whole range before it answers** (`0x1000953C`). The start is rounded **down** and the end **up** to
   4 KiB, so every sector the range touches is erased, including bytes outside the range. Aligned 64 KiB blocks use `D8`,
   everything else `20` (4 KiB). A full 1 MiB erase can take seconds before `READY` arrives.
4. Device sends `READY`.
5. For each block of at most 8 KiB: device sends `START`; host sends the block in one transfer; device programs it (page program,
   `ops+20`) and sends `FINSH`. If programming fails, it sends `ERROR` and then the `FAIL` result.
6. Host sends the CRC-32 (zlib) of all data as 4 bytes. The device compares it with the CRC of what it received and answers
   `SUCC` or `FAIL` (`check crc failed`). The data is already programmed by then, and the device does **not** read it back.
   So [`tools/xloader.py`](../tools/xloader.py) always runs a `dump` of the same range afterwards and compares it.
7. On success, the device writes 0 to `0xB0700008` before it answers. `0xB0700004` holds the ROM's boot source (bits 3:0) and
   UART number (bits 7:4). So this block is probably a boot-mode/retention register. The bootx changelog says "v1.12.10:
   Sagitta clears the boot_mode flag after programming" and "v1.12.11: fix the reset button not working on Sagitta after
   programming" (read from `bootx.exe`, 2026-11-13). The vendor app writes 3 there before its own soft reset (HID command `0xF0`).
   Boot mode 3 makes the mask ROM start the USB loader without `BOOT` held (confirmed 2026-11-13,
   [hardware.md](hardware.md#reset-and-boot-mode-fw-113-2026-11-13-night)).

### Flash driver details (stage 2)

- The flash ops table is at `0x20011A40`: `+8` read (`0x1000934C`), `+16` erase (`0x1000963A`), `+20` program (`0x100094E2`),
  `+56` get info (`0x1000834E`; type 3 = size), `+72` protect unlock (`0x100083D2`). `+120` (address remap) is empty.
- SPI-NOR opcodes: `05` read SR1, `35` read SR2, `06` write enable, `01` write SR, `20` 4 KiB erase, `D8` 64 KiB erase,
  `C7` chip erase.
- The unlock (`0x100068F4` with region 0) reads SR1 and SR2 and writes them back (`01`, two bytes) with the protect bits
  replaced from a per-vendor table. The other bits (e.g. QE) are kept. This is a **non-volatile** status-register write.
  The vendor switch covers JEDEC manufacturer IDs `0x5E`, `0x85` (Puya), `0xE5`, `0xEF` (Winbond) and a jump table for
  `0xA1`–`0xCD` (e.g. `0xC8` GigaDevice). For an unknown chip the unlock fails and the download stops **before** it erases anything.
- The supported part names are in the stage-2 strings (`p25q*`, `gd25*`, `w25q*`, `mx25*`, `gt25q*`, `zb25*`, `th25q*`, …).
  Our chip's JEDEC ID is still unknown; the dump worked, so the probe recognises it.

## Leaving

Release `BOOT` and tap `RST`, or send stage 2's `reboot` (`tools/xloader.py write|restore … --reboot`, tested 2026-11-13).
The chip resets at once, without an answer; usbfs reports `ESHUTDOWN`/`ENODEV`.
