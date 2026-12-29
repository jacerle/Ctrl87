# Changelog

All notable user-facing changes to the Ctrl87 open-source firmware are documented here.
Release workflows read the matching version section from this file when publishing a GitHub Release.

## v1.3.1 (2026-12-28)

This release includes all features from the unpublished `v1.2.0` and `v1.3.0` tags, which were blocked from publishing by a CI workflow bug.

### Added

- **Live audio spectrum analyzer (Spectrum v2):** Stream 16-band audio from your computer or Android phone over USB, the 2.4 GHz dongle, or Bluetooth LE to the 16 × 12 dot-matrix display, the 84 per-key LEDs (plus the 5 Esc-side logo LEDs), or both.
- **Seven built-in visualizers with colour themes:** Spectrum Bars (VU, Theme, and Synth styles), Winamp Mirror, Audio Fire, Oscilloscope (2-pixel bridged waveform), Milkdrop (beat-triggered shockwave rings and plasma), Matrix Rain, and Headbopper (Rooster Mask and Neon Shades).
- **Bank B passthrough:** Run the audio spectrum on the per-key LEDs while your custom Bank B animation continues playing on the 16 × 12 display.
- **Live configuration over Bluetooth LE:** Added the `Ctrl87VendorService` GATT service so `ctrl87-companion` (desktop and Android) can configure the keyboard and stream audio over Bluetooth LE, alongside USB and 2.4 GHz.
- **Build-time feature toggles:** Custom firmware builds can disable individual subsystems (`ble`, `radio`, `display`, `backlight`, `spectrum`) at compile time.
- **Procedural 16 × 12 animation generator:** Added `tools/gen-animations.py` (campfire, plasma, lava lamp, snow, and aquarium) for generating custom APNG animations.

### Fixed

- **Minimum-brightness idle dimming:** Dimming the display or key backlights while idle at brightness level 1 no longer turns the LEDs completely off before sleep.

## v1.1.2 (2026-12-22)

### Changed

- **Faster 2.4 GHz link-loss recovery:** Lowered the disconnect detection threshold so the keyboard reconnects sooner after a brief wireless drop.
- **Quicker emergency channel-hopping:** Reduced the emergency frequency-hopping cooldown to 45 seconds so the keyboard escapes sudden heavy Wi-Fi interference faster.

## v1.1.1 (2026-12-22)

### Fixed

- **Hardened 2.4 GHz configuration tunnel:** Fixed dropped acknowledgements, out-of-order continuation packets, and stale replies leaking across radio restarts.
- **Clean replies on power and reset commands:** Commands that reboot, enter the ROM loader, enter deep sleep, or reset the keymap now send their reply over 2.4 GHz before taking effect.

## v1.1.0 (2026-12-22)

### Added

- **Wireless configuration over 2.4 GHz:** Added a bidirectional console tunnel over the stock 2.4 GHz dongle so you can configure the keyboard wirelessly without plugging in USB.

### Changed

- **Calmer, wider 2.4 GHz frequency hopping:** Expanded the active hop set to 4–6 clean channels, avoided mid-typing channel probes, and stopped rapid channel thrashing in noisy Wi-Fi environments.

### Fixed

- **Solid-colour monochrome display slots:** Fixed monochrome display slots set to a fixed colour (non-rainbow) so they render in a solid colour instead of a dimmed static pattern.

## v1.0.4 (2026-12-20)

### Changed

- **10-step perceptual brightness:** Replaced the 4-step display and 5-step backlight scales with a shared 10-step perceptual brightness curve (0–10) that reaches down to dark-room levels.
- **Dimmed status indicators:** Automatic status popups, Caps Lock, limit-blink indicators, and the crash alert pixel now dim to match your active brightness level instead of flashing at full brightness.
- **Console brightness control:** Exposed `backlight on|off|level 0-10` on the console. Existing saved lighting settings migrate automatically.

## v1.0.3 (2026-12-20)

### Changed

- **Restored 2.4 GHz stability:** Reverted the aggressive radio retry timing from `v1.0.0` back to the proven `v0.58.0` baseline after extended testing showed regressions.

### Fixed

- **Safer frequency hopping:** Aborts channel switches cleanly if you start typing or disconnect, and only probes new channels after 8 seconds of idle time when actual packet loss occurs.

## v1.0.0 (2026-12-20)

### Changed

- **First `1.0` milestone release** with simplified version numbering (`1.0.0`).
- **2.4 GHz radio and frequency-hopping tuning:** Kept the radio synthesizer warm across retries and short typing bursts to reduce wireless latency, increased cold-wake settling time, and tuned automatic frequency-hopping thresholds for faster escape from noisy channels. *(Later refined in `v1.0.3`.)*

## v0.58.0 (2026-12-18)

### Added

- **Toggleable diagnostic builds:** Added compile-time diagnostic feature flags (`diag-*`) and diagnostic reporting in `info`, freeing Bank A flash headroom for future features in release builds.

## v0.57.0 (2026-12-18)

### Added

- **Unilateral Tap support in Vial:** Defined the CTRL87 left/right hand map so Vial's Unilateral Tap bilateral mod filtering works accurately on this layout.
- **Full lighting and power configuration:** Added console commands and flash persistence for all 16 × 12 display settings (power, slot, brightness, speed, colour, rainbow, and key labels), the five Esc-side logo LEDs, lighting idle dim/off timers, per-key custom static RGB painting, and the automatic deep-sleep timeout (default 10 minutes).

### Changed

- **Settings storage upgrade:** Upgraded flash settings to format 5 while migrating existing settings cleanly.

## v0.56.2 (2026-12-18)

### Changed

- **Better 2.4 GHz range and stability:** Raised radio synthesizer settling time from 80 µs to 300 µs to eliminate couch-range packet retries while keeping idle power savings.
- **Calmer frequency hopping:** Raised interference thresholds and cooldowns and waited for 8 seconds of typing idle before wide channel probes, stopping unnecessary hopping on minor background noise.

## v0.56.1 (2026-12-18)

### Added

- **Display key-labels toggle:** Added the `display labels on|off` console command with flash persistence.
- **Deep-sleep wake diagnostics:** Recorded deep-sleep wake registers in the crash log to aid troubleshooting.

### Changed

- **Automatic deep sleep off by default:** Disabled automatic deep sleep by default while investigating wake behavior (restored as a configurable setting in `v0.57.0`).

## v0.56.0-rc.1 (2026-12-10)

### Added

- **`VialRGB` key-backlight support:** Control per-key RGB effects, colour, brightness, and speed directly from Vial's `VialRGB` tab.

## v0.55.0 (2026-12-09)

First public GitHub release of the open-source Rust firmware for the Focus Lab CTRL87, built on RMK 0.9.

### Highlights

- **Live keymap editing with Vial:** Remap keys, add layers, record macros, and configure tap-dance or combos across Linux, Windows, and macOS with flash persistence.
- **Tri-mode wireless and USB:** Wired USB, open Bluetooth 5.0 stack (up to 3 paired hosts plus Battery Service), and open 2.4 GHz SmartRF stack compatible with the unmodified stock dongle (with pairing and automatic frequency hopping).
- **468 KiB Bank B Asset Partition:** Repurposes Bank B flash for lighting tables, key labels, and custom 16 × 12 dot-matrix animations instead of holding an unused copy of stock firmware.
- **LED chain, display, and tilt protection:** Drives all 281 WS2812 LEDs (5 Esc-side logo LEDs, 84 per-key LEDs, and the 16 × 12 display), on-display battery gauge, and position-estimated end-stop protection for the motorized tilt leg.
- **Power management and recovery:** Idle lighting dimming, deep sleep with keypress and USB plug-in wake, watchdog and crash logging, and unconditional `Esc`-hold recovery into the USB ROM loader.
