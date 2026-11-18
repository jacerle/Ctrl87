# fw 1.13 lighting engine: static analysis (2026-11-17)

Source: `work/fw/c87_keyboard_0113.bin`, Ghidra project `work/ghidra` (read-only). Scratch output in `work/out/`:
`all113.c` (all 1562 functions decompiled, made with `work/out/scripts/C87DecompAll.java`), `le250.c` (the render
function), `k800a.c` (key-event handler), `helpers2.c`, `lr-pm.c`, `lr-xrefs*.txt`, `lr-ad02*.txt`, and `lr-tables.py` /
`lr-tables.txt` (table dump). Nothing was sent to the keyboard.

Marks: **[C]** = read from the code (decompiled or disassembled); **[I]** = inference.

Terms used below:
- **ms tick**: one pass of the LED block of the main loop, about 1 ms (see section 3).
- **E-tick**: the effect tick, `speed + 2` ms tick (section 3).
- **wheel(i)**: entry `i` (0–255) of the 256 × RGB table `0x13048420` (hue wheel, section 3).
- **breath(i)**: entry `i` (0–127) of the 128-byte table `0x13048964` (triangle wave, section 3).
- **bri**: backlight brightness `0x2000C1C7`; **scale(c, x)** = `c · x >> 8` per channel.
- **grid**: `0x13048720`, 17 columns × 6 rows, byte `col·6 + row` = LED number, `0xFF` = no LED.
- **fixed colour**: `0x2000C1CB/CC/CD` (R, G, B), **mix**: `0x2000C1C9` (0 = fixed colour, 1 = rainbow/wheel).

## 1. Lighting keys

Key events reach the vendor-function dispatcher `0x13020B40(func, arg, pressed)` from the key handler `0x3000800A`
(action type `0x50`). `pressed` = 1 on press, 0 on release. If `0x2000C200` = 1 (a "function lock", toggled by function
`0x4B`, not in the default layers) every function except `0x4B` and 1–8 is ignored [C]. The switch is on `func − 9`
(jump table at `0x13020B82`) [C].

Keys from the default Fn layer (layout.md); "release"/"press" = the edge the action runs on [C]:

| Key | Func | Action | Edge |
|---|---|---|---|
| Fn+Bksp | `v09` | Backlight on/off: toggles `0x2000C1C5` (1 = off). Turning on with bri = 0 sets bri = `0x50`. | release |
| Fn+\ | `v0A` | Next backlight mode (`0x2000C1C6`): 1→2→…→20→**0**→1; custom (`0xFD`/`0xFE`) → 1. Ignored while off. | release |
| (none) | `v0B` | Previous mode: 0→20, custom→1, else −1 (1→0). | release |
| Fn+Enter | `v0C` | Next colour (section 2). Ignored when off, or mode 0, 2 or custom. | press |
| (none) | `v0D` | Previous colour. | press |
| Fn+Up | `v0E` | Brightness +20 (`0x14`); from ≥ 60 (`0x3C`) it goes to 80 (`0x50`) and the limit blink fires. Ignored when off or mode 0. | press |
| Fn+Down | `v0F` | Brightness −20; from ≤ 20 to 0 with the limit blink. Ignored when off or mode 0. | press |
| Fn+Right | `v10` | Speed value −1 (= faster), min 0; reaching 0 fires the limit blink. Ignored when off, mode 0, custom. | press |
| Fn+Left | `v11` | Speed value +1 (= slower), max 4; reaching 4 fires the limit blink. | press |
| (none) | `v12` | "Pick colour": arms `0x2001AD31`; the next key press takes its colour from the per-cell table `0x13048A4C` (Space = rainbow, sets mix = 1). Not in modes 0, 2, 12, custom. | press |
| (none) | `v13`–`v17` | Select custom 1–5 (mode `0xFD`, `0x2000C1CE` = 0–4). Pressing the active one again toggles the custom edit mode `0x2001AD2F`; leaving it saves record 6–10. | release |
| Fn+RShift | `v18` | Logo (LEDs 0–4) on/off: `0x2000C1CF` (1 = off); turning on with logo bri 0 sets `0x50`. | release |
| Fn+; | `v19` | Next logo mode `0x2000C1D0`: 0→1→2→3→4→0. (`v1A` = previous.) | release |
| Fn+' | `v1B` | Next logo colour (same scheme as `v0C`, on `0x2000C1D3/D4/D5–D7`). Ignored for logo mode 0, 2. (`v1C` = previous.) | press |
| Fn+= | `v1D` | Logo brightness +20 (`0x2000C1D1`, max 80, limit blink). | press |
| Fn+- | `v1E` | Logo brightness −20 (min 0, limit blink). | press |
| Fn+] | `v1F` | Logo speed value −1 (`0x2000C1D2`, min 0). | press |
| Fn+[ | `v20` | Logo speed value +1 (max 4). | press |
| Fn+PgDn | `v2A` | Display (16 × 12 matrix) on/off: `0x2000C1E1` (1 = off); on with bri 0 → `0x50`. | release |
| (3,12) layer 0 | `v2B` | Next display mode `0x2000C1E2`: 0–4 → +1, 5 → 1. (`v2C` = previous, 0→5.) | release |
| Fn+PgUp | `v2D` | Next display colour (`0x2000C1E5/E6/E7–E9`). Ignored for display mode 0, 3. (`v2E` = previous.) | press |
| Fn+Ins | `v2F` | Display brightness +20 (`0x2000C1E3`, max 80). | press |
| Fn+Del | `v30` | Display brightness −20 (min 0). | press |
| Fn+Home | `v31` | Display speed value −1 (`0x2000C1E4`, min 0). | press |
| Fn+End | `v32` | Display speed value +1 (max 4). | press |
| Fn+Esc | `v33` | Factory reset after **holding ~3 s** (`0x2001B476`; see "hold" below): `0x130251AA(1)` erases and rewrites all settings records, reloads them, then the whole keyboard flashes 3 times. | hold |
| Fn+1…5 | `v34`–`v38` | Work mode (known). | |
| Fn+Space | `v39` | While held (`0x2001AD18`): keys go dark and keys 1–0 show the battery gauge (known table `0x13045294`). | press/release |
| Fn+A / Fn+S | `v3B` arg 0/1 | Win/Mac layout mode `0x2000C1EB` = arg; Mac clears Win-lock. | release |
| Fn+LGui | `v3C` | Win-key lock `0x2000C1EC` toggle (in Mac mode it can only be cleared). While locked, the LGui LED (79) is white `0x4F` (`0x1301CF34`) [C]. | release |
| (3,12) layer 1 | `v51` | Toggles `0x2000C203`, a display drawing option (two image-draw paths in `0x1301CBCE`; probably flip/orientation [I]). | release |
| Fn+LShift | `v52` | While held, releasing Enter makes the keyboard type the vendor's URL as Alt-codes (`0x3000800A`) [C]. Not lighting. | |

Other lighting-related functions, not in the default layers [C]: `v3D` toggles `0x2000C1ED` and releases W/A/S/D and the
arrows (WASD/arrow swap [I]), with a 1- or 3-blink on the logo; `v41` = LED test (`0x2001AD1F`: whole chain one colour; a
key with matrix code `0x55` cycles red/green/blue/white `0x1E`, any other key ends the test); `v42` (hold ~3 s) toggles
`0x2000C202`, **"all keyboard lighting off"** (keys and display dark, logo too except indicators); turning it off flashes
the keyboard twice, turning it on flashes once and restores bri `0x50` if it was 0. `v3A` (hold) toggles `0x2000C1EA`
(6KRO/NKRO [I]); `v4D` (hold) toggles Win/Mac; `v4E` (hold) toggles `0x2000C201` and sends key `0x39` (Caps Lock).

**Hold rule** [C]: `0x13021F58` runs every ~49 ms (main loop: `0x13010C8A()` ms − last > `0x30`). Its counter
`0x2001B480` is cleared by every event of the hold keys; when it passes `0x3B` (60 calls ≈ 2.9 s) it acts on whichever
hold flag (`0x2001B476` factory reset, `B620` Win/Mac, `B621` `C1EA`, `B622` all-off, `B623` `C201`) is still set. Release
clears the flag, so a short press does nothing.

**Limit blink** [C]: `0x2001AD19` = N, `0x2001AD1A` = 0 → `0x130233F8` lights LEDs 0–4 white `0x50` while `AD1A` < 20
(10 ms units, so 200 ms), dark until `AD1A` ≥ 40, then `N − 1`: N blinks of 200 ms on / 200 ms off. Brightness/speed limits
use N = 3.

**After every change** the dispatcher (or the case) calls `0x13025484(1, 1)`: request to save the general settings record
(section 2). Mode, colour and on/off changes also call `0x1301E124` (reset the key-effect state, section 4); logo changes
call `0x13023DE0` (reset logo state), display changes `0x1301DDC2`.

## 2. Lighting state

All lighting settings sit in the 64-byte general settings block **`0x2000C1C4`** (record type 1, sector `0xF0000`,
flash-map.md). Byte offsets match the vendor driver's 64-byte `funcInfo` array (`index.js`, functions `goe`/`_v`):
offset 1 = `lightSwitch`, 2 = `lightMode`, … [C for the firmware use; driver names from the JS]. Defaults = the
initial `.data` bytes at file offset `0xA1C4` (SRAM image copy) [C; that `.data` is the initial value is I, consistent
with debounce = 1 in the backup].

| Addr | Off | Meaning | Range / rule | Default |
|---|---|---|---|---|
| `C1C5` | 1 | Backlight off flag (driver: `lightSwitch`) | 0 = on, ≠0 = off | 0 |
| `C1C6` | 2 | Backlight mode | 0 (keys dark), 1–20, `0xFD` = custom (driver 253–257 = `0xFD` + custom index) | 1 |
| `C1C7` | 3 | Brightness | keys: 0, 20, 40, 60, 80; host may write any byte | `0x50` |
| `C1C8` | 4 | Speed value (driver: `maxSpeed − speed`) | 0 (fast) – 4 (slow) | 1 |
| `C1C9` | 5 | Mix/rainbow (driver `lightMixColor`) | 0 = fixed colour, 1 = wheel | 1 |
| `C1CA` | 6 | Colour index | 0–7 | 0 |
| `C1CB–CD` | 7–9 | Fixed colour R, G, B | copied from colour table on colour keys; host may write any RGB | `FF 00 00` |
| `C1CE` | 10 | Custom index | 0–4 | 0 |
| `C1CF` | 11 | Logo off flag | | 0 |
| `C1D0` | 12 | Logo mode | 0–4 | 1 |
| `C1D1` | 13 | Logo brightness | 0–80 | `0x50` |
| `C1D2` | 14 | Logo speed value | 0–4 | 3 |
| `C1D3`/`C1D4`/`C1D5–D7` | 15–19 | Logo mix, colour index, RGB | | 1, 0, `FF 00 00` |
| `C1D8–C1E0` | 20–28 | A third zone (driver: side light) with the same layout | not referenced by the render code found | 0, 1, `0x50`, 3, 1, 0, `FF 00 00` |
| `C1E1` | 29 | Display off flag | | 0 |
| `C1E2` | 30 | Display mode | 1–5 (0 = dark) | 1 |
| `C1E3` | 31 | Display brightness | 0–80 | `0x28` |
| `C1E4` | 32 | Display speed value | 0–4 | 2 |
| `C1E5`/`C1E6`/`C1E7–E9` | 33–37 | Display mix, colour index, RGB | | 1, 0, `FF 00 00` |
| `C1EA`…`C1F1` | 38–45 | 6KRO/NKRO [I], Win/Mac, Win lock, WASD swap [I], debounce, default layer, …, media lock | | 1,0,0,0,1,0,0,0 |
| `C1F2–F4` | 46–48 | Sleep time, 24-bit LE, seconds | 0 = never, else ≥ 5 | 180 |
| `C1F5–F7` | 49–51 | Deep-sleep time, seconds | | 180 |
| `C1FF` | 59 | Number of GIF frames for display mode 5 | | |

`0x2000C200` (function lock), `C201`, `C202` (all-off) and `C203` are offsets 60–63, inside the 64-byte record, so they
are saved with it [I].

**Colour cycle** (`v0C`) [C]: states (mix, index) go (0,0)→(0,1)→…→(0,7)→(1,1)→(0,0); i.e. 8 fixed colours, then
rainbow, then back to the first. On every step the fixed RGB is reloaded from table `0x13048FBC`: 0 red `FF 00 00`,
1 orange `FF 80 00`, 2 yellow `FF FF 00`, 3 green `00 FF 00`, 4 cyan `00 FF FF`, 5 blue `00 00 FF`, 6 purple `80 00 FF`,
7 white `64 64 64`. `v0D` runs the reverse. In mode 4 a colour change restarts the fill animation (`0x1301D444`).

**Saving** [C]: `0x13025484(type, notify)` sets a request flag and clears a counter (type 1: `0x20010940`/`0x20010942`).
The main loop checks the flags every ~25 ms (`> 0x18` ms); after 20 checks without a new request (~0.5 s after the last
change) it appends the 64-byte block to sector `0xF0000` (`0x13024D1E`), erasing the sector when the next record would
cross 4 KiB. Saving only runs while `0x1302546A()` = 0 (settings loaded, `0x2000E55C` = 1). With `notify` = 1 and a host
driver session active (`0x2001B3AB`), it also flags a change report to the host (`AA 55`). Custom tables are records 6–10
(`0xF5000`–`0xF9000`, RAM `0x20010260`, `0x20010E40`, `0x20010FC0`, `0x20011140`, `0x200112C0`).

## 3. Engine

**Scheduling** [C, units I]. Main loop `0x1302C642` (USB), with copies of the same block in `0x1302C7AE`, `0x1302E586`,
`0x1302E618`, `0x1302E69C` (other modes/states). Its time source `0x30006EF4` is a free-running timer; `0x13010C8A`
divides it by 1000 to get ms, so it counts µs [I]. When more than 998 units passed since the last pass (**1 ms**):
- the first 100 passes after start do nothing (start-up delay);
- `ad11` += 1; when `ad11 ≥ speed + 2` → `ad11` = 0, **`0x2001AD01` += 1 and `0x2001AD13` += 1** (E-tick: **2–6 ms**
  for speed 0–4; default 1 → 3 ms). In USB start-up (`AD23` set) the E-tick is 4 ms regardless of speed;
- every ms: `0x2001AD29` += 1 (used as a pseudo-random hue), `0x2001AD32` += 1, logo counter (below), display counter
  (below); every 10 ms: `0x2001AD35`, `AD1A`, `AD22`, `AD1C`, `AD1E` += 1;
- logo: `0x2001B8C2` += 1, when ≥ logo speed value → `0x2001B8C0` += 1 (logo tick = max(speed, 1) ms);
- display: `0x2001B642` += 1, when ≥ display speed value → `0x2001B640` += 1 (display tick = max(speed, 1) ms);
- then the renderer **`0x1301E250`** runs (every ms; effects step only when their counter passes a threshold);
- `0x2001AD14` += 1; when it passes 19 (**every 20 ms, 50 frames/s**) and the previous DMA is done (`AD00` = 0): encode
  (`0x13023D36`) and start (`0x13029A98`) a frame. If everything is dark (`AD15`, below) the chain is powered down once
  (`0x13029C0E`) instead; the first frame after that re-enables pin 4 and clears the planes.

The whole LED block is skipped while `0x1302546A()` ≠ 0 (settings not loaded or flash busy) [C].

**Render order in `0x1301E250`** [C] (first match wins for the key area 5–88):
1. battery-low flag `0x200103E0+2` → nothing for keys (`AD17` = 1);
2. `AD25` > 0 (flash N times): whole chain (keys + logo 70 = `0x46` white, display 20) on 250 ms / off 250 ms;
3. `AD1F` LED test; 4. `AD18` battery gauge; 5. `C202` all-off → keys cleared;
6. `AD23` USB start-up animation (two serpentines filling the keys); 7. `AD24` (host preview, `0x13025602`);
8. **`C1C5` off → keys cleared** (`0x1301D45A`, every 16 E-ticks); 9. `AD31` colour picker (shows `0x13048A4C`);
10. the mode switch (section 4).
After the key part: Win-lock LED (`0x1301CF34`), display (`C1E1`/`C1E2`), then the logo and indicators (`0x13023DFE`
→ `0x130233F8`, section 6). `AD17` = keys dark (mode 0 or bri 0 or off), `B644` = display dark, `B8C4` = logo dark;
`AD15` = all three → chain power-down.

**Brightness** [C]. No gamma, no table: `0x1301CF6A(bri)` scales each channel to `c · bri >> 8`; with intensity effects
`0x1301CF9E(v)` gives `((c · v) >> 8) · bri >> 8`. bri ≤ `0x50` caps a channel at `0x4F` (79). The logo uses `0x13023308`
/ `0x1302333C` with logo bri, the display `0x1301CB34` / `0x1301CB68` with display bri.

**Tables** (all [C], dumped in `work/out/lr-tables.txt`):
- `0x13048420` wheel, 256 × RGB, a hue circle red (0) → yellow (80) → green (112) → cyan (~144) → blue (~176) →
  magenta (224) → back to red (255 = `FF 00 38`-ish). Fully saturated, one channel 0, one 255.
- `0x13048964` breath, 128 bytes: 0, 4, 8, … 252, 255, 255, 248, … 4, 0 (triangle, step 4, peak at 63/64).
- `0x13048FBC` the 8 colours of section 2.
- `0x13048884` serpentine of the 84 key LEDs, 6 lines of 17 (top line right→left, next left→right, …; `0xFF` padding),
  `0x130489E4` the same lines in reverse line order (starting at the bottom row).
- `0x13048CB8` a permutation of 0–101 (indexes into `0x13048884`), used as a "random" order.
- `0x13048B80` 9 rings × 12 slots around the 2 × 2 block U-I-J-K (LEDs 45, 46, 59, 60); ring 0 = that block, ring 8 = the
  outermost keys. `0x13048B74` = the same with a 12-byte lead (index 1–9).
- `0x13048BEC` 17 spokes × 12 slots, each starting at LED 46 (I) and running to an edge key: a pinwheel.
- `0x13048D20` 5 levels × 28 slots: two 14-slot halves, rings around LED 42 (R) and LED 50 (]).
- `0x130488EA` 6 × 17 column bytes (bit r = row r) right after the serpentine; mode 9 does not read it (its index
  arithmetic ends just before it), and no other reader was looked for.
- `0x13048A4C` per grid cell an RGB value (colour-picker palette, `v12`).
- `0x13048FD8` key-matrix index (row·16 + col) → LED number (5–88, `0xFF` none).

**How key presses reach the effects** [C]: `0x3000800A` (the key handler, press and release) maps the key to its LED
with `0x13048FD8`, then by mode writes:
- `0x2001B081[led]` = per-LED **intensity** (0–`0x50`; `0x50` = held/"pinned", `0x4F` = just released, fades below),
- `0x2001B19A[led]` = per-LED **hue** (wheel index),
- `0x2001B2B3`, `B2C4`, `B2D5`, `B2E6` = four 17-byte **wavefront masks** (one byte per grid column, bit = row), the
  four diagonal quadrants of an expanding diamond (up-left, up-right, down-left, down-right); `0x13023CC6(led)` seeds
  all four at the key's cell.
Helpers [C]: `0x1301D004(n)` fades every key every n E-ticks (`AD13` counter): intensity v < `0x50` drops by 4 (v ≥
`0x33`), 3 (≥ `0x1A`), 2 (≥ `0x0B`), 1 (≥ 1); colour = fixed colour (mix 0) or wheel(hue[led]) (mix 1), scaled by
`0x1301CF9E(v)`. `0x1301D152` sets intensity `0x4F` and a hue for every LED under a wavefront bit. `0x1301D3AE`
advances the diamond by one step: each quadrant keeps its bits but moves them one row outward (shift) and ORs in the
neighbour column towards its side, so after k steps the union of the four masks is the ring of cells at **Manhattan
distance k** from the seed (grid coordinates).

## 4. Mode dispatch

There are **no per-mode functions**: `0x1301E250` holds one inline `switch (C1C6)` (mode read at `0x1301E7BA`) with the
cases inline; state reset per mode is `0x1301E124`, key reactions are a second switch in `0x3000800A`. Shared state:
`0x2001AD26` (phase/position), `AD28` (hue base), `AD2D`/`AD2E` (sub-state), `AD01`/`AD13` (E-tick counters). [C]

| Mode | Name (driver) | Code (in `0x1301E250` unless noted) | Tables | Key reaction (`0x3000800A`) | Init (`0x1301E124`) |
|---|---|---|---|---|---|
| 0 | (off) | `0x1301D45A`: keys cleared | grid | – | – |
| 1 | 流光溢彩 | `default:` case | grid, breath, wheel | – | – |
| 2 | 五彩缤纷 | case 2 | grid, wheel | – | – |
| 3 | 呼吸 | case 3 | grid, breath, wheel | – | – |
| 4 | 常亮 | case 4 | `0x13048B80`, wheel | – | – |
| 5 | 踏雪无痕 | case 5 → `0x1301D004(6)` | grid, wheel | intensity/hue | – |
| 6 | 泛起涟漪 | case 6 → `0x1301D004(6)`, `0x1301D152`, `0x1301D3AE` | grid, wheel | `0x13023CC6` | – |
| 7 | 旋转乾坤 | case 7 | `0x13048BEC`, breath, wheel | – | – |
| 8 | 流星赶月 | case 8 | grid, breath, wheel | – | – |
| 9 | 龙腾虎跃 | case 9 (5-state show) | `0x13048884`, `0x13048B74`, `0x13048B80`, breath, wheel | – | – |
| 10 | 泉涌奔流 | case 10 | `0x13048B80`, breath, wheel | – | – |
| 11 | 大鹏展翅 | case 11 | grid, masks | – | seeds masks at column 6 |
| 12 | 百花齐放 | case 12 | `0x13048884`, `0x13048CB8`, wheel | – | `0x1301DF2C` |
| 13 | 落雨纷纷 | case 13 | `0x13048884`, `0x13048CB8`, wheel | – | – |
| 14 | 一触即发 | case 14 + `0x1301D152`/`D3AE` | grid, masks | clear + seed, hold flag | – |
| 15 | 横扫千军 | case 15 | grid, masks | seeds left/right masks | – |
| 16 | 收放自如 | case 16 | grid, masks, ptrs `0x130452A0`/`0x130452AC` | builds 3 ring masks | `0x1301E020` |
| 17 | 双龙出海 | case 17 | `0x13048884`, `0x130489E4`, wheel | – | `0x1301E06E` |
| 18 | 合纵连横 | case 18 | grid, masks | `0x13023CC6` | – |
| 19 | 两泉其美 | case 19 | `0x13048D20`, breath, wheel | – | – |
| 20 | 蜻蜓点水 | case 20 | grid, masks, wheel | `0x13023CC6` | `0x1301E0C2` |
| `0xFD` | 自定义 1–5 | `C1C6 > 20` branch | custom tables (records 6–10) | edit mode (`AD2F`) | `0x1301E020` (keys dark) |
| other > 20 | – | `0x1301D45A` (dark) | | | |

## 5. Effects

Timing below is in E-ticks (2–6 ms, section 3); "every N" = the step runs when `AD01` > N−1 and then clears it. Colour
"C" = fixed colour when mix = 0, otherwise the wheel colour given. "×bri" = `0x1301CF6A`, "×v×bri" = `0x1301CF9E(v)`.
All [C] unless marked.

- **0 (off):** key LEDs set to 0 every 16 E-ticks. Logo and display keep running.
- **1 流光溢彩 (flowing wave):** every 2: phase `p` −= 1 (mix 0: wraps 0 → 127; mix 1: byte wrap 0–255). Column c
  (0–16) uses index `i = p + 3c` (mix 0, set to 0 when it passes 126) or `p + 6c` (mix 1, byte wrap). Mix 0: every key in
  the column = fixed colour × breath(i) × bri (a brightness wave); mix 1: wheel(i) × bri (rainbow, 6 hue steps per
  column). Because `p` decreases, the pattern moves **left → right** [I from the sign].
- **2 五彩缤纷 (colour cycle):** every 8: `p` −= 1 (byte wrap); all keys = wheel(p) × bri. Colour setting ignored.
- **3 呼吸 (breathing):** every 8: `p` = p + 1, wrapping from 126 to 0 (127 steps per breath); at each wrap, if mix = 1,
  hue base += 15 (240 → 0: 17 hues). All keys = C (wheel(hue base) if mix 1) × breath(p) × bri. One breath = 127 × 8
  E-ticks (≈ 3 s at default speed).
- **4 常亮 (static):** every 16: draw ring `p` (0–8) of `0x13048B80` in C × bri; with mix 1 the colour is wheel(h) and
  h += 28 per ring. After ring 8, `p` = 0 and h = 0, so it redraws the same picture forever: on entry the keys fill from
  the U-I-J-K block outwards, then stay static. Mix 1 = static concentric rainbow rings (hues 0, 28, … 224).
- **5 踏雪无痕 (reactive, keys light where pressed):** press: intensity = `0x50` (stays while held), hue = `AD29` (ms
  counter, so pseudo-random), `AD29` += 7; release: intensity = `0x4F`, which then fades with `0x1301D004(6)` (every 6
  E-ticks: −4/−3/−2/−1 per step by level, about 34 steps to dark). Other keys dark. Peak level is `0x50/256` × bri.
- **6 泛起涟漪 (ripple):** press seeds the diamond at the key. Every 8: mark the current ring (intensity `0x4F`, hue =
  hue base, which grows by 4 for every 5 columns scanned) and grow the diamond by 1 (Manhattan distance); fade with
  `0x1301D004(6)`. Several presses add their rings to the same masks. Rings leave the grid and vanish.
- **7 旋转乾坤 (rotating pinwheel):** every 2: `p` −= 1 (mix 0: 0 → 127 wrap, mix 1: byte wrap). Spoke s (0–16) of
  `0x13048BEC` uses `i = p + 8s` (mix 0, reset to 0 above 126; C × breath(i) × bri) or `p + 15s` (mix 1; wheel(i) × bri).
  Spokes overlap near the centre; later spokes win.
- **8 流星赶月 (vertical wave):** as mode 1, but per row r (0–5) instead of per column: `i = p + 7r` (mix 0) or
  `p + 12r` (mix 1); moves top → bottom [I].
- **9 龙腾虎跃 (show, 5 states in `AD2D`):** 0) fade every 6; every 6 a "snake" lights the next LED of `0x13048884`
  (intensity `0x4F`, hue = colour index or a hue rising by 16). Run q (`AD2E`, 0–5) ends after slot 100 − 17q; then the
  last q + 1 serpentine lines (slots 102 − 17(q+1) … 101, the bottom rows) are pinned (`0x50`) and the snake starts
  again from slot 0, so each run is one line shorter and the bottom fills up line by line. (The code indexes
  `0x130488EA − 17(q+1)`, and `0x130488EA` is the end of the 102-byte `0x13048884`: the "mode 9 rows" table itself is
  not read here [C, 2026-11-17 second look].) After the 6th run → 1) fade every 4, every 10 the snake runs back from
  slot 101, releasing the pinned keys to fade; when the top line has faded → 2) every 18 the rings 9…1 of `0x13048B74`
  light inward; when I (LED 46) is dark → 3) every 8 breathing (breath table) on rings 0–1 only, other rings dark, hue
  += 35 per breath, for 3 breaths; → 4) a ripple from LED 59 (J) (`0x13023CC6(0x3B)`), fade every 6, grow every 12,
  after 17 steps until the corner keys (LEDs 5, 20, 78, 88) are dark; → 0.
- **10 泉涌奔流 (fountain):** every 2: `p` −= 1; ring k (0–8) of `0x13048B80` uses `p + 7k` (mix 0: breath, wrap) or
  `p + 14k` (mix 1: wheel). Waves move **outward** from U-I-J-K [I from the sign].
- **11 大鹏展翅 (wings):** init seeds all four masks at column 6, row 0 (bit 0). Fade every 2 (`0x1301D004(2)`); every
  16: mark the masks (intensity `0x4F`, hue `AD29` + 7 per LED) and grow the diamond. When the down quadrants of column 6
  reach bit 6 (below the grid) all four masks of column 6 are re-seeded at bit 6 (from below); when the up quadrants reach
  bit 0 they are re-seeded at bit 0. So V-shaped wings sweep down from the top centre, then up from the bottom centre,
  alternately [I for the visual].
- **12 百花齐放 (every key its own hue):** init gives the LEDs, in `0x13048884` order, hues h, h+36, h+72, … (byte
  wrap). Every 2: for all 102 slots in the order `0x13048CB8`, LED = wheel(hue[led]) × bri, then hue[led] += 1. Colour
  setting ignored.
- **13 落雨纷纷 (rain):** fade every 6; every 8: the next two entries of the permutation (`p`, `p+1` mod 102) map
  through `0x13048884` to two LEDs, which get intensity `0x4F` and hue `AD29` (+7 for the second); `p` += 2.
- **14 一触即发 (hair trigger):** press: all key LEDs and masks cleared, the key seeded in all four masks, hold flag
  `AD2E` = 1. Release: `AD2E` = 0, and the key is seeded again (the case has no `break` before the mask code, and falls
  through into mode 15's, which only repeats the seed) [C]. Own fade every 4 (−4 / −5 / −6 / −1 by level; see
  `0x1301F560`). Every 6: mark the ring — while the key is held at `0x50` (pinned) with hue = colour index (mix 0) or a
  hue base +6 per 8 columns (mix 1); after release at `0x4F` (fading) without a new hue — then grow the diamond. So
  holding a key spreads a solid wave; releasing it lets it fade, and a fading ring leaves the key.
- **15 横扫千军 (sweep):** press sets the key's cell in the "left" (`B2B3`) and "right" (`B2C4`) masks. Fade every 4;
  every 6: mark (intensity `0x4F`, hue `AD29` +7 per LED), then shift the left mask one column left and the right mask
  one column right (rows unchanged): a streak runs from the key to both ends of its row.
- **16 收放自如 (expand/contract):** press: clears keys and masks, then writes three masks around the key (`B2B3` =
  the key cell, `B2C4` = the cells at grid (Manhattan) distance 1, `B2D5` = distance 2, clipped to the grid; built bit
  by bit in `0x3000800A`, which writes `B2C4[c±1]` row r and `B2C4[c]` rows r±1, `B2D5[c±2]` row r, `B2D5[c±1]` rows
  r±1 and `B2D5[c]` rows r±2, each only inside the grid [C, 2026-11-17 second look]); `AD2D` = 0, `p` = 0. Every 26:
  frame `p` (0–2) shows mask `p` (`AD2D` = 0: order `B2B3, B2C4, B2D5` from `0x130452A0`) in C × bri (mix 1: wheel(h),
  h += `AD29` + 24 per frame); cells outside the mask are cleared only if they hold exactly `4F 4F 4F` (only white at
  full brightness; no effective case found). After 3 frames `AD2D` = 1: the same masks in reverse order (`0x130452AC`)
  are cleared one by one; then all masks and keys reset. So: grow from the key to radius 2, then shrink back.
- **17 双龙出海 (two dragons):** init: hues along `0x13048884` = h + 24·i, `p` = 7. Every 8: clear intensities; mark
  the 8 slots `p−7 … p` (wrapping at 102) of both `0x13048884` and `0x130489E4` (`0xFF` = on) and add 1 to their hue;
  draw: marked LEDs = C (mix 1: wheel(hue[led])) × bri, others dark; `p` += 1 mod 102. Two 8-key snakes, one starting at
  the top-right (PgUp) running along the serpentine, one from the bottom-left (LCtrl).
- **18 合纵连横 (cross):** press seeds all four masks. Fade every 4; every 6: mark (hue `AD29` +7 per LED), then mask 1
  shifts left, mask 2 right, mask 3 down (bits `<< 1`), mask 4 up (`>> 1`): a plus sign grows from the key to the edges.
- **19 两泉其美 (two fountains):** every 2: `p` += 1 (mix 0: 127 → 0; mix 1: byte wrap); level k (0–4) of `0x13048D20`
  (both halves) uses `p + 6k` (mix 0: breath) or `p + 26k` (mix 1: wheel). Phase grows with time, so the waves move
  **inward** to R and ] [I from the sign].
- **20 蜻蜓点水 (dragonfly):** init: every key intensity 1, hues h, h+12, … in grid order (rainbow). Every 6 (`AD13`):
  intensity rises (+9/+8/+7/+6/+5 by level; `0x4F` → `0x50`) until it reaches ≥ `0x50`, where it stays; colour = C
  (mix 1: wheel(hue[led])) × v × bri. So the keyboard fades in to a static rainbow. Press seeds the diamond; every 8 the
  ring's keys drop to intensity 1 with a new hue (colour index, or hue base +4 per 5 columns) and fade back in: a dark
  ripple that recolours the keys.
- **Custom (`0xFD`, driver 253–257):** every 8: table = record 6 (`0x20010260`) for index 0, else the pointer at
  `0x130452E0 + 4·(index−1)`; bytes 15–266 = RGB for LEDs 5–88 in order (3 bytes per LED, indexed by LED number;
  entries 0–4 unused), each × bri. Edit mode (`AD2F`, logo blinking) lets key presses change a key's colour (code at the
  end of `0x3000800A`, **not analysed**).

**Logo (LEDs 0–4, `0x13023DFE`)** [C], logo tick = max(logo speed value, 1) ms, colour C from the logo fields:
- 1 (wave): every 5 logo ticks phase −1; LED i uses phase + 4i (mix 0: C × breath × logo bri) or + 8i (mix 1: wheel).
- 2 (colour cycle): every 15, phase −1; all five = wheel(phase) × logo bri.
- 3 (breathing): every 15, phase 0–126; mix 1 adds 15 to the hue per breath.
- 4 (static): every 30, C × logo bri (mix 1: wheel 0, 15, 30, 45, 60 for LEDs 0–4).
- 0 / logo off / all-off: LEDs 0–4 cleared every 30 (`0x130233A2`). Indicators (section 6) are drawn on top.

**Display (`C1E2`, in `0x1301E250` after the keys)** [C, outline only]: 1 眨眼睛: every 6 display ticks, 1-bit frames
(24 bytes, table of image numbers `0x130452C4`, 13 entries, images at `0x13048E3C`), each held 10 steps, lit pixels C or
a wheel gradient per row; 2 恐龙喷火: every 30, full-colour 16 × 12 frames from the pointer table `0x13048EE4` (24
frames, bytes stored B, G, R); 3 黑客代码雨: frames from `0x13048F44` (30 frames) with a variable interval
(`0x2001B890`, starts at 140); 4 custom: the RGB565 image at `0x20010420` (record 12, `0xFC000`) every 20; 5 GIF: frame
n read from flash `0xFD000 + n·0x180` (RGB565), `C1FF` frames, every 30. All × display bri.

Not reached: the custom edit colour cycle. Mode 9's runs and mode 16's masks were read again on 2026-11-17 for M3's
`firmware/src/effects.rs` (above).

## 6. Caps Lock indicator

- **Shown on LEDs 0–4 (the five lights next to Esc), all white `50 50 50`** [C, `0x130233F8`]: when no blink is
  running (`AD19` = 0) and bit 1 of `0x2001AD02` is set, the five LEDs are overwritten white (and `B8C4` = 0, so the
  chain stays powered).
- **The Caps key itself is not lit**: the only reader of `0x2001AD02` bit 1 is `0x130233F8` (xrefs: `0x13023496`); bit 0
  (Num Lock) is read only in the main-loop code at `0x1302E4F6` (an Alt-code typing sequence), not by lighting [C].
- **With the backlight off it still shows** [C]: `0x13023DFE` (logo + indicators) runs after every key render, whatever
  `C1C5`; with the logo off (`C1CF`) or all-off (`C202`) it blanks LEDs 0–4 and then still runs `0x130233F8`. It is
  hidden while a limit/edit blink runs (`AD19`/`AD2F`), during low-battery warning (`0x200103E0+2`), connection/pairing
  status (`AD33`), the LED test (`AD1F`) and the flash (`AD25`), and in sleep (LED power off).
- **Writers of `0x2001AD02`** [C, xrefs]: USB: `0x130235FE` (registered at `0x2000E2D0` by the USB start `0x1301B504`) =
  the HID output-report callback; byte 0 of the report is stored at `gp+0x380` and, if changed, at `0x2001AD02`; it also
  clears `0x2001AD34`. BLE: `0x13015D8A` (registered at `0x2000E374` by `0x1301C554`): if status = 0, the byte argument.
  2.4 GHz: `0x30008E46` event `0x0F`, sub-type 0, byte 1.

## 7. Idle / sleep

- **No idle dimming** [C]: `0x2000C1C7` is written only by the Fn keys (`0x13020B40`), the all-off toggle
  (`0x13021F58`) and the host settings write (`0x13025602`); nothing lowers brightness over time.
- **Sleep turns everything off**, in wireless modes only [C]: at start-up, if the work mode ≠ USB, the idle time =
  `C1F2–C1F4` (seconds, default 180 s; 0 = never, minimum 5) arms an OS timer (`0x1301B738`, `s·1000` ms, timer
  `0x2000FACC`, callback `0x1301B6AE` → PM message). PM handler `0x1301DA4E`: "idle timeout" → "enter sleep" cuts the LED
  chain power (`0x13029C0E`), pin `0x11` low, and lowers the radio duty; "exit sleep" re-runs the LED set-up
  `0x13028C02`. BLE then enters deep sleep after `C1F5–C1F7` (default 180 s). Re-arming on key activity was not traced
  [I: the PM state machine `0x13020668` restarts it].
- **USB**: no idle timer (`0x2000E130` = −1); lights stay on until the host suspends the bus; on USB suspend the PM
  path (`0x13020768` case 1 → `0x130272DC`) goes to sleep [I that the LEDs go off then, same "enter sleep" path].
- Separately, whenever keys, logo and display are all dark the chain is powered down (section 3, `AD15`) [C].
