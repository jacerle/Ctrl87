# Ctrl87

Open-source Rust firmware for the **Focus Lab CTRL87** keyboard, built on [RMK](https://github.com/rmk-rs/rmk) with Vial live remapping, clean-room Bluetooth LE 5.0 and 2.4 GHz wireless stacks, automatic frequency hopping, deep sleep, RGB lighting, 16 × 12 dot-matrix display support, and tilt-motor protection.

> **Status: public beta / pre-release.** Daily-driven on a single hardware unit; not yet tested across multiple production revisions.
> **Read [docs/safety.md](docs/safety.md) before flashing anything.** Always back up your stock flash to your computer first so you have a verified way back to the vendor firmware.

## Highlights

- **RMK 0.9 + Vial live configuration:** remap keys, layers, macros, tap-dance, combos, and 27 custom keycodes on the fly from Linux, Windows, or macOS—persisted in dedicated flash storage across firmware updates.
- **Clean-room wireless (no vendor radio blobs):**
  - **Bluetooth LE 5.0** via our own RivieraWaves peripheral link layer + `trouble-host`, supporting 3 bonded host slots (`Fn+1`–`Fn+3`), HOGP keyboard/consumer/Caps Lock LEDs, and standard BLE Battery Service.
  - **2.4 GHz wireless** compatible with the stock CTRL87 dongle (firmware `1.05`), including in-firmware pairing (`Fn+4` held 3 s) and **automatic Adaptive Frequency Hopping (AFH)** that monitors per-channel packet loss and seamlessly switches away from congested Wi-Fi bands across 35 RF channels without dropping the link.
- **Multi-stage power management & deep sleep:**
  - Automatically steps from 160 MHz `wfi` idle sleep → 24 MHz / PLL-off / voltage-scaled slow sleep between radio events → **`AON` deep sleep** after 10 minutes idle (`~3.4–4.0 mA` measured on the 5 V USB power path; wakes instantly on any keypress or USB plug-in directly back into your last wireless mode `2.4G` or `BT1`–`BT3`).
- **Full flash utilization (no stock firmware dead weight):**
  - Bank A (`0x02000`–`0x6E000`, 432 KiB) holds the open firmware, `0x70000`–`0x78000` (32 KiB) holds RMK/Vial storage, and Bank B (`0x78000`–`0xED000`, **468 KiB**) is repurposed as a versioned `C87A` **Asset Partition** ([docs/asset-partition.md](docs/asset-partition.md)) for lighting tables, key labels, and 16 × 12 animations.
- **Tilt-motor protection:** the stock tilt piston has no end-stop switch and stalls when held; our firmware tracks estimated piston position and stops the motor automatically at each end of travel.
- **Linux desktop integration:** includes `kernel/hid-rdmctmzt.c` (submitted upstream to `linux-input`) for reporting battery charge over the 2.4 GHz dongle to UPower, plus a `systemd` hwdb entry (merged upstream in `systemd` PR #45006).

## Flashing with `ctrl87-flasher`

The recommended way to back up and flash your keyboard is the companion tool:

- **[ctrl87-flasher](https://github.com/jacerle/ctrl87-flasher)** — cross-platform flasher for the CTRL87.

`ctrl87-flasher` handles the full workflow safely:
1. **Backs up your stock firmware** from the keyboard to your computer before writing anything, so you can always restore it later without keeping stock firmware sitting as dead weight in Bank B.
2. **Extracts your keyboard's lighting tables and display assets locally** into a Bank B `C87A` **Asset Partition** (since we do not redistribute copyrighted vendor assets).
3. **Downloads verified firmware builds** from this repository's GitHub Releases (using the v1 [Release Manifest](docs/release-manifest.md) `manifest.json` + `SHA256SUMS`) and flashes Bank A and Bank B over USB via the SoC's ROM loader.

## Supported features

- **Connectivity:** USB (high speed with full-speed fallback + remote wake-up), 2.4 GHz dongle (pairing + automatic AFH), and BLE 5.0 (3 bonded hosts), with live switching and automatic USB plug/unplug switching.
- **Keymap & Vial:** 84-key TKL + tilt/display buttons, layers, macros, tap-dance, combos, media/consumer keys, and custom Vial keycodes (`USER00`–`USER26`).
- **Lighting:** per-key RGB (20 animated modes + custom painted per-key mode), 5-LED logo bar next to `Esc` (5 modes including temporal dithering for smooth low-brightness fades + Caps Lock indicator), and smooth 1 s idle dim/off fade.
- **16 × 12 dot-matrix display:** battery gauge (on startup, cable plug/unplug, `Fn+B`, and low-battery warnings), mode/status indicators, key labels, and animated display slots loaded from the Bank B **Asset Partition**.
- **Hardware protection & diagnostics:** 5.6 s hardware watchdog, persistent crash record with red-pixel alert, USB CDC-ACM diagnostic console, and `Esc`-held-at-plug-in bootmagic to enter the ROM loader without opening the case.

## Default hotkeys

All shortcuts are on the `Fn` layer unless noted and can be remapped in Vial:

| Shortcut | Action |
|---|---|
| `Esc` held while plugging in | Enter the ROM USB loader for flashing (1.5 s hold when waking from deep sleep) |
| `Fn+1` / `Fn+2` / `Fn+3` | Switch to Bluetooth host `BT1` / `BT2` / `BT3` (hold 3 s to pair) |
| `Fn+4` | Switch to 2.4 GHz dongle (hold 3 s to pair, then replug dongle) |
| `Fn+5` | Switch to wired USB |
| `Fn+B` | Show battery gauge on the display |
| `Fn+F1`–`Fn+F12` | Media, brightness, and consumer keys |
| `Fn+Backspace` | Toggle key backlight (hold 2 s to dismiss a crash alert) |
| `Fn+\` / `Fn+Enter` | Next key lighting mode / next colour |
| `Fn+Up` / `Fn+Down` | Key brightness up / down |
| `Fn+Right` / `Fn+Left` | Key effect speed faster / slower |
| `Fn+RShift`, `Fn+;`, `Fn+'`, `Fn+=`/`-`, `Fn+]`/`[` | Logo LEDs on/off, mode, colour, brightness, speed |
| Display button / `Fn+Display` | Next display animation slot / toggle key labels |
| `Fn+PgDn`, `Fn+PgUp`, `Fn+Ins`/`Del`, `Fn+Home`/`End` | Display on/off, colour, brightness, speed |

## Building & testing locally (no hardware required)

The firmware uses a pinned Rust toolchain (`firmware/rust-toolchain.toml`) and ships with an automated **Unicorn CPU emulator** test suite that verifies the XIP/SRAM layout, `ABIN` header, cold boot, RMK flash storage, SAR ADC battery readout, and crash/watchdog paths—so you can build and test changes without a keyboard connected.

```bash
# One-time setup: create the Python venv for Unicorn tests
python3 -m venv work/venv
work/venv/bin/pip install -r tools/requirements-emu.txt

# Build M4 (RMK) firmware and run all emulator checks
tools/build-firmware.sh rmk
```

The resulting `ABIN` image is written to `work/fwbuild/ctrl87-rmk-abin.bin`.

## What we don't know yet & current limitations

We want to be upfront about what is still unimplemented, unverified, or unknown:

- **USB NKRO in RMK 0.9:** currently 6KRO over USB; NKRO is missing in upstream RMK 0.9 and will require an upstream change or upgrade.
- **Vial UI for lighting & display:** stock Vial does not have UI controls for custom per-key RGB effects or the 16 × 12 dot-matrix display, so these are controlled via hotkeys, the USB console, or the Bank B Asset Partition.
- **2.4 GHz dongle stays on vendor firmware (`1.05`):** the dongle has no known `BOOT` recovery pad, so flashing custom firmware to it risks an unrecoverable brick. Our keyboard firmware talks directly to the stock `1.05` dongle instead.
- **Display & bottom-row LEDs on the latest builds:** the development keyboard suffered a physical trace/LED break at `LED81`→`LED82`, so the 16 × 12 display and bottom-row LEDs (verified on earlier M3/M4 builds) still need final re-verification on silicon once the board is solder-repaired.
- **Open animation pack:** Bank B is freed and ready (`C87A` v1), and adding a set of original open-source animations is on the [wishlist](docs/wishlist.md).
- **Battery & charging hardware unknowns:**
  - The charger IC is not yet positively identified (`U5` / `LP5314` candidate), so we do not know whether firmware-controlled 80 % charge limiting is possible on this hardware.
  - The battery connector's `N` (NTC) pin wiring has not been traced (vendor firmware does not read it from the SoC).
  - True battery-only deep-sleep current (with the 5 V USB power path disconnected) still needs a series multimeter measurement.
- **Hardware revisions:** everything has been verified on a single CTRL87 unit; other production batches have not yet been tested.

## Hardware & research findings

Everything we learned while reverse-engineering the CTRL87 is documented in [`docs/`](docs/README.md) with explicit separation between **confirmed** facts and **hypotheses**:

- **SoC:** `RDM8312B4` (vendor-branded **NationalChip Sagitta** BLE SoC) with a T-Head XuanTie **RV32IMAFC** core (E906/E907 class, up to 160 MHz) and CLIC interrupt controller.
- **Flash (1 MiB SPI NOR via DWC_ssi):** dual-slot `BINH` bootloader at `0x0000`–`0x2000` loading unsigned CRC-32 `ABIN` images with cached XIP execution at `0x13000000`.
- **USB:** Synopsys DWC2 OTG controller with asymmetric endpoints (IN-only EP 1–6, OUT-only EP 7–12), supporting high speed and full speed.
- **Radio:** CEVA RivieraWaves BLE 5.0 controller (shared 4 KiB Exchange Memory + hardware AES-128/CCM) and NationalChip's proprietary "SmartRF" 2.4 GHz link sharing a single PCB inverted-F antenna (`RF1`). Both stacks live in flash, not mask ROM.
- **Key matrix & LEDs:** 7 × 16 matrix with a hardware `kscan` block; a single 281-LED WS2812-style chain driven by IODMA covering the 5 logo LEDs, 84 per-key LEDs, and the 16 × 12 (192-pixel) dot-matrix display.
- **Battery & tilt:** SoC SAR ADC (internal input 8, 1/4 scale, 1800 mV eFuse-trimmed reference) + charger status GPIOs; single-piston tilt motor driven by a `TC118S` H-bridge (`U6`) with no end-stop sensor.
- **Recovery:** NationalChip Sagitta USB **X-Loader** mask ROM (`a700:0002`), reachable via software reboot, `Esc` held at plug-in, or the internal `JP1` `BOOT`/`RST` header.

## Repository layout

- [`docs/`](docs/README.md) — hardware reverse-engineering notes, safety/recovery guide, flash map, asset partition spec, release manifest, wishlist, and dated analysis log.
- [`firmware/`](firmware/README.md) — Rust firmware (`ctrl87-rmk` active target, plus `ctrl87-m3` and SRAM `ctrl87-probe`).
- [`kernel/`](kernel/README.md) — Linux HID battery driver (`hid-rdmctmzt.c`) for UPower support over the 2.4 GHz dongle.
- [`tools/`](tools/README.md) — build scripts, X-Loader/console utilities, Unicorn emulator harnesses, and Ghidra analysis scripts.
- [`GLOSSARY.md`](GLOSSARY.md) — project terminology and naming conventions.

## License & disclaimer

The firmware in `firmware/` is dual-licensed under **MIT OR Apache-2.0**.

This project is **not affiliated** with Focus Lab, Swagkeys, NationalChip, or the vendor firmware authors. No vendor binaries, web-driver code, or copyrighted vendor assets are redistributed in this repository.
