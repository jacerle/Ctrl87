# Layout and key matrix

Source: the vendor web driver's layout file `36b0_2009_0.json` (CTRL87). **Not verified on
the hardware.** The vendor data has inconsistencies (see below).

- Logical matrix: **6 rows × 21 columns** (`matrix: {rows: 6, cols: 21}`).
- 84 keys. There is no PrtSc/ScrLk/Pause; the dot-matrix display sits in that position. The
  nav cluster (Ins/Home/PgUp and Del/End/PgDn) is shifted up one row compared with a normal TKL.
- Each key has `index`, which appears to be `row * 21 + col` in the firmware's key table. The
  driver's own `row`/`col` fields do not agree with `index` and look hand-edited. We list both.
- Errors in the vendor data:
  - PgUp and PgDn both have `index` 56;
  - Menu (APP) and right Ctrl both have `index` 118.

  The hardware positions must be confirmed, e.g. with the driver's key test or by reading the matrix scan code.
- **Hardware matrix (2026-11-13, static analysis):** the firmware scans **7 rows × 16 columns** with the SoC's key-scan block
  (scan code = row × 16 + column) and maps the scan codes to the logical table above. Pins and details are in
  [hardware.md](hardware.md#key-matrix-from-the-apps-kscan-configuration-fw-113). The mapping table itself is not decoded yet.

`x`/`y`/`w` are in key units (1u = one key) for drawing.

| Key | HID usage | index | index → row,col | driver row,col | x,y | w |
|---|---|---|---|---|---|---|
| Esc | 0x29 | 0 | 0,0 | 0,0 | 0,0 | 1 |
| F1 | 0x3A | 2 | 0,2 | 0,1 | 2,0 | 1 |
| F2 | 0x3B | 3 | 0,3 | 0,2 | 3,0 | 1 |
| F3 | 0x3C | 4 | 0,4 | 0,3 | 4,0 | 1 |
| F4 | 0x3D | 5 | 0,5 | 0,4 | 5,0 | 1 |
| F5 | 0x3E | 6 | 0,6 | 0,5 | 6.5,0 | 1 |
| F6 | 0x3F | 7 | 0,7 | 0,6 | 7.5,0 | 1 |
| F7 | 0x40 | 8 | 0,8 | 0,7 | 8.5,0 | 1 |
| F8 | 0x41 | 9 | 0,9 | 0,8 | 9.5,0 | 1 |
| F9 | 0x42 | 10 | 0,10 | 0,9 | 11,0 | 1 |
| F10 | 0x43 | 11 | 0,11 | 0,10 | 12,0 | 1 |
| F11 | 0x44 | 12 | 0,12 | 0,11 | 13,0 | 1 |
| F12 | 0x45 | 13 | 0,13 | 0,12 | 14,0 | 1 |
| ~ | 0x35 | 21 | 1,0 | 1,0 | 0,1.25 | 1 |
| 1 | 0x1E | 22 | 1,1 | 1,1 | 1,1.25 | 1 |
| 2 | 0x1F | 23 | 1,2 | 1,2 | 2,1.25 | 1 |
| 3 | 0x20 | 24 | 1,3 | 1,3 | 3,1.25 | 1 |
| 4 | 0x21 | 25 | 1,4 | 1,4 | 4,1.25 | 1 |
| 5 | 0x22 | 26 | 1,5 | 1,5 | 5,1.25 | 1 |
| 6 | 0x23 | 27 | 1,6 | 1,6 | 6,1.25 | 1 |
| 7 | 0x24 | 28 | 1,7 | 1,7 | 7,1.25 | 1 |
| 8 | 0x25 | 29 | 1,8 | 1,8 | 8,1.25 | 1 |
| 9 | 0x26 | 30 | 1,9 | 1,9 | 9,1.25 | 1 |
| 0 | 0x27 | 31 | 1,10 | 1,10 | 10,1.25 | 1 |
| - | 0x2D | 32 | 1,11 | 1,11 | 11,1.25 | 1 |
| + | 0x2E | 33 | 1,12 | 1,12 | 12,1.25 | 1 |
| Back | 0x2A | 34 | 1,13 | 1,13 | 13,1.25 | 2 |
| Ins | 0x49 | 35 | 1,14 | 1,15 | 15.5,0 | 1 |
| Home | 0x4A | 16 | 0,16 | 1,15 | 16.5,0 | 1 |
| PgUp | 0x4B | 56 | 2,14 | 1,15 | 17.5,0 | 1 |
| Tap | 0x2B | 42 | 2,0 | 2,0 | 0,2.25 | 1.5 |
| Q | 0x14 | 43 | 2,1 | 2,1 | 1.5,2.25 | 1 |
| W | 0x1A | 44 | 2,2 | 2,2 | 2.5,2.25 | 1 |
| E | 0x08 | 45 | 2,3 | 2,3 | 3.5,2.25 | 1 |
| R | 0x15 | 46 | 2,4 | 2,4 | 4.5,2.25 | 1 |
| T | 0x17 | 47 | 2,5 | 2,5 | 5.5,2.25 | 1 |
| Y | 0x1C | 48 | 2,6 | 2,6 | 6.5,2.25 | 1 |
| U | 0x18 | 49 | 2,7 | 2,7 | 7.5,2.25 | 1 |
| I | 0x0C | 50 | 2,8 | 2,8 | 8.5,2.25 | 1 |
| O | 0x12 | 51 | 2,9 | 2,9 | 9.5,2.25 | 1 |
| P | 0x13 | 52 | 2,10 | 2,10 | 10.5,2.25 | 1 |
| [ | 0x2F | 53 | 2,11 | 2,11 | 11.5,2.25 | 1 |
| ] | 0x30 | 54 | 2,12 | 2,12 | 12.5,2.25 | 1 |
| \ | 0x31 | 55 | 2,13 | 2,13 | 13.5,2.25 | 1.5 |
| Del | 0x4C | 14 | 0,14 | 2,15 | 15.5,1.25 | 1 |
| End | 0x4D | 18 | 0,18 | 2,15 | 16.5,1.25 | 1 |
| PgDn | 0x4E | 56 | 2,14 | 2,18 | 17.5,1.25 | 1 |
| Caps | 0x39 | 63 | 3,0 | 3,0 | 0,3.25 | 1.75 |
| A | 0x04 | 64 | 3,1 | 3,1 | 1.75,3.25 | 1 |
| S | 0x16 | 65 | 3,2 | 3,2 | 2.75,3.25 | 1 |
| D | 0x07 | 66 | 3,3 | 3,3 | 3.75,3.25 | 1 |
| F | 0x09 | 67 | 3,4 | 3,4 | 4.75,3.25 | 1 |
| G | 0x0A | 68 | 3,5 | 3,5 | 5.75,3.25 | 1 |
| H | 0x0B | 69 | 3,6 | 3,6 | 6.75,3.25 | 1 |
| J | 0x0D | 70 | 3,7 | 3,7 | 7.75,3.25 | 1 |
| K | 0x0E | 71 | 3,8 | 3,8 | 8.75,3.25 | 1 |
| L | 0x0F | 72 | 3,9 | 3,9 | 9.75,3.25 | 1 |
| ; | 0x33 | 73 | 3,10 | 3,10 | 10.75,3.25 | 1 |
| ' | 0x34 | 74 | 3,11 | 3,11 | 11.75,3.25 | 1 |
| Enter | 0x28 | 76 | 3,13 | 3,13 | 12.75,3.25 | 2.25 |
| Shift | 0xE1 | 84 | 4,0 | 4,0 | 0,4.25 | 2.25 |
| Z | 0x1D | 85 | 4,1 | 4,1 | 2.25,4.25 | 1 |
| X | 0x1B | 86 | 4,2 | 4,2 | 3.25,4.25 | 1 |
| C | 0x06 | 87 | 4,3 | 4,3 | 4.25,4.25 | 1 |
| V | 0x19 | 88 | 4,4 | 4,4 | 5.25,4.25 | 1 |
| B | 0x05 | 89 | 4,5 | 4,5 | 6.25,4.25 | 1 |
| N | 0x11 | 90 | 4,6 | 4,6 | 7.25,4.25 | 1 |
| M | 0x10 | 91 | 4,7 | 4,7 | 8.25,4.25 | 1 |
| < | 0x36 | 92 | 4,8 | 4,8 | 9.25,4.25 | 1 |
| > | 0x37 | 93 | 4,9 | 4,9 | 10.25,4.25 | 1 |
| ? | 0x38 | 94 | 4,10 | 4,10 | 11.25,4.25 | 1 |
| Shift | 0xE5 | 96 | 4,12 | 4,12 | 12.25,4.25 | 2.75 |
| Up | 0x52 | 99 | 4,15 | 4,14 | 16.5,4.25 | 1 |
| Ctrl | 0xE0 | 105 | 5,0 | 5,0 | 0,5.25 | 1.25 |
| Win | 0xE3 | 106 | 5,1 | 5,1 | 1.25,5.25 | 1.25 |
| Alt | 0xE2 | 107 | 5,2 | 5,2 | 2.5,5.25 | 1.25 |
| Space | 0x2C | 110 | 5,5 | 5,5 | 3.75,5.25 | 6.25 |
| Alt | 0xE6 | 115 | 5,10 | 5,9 | 10,5.25 | 1.25 |
| Fn | 0xAF | 116 | 5,11 | 5,10 | 11.25,5.25 | 1.25 |
| APP | 0x65 | 118 | 5,13 | 5,12 | 12.5,5.25 | 1.25 |
| Ctrl | 0xE4 | 118 | 5,13 | 5,12 | 13.75,5.25 | 1.25 |
| Left | 0x50 | 119 | 5,14 | 5,13 | 15.5,5.25 | 1 |
| Down | 0x51 | 120 | 5,15 | 5,14 | 16.5,5.25 | 1 |
| Right | 0x4F | 121 | 5,16 | 5,15 | 17.5,5.25 | 1 |

