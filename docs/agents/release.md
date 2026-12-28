# Firmware release and flashing

## Tagging a point or minor release

1. Bump `const VERSION: &str` in `firmware/src/bin/rmk/main.rs`.
2. Verify both the full-feature release build (fits Bank A XIP without `diag-logs`) and the emulator smoke test (with `diag-logs`, `spectrum` disabled):
   ```bash
   CTRL87_DIAG_FEATURES=none CTRL87_EMU_GROUPS=none tools/build-firmware.sh rmk
   CTRL87_DISABLE_FEATURES=spectrum CTRL87_EMU_GROUPS=smoke tools/build-firmware.sh rmk
   ```
3. For behavioral or protocol changes, add a dated entry to `docs/analysis-log.md` (optional for trivial fixes).
4. Commit the release changes and create an annotated tag matching `VERSION`:
   ```bash
   git tag -a vX.Y.Z -m "Release vX.Y.Z: <short summary>"
   git push origin main vX.Y.Z
   ```
   Pushing `v*` triggers `.github/workflows/release.yml`, which verifies the tag against `VERSION`, runs tests and emulators, builds `dist/manifest.json` + `SHA256SUMS`, and publishes the GitHub Release.
5. Confirm the GitHub Actions `Release` run succeeds and the release assets are published (`gh run list --limit 3` and `gh release view vX.Y.Z`).

## Flashing the keyboard (Bank A)

Hard safety rules (`docs/safety.md`): require explicit user approval for the flash and confirmation that the USB-C cable is secure before sending `loader` or writing flash.

```bash
tools/c87-console.py loader && sleep 2 && tools/xloader.py write 0x2000 work/fwbuild/ctrl87-rmk-abin.bin --yes --reboot
sleep 2 && tools/c87-console.py info
```

Confirm the boot banner reports the expected `VERSION`, `bank B valid`, `keymap crc`, and a clean initial 2.4 GHz connect/disconnect.
