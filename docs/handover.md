# Handover: where we are and the next steps

Last updated 2026-12-20 15:10 (branch `main`; keyboard running **`1.0.3`** in bank A, SHA-256
`6c4ab53f…e3cd5261`, with `0.58.0` radio gating (`synth_settle_us=300`, `EVENT_TRIES=48/60`), post-settle `last_tx`,
safe AFH map-switch abort, and failure-rate-only `8 s` idle-gated AFH; Bank B holds the `C87A` Asset Partition; dongle
`1.05`).

Dated findings are in [analysis-log.md](analysis-log.md), hardware facts in [hardware.md](hardware.md), safety rules
and recovery paths in [safety.md](safety.md), firmware details in [firmware/README.md](../firmware/README.md). Earlier
handover history is in git (`git show b0ece88:docs/handover.md`).

## Current state

- **Keyboard (Bank A):** **`1.0.3`** (`work/fwbuild/rmk-1.0.3/ctrl87-rmk-abin.bin`, `CRC-32 0x9FB9AE63`, SHA-256
  `6c4ab53f…e3cd5261`), `stack 15980/58684 free`, `power: auto slow=idle deep=0s`, `keymap crc 3f4313df` (`0` storage
  errors).
- **Bank B:** `C87A` Asset Partition (`36314 B`, `5` display slots) — **no vendor 1.13 fallback in flash**. Read
  [safety.md](safety.md#flash-contents-since-2026-12-11-no-vendor-firmware-on-the-keyboard) before any Bank A write.
- **Full 1 MiB backups:** `~/Documents/ctrl87-backup/ctrl87-flash-20261213-rmk056-assets.bin` (`70b9b6dd…75ec`);
  factory dump `work/xloader/flash-1.bin` (`a569e3d7…`, also in `~/Documents/ctrl87-backup/`).
- **Dongle:** vendor fw `1.05` (`36b0:2002`), paired (`host ed31ac4a`, `prefix 5d`). Modes: `Fn+5` USB, `Fn+4` 2.4 GHz
  (hold 3 s to pair), `Fn+1`/`Fn+2`/`Fn+3` BLE `BT1`–`BT3` (hold 3 s to pair).

## Next steps

- Daily use on `1.0.3` over 2.4 GHz; confirm `0.58.0` radio gating + post-settle `last_tx` + safe AFH map-switch abort
  eliminates the `800 ms` stalls and link losses. Tag/release `v1.0.3` once confirmed on silicon.
- Optional future work: test USB 1.1 full-speed fallback (needs a USB 1.1 hub), battery charging telemetry, and
  `VialRGB` live testing in `vial-gui`.

## If the keyboard stops

It restarts after 5.6 s (watchdog) or a power cycle. Check `tools/c87-console.py crash` immediately and resolve PCs
against `work/fwbuild/rmk-<version>/ctrl87-rmk.nm`. A red top-left display pixel marks an automatic restart (dismiss:
hold `Fn+Backspace` 2 s or `crash clear`).

## Ways back and quick start

- **ROM loader:** `tools/c87-console.py loader`, or unplug, hold `Esc`, and plug in. (Vendor 1.13 wired mode:
  `sudo tools/vendor-loader.py`.)
- **Write Bank A:** `tools/xloader.py write 0x2000 work/fwbuild/rmk-<version>/ctrl87-rmk-abin.bin --yes --reboot`
- **Restore full factory flash:** `tools/xloader.py restore work/xloader/flash-1.bin --range 0x2000:0x100000 --yes --reboot`
- **Build & test:** `CTRL87_EMU_GROUPS=smoke tools/build-firmware.sh rmk` (fast, ~25 s); `CTRL87_EMU_GROUPS=radio,display`
  for targeted local checks; full `tools/build-firmware.sh rmk` before committing/releasing.
- **Unbricking via `JP1` (no firmware running):** clip on `JP1` (`GND` pin 2, `RST` pin 3, `BOOT` pin 4), tie `BOOT` to
  `GND`, tap `RST` to `GND` ~0.3 s → `a700:0002 X-Loader`. Treat the open board as live (8000 mAh Li-ion).
