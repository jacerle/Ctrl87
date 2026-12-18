#!/usr/bin/env bash
# Regenerate firmware/patches/rmk-0.9.0.patch from work/rmk-0.9.0 against the published crate and verify it applies cleanly.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
name="rmk-0.9.0"
work_dir="$root/work/$name"
patch="$root/firmware/patches/$name.patch"

[[ -d "$work_dir" ]] || { echo "missing $work_dir (run tools/build-firmware.sh first)" >&2; exit 1; }

crate="$(find "$root/work/cargo/cache" -maxdepth 2 -name "$name.crate" 2>/dev/null | head -1 || true)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

if [[ -z "$crate" ]]; then
  crate="$tmp/$name.crate"
  curl -sSfL -o "$crate" "https://static.crates.io/crates/${name%-*}/$name.crate"
fi

tar -xzf "$crate" -C "$tmp"
cp -a "$work_dir" "$tmp/$name-new"
rm -f "$tmp/$name-new/.ctrl87-patch"

(cd "$tmp" && git diff --no-index -- "$name" "$name-new" || true) \
  | sed -e "s|^diff --git a/$name/ b/$name-new/|diff --git a/ b/|" \
        -e "s|^diff --git a/$name/|diff --git a/|" \
        -e "s| b/$name-new/| b/|" \
        -e "s|^--- a/$name/|--- a/|" \
        -e "s|^+++ b/$name-new/|+++ b/|" \
  > "$patch"

(cd "$tmp/$name" && git apply --check "$patch")
sha256sum "$patch" | cut -d' ' -f1 > "$work_dir/.ctrl87-patch"
echo "updated $patch (git apply --check OK)"
