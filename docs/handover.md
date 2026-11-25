# Handover: where we are and the next steps

Last updated 2026-11-25 21:48. Dated details and evidence are in [analysis-log.md](analysis-log.md), hardware facts
in [hardware.md](hardware.md), the rules and ways back in [safety.md](safety.md), the firmware in
[firmware/README.md](../firmware/README.md). The longer history of this file (plans and status lines up to
2026-11-16 18:30) is in git: `git show a8ac779:docs/handover.md`.

## Where things are now

- **State (2026-11-25 21:48): keyboard M3 0.48 (`radio map low`, `radio gate on`, `power slow idle`, RAM only, cable in), dongle 1.05 (item 5 below).**
  **Driver v5 sent 2026-11-24 ~17:05** via the b4 web endpoint (the user sent the v4 review reply first):
  Message-ID `<20261124-b4-rdmctmzt-v5-1-16dde7075ce5@pm.me>`
  (https://lore.kernel.org/all/20261124-b4-rdmctmzt-v5-1-16dde7075ce5@pm.me/), tag
  `sent/20261122-b4-rdmctmzt-61993add2ef2-v5`; the branch is now at v6 for any reroll. v5 fixes the v4 review
  (Sashiko, one "Medium"; analysis-log.md 2026-11-24 16:30): a lost `AA D0` before the first link byte counts as a
  lost poll. Tested on the hardware (normal paths) and installed for kernel `7.3.5-ogc2.1` in `/var` (`.ko`
  `70d5649f…`, loaded at boot). v4: `<20261124-b4-rdmctmzt-v4-1-9cb23d1ad876@pm.me>`. **Next:** wait for review
  (checked on lore 2026-11-25 19:40: 1 message in thread, no replies yet). **systemd PR #45006 merged 2026-11-24**
  (`cf4755a6db57`, by `yuwata`). Then "Next steps" item 1.2 (`radio`, `tools/radio-hop-offset.py --capture 120`):
  1. **System update: done 2026-11-22.** Kernel `7.3.4-ogc8.1.fc45` (image 45.20261117), RPM uninstalled; driver
     rebuilt, signed and installed from `/var` (`hid-rdmctmzt-load.service` enabled); UPower shows
     `battery_rdmctmzt_2002_199712170414_battery`, 99 %, charging. After each kernel update: rebuild, sign, rerun
     `sudo kernel/install-module.sh --now`.
  2. **M3 0.38's Shift fix: tested 19:24–19:27**, 103 Ctrl+Shift+V, none arrived without Shift (analysis-log.md
     2026-11-22 19:19). Watch in daily use. The keyboard runs at **full speed** since the PC restart (fallback seen on
     silicon for the first time); a replug brings back high speed.
  3. **Upstream driver: sent 2026-11-22 20:3x** (v1, b4 web endpoint) to linux-input, Cc Jiri Kosina, Benjamin
     Tissoires, linux-kernel. Message-ID `<20261122-b4-rdmctmzt-v1-1-d45883e1fe33@pm.me>`
     (https://lore.kernel.org/all/20261122-b4-rdmctmzt-v1-1-d45883e1fe33@pm.me/), base hid.git `for-next`
     `4a30b295fc34`, tag `sent/20261122-b4-rdmctmzt-61993add2ef2-v1` in `work/linux-hid` (branch `b4/rdmctmzt`).
     b4 is in `work/b4venv`; the patatt key `ed25519:20261122` is in `~/.local/share/patatt/`.
     **2026-11-23: Sashiko AI review** answered (the user's reply in Proton; draft `work/review-reply-v1.txt`) and
     **v2 sent 2026-11-23 ~16:50** via the b4 web endpoint: Message-ID `<20261123-b4-rdmctmzt-v2-1-8c18d7dac4bc@pm.me>`
     (https://lore.kernel.org/all/20261123-b4-rdmctmzt-v2-1-8c18d7dac4bc@pm.me/), tag
     `sent/20261122-b4-rdmctmzt-61993add2ef2-v2`; the branch is now at v3 for any reroll. Two fixes (analysis-log.md
     2026-11-23), tested on the hardware 16:31–16:41 (build `4a8156ab…`, signed with the MOK key:
     `/usr/src/kernels/$(uname -r)/scripts/sign-file sha256 ~/.local/share/ctrl87-mok/MOK.{priv,der}
     kernel/hid-rdmctmzt.ko`). After a module reload the dongle may need a replug (its interface-1 hang).
     **v2 review (Sashiko, one "Low") fixed for v3** (analysis-log.md 2026-11-23): amended in `work/linux-hid`,
    "Changes in v3" filled, signed `.ko` `cf785b75…` (not installed). **v3 sent 2026-11-23** via the b4 web endpoint:
    Message-ID `<20261123-b4-rdmctmzt-v3-1-5ce2359df0aa@pm.me>` (checked on lore 2026-11-24 with `b4 mbox`)
    (https://lore.kernel.org/all/20261123-b4-rdmctmzt-v3-1-5ce2359df0aa@pm.me/), tag
    `sent/20261122-b4-rdmctmzt-61993add2ef2-v3`; the branch is now at v4 for any reroll. Next: wait for review.
  4. **Dongle now on vendor 1.05** (2026-11-22 20:12; way back `work/xloader/dongle-flash-1.bin` via
     `sudo tools/vendor-loader.py --dongle` + `xloader.py restore … --flash-size 0x40000`). Re-paired with 1.13. With M3
     0.38 (2026-11-23, analysis-log.md 16:50–17:40) every event's first try was lost and the dongle's hop index had
     drifted 3 ahead of ours (43 % failed events). **M3 0.39 flashed 17:22** (keeps the event grid after a failed
     event): 0 hops ahead after 2 and 23 min, 0.74 % failed events after 23 min, 1.2 % after 58 min. **M3 0.40 flashed
     18:20** (the lead, below): first tries answered about 60 % instead of 0 %. **M3 0.41 flashed 19:18** (`radio
     leads N`): with 2 leads about 94 %, but no faster (analysis-log.md 19:10–19:27). **M3 0.42 flashed 20:24**, **M3
     0.43 flashed 20:54**.
  5. **Where things are:** keyboard **M3 0.48** in bank A (flashed 2026-11-25 21:43, verify OK; `work/fwbuild/m3-0.48/`,
     SHA-256 `c7568999…f5a8`; 0.45 plus `EVENT_TRIES = 48`/`60` + `fail_shift_us` in 0.46, and `radio map
     [vendor|gaps|high|low|wide|CH...]` in 0.47/0.48), vendor 1.13 in bank B, cable in, on the radio through the dongle
     with `radio map low` (`RF ch: 8, 24, 32, 72`), `radio gate on`, and `power slow idle` (all RAM only, reset after a
     restart), `radio lead 0` (default); dongle 1.05 in the PC, paired; driver v5 (`70d5649f…`) installed in `/var` for
     `7.3.5-ogc2.1`, loaded, and loaded at boot. Way back to 0.45: `work/fwbuild/m3-0.45/ctrl87-m3-abin.bin`
     (`3b3919ed…d3a7`) or 0.46/0.47 the same way.
  6. **M3 0.45–0.48 tested on silicon (2026-11-25 19:23–21:48, analysis-log.md):**
     - `radio gate on` and `power slow idle`: both ruled out as RF lag causes by controlled A/B tests at desk and couch
       (0 link losses, `latest wake-up 18 µs`, 36,009 slow sleeps).
     - **18-channel couch RF scan on M3 0.47 (`radio map wide`):** dongle 1.05 accepts any ≥2-channel map in
       `OP_CONNECT_REQUEST` (`396 ok / 0 failed` at desk). At 2.5 m on the couch, `2440–2468 MHz` (`ch 40–68`) had
       **11–24 %** failed events (wideband Wi-Fi ch 7–11), whereas `ch 8` (`0.0 %`, 58/0) and `ch 32` (`0.0 %`, 28/0)
       and `ch 24`/`72` (`3.4 %`) were clean.
     - **AFH proof-of-concept on M3 0.48 (`radio map low` = `8, 24, 32, 72`, ~206 s unplugged on couch):** typing lag
       dropped sharply (user: "a lot less now, working very well"), `0` link losses, `0` skipped, `0` replaced, `2,103`
       slow sleeps (`991` voltage-lowered, `latest wake-up 18 µs`), `radio log` caught a 43-try burst on `ch 24` rescued
       by 0.46's 48-try cap. Per-channel counts: `ch 24: 2.1 %` (740/16), `ch 32: 4.2 %` (433/19), `ch 8: 5.4 %`
       (784/45), while **`ch 72` spiked from 3.4 % to 37.0 % (475/279 — 78 % of all failures!)** — proving static
       channel maps cannot keep up with shifting 2.4 GHz interference.
     - **Deeper sleep step (b) checked statically (19:50, analysis-log.md, hardware.md):** fw 1.13 does NOT power down
       (`AON +0x00 = 2`) between connected 100 ms events — it only enters `AON +0x00 = 2` on long idle after
       disconnecting 2.4 GHz (`User_24G_Mode_Disable`). M3 0.45–0.48's `radio gate on` + `power slow idle` already saves
       more between connected intervals than fw 1.13; step (b) fits long-idle sleep after the USB-C power meter arrives.
     - **Next (tomorrow):**
       1. Implement **general automatic Adaptive Frequency Hopping (AFH)** in `firmware/src/srf.rs` + `main.rs` (M3
          0.49): monitor per-channel failure/retry rates continuously; when an active channel degrades (e.g. >10 % fail)
          or overall loss rises, wait for a brief typing idle pause, probe `wide` (all 18 4-MHz channels `8..76`) for
          ~10–15 s, pick the quietest 4–5 well-spaced channels for *any* apartment, and switch via a ~2 ms polite
          disconnect + reconnect (`close()` + `radio_on()`). Drop the temporary room-specific presets
          (`CHANNEL_MAP_GAPS`, `CHANNEL_MAP_HIGH`, `CHANNEL_MAP_LOW`) while keeping `vendor`, `wide`, and `radio map
          CH...` for diagnostics. Also check why `wide`/custom maps had ~9 % first-try rate vs ~55 % on `vendor`
          (try 2 at +311 µs still works cleanly, worth understanding).
       2. Check driver v5 review replies on lore (`<20261124-b4-rdmctmzt-v5-1-16dde7075ce5@pm.me>`).
       3. When the USB-C power meter arrives: measure `radio gate` and `power slow xtal|pll|volt|idle`, and consider
          making `radio gate on` / `power slow idle` default once proven over a longer run.
- **Before 0.43: M3 0.42** (SHA-256 `f36e7bbe…63a4`, `0x3A000` bytes, flashed 2026-11-23 20:24, verify OK,
  console reports `M3 0.42`; `work/fwbuild/m3-0.42/`): 0.40 with the lead gap 0 (was 30 µs), the console help text in
  XIP (`xip_bytes!`), and 0.41's `radio leads` test removed. SRAM: 5.1 KiB below the 16 KiB stack reserve (0.41: 128
  bytes). Further room if needed: the battery history (12 KiB, 1024 entries; the user keeps it for now; 256 entries
  would free 9 KiB) (analysis-log.md 2026-11-23 20:10–20:26).
- **Keyboard: M3 0.43 in bank A** (flashed 2026-11-23 20:54, verify OK, console `M3 0.43`, connected at once;
  `flash` and `crash` answer as before; `work/fwbuild/m3-0.43/`, SHA-256 `00c4071c…302c`): 0.42 with the keyboard-only
  console commands moved behind `App::keyboard_command` (so the RAM probe links again); 5.5 KiB of SRAM headroom; same
  behaviour.
- **Before 0.42: M3 0.41** (SHA-256 `4ff0f468…db7f`, flashed 19:18; `work/fwbuild/m3-0.41/`): 0.40 plus `radio leads`.
- **Before 0.41: M3 0.40** (SHA-256 `24400105…46f1`, `0x38000` bytes, flashed 2026-11-23 18:20;
  `work/fwbuild/m3-0.40/`): 0.39 plus **the lead**: an event's packet goes once with no
  receive window, then the first try after a gap (`radio lead [off|US]`, default 30 µs, RAM only), because dongle
  1.05 drops the first packet after its event (analysis-log.md 2026-11-23 17:50–18:35).
- **Before 0.40: M3 0.39** (SHA-256 `dd80519d…bb2`, flashed 2026-11-23 17:22; `work/fwbuild/m3-0.39/`): 0.38 plus the
  kept event grid after a failed event (dongle 1.05 hop drift; analysis-log.md 2026-11-23 16:50–17:40).
- **Before 0.39: M3 0.38** (SHA-256 `04192794…1c84`, flashed 2026-11-22 19:19; `work/fwbuild/m3-0.38/`): 0.37 plus the
  fix for the held Shift released after a bounce (Ctrl+Shift+V arriving as Ctrl+V; analysis-log.md 2026-11-22
  17:10–17:45).
- **Before 0.38: M3 0.37** (SHA-256 `d77bd30a…b8b0`, flashed 2026-11-19 11:25; `work/fwbuild/m3-0.37/`): on battery
  the cell is the highest reading of the last 10 minutes, so UPower
  (`AA 30`) and Fn+B show the same charge. Why: UPower's own history swung 93–94 % with single-poll dips to 88 %;
  the dips were Fn+B's reading, which reads about 5 points low even with the lighting off (analysis-log.md 2026-11-19).
  Separately, the GNOME extension's popup was stale (extension bug; upstream issue #166, PR #167). Next: watch that
  UPower no longer dips after Fn+B.
- **Before 0.37: M3 0.36 in bank A** (SHA-256 `63c779ab…3082`, flashed 2026-11-18 22:38; `work/fwbuild/m3-0.36/`): 0.35
  plus **the stored cell reading** (`0x6E000`, firmware/README.md): after a start with the cable in it answers `AA 30`
  (checked 22:42: 99 %, charging, in UPower) and Fn+B shows 99 % (the user). Records 1 (4114 mV, on battery) and 2
  (4112 mV, at the replug). SRAM: 128 bytes left above the 16 KiB stack reserve (0.35: 384); move code to XIP before
  the next addition. **Before: M3 0.35** (SHA-256 `83f4cf19…7c76`, flashed 2026-11-18 10:51; `work/fwbuild/m3-0.35/`): 0.34
  plus **fw 1.13's display modes and key labels** (`dotmatrix.rs`; display button = next mode, Fn+PgDn on/off, Fn+PgUp
  colour, Fn+Ins/Del brightness, Fn+Home/End speed, Fn+display button labels; firmware/README.md). **The user,
  10:55: everything works.** Pictures read from bank B / `0xFC000` / `0xFD000` at run time
  ([display-fw113.md](display-fw113.md), `tools/c87-display-images.py`). Stack: peak use unchanged from 0.34 (emulator
  deepest SP `0x20024C30` in both), but `.bss` grew 1 KiB, so 3.7 KiB of headroom is left (0.34: 4.8 KiB).
- **Before 0.35: M3 0.34 in bank A** (`0x2000`–`0x37000`, SHA-256 `9cbc189f…7716`, flashed 2026-11-17 22:18; `.nm`/`.asm`
  in `work/fwbuild/m3-0.34/`): 0.31 plus **the tilt** (below); 0.31 is 0.24 plus **the lighting** (below). 0.24
  brought the full-speed fallback fix (emulator
  check passes; not yet seen on silicon: needs a PC firmware/BIOS enumeration or a USB 1.1 hub) and **the answer to
  the vendor's battery query over the radio,
  which passed on silicon at 11:00**. The `kscan` block scans from start-up (`scan gpio` goes back to the GPIO scan
  until a reset); the radio through the vendor dongle is the key output (Fn+5 = USB, Fn+4 = radio, RAM only); idle
  sleep (`power auto`); battery history in RAM; watchdog on (5592 ms); crash record start 26, alert 0. **The display by
  itself** (`screen.rs`): the battery gauge on Fn+B, at start-up on battery and when the cable goes in or out (100 %
  off the charger, an estimate while charging); once below 20 %; constantly red at 10 % or less (not yet seen: the
  cell is full); `2.4G`/`USB` after Fn+4/Fn+5 and `RST`/cause after a restart. Cable in (charger full).
- **The battery in UPower works end to end** (2026-11-17 11:00): M3 0.24 → dongle → `kernel/hid-rdmctmzt.ko` (loaded
  with `insmod`, not installed; gone after a reboot) → UPower `keyboard`, 100 %, `fully-charged`. Two findings on the
  way (analysis-log.md 10:37–11:01): UPower ignored the battery at hotplug (fixed in the driver, commit `0d89f95`:
  registered after the first answer), and **the dongle forwarded no answer at all until it was replugged**:
  reproduced at 11:07. A USB reset while the dongle has an unread report on interface 1 hangs that interface until
  the dongle loses power (its busy flag `gp+168` is only cleared by a completed transfer). The loaded driver keeps the
  interface read, and a reset then did no harm (11:12). **Vendor 1.13 answers over the radio too** (11:19). Without
  the driver the hang came back after the PC restart of 2026-11-17 20:48 (no answer to `AA 10` or `AA D0` at 22:25);
  with the driver loaded at boot (below) it has not. Earlier finding: UPower hid the dongle's battery (in sysfs:
  present, Full, 100 %): keyboard and dongle share the USB serial
  `199712170414`, UPower hid the dongle's battery as a duplicate while 1.13 was on USB and never shows it again (a
  UPower bug, upower#326; analysis-log.md 11:17–11:24). `rmmod`/`insmod` brings it back.
- **The driver loads at boot from `/var`, no longer as a layered RPM** (2026-11-22): the RPM's `kernel-uname-r`
  requirement blocked the base-image update (`uupd`). `sudo kernel/install-module.sh --now` installs the signed `.ko`
  as `/var/lib/hid-rdmctmzt/<kernel>/` and enables `hid-rdmctmzt-load.service` (done for 7.3.4 at 16:34). **Still
  layered until the user runs `sudo rpm-ostree upgrade --uninstall=kmod-hid-rdmctmzt` and reboots**; after that,
  rebuild + sign for the new kernel and run the script again ([kernel/README.md](../kernel/README.md#load-at-boot-on-an-rpm-ostree-host-bazzite)).
  A boot can still leave the dongle's interface 1 hung (2026-11-22 15:51; replug the dongle). The driver names the
  battery `rdmctmzt-2002-199712170414-battery` (upstream too since 19:55), so UPower's path is
  stable; `tools/udev/70-ctrl87-input.hwdb` is installed, so UPower types it `keyboard` (checked 17:50, 94 %).
- **Bank B: vendor 1.13.** RMK's storage `0x70000`–`0x78000` holds the user's Vial settings (CapsLock = Win, J =
  `TD0`), untouched since RMK 0.4.
- **Battery runs A, B, C are done** (copies `work/console/run-a-…`, `run-b-…`, `run-c-power-auto-kscan-20261116.txt`).
  Over 4087–4122 mV: A (`power off`) −7.1, B (`power auto`, GPIO scan) −5.3, C (`power auto`, `kscan` block) −5.9
  mV/h; idle stretches B −3.8, C −4.1 mV/h at the same voltages. So 99 % `wfi` (B 65 %) did not lower the drain, but
  B (0.10) and C (0.18) also differ in the flash clock (PLL since 0.14), the `kscan` block's own clock, and the radio's
  retries (0.9 against 2.5 per event, environment): analysis-log.md, 2026-11-16 18:42–2026-11-17 05:22.
- **The lighting (M3 0.27 since 16:11, 0.28 16:36, 0.29 16:55, 0.30 17:17, 0.31 17:33; per-key colours since 12:09)**
  ([firmware/README.md](../firmware/README.md#the-lighting-m3-025-027)): fw 1.13's 20 key modes and 4 modes for the
  lights next to Esc on fw 1.13's Fn keys (Fn+Backspace on/off, Fn+\ mode, Fn+Enter colour, Fn+Up/Down level,
  Fn+Right/Left speed; logo: Fn+RShift, Fn+;, Fn+', Fn+=/-, Fn+]/[), the painted colours as the custom mode (after mode
  20 on Fn+\), Caps Lock as LEDs 0–4 white, dim to 25 % after 60 s and dark after 120 s without a key
  (`DIM_AFTER_S`/`OFF_AFTER_S`/`DIM_PERCENT` in `backlight.rs`). The effects are `firmware/src/effects.rs` (our code
  from [lighting-fw113.md](lighting-fw113.md)); their tables are read from fw 1.13 in bank B at start-up. They and the
  lighting's cold paths run from XIP: SRAM was full (`.bss` ends 1.4 KiB below the stack limit in 0.29). **On silicon
  (the user, 0.27, 16:11–16:25): everything in the test list worked** (every mode, the reactive modes, colours,
  levels, speeds, limit blinks, the logo keys, Caps Lock, dim/dark/wake); saves 3 ms, 20 ms with the erase. **0.28**
  (16:36–16:43) adds logo mode 5 = Esc's colour (Fn+; after mode 4), the mode's number and name on the display after
  Fn+\ and Fn+; (works, the user), and logo modes that blend between steps (no clear difference seen; the logo was at
  level 2, only 17 output values). **0.29** (16:55) adds **temporal dithering for the lights next to Esc** (logo
  modes 1–3, mode 5 while the keys move; frames every 10 ms then; `backlight logo dither on|off`, RAM only): **the
  user, 16:57: logo breathing at level 2 speed 4 is smooth, no flicker.** **Logo mode 5 works** (the user, about
  17:00). **0.30** (17:17): the idle dim (60 s) and dark (120 s) **fade over 1 s** with the effects moving on and
  every LED dithered during the fade; the user: smooth, good. **0.31** (17:33): cheaper per-pass lighting checks
  (about 900–1100 cycles per pass less, analysis-log.md 17:25–17:37). Current settings: see `backlight` on the console.
  The user's choice (2026-11-17): hotkeys are placeholders until RMK can configure them (RMK 0.9 and upstream Rynk
  have no lighting); fw 1.13's display modes stay out of our image (a later flashing tool for stock keyboards may
  extract them from the keyboard).
- **The tilt** ([firmware/README.md](../firmware/README.md#the-tilt-m3-032-033), [hardware.md](hardware.md#tilt-motor-2026-11-17)):
  one motor in the left piston (the right one is passive, normal per the producer), no end stop (fw 1.13 stalls it).
  On silicon (0.32 from 21:42, 0.33 from 22:05): the upper button (3,15) = pin 41 = up, the lower (3,14) = pin 36 =
  down; the speed is fw 1.13's; **travel about 18 s up, 15 s down** (analysis-log.md 22:05–22:25). 0.33 limits each
  run by a position estimate (the time to the estimated end plus 1 s; re-zeroed at each end; kept across restarts in
  `.noinit`); 0.34 builds in the measured travel times. The piston was left flat.
- **Not flashed:** **M4 0.5** (`work/fwbuild/rmk-0.5/ctrl87-rmk-abin.bin`,
  `e6eda94f…1102`, `0x37000` bytes): RMK with the flash clock of M3 0.14. RMK still builds and passes its checks after
  0.21's keymap change (Fn+B transparent to layer 0's B in RMK, the same key as before; `e51f477b…83ab`, `0x38000`
  bytes, not kept as a version).
- **Kernel driver `kernel/hid-rdmctmzt.c`** (battery as a `power_supply` for UPower; [kernel/README.md](../kernel/README.md)):
  the upstream review fixes (2026-11-19, 2026-11-22) and the firmware-independent link byte (only `02` = no link) are
  **tested on the hardware 2026-11-22** (power switch, reload, suspend/resume over the radio with M3 0.37; not the
  `rmmod` during an in-flight wait); the review-round build `8771e86a…` loaded since 19:50. The upstream patch
  [0001-HID-rdmctmzt-add-RDMCTMZT-keyboard-battery-driver.patch](../kernel/0001-HID-rdmctmzt-add-RDMCTMZT-keyboard-battery-driver.patch)
  is generated with `git format-patch` from `work/linux-hid`, `checkpatch.pl --strict` clean. The udev rule
  `70-ctrl87-vendor.rules` is installed (hidraw access without sudo).
- **Dongle:** vendor firmware **1.05** since 2026-11-22 20:12 (was `0x0102`; dump `work/xloader/dongle-flash-1.bin` is the
  way back), paired again with 1.13 at about 20:18, in the PC.
- Builds overwrite `work/fwbuild/ctrl87-<app>-abin.bin`; keep a copy per version in `work/fwbuild/<app>-<version>/`
  (M3 0.10–0.27, RMK 0.5 are there).
- The modes were checked on the host with a throwaway harness (`work/fxharness/`, not committed: `effects.rs` against
  the vendor file's tables, renders in `work/fxharness/mode*.png`).

## Next steps, in order

Everything on the keyboard needs the user's approval for that action and the cable secured ([AGENTS.md](../AGENTS.md)).

0. **The tilt in daily use (M3 0.35, same tilt code as 0.34):** watch that a hold through an end stops by itself about 1 s after it (the
   strain the user hears); after a restart the estimate is kept, after a power loss the first run gets the full travel
   plus 1 s. If an end is missed or the strain is long, adjust `UP_MS`/`DOWN_MS` (try with `tilt travel UP DOWN`).
   Then, if the user wants: preset positions or a hotkey (wishlist T2), and the motor's current with a meter.

   **Lighting follow-ups** (analysis-log.md 16:55–17:37): the dithering at other settings if the user wants (logo
   modes 1 and 2 at level 2). SRAM: 3.7 KiB of headroom below the stack limit (0.35); the next growth may need more
   code in XIP: the remaining candidate in analysis-log.md 17:25–17:37 is `Action`'s `Debug`.

   Then the backlight's current (a USB power meter, or the multimeter in series with the cell): level 5 white against
   off. The tilt motor's current too, the stall included.

1. **Upstream and the dongle on 1.05** (each keyboard step needs the user's approval, cable secured):
   1. **The driver patch v1 is sent** (2026-11-22, above; history of the preparation in analysis-log.md 2026-11-18 to
      2026-11-22). Next: watch the user's Proton inbox and lore for review mail and the kernel test robot; answer in
      plain text, inline. For a v2: edit in `work/linux-hid` on branch `b4/rdmctmzt`, amend the commit, add "Changes in
      v2" to the cover (`GIT_EDITOR=… work/b4venv/bin/b4 prep --edit-cover`; the editor gets the cover without the
      tracking section), `b4 send -o /tmp/b4out` to check, then `printf '\n\n\n' | work/b4venv/bin/b4 send` (it asks
      for Enter). `b4 prep --auto-to-cc` fails in the partial tree: put To/Cc as trailers in the cover by hand.
      Copy the result back to `kernel/hid-rdmctmzt.c` and regenerate `kernel/0001-…patch`.
   2. **M3's radio through dongle 1.05** (analysis-log.md 2026-11-23 16:50–17:40): two problems. (a) The dongle's hop
      index drifts ahead of ours during a connection (3 ahead after ~15 min: every event on another channel fails);
      inferred cause: after a failed event we anchored on the last try and fell behind the dongle. **M3 0.39 keeps the
      grid, flashed 2026-11-23 17:22**: 0 hops ahead after 2 and 23 min, 0.74 % failed (was 43 %), 1.2 % after 58 min.
      Next: after hours of use, `radio` (failed events about 1 %) and `tools/radio-hop-offset.py --capture 120` (still
      0). If the offset grows again, the cause is elsewhere. **Checked 19:03–19:08 on 0.40 (42 min):** 0.29 % failed,
      all on RF channel 44, 0 hops ahead; [H] the channel-44 failures are a neighbour's Wi-Fi on channel 9
      (analysis-log.md 2026-11-23 19:03). Check once more after a day. **Deferred by the user to 2026-11-25** (M3
      restarted 2026-11-24 ~16:46 by the power switch with the cable out, so its counters start then): plug the cable
      in, then `tools/c87-console.py radio`, `tools/radio-hop-offset.py --capture 120`, `radio` again, and
      `nmcli dev wifi` (the channel-44 hypothesis). Read-only, but ask the user to approve it first. (b) see
      item 3.
   3. **The lost first try of each event (cause known; M3 0.40 halves the cost):** dongle 1.05's radio stop at its
      event (`0x3000ACD4`) sets an "aborted" flag (`gp+0x18D`) and its radio interrupt (`0x3000ADB8`) drops the next
      reception, so the first packet after the dongle's event is never answered (0 of 33 952 on 0.39). **fw 1.13 loses
      it too** (2026-11-23, analysis-log.md 17:50–18:35): statically it sends the event's packet first and retries
      after its 200 µs window (about 258 µs), and against the new 1.05 model (`tools/emu-vendor.py --srf-host-fw
      105`) its first packet was dropped in 22 of 22 events, the retry answered. A dongle quirk, not ours. **M3 0.40's
      lead** (an event's packet once with no receive window, then the first try; `radio lead [off|US]`): first tries
      answered about 60 % at any gap from 0 to 200 µs; from an event's due time to its answered try 532 µs without the
      lead, 237 µs with 30 µs, 210 µs with 0 µs. **The other ~40 %, tested with M3 0.41** (analysis-log.md
      19:10–19:27): with `radio leads 2` the try was answered in 93.9 % of events (one lead: 57 %, three: 90 %, a 120 µs
      wait after the second lead: 85 %), so the hypothesis (dongle 1.05 often does not hear the first packet after its
      event at all) holds for most of them. Open, optional:
      - **2 leads as the default: measured 2026-11-23 20:06, no gain** (analysis-log.md 19:10–19:27, "Cost"): the
        median time to the answered try rises from about 130 to about 220 µs, the means are equal within the noise.
        The default stays at 1 (`radio leads` removed in 0.42). `LEAD_GAP_US` is 0 since 0.42. The remaining ~6 %
        unexplained.
   4. **systemd hwdb: PR #45006 merged 2026-11-24 00:22 UTC** (https://github.com/systemd/systemd/pull/45006, commit
      `cf4755a6db57`, merged by `yuwata`; branch `hwdb-ctrl87` in `work/systemd`). Done!
   5. **Optional driver follow-up (v2 or later):** with dongle 1.05 (`bcdDevice >= 0x0105`) the link byte is reliable
      (`04` = connected), so the driver could trust it and skip queries to an absent keyboard; not needed for
      correctness.
   6. **Optional checks on 1.05:** the interface-1 hang repro (expected to still hang, static), and the driver after a
      dongle power-up without the keyboard (byte `00`).
   7. **The keyboard on USB full speed** since the PC restart of 2026-11-22: a replug brings back high speed; if it
      keeps happening at boot, look at why the host chose full speed.

2. **Watch the battery display in daily use:** checked 2026-11-25 16:50 after 24 h on the radio: UPower, Fn+B and
   `battery history` agree (86 %, 4010 mV, −1.0 mV/h over the last 17 h; analysis-log.md 2026-11-25). Still to see:
   the one-off gauge below 20 %, and the red gauge that stays on at 10 % or less (with the bolt while charging). Then
   next for the display, the user's choice. The keyboard is on the cable again since 2026-11-25 16:50.
3. **The `kscan` key latency against the contact:** needs a logic analyser on a row and a column line (the GPIO
   input registers read all matrix pins 0 while the block scans).
4. **Open, not urgent:**
   - the cause of the morning hang of 2026-11-16 (the crash record will tell next time, below);
   - the one-off USB typing stop at 05:23 on 2026-11-16 after `radio off` (not reproduced);
   - the `kscan` timing fields `+0x08`–`+0x14` (constants in fw 1.13; only by experiment);
   - channel 16's failed first tries on the radio; a distance test with the cable out;
   - the battery scale against a voltmeter (optional);
   - a direct check that a loader session has no watchdog limit (statically answered: none; [analysis-log.md](analysis-log.md)).
5. **Battery life, active since 2026-11-25** (details in [analysis-log.md](analysis-log.md#open-questions), item 9).
   **Waiting for the user's USB-C power meter** (1 mA resolution or better). The large consumers are probably not the
   `kscan` block or the flash clock (a few % each at most, inference):
   1. **fw 1.13 powers the core down between radio events** (static, 2026-11-25,
      [hardware.md](hardware.md#idle-power-down-with-sram-kept-fw-113-static-2026-11-25)); we stay at 160 MHz in
      `wfi`. **Step (a) is in M3 0.44** (`power slow xtal|pll|volt`; works on the keyboard, analysis-log.md
      2026-11-25 18:00; `volt` adds up to 350 µs to a wake-up and more failed events). Step (b): the vendor's
      power-down (AON `+0x00` = 2, AON timer `0xB0720000`, a resume path for wake reason 5 in our reset handler, the
      radio PHY re-init per wake); a failed resume could leave the keyboard dead until a reset (the power switch may
      not cut the cell; `JP1` `RST`), so only after (a) is measured.
   2. **The radio block between events:** our radio clock stays on from start to stop (confirmed); try gating it.
   3. **The matrix in sleep** (fw 1.13: the rows as wake pins, `kscan` re-initialised on resume).
   **When the meter is here:** meter between the keyboard and a **USB charger** (not the PC: with a USB host active
   nothing is slowed), cell full (charger reports full), keyboard on the radio, all lights dark (idle 2 min). Set the
   mode with the cable on the PC first (`c87-console.py "power slow off"`, then `xtal`, `pll`, `volt`), move the
   cable to the meter and charger, read the current after a minute, back to the PC for the next mode.
   Also compare run C's 1.3 % failed radio events and 1085 ms latency peak (B 0.4 %, 151 ms); on battery, compare idle
   stretches, not the first hours after an unplug (the cell relaxes).
6. **M4 (RMK)** whenever RMK is tried next:
   - flash M4 0.5 like M3 (`c87-console.py loader`, `xloader.py write 0x2000 <image> --yes --reboot`): the storage
     must be read without a reset (log `storage: 0 sectors erased, 0 writes`), the start faster than 0.4's 236 ms,
     `xip` and `info` (0.4: 29 670 passes/s);
   - from Vial: the `Reboot` and `QK_CLEAR_EEPROM` keys, the tap dance on J, a macro and a combo;
   - whether the battery charges under our firmware;
   - **Before porting M3's features into RMK: flip [firmware/link.x](../firmware/link.x) to XIP-by-default**
     ([firmware-plan.md](firmware-plan.md#code-in-xip-stage-3-xip-by-default-before-merging-m3-into-rmk-planned-2026-11-25)).
     Bank A flash has ~201 KiB free, but SRAM is already tight under the current SRAM-by-default layout (M3 0.45:
     111.9 KiB SRAM copy + 20.8 KiB `.bss`, 3.1 KiB below the 16 KiB stack reserve; RMK: 106.4 KiB SRAM copy + 26.9 KiB
     peak stack). Put `.text` and `.rodata` in XIP by default (like fw 1.13's 48.5 KiB SRAM / 277.9 KiB XIP split),
     keep only the mandatory SRAM roots (flash commands, startup, trap/panic, clock/sleep) and hot paths
     (radio/USB/kscan) in `.sram.*`, and extend `tools/check-xip.py` to reject XIP `.rodata` loads from SRAM-only roots
     (not only XIP calls). Also consider lowering `XIP_IMAGE_OFFSET` (`0x28000`) once the SRAM copy shrinks.
   - M3's later work is not in RMK yet: the `kscan` block, the idle sleep, the watchdog and crash record, the radio,
     the LEDs and the display, the battery gauge, the backlight; the user wants the gauge's and the backlight's
     hotkeys configurable in Vial (custom keycodes, wishlist B2/L2; 2026-11-17);
   - NKRO and consumer usage `0x183` are missing in RMK 0.9 (its `MediaSelect` sends `0xB2`): candidates upstream;
   - the full-speed fallback (RMK's USB stack is built once; it would need a flag that survives the soft reset);
     untested behind a USB 1.1 hub (this PC has none).
   RMK is built with `firmware/patches/rmk-0.9.0.patch`: its storage `BUILD_HASH` is fixed at `0x308d1ad9`, so a new
   image keeps the storage; changing `RMK_BUILD_HASH` in `firmware/.cargo/config.toml` resets it on purpose, `keymap
   reset` erases it ([firmware/README.md](../firmware/README.md#settings-storage-m4-04)).
7. **Radio and dongle, optional:** listen on channels 16/44/68 with the RAM probe on the dongle (it links again since
   2026-11-23 21:00, 6.5 KB below stage 1's limit; analysis-log.md 20:30–21:05); the BLE block's clock
   ID and version registers; the vendor's long press on Fn+1–4 (pairing?). **Our own firmware on the dongle is not
   safe** (no known `BOOT` pad, so an image that hangs before its loader entry bricks it; [safety.md](safety.md)).
8. Ideas: decode the vendor functions in layer 1; a released `embassy-usb-synopsys-otg` would let us drop the two
   back-ported DWC2 fixes in `firmware/src/usb.rs`.

## If the keyboard stops

It restarts by itself after 5.6 s (watchdog), or after a power cycle. Then at once `tools/c87-console.py crash` and
the first console lines; name the code addresses with the running version's `.nm` in `work/fwbuild/m3-<version>/`. A
power-off (cable out *and* switch off) loses the record. A red top-left display pixel marks an automatic restart;
dismiss it with Fn+Backspace held 2 s or `crash clear`.

## Ways back and quick start

- **Into the ROM loader** while our firmware runs: `tools/c87-console.py loader`, or unplug, hold Esc and plug in (the
  Esc check runs before the watchdog start and the clock switch). While vendor 1.13 runs: `sudo
  tools/vendor-loader.py` (its HID command `0xF0`; only in wired mode, Fn+5). After a loader entry without a write,
  boot mode 3 stays until a write or a power loss ([safety.md](safety.md)).
- **Write our image:** `tools/xloader.py write 0x2000 work/fwbuild/<app>-<version>/ctrl87-<app>-abin.bin --yes
  --reboot` (reads back and verifies; log in `work/xloader/`).
- **Vendor 1.13:** in the loader, `tools/xloader.py write 0x2000 work/xloader/ff-4k.bin --yes --reboot` (erases bank
  A's first sector, so bank B boots; RMK's storage stays), or `tools/xloader.py restore work/xloader/flash-1.bin
  --range 0x2000:0x78000 --yes --reboot` (also erases RMK's storage). Vendor 1.13's modes: Fn+4 = 2.4 GHz, Fn+5 =
  wired; in 2.4 GHz mode it is not on USB.
- **RMK 0.4 exactly as it was:** `tools/xloader.py restore work/xloader/flash-rmk04.bin --range 0x2000:0x70000 --yes
  --reboot`.
- **The whole flash as delivered:** `work/xloader/flash-1.bin` (`a569e3d7…`); copies in `~/Documents/ctrl87-backup/`.
- **Build:** `tools/build-firmware.sh m3` (or `rmk`); it runs all emulator checks.

## ROM loader through `JP1` (only if no firmware runs)

Case open, clip on `JP1` (green = `GND` pin 2, brown = `RST` pin 3, red = `BOOT` pin 4; the clip is unstable, secure
the cable). **Enter:** twist red with green, then tap brown against them for about 0.3 s: `lsusb` shows `a700:0002
X-Loader`; one session per entry (tap `RST` again for a new one). **Leave:** untwist red, tap brown against green, or
use `--reboot` on the `xloader.py` run after untwisting red. The power switch may not cut the battery: treat the open
board as live; the battery plugs are too tight to pull.

## Equipment wanted

- ~1 kΩ resistors for `RST`/`BOOT`; a 1×6 pin header (2.54 mm) for `JP1` instead of the clip.
- A USB logic analyser (8 channels, 24 MHz, sigrok/PulseView): the `kscan` latency (step 4), the LED and display
  timing.
- A multimeter (the battery scale; clip contact).
