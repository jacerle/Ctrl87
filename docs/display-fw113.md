# fw 1.13's display: pictures, animations, and how to extract them

Static analysis of fw 1.13 (`c87_keyboard_0113.bin`, Ghidra import at `0x13002000`, decompiled in
`work/out/all113.c`) and the original flash dump `work/xloader/flash-1.bin`, 2026-11-18. Each image format was
checked by rendering it with [`tools/c87-display-images.py`](../tools/c87-display-images.py): every group came out as a
recognisable picture, upright, in sensible colours. That is the evidence for the formats below. The rendered pictures
are the vendor's artwork: keep them under `work/` and do not commit them.

The display is pixels 89–280 of the WS2812 chain that also lights the keys
([hardware.md](hardware.md#led-chain-and-iodma-fw-113-static-2026-11-15)). Its settings and Fn keys are in
[lighting-fw113.md](lighting-fw113.md) (section 2, `C1E1`–`C1E9`, `C1FF`, `C203`).

## Where the data is

**Address arithmetic.** fw 1.13 links its flash-resident part, `ABIN` header included, at `0x13002000`. So:

- update file offset = fw address − `0x13002000`;
- flash offset = fw address − `0x13002000` + `0x78000` with fw 1.13 in bank B (as in both original dumps and on the
  keyboard now), or + `0x2000` with it in bank A;
- `.data` initial values: RAM `0x2000xxxx` = image offset + `0x20002000` (so `0x2000C1C4` is at image offset
  `0xA1C4`), and the fw view of the same bytes is RAM address − `0x0D000000` (`0x2000D05C` → `0x1300D05C`).

The update file and bank B differ only in `bin_boot_ver` (`0x24`) and the header CRC (`0x3C`), so the offsets agree.

| fw address | Update-file offset | What | Format | Count |
|---|---|---|---|---|
| `0x130482A0` | `0x462A0` | Pixel map: LED of pixel (row r, column c) | u16 LE, 12 × 16 | = `89 + 16 r + c` (checked) |
| `0x13048420` | `0x46420` | Hue wheel (also used by the key effects) | RGB, 256 entries | |
| `0x130488EC`–`0x1304894C` | `0x468EC`… | Status pictures: USB, 2.4 GHz, battery low / middle / high | mono, 24 bytes | 5, contiguous |
| `0x13048964` | `0x46964` | Breathing curve (also the key effects') | bytes | 128 |
| `0x13048DAC`–`0x13048E24` | `0x46DAC`… | Status pictures: start-up (heart outline), Windows, Apple, BT1, BT2, BT3 | mono, 24 bytes | 6, contiguous |
| `0x13048E3C` | `0x46E3C` | Display mode 1 ("blinking eyes") frames | mono, 24 bytes | 7 |
| `0x130452C4` | `0x432C4` | Mode 1's frame order: `0 3 6 6 6 4 3 3 3 4 6 6 6` | bytes | 13 |
| `0x130452B8` | `0x432B8` | Pointers to the BT1–BT3 pictures | u32 LE | 3 |
| `0x13048EE4` | `0x46EE4` | Pointers to mode 2's frames ("dinosaur breathing fire") | u32 LE | 24 |
| `0x13048F44` | `0x46F44` | Pointers to mode 3's frames ("hacker code rain") | u32 LE | 30 |
| `0x13048FBC` | `0x46FBC` | Colour table for the colour keys: red, orange, yellow, green, cyan, blue, purple, white `64 64 64` | RGB | 8 |
| `0x13049228`–`0x13050BA8` | `0x47228`–`0x4EBA8` | The frames of modes 3 and 2, back to back, **in reverse order** (mode 3 frame 29 first; mode 2 frame 0 at `0x13050968`) | BGR, 576 bytes | 54 |
| `0x13050BA8` | `0x4EBA8` | Key labels: image n is the label of key index n (row × 16 + column) | mono, 24 bytes | 96 (86 drawn; the 10 slots without a key are blank) |
| `0x1300D05C` | `0xB05C` | `.data` (RAM `0x2000D05C`): default custom picture, a red heart | RGB565, `0x180` bytes | 1 |
| `0x1300D1DC` | `0xB1DC` | `.data` (RAM `0x2000D1DC`): default GIF frame, every pixel `0xE318` (pink) | RGB565, `0x180` bytes | 1 |

The bytes after key label 95 (`0x13051128`) are not pictures (rendered, they are noise), although the key handler
accepts n < `0x70`: matrix row 6 has no keys.

**The user's own pictures** (uploaded with the vendor's web driver) are not in the firmware but in the settings area of
the flash, so only a flash dump (or the keyboard itself) has them:

| Flash offset | What | Format |
|---|---|---|
| `0xFC000` | Record type 12 (RAM `0x20010420`): mode 4's custom picture. Append log of `0x180`-byte records: the last written one counts. Written from `0x2000D05C` when blank. | RGB565 |
| `0xFD000` + n · `0x180` | Mode 5's GIF frames, n < `C1FF` (at most 32, so the area ends at `0x100000`). Written from `0x2000D1DC` (one frame) when blank (`0x130251AA`). | RGB565 |
| `0xF0000`, byte 59 of the last 64-byte record | `C1FF`, the number of GIF frames (default 1) | byte |

In `flash-1.bin` (original state) both hold the defaults: the heart at `0xFC000` and one pink frame, `C1FF` = 1.

## Formats

- **Mono, 24 bytes:** 12 rows from the top, 2 bytes each; bit c of the first byte is column c (0 at the left), bit c of
  the second is column 8 + c. That is a u16 LE per row with bit c = column c, the layout of M3's `display::Image`.
  Lit pixels take a colour from the drawing code; unlit pixels are dark.
- **BGR, 576 bytes:** 192 pixels row by row from the top left, 3 bytes each **in the order B, G, R** (the renderer
  takes R from byte 2; read the other way the dinosaur's fire is blue). Values 0–255, scaled by the display brightness
  when drawn.
- **RGB565, `0x180` bytes:** 192 pixels row by row, u16 **little-endian**; fw 1.13 expands them as R = `v >> 8 & 0xF8`,
  G = `(v >> 5) << 2` (low 8 bits), B = `v << 3` (low 8 bits). The web driver packs them the same way
  (`index.js`: `r>>3<<11 | g>>2<<5 | b>>3`, low byte first).
- **LED order:** the renderer writes pixel (r, c) to LED `0x130482A0[16 r + c]`, which equals `89 + 16 r + c`; the
  RGB565 modes write LED `89 + i` for pixel i directly. Row 0 is the top, column 0 the left (confirmed on silicon with
  M3 0.20's `led image`).

## How fw 1.13 draws them

**Timing** ([lighting-fw113.md](lighting-fw113.md#3-engine)): the renderer `0x1301E250` runs every 1 ms; a frame goes to
the LEDs every 20 ms. The display tick `0x2001B640` counts up every max(speed value, 1) ms (`C1E4`, 0–4, default 2).
The display brightness `C1E3` (0–80 in steps of 20, default 40) scales each channel as `c · bri >> 8` (`0x1301CB34`).

**Modes** (`C1E2`, after the key effects in `0x1301E250`; set up by `0x1301DDC2` on a mode change):

| Mode | Data | Behaviour |
|---|---|---|
| 0 | | Dark (pixels cleared every 30 ticks, `0x1301CE0A`). |
| 1 "blinking eyes" (眨眼睛) | mono `0x13048E3C`, order `0x130452C4` | One step every 6 ticks; the picture moves to the next of the 13 order entries every 10 steps. Lit pixels: fixed colour (mix 0): `C1E7–E9` × breathing curve [`p` + 4 · row, wrapping after 126] × bri, `p` fixed (0), so a static vertical gradient; rainbow (mix 1, default): wheel[`p` + 8 · row] × bri with `p` one lower each step, so the rows' hues scroll. |
| 2 "dinosaur breathing fire" (恐龙喷火) | BGR, pointers `0x13048EE4` | Frame `p` every 30 ticks, `p` = 0 … 23, then 0. × bri. Colour keys do nothing. |
| 3 "hacker code rain" (黑客代码雨) | BGR, pointers `0x13048F44` | Frame `p` (0 … 29) every `0x2001B890` ms (counted in ms, not ticks), starting at 140. **Each key press makes it 2 ms faster** (down to 20 ms; `0x3000800A`); while no key is held it slows by 2 ms per 100 ms, back up to 140. Colour keys do nothing; key labels do not show. |
| 4 custom picture | RGB565 record 12 | Redrawn every 20 ticks, × bri (static). |
| 5 GIF | RGB565 `0xFD000` | Frame n every 30 ticks, n = 0 … `C1FF` − 1, read from flash into `0x20010420` for each frame. × bri. |

Mode keys and settings: [lighting-fw113.md](lighting-fw113.md#1-lighting-keys) (Fn+PgDn on/off, Fn+PgUp colour, Fn+Ins/Del
brightness, Fn+Home/End speed). `v2B` (next mode) sits at matrix (3,12) on layer 0: **the display button**, a capless,
unlit button left of the tilt buttons, just below the display's lower left corner (confirmed on M3 0.34, 2026-11-18
10:40: `log on` showed `key (3,12) down Vendor(43, 0)` for each press). `v2C` (previous mode) is on no key. With Fn the
same button is `v51`, the key-label switch.

**Key labels** (`0x3000800A`, the key handler, and `0x1301CBCE`): on a key press, in display modes 0, 1, 2, 4 and 5,
when the display is on, `C203` = 0 and nothing of higher rank shows (battery, start-up, connection status except on USB), the display
shows the pressed key's label, image n = key index. Colour: fixed `C1E7–E9`, or with mix 1 a per-pixel hue that starts
at column · 16 when the label appears and moves 12 on at each redraw (each key press). × bri. It goes away 2 s after
it appeared (`0x2001B88D` counts 20 ms steps to 100; further presses redraw but do not extend it). `C203` (toggled by
`v51`, also on (3,12), layer 1) switches the labels off. The picture is chosen by key index, not by keycode, so with
Fn held a key shows its base label (inference: Fn+F1 shows "F1").

**Status pictures** (drawn in one colour by `0x1301CE68`, not scaled by bri; the order is the renderer's priority):

| Picture | When | Colour |
|---|---|---|
| Start-up heart outline `0x13048DAC` | After power-on (`0x2001B648` byte 1, set in the main loop's start `0x1302C642`): fades in 0 → 20 and out again one level per 8 ticks of 2 ms, three times (about 2 s), then mode set-up | white, level 0–20 |
| BT1–BT3 / 2.4 GHz / USB, `0x13048DF4`/`E0C`/`E24`, `0x13048904`, `0x130488EC` | Connection status `0x2001AD33` (connecting, pairing; blinking with `AD34` 1 fast / 2 slow), by work mode `0x2000E52C` (2 BT with channel `E52D`, 1 2.4 GHz, else USB) | BT blue `0x28`, 2.4 GHz green `0x28`, USB white `0x14` |
| Windows / Apple logo `0x13048DC4` / `0x13048DDC` | 3 s after Fn+A / Fn+S (`v3B` 0/1: Windows / Mac mode) | light blue `14 1E 28` |
| Battery low / middle / high `0x1304891C` / `934` / `94C` | While Fn+Space (`v39`, `0x2001AD18`) is held: charge < 30 %, < 70 %, else; charging blinks (0.8 s on, 0.8 s off), full shows green | red / yellow / green `0x28` |
| Same connection pictures | After a connection key is held for about 60 polls (`0x2001B8CD`, `0x13021F58`) | as above |

## How to extract them

`tools/c87-display-images.py` does all of the above (standard library only):

```sh
tools/c87-display-images.py list   work/fw/c87_keyboard_0113.bin          # the table above, with counts
tools/c87-display-images.py render work/fw/c87_keyboard_0113.bin work/display
tools/c87-display-images.py render work/xloader/flash-1.bin work/display-flash1   # + the user's picture and GIF
```

`render` writes a PNG per image (`<group>/NNN.png`), a contact sheet per group (`<group>.png`) and APNG animations of
modes 1, 2, 3 and 5 at the default speed (`<mode>-anim.png`). It accepts the update file or a 1 MiB dump (fw 1.13 in
bank B or A, found by the first 20 bytes of its `ABIN` header and checked by the payload CRC-32 `0x31E4E3F1`).

By hand, for one group: take the fw address from the table, subtract `0x13002000` (and add the bank's flash offset for
a dump), read 24 bytes per mono image, follow the pointer tables for the BGR frames (each pointer is a fw address), and
decode as in [Formats](#formats).

**For a later automatic tool, or another firmware version.** All addresses here are fw 1.13's; another version moves
them. Ways to find them again, from the most to the least robust:

1. The pixel map: 192 u16 values 89, 90, …, 280 (bytes `59 00 5A 00 …`); the renderer `0x1301E250` and the label
   code `0x1301CBCE` reference it, and the hue wheel follows it directly (`0x13048420` = map + `0x180`).
2. The renderer: the function that switches on the display mode (`C1E2` − 1) after the key effects and calls the flash
   read `0x130255A2(n · 0x180 + 0xFD000, buf, 0x180)`: the constant `0xFD000` and the multiplier `0x180` identify mode 5.
   Its mode 1 case loads the order table and the mono base (`0x13048E3D` + 24 n, one byte in), modes 2 and 3 index the
   two pointer tables with the frame counter and compare it with 23 and 29.
3. The key labels: the label code multiplies the key index by 24 and adds the base (`0x13050BA8`); the first image is
   "ESC" and image 17 a large "1", which a check can test.
4. The status pictures: arguments of the one-colour draw `0x1301CE68(picture, r, g, b)`.
5. The user's pictures: fixed flash offsets `0xFC000` and `0xFD000` (the SDK's settings area; the update file does not
   move them), `C1FF` at byte 59 of the settings record.

A tool for stock keyboards could also read the pictures straight off the keyboard: M3 does so at run time through the
XIP window (bank B at `0x78000`), and the user's own pictures need the same flash reads at `0xFC000`/`0xFD000`.

## Open

- The meaning of the two pictures at `0x130488EC` (USB, by its use) and `0x13048904` (2.4 GHz) is inferred from the
  work-mode values; the work-mode numbering (`E52C` 0/1/2) is from the code, not tried.
- How the web driver uploads the custom picture and the GIF (`0x13025602` writes the GIF frames at `0xFD000` from host
  packets): not analysed.
- On silicon: none of the modes, labels or status pictures was watched under fw 1.13 for this note; the formats rest
  on the renders and on M3 0.20, which showed key labels 0 and 17 correctly.
