# Handover: where we are and the options for the next step

Last updated 2026-11-16, about 18:35. **Start with [Start here](#start-here-2026-11-15-midday)**. **Since 18:30
(offline): M3 0.18 = 0.17 with the `kscan` block as the start-up scan and a latency probe for `+0x38` (`scan latency
TICKS`), built and all emulator checks pass, not flashed** (`work/fwbuild/m3-0.18/`, `67cc2d10…70d9`; plan item 2).
**This afternoon:**
after the PC's power-on (16:08) the keyboard (M3 0.15) was dead until a power loss; the kernel log and the console showed
a cold start at 16:09:17 and nothing about the cause ([analysis-log.md](analysis-log.md)). **M3 0.17 runs on the
keyboard since 17:12** and was tested there: a crash record in SRAM that survives soft and watchdog resets, the
watchdog (DW_apb_wdt at `0xB0000000`, 24 MHz, 5.6 s; its enable cannot be cleared), a restart instead of a halt on
traps and panics, and a red top-left display pixel after an automatic restart (dismiss: Fn+Backspace held 2 s or
`crash clear`). If the morning's hang comes back, the record will say how the run ended. This morning, all
with approval and in [analysis-log.md](analysis-log.md): **battery runs A and B done** (A `power off` −7.1 mV/h, B
`power auto` −5.3 mV/h over 4087–4122 mV; B idle −3.8 mV/h); **suspend aborts are not the keyboard** (S3 held with
the radio connected; 20:40 most likely the mouse); **M3 0.13** flashed and tested (USB reports, 91.5 % in `wfi` idle
on battery, 0.10: 65 %); **M3 0.14** (flash clock 160 MHz, XIP miss about 188 cycles per line, was 1190); **the
`kscan` block works on silicon** (`scan hw`: keys correct, 98.6–99.0 % in `wfi` on battery while typing); **M3 0.15
on the keyboard since 06:18: the LED chain lights** with sample delay 3 (2 lit only some LEDs), chain order confirmed.
**M3 0.16** (delay 3 as the default) is built and checked, not flashed; 0.17 includes it. **M4 0.5** (RMK + the flash
clock) is still not flashed. The underlying evidence is in
[analysis-log.md](analysis-log.md) and [hardware.md](hardware.md), and the rules are in [safety.md](safety.md).

## Start here (2026-11-15 midday)

### Where the keyboard and dongle are

- **Keyboard: M3 0.17 in bank A** (`0x2000`–`0x31000`, SHA-256
  `65cac7d08a5037ae32aa1af121e3ebd8473157b27d15b007d6337ad730153fd3`, flashed 2026-11-16 17:12, with its `.nm`/`.asm`
  in `work/fwbuild/m3-0.17/`; copies of 0.13–0.16 in `work/fwbuild/m3-0.1x/`). Radio (vendor dongle) is the key
  output; GPIO scan with the quick check (the `kscan` block only after `scan hw`, RAM only); idle sleep; battery
  history in RAM; LEDs off unless the crash alert is set (default delay 3); watchdog on (5592 ms); crash record at
  start 11, 6 automatic restarts recorded (all tests), alert 0. Bank B: vendor 1.13. RMK's storage
  `0x70000`–`0x78000` untouched. Ways back: "Where the keyboard is now" in [Next session: plan](#next-session-plan)
  (unchanged); the Esc check still runs before the watchdog starts.
- **Battery run A (`power off`) is done:** 11:48–16:31 on battery, no reset; 282 entries, 4129 → 4087 mV, slope
  −7.3 ± 0.1 mV/h, 0 % in `wfi`; about 5400 key reports over the radio (light use); copy in
  `work/console/run-a-power-off-20261115.txt`.
- **Battery run B (`power auto`) is done:** 17:12:40–05:13 on battery, no reset; 721 entries, 4128 → 4066 mV; over
  4087–4122 mV −5.3 mV/h vs A's −7.1; typing until 20:40 −6.3 mV/h, idle after −3.8 mV/h; `wfi` 65 % throughout;
  copy in `work/console/run-b-power-auto-20261115.txt`.
- **Suspend:** the S3 aborts (`Wakeup pending`, 2026-11-15 07:30 and 20:40; 20:40 suspended with the mouse) are not the
  keyboard: a real suspend at 05:33 with the radio connected and no input held, and runtime suspend of the dongle
  holds across `radio on` (a key press wakes it, as it should). Unexplained: Ctrl87 stopped typing over USB once
  around 05:23 after `radio off`, not reproduced ([analysis-log.md](analysis-log.md)).
- **Dongle:** unchanged vendor firmware `0x0102`, in the PC.

### Plan, in order

**Next (with the user), each with approval and the cable secured:**
1. **Done 16:53–17:15: M3 0.17 on the keyboard** ([analysis-log.md](analysis-log.md)). If the keyboard stops again:
   once it is back (by itself after 5.6 s, or after a power cycle), `tools/c87-console.py crash` and the first console
   lines; name the code addresses with `work/fwbuild/m3-0.17/ctrl87-m3.nm`. A power-off (cable out *and* switch off)
   loses the record. Open: the morning's cause; whether a reset into the ROM loader with the watchdog running ever
   takes longer than its 89 s.
2. **Built offline 17:20–18:30, not flashed: M3 0.18, the `kscan` block as the start-up default, with the latency
   probe** ([analysis-log.md](analysis-log.md)): `work/fwbuild/m3-0.18/ctrl87-m3-abin.bin`, SHA-256
   `67cc2d10989e4b37da75c5ddf50daf7cf5d7ab77450509f8d96a08b6d20d70d9`, `0x2F000` bytes. Next, with approval and the
   cable secured: `tools/c87-console.py loader`, `tools/xloader.py write 0x2000 work/fwbuild/m3-0.18/ctrl87-m3-abin.bin
   --yes --reboot`; the start-up log must show `scan: hw, the kscan block scans`; `scan` shows `mode hw (kscan)`. Then
   a key test (all columns, rollover, a held key, Fn layer, Fn+4/Fn+5), a key (not Esc) held across
   `tools/c87-console.py reboot` (the switch must wait until it is let go), `scan gpio` and `scan hw` once each.
   **Then the latency probe, cable in** (it keeps the CPU awake): for TICKS = 80000, 8000 and 800000 in turn,
   `tools/c87-console.py "scan latency TICKS"`, about 30 single taps spread over the keyboard, then `"scan latency"`
   (the results line). Reading: if byte landed → reported follows TICKS (about 10 ms, 1 ms, 100 ms), `+0x38` is the
   wait of a partly filled buffer and adds to every key's latency (then try a smaller value for daily use); if level
   change → byte landed follows it, it is a filter before the event; if neither, something else. Then `"scan latency
   off"` (results to the log). Later a battery run to compare with A/B. If keys stop while the console still answers:
   `tools/c87-console.py scan` (counters), then `"scan gpio"`; the way back is 0.17 (`work/fwbuild/m3-0.17/`).
3. **Text and images on the display** (fw 1.13's font at `0x13050BA8`, 24 bytes per image, `89 + 16 · row + column`).
4. When the user opens the case: the order of LEDs 0–4 under the diffuser next to Esc (`led 0 0x10 0 0` … one at a
   time).
5. Open, not urgent: the one-off USB typing stop at 05:23 after `radio off` (not reproduced); the `kscan` timing
   fields and key latency; channel 16's failed radio events.

**History of this list (steps done this morning):**

1. **Done 16:32: end of run A** (results above and in [analysis-log.md](analysis-log.md)).
2. **Done 05:13: run B (`power auto`)** (results above and in [analysis-log.md](analysis-log.md)).
3. **Done 05:36–05:56: M3 0.13 flashed and tested** ([analysis-log.md](analysis-log.md)): key test, USB reports,
   `nkro`/`hid`, Fn+4/Fn+5 with a key held all normal; loop 41 580 passes/s (radio) and 60 150 (USB); `power cost`
   about 240 cycles for the `idle` future; cable out 91.5 % in `wfi` idle, 77–81 % while typing. The original step:
   flash M3 0.13 (0.12 plus two changes from 2026-11-15 17:00, [analysis-log.md](analysis-log.md): the USB
   HID tasks rebuild their reports only when the key state, output, `hid`, `nkro` or protocol changed, and the console
   command `power cost`; it contains 0.11's quick scan; the `kscan` block only after `scan hw`; image
   `work/fwbuild/m3-0.13/ctrl87-m3-abin.bin`, SHA-256 `a020c654addb44209e688f3ee77334fdf068e1dcf6c245c57392dfb22c418dec`,
   `0x2E000` bytes, bank A `0x2000`–`0x30000`; all emulator checks pass; 0.12 in `work/fwbuild/m3-0.12/`, `82ae95ff…d197`,
   is the fallback without the two changes), with approval and the cable secured: `tools/c87-console.py loader`,
   `tools/xloader.py write 0x2000 work/fwbuild/m3-0.13/ctrl87-m3-abin.bin --yes --reboot`, `tools/c87-console.py info
   scan`. First the 0.11 key test in GPIO mode as in [analysis-log.md](analysis-log.md) "M3 0.11" (fast typing,
   rollover, held keys in columns 0/7/15, Fn layer, modifiers; `scan` shows quick ≈ scans when idle; the debounce is
   now in µs, which should not be noticeable). **Then the USB report test (new in 0.13; the emulator has no USB host,
   so this is its first check):** Fn+5 (USB), type with rollover, modifiers and a media key; `nkro off`, type,
   `nkro on`; `hid off` (nothing typed arrives), `hid on`; a key held across Fn+4 → radio and across Fn+5 → USB is
   released on the old output; `info` with USB as the output: expected about 28 000 passes/s instead of 19 450. Then
   `power off` and `power cost` a few times (cycles of an `mtime` read, a critical section, `battery::poll` and the
   power decision: what explains the +590 cycles per pass since 0.9), and `power auto`. Then cable out a few minutes:
   expected about 85–88 % in `wfi` (emulator 85.8 %). (0.11 in `work/fwbuild/m3-0.11/`, `3260c441…9907`, stays the
   fallback without the debounce change.)
3b. **Done 06:02: M3 0.14 flashed and checked** (flash clock 160 MHz, rx delay 2, XIP miss about 188 cycles per line,
   typing normal; [analysis-log.md](analysis-log.md)). The original step: M3 0.14 (0.13 + the flash clock, [hardware.md](hardware.md#the-vendors-flash-timing-at-160-mhz-fw-113-static-and-emulated-2026-11-15);
   `work/fwbuild/m3-0.14/ctrl87-m3-abin.bin`, `4116f3c5b20fdb2c11165828b6eb7bf656b7cfa0719a3bbc48619ea8226e38a9`,
   `0x2E000` bytes), with approval, as in 3. The start-up log must show `flash clock 160 MHz, rx delay 0x2`; `flash`:
   `baudr 0x2`, `rx_dly 0x2`, JEDEC `85 60 14`; `xip`: the cold miss cost (was about 1190 cycles per line, expected
   about 160–240); `info` (loop rate as 0.13: M3's hot code is in SRAM). If it does not start: unplug, hold Esc, plug
   in (the Esc check runs before the clock switch), and write 0.13 back.
   **M4 0.5** (`work/fwbuild/rmk-0.5/ctrl87-rmk-abin.bin`, `e6eda94f63672f6f0303f7b902fbd29eb9079c94f6b9c9112f8d2f6732661102`,
   `0x37000` bytes) whenever RMK is tried next: the storage at `0x70000` must be read without a reset (log `storage: 0
   sectors erased, 0 writes`), the start faster than 236 ms, `xip` and `info` as above (0.4: 29 670 passes/s); then
   the `Reboot` and `QK_CLEAR_EEPROM` keys from Vial, and the tap dance, a macro and a combo (task 0 follow-ups).
4. **Done 06:06–06:15: the `kscan` test on the keyboard** ([analysis-log.md](analysis-log.md)): 320 + 469 presses
   through the block, all correct, 0 bad bytes, 0 keys corrected; `wfi` 98.6–99.0 % with the cable out while typing
   (0.13 GPIO: 77–81 %). Next for daily use: hardware mode as the start-up default in a new build (GPIO the fallback);
   still open: the timing fields, the key latency, the block's current. The original step: as in "Next: silicon
   tests" under [The kscan step](#the-kscan-step-offline-from-2026-11-15).
4b. **Done 06:18–06:35: LEDs on silicon (M3 0.15)** ([analysis-log.md](analysis-log.md)): delay 2 lit only some LEDs,
   **delay 3 lit all**; chain order confirmed (Esc, Up, Space, display corners); LEDs 0–4 sit under one diffuser next
   to Esc. M3 0.16 = 0.15 with delay 3 as the default (built, not flashed: `work/fwbuild/m3-0.16/`, `1accb87f…b221`;
   flash with approval, then `led keys 0 0 0x08` without `led delay`). Next: text and images on the display (the
   vendor's font at `0x13050BA8`). The original step: **LEDs and the display (offline, from 2026-11-15 18:50):** steps 1–3 done
   ([hardware.md](hardware.md#led-chain-and-iodma-fw-113-static-2026-11-15)): the IODMA set-up and start, the frame
   (WS2812, G-R-B, `0x0F`/`0x03` per bit), the chain order (0–4 a group, 5–88 the 84 keys, 89–280 the display, `89 +
   16 · row + column`), and **M3 0.15** = 0.14 + the driver (`firmware/src/led.rs`, console `led`; off until asked;
   channels at most `0x50`; checked in the emulator against the vendor's register writes and byte for byte;
   `work/fwbuild/m3-0.15/ctrl87-m3-abin.bin`, `45e44da00b041ec93dae1ea99738ad672d537353e92a518244c7d43011ba7d70`,
   `0x2E000` bytes). **Step 4, on the keyboard** (with approval, after 0.14 passed, cable in, not during a battery
   run): flash 0.15 as in 3; `led 5 0 0 0x10` (Esc dim blue), `led`, then `led off`; if nothing lights, `led delay 1`
   … `3` and read `reg b0d01010` (done bits); if the wrong key lights, the chain order is off; then `led keys 0 0x10
   0`, `led pixel 0 0 0x10 0 0` (top left), `led display 0 0 0x08`, `led group 0x10 0x10 0x10`, and `led off` at the
   end. Next after that: text and images on the display (the vendor's font at `0x13050BA8`, 24 bytes per image).
5. Smaller open items: the polling-loop rate drop (0.9: 31 530 passes/s, 0.10: 27 660). Measured 16:40–16:50 with the
   cable in: `power off` 28 240, `power auto` about 27 650 (auto costs about 2 % even when it does not sleep); the
   other 10 % is most likely the `idle` future's two `mtime` reads and critical sections per pass; `power cost` in
   0.13 settles it. With USB as the key output (`radio off`) the loop dropped to 19 450: the HID tasks rebuilt their
   reports on every pass (fixed in 0.13, untested on silicon; USB mode only, no battery cost). Also:
   whether failed radio events stay low; a distance
   test with the cable out; the battery scale against a voltmeter (optional); the RMK checks and M4 next steps
   (item 7 below).

### The kscan step (offline, from 2026-11-15)

Rules: nothing may be flashed before runs A and B are done; builds overwrite `work/fwbuild/ctrl87-m3-abin.bin`, so
keep the copies in `work/fwbuild/m3-0.10/`, `m3-0.11/`, `m3-0.12/`, `m3-0.13/`, `m3-0.14/` and `rmk-0.5/`.

**Done offline (15:50–16:30)** ([analysis-log.md](analysis-log.md), [firmware/README.md](../firmware/README.md#hardware-key-scan-kscan-m3-012),
[hardware.md](hardware.md#the-kscan-controller-fw-113-static-2026-11-15)):
1. The WIP of 12:28 builds (`m3`, `rmk`); the radio starts still equal fw 1.13's.
2. **Emulator model** `tools/emu-vendor.py --kscan` (class `Kscan`): DMA buffers, status `+0x1010`/`+0x1014`, row
   words on `+0x18` bit 16, interrupt 45, the µs timer `0xB0101014`, M3's idle sleep woken by interrupt 45; `--dump`.
   **fw 1.13's own driver gets its key states through it** (key table `0x2001B594`, keys down `0x2000E660`).
3. **Driver** `firmware/src/kscan.rs`; `src/matrix.rs` with the modes and the shared debounce (in µs); `rt::sleep_until(at,
   wake)`; `clock::bus_mhz`; M3 `power.rs` (no 1 ms wake-up with the block, sleeps ≤ 100 ms, counts interrupt-45
   wake-ups); console `scan hw [vendor|up|none] [S]` / `scan gpio` (RAM only; `S` seconds = a test that goes back to
   GPIO by itself; `scan gpio` releases every key down and goes back at once). M3 0.12.
4. **Checks in `build-firmware.sh m3`:** M3 switches to the block, three scripted keys (one bouncing) give the right
   presses and releases at key-index columns 2/12/15, 8 idle sleeps ended by interrupt 45, no GPIO column drive while
   the block scans, back to GPIO with the pads restored; `tools/compare-kscan.py`: the set-up equals fw 1.13's (29
   block writes, 23 clock writes, pads and pin functions at the enable). `rmk` passes too.

**Next: silicon tests** (with approval, cable secured, M3 0.13 flashed and its GPIO and USB key tests passed; nothing here
writes flash; a reset always returns to GPIO):
1. `tools/c87-console.py "log on" "scan hw 60" --log 70`, then press keys in all columns (0–15, rows 0–5),
   rollover, a held key, fast taps; the log should show `scan: hw, …` once no key is down, then `key (r,c) down/up`
   per key, and `scan: gpio` after 60 s by itself. Then `tools/c87-console.py scan power`: events, bad bytes, DMA
   reports full/partial, row-word reports, keys corrected, other status bits, the last row words; interrupt-45
   wake-ups (only with the cable out or `power test`).
2. **No events at all:** `scan hw 30` again and read `reg b0800028`, `reg b0801004`, `reg b0801010`, `reg b0801014`,
   `reg b080001c`, `reg b080003c` … `reg b0800054` while a key is held; then the pulls: `scan hw up 30`, `scan hw none
   30`. **Wrong keys:** note which key gives which `(r,c)` (the column table or the row order). **Keys late:** the
   partly filled buffer may wait for the filter time `+0x38` (10 ms; hypothesis); then try a smaller `+0x38` (needs a
   new build) or the DMA status bits on silicon.
3. If keys work: the user types for a while with `scan hw 600`; then `power test 60` with `scan hw 120` (wfi share
   and interrupt-45 wake-ups with the cable in), then cable out a few minutes with `scan hw 600`: the share in `wfi`
   (expected well above 0.11's 85 %), the radio unaffected (`radio`).
4. Open questions to settle there: the timing fields `+0x08`–`+0x14`, `+0x38`, `+0x18`; which lines the block drives;
   toggle vs level events; whether the row words come; the block's current at 20 µs vs a slower period.

### Earlier status lines (newest first)

After 11:42: **M3 0.10 runs on the keyboard** (11:32, `6dff489e…6140`): the battery reading
works on silicon (130 µs, Vref 1796 mV, 0 failed, radio unaffected); **cable-out test 11:37–11:42: on battery 4124 mV
(full cells, steady ±1 mV), with USB in input 8 reads a power-path node** (about 4.65 V full, 4.45 V charging); pins
2 = USB power, 25 low = full, observed; 65 % in `wfi` on battery; loop 27 660 passes/s (cause of the drop from 31 530
open) — item 6, Next 2 (next: run A `power off`); before that: **M3 0.10 built offline: the
battery voltage measured like fw 1.13, with a history in RAM** (`battery`, `battery history`); before that:
**the idle sleep runs on the keyboard** (10:52, `3aea5969…c723`): `power test 10`
and about 64 s with the cable out (`power auto`) worked; the machine timer wakes `wfi` with `MIE` = 0; about 65 % of
the time in `wfi`, the rest is mostly the matrix scan's 240 µs of settle delays; 0 failed events, typing and media
keys unchanged for the user; pulling the cable shows as a USB suspend — item 6; before that:
**M3 0.9 with tune ahead runs on the keyboard** (07:03, `d5207fa6…dc80`): first-try
misses followed the hop 16 ↔ 44; setting the synthesizer early helps (A/B 54 % vs 77 % misses), but the room got
noisier (about 8 % failed events, no link loss); `--srf-host` answers with the dongle's previous PID — item 6; before
that: **M3 0.9 runs on the keyboard** (06:48): radio at start-up, Fn+4 / Fn+5, media keys (user-tested); the dongle's
PID lag fixed in `2d74ba4`; before that: **M3 0.9 built
offline** — `7f9431b` event delay 850 µs, `radio delay`, try diagnostics; `31fb133` radio at start-up, Fn+4 / Fn+5,
media keys (`12 0E`); before that: **M3 0.8 in daily use through the vendor dongle**: the user reports it as responsive as
the factory firmware; about 6 min, 1318 key reports, 0 failed events, no link loss, latency mean 274 µs; distance
untested; the radio starts only with the console's `radio on` — item 6; before that: **M3 0.8 holds the link on the
keyboard** (05:57), `0xA0200094` = transmit start confirmed, the dongle answers only the 2nd or 3rd try of each event,
so `EVENT_DELAY_US` is too short; before that: **M3 0.8 built and committed, offline**: re-anchors every event as fw
1.13 does, one content per PID, `radio log`/`radio timer`; holds the link in the emulator's dongle model; before that:
**M3 0.7 runs on the keyboard (bank A) and connects to the real vendor dongle**, but
drifts out of sync about every 8 s, so typing through the dongle is laggy and bursty; two causes found statically: no
re-anchoring of events and PID reuse (item 6); radio is off now, the keyboard types over USB; before that: **M3 0.7
got the SmartRF device role, offline:** in the emulator it connects to a modelled dongle, sends reports between events
and reconnects after a link loss, and its two radio starts equal vendor 1.13's write for write; before that: **why the
real dongle is fast is
explained** — the keyboard sends reports between events on the last event's channel, where the dongle keeps
listening; **probe 0.7** does the same and **answered every report between events on the dongle at 14:26**; before
that: **M4 0.4 ran on the keyboard** until 13:14: RMK's own storage keeps Vial settings across a restart;
XIP costs about 3 % of the polling loop; the radio analysed statically; **the 2.4 GHz dongle's flash read through the ROM
loader** after its vendor `0xF0` command, 256 KiB, backed up; a replug leaves the loader; **our RAM probe ran on the
dongle from SRAM** through the loader, without a flash write; **probe 0.3 reproduces the vendor's whole SmartRF start**,
equal write for write in the emulator, **and ran it on the dongle's silicon without a timeout**; **the SmartRF link
layer decoded** and the keyboard's fw 1.13 kept a connection with a modelled dongle in the emulator; **the keyboard
ran vendor 1.13 (bank B) from 13:14 to 15:29, its connect requests were received on air, and it connected to probe 0.6
acting as the dongle**.

## Goal of this phase

Done: a **verified way back to the vendor firmware**, the static analysis, and the first milestones of **our own firmware**
([firmware-plan.md](firmware-plan.md)): M1 (USB), M1b (160 MHz, high speed) and M2 (matrix) all work on the keyboard. M3, a
usable daily keyboard (full keymap with the Fn layer, NKRO, media keys, remote wake-up), **works on the keyboard** (0.4).
**M4, RMK 0.9 with Vial, runs on the keyboard**; since 0.2 it **stores the keymap in flash**, and since 0.3 (2026-11-14)
**its event and start-up code runs from flash (XIP)**, which freed SRAM. **M4 0.4 (RMK's own storage for all Vial
settings) runs on the keyboard since 08:23**: migration, Vial edits (a key and a tap dance) and a restart all worked;
a normal start reads the storage in 236 ms. XIP costs about 3 % of the polling loop (all-SRAM 0.3: about 28300
passes/s, XIP 27340; 0.4: 29670). Next: the remaining checks under RMK.

## Results of the 2026-11-13 night (details in [analysis-log.md](analysis-log.md))

- **M2 diag firmware ran on the keyboard.** Measured results:
  - pad pull mode 3 = pull-up;
  - diode direction: drive columns, read rows;
  - `mtime` = system clock;
  - chip ID `0xD2138312`.
- **M1b works:** the vendor's voltage and PLL sequence to 160 MHz, then USB high speed.
- **The DWC2 core has one-way endpoints** (1–6 IN, 7–12 OUT). Our USB wrapper picks endpoint numbers to match; any USB stack
  (RMK) must too.
- **Clip-free flashing:**
  - The ROM reads boot mode `0xB0700008 & 15`; 3 = USB loader. Our firmware's `loader` command uses it, and
    `xloader.py --reboot` resets through stage 2.
  - Our image in and vendor 1.13 back again both ran without `JP1`.
- **Mask ROM dumped** (`work/rom/`, not committed), with its boot decision decoded
  ([hardware.md](hardware.md#reset-and-boot-mode-fw-113-2026-11-13-night)).
- **Later that night: M3 on the keyboard.**
  - The vendor's HID `0xF0` reboots into the loader from the host (`tools/vendor-loader.py`), so `JP1` is no longer needed in
    either direction.
  - M3 0.1 showed that the column pads 8–15 were wrong (we had applied the vendor's column reordering to the pads); 0.2 fixed
    it.
  - M3 0.2 types correctly, with the Fn layer, media keys and NKRO, at high speed.
- **Even later: remote wake-up.** It woke the PC, but two hangs in `embassy-usb-synopsys-otg` 0.4.0 showed up after the
  host's bus resets on resume (a queued IN transfer and a control transfer that survive a reset). Both are fixed upstream but
  not released; M3 0.4 back-ports them in `firmware/src/usb.rs` and works.
- **2026-11-14, M4:** the firmware is now a board-support library with two binaries (M3, RMK). RMK 0.9 runs on our scan,
  USB wrapper and console in the same polling loop; Vial reads the keymap. It fits into SRAM with `opt-level = "z"` and the
  log ring in the bootloader's 8 KiB. Holding Esc at start-up enters the ROM loader in both builds.
- **2026-11-14 night, M4 0.2 (offline):** SPI flash controller decoded (DWC_ssi, chip-select control at `0xA1001080`), a
  flash driver that writes only in the last 32 KiB of the boot bank (`0x70000`–`0x78000`), and a keymap store of our own
  (RMK's storage does not fit into SRAM). The emulator now models the flash; save, reload, ring wrap, corruption, reset and
  bank B were tested there. Stack margin at start-up is now about 6 KB; `info` shows a watermark.
- **2026-11-14 01:18–01:23, M4 0.2 on the keyboard:** flash is a Puya P25Q80L, 1 MiB (JEDEC `85 60 14`), SR1 `00`, SR2 `02`;
  the chip-select control works; `keymap save` wrote and verified record 1; a Vial change (CapsLock → Win) was saved as
  record 2 and survived a replug. Stack watermark after Vial use: 4960 bytes never used.
- **2026-11-14 01:30–02:00, M4 0.3 (XIP, stage 1):** an `.xip` image part (image offset `0x28000`, runs at `0x1302A000`)
  holds about 33 KB of event and start-up code; the session that is polled on every pass stays in SRAM (`xip::Hot`); the
  flash commands run from SRAM and block; `tools/check-xip.py` checks the call graph in every build. On the keyboard: a
  miss in XIP costs about 7.5 µs per line, the loop runs at about 27300 passes/s, typing and Vial saves work, and 34 KB of
  stack stay unused (0.2: 5 KB).

## Next session: plan

**History of the plan; the current plan is in [Start here](#start-here-2026-11-15-midday).** Plan from here
(2026-11-15 05:59), in order (details and history in the task list below):
1. **Done offline 14:00–14:25** ([analysis-log.md](analysis-log.md),
   [hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)):
   - **latency:** the keyboard sends a queued report at once, between events, on the channel of its last event, and
     retries until answered; the dongle keeps listening there until its own next event. Probe 0.6 hopped 1 ms after
     each event, so reports waited for the next event. Not the answers' content: those carry host → keyboard data
     from the dongle's USB task (type 0 probably the LED state) and do not change the timing;
   - **recovery:** in the emulator fw 1.13 gives the link up and reconnects as soon as the host is back
     (`--srf-host-off`). But its connect requests are limited to 20 000 OS ticks (20 s with a 1 ms tick,
     hypothesis), then `CONNECTE_FAILED` and silence: a candidate for the non-recovery after the 13:47 session;
   - `--srf-device` now models reports between events and prints the key latency: probe 0.6 mean 58 ms, max 166 ms.
2. **Done 14:26–14:27 on the dongle, with approval: probe 0.7** (`work/probe-dongle-0.7-host-1426.txt`): all 29 key
   reports after the first event came between events, 11–97 ms after the event's packet, on its channel, and were
   answered at once (log kind `r`); none waited for an event. Afterwards the dongle was replugged after about 7 s and
   the keyboard power-cycled; it worked. Whether it recovers **without** the power cycle is still untested. Note:
   nothing typed during a `radio host` session reaches the PC (the probe does not forward reports to USB), so the
   user sees no output then.
3. **Radio errors:** this time channel 16 had as many CRC errors as 68 (16 bad receptions each, 44 had 4), and 4
   misses on 16, 3 on 68; corrupted reports were retried and answered within about 2 ms. So it is not one bad
   channel (Wi-Fi or the environment, hypothesis). Optional: listen with nothing connected.
4. **Done offline (15:30): SmartRF in our keyboard firmware, M3 0.7** ([analysis-log.md](analysis-log.md),
   [hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14),
   [firmware/README.md](../firmware/README.md#24-ghz-through-the-vendor-dongle-m3-08-09)). `firmware/src/srf.rs` and the
   console command `radio on|off`:
   - it reads the pairing record from the vendor's KV store (read only), sends connect requests and keeps events on
     the µs timer with CSA #1 hops and the PID rule;
   - key reports (`12 0B` + 8-byte boot report) go between events.
   - In `tools/emu-vendor.py --srf-host` it connected, answered 16 events and 14 reports between events, lost the link
     while the model was deaf and reconnected. Its two radio starts equal vendor 1.13's write for write
     (`compare-radio.py keyboard`; `build-firmware.sh m3` checks both).
   - Untested then: the answer turnaround on silicon, the cache instructions `cpa`/`cipa` (both work, item 5), the
     loop's jitter under USB load. USB HID reports are empty while the radio is on.
5. **Done 15:29–15:40, with approval: M3 0.7 on the keyboard with the vendor dongle** ([analysis-log.md](analysis-log.md)).
   `sudo tools/vendor-loader.py` (after Fn+5 = wired mode; in 2.4 GHz mode fw 1.13 is not on USB), `tools/xloader.py
   write 0x2000 work/fwbuild/ctrl87-m3-abin.bin --yes --reboot`, `tools/c87-console.py "radio on" --log 8`, typing,
   `radio off`.
   - **Works:** pairing record read from the KV store (device `f810e6be`, host `ed31ac4a`, base `afa0cfa9`, prefix
     `5d`); connected after 4 requests; the dongle accepts our answers, so the answer turnaround and the cache
     instructions work on silicon. Host data `00 01` once per connect (probably the LED state, hypothesis).
   - **Unstable:** a cycle of about 8 s: about 37–41 events answered (interleaved with failures), then 16 failures in
     a row → link lost → 100–180 connect requests → connected. At `radio off`: connects 42, events 1313 ok 1390
     failed, reports 86 at events 558 between (195 replaced), retries about 107 600, link losses 41, engine timeouts
     0, latency mean 234 ms, max 2.66 s. Typed text arrives laggy, in bursts, with some characters repeated many
     times (probably the PC's auto-repeat while releases are late, hypothesis).
   - The timer-rate hypothesis is superseded by item 6 (causes found in the code); `radio timer` still measures the rate.
6. **Done offline, and on the keyboard 2026-11-15 05:57: M3 0.8** ([analysis-log.md](analysis-log.md), [hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14),
   [firmware/README.md](../firmware/README.md#24-ghz-through-the-vendor-dongle-m3-08-09)). Both causes confirmed in the
   code: fw 1.13 anchors each next event on its last (answered) transmission, the dongle re-anchors on every event
   packet it answers and opens its window only at its own event time; and the dongle drops new content under an old
   PID. 0.8 anchors on its own transmit start + 100 000 + 150 µs, keeps one packet in flight per PID, sends a
   keep-alive first after a connect. Image `work/fwbuild/ctrl87-m3-abin.bin`, SHA-256 `a66627a6…e5f5`, `0x2C000`
   bytes: bank A `0x2000`–`0x2E000` (was `0x2D000`), still far below RMK's storage at `0x70000` and bank B at
   `0x78000`; `abin.py select` predicts bank A boots.
   `tools/emu-vendor.py --srf-host` now models the dongle's timing (window opens at its event time and listens until
   the next, tx anchor, channel check, `--srf-host-ppm`, `--srf-loss-up/down`), reproduces 0.7's failure (link lost
   every ~3.7 s), and `build-firmware.sh m3` runs it at `--srf-time-scale 0.05`; details in
   [tools/README.md](../tools/README.md).

   **Done 2026-11-15 05:57, with approval** (log `work/xloader/20261115-055719-write.txt`, read-back verified;
   [analysis-log.md](analysis-log.md)): `c87-console.py loader`, `xloader.py write`, `info` (M3 0.8, polling loop
   20 370 passes/s with the radio on), `"radio on"`, `"radio timer"`, `"radio log"`, `"radio"`. Results:
   - connected after 3 requests; in about 20 s 205 events answered, 0 failed, 0 link losses, 312 retries; per
     channel ch 16 73/0, ch 44 72/0, ch 68 60/0; host data `00 01`;
   - `latch` +4/+5 µs: `0xA0200094` latches the transmit start (confirmed);
   - the first try is never answered: tries 2 (anchor about +434 µs, mostly ch 16) or 3 (about +712 µs, ch 44/68), a
     few at +118..121 µs. `EVENT_DELAY_US = 150` is too short for the dongle's hop (inference: its hop and settling
     take more than about 180 µs). It holds because both sides re-anchor on the answered try;
   - `radio timer`: engine timer −17 ppm, `mtime` −32 ppm against USB frames.

   **Typing, 05:58–06:03** ([analysis-log.md](analysis-log.md)): the user: "very responsive, none of the earlier
   problems, works as well as the factory firmware over the dongle" (subjective; cable still plugged in, distance
   untested). Counters (confirmed): 3713 events ok, 0 failed, 1 connect, 0 link losses, reports 25 at events and 1293
   between, 0 replaced, 6886 retries, latency mean 274 µs max 1589 µs; per channel ch 16 1305/0, ch 44 1304/0, ch 68
   1104/0. Still tries 2 or 3 per event.

   **Done offline (06:36): M3 0.9** (`7f9431b`, `31fb133`; [analysis-log.md](analysis-log.md),
   [firmware/README.md](../firmware/README.md#24-ghz-through-the-vendor-dongle-m3-08-09)): event delay 850 µs (`radio
   delay US` to change it, not stored), `radio`/`radio log` show why tries fail (`first:` column, tries line); the
   radio is the key output at start-up when `/srf/pair_info` exists, else USB; Fn+4 = radio, Fn+5 = USB (releases +
   disconnect request, then radio off), RAM only; media keys go over the radio. `build-firmware.sh m3` passed
   (emulator: 11 consumer reports, disconnect answered, radio starts equal the vendor's). Image
   `work/fwbuild/ctrl87-m3-abin.bin`, `0x2C000` bytes, SHA-256 `d78fc79cf1faf50255c2b09fc39fff4e881e811736f147e00be44166791aa4e7`.
   **Behaviour change for the user:** after 0.9 the keyboard always starts on the radio when paired; with only a
   cable and no dongle, press **Fn+5** to type over USB.

   **Done on the keyboard 06:39–06:50 (with approval): M3 0.9** ([analysis-log.md](analysis-log.md)): the radio
   starts by itself, media keys work through the dongle, Fn+5 → USB (disconnect answered), Fn+4 → radio. The try
   diagnostics showed that the dongle answers a new packet with the previous PID (dongle `0x3000A33C`–`0x3000A3C8`),
   which caused the second transmission of every packet; `2d74ba4` accepts it, flashed at 06:48 (`641ae0c0…e015`):
   650 events, 0 failed, retries 0.4 per event. The remaining first-try `rx-timeout`s are mostly on channel 16 and
   do not change with `radio delay` 400–2000 µs (interference or the synthesizer, hypothesis).

   **07:03, flashed with approval: `c4283b6` tune ahead** (`d5207fa6…dc80`; [analysis-log.md](analysis-log.md)):
   first-try misses followed the hop 16 ↔ 44, not channel 16; setting the synthesizer about 1.8 ms early cut them
   from about 77 % to 54 % in an A/B (`radio tune on|off`), but the room was much noisier than at 06:48 (about 8 %
   failed events in both modes, no link loss). `3af07d3`: `--srf-host` now answers with the dongle's previous PID.

   **Next:**
   1. **Low-power idle sleep: done, on the keyboard since 10:52** (`a6f88f80` + `dd2540c`;
      [analysis-log.md](analysis-log.md),
      [firmware/README.md](../firmware/README.md#24-ghz-through-the-vendor-dongle-m3-08-09)). When the radio is the
      key output and USB is not active (no bus reset, or suspended), the loop sleeps in `wfi` until the next matrix
      scan (1 ms) or the radio's next deadline, machine timer (CLIC IRQ 7) enabled, `mstatus.MIE` = 0. Console
      `power`, `power auto|off`, `power test N`. On the keyboard: `power test 10` 9950 sleeps, 0 early wake-ups, about
      65 % in `wfi`; cable out about 64 s: the bus showed `usb: suspend`, the loop slept throughout (about 65 %),
      1501 events 0 failed, 539 reports, latency mean 125 µs max 746 µs; the user noticed no difference.
      **Next option:** most of the awake time is `matrix::scan`'s 16 × 15 µs settle busy-wait per 1 ms; sleeping
      through those waits (or a shorter settle, or the vendor's `kscan` hardware) would raise the time in `wfi`.
      **M3 0.11 is built offline (quick scan), not flashed; it waits until runs A and B (item 2) are done:** while no
      key is down, one 15 µs check with all columns driven replaces the 16 settles (key behaviour unchanged; emulator
      74.7 % → 85.8 % of a pass in `wfi`; image `3260c441…9907` in `work/fwbuild/m3-0.11/`; the test to run then is in
      [analysis-log.md](analysis-log.md), "M3 0.11").
      **Further option, decoded statically (2026-11-15):** the vendor's `kscan` block
      ([hardware.md](hardware.md#the-kscan-controller-fw-113-static-2026-11-15)) scans in hardware and writes key
      events to RAM by DMA, with interrupt 45; with it, a key event could end our `wfi` and the 1 ms scan timer could
      go. Not started: needs the init, the DMA handling, an emulator model, and silicon tests of the open register
      fields.
   2. **Measure the saving: M3 0.10 is on the keyboard since 11:32** (`6dff489e…6140`; [analysis-log.md](analysis-log.md),
      [firmware/README.md](../firmware/README.md#battery-voltage-and-its-history-m3-010)). It records the battery
      voltage once a minute (mean of 4 readings, with power mode, time in `wfi`, USB state, key output, pins 2/25) into a
      RAM history of 17 h; a reset clears it, a replug does not (the battery keeps the SoC running). Procedure, each
      step on the keyboard only with the user's approval:
      1. ~~Flash~~ done 11:32 (verify OK, log `work/xloader/20261115-113159-write.txt`).
      2. ~~Cable in: `battery`~~ done: the reading works (130 µs, Vref 1796 mV, calibration means 4020/109, 0 failed).
         ~~Cable out~~ done 11:37–11:42: on battery 4124 mV, steady within ±1 mV over 4 min; with USB in, input 8 is a
         power-path node (about 4.65 V full, 4.45 V charging), so **only entries with `usb suspended`/`none` and pins
         `0x` count** ([hardware.md](hardware.md#on-silicon-m3-010-2026-11-15-1132-cable-in)). Five minutes are flat at
         full charge: runs of several hours are needed.
      3. **Run A (`power off`) started 2026-11-15 11:47:55**: `tools/c87-console.py "power off" "battery history clear"
         battery` (4475 mV with the cable in, charging), then the user pulled the cable. When the user replugs (after
         3–4 h or more), at once `tools/c87-console.py "battery history"` and save the output (`work/console/` has it
         too); analyse with `tools/battery-report.py`. Do not reset or flash the keyboard before runs A and B are done.
      4. Charge back to about the same voltage as the start of run A (or note the difference), then run B the same
         way with `power auto`.
      5. Compare the mV per hour of both runs over the same voltage range (the Li-ion curve is not linear; the
         vendor's table puts 50 % at about 3.69 V).
      A USB-C power meter measures only with the cable in (then the battery charges); with a full battery it gives
      a usable figure.
   3. Optional: watch whether failed events stay (`tools/c87-console.py radio`); listen on channels 16/44/68 with
      the probe on the dongle to see the interference; a distance test with the cable out.
7. Unchanged and independent: the RMK checks (battery charging under our firmware), the M4 next steps, the ideas list.


**Where the keyboard is now (since 2026-11-15 11:32):** **M3 0.10 from bank A** (`1209:0001`, USB high speed, 160 MHz):
the idle sleep of 0.9 plus the battery reading and its history in RAM; **radio on, in daily use over the vendor
dongle** (USB HID reports stay empty while the radio is the output), `power auto` after a reset (sleeps only with
the cable out or the host suspended; **since 11:47:55 `power off` for battery run A**). At
every start the radio is the output when the vendor's pairing record exists (it does); **Fn+5** switches to USB (for
the cable without the dongle), **Fn+4** back to the radio; not stored. A link loss reconnects by itself; after 20 s
without an answer it stops until the next key press. Bank A `0x2000`–`0x2F000` holds this image (SHA-256
`6dff489eaac5d23c7cfa47d6b7f717f491c5c4075af56bf0ab93e454e0446140`, verified, log
`work/xloader/20261115-113159-write.txt`; before it M3 0.9 `3aea5969…c723`, and RMK 0.4's image, overwritten).
**Bank B still holds vendor 1.13** (set to wired mode with Fn+5 before the 2026-11-14 write). RMK's storage at
`0x70000`–`0x78000` with the user's Vial settings (CapsLock = Win, J = `TD0`) is untouched. The whole flash before
13:14 is in `work/xloader/flash-rmk04.bin` (SHA-256 `4940c020…bf21`, copy in `~/Documents/ctrl87-backup/`).
**Ways back** (first `tools/c87-console.py loader`, or hold Esc while plugging in):
- **vendor 1.13:** `tools/xloader.py write 0x2000 work/xloader/ff-4k.bin --yes --reboot` (erases bank A's first
  sector as at 13:14, so bank B boots; RMK's storage stays), or `tools/xloader.py restore work/xloader/flash-1.bin
  --range 0x2000:0x78000 --yes --reboot` (also erases RMK's storage);
- **RMK 0.4 exactly as it was:** `tools/xloader.py restore work/xloader/flash-rmk04.bin --range 0x2000:0x70000 --yes
  --reboot`.

A build of today's tree gives a different RMK image hash, because the console code changed for the RAM probe. Since
2026-11-15 RMK is built with `firmware/patches/rmk-0.9.0.patch`: its storage `BUILD_HASH` is fixed at `0x308d1ad9` (the
keyboard's storage holds that value), so a new RMK image keeps the storage even after a clean rebuild of the `rmk`
crate; changing `RMK_BUILD_HASH` in `firmware/.cargo/config.toml` resets it on purpose. `keymap reset` erases it. An
image of 0.3 or older does not read RMK's storage. The patch also makes RMK's reboot work (VIA's EEPROM reset,
`QK_CLEAR_EEPROM`, the `Reboot` key); untested on silicon: assign `Reboot` and `QK_CLEAR_EEPROM` in Vial and press
them under the next RMK build ([firmware/README.md](../firmware/README.md#settings-storage-m4-04)).

**Quick start:**
- Build: `tools/build-firmware.sh rmk` (or `m3`).
- Into the loader without `JP1`:
  - while our firmware runs: `tools/c87-console.py loader`, or unplug, hold Esc and plug in (tested 2026-11-14; then
    write an image to clear boot mode 3);
  - while vendor 1.13 runs: `sudo tools/vendor-loader.py` (its HID command `0xF0`, tested 2026-11-13).
- Write our image: `tools/xloader.py write 0x2000 work/fwbuild/ctrl87-rmk-abin.bin --yes --reboot` (M3:
  `ctrl87-m3-abin.bin`).
- Way back to vendor 1.13: enter the loader, then erase the first sector of bank A
  (`tools/xloader.py write 0x2000 work/xloader/ff-4k.bin --yes --reboot`, keeps RMK's storage), or
  `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes --reboot` (also erases RMK's storage).
- Vendor 1.13's work mode: Fn+4 = 2.4 GHz, Fn+5 = wired (factory settings). In 2.4 GHz mode it does not enumerate on
  USB, so `vendor-loader.py` needs wired mode.
- `JP1` (`BOOT` + `RST`) is only needed if neither firmware runs.

**Tasks:**

0. **Done on 2026-11-14 morning** (details in [analysis-log.md](analysis-log.md)): the loop-rate comparison (all-SRAM
   0.3 about 28300 passes/s, XIP 27340), M4 0.4 on the keyboard (migration, Vial edits of a key and a tap dance, a
   restart; 236 ms to read the storage at a normal start), and a read of the RivieraWaves registers (every address reads
   `0x3130382A`, probably because the block is not clocked). Follow-ups:
   - check that the tap dance (`TD0` on J) behaves as configured, and try a macro and a combo;
   - **radio** ([hardware.md](hardware.md#radio-static-analysis-2026-11-14)): find the BLE block's clock ID in the
     vendor's BLE start-up, then read the version registers again; decode the RF set-up;
   - **dongle: read 09:18–09:24, write and restore 09:51–10:11 on 2026-11-14, with approval** ([analysis-log.md](analysis-log.md),
     [hardware.md](hardware.md#dongle-flash-and-installed-firmware-dump-2026-11-14),
     [safety.md](safety.md#24-ghz-dongle-read-path-and-sector-write-and-restore-verified-2026-11-14)):
     - `sudo tools/vendor-loader.py --dongle` works on the installed firmware (`bcdDevice 0x0102`): reply `80 …` (a full
       32-byte report), then `a700:0002` with `ID` `Sagitta`, `INFO` `01 00 ff ff`.
     - The ROM answers one `HELLO` session per entry; a replug clears boot mode 3 (the dongle comes back as `36b0:2002`),
       so no write is needed to leave.
     - Flash 256 KiB, dumped (`work/xloader/dongle-flash-1.bin`, SHA-256 `8d46244e…b6cf`; copy in
       `~/Documents/ctrl87-backup/`). Bank A holds the installed firmware (`Dongle Ver: 1.0.0`, built 2026-06-16), bank B
       is invalid (a factory test firmware remnant, which also showed that Sagitta = GX831x), the pairing is in the KV store
       at `0x3E000`.
     - **Write and restore verified:**
       - a 4 KiB pattern was written to `0x30000` and read back;
       - the dongle booted after the replug;
       - `restore` from the backup rewrote only that sector, and the full flash equals the backup again;
       - the dongle booted afterwards.
     - Flash part: P25Q21U or GT25Q20D (stage 2's table; Puya likely from the 42 ms sector time).
     - The installed firmware `0x0102` is diffed against 1.05 ([hardware.md](hardware.md#installed-firmware-0x0102-compared-with-105-static-2026-11-14)).
     - Next options, each with approval:
       - **Done 10:43–10:45: the RAM probe ran on the dongle** ([firmware/README.md](../firmware/README.md#ram-probe),
         [hardware.md](hardware.md#dongle-state-at-the-rom-loaders-hand-over-ram-probe-2026-11-14)):
         `sudo tools/vendor-loader.py --dongle`, `tools/xloader.py run work/fwbuild/ctrl87-probe.bin`,
         `tools/c87-console.py --serial probe info`, then a replug brought the vendor firmware back.
         - Stage 1 ran it from SRAM in place of stage 2; nothing touched the flash.
         - Same mask ROM and USB core as the keyboard; our USB stack enumerates there at full speed.
         - **Next:** bring up the radio on the dongle (as a lab, not the daily-driver keyboard), still from RAM only.
           The goal is a receiver that learns the vendor link from traffic, so that our keyboard firmware can talk to
           the unmodified dongle ([firmware-plan.md](firmware-plan.md#wireless-strategy-decided-2026-11-14)).
           Done offline in the late morning (details in [analysis-log.md](analysis-log.md) and
           [hardware.md](hardware.md#smartrf-on-the-dongle-bring-up-phy-and-addressing-fw-0x0102-2026-11-14)):
           - the RF init, the radio clock and the addressing decoded; the pairing base address is `0xF5D7F4F2` on
             every device; the paired idle dongle listens at 4 Mbit/s on channel 4 (pipes `0x5D` and `0xF4`); the
             keyboard's address `0xF810E6BE` is in `pair_info`;
           - probe 0.3 (`firmware/src/radio.rs`): the whole SmartRF start, equal to the vendor's 92 040 writes in
             the emulator at 2 and 4 Mbit/s (`tools/compare-radio.py`), and a receiver (`radio rx`);
           - the keyboard's fw 1.13 in `tools/emu-vendor.py` in 2.4 GHz mode sends a 20-byte first packet to the
             dongle's pipe 0 (channel 4, `0xF5D7F4F2`/`0x5D`).

           **Next steps, in order:**
           1. **Done 12:37 on the dongle, with approval** ([analysis-log.md](analysis-log.md),
              [hardware.md](hardware.md#smartrf-on-the-dongle-bring-up-phy-and-addressing-fw-0x0102-2026-11-14)):
              probe 0.3 ran the whole SmartRF start on real silicon in 209 ms without a timeout; the synthesizer
              values fall smoothly from 67 (channel 0) to 49 (channel 80); AON `0xB07100CC` = 2; **`pair_info`'s second
              word `0xED31AC4A` is the dongle's own address** (FNV-1a over its eFuse); `0x3130382A` is what an
              unclocked block reads. A replug brought the vendor firmware back.
           2. **Done offline in the afternoon** ([analysis-log.md](analysis-log.md),
              [hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)): the link
              layer of both sides decoded. The 20-byte first packet is the **connect request** (interval 100 000
              ticks, first event after 65 000, hop increment 5, channel map indices 6/20/32); the dongle answers with a
              20-byte connect response (opcode 1). Connections then use base **`0xAFA0CFA9`**, pipe 0 prefix `0x5D`,
              and hop with BLE CSA #1 (RF channels 16, 68, 44, …). `tools/emu-vendor.py --srf-host` models the dongle:
              the keyboard's fw 1.13 connects and keeps a connection in the emulator. Open: the PID rule (the dongle's
              code seems to answer with the previous PID), the timer's unit, whitening.
           3. **Done 13:07–13:25, with approval** ([analysis-log.md](analysis-log.md),
              [hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)): the
              keyboard now runs vendor 1.13 from bank B (above). Probe 0.4 on the dongle received **11 066 connect
              requests** in 15 s, one every 1352 µs, as emulated. **The engine's timer counts µs** (interval 100 ms);
              status bit 2 = CRC good; `0xA020005C` = received CRC; `0xA0200190` bit 0 = the sender's flag. The probe's
              own clock was 4× off on the dongle (96 MHz in the loader); probe 0.5 measures it against USB frames
              (offline, not run yet). The keyboard's ROM also answers one session per loader entry, and the power
              switch (USB out) cuts the SoC's power, which clears boot mode 3.
           4. **Done 13:46–13:52, with approval: the keyboard connected to probe 0.6 acting as the dongle**
              ([analysis-log.md](analysis-log.md),
              [hardware.md](hardware.md#smartrf-link-layer-fw-113-device-dongle-0x0102-host-2026-11-14)):
              `radio cal`, `radio host 20` (read the log with `--log 40`; the session is silent for its whole length).
              20 s connected, 202 data packets answered, hopping as decoded, **PID rule: answer with the received
              PID**, key reports `12 0B` + 8-byte boot report on air. With our empty answers each press and release
              came at its own 100 ms event; channel 68 had all the misses (CRC errors).
              Afterwards the keyboard did not work through the real dongle until its power switch was turned off and
              on; then typing was fast and stable (so the real dongle does more than our empty answers).
              **Next:** see "Plan from here" above.
           5. **Done offline 15:30:** SmartRF in our keyboard firmware (M3 0.7), speaking the vendor protocol to the
              unmodified dongle; see "Plan from here" above.
       - Update the dongle to vendor 1.05 (OTA, or bank B via the loader). Either way the KV store, and so the pairing, is
         erased.
       - **Own firmware on the dongle:** the sector write and restore are verified, but there is no fallback once our
         image boots. Only firmware in flash enters the loader, since the dongle has no known `BOOT` pad. `BINH` boots the
         valid bank with the higher `bin_boot_ver` and has no runtime fallback, so an image of ours that passes the CRCs
         but hangs before its loader entry bricks the dongle, whichever bank it is in.
         - Keeping the vendor app in bank A only means it stays in flash for a restore once we are in the loader.
         - Precondition: our image must reach its loader entry under all conditions. For example, write boot mode 3 and
           reset at the very start of the reset handler, like the keyboard's Esc check. Test it in `tools/emu-firmware.py`
           first.
         - Open: whether the dongle PCB has a `BOOT` test pad (needs opening).
   - Optional: retime the flash clock like the vendor (clock ID 6 on the PLL), which should make misses cheaper.
1. **Checks under RMK (M4)** (typing, the Fn layer, Vial, remote wake-up, the Esc loader entry and the BIOS/UEFI
   set-up are done):
   - whether the battery still charges under our firmware, since the firmware does not touch the charger and never sleeps.
     There is no charge indicator yet; and a replug restarted the chip once, so first find out what the power switch does;
   - optional: the full-speed fallback behind a USB 1.1 hub (this PC has none).
2. **M4 next steps:**
   - ~~flash storage for Vial changes~~: keymap only, in M4 0.2. The other Vial settings (macros, combos) come with RMK's
     own storage (task 0);
   - ~~the stack margin~~: 34 KB since 0.3;
   - NKRO and consumer usage `0x183` are missing in RMK 0.9 (RMK's `MediaSelect` sends `0xB2`); candidates for upstream
     changes;
   - the full-speed fallback (RMK's USB stack is built once; a reboot into full speed would need a flag that survives
     the soft reset).
3. Ideas: a low-power mode while suspended or unplugged; decoding the vendor functions in layer 1; upstreaming the two
   DWC2 fixes is not needed (already on embassy's main branch), but a released `embassy-usb-synopsys-otg` would let us drop
   them.

Optional, independent: the `kscan` register layout, the LED data format on the IODMA stream, the display interface.

Record findings in [hardware.md](hardware.md) and [analysis-log.md](analysis-log.md) as usual, confirmed versus hypothesis.

## State (end of 2026-11-13)

- **Chip:** NationalChip **Sagitta** (confirmed: the boot ROM's `ID` command returns `Sagitta`). The vendor marking is `RDM8312B4`.
- **Full flash backup:** two identical 1 MiB dumps, `work/xloader/flash-1.bin` and `flash-2.bin` (git-ignored, vendor code).
  SHA-256 `a569e3d76299732ab596aa2806f75627b0f2f226431dc750a504be640a4f9969`. A copy is in `~/Documents/ctrl87-backup/`.
- **Flash layout (from the dump):**
  - `0x0`: bootloader (`BINH`).
  - `0x1000`: `BENV`.
  - `0x2000`: bank A, the factory firmware.
  - `0x78000`: bank B, firmware 1.13 (active).
  - `0xEE000`+: settings.

  See [flash-map.md](flash-map.md), which now also describes the bootloader's boot flow.
- **Bootloader (H2, done offline):** checks only `ABIN` magic, header CRC and payload CRC (no chip ID, no signature), boots the
  valid bank with the higher `bin_boot_ver`, and has no recovery mode. It hangs if `BENV` or both banks are invalid.
- **Write path (H1, done offline):** stage-2 `download` erases every 4 KiB sector the range touches, then programs, then
  checks a CRC of the received data. It does not read back. See [xloader-protocol.md](xloader-protocol.md#flash-write-stage-2-download).
- **Restore (write-back): tested on the keyboard (2026-11-13): one sector (H3/H4) and a whole bank in both directions (I).** Restoring any region from the backup is
  `tools/xloader.py restore work/xloader/flash-1.bin [--range …]` in the ROM loader ([safety.md](safety.md)).
- **Tools:**
  - [`tools/xloader.py`](../tools/xloader.py) (renamed from `xloader-dump.py`): `probe`, `dump`, `write`, `restore`.
    `write` and `restore` accept only 4 KiB-aligned ranges, refuse `0x0`–`0x2000` without `--allow-boot-area`, ask for
    confirmation unless `--yes`, and read the range back and compare. `restore` rewrites only the sectors that differ.
  - [`tools/test_xloader.py`](../tools/test_xloader.py): offline tests against a simulated stage 2.
  - [`tools/rv-disasm.sh`](../tools/rv-disasm.sh): GNU objdump with the XThead extensions, in podman (a second opinion next
    to Ghidra; it does not know the P instructions).
  - [`tools/fetch-sagitta-boot.py`](../tools/fetch-sagitta-boot.py) downloads NationalChip's `bootx` v1.13.9 and extracts the RAM loader.
  - The udev rule [`tools/udev/70-ctrl87-xloader.rules`](../tools/udev/70-ctrl87-xloader.rules) is installed on the Linux host.
- **Memory layout:** the app's first `0xC1E0` bytes run from SRAM (`0x3000xxxx`), the rest from flash at `0x13002000`+, which
  the app remaps to its bank (unit at `0xF0200000`). The Ghidra project `work/ghidra` was re-imported with this layout
  (2026-11-13). Code addresses in older notes come from the old project (`work/ghidra-v1-payload`); convert them as described
  in [hardware.md](hardware.md#memory-map).
- **`tools/abin.py`:** checks and builds `ABIN` images like the bootloader sees them, and predicts the boot bank.
- **Hardware found by static analysis (2026-11-13):**
  - Key matrix: hardware key-scan block at `0xB0800000`, **7 rows × 16 columns**. The pins are listed in
    [hardware.md](hardware.md#key-matrix-from-the-apps-kscan-configuration-fw-113).
  - Pinmux at `0xB0900000`/`0xB0910000`.
  - USB DWC2 at `0xB2000000`.
- **Equipment:** a pogo-pin clip on `JP1` with loose leads: green = `GND` (pin 2), brown = `RST` (pin 3), red = `BOOT`
  (pin 4), white = `TX` (pin 6) to the CP2102 `RXD`. The CP2102 and UART are no longer needed: the app and ROM never print.
  The clip is mechanically unstable in the open case.
- **Battery plugs:** too tight to pull safely. Not needed, because `RST` resets the chip.
- **The power switch may not cut the battery.** With the case open, treat the board as live.
- **Static analysis:**
  - The vendor app: Ghidra project `work/ghidra` (`tools/run-ghidra.sh`), with the language `RISCV:LE:32:thead`
    ([tools/ghidra-thead](../tools/ghidra-thead/README.md); install once with `tools/ghidra-thead/install.sh`). It decodes the
    T-Head and P instructions with semantics, so the decompiler output is usable. 1562 functions.
  - `bootx.exe` and the Sagitta stage 2: `work/ghidra-bootx` (projects `bootx` and `sagitta_s2`). The scratch scripts are in `work/ghidra_scratch/`.
  - XThead-aware disassembly: `work/out/s2.asm` (stage 2 at `0x10002800`), `work/out/binh.asm` (bootloader at `0x10000000`),
    `work/out/bankB_hdr_at_10002000.asm` (1.13 with its header at `0x10002000`).

## How to enter and leave the ROM loader

1. Keyboard on USB, case open, clip on `JP1`. Secure the USB cable.
2. **Enter:** twist red (`BOOT`) with green (`GND`), then tap brown (`RST`) against them for ~0.3 s. The LEDs go off, and
   `lsusb` shows `a700:0002 X X-Loader`.
3. Run a tool (each run needs the user's approval). For a new session with the ROM, tap `RST` again with `BOOT` still held.
4. **Leave:** untwist red, then tap brown against green. The keyboard comes back as `36b0:2009` with its settings. Or add
   `--reboot` to the `xloader.py write`/`restore` run (after untwisting red).

**Without the clip** (only while our firmware runs): `tools/c87-console.py loader` starts the same loader; leave with
`--reboot` as above. If nothing was written, the boot mode is still 3: see [safety.md](safety.md).

## Options

They are ordered by risk. "Active" means we drive a signal into the keyboard. Per [AGENTS.md](../AGENTS.md),
that needs the user's explicit approval for that specific action.

### A0. Reboot through the factory-reset combo (tested 2026-11-13: does **not** reboot the chip)

- **Steps:** with the keyboard assembled, the USB cable in and wired mode on, hold Fn+Esc for about 5 s. The host kernel log
  (`journalctl -k`) shows whether USB disconnects and re-enumerates, i.e. whether the chip rebooted. If it does,
  repeat with the case open and `tools/uart-listen.py` running.
- **Tells us:** whether a reboot without unplugging the batteries is possible; then the same as A.
- **Risk:** erases the user settings (keymap, lighting, possibly the dongle/Bluetooth pairing). The firmware is
  not touched. A software reset may not run the same path as a power-on (ROM → boot stage), so silence here is
  weaker evidence than A.

### A. Cold-boot listen with the batteries unplugged (skipped)

The battery plugs `PH1`/`PH2` were too tight to pull safely (2026-11-13). C replaces this test.

### B. Measure idle levels (optional now; needs a multimeter)

- **Steps:** with the keyboard running, measure against `GND` (pin 2): `3V3` (pin 1), `RST` (pin 3),
  `BOOT` (pin 4), `RX` (pin 5), `TX` (pin 6).
- **Tells us:** whether `TX`/`RX` are driven or floating, and that the clip makes contact. C and D already showed
  that `RST` is active low and that `BOOT` is asserted by pulling it low.
- **Risk:** negligible. Keep the probe tips from bridging two neighbouring pins, especially pins 1 and 2.

### C. Reset through `RST` (done 2026-11-13: works)

- Shorting `RST` (pin 3) to `GND` (pin 2) for ~0.3 s reboots the SoC. The host sees a USB disconnect and
  re-enumeration about 1 s later. No UART output on pin 5 or pin 6.
- How we did it: a lead on clip pin 2 and a lead on clip pin 3, with free stripped ends. Their ends were tapped together
  away from the board, so nothing could slip onto pin 1. No resistor was at hand; ~1 kΩ in series is still preferable.
  Keep the keyboard idle (a reset during a settings write could corrupt the settings, not the firmware).

### D. Boot with `BOOT` asserted (done 2026-11-13: USB loader)

- `BOOT` (pin 4) twisted to `GND`, then `RST` tapped. The chip enumerates as `a700:0002` "X-Loader" (see
  [hardware.md](hardware.md)). The UART stays silent. Releasing `BOOT` and tapping `RST` returns to the app.
- Nothing has been sent to the loader.

### E. Identify the X-Loader protocol (done 2026-11-13: NationalChip boot ROM)

- `0xA700` is NationalChip's boot-ROM VID. Their tool `bootx` (open source in YodaOS) speaks a bulk-only protocol to
  `a700:0001`. Details and sources are in [hardware.md](hardware.md#jp1-behaviour-confirmed-2026-11-13).
- The vendor web driver uses WebHID only, so it does not use the loader.
- The ROM cannot read flash by itself. A dump needs a RAM program uploaded through the loader.
- Not yet searched: Chinese sites (CSDN, gitee) for `a700:0002` / "X-Loader" and NationalChip's newer documentation.

### F. First contact with the loader (done 2026-11-13: no answer to the LEO framing)

- We sent `bootx`'s old LEO-style `USBC` queries (`0xE0`/`0xE1`) with a first tool, now replaced. The frames were
  accepted, but nothing came back. The Sagitta ROM speaks a different, unframed protocol (see G).

### G. Read the flash through the ROM (done 2026-11-13)

- **G1 `probe`** (18:47): `HELLO`→`HI`, `INFO` = `01 00 FF FF`, `ID` = `Sagitta`. Nothing uploaded.
- **G2 `dump 0 0x100000`** (18:48 and 18:50): NationalChip's RAM loader uploaded; 1 MiB read in ~0.36 s, and the device confirmed
  the CRC. The two runs are identical. Bank B's payload equals the vendor 1.13 file. The keyboard works as before.

### H. Write-back (restore) path

1. **Done offline (2026-11-13):** host side `dev_process_stage2_cmd_download` and device side `0x1000AF2C` reconstructed
   ([xloader-protocol.md](xloader-protocol.md#flash-write-stage-2-download)). (`0x1000A5C0`/`0x1000A77A` turned out to be
   `serialdown`.) `write` and `restore` added to [`tools/xloader.py`](../tools/xloader.py), with read-back verification.
2. **Done offline (2026-11-13):** bootloader analysed ([flash-map.md](flash-map.md#boot-flow-bootloader-binh-confirmed-by-disassembly-2026-11-13)).
3. **Done 2026-11-13 19:43 (approved): write test on one erased sector.** `0xD0000`–`0xD1000` lies in the erased gap after
   bank B (`0xC99A4`–`0xEE000`). Nothing reads it, and an OTA into bank B would erase it first.
   ```sh
   python3 -c "import sys; sys.stdout.buffer.write(b'CTRL87 write test 2026-11-13\n'.ljust(256, b'.') * 16)" > work/xloader/test-4k.bin
   tools/xloader.py write 0xD0000 work/xloader/test-4k.bin --yes
   ```
   Result: `download OK` (erase + program in 44 ms), `verify OK`. The keyboard then booted normally as `36b0:2009`, fw 1.13.
4. **Done 2026-11-13 19:45 (approved): restore that sector from the backup.**
   ```sh
   tools/xloader.py restore work/xloader/flash-1.bin --range 0xD0000:0xD1000 --yes
   ```
   Result: one differing sector found at `0xD0000`, rewritten and verified. A full dump at 19:46
   (`work/xloader/flash-3-after-h4.bin`) matches the backup except one 64-byte settings record that the app appended at
   `0xF0040` (bytes that were `0xFF` before).
5. Optional later: a `restore` of the whole image without `--range`. It rewrites only differing sectors. Any changes to the
   settings since 2026-11-13 18:50 are reverted, so look at the listed runs first (run without `--yes`, or `dump` and diff).
- **Risk:** a failed write leaves the written range erased or half-written. Neither test touches the bootloader, `BENV` or a
  bank, so the keyboard still boots. The mask-ROM loader is unaffected, so any write can be retried.

### I. First own image: 1.13 with a changed USB product string, in bank A (done 2026-11-13 20:01: boots)

- Image: `work/xloader/c87-0113-dev-bankA.bin` = vendor 1.13 with iProduct `"Ctrl 87"` → `"C87-dev"`, `bin_boot_ver` 2, CRCs
  recomputed, padded to `0x52000` bytes. Rebuild with
  `tools/abin.py build work/fw/c87_keyboard_0113.bin work/xloader/c87-0113-dev-bankA.bin --boot-ver 2 --replace "Ctrl 87=C87-dev" --pad 0x1000`.
  `tools/abin.py select work/xloader/flash-1.bin --bank-a work/xloader/c87-0113-dev-bankA.bin` predicts that bank A boots.
- Write (in the ROM loader; overwrites the factory image in bank A, which is in the backup):
  `tools/xloader.py write 0x2000 work/xloader/c87-0113-dev-bankA.bin --yes`
- Expected: after leaving the loader, `lsusb -v -d 36b0:2009` / the kernel log shows `Product: C87-dev`, and the keyboard
  works as before. Bank B (1.13) is untouched. Settings are shared, and the firmware is the same.
- It proves: a whole-bank write, an image we built passes the bootloader, the bank choice by `bin_boot_ver`, and the app's
  remap for bank A.
- Way back: `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x78000 --yes` puts the factory image (version 0)
  back in bank A, so bank B (version 1) boots again.
- If the image hung (it should not), the same restore applies. If its CRC were wrong, the bootloader would simply boot bank B.
- **Result:** written and verified in 2.5 s. After the reset, the kernel log showed `Product: C87-dev`, and the keyboard works.
  Then (20:03) the way back was run: bank A was restored from the backup and verified, and the keyboard boots vendor 1.13 from
  bank B again (`Product: Ctrl 87`). **The flash is back to the backup state**, apart from the app's own settings records.

## Recommended equipment

- **~1 kΩ resistors** for `RST`/`BOOT` (preferable to the direct short used so far).
- **1×6 male pin header, 2.54 mm**, pressed (angled) or soldered into `JP1`, for a stable connection without the clip.
  An SMD tactile switch on the `BOOT` footprint is another option.
- **Multimeter** (B; confirms clip contact).
- **USB logic analyser** (8 ch, 24 MHz, sigrok/PulseView): no longer needed for the UART, but useful later (display, LEDs).

## Recommended order

1. ~~Back up `work/xloader/flash-1.bin` outside the repo.~~ Done (`~/Documents/ctrl87-backup/`).
2. ~~**H1/H2** offline.~~ Done.
3. ~~**H3**, then **H4**.~~ Done; [safety.md](safety.md) now says "verified way back".
4. ~~Re-import the app in Ghidra; trace the bank remap.~~ Done.
5. ~~**I** (first own image in bank A).~~ Done; it boots.
6. ~~SLEIGH extension for XThead; USB base; key-matrix pins.~~ Done (2026-11-13).
7. ~~Keymap, GPIO, USB init, clocks; firmware plan.~~ Done (2026-11-13 evening).
8. ~~M2 diag firmware (M2, M1b command, reset/boot-mode test).~~ Done and tested on the keyboard 2026-11-13.
9. Next: see [Next session: plan](#next-session-plan) at the top.
