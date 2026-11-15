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

## Stage 1

Disassembled from the container (`work/out/s1.asm`, base `0x10000000`; 2026-11-14). The jump to `0x10002980` with an
image of ours was confirmed on the dongle on 2026-11-14 (`tools/xloader.py run`):

- Vector table at `0x10000000`, reset handler at `0x10000180`: `sp` = `0x200027FC`, then `0x10000226` (set-up, then the
  command loop `0x10000390` for the USB boot source), then **`jal 0x10002980` unconditionally**. That is stage 2's entry
  (load address `0x20002800` + `0x180`, in the instruction view). Stage 1 jumps there even when the command loop returns
  with an error.
- Commands (strings at `0x10001BD8`–`0x10001C14`): `GET_VERSION`, `SPL_CONFIG`, `GET_CHIPID`, `DOWNLOAD_STAGE2_XIP` (only
  answered with `ACK`; the loop then continues; meaning unknown) and `DOWNLOAD_STAGE2`.
- **`DOWNLOAD_STAGE2`** (`0x10000798`): 16 bytes = load address, length, byte sum, chunk size. For each chunk it sends
  `GOON` and receives the chunk directly at load address + offset. It then adds up the bytes. On a mismatch it sends `FAIL`
  and waits for the data again; on a match it sends `SUCC`, calls the active interface's driver operation `+12`
  (`0x10001832`), and returns, which leads to the jump above.
- **The load address is not checked.** So any image stored so that its entry is at `0x20002980` runs in place of stage 2:
  `tools/xloader.py run` sends the RAM probe ([firmware/README.md](../firmware/README.md#ram-probe)) to `0x20002980`, with
  its entry point first.
- The mask ROM writes data at `0x20023D48`–`0x20023D60` (ROM `0x4794`, `0x47DA`), so the ROM uses SRAM above the
  images. Where the ROM's USB driver keeps its state was not traced. `run` therefore only accepts images that end by
  `0x20011DB0`, the end of NationalChip's stage 2, which is known to load safely.
- `GET_CHIPID` was not analysed.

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

The device-side `dump` handler (stage 2 `0x1000AC96`) probes the SPI flash (see [the probe](#flash-driver-details-stage-2)) and
reads it. It does not call the write-protect unlock, erase or program routines. Those are reached only from the download
paths (`0x1000AF2C`, and `0x1000A5C0`/`0x1000A77A` for `serialdown`). The probe can still write the status register, but
only to set a clear QE bit.

**Reading past the end** (dongle, 256 KiB flash, 2026-11-14): a `dump 0 524288` succeeded (CRC matched), and every 8 KiB block
above `0x40000` equals the last 8 KiB of the flash (`0x3E000`–`0x40000`). **Explained by stage 2** (confirmed by
disassembly, 2026-11-14): the read (`0x1000934C`, which calls `0x10008ECC`) returns −1 when address + length exceeds the
size in the part table (`0x10008F14`). The `dump` handler ignores the result (`0x1000ADD6`) and resends its buffer, which
still holds the last good block. The device CRC covers what it sent, so the CRC matches. A dump past the end therefore
returns stale data.

## Flash write (stage-2 `download`)

Host side (`bootx` `dev_process_stage2_cmd_download`) and device side (stage 2 `0x1000AF2C`):

1. Host sends `download <offset> <length> 8192` (decimal).
2. Device probes the flash, runs the write-protect unlock (handle +72), and checks the range against the part size
   (handle +56 type 3, `0x1000B00E`/`0x1000B01A`). On error it answers `FAIL` with a reason, e.g. `spi flash probe failed`,
   `unlock write protect error!`, `spi flash program error, exceed flash size`, `Erase failed!`. None of these erase
   anything; the unlock may already have written the status register.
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

Confirmed by disassembly (2026-11-14):

- **Flash handle** at `0x20011A3C`; earlier notes said `0x20011A40`, but the offsets below are relative to `0x20011A3C`.
  Word `+0` is the flash index.

  | Offset | Routine | Address |
  |---|---|---|
  | `+4` | probe | `0x10008E54` |
  | `+8` | read | `0x1000934C` |
  | `+16` | erase | `0x1000963A` |
  | `+20` | program | `0x100094E2` |
  | `+56` | get info (type 1 name, 2 JEDEC ID, 3 size) | `0x1000834E` |
  | `+72` | protect unlock | `0x100083D2` |
  | `+120` | address remap | empty |
- **Probe** (used by `dump` and `download`): the wrapper `0x10009964` calls `0x10008E54`, which calls `0x10008BB8` (SSI
  set-up), which calls `0x10006F2C`.
  - `0x10006F2C` sends `9F`. It repeats forever while the ID reads `000000` or `FFFFFF` (`0x10006FAA`).
  - It then looks the ID up in a part table at `0x200112AC`: 31 rows of 24 bytes (name, ID, size, `0x60`, protect
    descriptor, OTP info). The parts are p25q21u/40l/80l/16sh/32sh, gd25q16/ve16c/lq16e–lq128e/q128e, w25q16/64/128/128jw,
    mx25u1635e/u12832f/l128, kh25u8035f, gt25q20d/40d/80a/16b, zb25lq16a/vq64a/vq128a, th25q80uc/16uc, bh25qhu64u and
    sc25f128a. Only `p25q21u` (`85 40 12`) and `gt25q20d` (`C4 40 12`) are 256 KiB.
  - **An unknown ID has no fallback.** The probe fails, the wrapper retries for about 5 s, and both `dump` and `download`
    answer `FAIL spi flash probe failed` before any other flash command.
  - A known ID sets the size, 3 address bytes and the row. Then a per-ID switch (`0x1000701A`) sets **QE** if it is clear:
    `01 SR1 SR2|02` (for example Puya), `31 SR2|02` (default), or SR1 bit 6 (Macronix). This is a non-volatile write, but
    only when QE is clear.
- **Protect unlock** (`0x100083D2` → `0x100073AA` → `0x100068F4`, region 0):
  - Without a protect descriptor in the row, it returns 0 and sends nothing.
  - Otherwise it takes row 0 of the protect table. For Puya and Giantec this is SR1 value `00` mask `9C` and SR2 value
    `00` mask `41`.
  - Manufacturer switch at `0x100069B0`: `0x5E`, `0x85`, `0xE5`, `0xEF`, and a jump table (`0x1000E060`) with `0xA1`,
    `0xB3`, `0xC2`, `0xC4`, `0xC8`, `0xCD`.
  - It reads `05` and `35`, then **always** writes `06`, `01 SR1&~mask1 SR2&~mask2`, even when nothing changes. This is
    non-volatile, and it **only clears bits** (SRP0, BP2–BP0, CMP, SRP1). QE, the LB bits and SR1 bits 6:5 are kept.
  - `0x100066E4` re-reads the registers. If they match no row, the result is `unlock write protect error!`, after the
    status write but before any erase.
- **Size check:** the size comes from the part table. A range past it fails with `exceed flash size` before the erase.
- **Erase** (`0x1000953C`): for each 4 KiB step, WIP poll (`05`), `06`, then `20` with a 3-byte address. `D8` is used only
  at a 64 KiB-aligned address with at least 64 KiB left. `C7` (chip erase) is not reachable from `download`.
- **Programming:** page program `02`.
- **No stage-2 command reports the JEDEC ID or status over USB.** USB send (`0x10009DDA`) is called only from the shell loop,
  `dump` and `download`. `printf` and the `flash` command (`erase`, `eraseall`, `uid`, `otp …`) print to the UART console only.

## Leaving

Release `BOOT` and tap `RST`, or send stage 2's `reboot` (`tools/xloader.py write|restore … --reboot`, tested 2026-11-13).
The chip resets at once, without an answer; usbfs reports `ESHUTDOWN`/`ENODEV`.
