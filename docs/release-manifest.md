# Release Manifest (v1)

Machine-readable contract for GitHub Releases published by `.github/workflows/release.yml`, consumed by `ctrl87-companion` and manual downloaders.

## Published assets

Each GitHub Release triggered by a `v<major>.<minor>.<patch>[-<prerelease>]` tag publishes three assets:

| Asset | Purpose |
| --- | --- |
| `ctrl87-rmk-<tag>-abin.bin` | Wrapped M4 (RMK) Bank A `ABIN` image, validated in CI by `check-xip.py`, `abin.py wrap`, `test-abin-entry.py`, and the non-vendor-dump Unicorn emulator tests (boot, RMK storage, SAR ADC battery, crash/watchdog). |
| `manifest.json` | **Release Manifest** (schema v1) describing the image and its **Asset Partition** compatibility. |
| `SHA256SUMS` | Standard `sha256sum` file covering `ctrl87-rmk-<tag>-abin.bin` and `manifest.json`. |

GitHub Artifact Attestation (`actions/attest-build-provenance`) is also attached to `ctrl87-rmk-<tag>-abin.bin` when the repository is public.

## `manifest.json` schema (v1)

```json
{
  "schema_version": 1,
  "tag": "v0.55.0",
  "commit": "0123456789abcdef0123456789abcdef01234567",
  "firmware_version": "M4 0.55.0 (RMK 0.9 + BLE)",
  "asset_partition_format_version": 1,
  "bank_a_max_bytes": 442368,
  "artifact": {
    "filename": "ctrl87-rmk-v0.55.0-abin.bin",
    "size": 123456,
    "sha256": "<64-char lowercase hex>"
  }
}
```

### Fields

- `schema_version` (`integer`): Always `1` for this contract. Consumers must reject unknown major schema versions.
- `tag` (`string`): Exact Git tag (`v<major>.<minor>.<patch>[-<prerelease>]`).
- `commit` (`string`): Full 40-character lowercase Git commit SHA built by CI.
- `firmware_version` (`string`): Embedded `VERSION` string from `firmware/src/bin/rmk/main.rs`. CI verifies that `<major>.<minor>.<patch>` in `tag` matches `M4 <major>.<minor>.<patch>` in `VERSION`.
- `asset_partition_format_version` (`integer`): Value of `FORMAT_VERSION` in `firmware/src/assets.rs` (see [asset-partition.md](asset-partition.md)). `ctrl87-companion` uses this to verify **Asset Partition** compatibility before flashing.
- `bank_a_max_bytes` (`integer`): Bank A usable ceiling (`442368` = `0x6C000`, flash `0x02000`–`0x6E000`).
- `artifact.filename` (`string`): Exact asset filename on the GitHub Release (`ctrl87-rmk-<tag>-abin.bin`).
- `artifact.size` (`integer`): Byte length of the ABIN image (`<= bank_a_max_bytes`).
- `artifact.sha256` (`string`): Lowercase SHA-256 hex digest of the ABIN image.

## Cutting a release

1. Update `const VERSION` in `firmware/src/bin/rmk/main.rs` to the target semver (e.g. `M4 0.55.0 (RMK 0.9 + BLE)`) and verify on hardware.
2. Optional dry-run: trigger **Release** via `workflow_dispatch` with the target tag to build, test, and inspect the generated workflow artifacts without creating a GitHub Release.
3. Tag and push:
   ```bash
   git tag v0.55.0
   git push origin v0.55.0
   ```
   Tags containing `-` (e.g. `v0.55.0-rc1`) are published as GitHub prereleases and match `M4 0.55.0` in `main.rs`.
