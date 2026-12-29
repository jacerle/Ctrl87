#!/usr/bin/env python3
"""Verify release tags against firmware VERSION and build the v1 Release Manifest + SHA256SUMS."""
import argparse
import hashlib
import json
import pathlib
import re
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import abin  # noqa: E402

DEFAULT_MAIN_RS = ROOT / "firmware" / "src" / "bin" / "rmk" / "main.rs"
DEFAULT_ASSETS_RS = ROOT / "firmware" / "src" / "assets.rs"
DEFAULT_CHANGELOG = ROOT / "CHANGELOG.md"

# Bank A usable span: 0x02000..0x6E000 (docs/flash-map.md, firmware/link.x).
BANK_A_MAX_BYTES = 0x6C000
SCHEMA_VERSION = 1

TAG_RE = re.compile(r"^v(\d+\.\d+\.\d+)(?:-([0-9A-Za-z.-]+))?$")
VERSION_RE = re.compile(r'const\s+VERSION\s*:\s*&str\s*=\s*"([^"]+)"\s*;')
SEMVER_IN_VERSION_RE = re.compile(r"^(?:M4\s+)?(\d+\.\d+\.\d+)(?:\s|$)")
ASSETS_FMT_RE = re.compile(r"pub\s+const\s+FORMAT_VERSION\s*:\s*u16\s*=\s*(\d+)\s*;")
SHA_RE = re.compile(r"^[0-9a-f]{40}$")


def parse_firmware_version(main_rs: pathlib.Path) -> tuple[str, str]:
    text = main_rs.read_text(encoding="utf-8")
    m = VERSION_RE.search(text)
    if not m:
        raise ValueError(f"could not find `const VERSION: &str = ...;` in {main_rs}")
    full = m.group(1)
    sm = SEMVER_IN_VERSION_RE.search(full)
    if not sm:
        raise ValueError(f"VERSION {full!r} in {main_rs} does not start with `<major.minor.patch>` or `M4 <major.minor.patch>`")
    return full, sm.group(1)


def parse_asset_partition_format_version(assets_rs: pathlib.Path) -> int:
    text = assets_rs.read_text(encoding="utf-8")
    m = ASSETS_FMT_RE.search(text)
    if not m:
        raise ValueError(f"could not find `pub const FORMAT_VERSION: u16 = ...;` in {assets_rs}")
    return int(m.group(1))


def verify_tag(tag: str, main_rs: pathlib.Path) -> tuple[str, bool]:
    tm = TAG_RE.match(tag)
    if not tm:
        raise ValueError(f"tag {tag!r} must match v<major>.<minor>.<patch>[-<prerelease>]")
    tag_semver, prerelease = tm.group(1), tm.group(2)
    full_version, fw_semver = parse_firmware_version(main_rs)
    if tag_semver != fw_semver:
        raise ValueError(
            f"tag {tag!r} (semver {tag_semver}) does not match firmware VERSION {full_version!r} "
            f"(semver {fw_semver}) in {main_rs}"
        )
    return full_version, prerelease is not None


def extract_changelog_section(tag: str, changelog_path: pathlib.Path) -> str:
    if not changelog_path.is_file():
        raise ValueError(f"changelog file not found: {changelog_path}")
    text = changelog_path.read_text(encoding="utf-8")
    heading_re = re.compile(
        rf"^##\s+\[?{re.escape(tag)}\]?(?:\s|\(|$)",
        re.MULTILINE,
    )
    m = heading_re.search(text)
    if not m:
        raise ValueError(
            f"no `## {tag}` release notes section found in {changelog_path}; "
            f"add end-user release notes before tagging"
        )
    line_end = text.find("\n", m.end())
    body_start = len(text) if line_end == -1 else line_end + 1
    next_h2 = re.search(r"^##\s+", text[body_start:], re.MULTILINE)
    body = text[body_start : body_start + next_h2.start()] if next_h2 else text[body_start:]
    body = body.strip()
    if not body:
        raise ValueError(f"`## {tag}` section in {changelog_path} is empty")
    return body


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def cmd_verify_tag(args: argparse.Namespace) -> int:
    full_version, is_prerelease = verify_tag(args.tag, pathlib.Path(args.main_rs))
    if args.require_changelog:
        extract_changelog_section(args.tag, pathlib.Path(args.changelog))
    print(f"tag={args.tag}")
    print(f"firmware_version={full_version}")
    print(f"prerelease={'true' if is_prerelease else 'false'}")
    return 0


def cmd_release_notes(args: argparse.Namespace) -> int:
    notes = extract_changelog_section(args.tag, pathlib.Path(args.changelog))
    if args.output:
        pathlib.Path(args.output).write_text(notes + "\n", encoding="utf-8")
    else:
        print(notes)
    return 0


def cmd_build(args: argparse.Namespace) -> int:
    main_rs = pathlib.Path(args.main_rs)
    assets_rs = pathlib.Path(args.assets_rs)
    src_bin = pathlib.Path(args.bin)
    out_dir = pathlib.Path(args.out_dir)

    full_version, _ = verify_tag(args.tag, main_rs)
    if not SHA_RE.match(args.commit):
        raise ValueError(f"commit {args.commit!r} must be a 40-character lowercase hex SHA")

    img = src_bin.read_bytes()
    if len(img) > BANK_A_MAX_BYTES:
        raise ValueError(
            f"{src_bin} is {len(img)} bytes, exceeding Bank A ceiling of {BANK_A_MAX_BYTES} bytes (0x{BANK_A_MAX_BYTES:X})"
        )
    abin_err = abin.check_abin(img)
    if abin_err:
        raise ValueError(f"{src_bin} failed ABIN validation: {abin_err}")
    entry_err = abin.check_entry(img)
    if entry_err:
        raise ValueError(f"{src_bin} failed ABIN entry-point validation: {entry_err}")

    asset_fmt_ver = parse_asset_partition_format_version(assets_rs)

    out_dir.mkdir(parents=True, exist_ok=True)
    artifact_name = f"ctrl87-rmk-{args.tag}-abin.bin"
    dst_bin = out_dir / artifact_name
    shutil.copyfile(src_bin, dst_bin)

    bin_sha = sha256_bytes(img)
    manifest = {
        "schema_version": SCHEMA_VERSION,
        "tag": args.tag,
        "commit": args.commit,
        "firmware_version": full_version,
        "asset_partition_format_version": asset_fmt_ver,
        "bank_a_max_bytes": BANK_A_MAX_BYTES,
        "artifact": {
            "filename": artifact_name,
            "size": len(img),
            "sha256": bin_sha,
        },
    }
    manifest_bytes = (json.dumps(manifest, indent=2) + "\n").encode("utf-8")
    manifest_path = out_dir / "manifest.json"
    manifest_path.write_bytes(manifest_bytes)

    manifest_sha = sha256_bytes(manifest_bytes)
    sums_text = f"{bin_sha}  {artifact_name}\n{manifest_sha}  manifest.json\n"
    (out_dir / "SHA256SUMS").write_text(sums_text, encoding="utf-8")

    print(f"wrote {dst_bin} ({len(img)} bytes, sha256 {bin_sha})")
    print(f"wrote {manifest_path}")
    print(f"wrote {out_dir / 'SHA256SUMS'}")
    return 0


def cmd_check_unreleased(args: argparse.Namespace) -> int:
    full_version, fw_semver = parse_firmware_version(pathlib.Path(args.main_rs))
    want_tag = f"v{fw_semver}"
    res = subprocess.run(
        ["git", "tag", "-l", want_tag],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode == 0 and want_tag not in res.stdout.splitlines():
        print(
            f"> **Release reminder:** `{full_version}` has no `{want_tag}` tag yet. "
            f"When tested on hardware, publish with `git tag {want_tag} && git push origin {want_tag}`."
        )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_verify = sub.add_parser("verify-tag", help="Check that a git tag matches firmware VERSION")
    p_verify.add_argument("--tag", required=True)
    p_verify.add_argument("--main-rs", default=str(DEFAULT_MAIN_RS))
    p_verify.add_argument("--changelog", default=str(DEFAULT_CHANGELOG))
    p_verify.add_argument("--require-changelog", action="store_true")
    p_verify.set_defaults(func=cmd_verify_tag)

    p_notes = sub.add_parser("release-notes", help="Extract the CHANGELOG.md section for a release tag")
    p_notes.add_argument("--tag", required=True)
    p_notes.add_argument("--changelog", default=str(DEFAULT_CHANGELOG))
    p_notes.add_argument("--output", default="")
    p_notes.set_defaults(func=cmd_release_notes)

    p_build = sub.add_parser("build", help="Package firmware image, manifest.json, and SHA256SUMS")
    p_build.add_argument("--tag", required=True)
    p_build.add_argument("--commit", required=True)
    p_build.add_argument("--bin", required=True)
    p_build.add_argument("--out-dir", required=True)
    p_build.add_argument("--main-rs", default=str(DEFAULT_MAIN_RS))
    p_build.add_argument("--assets-rs", default=str(DEFAULT_ASSETS_RS))
    p_build.set_defaults(func=cmd_build)

    p_check = sub.add_parser("check-unreleased", help="Print a reminder if current VERSION has no git tag")
    p_check.add_argument("--main-rs", default=str(DEFAULT_MAIN_RS))
    p_check.set_defaults(func=cmd_check_unreleased)

    args = parser.parse_args()
    try:
        return args.func(args)
    except ValueError as err:
        print(f"error: {err}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
