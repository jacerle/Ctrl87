#!/usr/bin/env bash
# Downloads the vendor CTRL87 firmware files into work/fw, verifies SHA-256, and writes the
# bare application payload (ABIN header removed) for analysis. Linux counterpart of
# fetch-vendor-firmware.ps1. The files are vendor copyright: they stay in git-ignored work/.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/work/fw"
mkdir -p "$out"
base='https://focuslab.rdmctmzt.com'

# url  name  sha256  payload
files=(
  "$base/fw-files/KeyBoard/36B0_2009_48/0113.bin c87_keyboard_0113.bin edc811438ae9c2fcff67963ff3028f3c02758cd0c6adacf0a0531acd25b2b33f c87_app_0113_payload_at_0x10002000.bin"
  "$base/fw-files/KeyBoard/36b0_2002_0/0105.bin c87_dongle_0105.bin 9284b62360161696223cded6f1031f3ad1b8fe2165eb337311b52f80bc70c350 c87_dongle_0105_payload_at_0x10004000.bin"
)

for entry in "${files[@]}"; do
  read -r url name sha payload <<<"$entry"
  path="$out/$name"
  [[ -f "$path" ]] || curl -fsSL -o "$path" "$url"
  echo "$sha  $path" | sha256sum -c --quiet - ||
    { echo "SHA-256 mismatch for $name. The vendor may have published a new file." >&2; exit 1; }
  [[ "$(head -c 4 "$path")" == "ABIN" ]] || { echo "$name does not start with ABIN" >&2; exit 1; }
  tail -c +65 "$path" >"$out/$payload"
  echo "OK  $name  ->  $payload"
done
