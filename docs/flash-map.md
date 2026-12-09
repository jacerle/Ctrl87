# Flash layout and the firmware-update path

From static analysis of the application image v1.13. The flash is an external/internal NOR
accessed through the `gx_nor` driver and an EasyFlash-style key-value layer. Addresses are
flash offsets. The CPU sees raw flash at `0x13000000` + offset; the app remaps its own bank to `0x13002000`
([hardware.md](hardware.md#memory-map)).

## Map (confirmed offsets, roles partly inferred)

| Flash offset | Size | Role | Status |
|---|---|---|---|
| `0x00000`–`0x01000` | 4 KiB | **Bootloader**, magic `BINH`. The mask ROM loads it into SRAM. It boots the valid `ABIN` bank with the higher `bin_boot_ver` (see below). | Confirmed (flash dump and disassembly, 2026-11-13) |
| `0x01000`–`0x02000` | 4 KiB | **`bootenv`**, magic `BENV`, version 1. Bank A `0x2000`, bank B `0x78000`. CRC-32 at `0x1FFC`. | Confirmed (dump, disassembly) |
| `0x02000`–`0x51DD0` | ~320 KiB | **Bank A**: factory firmware (`ABIN`, built 2026-06-16, `bin_boot_ver` 0). Our images go here too: from M4 0.3 an SRAM part from `0x2000` and an XIP part from `0x2A000` (image offset `0x28000`, running at `0x1302A000`), which may reach up to `0x6E000` (`0x6F000` before M3 0.36). | Confirmed (dump) |
| `0x51DD0`–`0x78000` | | Erased | Confirmed (dump) |
| `0x6E000`–`0x6F000` | 4 KiB | Inside bank A, before the settings sector: **M3's battery sector** (the last cell reading without USB power, since M3 0.36; [firmware/README.md](../firmware/README.md)). Bank B's would be `0xE4000`. Our images may reach up to `0x6E000` since then. | Our choice (2026-11-18) |
| `0x6F000`–`0x70000` | 4 KiB | Inside bank A, just before the settings storage: **M3's settings sector** (the lighting's settings and custom colours, since M3 0.25; [firmware/README.md](../firmware/README.md#the-lighting-m3-025-027)). Bank B's would be `0xE5000`. | Our choice (2026-11-17) |
| `0x70000`–`0x78000` | 32 KiB | Inside bank A, after any image: **our firmware's settings storage** when it runs from bank A (keymap records in M4 0.2/0.3, RMK's storage from 0.4 on, see [firmware/README.md](../firmware/README.md#settings-storage-m4-04)) | Our choice; in use since 2026-11-14 |
| `0x78000`–`0xC99A4` | ~327 KiB | **Bank B (stock)**: firmware 1.13 (`ABIN`, payload identical to the vendor file, `bin_boot_ver` 1, active). When repurposed per [ADR 0001](adr/0001-bank-b-asset-partition.md), `0x78000`–`0xED000` (468 KiB) holds the **Asset Partition** ([asset-partition.md](asset-partition.md)). | Confirmed (dump) / ADR 0001 |
| `0xC99A4`–`0xED000` | | Erased on stock; part of the 468 KiB **Asset Partition** (`0x78000`–`0xED000`) once migrated. | Confirmed (dump) / ADR 0001 |
| `0xED000`–`0xEE000` | 4 KiB | **ROM-loader exit scratch sector** (`LOADER_EXIT_SECTOR`), permanently reserved erased (`0xFF`) so leaving the loader after a read-only dump never overwrites user assets in `0x78000`–`0xED000` (moved from `0xD0000`, ADR 0001). | Our choice (2026-12-09) |
| `0xE6000`–`0xEE000` | 32 KiB | Legacy note: our firmware's keymap store if it ever ran from bank B (superseded by Bank B Asset Partition, ADR 0001). | Our choice (2026-11-14) |
| `0xEE000`–`0xF0000` | 8 KiB | **EasyFlash KV store** (settings/NVS), RAM-cached at `0x20018D00` | Confirmed (`ef_port_load`/`sync`, address `0xEE000`, cache size `0x2000`) |
| `0xF0000`–`0xFD000` | 13 × 4 KiB | **Settings records, one sector per record type**, see below. | Confirmed (loader `0x13024AD6`, dump) |
| `0xFA000` | 0x400 | Config block, magic `AA 55` (older note; the sector is erased in the 2026-11-13 dump) | Weak |
| `0xFD000`–`0x100000` | 12 KiB | **Display mode 5's GIF frames**: frame n at `0xFD000` + n · `0x180`, RGB565, n < `C1FF` (at most 32, which fills the area to `0x100000`); one default frame written when blank ([display-fw113.md](display-fw113.md)). Corrected 2026-11-18: was "lighting / profile config", and `0xFE000`–`0x100000` ("erased, probably unused") holds frames 11–31 when there are that many. | Confirmed (renderer `0x1301E250`, `0x130251AA`, dump) |

The flash is a Puya P25Q80L, **1 MiB** (JEDEC ID `85 60 14`, read by our `flash` console command on 2026-11-14; the vendor's
part table lists it as `p25q80l`, size `0x100000`).

### Settings records `0xF0000`–`0xFD000` (fw 1.13, confirmed 2026-11-13)

The load function `0x13024AD6(type)` reads one record type per 4 KiB sector. Each sector is an append log of fixed-size records.
A 16-bit counter per type (`0x200109A0` + 2·index) holds the end offset of the last record; the function reads the record that
ends there, or the first one if the counter is below one record size.

| Sector | Type | Record size | RAM copy | Content |
|---|---|---|---|---|
| `0xF0000` | default | `0x40` | `0x2000C1C4` | General settings (`0x2000C1EB` = media-key mode for F1–F12, `0x2000C1EE` = debounce setting, …) |
| `0xF1000`–`0xF4000` | 2–5 | `0x180` | `0x200105A0`, `0x200109C0`, `0x20010B40`, `0x20010CC0` | **Keymap layers 0–3**, format in [layout.md](layout.md#firmware-key-matrix-7--16-confirmed-2026-11-13). In the backup they equal the firmware defaults. |
| `0xF5000`–`0xF9000` | 6–10 | `0x180` | `0x20010260`, `0x20010E40`, `0x20010FC0`, `0x20011140`, `0x200112C0` | 128 × 3 bytes per table, indexed like the keymap. Default = `0x2000A8DC` (mostly zero, `FF FF FF` on 8 entries). Hypothesis: per-key RGB colours of five custom lighting profiles. |
| `0xFB000` | 11 | 4 | `0x2000E12C` | **Battery percentage** (2026-11-15: the battery code requests this save whenever the percentage changes, `0x13025484(11, 1)`, see [hardware.md](hardware.md#battery-voltage-adc-fw-113-static-2026-11-15)). Appended many times; `0x32`, `0x33`, … in the backup = 50 %, 51 %. |
| `0xFC000` | 12 | `0x180` | `0x20010420` | **Display mode 4's custom picture**, RGB565 little-endian; default a red heart from `0x2000D05C` ([display-fw113.md](display-fw113.md)). Confirmed 2026-11-18 by rendering. |

## Boot flow (bootloader `BINH`, confirmed by disassembly 2026-11-13)

Disassembled from the dump with [`tools/rv-disasm.sh`](../tools/rv-disasm.sh) at base `0x10000000`. All CRCs are CRC-32 (zlib),
computed with the mask-ROM routine at `0x00004AD8`.

**`BINH` format.** A 24-byte header: magic `BINH`, `0x55AA55AA`, version 1, 0, image size `0x1000`, load address `0x20000000`.
The vector table starts at `0x18` (`mtvt` = `0x10000018`), and the reset code at `0x4D8`. The last word (`0xFFC`) is the
CRC-32 of bytes `0x18`–`0xFFB` (confirmed by computation). The ROM probably checks it (not confirmed; the ROM is not dumped).

**`BENV` format.** Magic `BENV`, version 1, bank A offset, bank B offset, zero padding, and the CRC-32 of bytes `0x000`–`0xFFB`
at `0xFFC` (confirmed by computation).

**Steps** (`0x100001A0`):

1. Enable the caches. Set up the SPI controller at `0xA1000000` (its registers look like a DesignWare SSI) and read the JEDEC ID (`9F`).
2. Per JEDEC ID, set the flash's **QE bit** if it is clear (SR2 bit 1 through `01`/`31`, or SR1 bit 6 on Macronix). This is a
   non-volatile status-register write, but only when QE is clear. Then configure XIP with quad I/O read (`EB`) at `0xA1000100`.
3. Check `BENV` through the raw flash window `0x13000000`: magic and CRC. **If `BENV` is invalid, the bootloader returns into an
   endless loop (the keyboard hangs).**
4. Check each bank (`0x10000138`): magic `ABIN`, header CRC (`0x3C` over `0x00`–`0x3B`), payload CRC (`0x10` over
   `hdr[0x0C]` bytes from `0x40`). **Nothing else is checked: no chip ID (`0x34`), no signature.**
5. Choose a bank: if both are valid, the one with the higher `bin_boot_ver` (`0x24`); on a tie, bank A. If only one is valid,
   that one. **If neither is valid, the bootloader hangs.**
6. Copy `hdr[0x1C]` bytes from bank + `hdr[0x18]` to `hdr[0x20]` (`0x10002000`, SRAM). With `hdr[0x18]` = 0 the copy
   starts with the `ABIN` header itself. Write the bank's flash offset to `hdr[0x20] + 0x38` (the copied header's word `0x38`).
7. Clean the data cache and jump to `hdr[0x14]` (`0x10002180`, the app's reset handler).

The app's flash-resident code and data are linked for `0x13002000`+ for **either** bank, although bank B sits at flash
`0x78000`. **Traced 2026-11-13:** early init (`0x3000275C`) reads word `0x38` of its header copy through the getter
`0x300096D0`. It divides by `0x76000` to get the bank index. It then programs the remap unit at `0xF0200000` (`0x300027E4`) to map
virtual `0x13002000`, size `0x76000`, onto `0x13002000` + index × `0x76000`. For bank A the mapping is the identity. The code that
does this sits in the SRAM copy (`0x3000xxxx`), so it runs before the remap.

**Consequences:**
- The `JP1` ROM loader is the only way out of a bad `BENV`, or when both banks are invalid.
- A valid image in the *other* bank with a higher `bin_boot_ver` takes over at the next boot, and the current bank stays
  untouched. That is how the vendor OTA works (bank B 1.13 has `bin_boot_ver` 1, bank A's factory image 0). The same
  mechanism could let us try our own firmware in bank A while 1.13 stays intact in bank B.

## Flash primitives (application view)

Function addresses below are from the Ghidra project and are `0x40` below the runtime addresses
([hardware.md](hardware.md#memory-map)).

- Erase+program: `FUN_10024cde(addr, buf, len)` and `FUN_1001a656(addr, buf, len)`. Both call the
  low-level `nor_write` at image offset `0x3B98` with a 0x200-byte erase granularity.
- Read: `FUN_10023b22(addr, buf, len)` → low-level `nor_read` at offset `0x39F6`.
- The EasyFlash layer (`ef_port_load`/`ef_port_sync`/`ef_port_suspend`) only ever touches the
  `0xEE000` KV sector.

All identified callers of the erase/program primitive write **only** to the config region
`0xEE000`–`0xFD000`. We did **not** find a caller that programs the ~334 KiB image region.

## The firmware-update path (keyboard-8k, see update-protocol.md)

- The running application receives the new image over vendor HID (`FF 64`/`FF 68`/`FF 70`).
- **The application does not parse or validate the ABIN image itself.** The `"ABIN"` magic
  (`0x4E494241`) does not appear as a constant anywhere in the app, and no header-CRC check was
  found. The `ABIN` check (magic, header CRC at `0x3C`, payload CRC at `0x10`; **not** the chip ID at `0x34`) is done by the
  bootloader `BINH` (see the boot flow above).
- **There is no flash read-out command** in the vendor HID protocol. The version query
  (`cmd 6`, sub `0x21`/`0x22`) returns small fixed buffers, not arbitrary flash. The separate
  IAP bootloader protocol (other products) also has no read command.

## Sagitta SDK layout (2026-11-13)

NationalChip's Sagitta keyboard SDK docs give this layout for a 1 MiB flash: bootloader `0x0`–`0xFFF`, `bootenv`
`0x1000`–`0x1FFF`, app bank A `0x2000`–`0x7FFFF`, app bank B `0x80000`–`0xFDFFF`, and a kv area at the top. It matches
our app load offset and `ABIN` header exactly ([hardware.md](hardware.md#jp1-behaviour-confirmed-2026-11-13)). The CTRL87
moves bank B down to `0x78000` (its `BENV` says so, and the dump has 1.13 there), so bank B ends before the config regions
at `0xEE000`.

## Consequence for reversibility

**Update 2026-11-13:** a hardware path exists, and the whole flash has been dumped through it ([safety.md](safety.md)). `JP1` `BOOT` + `RST` start the NationalChip USB loader, and NationalChip's
`bootx` can upload a RAM flash tool with a `dump` command (see [safety.md](safety.md)). The points below describe
the situation over the normal USB interface only.

1. We **cannot read the boot stage** (flash `0x00000`–`0x02000`) over USB. **Update 2026-11-13:** read through `JP1` and
   disassembled. It has **no recovery mode of its own**: no key check, no download mode. If `BENV` or both banks are
   invalid, it hangs. Recovery then needs the mask-ROM loader (`JP1`).
2. So a guaranteed way back to stock requires a flash dump taken **before** flashing anything custom. **Done 2026-11-13**
   through the mask-ROM USB loader.
3. A software-only safety net is possible but unproven: a custom firmware that re-implements
   the keyboard-8k OTA receiver would let the official web tool restore the vendor image — but
   only if the device still boots far enough to run it. That does not protect against an image
   that passes CRC yet hangs before USB.
