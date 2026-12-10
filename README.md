# Ctrl87

Open-source firmware for the **Focus Lab CTRL87** keyboard, written in Rust and built on [RMK](https://github.com/rmk-rs/rmk).

> **Early beta.** This firmware runs daily on one keyboard, but it has not been tested on other production batches yet. Before you flash anything, read [docs/safety.md](docs/safety.md) and back up your original firmware so you can always go back.

## What you get

- **Live keymap editing with Vial.** Remap keys, add layers, record macros, and set up tap-dance or combos from Linux, Windows, or macOS. Your settings stay saved across firmware updates.
- **Bluetooth and 2.4 GHz wireless written from scratch.** Pair with up to three Bluetooth devices or use the stock 2.4 GHz USB dongle, and switch between USB, Bluetooth, and 2.4 GHz on the fly.
- **Automatic interference avoidance on 2.4 GHz.** If a nearby Wi-Fi network crowds the wireless channel, the keyboard notices the dropped packets and smoothly moves to quieter channels without losing your connection.
- **Long battery life with deep sleep.** When idle on wireless, the keyboard steps down its power use and enters deep sleep after 10 minutes. Press any key or plug in the USB cable and it wakes right back up into the wireless mode you were using.
- **Per-key RGB lighting and the 16 × 12 dot-matrix display.** Supports the keyboard's per-key lighting effects, custom painted per-key colours, smooth idle dimming, the five logo LEDs next to `Esc`, key labels, battery gauge, and display animations.
- **Tilt-motor protection.** The motorized tilt leg has no physical stop switch, so holding the tilt button on stock firmware stalls the motor. Our firmware tracks the estimated position and stops the motor safely at each end.
- **More space for animations.** Instead of keeping a copy of the old stock firmware sitting unused on the keyboard, the companion flasher saves your backup to your computer and uses the second half of the keyboard's flash memory for lighting tables and display animations.
- **Linux battery reporting.** Includes a Linux kernel driver (`kernel/hid-rdmctmzt.c`, submitted upstream) so your desktop shows the keyboard's battery level over the 2.4 GHz dongle, plus a `systemd` rule (already merged upstream).

## Installing

Use the companion flasher, [ctrl87-flasher](https://github.com/jacerle/ctrl87-flasher), to back up and flash your keyboard safely over USB:

1. Back up your keyboard's original firmware to your computer so you always have a clean restore image.
2. Extract your keyboard's lighting tables and display assets locally (we do not redistribute copyrighted vendor files).
3. Download a verified firmware release from this repository and flash both the firmware and your asset partition over USB.

## Main shortcuts

You can remap these in Vial at any time.

| Shortcut | Action |
|---|---|
| Hold `Esc` while plugging in | Enter USB flashing mode (hold 1.5 s when waking from deep sleep) |
| `Fn+1`, `Fn+2`, `Fn+3` | Switch to Bluetooth device 1, 2, or 3 (hold 3 s to pair) |
| `Fn+4` | Switch to the 2.4 GHz dongle (hold 3 s to pair, then replug the dongle) |
| `Fn+5` | Switch to wired USB |
| `Fn+B` | Show the battery gauge on the display |
| `Fn+F1`–`Fn+F12` | Media, brightness, and system shortcuts |
| `Fn+Backspace` | Turn key backlight on or off (hold 2 s to clear a restart alert) |
| `Fn+\`, `Fn+Enter` | Change key lighting mode or colour |
| `Fn+Up` / `Fn+Down`, `Fn+Right` / `Fn+Left` | Change key lighting brightness or speed |
| `Fn+RShift`, `Fn+;`, `Fn+'`, `Fn+=`/`-`, `Fn+]`/`[` | Control the five logo LEDs next to `Esc` |
| Display button / `Fn+Display` | Cycle display animations / toggle key labels |
| `Fn+PgDn`, `Fn+PgUp`, `Fn+Ins`/`Del`, `Fn+Home`/`End` | Control display power, colour, brightness, and speed |

## What does not work yet and what we still do not know

We want to be honest about the current gaps:

- **Six-key limit over USB.** Full N-key rollover over USB is not supported in RMK 0.9 yet.
- **Display and logo-strip settings are not in Vial's UI.** Key backlight effects, colour, brightness, and speed work in Vial's built-in Lighting tab (`VialRGB`), while the 16 × 12 dot-matrix display and the five independent Esc-side logo LEDs are controlled with keyboard shortcuts or the USB console.
- **The 2.4 GHz dongle stays on stock firmware.** The dongle has no known hardware recovery pin, so flashing custom code to it could brick it permanently. Our keyboard firmware talks directly to the stock `1.05` dongle instead.
- **Final display check pending a hardware repair.** Our test keyboard has a damaged trace next to the spacebar LED, so the display and bottom-row LEDs (which worked on earlier builds) need a final check on hardware once that board is soldered back together.
- **Open animation pack.** The extra flash space for animations is ready, and adding original open-source animations is next on the [wishlist](docs/wishlist.md).
- **Charging and battery unknowns.** We have not yet identified the exact battery charging chip, so we do not know if firmware can cap charging at 80 %. We also still need to measure battery-only deep-sleep power draw directly on the battery wires (without the USB power circuit attached).
- **One keyboard tested so far.** Everything has been tested on a single CTRL87 unit.

## What we found inside the keyboard

We reverse-engineered the CTRL87 from scratch before writing the firmware. Here is the short version of what is inside:

- **Main chip:** A RISC-V wireless chip (marked `RDM8312B4`, from NationalChip's Sagitta family) running up to 160 MHz, with built-in USB, Bluetooth 5.0, and a 2.4 GHz radio sharing one PCB antenna. Both wireless stacks live in flash memory rather than being locked in ROM, which is why we could replace them with open code.
- **Memory:** 1 MB of flash storage, split into two main banks plus settings storage. Firmware images are checked with a standard checksum, not cryptographically signed.
- **Lights and display:** All 281 LEDs (5 logo lights, 84 key lights, and the 16 × 12 display) sit on one continuous chain.
- **Tilt mechanism:** Only the left leg has a motor; the right leg follows passively. There is no end-stop sensor.
- **Recovery:** The chip has a built-in USB recovery loader in read-only memory, reachable by holding `Esc` at plug-in, via software command, or through the `JP1` header on the circuit board.

## Documentation and building from source

If you want the technical details (hardware notes, flash layout, wireless protocols, safety rules, and developer guides), start in [docs/README.md](docs/README.md).

You can also build and test the firmware locally without a keyboard. The build script runs an automated CPU emulator test suite that checks startup, flash storage, battery readings, and crash recovery:

```bash
python3 -m venv work/venv
work/venv/bin/pip install -r tools/requirements-emu.txt
tools/build-firmware.sh rmk
```

Repository layout:

- [docs/](docs/README.md): technical documentation, safety guide, hardware findings, and wishlist.
- [firmware/](firmware/README.md): Rust firmware source code.
- [kernel/](kernel/README.md): Linux HID battery driver for the 2.4 GHz dongle.
- [tools/](tools/README.md): build scripts, flashing utilities, emulator tests, and analysis scripts.

## License and disclaimer

The firmware under `firmware/` is dual-licensed under **MIT OR Apache-2.0**.

This project is not affiliated with Focus Lab, Swagkeys, NationalChip, or the vendor firmware authors. No vendor binaries, web-driver code, or copyrighted vendor assets are included in this repository.
