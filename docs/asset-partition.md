# Bank B Asset Partition Binary Specification (v1)

Shared, versioned binary contract between **Ctrl87** M4 firmware (`ctrl87`) and the companion flasher (`ctrl87-flasher`), per [ADR 0001](adr/0001-bank-b-asset-partition.md).

## Flash Region & Bootloader Safety

- **Flash range:** `0x78000`–`0xED000` (**468 KiB** = `0x75000` = `479,232` bytes = 117 × 4 KiB sectors) inside Bank B.
- **Reserved tail:** `0xED000`–`0xEE000` (4 KiB) is permanently reserved erased (`0xFF`) as `LOADER_EXIT_SECTOR` so read-only dumps and loader-exit operations never touch `0x78000`–`0xED000`.
- **Non-`ABIN` magic:** the header begins with `C87A` rather than `ABIN`, so the `BINH` bootloader never treats Bank B as a bootable firmware image and always boots Bank A.
- **Byte order:** all multi-byte integers are **little-endian**.
- **Checksums:** standard IEEE 802.3 CRC-32 (same polynomial `0xEDB88320` / zlib CRC-32 used by `BINH`, `BENV`, `ABIN`, and `crc32fast`).

## 1. Header (64 bytes, offset `0x0000` / flash `0x78000`)

| Offset | Size | Type | Field | Description |
|---|---|---|---|---|
| `0x00` | 4 | `[u8; 4]` | `magic` | Must be `b"C87A"` (`[0x43, 0x38, 0x37, 0x41]`). |
| `0x04` | 2 | `u16` | `version` | Format version. Must be `1`. |
| `0x06` | 2 | `u16` | `flags` | Partition-level flags. Must be `0` in v1. |
| `0x08` | 4 | `u32` | `total_len` | Total partition length in bytes, including this 64-byte header (`64 <= total_len <= 0x75000`). |
| `0x0C` | 4 | `u32` | `payload_crc32` | CRC-32 over payload bytes `[64..total_len]` (`0x00000000` when `total_len == 64`). |
| `0x10` | 4 | `u32` | `lighting_off` | Offset from partition start to **Lighting Tables** (`0` if absent). |
| `0x14` | 4 | `u32` | `lighting_len` | Length of **Lighting Tables** (`0` if absent; must be `1756` when present). |
| `0x18` | 4 | `u32` | `key_labels_off` | Offset from partition start to **Key Labels** (`0` if absent). |
| `0x1C` | 4 | `u32` | `key_labels_len` | Length of **Key Labels** (`0` if absent; must be `2304` when present). |
| `0x20` | 4 | `u32` | `display_slots_off` | Offset from partition start to **Display Slots** table (`0` if absent). |
| `0x24` | 4 | `u32` | `display_slots_len` | Length of **Display Slots** descriptor table (`0` if absent). |
| `0x28` | 20 | `[u8; 20]` | `reserved` | Zero-filled (`0x00`). |
| `0x3C` | 4 | `u32` | `header_crc32` | CRC-32 over header bytes `[0x00..0x3C]`. |

### Header Validation Rules

A reader MUST validate all of the following before trusting any section offset or length:
1. `magic == b"C87A"`.
2. `header_crc32 == crc32(header[0x00..0x3C])`.
3. `version == 1` and `flags == 0`.
4. `64 <= total_len <= 0x75000` (`479,232` bytes).
5. `payload_crc32 == crc32(partition[64..total_len])`.
6. For each section directory pair `(off, len)`:
   - Either both `off == 0` and `len == 0` (absent), OR
   - `off >= 64`, `off + len` does not overflow, and `off + len <= total_len`.

If any check fails, the firmware MUST treat the partition as invalid/absent, boot normally, and keep backlight effects and display animations disabled.

## 2. Lighting Tables Section (optional, fixed 1,756 bytes)

When present, `lighting_len == 1756` (`0x6DC`), containing the 9 lookup tables consumed by `firmware/src/effects.rs` back-to-back in exact order:

| Section Offset | Size (B) | Table | Layout |
|---|---|---|---|
| `0x000` | 768 | `wheel` | 256 × `[R, G, B]` hue wheel |
| `0x300` | 128 | `breath` | 128-entry breathing curve |
| `0x380` | 102 | `grid` | 17 columns × 6 rows (`col * 6 + row`), LED index `5..=88` or `0xFF` |
| `0x3E6` | 102 | `snake` | Forward serpentine (102 slots, LED index `5..=88` or `0xFF`) |
| `0x44C` | 102 | `snake_up` | Reverse serpentine (102 slots, LED index `5..=88` or `0xFF`) |
| `0x4B2` | 102 | `order` | Permutation of `0..102` (indices into `snake`) |
| `0x518` | 108 | `rings` | 9 rings × 12 slots (LED index `5..=88` or `0xFF`) |
| `0x584` | 204 | `spokes` | 17 spokes × 12 slots (LED index `5..=88` or `0xFF`) |
| `0x650` | 140 | `fountains` | 5 levels × 28 slots (LED index `5..=88` or `0xFF`) |

The firmware additionally validates every LED index (`5..=88` or `0xFF`), every key LED appearing once in `grid`, `snake`, and `snake_up`, and every `order` entry `< 102`.

## 3. Key Labels Section (optional, fixed 2,304 bytes)

When present, `key_labels_len == 2304` (`0x900`):
- 96 monochrome 16 × 12 glyphs (`24` bytes each, `96 * 24 = 2304`).
- Glyph `n` (`0..96`, matching key index `row * 16 + col`) starts at `key_labels_off + n * 24`.
- Each glyph is 12 rows from top to bottom, 2 bytes per row (`u16` LE), bit `c` (`0..16`) = column `c` (`0` = left).

## 4. Display Slots Section (optional)

When present, `display_slots_off` points to a 4-byte table header followed by `slot_count` fixed-size 24-byte **Display Slot** descriptors:

### Table Header (4 bytes)

| Offset | Size | Type | Field | Description |
|---|---|---|---|---|
| `0x00` | 1 | `u8` | `slot_count` | Number of Display Slots (`0..=255`). |
| `0x01` | 3 | `[u8; 3]` | `reserved` | Zero-filled (`0x00`). |

`display_slots_len` MUST equal `4 + (slot_count as u32) * 24`.

### Display Slot Descriptor (24 bytes each)

| Offset | Size | Type | Field | Description |
|---|---|---|---|---|
| `0x00` | 1 | `u8` | `encoding` | `0` = `Mono` (24 B/frame), `1` = `Rgb565` (384 B/frame), `2` = `Rgb888` (576 B/frame). |
| `0x01` | 1 | `u8` | `flags` | Bitmask: `0x01` = `MONO_GRADIENT`, `0x02` = `REACTIVE_SPEED`. Bits `2..7` must be `0`. |
| `0x02` | 2 | `u16` | `frame_count` | Number of unique stored frames (`>= 1`). |
| `0x04` | 4 | `u32` | `data_off` | Offset from partition start to contiguous frame pixel data. |
| `0x08` | 2 | `u16` | `default_delay_ms` | Uniform per-frame delay in ms when `delays_off == 0` (`0` = static). |
| `0x0A` | 2 | `u16` | `order_len` | Number of entries in optional frame-order table (`0` = play `0..frame_count` sequentially). |
| `0x0C` | 4 | `u32` | `delays_off` | Offset from partition start to per-step `u16` LE delays (`0` if using `default_delay_ms`; a `0` entry falls back to `default_delay_ms`). |
| `0x10` | 4 | `u32` | `order_off` | Offset from partition start to `order_len × u16` LE frame indices (`0` if `order_len == 0`). |
| `0x14` | 4 | `u32` | `reserved` | Zero-filled (`0x00`). |

### Pixel Encodings (16 × 12 = 192 pixels, row-major from top-left)

- **`Mono` (`0`, 24 bytes/frame):** 12 × `u16` LE, bit `c` = column `c`. Lit pixels are tinted live by the display's colour/rainbow settings (or vertical breathing gradient / scrolling rainbow rows when `MONO_GRADIENT` is set).
- **`Rgb565` (`1`, 384 bytes/frame):** 192 × `u16` LE (`(r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)`), default for user pictures and animations.
- **`Rgb888` (`2`, 576 bytes/frame):** 192 × `[R, G, B]` lossless 8-bit colour (note: **RGB** byte order, not fw 1.13's internal BGR).

### Behaviour Flags

- **`MONO_GRADIENT` (`0x01`):** valid only on `Mono` slots. Renders fw 1.13's blinking-eyes vertical breathing gradient (fixed colour) or scrolling rainbow rows (rainbow mode).
- **`REACTIVE_SPEED` (`0x02`):** renders fw 1.13's code-rain typing-reactive speedup (starts at `default_delay_ms`, speeds up by 2 ms per key press down to 20 ms, slows back down by 2 ms per 100 ms idle, and suppresses key-label overlays).

### Frame Timing

- Single-step slots (`step_count == 1`) are static pictures.
- For multi-step animations (`step_count > 1`), if `delays_off != 0` and a step's delay entry is `0 ms`, it falls back to `default_delay_ms`. If both the per-step delay (or absent `delays_off`) and `default_delay_ms` are `0 ms`, the firmware clamps the step delay to `16 ms` so playback never freezes.

### Descriptor Validation Rules

Let `step_count = if order_len > 0 { order_len } else { frame_count }`:
1. `encoding <= 2`.
2. `flags & !0x03 == 0`; if `flags & 0x01 != 0`, `encoding` MUST be `0` (`Mono`).
3. `frame_count >= 1`.
4. `data_off >= 64` and `data_off + (frame_count as u32) * frame_bytes <= total_len`.
5. If `order_len == 0`: `order_off == 0`. If `order_len > 0`: `order_off >= 64`, `order_off + (order_len as u32) * 2 <= total_len`, and every `u16` index `< frame_count`.
6. If `delays_off != 0`: `delays_off >= 64` and `delays_off + (step_count as u32) * 2 <= total_len`.
