# Ctrl87

Open-source firmware for the **Focus Lab CTRL87** keyboard, written in Rust and built on [RMK](https://github.com/rmk-rs/rmk).

> **Early beta.** This firmware runs daily on one keyboard, but other production batches have not been tested yet. Before you flash anything, read [docs/safety.md](docs/safety.md) and back up your original firmware so you can always restore stock.

## Stock firmware vs. Ctrl87 open firmware

| Area | Stock firmware | Ctrl87 open firmware |
|---|---|---|
| Keymap and macros | Proprietary web driver | Live editing in **Vial** (layers, macros, tap-dance, combos) across Linux, Windows, and macOS |
| Wireless stacks | Proprietary 2.4 GHz and BLE stacks (with sleep wake bugs) | Clean-room Rust **2.4 GHz** and **Bluetooth 5.0** stacks with reliable deep-sleep wake |
| 2.4 GHz interference | Fixed channel behavior | **Automatic frequency hopping** detects Wi-Fi congestion and shifts to quieter channels |
| Live configuration | USB-only web app | Live config over **USB**, the **2.4 GHz dongle**, and **Bluetooth LE** via [ctrl87-companion](https://github.com/jacerle/ctrl87-companion) |
| 16 × 12 display and RGB | Fixed stock slots with limited flash space | **468 KiB Bank B Asset Partition** for custom animations, `VialRGB`, per-key painting, and a **live audio spectrum analyzer** |
| Tilt motor | No stop limit (stalls if held at end of travel) | **Position-estimated end-stop protection** stops the motor safely at both ends |
| Linux battery status | No battery reporting over 2.4 GHz | Included Linux kernel HID driver (`kernel/hid-rdmctmzt.c`) and upstream `systemd` rule |
| Build customization | Single closed binary | Compile-time feature toggles (`ble`, `radio`, `display`, `backlight`, `spectrum`) |

## Features

- **Live keymap editing with Vial.** Remap keys, add layers, record macros, and configure tap-dance or combos from Linux, Windows, or macOS. Settings persist in flash across firmware updates.
- **Open Bluetooth 5.0 and 2.4 GHz wireless.** Pair up to three Bluetooth hosts or connect through the unmodified stock 2.4 GHz USB dongle. Switch between USB, Bluetooth, and 2.4 GHz on the fly.
- **Automatic 2.4 GHz interference avoidance.** When nearby Wi-Fi traffic drops packets, the firmware measures link quality and moves to quieter channels without dropping your connection.
- **Live configuration over every transport.** Adjust display animations, brightness, Esc logo LEDs, per-key RGB, sleep timers, and wireless slots over USB, the 2.4 GHz dongle (`AA C0` tunnel), or the BLE `Ctrl87VendorService` GATT service.
- **Live 16-band audio spectrum analyzer.** Stream desktop or Android audio over USB, 2.4 GHz, or Bluetooth LE to the 16 × 12 dot-matrix display, the 84 per-key LEDs, or both. Includes seven built-in visualizers (**Spectrum Bars**, **Winamp Mirror**, **Audio Fire**, **Oscilloscope**, **Milkdrop**, **Matrix Rain**, and **Headbopper**) with per-visualizer colour themes and beat-reactive effects.
- **Per-key RGB and 16 × 12 dot-matrix display.** Supports `VialRGB`, 20 stock-style key effects, custom painted per-key static colours, stepped perceptual brightness down to dark-room levels, smooth idle dimming, five independent Esc-side logo LEDs, key labels, and a battery gauge.
- **468 KiB Bank B Asset Partition.** Instead of keeping an unused copy of stock firmware in Bank B, [ctrl87-companion](https://github.com/jacerle/ctrl87-companion) saves your backup to your computer and uses Bank B for lighting tables, key labels, and custom 16 × 12 animations (including typing-reactive speed).
- **Power management and deep sleep.** On battery, the keyboard dims lighting on idle, scales down its clock, and enters deep sleep after a configurable timeout. Press any key or plug in USB to wake straight back into your active wireless mode.
- **Tilt-motor protection.** The motorized left tilt leg has no end-stop sensor. The firmware tracks estimated travel time and stops the motor safely at both ends.
- **Linux desktop integration.** Includes a Linux kernel HID battery driver (`kernel/hid-rdmctmzt.c`, submitted upstream) for the 2.4 GHz dongle and an upstream `systemd` hwdb rule.

## Installing

Use [ctrl87-companion](https://github.com/jacerle/ctrl87-companion) to back up and flash your keyboard over USB:

1. Back up your keyboard's full 1 MiB flash to your computer so you always have a verified Stock Backup.
2. Extract lighting tables, key labels, and stock animations locally from your backup (copyrighted vendor files are not redistributed here).
3. Download a verified firmware release from this repository and flash both the Bank A firmware and your Bank B Asset Partition over USB.

## Main shortcuts

You can remap any of these in Vial.

| Shortcut | Action |
|---|---|
| Hold `Esc` while plugging in | Enter USB ROM loader (hold 1.5 s when waking from deep sleep) |
| `Fn+1`, `Fn+2`, `Fn+3` | Switch to Bluetooth host 1, 2, or 3 (hold 3 s to pair) |
| `Fn+4` | Switch to the 2.4 GHz dongle (hold 3 s to pair, then replug the dongle) |
| `Fn+5` | Switch to wired USB |
| `Fn+B` | Show the battery gauge on the display |
| `Fn+F1`–`Fn+F12` | Media, brightness, and system shortcuts |
| `Fn+Backspace` | Toggle key backlight power (hold 2 s to clear a restart alert) |
| `Fn+\`, `Fn+Enter` | Cycle key backlight mode or colour |
| `Fn+Up` / `Fn+Down`, `Fn+Right` / `Fn+Left` | Adjust key backlight brightness or speed |
| `Fn+RShift`, `Fn+;`, `Fn+'`, `Fn+=`/`-`, `Fn+]`/`[` | Control the five Esc-side logo LEDs |
| Display button / `Fn+Display` | Cycle display animations / toggle key labels |
| `Fn+PgDn`, `Fn+PgUp`, `Fn+Ins`/`Del`, `Fn+Home`/`End` | Control display power, colour, brightness, and speed |

## Known limitations

- **Six-key rollover over USB.** Full N-key rollover over USB is not supported in RMK 0.9 yet.
- **Display and logo settings live outside Vial.** Key backlight effects, colour, brightness, and speed work in Vial's `VialRGB` tab. The 16 × 12 display, five Esc-side logo LEDs, per-key static painter, and sleep timers are controlled via shortcuts or [ctrl87-companion](https://github.com/jacerle/ctrl87-companion).
- **The 2.4 GHz dongle stays on stock firmware.** The dongle has no known hardware recovery pin, so flashing custom code to it risks permanent bricking. The keyboard firmware talks directly to the unmodified stock `1.05` dongle.
- **Tight Bank A flash budget.** Bank A ends at `0x1306E000`. Release builds strip diagnostic logs (`CTRL87_DIAG_FEATURES=none`) so all five features (`ble`, `radio`, `display`, `backlight`, `spectrum`) fit together. Custom builds that enable `diag-logs` need to disable one feature with `CTRL87_DISABLE_FEATURES`.
- **Charging cap and battery-only sleep current.** The battery charger IC is not identified yet, so an 80 % charge limit is not available. Battery-only deep-sleep current still needs a direct wire measurement without USB power attached.
- **Bottom-row backlight visual check.** The jumper-wire repair on the test board restored the 16 × 12 display, which is verified working; a final visual check of bottom-row per-key backlights and live `VialRGB` in `vial-gui` is still open.
- **Single-unit hardware testing.** Everything has been tested daily on one CTRL87 unit.

## Hardware overview

Before writing the firmware, we reverse-engineered the CTRL87 hardware from scratch:

- **SoC:** A NationalChip Sagitta RISC-V wireless chip (`RDM8312B4`) running up to 160 MHz, with Synopsys DWC2 USB, Bluetooth 5.0 (CEVA RivieraWaves core), and a 2.4 GHz SmartRF radio sharing one PCB antenna. Both wireless stacks live in flash rather than ROM, which allowed replacing them with open Rust code.
- **Flash:** 1 MiB NOR flash split into Bank A (firmware), Bank B (repurposed as the 468 KiB Asset Partition), and settings storage. Images use a CRC-32 checksum with no cryptographic signature.
- **LED chain:** All 281 WS2812-style LEDs (5 Esc-side logo LEDs, 84 per-key LEDs, and the 16 × 12 dot-matrix display) sit on one continuous chain driven by IODMA.
- **Tilt mechanism:** Only the left leg has a motor (`TC118S` driver); the right leg follows passively with no end-stop sensor.
- **Recovery:** The chip has a built-in USB ROM recovery loader, reachable by holding `Esc` at plug-in, via console command, or through the `JP1` PCB header.

## Building from source

Start in [docs/README.md](docs/README.md) for hardware notes, flash layout, wireless protocol specs, and safety rules.

Build the full-feature release binary (runs host unit tests, compiles inside the Rust container, and checks Bank A XIP and manifest constraints):

```bash
CTRL87_DIAG_FEATURES=none CTRL87_EMU_GROUPS=none tools/build-firmware.sh rmk
```

To run the Unicorn RISC-V CPU emulator test suite locally without a keyboard (checks startup, flash storage, battery readings, tilt, radio, and crash recovery):

```bash
python3 -m venv work/venv
work/venv/bin/pip install -r tools/requirements-emu.txt
CTRL87_DISABLE_FEATURES=spectrum CTRL87_EMU_GROUPS=smoke tools/build-firmware.sh rmk
```

Repository layout:

- [docs/](docs/README.md): technical documentation, safety guide, hardware findings, and wishlist.
- [firmware/](firmware/README.md): Rust firmware source code and RMK patches.
- [kernel/](kernel/README.md): Linux HID battery driver for the 2.4 GHz dongle.
- [tools/](tools/README.md): build scripts, flashing utilities, emulator tests, and analysis scripts.

## License and disclaimer

Licensed under either [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.

This project is not affiliated with Focus Lab, Swagkeys, NationalChip, or the vendor firmware authors. No vendor binaries, web-driver code, or copyrighted vendor assets are included in this repository.
