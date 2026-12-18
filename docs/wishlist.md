# Feature wishlist

Features we want in the open firmware. This is not a commitment. Some items may come for free
from [RMK](https://github.com/rmk-rs/rmk), some need our own code, and some may turn out to be
impossible on this hardware. The list exists so that we look for the right things while we
research the keyboard (see [hardware.md](hardware.md)), and so that we remember them when we
design the firmware.

Each item has an ID so that other documents and commits can refer to it. The notes follow the
usual convention: anything not marked **confirmed** is a hypothesis or an open question.

## A general caveat about wireless

RMK's BLE support depends on a BLE controller that exists as open code or as a vendor blob it can
link against. Today that means nRF52/nRF54, ESP32, Pi Pico W and SF32LB52. The `RDM8312B4` is not on
that list. The vendor firmware uses NimBLE (host) on top of a proprietary controller, plus a
proprietary "SmartRF" 2.4 GHz stack for the dongle (see [hardware.md](hardware.md#soc)). So every
wireless item below (BLE and 2.4 GHz) depends on solving the radio first. A wired-only first
version is likely. Since 2026-11-14 we know more ([hardware.md](hardware.md#radio-static-analysis-2026-11-14)): the BLE
hardware is a CEVA RivieraWaves core, both stacks are code in the flash image (not in ROM), and SmartRF is a BLE-like
link of NationalChip's own.

## Battery and charging

| ID | Feature | Notes |
|---|---|---|
| B1 | Show the battery level when the keyboard is switched on in wireless mode. | Battery voltage sensing found statically (2026-11-15): SoC SAR ADC at `0xB0300000`, internal input 8, 1/4 scale, Vref 1800 mV + eFuse trim; the vendor's mV → % table is known. Recipe in [hardware.md](hardware.md#battery-voltage-adc-fw-113-static-2026-11-15); on the keyboard since M3 0.10. **M3 0.21** shows a battery gauge on the display for 3 s at start-up on battery, on Fn+B and when the cable goes in or out ([firmware/README.md](../firmware/README.md#the-display-by-itself-m3-021-023)). |
| B2 | Show the battery level on a hotkey that is configurable in the configuration tool. | Same sensing as B1. M3 0.21 has it on a fixed Fn+B. Configurable: in RMK, a Vial custom keycode (`customKeycodes` in the keyboard's Vial definition) mapped to RMK's user keycodes, once RMK drives the display (inference, not checked against RMK 0.9). |
| B3 | Report the battery level to the OS, so that software can show it (for example in the system tray). | Over BLE: the standard Battery Service, which RMK implements on its BLE targets. Over USB: the HID "Battery Strength" usage (Generic Device Controls page `0x06`, usage `0x20`). Linux shows it via UPower; Windows support for wired HID batteries is limited (to verify). Over 2.4 GHz: the dongle has to forward it. **2026-11-17 (static):** vendor fw 1.13 already answers the battery query `AA 10`, `AA 30`, `AA 11` on interface 1, and dongle `0x0102` passes it through ([hardware.md](hardware.md#battery-status-to-the-host-vendor-command-aa-30-static-2026-11-17)). No descriptor of the dongle has a battery usage, so Linux needs a HID driver that polls it and registers a `power_supply` (as `hid-kysona` does); upstream in the kernel, that serves every owner without extra software. Our firmware should answer the same command. |
| B4 | Battery care: stop charging at about 80 %. | Depends on the charger. The firmware can only limit charging if the SoC controls the charger (for example a charge-enable pin) or can switch the charge path. The charger IC is not identified yet; `U5` (`LP5314`) is a candidate. A hardware change may be needed. |
| B5 | Keep the battery safe even with a powerful PC/laptop charger (USB-C PD). Can the USB port negotiate a safe charging mode? | No USB-PD controller has been seen on the USB/power daughterboard. A USB-C sink without PD only presents `Rd` pull-downs on CC, and a compliant charger then supplies 5 V only. Charge current is set by the charger IC, not by the power source. So a strong charger should be harmless (hypothesis). To check: the CC resistors on the daughterboard, and the charger IC. |
| B6 | *(proposed)* Low-battery warning, and an indication for "charging" and "fully charged". | Same sensing as B1. Charger pins found (2026-11-15): pin 2 = USB power, pin 25 low = full. M3 0.21's gauge shows a lightning bolt with USB power, an estimated charge while charging and `FULL` when pin 25 says so; **M3 0.23** shows the gauge (red below 20 %) as the charge on battery falls below 20, 10 and 5 %. |
| B7 | *(proposed)* Stop charging when the battery is too hot or too cold. | The battery connectors `PH1`/`PH2` have an `N` pin, probably an NTC. It may be wired to the charger IC rather than the SoC: fw 1.13 measures only the battery voltage with the SoC's ADC (2026-11-15, static), no NTC. |

## Tilt mechanism

| ID | Feature | Notes |
|---|---|---|
| T1 | Protect the tilt mechanism, so that it cannot be damaged by holding the buttons too long. | One motor (left piston, on `M1`; the right piston is passive) driven by `U6` (`TC118S`). **No end stop and no sensor** (the user, 2026-11-17: with fw 1.13 the motor stalls at the end while the button is held), and fw 1.13 has no time limit, so the firmware has to limit the run time. Travel is about 18 s up and 15 s down ([hardware.md](hardware.md#tilt-motor-2026-11-17)). M3 0.32: at most 6 s per press (too short). **M3 0.33/0.34:** a position estimate from the run times limits each run to the estimated end plus 1 s (0.34: the measured travel times built in). |
| T2 | *(proposed)* Hotkeys and preset positions for the tilt (for example flat / mid / max). | No position sensor: M3 0.33's estimate (re-zeroed at each end) is the basis; `tilt up`/`tilt down` on the console already run to the estimated end, and `tilt up|down MS` a given time. |

## Lighting and display

| ID | Feature | Notes |
|---|---|---|
| L1 | Configurable LED display (16×12 dot matrix), including the animations the keyboard shipped with. | The display is pixels 89–280 of the key LED chain (M3 draws on it since 0.20). fw 1.13's pictures and animations (modes 1–5, key labels, status pictures) are located and their formats known ([display-fw113.md](display-fw113.md), 2026-11-18; `tools/c87-display-images.py`). The vendor's graphics are copyrighted, so we cannot commit them: M3 read them from fw 1.13 in bank B at run time. Since M4 0.55, `ctrl87-flasher` extracts them from the user's own Stock Backup into a local Asset Library and writes them as the Bank B **Asset Partition** ([asset-partition.md](asset-partition.md)), which the firmware reads (on the keyboard since 2026-12-11). |
| L2 | Configurable backlight (per-key RGB). | One WS2812-style LED per key on the chain that also drives the display (LEDs 5–88; [hardware.md](hardware.md#led-chain-and-iodma-fw-113-static-2026-11-15)). **M3 0.25/0.26** (on silicon 2026-11-17): a colour per key and for the five lights next to Esc, five levels, colours from the console (`backlight`, including painting keys by pressing them), stored in flash. **M3 0.27** (on silicon 2026-11-17): fw 1.13's 20 key modes and 4 modes for the lights next to Esc on its Fn keys, the painted colours as a custom mode, Caps Lock on the lights next to Esc (L4), dimming after 60 s and dark after 120 s without a key (L5) ([firmware/README.md](../firmware/README.md#the-lighting-m3-025-027)). **M4 `VialRGB` (2026-12-10):** core `vial-gui` `VialRGB` protocol implemented (`firmware/src/vialrgb.rs` + `rmk-0.9.0.patch` `0x07`/`0x08`/`0x09` hook): all 22 key modes (`OFF`, 20 stock effects, `CUST` on ID `3`), full HSV colour, continuous brightness `0..=80`, 5-step speed, `C87L` format-4 flash persistence (v1–v3 backward compatible), and `STAT` rendering without Bank B **Lighting Tables**; the 5 Esc-side logo LEDs stay independent. |
| L6 | *(proposed)* OpenRGB / SignalRGB `VialRGB` Direct Control streaming. | Extend `firmware/src/vialrgb.rs` with `Direct Control` (effect ID `1`, kept reserved), `VIALRGB_GET_NUMBER_LEDS` (`0x43`), `VIALRGB_GET_LED_INFO` (`0x44`), `VIALRGB_DIRECT_FASTSET` (`0x42`), and an LED `(x, y)` coordinate table for host-driven per-key RGB streaming. |
| L3 | Configurable LED at the Esc key. | Find out how it is driven: part of the key LED chain, or a separate pin. |
| L4 | *(proposed)* Lock indicators (Caps Lock and similar) on the display or the Esc LED. | The host sends the LED state over HID; RMK receives it. |
| L5 | *(proposed)* Dim or switch off the lighting and the display on battery, after an idle time. | See P1. |

## Connectivity

| ID | Feature | Notes |
|---|---|---|
| C1 | Hotkeys to pair with the 2.4 GHz dongle. | **Implemented in M4 0.45/0.46 (2026-12-05):** `Fn+4` held 3 s (or `radio pair`) sends SmartRF pair requests on ch 4 pipe 6 (`0xF5D7F4F2` / `0xF4`), persists `C87P` in `0x6FF20..0x70000` (falling back to vendor KV `0xEE000`), and connects immediately. |
| C2 | Hotkeys to switch the wireless connection on and off. | |
| C3 | Switch off wireless mode automatically when USB is connected. | RMK prefers USB when it is connected (to verify against the RMK docs). Decide what should happen when USB is unplugged again (see C4). |
| C4 | *(proposed)* Explicit mode switching between USB, 2.4 GHz and Bluetooth, and a defined behaviour when USB is unplugged. | |
| C5 | *(proposed)* Several Bluetooth hosts (for example 3 slots), with hotkeys to switch between them and to clear pairings. | RMK provides this on its supported BLE chips. |
| C6 | *(proposed)* 8 kHz polling and NKRO in wired mode. | 8 kHz needs USB high speed. Whether the DWC2 core runs at high speed, and with which PHY, is still unknown (see [hardware.md](hardware.md#usb-controller-synopsys-dwc2-confirmed)). |

## Power management

| ID | Feature | Notes |
|---|---|---|
| P1 | *(proposed)* Configurable sleep timeout, and reliable wake on any key press. | The vendor firmware had a wake bug (see [analysis-log.md](analysis-log.md)). |

## Keymap and configuration

| ID | Feature | Notes |
|---|---|---|
| K1 | *(proposed)* Keymap, layers, macros, tap-hold and combos, configurable at run time. | RMK provides this, with Vial (or RMK's own Rynk protocol) as the configuration tool. Vial runs on Linux, Windows and macOS. Display, lighting, tilt and battery settings (B2, L1–L3, T2) need extensions beyond stock Vial. |
| K2 | *(proposed)* Windows/macOS layout modes and a "game mode" that disables the Windows key. | Layers in RMK. |
| K3 | *(proposed)* Settings survive power cycles and battery drain. | RMK has flash storage. We need a flash region and a working flash driver (see [flash-map.md](flash-map.md)). |

## Updates and recovery

| ID | Feature | Notes |
|---|---|---|
| U1 | *(proposed)* Update the firmware without opening the case, with a key combo to enter update mode. | See [safety.md](safety.md) and [update-protocol.md](update-protocol.md). |
| U2 | *(proposed)* A documented way back to the vendor firmware. | A hard requirement before any flashing, see [safety.md](safety.md). |
| U3 | *(proposed)* A key combo for a factory reset of the settings. | |

## Footprint, assets, and pre-public polish

Once hardware repair and daily-use battle-testing are complete:

| ID | Feature | Notes |
|---|---|---|
| F1 | *(proposed)* Reclaim bank A code space with `panic_immediate_abort` and a compact release build. | `objcopy -O binary` already strips ELF DWARF/symbol sections from the flashed `.bin` (`strip = "symbols"` saves 0 B in flash and would break `check-xip.py`), whereas `-Z build-std-features=panic_immediate_abort` removes panic formatting strings and `core::fmt` panic paths (typically 10–30 KiB saved in bank A `0x2000`–`0x6E000`). Combine with `F2` after battle-testing to produce a compact production binary with extra headroom for future features or assets. |
| F2 | Toggleable diagnostic console output and bring-up commands. | **Implemented in M4 0.58.0:** Cargo features `diag-crash`, `diag-logs`, `diag-console`, and `diag-all` (default) in `firmware/Cargo.toml` (`CTRL87_DIAG_FEATURES=none` reclaims ~3.1 KiB in bank A; active flags are reported by `info` as `diag: ...`). See [tools/README.md](../tools/README.md#firmware-build-and-test-tips). |
| F3 | *(in progress)* Add open/custom animations to the Bank B **Asset Partition**. | Bank B (`0x78000`–`0xED000`, 468 KiB) is now freed as the v1 `C87A` **Asset Partition** ([asset-partition.md](asset-partition.md), [ADR 0001](adr/0001-bank-b-asset-partition.md)). Populate it with original/open 16 × 12 animations (in addition to any vendor assets extracted on the user's own keyboard) once the display hardware is verified. |
| F4 | *(repaired 2026-12-13; backlight check remaining)* Hardware repair & verification of display and bottom-row backlights. | `LED81` `DOUT` → `LED82` `DIN` jumper-wire repair completed on 2026-12-13 and 16 × 12 dot-matrix display verified working; remaining: visual check of bottom-row per-key backlights and `VialRGB` live in `vial-gui`. |
