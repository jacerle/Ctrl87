# Firmware release and flashing

## Tagging a point or minor release

1. Bump `const VERSION: &str` in `firmware/src/bin/rmk/main.rs`.
2. Add a human-readable, end-user-focused section for `## vX.Y.Z (YYYY-MM-DD)` at the top of `CHANGELOG.md`:
   - Write for keyboard users in plain English. Describe visible features, behavior changes, and bug fixes rather than internal refactors or register addresses (unless relevant to custom builders).
   - Group bullets under `### Added`, `### Changed`, and `### Fixed` (or `### Highlights` for major milestones), omitting empty groups.
   - Verify extraction locally: `python3 tools/release-manifest.py verify-tag --tag vX.Y.Z --require-changelog`.
3. Verify both the full-feature release build (fits Bank A XIP without `diag-logs`) and the emulator smoke test (with `diag-logs`, `spectrum` disabled):
   ```bash
   CTRL87_DIAG_FEATURES=none CTRL87_EMU_GROUPS=none tools/build-firmware.sh rmk
   CTRL87_DISABLE_FEATURES=spectrum CTRL87_EMU_GROUPS=smoke tools/build-firmware.sh rmk
   ```
4. For behavioral or protocol changes, add a dated entry to `docs/analysis-log.md` (optional for trivial fixes).
5. Commit the release changes (including `CHANGELOG.md`) and create an annotated tag matching `VERSION`:
   ```bash
   git tag -a vX.Y.Z -m "Release vX.Y.Z: <short summary>"
   git push origin main vX.Y.Z
   ```
   Pushing `v*` triggers `.github/workflows/release.yml`, which verifies the tag against `VERSION` and `CHANGELOG.md`, runs tests and emulators, builds `dist/manifest.json` + `SHA256SUMS`, and publishes the GitHub Release with the `CHANGELOG.md` notes embedded.
6. Confirm the GitHub Actions `Release` run succeeds and the release notes and assets are published (`gh run list --limit 3` and `gh release view vX.Y.Z`).

## Flashing the keyboard (Bank A)

Hard safety rules (`docs/safety.md`): require explicit user approval for the flash and confirmation that the USB-C cable is secure before sending `loader` or writing flash.

```bash
tools/c87-console.py loader && sleep 2 && tools/xloader.py write 0x2000 work/fwbuild/ctrl87-rmk-abin.bin --yes --reboot
sleep 2 && tools/c87-console.py info
```

Confirm the boot banner reports the expected `VERSION`, `bank B valid`, `keymap crc`, and a clean initial 2.4 GHz connect/disconnect.
