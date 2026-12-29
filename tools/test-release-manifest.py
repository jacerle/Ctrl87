#!/usr/bin/env python3
"""Regression tests for tools/release-manifest.py (tag verification and Release Manifest generation)."""
import hashlib
import json
import pathlib
import struct
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "tools" / "release-manifest.py"
sys.path.insert(0, str(ROOT / "tools"))

import abin  # noqa: E402

SAMPLE_COMMIT = "0123456789abcdef0123456789abcdef01234567"


def make_open_abin(size=0x200, entry=0x10002040, copy_end=None):
    buf = bytearray(size)
    struct.pack_into("<I", buf, 0x00, abin.TH_ICACHE_IALL)
    struct.pack_into("<I", buf, 0x12, 0x30047073)
    img = abin.wrap(bytes(buf), entry=0x10002040, load=0x10002000, boot_ver=2, pad=0x1000, copy_end=copy_end)
    if entry != 0x10002040:
        patched = bytearray(img)
        struct.pack_into("<I", patched, 0x14, entry)
        img = bytes(abin.seal(patched))
    return img


def run_cli(*args):
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        capture_output=True,
        text=True,
        check=False,
    )


def main():
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        main_rs = tmp / "main.rs"
        assets_rs = tmp / "assets.rs"
        main_rs.write_text('const VERSION: &str = "M4 0.55.0 (RMK 0.9 + BLE)";\n')
        assets_rs.write_text("pub const FORMAT_VERSION: u16 = 1;\n")

        # 1. verify-tag accepts exact release tag and prerelease tag.
        res = run_cli("verify-tag", "--tag", "v0.55.0", "--main-rs", str(main_rs))
        assert res.returncode == 0, res.stderr
        assert "prerelease=false" in res.stdout, res.stdout
        assert "firmware_version=M4 0.55.0 (RMK 0.9 + BLE)" in res.stdout, res.stdout

        res = run_cli("verify-tag", "--tag", "v0.55.0-rc.1", "--main-rs", str(main_rs))
        assert res.returncode == 0, res.stderr
        assert "prerelease=true" in res.stdout, res.stdout

        # 2. verify-tag rejects version mismatch, bad format, and prefix trap.
        for bad_tag in ["v0.56.0", "0.55.0", "v0.55", "v0.55.0.1", "release-1"]:
            res = run_cli("verify-tag", "--tag", bad_tag, "--main-rs", str(main_rs))
            assert res.returncode != 0, f"expected failure for tag {bad_tag!r}"

        prefix_rs = tmp / "prefix_main.rs"
        prefix_rs.write_text('const VERSION: &str = "M4 0.55.01 (RMK 0.9 + BLE)";\n')
        res = run_cli("verify-tag", "--tag", "v0.55.0", "--main-rs", str(prefix_rs))
        assert res.returncode != 0, "prefix trap M4 0.55.01 must not match v0.55.0"

        # 2b. bare semver VERSION (1.0.0+) works and still rejects prefix traps.
        bare_rs = tmp / "bare_main.rs"
        bare_rs.write_text('const VERSION: &str = "1.0.0";\n')
        res = run_cli("verify-tag", "--tag", "v1.0.0", "--main-rs", str(bare_rs))
        assert res.returncode == 0, res.stderr
        assert "firmware_version=1.0.0" in res.stdout, res.stdout
        assert "prerelease=false" in res.stdout, res.stdout

        bare_prefix_rs = tmp / "bare_prefix_main.rs"
        bare_prefix_rs.write_text('const VERSION: &str = "1.0.01";\n')
        res = run_cli("verify-tag", "--tag", "v1.0.0", "--main-rs", str(bare_prefix_rs))
        assert res.returncode != 0, "prefix trap 1.0.01 must not match v1.0.0"

        # 3. build produces artifact, manifest.json, and SHA256SUMS.
        good_img = make_open_abin()
        bin_path = tmp / "ctrl87-rmk-abin.bin"
        bin_path.write_bytes(good_img)
        out_dir = tmp / "dist"

        res = run_cli(
            "build",
            "--tag", "v0.55.0",
            "--commit", SAMPLE_COMMIT,
            "--bin", str(bin_path),
            "--out-dir", str(out_dir),
            "--main-rs", str(main_rs),
            "--assets-rs", str(assets_rs),
        )
        assert res.returncode == 0, res.stderr

        out_bin = out_dir / "ctrl87-rmk-v0.55.0-abin.bin"
        manifest_path = out_dir / "manifest.json"
        sums_path = out_dir / "SHA256SUMS"
        assert out_bin.read_bytes() == good_img

        manifest = json.loads(manifest_path.read_text())
        expected_sha = hashlib.sha256(good_img).hexdigest()
        assert manifest == {
            "schema_version": 1,
            "tag": "v0.55.0",
            "commit": SAMPLE_COMMIT,
            "firmware_version": "M4 0.55.0 (RMK 0.9 + BLE)",
            "asset_partition_format_version": 1,
            "bank_a_max_bytes": 0x6C000,
            "artifact": {
                "filename": "ctrl87-rmk-v0.55.0-abin.bin",
                "size": len(good_img),
                "sha256": expected_sha,
            },
        }, manifest

        manifest_sha = hashlib.sha256(manifest_path.read_bytes()).hexdigest()
        expected_sums = (
            f"{expected_sha}  ctrl87-rmk-v0.55.0-abin.bin\n"
            f"{manifest_sha}  manifest.json\n"
        )
        assert sums_path.read_text() == expected_sums, sums_path.read_text()

        # 4. build rejects bad ABIN entry point, corrupt CRC, oversized image, and invalid commit SHA.
        bad_entry_path = tmp / "bad-entry.bin"
        bad_entry_path.write_bytes(make_open_abin(entry=0x10002052))
        res = run_cli(
            "build", "--tag", "v0.55.0", "--commit", SAMPLE_COMMIT,
            "--bin", str(bad_entry_path), "--out-dir", str(tmp / "d1"),
            "--main-rs", str(main_rs), "--assets-rs", str(assets_rs),
        )
        assert res.returncode != 0, "must reject bad ABIN entry point"

        corrupt_path = tmp / "corrupt.bin"
        corrupt = bytearray(good_img)
        corrupt[0x50] ^= 0xFF
        corrupt_path.write_bytes(corrupt)
        res = run_cli(
            "build", "--tag", "v0.55.0", "--commit", SAMPLE_COMMIT,
            "--bin", str(corrupt_path), "--out-dir", str(tmp / "d2"),
            "--main-rs", str(main_rs), "--assets-rs", str(assets_rs),
        )
        assert res.returncode != 0, "must reject corrupt ABIN payload CRC"

        oversized_path = tmp / "oversized.bin"
        oversized_path.write_bytes(make_open_abin(size=0x6C000, copy_end=0x10002240))  # +64B header > 0x6C000
        res = run_cli(
            "build", "--tag", "v0.55.0", "--commit", SAMPLE_COMMIT,
            "--bin", str(oversized_path), "--out-dir", str(tmp / "d3"),
            "--main-rs", str(main_rs), "--assets-rs", str(assets_rs),
        )
        assert res.returncode != 0, "must reject image exceeding Bank A limit"

        res = run_cli(
            "build", "--tag", "v0.55.0", "--commit", "not-a-sha",
            "--bin", str(bin_path), "--out-dir", str(tmp / "d4"),
            "--main-rs", str(main_rs), "--assets-rs", str(assets_rs),
        )
        assert res.returncode != 0, "must reject invalid commit SHA"

        # 5. Also verify against the real repo files without hardcoding a specific version.
        import importlib.util
        spec = importlib.util.spec_from_file_location("release_manifest", SCRIPT)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        _, repo_semver = mod.parse_firmware_version(mod.DEFAULT_MAIN_RS)
        res = run_cli("verify-tag", "--tag", f"v{repo_semver}", "--require-changelog")
        assert res.returncode == 0, res.stderr
        res = run_cli("verify-tag", "--tag", "v999.0.0")
        assert res.returncode != 0, "mismatched tag against real main.rs must fail"

        # 5b. Changelog release-notes extraction and validation.
        changelog = tmp / "CHANGELOG.md"
        changelog.write_text(
            "# Changelog\n\n"
            "## v0.55.0 (2026-12-09)\n\n"
            "### Added\n\n"
            "- First release.\n\n"
            "## v0.54.0 (2026-12-01)\n\n",
            encoding="utf-8",
        )
        res = run_cli(
            "verify-tag", "--tag", "v0.55.0",
            "--main-rs", str(main_rs),
            "--changelog", str(changelog),
            "--require-changelog",
        )
        assert res.returncode == 0, res.stderr
        res = run_cli("release-notes", "--tag", "v0.55.0", "--changelog", str(changelog))
        assert res.returncode == 0, res.stderr
        assert res.stdout.strip() == "### Added\n\n- First release.", repr(res.stdout)

        empty_rs = tmp / "empty_main.rs"
        empty_rs.write_text('const VERSION: &str = "0.54.0";\n')
        res = run_cli(
            "verify-tag", "--tag", "v0.54.0",
            "--main-rs", str(empty_rs),
            "--changelog", str(changelog),
            "--require-changelog",
        )
        assert res.returncode != 0, "empty CHANGELOG section must fail"

        missing_rs = tmp / "missing_main.rs"
        missing_rs.write_text('const VERSION: &str = "0.53.0";\n')
        res = run_cli(
            "verify-tag", "--tag", "v0.53.0",
            "--main-rs", str(missing_rs),
            "--changelog", str(changelog),
            "--require-changelog",
        )
        assert res.returncode != 0, "missing CHANGELOG section must fail"

        # 6. Guard CI and Release workflows against local-only emulator groups and Bank A XIP diag-logs drift.
        import re
        local_only = {"radio", "kscan", "flash-clock", "fullspeed", "led", "display", "bankb"}
        for wf_name in ("ci.yml", "release.yml"):
            wf_text = (ROOT / ".github" / "workflows" / wf_name).read_text()
            for m in re.finditer(r"^\s*groups:\s*([A-Za-z0-9_,-]+)\s*$", wf_text, re.MULTILINE):
                groups = {g.strip() for g in m.group(1).split(",") if g.strip()}
                bad = groups & local_only
                assert not bad, f"{wf_name} schedules local-only emu group(s) requiring flash-1.bin: {sorted(bad)}"
        release_wf = (ROOT / ".github" / "workflows" / "release.yml").read_text()
        assert 'CTRL87_DIAG_FEATURES: "none"' in release_wf, (
            "release.yml must build the published firmware with CTRL87_DIAG_FEATURES: \"none\" to fit Bank A XIP"
        )
        assert "release-firmware-bin" in release_wf and "release-emu-inputs" in release_wf, (
            "release.yml must separate emulator inputs (diag-logs) from the published full-feature firmware binary"
        )
        assert "--require-changelog" in release_wf and "release-notes" in release_wf, (
            "release.yml must require and embed CHANGELOG.md release notes"
        )

    print("test-release-manifest: OK")


if __name__ == "__main__":
    main()
