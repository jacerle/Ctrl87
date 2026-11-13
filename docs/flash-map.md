# Flash layout and the firmware-update path

From static analysis of the application image v1.13. The flash is an external/internal NOR
accessed through the `gx_nor` driver and an EasyFlash-style key-value layer. Addresses are
flash offsets (the same low bits appear in every flash window: `0x10xxxxxx`, `0x13xxxxxx`,
`0x30xxxxxx`, and cached views `0x2Dxxxxxx`/`0x4Dxxxxxx`).

## Map (confirmed offsets, roles partly inferred)

| Flash offset | Size | Role | Status |
|---|---|---|---|
| `0x00000`–`0x01000` | 4 KiB | **Bootloader**, magic `BINH`. The mask ROM loads it into SRAM. It picks the `ABIN` bank with the higher `bin_boot_ver`. | Confirmed (flash dump 2026-11-13) |
| `0x01000`–`0x02000` | 4 KiB | **`bootenv`**, magic `BENV`, version 1. Bank A `0x2000`, bank B `0x78000`. | Confirmed (dump) |
| `0x02000`–`0x51DD0` | ~320 KiB | **Bank A**: factory firmware (`ABIN`, built 2026-06-16, `bin_boot_ver` 0). | Confirmed (dump) |
| `0x51DD0`–`0x78000` | | Erased | Confirmed (dump) |
| `0x78000`–`0xC99A4` | ~327 KiB | **Bank B**: firmware 1.13 (`ABIN`, payload identical to the vendor file, `bin_boot_ver` 1, active) | Confirmed (dump) |
| `0xC99A4`–`0xEE000` | | Erased | Confirmed (dump) |
| `0xEE000`–`0xF0000` | 8 KiB | **EasyFlash KV store** (settings/NVS), RAM-cached at `0x20018D00` | Confirmed (`ef_port_load`/`sync`, address `0xEE000`, cache size `0x2000`) |
| `0xF0000`–`0xFA000` | 40 KiB | Append-log of 64-byte records; write offset counter in `DAT_20010 9A0`. Likely keymap / per-key config. | Strong |
| `0xFA000` | 0x400 | Config block, magic `AA 55` | Strong |
| `0xFD000` | 0x180 records | Lighting / profile config | Strong |

Flash total size is at least `0x100000` (1 MiB). The JEDEC ID has not been read yet.

## Flash primitives (application view)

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
  found. So the ABIN header check (magic, chip ID at `0x34`, CRC-32 at `0x10`/`0x3C`) is done by
  the **boot stage** (bootloader `BINH`; not in any vendor file, but dumped from the chip on 2026-11-13).
- **There is no flash read-out command** in the vendor HID protocol. The version query
  (`cmd 6`, sub `0x21`/`0x22`) returns small fixed buffers, not arbitrary flash. The separate
  IAP bootloader protocol (other products) also has no read command.

## Sagitta SDK layout (2026-11-13)

NationalChip's Sagitta keyboard SDK docs give this layout for a 1 MiB flash: bootloader `0x0`–`0xFFF`, `bootenv`
`0x1000`–`0x1FFF`, app bank A `0x2000`–`0x7FFFF`, app bank B `0x80000`–`0xFDFFF`, and a kv area at the top. It matches
our app load offset and `ABIN` header exactly ([hardware.md](hardware.md#jp1-behaviour-confirmed-2026-11-13)). Whether
the CTRL87 really uses bank B is unconfirmed: the vendor app's config regions above `0xEE000` overlap bank B's end in
the SDK layout.

## Consequence for reversibility

**Update 2026-11-13:** a hardware path exists, and the whole flash has been dumped through it ([safety.md](safety.md)). `JP1` `BOOT` + `RST` start the NationalChip USB loader, and NationalChip's
`bootx` can upload a RAM flash tool with a `dump` command (see [safety.md](safety.md)). The points below describe
the situation over the normal USB interface only.

1. We **cannot read the boot stage** (flash `0x00000`–`0x02000`) over USB. Its recovery
   behaviour — whether a bad app CRC drops into a download mode, or a key held at power-on
   forces one — is therefore **unknown and not knowable from software alone**.
2. So a guaranteed way back to stock requires a **hardware flash dump** (SWD/JTAG/cJTAG on the
   T-Head core, or reading the NOR chip directly) taken **before** flashing anything custom.
3. A software-only safety net is possible but unproven: a custom firmware that re-implements
   the keyboard-8k OTA receiver would let the official web tool restore the vendor image — but
   only if the device still boots far enough to run it. That does not protect against an image
   that passes CRC yet hangs before USB.
