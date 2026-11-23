# Layout and key matrix

Source: the vendor web driver's layout file `36b0_2009_0.json` (CTRL87). **Not verified on
the hardware.** The vendor data has inconsistencies (see below).

- Logical matrix: **6 rows × 21 columns** (`matrix: {rows: 6, cols: 21}`).
- 84 keys. There is no PrtSc/ScrLk/Pause; the dot-matrix display sits in that position. The
  nav cluster (Ins/Home/PgUp and Del/End/PgDn) is shifted up one row compared with a normal TKL.
- Each key has `index`, which appears to be `row * 21 + col` in some vendor table (`key_index_max` is 126 = 6 × 21). The
  firmware does **not** use it for the keymap (see below). The driver's own `row`/`col` fields match the firmware's 7 × 16
  key index (`row * 16 + col`) for 66 of the 84 keys; the other 18 look hand-edited. We list both.
- Errors in the vendor data:
  - PgUp and PgDn both have `index` 56;
  - Menu (APP) and right Ctrl both have `index` 118.

  The firmware's default keymap (below) gives the real positions.

## Firmware key matrix (7 × 16, confirmed 2026-11-13)

Static analysis of fw 1.13; reproduce with [`tools/c87-keymap.py`](../tools/c87-keymap.py) `work/fw/c87_keyboard_0113.bin`.

**From scan code to key index.** The `kscan` interrupt handler (`0x13032020`) reports scan code = kscan row × 16 + kscan
column to `0x30007C6A`. That callback looks the scan code up in a 128-byte table at RAM `0x2000C204` (image offset `0xA204`)
and stores the raw state in `0x2001B594[key index]`. The table only reorders the columns: kscan columns 0–7 stay, and
8, 9, 10, 11, 12, 13, 14, 15 become key-index columns 15, 14, 13, 12, 8, 9, 10, 11. Rows stay. So key index =
row × 16 + column.

**Pads (confirmed on the keyboard, 2026-11-13, M3 key test).** Key-index column *c* is the *c*-th pad of the `kscan` pin list
([hardware.md](hardware.md#key-matrix-from-the-apps-kscan-configuration-fw-113)), with no reordering:

| Key-index column | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Pad | 16 | 11 | 10 | 14 | 15 | 26 | 27 | 28 | 18 | 19 | 20 | 21 | 13 | 12 | 1 | 0 |

An earlier version of this table applied the reordering above to the pads as well (columns 8–15 on pads 13, 12, 1, 0, 21,
20, 19, 18). That is wrong: on the keyboard, I, O, P, [, ], \ then read as columns 15, 14, 13, 12, 8, 9. Hypothesis: the
`kscan` block reports columns 8–15 in its status word in a different bit order than its pin list, and the table undoes that.
The M2 test (2026-11-13) only covered keys in columns 0–7.

Rows 0–6 are pads 38, 37, 34, 32, 31, 30, 29. **Scan direction (confirmed 2026-11-13):** pull all lines up (pad pull mode 3),
drive one column low at a time and read the rows; a pressed key reads low.

**Debounce.** `0x130223BA` walks all 112 (`0x70`) key indices: a press is reported at once, a release only after a countdown
(per key at `0x2001B524[index]`; the debounced state is at `0x2001B4B4[index]`). It then calls the key handler `0x3000800A(key index, pressed)`. Details (disassembly at
`0x130223FA`–`0x13022480`, checked 2026-11-13):

- On the scan that first sees a key closed, the countdown is set to `0x28`, `0x30`, `0x38` or `0x40` ticks for setting
  values 0, 1, 2 and 3 of `0x2000C1EE` (the backup has 1). On **every later scan** that sees the key still closed, it is
  reloaded with `0x38`, whatever the setting. So for any key held longer than one tick the release delay is `0x38` ticks.
- It counts down once per tick while the key reads open; the release is reported when it reaches 0.
- **Tick (hypothesis):** the main loop `0x1302C7AE` calls the debounce when its time function `0x30006EF4` has advanced by more
  than `0x7C` since the last call (at `0x1302D2F6`). The same loop compares against `0x3E6` elsewhere. If the unit is
  microseconds, the tick is 125 µs (8 kHz), and `0x38` ticks are 7 ms. Our firmware uses 7 ms.

**Keymap.** `0x3000800A` remembers the active layer at press time per key (`0x2001B402[key]`, so the release uses the same
layer), and reads the entry from one of four layer tables through the pointer table `0x130452FC` (RAM `0x200105A0`,
`0x200109C0`, `0x20010B40`, `0x20010CC0`). An entry is 3 bytes, 128 entries per layer:

| Byte 0 (type) | Bytes 1, 2 | Meaning |
|---|---|---|
| `0x00` | – | none |
| `0x10` | modifier mask, HID usage | keyboard key (`10 00 29` = Esc, `10 02 00` = left Shift) |
| `0x30` | 16-bit consumer usage, little endian | media key (`30 E9 00` = Volume Up) |
| `0x50` | function, argument | vendor function (`50 02 00` = Fn; others unknown) |

If the setting byte `0x2000C1EB` is 1, the handler swaps F1–F12 (key indices 1–12) between their F-key and media meanings.

The defaults are four tables of `0x180` bytes from RAM `0x2000A2DC` (image offset `0xA2DC`). The live layers are stored in flash
sectors `0xF1000`–`0xF4000` ([flash-map.md](flash-map.md#settings-records-0xf00000xfd000-fw-113-confirmed-2026-11-13)), and in
the 2026-11-13 backup they equal the defaults. Default layer 0 (`.` = none):

| Row \ col | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | Esc | F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12 | Ins | Home | PgUp |
| 1 | \` | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 0 | - | = | Bksp | Del | End |
| 2 | Tab | Q | W | E | R | T | Y | U | I | O | P | [ | ] | \\ | . | PgDn |
| 3 | Caps | A | S | D | F | G | H | J | K | L | ; | ' | *v2B* | Enter | *v50* | *v4F* |
| 4 | LShift | *ISO \\* | Z | X | C | V | B | N | M | , | . | / | *Ro* | RShift | Up | . |
| 5 | LCtrl | LGui | LAlt | . | . | Space | . | . | . | RAlt | Fn | App | RCtrl | Left | Down | Right |
| 6 | . | . | . | . | . | . | . | . | . | . | . | . | . | . | . | . |

- The 84 keys of the layout table above all appear exactly once.
- *Italic* entries have no key in the ANSI layout: ISO `\` (`0x64`) and JIS Ro (`0x87`) are probably unpopulated ISO/JIS
  positions on a shared PCB (hypothesis). `0x2B` at (3,12) is the **display button** (fw 1.13: next display mode; with Fn
  `0x51`, key labels on/off), capless and unlit, left of the tilt buttons below the display's lower left corner
  (confirmed 2026-11-18 with M3's key log); `0x4F` at (3,15) and `0x50` at
  (3,14) are the upper (up) and lower (down) tilt buttons to the right of the display ([hardware.md](hardware.md#tilt-motor-2026-11-17)).
- Row 6 (pad 29) has no entries in any layer. Entries 112–114 (beyond the 7 × 16 matrix) hold Volume Down, Volume Up and Mute,
  perhaps for an encoder or the dongle (hypothesis).
- Layer 1 is the Fn layer (below). Layers 2 and 3 equal layer 0 without the Fn key (purpose unknown, perhaps the macOS mode).

Default layer 1 (Fn). Consumer usages are written `c` + hex; `vXX` is vendor function `XX` (argument 0 unless shown); `.` =
none. Entries that equal layer 0 are kept as they are, so Fn+letter types the letter:

| Row \ col | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | *v33* | Bri- `c070` | Bri+ `c06F` | `c223` | `c18A` | `c192` | `c183` | Prev `c0B6` | Play `c0CD` | Next `c0B5` | Mute `c0E2` | Vol- `c0EA` | Vol+ `c0E9` | *v2F* | *v31* | *v2D* |
| 1 | \` | *v34* | *v35* | *v36* | *v37* | *v38* | 6 | 7 | 8 | 9 | 0 | *v1E* | *v1D* | *v09* | *v30* | *v32* |
| 2 | Tab | Q | W | E | R | T | Y | U | I | O | P | *v20* | *v1F* | *v0A* | . | *v2A* |
| 3 | Caps | *v3B* | *v3B,1* | D | F | G | H | J | K | L | *v19* | *v1B* | *v51* | *v0C* | *v50* | *v4F* |
| 4 | *v52* | *ISO \\* | Z | X | C | V | B | N | M | PrtSc | ScrLk | Pause | *Ro* | *v18* | *v0E* | . |
| 5 | LCtrl | *v3C* | LAlt | . | . | *v39* | . | . | . | RAlt | . | App | RCtrl | *v11* | *v0F* | *v10* |
| 6 | . | . | . | . | . | . | . | . | . | . | . | . | . | . | . | . |

- The consumer usages on F3–F6 are AC Home (`0x223`), AL Email Reader (`0x18A`), AL Calculator (`0x192`) and AL Consumer
  Control Configuration (`0x183`, usually the media player).
- Most vendor functions are not decoded. Decoded (2026-11-15, [hardware.md](hardware.md#key-combinations-printed-quick-start-card)):
  `v34`–`v38` on 1–5 select the work mode (Fn+1–3 BLE channels 1–3, Fn+4 2.4 GHz, Fn+5 USB). Guesses from their
  positions (hypotheses): `v33` on Esc is the factory reset (hold Fn+Esc); `v3C` on LGui is the Windows-key lock; the
  arrow, Ins/Home/PgUp and Del/End/PgDn functions control the lighting. M3 0.9 uses `v37`/`v38` to switch its key
  output between the radio and USB; our firmware ignores all the others.
- The Fn key's own position (5,10) is empty in layer 1.

## Vendor layout table

`fw row,col` is the firmware key index from the section above.
`x`/`y`/`w` are in key units (1u = one key) for drawing.

| Key | HID usage | fw row,col | index | index → row,col | driver row,col | x,y | w |
|---|---|---|---|---|---|---|---|
| Esc | 0x29 | 0,0 | 0 | 0,0 | 0,0 | 0,0 | 1 |
| F1 | 0x3A | 0,1 | 2 | 0,2 | 0,1 | 2,0 | 1 |
| F2 | 0x3B | 0,2 | 3 | 0,3 | 0,2 | 3,0 | 1 |
| F3 | 0x3C | 0,3 | 4 | 0,4 | 0,3 | 4,0 | 1 |
| F4 | 0x3D | 0,4 | 5 | 0,5 | 0,4 | 5,0 | 1 |
| F5 | 0x3E | 0,5 | 6 | 0,6 | 0,5 | 6.5,0 | 1 |
| F6 | 0x3F | 0,6 | 7 | 0,7 | 0,6 | 7.5,0 | 1 |
| F7 | 0x40 | 0,7 | 8 | 0,8 | 0,7 | 8.5,0 | 1 |
| F8 | 0x41 | 0,8 | 9 | 0,9 | 0,8 | 9.5,0 | 1 |
| F9 | 0x42 | 0,9 | 10 | 0,10 | 0,9 | 11,0 | 1 |
| F10 | 0x43 | 0,10 | 11 | 0,11 | 0,10 | 12,0 | 1 |
| F11 | 0x44 | 0,11 | 12 | 0,12 | 0,11 | 13,0 | 1 |
| F12 | 0x45 | 0,12 | 13 | 0,13 | 0,12 | 14,0 | 1 |
| ~ | 0x35 | 1,0 | 21 | 1,0 | 1,0 | 0,1.25 | 1 |
| 1 | 0x1E | 1,1 | 22 | 1,1 | 1,1 | 1,1.25 | 1 |
| 2 | 0x1F | 1,2 | 23 | 1,2 | 1,2 | 2,1.25 | 1 |
| 3 | 0x20 | 1,3 | 24 | 1,3 | 1,3 | 3,1.25 | 1 |
| 4 | 0x21 | 1,4 | 25 | 1,4 | 1,4 | 4,1.25 | 1 |
| 5 | 0x22 | 1,5 | 26 | 1,5 | 1,5 | 5,1.25 | 1 |
| 6 | 0x23 | 1,6 | 27 | 1,6 | 1,6 | 6,1.25 | 1 |
| 7 | 0x24 | 1,7 | 28 | 1,7 | 1,7 | 7,1.25 | 1 |
| 8 | 0x25 | 1,8 | 29 | 1,8 | 1,8 | 8,1.25 | 1 |
| 9 | 0x26 | 1,9 | 30 | 1,9 | 1,9 | 9,1.25 | 1 |
| 0 | 0x27 | 1,10 | 31 | 1,10 | 1,10 | 10,1.25 | 1 |
| - | 0x2D | 1,11 | 32 | 1,11 | 1,11 | 11,1.25 | 1 |
| + | 0x2E | 1,12 | 33 | 1,12 | 1,12 | 12,1.25 | 1 |
| Back | 0x2A | 1,13 | 34 | 1,13 | 1,13 | 13,1.25 | 2 |
| Ins | 0x49 | 0,13 | 35 | 1,14 | 1,15 | 15.5,0 | 1 |
| Home | 0x4A | 0,14 | 16 | 0,16 | 1,15 | 16.5,0 | 1 |
| PgUp | 0x4B | 0,15 | 56 | 2,14 | 1,15 | 17.5,0 | 1 |
| Tap | 0x2B | 2,0 | 42 | 2,0 | 2,0 | 0,2.25 | 1.5 |
| Q | 0x14 | 2,1 | 43 | 2,1 | 2,1 | 1.5,2.25 | 1 |
| W | 0x1A | 2,2 | 44 | 2,2 | 2,2 | 2.5,2.25 | 1 |
| E | 0x08 | 2,3 | 45 | 2,3 | 2,3 | 3.5,2.25 | 1 |
| R | 0x15 | 2,4 | 46 | 2,4 | 2,4 | 4.5,2.25 | 1 |
| T | 0x17 | 2,5 | 47 | 2,5 | 2,5 | 5.5,2.25 | 1 |
| Y | 0x1C | 2,6 | 48 | 2,6 | 2,6 | 6.5,2.25 | 1 |
| U | 0x18 | 2,7 | 49 | 2,7 | 2,7 | 7.5,2.25 | 1 |
| I | 0x0C | 2,8 | 50 | 2,8 | 2,8 | 8.5,2.25 | 1 |
| O | 0x12 | 2,9 | 51 | 2,9 | 2,9 | 9.5,2.25 | 1 |
| P | 0x13 | 2,10 | 52 | 2,10 | 2,10 | 10.5,2.25 | 1 |
| [ | 0x2F | 2,11 | 53 | 2,11 | 2,11 | 11.5,2.25 | 1 |
| ] | 0x30 | 2,12 | 54 | 2,12 | 2,12 | 12.5,2.25 | 1 |
| \ | 0x31 | 2,13 | 55 | 2,13 | 2,13 | 13.5,2.25 | 1.5 |
| Del | 0x4C | 1,14 | 14 | 0,14 | 2,15 | 15.5,1.25 | 1 |
| End | 0x4D | 1,15 | 18 | 0,18 | 2,15 | 16.5,1.25 | 1 |
| PgDn | 0x4E | 2,15 | 56 | 2,14 | 2,18 | 17.5,1.25 | 1 |
| Caps | 0x39 | 3,0 | 63 | 3,0 | 3,0 | 0,3.25 | 1.75 |
| A | 0x04 | 3,1 | 64 | 3,1 | 3,1 | 1.75,3.25 | 1 |
| S | 0x16 | 3,2 | 65 | 3,2 | 3,2 | 2.75,3.25 | 1 |
| D | 0x07 | 3,3 | 66 | 3,3 | 3,3 | 3.75,3.25 | 1 |
| F | 0x09 | 3,4 | 67 | 3,4 | 3,4 | 4.75,3.25 | 1 |
| G | 0x0A | 3,5 | 68 | 3,5 | 3,5 | 5.75,3.25 | 1 |
| H | 0x0B | 3,6 | 69 | 3,6 | 3,6 | 6.75,3.25 | 1 |
| J | 0x0D | 3,7 | 70 | 3,7 | 3,7 | 7.75,3.25 | 1 |
| K | 0x0E | 3,8 | 71 | 3,8 | 3,8 | 8.75,3.25 | 1 |
| L | 0x0F | 3,9 | 72 | 3,9 | 3,9 | 9.75,3.25 | 1 |
| ; | 0x33 | 3,10 | 73 | 3,10 | 3,10 | 10.75,3.25 | 1 |
| ' | 0x34 | 3,11 | 74 | 3,11 | 3,11 | 11.75,3.25 | 1 |
| Enter | 0x28 | 3,13 | 76 | 3,13 | 3,13 | 12.75,3.25 | 2.25 |
| Shift | 0xE1 | 4,0 | 84 | 4,0 | 4,0 | 0,4.25 | 2.25 |
| Z | 0x1D | 4,2 | 85 | 4,1 | 4,1 | 2.25,4.25 | 1 |
| X | 0x1B | 4,3 | 86 | 4,2 | 4,2 | 3.25,4.25 | 1 |
| C | 0x06 | 4,4 | 87 | 4,3 | 4,3 | 4.25,4.25 | 1 |
| V | 0x19 | 4,5 | 88 | 4,4 | 4,4 | 5.25,4.25 | 1 |
| B | 0x05 | 4,6 | 89 | 4,5 | 4,5 | 6.25,4.25 | 1 |
| N | 0x11 | 4,7 | 90 | 4,6 | 4,6 | 7.25,4.25 | 1 |
| M | 0x10 | 4,8 | 91 | 4,7 | 4,7 | 8.25,4.25 | 1 |
| < | 0x36 | 4,9 | 92 | 4,8 | 4,8 | 9.25,4.25 | 1 |
| > | 0x37 | 4,10 | 93 | 4,9 | 4,9 | 10.25,4.25 | 1 |
| ? | 0x38 | 4,11 | 94 | 4,10 | 4,10 | 11.25,4.25 | 1 |
| Shift | 0xE5 | 4,13 | 96 | 4,12 | 4,12 | 12.25,4.25 | 2.75 |
| Up | 0x52 | 4,14 | 99 | 4,15 | 4,14 | 16.5,4.25 | 1 |
| Ctrl | 0xE0 | 5,0 | 105 | 5,0 | 5,0 | 0,5.25 | 1.25 |
| Win | 0xE3 | 5,1 | 106 | 5,1 | 5,1 | 1.25,5.25 | 1.25 |
| Alt | 0xE2 | 5,2 | 107 | 5,2 | 5,2 | 2.5,5.25 | 1.25 |
| Space | 0x2C | 5,5 | 110 | 5,5 | 5,5 | 3.75,5.25 | 6.25 |
| Alt | 0xE6 | 5,9 | 115 | 5,10 | 5,9 | 10,5.25 | 1.25 |
| Fn | 0xAF | 5,10 | 116 | 5,11 | 5,10 | 11.25,5.25 | 1.25 |
| APP | 0x65 | 5,11 | 118 | 5,13 | 5,12 | 12.5,5.25 | 1.25 |
| Ctrl | 0xE4 | 5,12 | 118 | 5,13 | 5,12 | 13.75,5.25 | 1.25 |
| Left | 0x50 | 5,13 | 119 | 5,14 | 5,13 | 15.5,5.25 | 1 |
| Down | 0x51 | 5,14 | 120 | 5,15 | 5,14 | 16.5,5.25 | 1 |
| Right | 0x4F | 5,15 | 121 | 5,16 | 5,15 | 17.5,5.25 | 1 |

