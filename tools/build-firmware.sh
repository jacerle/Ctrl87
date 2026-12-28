#!/usr/bin/env bash
# Build one of the open firmware applications and wrap it into an ABIN image for bank A (docs/firmware-plan.md).
#   tools/build-firmware.sh [rmk|m3]     # default rmk -> work/fwbuild/ctrl87-<app>-abin.bin
#   tools/build-firmware.sh probe        # the RAM probe -> work/fwbuild/ctrl87-probe.bin (raw, for
#                                        # tools/xloader.py run; never written to flash)
# Env vars for faster iteration:
#   CTRL87_EMU_GROUPS=smoke              # build + USB boot/SAR smoke test only (~25 s; radio alone is ~130 s); or
#                                        # comma-separated subset of backlight,crash,storage,stored-cell,low-battery,
#                                        # tilt,radio,kscan,flash-clock,fullspeed,led,display,bankb (default: all)
#   CTRL87_SKIP_BUILD=1                  # reuse work/fwbuild/ctrl87-<app>.* and run emulator checks only
#   CTRL87_DIAG_FEATURES=none|diag-...   # override default diag-logs (e.g. none, diag-crash, or diag-all)
#   CTRL87_DISABLE_FEATURES=ble,radio,...# disable user features to free Bank A XIP (valid: ble, radio, display, backlight, spectrum)
# Runs cargo and objcopy in the podman container of tools/rust-env.sh, then tools/check-xip.py (the code and data that
# must stay in SRAM do not reach the XIP part) and tools/abin.py on the host. If the flash
# backup work/xloader/flash-1.bin exists, it also checks that the bootloader would boot the image from bank A, and with
# a venv that has unicorn (work/venv), it runs tools/emu-firmware.py as a smoke test (trace in work/fwbuild/emu-<app>.txt);
# for rmk it also checks RMK's storage in the emulated flash: set-up, reading back, an undecodable item that must be
# kept, and a removed valid marker that must be set up again; for m3 it checks the battery reading against the emulator's SAR ADC model, runs the 2.4 GHz
# link (src/srf.rs) in tools/emu-vendor.py against the modelled dongle, and compares M3's two SmartRF starts with the
# keyboard's vendor firmware if work/emu-vendor/kbd-113-bankA.bin exists.
set -euo pipefail

app="${1:-rmk}"
case "$app" in
  m3) features=""; profile=release ;;
  rmk)
    _user_feats=(ble radio display backlight spectrum)
    declare -A _disabled=()
    if [[ -n "${CTRL87_DISABLE_FEATURES:-}" ]]; then
      IFS=',' read -ra _dis_list <<< "${CTRL87_DISABLE_FEATURES}"
      for _f in "${_dis_list[@]}"; do
        _f="${_f#feat-}"
        case "$_f" in
          ble|radio|display|backlight|spectrum) _disabled["$_f"]=1 ;;
          *)
            echo "unknown CTRL87_DISABLE_FEATURES entry: $_f (valid: ble, radio, display, backlight, spectrum)" >&2
            exit 2 ;;
        esac
      done
    fi
    _feat_list="rmk"
    for _f in "${_user_feats[@]}"; do
      if [[ -z "${_disabled[$_f]:-}" ]]; then
        _feat_list+=",feat-$_f"
      fi
    done
    _diag="${CTRL87_DIAG_FEATURES-diag-logs}"
    if [[ -n "$_diag" && "$_diag" != "none" ]]; then
      _feat_list+=",$_diag"
    fi
    features="--no-default-features --features $_feat_list"
    profile=release
    ;;
  probe) features=""; profile=release ;;
  *) echo "usage: $0 [m3|rmk|probe]" >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || { echo "usage: $0 [m3|rmk|probe]" >&2; exit 2; }

# Validate CTRL87_EMU_GROUPS upfront so typos fail immediately instead of after a ~55 s build.
if [[ -n "${CTRL87_EMU_GROUPS:-}" && "${CTRL87_EMU_GROUPS}" != "all" && "${CTRL87_EMU_GROUPS}" != "smoke" && "${CTRL87_EMU_GROUPS}" != "none" ]]; then
  IFS=',' read -ra _check_groups <<< "${CTRL87_EMU_GROUPS}"
  for _g in "${_check_groups[@]}"; do
    case "$_g" in
      smoke|backlight|crash|storage|stored-cell|low-battery|tilt|radio|kscan|flash-clock|fullspeed|led|display|bankb) ;;
      *)
        echo "unknown CTRL87_EMU_GROUPS entry: $_g (valid: all, none, smoke, backlight, crash, storage, stored-cell, low-battery, tilt, radio, kscan, flash-clock, fullspeed, led, display, bankb)" >&2
        exit 2 ;;
    esac
  done
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/work/fwbuild"
mkdir -p "$out"

# RMK 0.9.0 and rmk-types 0.4.0 with firmware/patches/<crate>-<version>.patch (firmware/Cargo.toml [patch.crates-io]):
# the published crate, checked against the checksum it had in Cargo.lock, unpacked into work/<crate>-<version> with the
# patch applied; redone when the patch changes. Every app needs them, because cargo resolves the patches even when RMK
# is not built. `tar -m` gives the files the current time, so cargo rebuilds the crate after a new patch.
unpack_patched() {
  local name="$1" sha="$2"
  local dir="$root/work/$name" patch="$root/firmware/patches/$name.patch"
  local stamp crate tmp
  stamp="$(sha256sum "$patch" | cut -d' ' -f1)"
  [[ "$(cat "$dir/.ctrl87-patch" 2>/dev/null)" != "$stamp" ]] || return 0
  tmp="$(mktemp -d)"
  crate="$(ls "$root"/work/cargo/cache/*/"$name.crate" 2>/dev/null | head -1 || true)"
  if [[ -z "$crate" ]]; then
    crate="$tmp/$name.crate"
    curl -sSfL -o "$crate" "https://static.crates.io/crates/${name%-*}/$name.crate"
  fi
  echo "$sha  $crate" | sha256sum -c --quiet
  tar -m -xzf "$crate" -C "$tmp"
  (cd "$tmp/$name" && git apply "$patch")
  rm -rf "$dir"
  mv "$tmp/$name" "$dir"
  rm -rf "$tmp"
  echo "$stamp" > "$dir/.ctrl87-patch"
  echo "work/$name: $name with firmware/patches/$name.patch"
}
bin="ctrl87-$app"
name="$bin"

if [[ "${CTRL87_SKIP_BUILD:-0}" != "1" ]]; then
  unpack_patched rmk-0.9.0 b6e673c9d3f508dfed96a3eba93de67b7b5ad3de8b48068fdeb73334b4de06ec
  unpack_patched rmk-types-0.4.0 e99d79529fd045848d7692504eb733fb4dd7407f2ba1cf11397508cc68125140

  rm -f "$out/$name.map"
  if ! "$root/tools/rust-env.sh" bash -ec "
    set -euo pipefail
    elf=\"\${CARGO_TARGET_DIR:-target}/riscv32imafc-unknown-none-elf/$profile/$bin\"
    rustc --edition 2024 --test src/vialrgb.rs -o /tmp/test_vialrgb
    /tmp/test_vialrgb
    rustc --edition 2024 --test src/backlight_cfg.rs -o /tmp/test_backlight_cfg
    /tmp/test_backlight_cfg
    rustc --edition 2024 --test src/afh.rs -o /tmp/test_afh
    /tmp/test_afh
    rustc --edition 2024 --test src/srf.rs -o /tmp/test_srf
    /tmp/test_srf --test-threads=1
    CARGO_ENCODED_RUSTFLAGS=\$' -C\x1flink-arg=--no-relax\x1f-C\x1flink-arg=--Map=../work/fwbuild/$name.map\x1f-D\x1fwarnings'
    CARGO_ENCODED_RUSTFLAGS=\"\${CARGO_ENCODED_RUSTFLAGS# }\" cargo build --profile $profile --bin $bin $features
  llvm-objcopy -O binary -j .text -j .rodata -j .data -j .xip -j .xip.rodata \"\$elf\" ../work/fwbuild/$name.bin
  llvm-nm \"\$elf\" | awk '\$3 == \"_image_end_load\" { print \$1 }' > ../work/fwbuild/$name.copy_end
  llvm-nm -S -C -n --defined-only \"\$elf\" > ../work/fwbuild/$name.nm
  llvm-nm \"\$elf\" | awk '\$3 == \"_entry\" { print \$1 }' > ../work/fwbuild/$name.entry
  llvm-nm \"\$elf\" | awk '\$3 == \"_trap\" { print \$1 }' > ../work/fwbuild/$name.trap
  llvm-nm \"\$elf\" | awk '\$3 == \"__bss_end\" { print \$1 }' > ../work/fwbuild/$name.bss_end
  llvm-size -A \"\$elf\" | awk '\$1 ~ /^\\.(xip(\\.rodata)?|text|rodata|data|bss)\$/ { printf \"%s %d  \", \$1, \$2 } END { print \"\" }'
  xip_end=\$(llvm-nm \"\$elf\" | awk '\$3 == \"__xip_end\" { print \$1 }')
  if [[ -n \"\$xip_end\" ]]; then
    free=\$(( 0x1306E000 - 0x\$xip_end ))
    printf 'bank A XIP: end 0x%s (%d bytes free before 0x1306e000)\n' \"\$xip_end\" \"\$free\"
  fi
  llvm-objdump -d --no-show-raw-insn \"\$elf\" > ../work/fwbuild/$name.asm
  if [[ -f ../work/fwbuild/$name.map ]]; then
    cp -f ../work/fwbuild/$name.map ../work/fwbuild/$name.map.prev
  fi
"; then
    if [[ -s "$out/$name.map" ]]; then
      python3 - "$out/$name.map" "$out/$name.map.prev" <<'PY' >&2 || true
import os, sys
def parse_map(path):
    xip_end = None
    items = []
    by_sym = {}
    for l in open(path):
        if "__xip_end" in l:
            xip_end = int(l.split()[0], 16)
        p = l.split()
        if len(p) >= 5 and not l.startswith(" ") and p[4].startswith("/") and (p[0].startswith("130") or p[0].startswith("200")):
            try:
                sz = int(p[2], 16)
            except ValueError:
                continue
            sym = p[4].split(":")[-1]
            by_sym[sym] = by_sym.get(sym, 0) + sz
            if sz >= 256:
                items.append((sz, p[0], sym))
    return xip_end, items, by_sym

xip_end, items, cur = parse_map(sys.argv[1])
if xip_end is not None and xip_end > 0x1306E000:
    print(f"bank A XIP overflow: __xip_end=0x{xip_end:08x} (+{xip_end - 0x1306E000} bytes over 0x1306e000)", file=sys.stderr)
    items.sort(reverse=True)
    print("top 10 largest .xip/.data sections:", file=sys.stderr)
    for sz, addr, sym in items[:10]:
        print(f"  {sz:6d} B  0x{addr}  {sym[:90]}", file=sys.stderr)
    if os.path.exists(sys.argv[2]):
        _, _, prev = parse_map(sys.argv[2])
        deltas = [(sz - prev.get(sym, 0), sz, sym) for sym, sz in cur.items() if sz > prev.get(sym, 0)]
        deltas.sort(reverse=True)
        if deltas:
            print("top 10 largest .xip/.data deltas vs previous build:", file=sys.stderr)
            for delta, sz, sym in deltas[:10]:
                print(f"  +{delta:5d} B (now {sz:6d} B)  {sym[:80]}", file=sys.stderr)
PY
    fi
    exit 1
  fi

if [[ "$app" == probe ]]; then
  # The probe may only write the registers of the USB start-up (src/soc.rs usb_prelude: USB clock, pinmux of pins
  # 22/23 and the pad bit it sets, PHY, wrapper, DWC2) and the boot mode on a `reboot`/`loader` request.
  allow=B2000000-B2040000,B2100004-B2100008,B220000C-B2200010,B06000C4-B06000C8,B0910058-B0910060
  allow+=,B0700010-B0700014,B0700008-B070000C
  if [[ -x "$root/work/venv/bin/python" ]] && "$root/work/venv/bin/python" -c 'import unicorn' 2>/dev/null; then
    "$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name.bin" --ram 0x20002980 \
      --trap "0x$(cat "$out/$name.trap")" --bss-end "0x$(cat "$out/$name.bss_end")" --allow-writes "$allow" --log \
      > "$out/emu-$app.txt" || { tail -40 "$out/emu-$app.txt"; echo "emulator smoke test FAILED" >&2; exit 1; }
    grep -E "^deepest|settled" "$out/emu-$app.txt"
    # The radio self-test (`radio cal 4` without a host) may only write the radio blocks, the SmartRF engine, the radio
    # clock and 0xB070002C on top.
    sym=$(awk '$4 == "RADIO_SELFTEST" { print $1 }' "$out/$name.nm")
    "$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name.bin" --ram 0x20002980 \
      --trap "0x$(cat "$out/$name.trap")" --poke "0x$sym=4" --log \
      --allow-writes "$allow,B4020000-B4070000,B06000C0-B06000C4,B0600104-B0600108,A0200000-A0200200,A0208000-A0208020,B070002C-B0700030" > "$out/emu-$app-radio.txt" ||
      { tail -40 "$out/emu-$app-radio.txt"; echo "emulated radio self-test FAILED" >&2; exit 1; }
    grep -E "radio selftest|settled" "$out/emu-$app-radio.txt"
    if [[ -f "$root/work/xloader/dongle-flash-1.bin" ]]; then
      "$root/work/venv/bin/python" "$root/tools/compare-radio.py" dongle "$out/$name.bin" "$out/$name.nm" \
        "$root/work/xloader/dongle-flash-1.bin"
      # The host role (`radio host`, self-test 0x48) against a modelled keyboard: it must connect, answer the
      # connection events on the hopped channels within the keyboard's 200 us window, and answer the key reports the
      # keyboard sends between events on its last event's channel within 10 ms (not at the next event, 100 ms later).
      "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$root/work/xloader/dongle-flash-1.bin" \
        --ram 0x20002980 --image "$out/$name.bin" --poke "0x$sym=0x48@600000" \
        --no-answer b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0200200,a0208000-a0208020,b070002c-b0700030 \
        --read-seq b40400a0:9:0xda8 --read-seq b40400cc:3:0x8 --read-seq b4040264:5:0x3 \
        --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
        --set 0xB2000050=0xDA10BA20 --time-scale 1 --srf-device --max-insns 15000000 > "$out/emu-$app-host.txt"
      grep "srf device" "$out/emu-$app-host.txt"
      grep -qE "'connects': 1, .*'events': ([89]|[1-9][0-9])" "$out/emu-$app-host.txt" &&
        awk '/^srf device key latency:/ { found = 1; ok = $5 >= 4 && $(NF - 1) < 10000 } END { exit !(found && ok) }' \
          "$out/emu-$app-host.txt" || { echo "host role check FAILED (see $out/emu-$app-host.txt)" >&2; exit 1; }
    fi
  fi
  sha256sum "$out/$name.bin"
  exit 0
fi
  # The code is linked for the 0x3000 view of SRAM; the bootloader enters through the 0x1000 view.
  entry=$(printf '0x%08x' $((0x$(cat "$out/$name.entry") - 0x20000000)))
  require=(--require "<ctrl87_fw::xip::Hot<.*> as core::future::future::Future>::poll")
  python3 "$root/tools/check-xip.py" "$out/$name.asm" "$out/$name.nm" "${require[@]}"
  python3 - "$out/$name.nm" <<'PY'
import sys
bad = []
for line in open(sys.argv[1]):
    p = line.split(None, 3)
    if len(p) == 4 and p[2] in ("d", "D"):
        sz, sym = int(p[1], 16), p[3].strip()
        if sym.startswith(".L_MergedGlobals"):
            continue
        if sz > 2048 or sym == "ctrl87_fw::app::link::LINK":
            bad.append((sz, sym))
if bad:
    for sz, sym in sorted(bad, reverse=True):
        print(f"error: large/disallowed .data symbol ({sz} B, consumes Bank A XIP LMA): {sym}", file=sys.stderr)
    sys.exit(1)
PY
  python3 "$root/tools/abin.py" wrap "$out/$name.bin" "$out/$name-abin.bin" --entry "$entry" --boot-ver 2 \
    --copy-end "0x$(cat "$out/$name.copy_end")"
  python3 "$root/tools/test-abin-entry.py"
  if [[ "$app" == rmk ]]; then
    python3 "$root/tools/test-release-manifest.py"
    python3 "$root/tools/release-manifest.py" check-unreleased >/dev/null
  fi
  if [[ -f "$root/work/xloader/flash-1.bin" ]]; then
    python3 "$root/tools/abin.py" select "$root/work/xloader/flash-1.bin" --bank-a "$out/$name-abin.bin"
  fi
fi
have_emu=0
if [[ -x "$root/work/venv/bin/python" ]] && "$root/work/venv/bin/python" -c 'import unicorn' 2>/dev/null; then
  have_emu=1
  want_unicorn="$(sed -n 's/^unicorn==\([^[:space:]]*\)/\1/p' "$root/tools/requirements-emu.txt" | head -1)"
  got_unicorn="$("$root/work/venv/bin/python" -c 'import unicorn; print(unicorn.__version__)')"
  if [[ -n "$want_unicorn" && "$got_unicorn" != "$want_unicorn" ]]; then
    echo "warning: work/venv has unicorn $got_unicorn, expected $want_unicorn (tools/requirements-emu.txt)" >&2
    if [[ "${CTRL87_REQUIRE_EMU:-0}" == "1" ]]; then
      exit 1
    fi
  fi
elif [[ "${CTRL87_REQUIRE_EMU:-0}" == "1" ]]; then
  echo "CTRL87_REQUIRE_EMU=1 but unicorn is not installed in work/venv" >&2
  exit 1
fi
if [[ "${CTRL87_SKIP_BUILD:-0}" != "1" ]]; then
  rm -f "$out/emu-$app.txt" "$out/emu-flash.bin"
fi
if [[ "$have_emu" == "1" && "${CTRL87_EMU_GROUPS:-all}" != "none" ]]; then
  if [[ "$app" == rmk && -n "${CTRL87_DIAG_FEATURES:-}" && ",${CTRL87_DIAG_FEATURES}," != *",diag-logs,"* && ",${CTRL87_DIAG_FEATURES}," != *",diag-all,"* ]]; then
    echo "emulator groups require diag-logs (set CTRL87_EMU_GROUPS=none when building with CTRL87_DIAG_FEATURES=${CTRL87_DIAG_FEATURES})" >&2
    exit 2
  fi
  if [[ "${CTRL87_SKIP_BUILD:-0}" != "1" || ! -f "$out/emu-$app.txt" || ! -f "$out/emu-flash.bin" ]]; then
    "$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name-abin.bin" --trap "0x$(cat "$out/$name.trap")" \
      --bss-end "0x$(cat "$out/$name.bss_end")" --max-insns 400000000 --log --flash-out "$out/emu-flash.bin" > "$out/emu-$app.txt" || { tail -40 "$out/emu-$app.txt"; echo "emulator smoke test FAILED" >&2; exit 1; }
    grep -E "^deepest|settled" "$out/emu-$app.txt"
  fi
  base_flash=()
  if [[ "$app" == rmk ]]; then
    base_flash=(--flash "$out/emu-flash.bin")
  fi
  emu() { "$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name-abin.bin" \
    --trap "0x$(cat "$out/$name.trap")" --max-insns 400000000 --log "$@"; }
  emu_logs=()
  emu_names=()
  emu_jobs="${CTRL87_EMU_JOBS:-$(nproc 2>/dev/null || echo 4)}"
  emu_running=0
  run_emu_group() {
    local label="$1"
    shift
    while (( emu_running >= emu_jobs )); do
      wait -n || true
      emu_running=$(( emu_running - 1 ))
    done
    local log="$out/emu-$app-group-$label.log"
    rm -f "$log.rc"
    (
      set -euo pipefail
      trap 'printf "%s\n" "$?" > "'"$log"'.rc"' EXIT
      "$@"
    ) >"$log" 2>&1 &
    emu_logs+=("$log")
    emu_names+=("$label")
    emu_running=$(( emu_running + 1 ))
  }
  wait_emu_groups() {
    while (( emu_running > 0 )); do
      wait -n || true
      emu_running=$(( emu_running - 1 ))
    done
    local failed=0 i rc
    for i in "${!emu_logs[@]}"; do
      rc="$(cat "${emu_logs[$i]}.rc" 2>/dev/null || echo 1)"
      cat "${emu_logs[$i]}"
      if (( rc != 0 )); then
        echo "emulator group '${emu_names[$i]}' FAILED (exit $rc)" >&2
        failed=1
      fi
    done
    return "$failed"
  }
  if [[ "$app" == rmk ]]; then
    emu_group_storage() {
      crc() { grep -o "storage: .*" "$1" | grep -o "keymap crc [0-9a-f]*" | cut -d' ' -f3; }
      fail() { tail -20 "$@"; echo "emulated storage test FAILED" >&2; exit 1; }
      # The smoke test above started from an erased flash: RMK set up its storage there.
      grep -q "log: storage: 8 sectors erased, [0-9]* writes, [0-9]* reads, 0 errors" "$out/emu-$app.txt" || fail "$out/emu-$app.txt"
      defaults=$(crc "$out/emu-$app.txt")
      # A second start reads the storage back: no erase, no write, the same keymap.
      emu --flash "$out/emu-flash.bin" > "$out/emu-$app-load.txt" &&
        grep -q "log: storage: 0 sectors erased, 0 writes, [0-9]* reads, 0 errors.*keymap crc $defaults" "$out/emu-$app-load.txt" ||
        fail "$out/emu-$app-load.txt"
      # Two damaged copies of that storage (sequential-storage's item format: a word-sized page marker, then items of an
      # 8-byte header (data CRC-32C with initial value 0xEEEEEEEE, length, length CRC-16) and the postcard key and value
      # padded to 4 bytes). "unreadable": the first item (LayoutConfig, written first) gets an unknown value variant
      # and a matching CRC, so it no longer decodes. RMK must keep the storage untouched and run with the defaults.
      # "nomarker": the valid marker (StorageConfig, written last) is removed (its CRC zeroed, as by an interrupted
      # set-up): RMK must set the storage up again.
      python3 - "$out/emu-flash.bin" "$out/emu-flash-unreadable.bin" "$out/emu-flash-nomarker.bin" <<'PY' || fail "$out/emu-$app-load.txt"
import struct, sys

def crc32c(data):
    crc = 0xEEEEEEEE
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = crc >> 1 ^ (0x82F63B78 if crc & 1 else 0)
    crc = ~crc & 0xFFFFFFFF
    if crc == 0:
        return 1
    return crc ^ 1 if crc & 0xFF in (0, 0xFF) else crc

def items(b):
    for page in range(0x70000, 0x78000, 0x1000):
        at = page + 4
        while at + 8 <= page + 0x1000 - 4 and b[at:at + 8] != b"\xff" * 8:
            length = struct.unpack_from("<H", b, at + 4)[0]
            yield at, length
            at += 8 + (length + 3) // 4 * 4

b = bytearray(open(sys.argv[1], "rb").read())
found = {b[at + 8]: (at, length) for at, length in reversed(list(items(b)))}
unreadable = bytearray(b)
at, length = found[1]
assert unreadable[at + 8:at + 10] == b"\x01\x01", "first item is not LayoutConfig"
unreadable[at + 9] = 0x7F
struct.pack_into("<I", unreadable, at, crc32c(unreadable[at + 8:at + 8 + length]))
open(sys.argv[2], "wb").write(unreadable)
nomarker = bytearray(b)
at, _ = found[0]
struct.pack_into("<I", nomarker, at, 0)
open(sys.argv[3], "wb").write(nomarker)
PY
      emu --flash "$out/emu-flash-unreadable.bin" --flash-out "$out/emu-flash-unreadable-out.bin" \
        > "$out/emu-$app-unreadable.txt" &&
        grep -q "log: storage: 0 sectors erased, 0 writes, [0-9]* reads, 0 errors.*keymap crc $defaults; UNREADABLE" \
          "$out/emu-$app-unreadable.txt" &&
        cmp -s <(dd if="$out/emu-flash-unreadable.bin" bs=4096 skip=112 count=8 2>/dev/null) \
          <(dd if="$out/emu-flash-unreadable-out.bin" bs=4096 skip=112 count=8 2>/dev/null) ||
        fail "$out/emu-$app-unreadable.txt"
      emu --flash "$out/emu-flash-nomarker.bin" > "$out/emu-$app-nomarker.txt" &&
        grep -q "log: storage: 8 sectors erased, [0-9]* writes, [0-9]* reads, 0 errors.*keymap crc $defaults" \
          "$out/emu-$app-nomarker.txt" || fail "$out/emu-$app-nomarker.txt"
      echo "emulated storage: set up and read back (keymap crc $defaults); an undecodable item kept untouched; no marker set up again"
    }
    # Scheduled longest-first below alongside the other groups.
  fi
  if [[ "$app" == m3 || "$app" == rmk ]]; then
    # The battery history's first entry (src/app/battery.rs, at the first pass of the polling loop) against the SAR
    # model of emu-firmware.py (battery code 2230, calibration codes 3900 and 200; no eFuse model, so Vref = 1800 mV):
    # gain (3931 - 164) * 2048 / (3900 - 200) = 2085, offset round(164 * 2048 / 2085 - 200) = -39, battery code
    # (2230 - 39) * 2085 / 2048 = 2230, so (2230 + 2230) * 1800 >> 11 = 3919 mV. The model's first conversion of each
    # run reads 0x800 and the input number sits in bits 15:12, so the result also shows that the first sample is
    # dropped and only bits 11:0 are used.
    want="log: battery: 3919 mV (4 of 4 readings), history started; vref 1800 mV (eFuse read failed: trim 0), "
    want+="calibration gain 2085/2048 offset -39 (means 3900 and 200, expected 3931 and 164)"
    grep -E "^sar:|log: battery" "$out/emu-$app.txt"
    grep -qF "$want" "$out/emu-$app.txt" || { echo "battery reading check FAILED" >&2; exit 1; }
    # The crash record (src/crash.rs) across emulated resets, the SRAM's `.noinit` carried from one run to the next:
    # run 1 (no record: power-on) traps on purpose (CRASH_SELFTEST = 1, the illegal instruction in crash::test_trap);
    # the trap handler must record it and request a reset. Run 2 must report the trap with its mepc inside
    # crash::test_trap, then panics on purpose (CRASH_SELFTEST = 2) and must request a reset too. Run 3 must report the
    # panic and an alert of 2, start the watchdog (the model's counter runs), and start an LED frame: the restart
    # picture (`RST` / `PANC`, M3 0.23's screen.rs) through the IODMA block.
    emu_group_crash() {
      local sym
      sym=$(awk '$4 == "CRASH_SELFTEST" { print $1 }' "$out/$name.nm")
      emu "${base_flash[@]}" --allow-trap --expect-reset --poke "0x$sym=1" --noinit-out "$out/emu-crash-1.bin" > "$out/emu-$app-crash-1.txt" ||
      { tail -20 "$out/emu-$app-crash-1.txt"; echo "crash check FAILED: no reset after the trap" >&2; exit 1; }
    emu "${base_flash[@]}" --allow-trap --expect-reset --poke "0x$sym=2" --noinit-in "$out/emu-crash-1.bin" \
      --noinit-out "$out/emu-crash-2.bin" > "$out/emu-$app-crash-2.txt" ||
      { tail -20 "$out/emu-$app-crash-2.txt"; echo "crash check FAILED: no reset after the panic" >&2; exit 1; }
    emu "${base_flash[@]}" --noinit-in "$out/emu-crash-2.bin" > "$out/emu-$app-crash-3.txt" ||
      { tail -20 "$out/emu-$app-crash-3.txt"; echo "crash check FAILED: the run after the panic did not settle" >&2; exit 1; }
    python3 - "$out" "$app" "$out/$name.nm" <<'PY' || { echo "crash check FAILED" >&2; exit 1; }
import re
import sys

out, app, nm = sys.argv[1:]
text = lambda n: open(f"{out}/emu-{app}-crash-{n}.txt").read()
fn = next(l.split() for l in open(nm) if l.rstrip().endswith(" ctrl87_fw::crash::test_trap"))
lo, hi = int(fn[0], 16), int(fn[0], 16) + int(fn[1], 16)
one, two, three = text(1), text(2), text(3)
m = re.search(r"log: crash record: start 2, previous run: trap: mcause 0x2 \(illegal instruction\) at mepc "
              r"0x([0-9a-f]+)", two)
if "log: crash record: start 1, none in SRAM before (power-on)" not in one or not m or not lo <= int(m.group(1), 16) < hi:
    sys.exit(f"crash: run 1/2 start lines wrong or mepc outside crash::test_trap ({lo:#x}-{hi:#x}): "
             f"{re.findall(r'log: crash.*', one + two)}")
want = ["log: crash record: start 3, previous run: panic: sp 0x",
        "log: crash alert: 2 automatic restart(s) not dismissed (2 since the record began)", "log: watchdog: on, timeout"]
missing = [w for w in want if w not in three]
if missing or not re.search(r"write 0xb0d00004 = 0x00000001", three):
    sys.exit(f"crash: run 3 is missing {missing} or the LED frame start: {re.findall(r'log: (?:crash|watchdog).*', three)}")
print("crash record: trap recorded (mepc in crash::test_trap) and reset, panic recorded and reset, alert 2 reported, "
      "the watchdog started, the restart picture sent")
PY
    }
    # Launch groups longest-first (LPT) so the 4-run backlight chain doesn't sit at the tail.
    emu_group_low_battery() {
    # Low battery (src/app/screen.rs): on battery (charger pin 2 reads low) with a battery code of 2050 (about 3600
    # mV, 6 %), the first history entry must switch the red low gauge on (its log line) and an LED frame must start;
    # with the default code (about 3920 mV, 76 %) and USB power neither.
    emu "${base_flash[@]}" --gpio-low 2 --sar-battery 2050 > "$out/emu-$app-low.txt" ||
      { tail -20 "$out/emu-$app-low.txt"; echo "low battery check FAILED: the run did not settle" >&2; exit 1; }
    grep -q "log: battery low ([0-9]* %): the red gauge stays on the display" "$out/emu-$app-low.txt" &&
      grep -q "write 0xb0d00004 = 0x00000001" "$out/emu-$app-low.txt" &&
      ! grep -q "log: battery low" "$out/emu-$app.txt" ||
      { grep "log: battery" "$out/emu-$app-low.txt"; echo "low battery check FAILED" >&2; exit 1; }
    echo "low battery: the red gauge goes on at $(grep -o 'battery low ([0-9]* %)' "$out/emu-$app-low.txt") on battery"
    }
    # (launched below)
    emu_group_stored_cell() {
    # The stored cell reading (src/app/battery.rs): the smoke test above ran with USB power from an erased flash, so
    # nothing may be stored. On battery the first history entry must store its reading as record 1 at 0x6E000 (magic,
    # mV, zero, zlib's CRC-32; the rest of the sector erased), and a start with USB power from that flash must read
    # it back and store nothing.
    grep -q "log: battery: no stored cell reading (0 of 256 slots used, 0x6e000)" "$out/emu-$app.txt" &&
      ! grep -q "cell reading [0-9]* mV stored" "$out/emu-$app.txt" ||
      { grep "log: battery" "$out/emu-$app.txt"; echo "stored cell check FAILED: the first start" >&2; exit 1; }
    emu "${base_flash[@]}" --gpio-low 2 --flash-out "$out/emu-flash-battery.bin" > "$out/emu-$app-battery-1.txt" &&
      grep -q "log: battery: cell reading [0-9]* mV stored (record 1 of 256)" "$out/emu-$app-battery-1.txt" ||
      { grep "log: battery" "$out/emu-$app-battery-1.txt"; echo "stored cell check FAILED: not stored" >&2; exit 1; }
    mv=$(grep -o "cell reading [0-9]* mV stored" "$out/emu-$app-battery-1.txt" | head -1 | tr -dc 0-9)
    emu --flash "$out/emu-flash-battery.bin" > "$out/emu-$app-battery-2.txt" &&
      grep -q "log: battery: stored cell reading $mv mV (1 of 256 slots used, 0x6e000)" "$out/emu-$app-battery-2.txt" &&
      ! grep -q "cell reading [0-9]* mV stored" "$out/emu-$app-battery-2.txt" ||
      { grep "log: battery" "$out/emu-$app-battery-2.txt"; echo "stored cell check FAILED: not read back" >&2; exit 1; }
    python3 - "$out/emu-flash-battery.bin" "$mv" <<'PY' || { echo "stored cell check FAILED: the record" >&2; exit 1; }
import sys, zlib

f = open(sys.argv[1], "rb").read()
want = b"C87B" + int(sys.argv[2]).to_bytes(4, "little") + bytes(4)
want += zlib.crc32(want).to_bytes(4, "little")
if f[0x6E000:0x6E010] != want or f[0x6E010:0x6F000] != b"\xff" * 0xFF0:
    sys.exit(f"stored cell: {f[0x6E000:0x6E010].hex()} differs from {want.hex()}, or more than one slot used")
print(f"stored cell: {sys.argv[2]} mV stored on battery as record 1 at 0x6e000 (CRC-32 ok), read back at a start "
      "with USB power")
PY
    }
    # (launched below)
    emu_group_backlight() {
      local sym
    # The lighting (src/app/backlight.rs, format 2): the smoke test above started from an erased flash,
    # so the settings sector must be reported empty and nothing lit (no LED frame). BACKLIGHT_SELFTEST = 1 turns the
    # keys on in the custom mode at level 3 with LED 5 in 0xFF 0x80 0x00 and saves at once: the settings sector
    # (0x6F000) must then hold exactly one format-2 record (zlib's CRC-32), and a start from that flash must read it
    # back and light the chain. A record of 0.25/0.26 (format 1, level 5) must be read as the custom mode at level 5.
    grep -q "log: backlight: settings sector 0x6f000 empty: defaults (off)" "$out/emu-$app.txt" &&
      ! grep -q "write 0xb0d00004 = 0x00000001" "$out/emu-$app.txt" ||
      { grep "backlight\|b0d00004" "$out/emu-$app.txt"; echo "backlight check FAILED: not off at the first start" >&2; exit 1; }
    sym=$(awk '$4 == "BACKLIGHT_SELFTEST" { print $1 }' "$out/$name.nm")
    emu "${base_flash[@]}" --poke "0x$sym=1" --flash-out "$out/emu-flash-backlight.bin" > "$out/emu-$app-backlight-1.txt" &&
      grep -q "log: backlight: saved (record 1 of 8, " "$out/emu-$app-backlight-1.txt" ||
      { grep "backlight" "$out/emu-$app-backlight-1.txt"; echo "backlight check FAILED: no save" >&2; exit 1; }
    emu --flash "$out/emu-flash-backlight.bin" > "$out/emu-$app-backlight-2.txt" &&
      grep -q "log: backlight: record 1 of 8 (format 6) in the settings sector 0x6f000: keys on, mode custom level 7" \
        "$out/emu-$app-backlight-2.txt" &&
      grep -q "write 0xb0d00004 = 0x00000001" "$out/emu-$app-backlight-2.txt" ||
      { grep "backlight" "$out/emu-$app-backlight-2.txt"; echo "backlight check FAILED: not read back" >&2; exit 1; }
    python3 - "$out/emu-flash-backlight.bin" "$out/emu-flash-backlight-v1.bin" "$out/emu-flash-backlight-v2.bin" "$out/emu-flash-backlight-v3.bin" "$out/emu-flash-backlight-v4.bin" "$out/emu-flash-backlight-v5.bin" "$app" "$out/emu-flash.bin" <<'PY' || { echo "backlight check FAILED: the record" >&2; exit 1; }
import sys, zlib

f = open(sys.argv[1], "rb").read()
rec = f[0x6F000:0x6F000 + 30 + 3 * 84 + 4]
custom = [bytes([0xFF, 0x80, 0x00]) if i == 0 else b"\xff\xff\xff" for i in range(84)]
# Keys on and rainbow, logo off and rainbow; keys level 7, mode 21 (custom), speed 1, colour 0; logo 7, 1, 3, 0;
# display defaults with 0 slots in empty bank B: off, slot 0, level 8 (legacy 2), rainbow, speed 2, colour 0, labels off -> flags 0x82A0, slot 0, d_level 8;
# format 4+ fields: keys brightness 29 (level 7), hsv (0, 255), custom_hsv 0;
# format 5+ fields: dim_after_s=60 (0x003C), off_after_s=120 (0x0078), dim_percent=25, reserved=0, deep_idle_s=600 (0x0258).
want = b"C87L" + bytes([6, 0x0B, 7, 21, 1, 0, 7, 1, 3, 0, 0xA0, 0x82, 0, 8, 29, 0, 255, 0, 60, 0, 120, 0, 25, 0, 0x58, 0x02]) + b"".join(custom)
want += zlib.crc32(want).to_bytes(4, "little")
rest = f[0x6F000 + 0x200:0x70000]
if rec != want or rest != b"\xff" * len(rest):
    sys.exit(f"backlight: record {rec[:34].hex()}... differs from {want[:34].hex()}..., or more than one slot used")
# A format-1 record as 0.25/0.26 wrote it: legacy level 5 (-> level 10), LED 5 orange, the rest white.
base = bytearray(open(sys.argv[8], "rb").read()) if sys.argv[7] == "rmk" else bytearray(b"\xff" * 0x100000)
old = bytearray(base)
v1 = b"C87L" + bytes([1, 5, 0, 0]) + b"".join(bytes([0xFF, 0x80, 0x00]) if i == 5 else b"\xff\xff\xff" for i in range(89))
v1 += zlib.crc32(v1).to_bytes(4, "little")
old[0x6F000:0x6F000 + len(v1)] = v1
open(sys.argv[2], "wb").write(old)
# A legacy format-2 record (3-bit display mode = 2, off, legacy level 2 -> level 8, rainbow, speed 2 -> 0x82A4).
old2 = bytearray(base)
v2 = b"C87L" + bytes([2, 0x0B, 3, 21, 1, 0, 3, 1, 3, 0, 0xA4, 0x82]) + b"".join(custom)
v2 += zlib.crc32(v2).to_bytes(4, "little")
old2[0x6F000:0x6F000 + len(v2)] = v2
open(sys.argv[3], "wb").write(old2)
# A legacy format-3 record (pre-VialRGB, no continuous brightness/HSV header bytes).
old3 = bytearray(base)
v3 = b"C87L" + bytes([3, 0x0B, 3, 21, 1, 0, 3, 1, 3, 0, 0xA0, 0x82, 0, 0]) + b"".join(custom)
v3 += zlib.crc32(v3).to_bytes(4, "little")
old3[0x6F000:0x6F000 + len(v3)] = v3
open(sys.argv[4], "wb").write(old3)
# A legacy format-4 record (pre-idle/deep-sleep header bytes).
old4 = bytearray(base)
v4 = b"C87L" + bytes([4, 0x0B, 3, 21, 1, 0, 3, 1, 3, 0, 0xA0, 0x82, 0, 0, 0x20, 0, 255, 0]) + b"".join(custom)
v4 += zlib.crc32(v4).to_bytes(4, "little")
old4[0x6F000:0x6F000 + len(v4)] = v4
open(sys.argv[5], "wb").write(old4)
# A legacy format-5 record (5-step keys/logo, 4-step display).
old5 = bytearray(base)
v5 = b"C87L" + bytes([5, 0x0B, 3, 21, 1, 0, 3, 1, 3, 0, 0xA0, 0x82, 0, 0, 0x20, 0, 255, 0, 60, 0, 120, 0, 25, 0, 0x58, 0x02]) + b"".join(custom)
v5 += zlib.crc32(v5).to_bytes(4, "little")
old5[0x6F000:0x6F000 + len(v5)] = v5
open(sys.argv[6], "wb").write(old5)
print("backlight: off at the first start; the custom mode with LED 5's colour saved as a format-6 record at 0x6f000 "
      "(CRC-32 ok), read back at the next start and lit")
PY
    check_legacy() {
      local ver="$1" key_lvl="$2" disp_pat="${3:-}"
      local log="$out/emu-$app-backlight-v${ver}.txt"
      emu --flash "$out/emu-flash-backlight-v${ver}.bin" > "$log" &&
        grep -q "log: backlight: record 1 of 8 (format ${ver}) in the settings sector 0x6f000: keys on, mode custom level ${key_lvl}" "$log" ||
        { grep "backlight\|display" "$log" || true; echo "backlight check FAILED: format ${ver} not read" >&2; return 1; }
      if [[ -n "$disp_pat" ]]; then
        grep -q "$disp_pat" "$log" ||
          { grep "backlight\|display" "$log" || true; echo "backlight check FAILED: format ${ver} display" >&2; return 1; }
      fi
      if [[ "$ver" != 2 ]]; then
        grep -q "write 0xb0d00004 = 0x00000001" "$log" ||
          { grep "backlight" "$log" || true; echo "backlight check FAILED: format ${ver} not lit" >&2; return 1; }
      fi
    }
    local legacy_pids=()
    local disp_want="log: display: off, slot 0 level 8 speed 2 colour rainbow, labels off (0 slot(s) in bank B)"
    if (( emu_jobs > 1 )); then
      check_legacy 1 10 & legacy_pids+=($!)
      check_legacy 2 7 "$disp_want" & legacy_pids+=($!)
      check_legacy 3 7 & legacy_pids+=($!)
      check_legacy 4 7 & legacy_pids+=($!)
      check_legacy 5 7 "$disp_want" & legacy_pids+=($!)
      local pid rc=0
      for pid in "${legacy_pids[@]}"; do
        wait "$pid" || rc=1
      done
      (( rc == 0 )) || exit 1
    else
      check_legacy 1 10 || exit 1
      check_legacy 2 7 "$disp_want" || exit 1
      check_legacy 3 7 || exit 1
      check_legacy 4 7 || exit 1
      check_legacy 5 7 "$disp_want" || exit 1
    fi
    echo "backlight: format-1 through format-5 legacy records decode cleanly"
    }
    # (launched below)
    emu_group_tilt() {
      local sym
    # The tilt motor (src/app/tilt.rs, ctrl87_fw::motor): the smoke test must never drive the motor's enables (pins 40
    # and 43: GPIO port 1 bits 8 and 11, drive-high register 0xB0201018), and must find no position kept from before
    # (the emulated SRAM starts zeroed). TILT_SELFTEST = 1 runs the motor up for 2 ms as its button would: both enables
    # high, then PWM channel 1 (0xB0102000) with fw 1.13's period and compare at a 24 MHz input (24, 21) and pin 41 on
    # its function (pinmux 0x19: extended code 0x11); the limit must stop it by itself: pin 41 low (bit 9 of the
    # drive-low register 0xB020101C) and back on GPIO (function 3), then both enables low, and the run logged.
    ! grep -qE "write 0xb0201018 = 0x00000(100|800)" "$out/emu-$app.txt" &&
      grep -qF "log: tilt: position 0-100 % (not known: no record from before)" "$out/emu-$app.txt" ||
      { grep "tilt" "$out/emu-$app.txt"; echo "tilt check FAILED: an enable driven high, or a position at the start" >&2; exit 1; }
    sym=$(awk '$4 == "TILT_SELFTEST" { print $1 }' "$out/$name.nm")
    emu "${base_flash[@]}" --poke "0x$sym=1" > "$out/emu-$app-tilt.txt" ||
      { tail -20 "$out/emu-$app-tilt.txt"; echo "tilt check FAILED: the run did not settle" >&2; exit 1; }
    python3 - "$out/emu-$app-tilt.txt" <<'PY' || { echo "tilt check FAILED" >&2; exit 1; }
import re
import sys

text = open(sys.argv[1]).read()
writes = [(int(a, 16), int(v, 16)) for a, v in re.findall(r"write (0x[0-9a-f]+) = (0x[0-9a-f]+)", text)]


def first(addr, pred, after=-1):
    return next((i for i, (a, v) in enumerate(writes) if i > after and a == addr and pred(v)), None)


steps = [("enable 40 high", 0xB0201018, lambda v: v == 0x100), ("enable 43 high", 0xB0201018, lambda v: v == 0x800),
         ("compare 21", 0xB0102010, lambda v: v == 21), ("period 24", 0xB0102020, lambda v: v == 24),
         ("channel 1 in PWM mode and running", 0xB0102000, lambda v: v & 6 == 6),
         ("pin 41 on PWM channel 1", 0xB09000A4, lambda v: v & 0xFF == 0x11),
         ("pin 41 low", 0xB020101C, lambda v: v == 0x200), ("pin 41 on GPIO", 0xB09100A4, lambda v: v & 7 == 3),
         ("channel 1 stopped", 0xB0102000, lambda v: v & 2 == 0),
         ("enable 40 low", 0xB020101C, lambda v: v == 0x100), ("enable 43 low", 0xB020101C, lambda v: v == 0x800)]
at = -1
for name, addr, pred in steps:
    at = first(addr, pred, at)
    if at is None:
        sys.exit(f"tilt: '{name}' missing or out of order")
m = re.search(r"log: tilt: up ran (\d+) ms, stopped after its 2 ms; position 0-100 %", text)
if not m or not 2 <= int(m.group(1)) <= 3:
    sys.exit(f"tilt: run not logged as stopped at its limit: {re.findall(r'log: tilt.*', text)}")
print(f"tilt: a run up drove both enables and PWM channel 1 (period 24, compare 21), and its limit stopped it "
      f"after {m.group(1)} ms (pin low, enables low)")
PY
    }
    emu_groups="${CTRL87_EMU_GROUPS:-all}"
    local_groups=()
    if [[ "$emu_groups" == "all" ]]; then
      if [[ "$app" == rmk ]]; then
        emu_groups="backlight,crash,storage,stored-cell,low-battery,tilt"
      else
        emu_groups="backlight,crash,stored-cell,low-battery,tilt"
      fi
      if [[ ( "$app" == m3 || "$app" == rmk ) && -f "$root/work/xloader/flash-1.bin" ]]; then
        local_groups=(radio kscan flash-clock fullspeed led display bankb)
      fi
    fi
    if [[ "$emu_groups" != "smoke" ]]; then
      IFS=',' read -ra selected_groups <<< "$emu_groups"
      for g in "${selected_groups[@]}"; do
        case "$g" in
          smoke) ;; # boot smoke test already ran above
          backlight) run_emu_group backlight emu_group_backlight ;;
          crash) run_emu_group crash emu_group_crash ;;
          storage) [[ "$app" == rmk ]] && run_emu_group storage emu_group_storage ;;
          stored-cell) run_emu_group stored-cell emu_group_stored_cell ;;
          low-battery) run_emu_group low-battery emu_group_low_battery ;;
          tilt) run_emu_group tilt emu_group_tilt ;;
          radio|kscan|flash-clock|fullspeed|led|display|bankb)
            if [[ ! -f "$root/work/xloader/flash-1.bin" ]]; then
              echo "local group '$g' requires work/xloader/flash-1.bin" >&2; exit 2
            fi
            local_groups+=("$g") ;;
          *) echo "unknown CTRL87_EMU_GROUPS entry: $g" >&2; exit 2 ;;
        esac
      done
    fi
  fi
  run_local_display=0
  run_local_bankb=0
  if (( ${#local_groups[@]} > 0 )) && [[ "$app" == m3 || "$app" == rmk ]]; then
    # The SmartRF device role against the modelled dongle (emu-vendor.py --srf-host): firmware in bank A of a copy of
    # the keyboard's flash dump (the vendor's KV store there holds the pairing record; for rmk, also with pre-formatted
    # RMK storage at 0x70000..0x78000 so boot does not format 8 sectors), so firmware starts the radio as its key
    # output at start-up; the self-test poked on (SRF_SELFTEST = 1) adds test reports between connection events
    # (keyboard and consumer), and 3 at the end switches the output back to USB as Fn+5 does (releases, disconnect
    # request).
    python3 - "$root/work/xloader/flash-1.bin" "$out/$name-abin.bin" "$out/emu-$app-flash-srf.bin" "$app" "$out/emu-flash.bin" "$root/work/fw/c87_keyboard_0113.bin" <<'PY'
import struct, sys, zlib
dump = bytearray(open(sys.argv[1], "rb").read())
image = open(sys.argv[2], "rb").read()
dump[0x2000:0x2000 + len(image)] = image
if sys.argv[4] == "rmk":
    rmk_flash = open(sys.argv[5], "rb").read()
    dump[0x70000:0x78000] = rmk_flash[0x70000:0x78000]
# Build a valid v1 C87A Asset Partition in Bank B (0x78000..0xED000) and keep 0xED000..0xEE000 erased.
fw = open(sys.argv[6], "rb").read()
def fw_slice(addr, n):
    off = addr - 0x13002000
    return fw[off:off + n]
lighting = (
    fw_slice(0x13048420, 768) + fw_slice(0x13048964, 128) + fw_slice(0x13048720, 102)
    + fw_slice(0x13048884, 102) + fw_slice(0x130489E4, 102) + fw_slice(0x13048CB8, 102)
    + fw_slice(0x13048B80, 108) + fw_slice(0x13048BEC, 204) + fw_slice(0x13048D20, 140)
)
assert len(lighting) == 1756
key_labels = fw_slice(0x13050BA8, 96 * 24)
assert len(key_labels) == 2304
# Slot 1: Mono blinking eyes (7 frames, 13-step order, MONO_GRADIENT)
eyes_data = fw_slice(0x13048E3C, 7 * 24)
eyes_order = struct.pack("<13H", *fw_slice(0x130452C4, 13))
# Slot 2: Rgb888 dinosaur (24 frames, converted BGR -> RGB)
dino_ptrs = struct.unpack("<24I", fw_slice(0x13048EE4, 96))
dino_data = bytearray()
for p in dino_ptrs:
    raw = fw_slice(p, 576)
    for i in range(0, 576, 3):
        dino_data.extend((raw[i + 2], raw[i + 1], raw[i]))
# Slot 3: Rgb888 code rain (30 frames, REACTIVE_SPEED)
rain_ptrs = struct.unpack("<30I", fw_slice(0x13048F44, 120))
rain_data = bytearray()
for p in rain_ptrs:
    raw = fw_slice(p, 576)
    for i in range(0, 576, 3):
        rain_data.extend((raw[i + 2], raw[i + 1], raw[i]))
# Slot 4: Rgb565 custom picture (from 0xFC000 in flash-1.bin)
custom_rgb565 = bytes(dump[0xFC000:0xFC180])
# Exercise per-frame delays_off (including a 0 ms entry on step 0 -> fallback to default_delay_ms = 120 ms).
eyes_delays = struct.pack("<13H", 0, *([120] * 12))
slots_spec = [
    (0, 0x01, 7, 120, eyes_data, eyes_order, eyes_delays),
    (2, 0x00, 24, 60, bytes(dino_data), b"", b""),
    (2, 0x02, 30, 140, bytes(rain_data), b"", b""),
    (1, 0x00, 1, 0, custom_rgb565, b"", b""),
]
buf = bytearray(64)
lighting_off = len(buf); buf.extend(lighting)
key_labels_off = len(buf); buf.extend(key_labels)
slots_off = len(buf)
slots_len = 4 + len(slots_spec) * 24
buf.extend(struct.pack("<B3x", len(slots_spec)))
buf.extend(b"\x00" * (len(slots_spec) * 24))
for i, (enc, fl, fc, dms, fdata, f_ord, f_del) in enumerate(slots_spec):
    data_off = len(buf); buf.extend(fdata)
    order_off = len(buf) if f_ord else 0; buf.extend(f_ord)
    delays_off = len(buf) if f_del else 0; buf.extend(f_del)
    desc = struct.pack("<BBHIHHII4x", enc, fl, fc, data_off, dms, len(f_ord) // 2, delays_off, order_off)
    pos = slots_off + 4 + i * 24
    buf[pos:pos + 24] = desc
total_len = len(buf)
assert total_len <= 0x75000
pcrc = zlib.crc32(buf[64:]) & 0xFFFFFFFF
hdr = struct.pack("<4sHHIIIIIIII20x", b"C87A", 1, 0, total_len, pcrc, lighting_off, len(lighting), key_labels_off, len(key_labels), slots_off, slots_len)
buf[0:60] = hdr
buf[60:64] = struct.pack("<I", zlib.crc32(hdr) & 0xFFFFFFFF)
dump[0x78000:0xEE000] = b"\xff" * 0x76000
dump[0x78000:0x78000 + total_len] = buf
# Erase legacy 0xFC000..0x100000 to verify M4 reads Display Slots exclusively from Bank B Asset Partition.
dump[0xFC000:0x100000] = b"\xff" * 0x4000
open(sys.argv[3], "wb").write(dump)
PY
    kscan_ev="120000:+0x12,180000:-0x12,220000:+0x1C,225000:-0x1C,226000:+0x1C,300000:-0x1C,350000:+0x1F,400000:-0x1F,560000:+0x23,600000:-0x23"
    bounce_ev="120000:+0x12,121000:-0x12,122000:+0x12!,200000:+0x1F,250000:-0x1F,300000:-0x12"
    if [[ "$app" == rmk ]]; then
      srf_off="2500000-4500000"; srf_d1=4800000; srf_d2=5000000; srf_d3=5150000; srf_d4=5300000
      srf_poke3=115000000; srf_max=120000000
      # The pokes count instructions (20 per us of the block's model), the key changes run from the block's enable
      # (14.3 M instructions in M4 0.10; 16.6 M in M4 0.18 under opt-level = "z"; ~18.4 M with Bank B Asset Partition
      # CRC-32 validation): the log poke after the enable, `scan gpio` after key 0x1F's release (400 ms), `scan hw`
      # before key 0x23 (560 ms).
      kscan_p1=19800000; kscan_p3=27800000; kscan_p5=28800000; kscan_max=34800000; bounce_max=32800000
      led_poke=23500000; led_max=26000000
    else
      srf_off="1500000-3500000"; srf_d1=3800000; srf_d2=4000000; srf_d3=4150000; srf_d4=4300000
      srf_poke3=95000000; srf_max=100000000
      kscan_p1=2000000; kscan_p3=10000000; kscan_p5=11000000; kscan_max=14000000; bounce_max=12000000
      led_poke=2000000; led_max=4000000
    fi
    emu_local_radio() {
      local sym radio
      sym=$(awk '$4 == "SRF_SELFTEST" { print $1 }' "$out/$name.nm")
      radio=b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0200200,a0208000-a0208020
      radio+=,b0700028-b070002c,b070002c-b0700030
      "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
        --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
        --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
        --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFDFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
        --no-answer b0200000-b0202000,b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0210000,b0700028-b0700030 \
        --read-seq b40400a0:9:0xda8 --read-seq b40400cc:3:0x8 --read-seq b4040264:5:0x3 --time-scale 1 \
        --srf-time-scale 0.05 --srf-host --srf-host-fw 105 --srf-host-off "$srf_off" --poke "0x$sym=1@1000000" \
        --srf-host-data "$srf_d1:02aa30000020000000000000" --srf-host-data "$srf_d2:02aa10000020000000000000" \
        --srf-host-data "$srf_d3:02aa30000020000000000000" --srf-host-data "$srf_d4:02aa11000020000000000000" \
        --poke "0x$sym=3@$srf_poke3" --kscan "" --trace "$radio" --log --idle-blocks 20000000 --max-insns "$srf_max" > "$out/emu-$app-srf.txt"
      python3 - "$out/emu-$app-srf.txt" <<'PY' || { echo "radio link check FAILED (see $out/emu-$app-srf.txt)" >&2; exit 1; }
import re
import sys

lines = open(sys.argv[1]).read().splitlines()
log = [l.strip()[5:] for l in lines if l.startswith("  log: ") and ("radio" in l or "srf" in l)]
count = lambda pattern, line: int(re.search(pattern, line).group(1))
first = lambda prefix, after=0: next((i for i, l in enumerate(log) if i >= after and l.startswith(prefix)), None)
connected, lost = first("radio: connected"), first("radio: link lost")
again = first("radio: connected", (lost or 0) + 1)
later = max((i for i, l in enumerate(log) if again is not None and i > again and l.startswith("srf selftest: connects 2")),
            default=None)
if None in (connected, lost, again, later):
    sys.exit("\n".join(log) + "\nradio link: missing connect, link loss, reconnect or events after it")
ok, between = count(r"events (\d+) ok", log[lost]), count(r"(\d+) between", log[lost])
failed, lat = count(r"(\d+) failed", log[lost]), count(r"latency mean (\d+) us", log[lost])
after = count(r"events (\d+) ok", log[later]) - ok
if ok < 8 or between < 4 or after < 1:
    sys.exit("\n".join(log) + f"\nradio link: {ok} events and {between} reports between events before the loss, "
             f"{after} events after the reconnect")
types = next((l for l in lines if l.startswith("srf host payload types")), "")
consumer = int(m.group(1)) if (m := re.search(r"0x0e (\d+)", types)) else 0
closed = first("radio: closed, disconnect answered", later)
slept = int(m.group(1)) if (m := re.search(r"sleeping until mtimecmp: (\d+) instructions", "\n".join(lines))) else 0
if consumer < 2 or first("output: USB (self-test)") is None or closed is None or slept == 0:
    sys.exit("\n".join(log) + f"\n{types}\nradio link: {consumer} consumer reports accepted (at least 2), output to "
             "USB with the disconnect request answered: " + ("yes" if closed is not None else "no") +
             f", {slept} instructions slept in wfi (more than 0)")
vendor = next((l for l in lines if l.startswith("srf host vendor replies: ")), "").split(": ", 1)[-1]
pad22 = " ".join(["00"] * 22)
want = (f"aa 30 00 00 20 00 00 0f 00 00 {pad22} | aa 10 00 00 20 00 00 55 00 00 {pad22} | "
        f"aa 30 00 00 20 00 00 55 64 02 {pad22} | aa 11 00 00 20 00 00 55 00 00 {pad22}")
if vendor != want:
    sys.exit(f"radio link: vendor replies\n  got  {vendor}\n  want {want}")
m = re.search(r"^srf host 1\.05: (\d+) packets dropped by the aborted flag.*?(\d+) answered packets followed one(?:, "
              r"(\d+) to (\d+) us after it \(mean (\d+) us\))?", "\n".join(lines), re.M)
if not m or int(m.group(1)) < 8 or m.group(5) is None or int(m.group(5)) >= 150:
    sys.exit("radio link: the lead did not take the dropped packet: "
             + (m.group(0) if m else "no 'srf host 1.05' summary"))
print(f"radio link: connected; {ok} events answered and {between} test reports answered between events before the "
      f"dongle went deaf (queue to answer: mean {lat} us emulated); link lost after {failed} failed events, connected "
      f"again, {after} more events answered; {consumer} consumer reports accepted; vendor requests answered (refused "
      f"outside a session, battery 100 % full within one); output back to USB, disconnect answered; {slept} "
      f"instructions slept in wfi; {m.group(1)} packets dropped by dongle 1.05's flag, the next answered one "
      f"{m.group(3)}-{m.group(4)} us later (the lead)")
PY
    awk '/ W 0xa0200008 = 0x00000002/ { exit } { print }' "$out/emu-$app-srf.txt" > "$out/emu-$app-radio.txt"
    if [[ -f "$root/work/emu-vendor/kbd-113-bankA.bin" ]]; then
      "$root/work/venv/bin/python" "$root/tools/compare-radio.py" keyboard "$out/emu-$app-radio.txt" \
        "$root/work/emu-vendor/kbd-113-bankA.bin"
    fi
    }
    emu_local_kscan() {
    local sym
    sym=$(awk '$4 == "SCAN_SELFTEST" { print $1 }' "$out/$name.nm")
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
      --no-answer b0200000-b0202000,b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0210000,b0700028-b0700030 \
      --read-seq b40400a0:9:0xda8 --read-seq b40400cc:3:0x8 --read-seq b4040264:5:0x3 --time-scale 1 \
      --srf-time-scale 0.05 --srf-host --poke "0x$sym=1@$kscan_p1" --poke "0x$sym=3@$kscan_p3" --poke "0x$sym=5@$kscan_p5" \
      --kscan "$kscan_ev" \
      --trace b0800000-b0802000,b0730100-b07301b4,b0900000-b09000b4,b0910000-b09100b4,b0700010-b0700014,b06000e8-b06000ec,b020000c-b0200010 \
      --log --idle-blocks 20000000 --max-insns "$kscan_max" > "$out/emu-$app-kscan.txt"
    python3 - "$out/emu-$app-kscan.txt" <<'PY' || { echo "kscan check FAILED (see $out/emu-$app-kscan.txt)" >&2; exit 1; }
import re
import sys

text = open(sys.argv[1]).read()
keys = re.findall(r"log: key \((\d+),(\d+)\) (down|up)", text)
want = [("1", "2", "down"), ("1", "2", "up"), ("1", "12", "down"), ("1", "12", "up"), ("1", "15", "down"),
        ("1", "15", "up"), ("2", "3", "down"), ("2", "3", "up")]
m = re.search(r"kscan: (\d+) events delivered, (\d+) key changes while the block was off, (\d+) not reached; (\d+) idle "
              r"sleeps ended by interrupt 45", text)
if keys != want or not m or m.group(2, 3) != ("0", "0") or int(m.group(4)) < 1:
    sys.exit(f"kscan: key events {keys}, expected {want}; model: {m.group(0) if m else 'no summary'}")
writes = [(int(t), int(a, 16), int(v, 16)) for t, a, v in
          re.findall(r"^\s*(\d+)  pc 0x[0-9a-f]+  W (0x[0-9a-f]+) = (0x[0-9a-f]+)", text, re.M)]
pokes = {int(v, 16): int(t) for t, v in re.findall(r"^\s*(\d+)  poke 0x[0-9a-f]+ = (0x[0-9a-f]+)$", text, re.M)}
enables = [t for t, a, v in writes if a == 0xB0800028 and v & 1]
back, again = pokes[3], pokes[5]
switches = re.findall(r"log: scan: (hw|gpio)", text)
if not enables or enables[0] >= pokes[1] or switches != ["hw", "gpio", "hw"]:
    sys.exit(f"kscan: block enables at {enables} (the first must come before the log poke at {pokes[1]}, by itself); "
             f"logged switches {switches}, expected hw, gpio, hw")
enable, enable2 = enables[0], next((t for t in enables if t > again), None)
pads = lambda upto: {a: v for t, a, v in writes if 0xB0730100 <= a < 0xB07301B4 and t < upto}
gpio = lambda lo, hi: sum(1 for t, a, v in writes if a == 0xB020000C and lo < t < hi)
# The pads as the GPIO scan had them: at its last column drive before the block's start-up.
last_scan = max(t for t, a, v in writes if a == 0xB020000C and t < enable)
before, restored = pads(last_scan + 1), pads(again)
if before != restored or gpio(enable, back) or not gpio(back, again):
    sys.exit(f"kscan: way back to GPIO: pads restored {before == restored}, column drives while the block scanned "
             f"{gpio(enable, back)}, after {gpio(back, again)}")
if enable2 is None or pads(enable + 1) != pads(enable2 + 1) or gpio(enable2, 1 << 62):
    sys.exit(f"kscan: block again: enabled {enable2 is not None}, pads as at start-up "
             f"{enable2 is not None and pads(enable + 1) == pads(enable2 + 1)}, column drives after it "
             f"{gpio(enable2 or 0, 1 << 62)}")
print(f"kscan: the block at start-up; {len(keys)} key events as scripted (a bounce filtered); {m.group(1)} events "
      f"delivered, {m.group(4)} idle sleeps ended by interrupt 45; no GPIO scan while the block scanned; back to GPIO "
      f"with the pads restored; the block again with the same pads")
PY
    if [[ -f "$root/work/emu-vendor/kbd-113-bankA.bin" ]]; then
      "$root/work/venv/bin/python" "$root/tools/compare-kscan.py" "$out/emu-$app-kscan.txt" \
        "$root/work/emu-vendor/kbd-113-bankA.bin"
    fi
    }
    emu_local_kscan_bounce() {
    local sym keys want
    sym=$(awk '$4 == "SCAN_SELFTEST" { print $1 }' "$out/$name.nm")
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
      --no-answer b0200000-b0202000,b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0210000,b0700028-b0700030 \
      --read-seq b40400a0:9:0xda8 --read-seq b40400cc:3:0x8 --read-seq b4040264:5:0x3 --time-scale 1 \
      --srf-time-scale 0.05 --srf-host --poke "0x$sym=1@$kscan_p1" --kscan-rows-period 10000 \
      --kscan "$bounce_ev" \
      --log --idle-blocks 20000000 --max-insns "$bounce_max" > "$out/emu-$app-kscan-bounce.txt"
    keys=$(grep -o "log: key ([0-9]*,[0-9]*) \(down\|up\)" "$out/emu-$app-kscan-bounce.txt" | tr '\n' ' ')
    want="log: key (1,2) down log: key (1,2) up log: key (1,15) down log: key (1,15) up log: key (1,2) down log: key (1,15) down log: key (1,15) up log: key (1,2) up "
    want="log: key (1,2) down log: key (1,15) down log: key (1,15) up log: key (1,2) up "
    [[ "$keys" == "$want" ]] || { echo "kscan lost-edge check FAILED: $keys" >&2; exit 1; }
    echo "kscan: a held key whose bounce ends without an event byte stays down until its release"
    }
    emu_local_flash_clock() {
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB0600080=0xA0000000 --set 0xA1000008=1 --set 0xA1000014=2 --set 0xA10000F0=1 \
      --read-seq b0600008:0:0x7 --read-seq b0600014:0:0x80113014 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
      --trace b0600080-b0600084,a1000008-a100000c,a1000014-a1000018,a10000f0-a10000f4 \
      --kscan "" --log --max-insns 3000000 > "$out/emu-$app-clock.txt"
    python3 - "$out/emu-$app-clock.txt" <<'PY' || { echo "flash clock check FAILED (see $out/emu-$app-clock.txt)" >&2; exit 1; }
import re
import sys

text = open(sys.argv[1]).read()
writes = [(int(a, 16), int(v, 16)) for a, v in re.findall(r"^\s*\d+  pc 0x[0-9a-f]+  W (0x[0-9a-f]+) = (0x[0-9a-f]+)", text, re.M)]
state = {0xB0600080: 0xA0000000, 0xA1000008: 1, 0xA1000014: 2, 0xA10000F0: 1}
for a, v in writes:
    if a == 0xB0600080 and state[0xA1000008]:
        sys.exit(f"flash clock: clock ID 6 written ({v:#x}) while the controller was enabled")
    state[a] = v
want = {0xB0600080: 0x90C0C001, 0xA1000008: 1, 0xA1000014: 2, 0xA10000F0: 2}
log = re.search(r"log: 160 MHz: .*", text)
if state != want or not log or "flash clock 160 MHz, rx delay 0x2" not in log.group(0):
    sys.exit(f"flash clock: end state { {hex(a): hex(v) for a, v in state.items()} }, expected "
             f"{ {hex(a): hex(v) for a, v in want.items()} }; {log.group(0) if log else 'no 160 MHz log line'}")
print("flash clock: clock ID 6 on the PLL (0x90c0c001) with the controller disabled, RX_SAMPLE_DLY 2, BAUDR 2, as fw 1.13")
PY
    }
    emu_local_fullspeed() {
    local deep slot
    local -a nodeep
    # The full-speed fallback (main.rs, `Request::FullSpeed`): with 160 MHz reached as above, the host resets the bus
    # at full speed (GINTSTS USBRST|ENUMDNE every 3001st read, DSTS enumeration speed 3).
    fullspeed() { "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" \
      --jedec 856014 --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB0600080=0xA0000000 --set 0xA1000008=1 --set 0xA1000014=2 --set 0xA10000F0=1 \
      --read-seq b0600008:0:0x7 --read-seq b0600014:0:0x80113014 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF \
      --read-seq b2000014:3000:0x3000 --set 0xB2000808=0x6 --kscan "" --log "$@"; }
    if [[ "$app" == m3 ]]; then
    # M3 must rebuild the session for full speed once and keep running it through the later resets. M3 0.23 instead
    # built the full-speed session a second time on a used driver state and panicked in `endpoint_in` (2026-11-17, at
    # a PC restart).
    fullspeed --max-insns 40000000 > "$out/emu-$app-fullspeed.txt"
    python3 - "$out/emu-$app-fullspeed.txt" "$out/$name.nm" <<'PY' || { echo "full-speed check FAILED (see $out/emu-$app-fullspeed.txt)" >&2; exit 1; }
import re
import sys

text = open(sys.argv[1]).read()
log = [l.strip()[5:] for l in text.splitlines() if l.startswith("  log: ")]
switch = next((i for i, l in enumerate(log) if l.startswith("full-speed link: reconnecting")), None)
resets = [l for l in log[(switch or 0) + 1:] if "usb: bus reset, full speed" in l]
reset_fn = next((int(a, 16), int(n, 16)) for a, n, t, s in (l.split() for l in open(sys.argv[2]) if l.count(" ") == 3)
                if s == "ctrl87_fw::soc::system_reset")
m = re.search(r"^stopped: .*last block (0x[0-9a-f]+)", text, re.M)
last = int(m.group(1), 16) if m else 0
in_reset = reset_fn[0] <= last < reset_fn[0] + reset_fn[1]
if switch is None or not resets or in_reset:
    sys.exit("\n".join(log) + f"\nfull speed: switch logged {switch is not None}, full-speed resets after it "
             f"{len(resets)}, ended in system_reset {in_reset}")
print(f"full speed: one switch to full-speed descriptors, then {len(resets)} more full-speed bus resets handled, no "
      "restart")
PY
    else
    # M4 (RMK's USB stack is built once): run 1 must log the restart and end in `soc::system_reset`; run 2, with the
    # request that run 1 leaves in `.noinit` (`usb::NEXT_START`: magic "FSLK" and its complement) preset, must offer
    # full speed only and keep running through the full-speed resets.
    # Auto deep sleep off (`app::power::DEEP_IDLE_S` = 0, after `.data` is copied): with the emulator skipping idle time,
    # 600 s pass before this host's first bus reset, and the keyboard would sleep first.
    deep=$(awk '$4 == "ctrl87_fw::app::power::DEEP_IDLE_S" { print $1 }' "$out/$name.nm")
    nodeep=(--poke "0x$deep=0@600000" --poke "$(printf '0x%x' $((0x$deep + 1)))=0@600000")
    fullspeed "${nodeep[@]}" --idle-blocks 20000000 --max-insns 90000000 > "$out/emu-$app-fullspeed.txt"
    slot=$(awk '$4 == "ctrl87_fw::usb::NEXT_START" { print $1 }' "$out/$name.nm")
    fullspeed "${nodeep[@]}" --idle-blocks 20000000 --max-insns 65000000 --set "0x$slot=0x46534C4B" \
      --set "$(printf '0x%x' $((0x$slot + 4)))=0xB9ACB3B4" > "$out/emu-$app-fullspeed-2.txt"
    python3 - "$out/emu-$app-fullspeed.txt" "$out/emu-$app-fullspeed-2.txt" "$out/$name.nm" <<'PY' || { echo "full-speed check FAILED (see $out/emu-$app-fullspeed*.txt)" >&2; exit 1; }
import re
import sys

reset_fn = next((int(a, 16), int(n, 16)) for a, n, t, s in (l.split() for l in open(sys.argv[3]) if l.count(" ") == 3)
                if s == "ctrl87_fw::soc::system_reset")


def run(path):
    text = open(path).read()
    log = [l.strip()[5:] for l in text.splitlines() if l.startswith("  log: ")]
    m = re.search(r"^stopped: .*last block (0x[0-9a-f]+)", text, re.M)
    last = int(m.group(1), 16) if m else 0
    resets = sum("usb: bus reset, full speed" in l for l in log)
    return log, resets, reset_fn[0] <= last < reset_fn[0] + reset_fn[1]


log1, resets1, in_reset1 = run(sys.argv[1])
log2, resets2, in_reset2 = run(sys.argv[2])
restart = any(l.startswith("full-speed link: restarting") for l in log1)
taken = any(l.startswith("160 MHz:") and l.endswith("USB full speed (the previous run found a full-speed link)")
            for l in log2)
if not (resets1 and restart and in_reset1 and taken and resets2 >= 2 and not in_reset2):
    sys.exit("\n".join(log1 + ["--"] + log2) + f"\nfull speed: run 1 resets {resets1}, restart logged {restart}, ended "
             f"in system_reset {in_reset1}; run 2 request taken {taken}, resets {resets2}, ended in system_reset "
             f"{in_reset2}")
print(f"full speed: a restart after the first full-speed bus reset, then full speed only with the request kept in "
      f".noinit: {resets2} full-speed bus resets handled, no restart")
PY
    fi
    }
    # The LED chain (src/led.rs, docs/hardware.md "LED chain and IODMA"): LED_SELFTEST = 1 sets LED 5 to 0x10 0x20
    # 0x30 and LED 280 to 1 2 3 and sends the frame. The IODMA registers must end as fw 1.13's start (`0x13029A98`)
    # leaves them, with our frame's SRAM offset and 1686 words, after the block reset (`0x13026B30`); pins 4 and 17
    # driven high; and the frame must hold 24 bytes per LED, G R B, MSB first, 0x0F for 1 and 0x03 for 0.
    led_sym=$(awk '$4 == "LED_SELFTEST" { print $1 }' "$out/$name.nm")
    led_frame=$(awk '$4 == "LED_FRAME" { print $1 }' "$out/$name.nm")
    emu_local_led() {
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
      --poke "0x$led_sym=1@$led_poke" --trace b0d00000-b0d02000,b0200018-b020001c \
      --kscan "" --dump "$led_frame:$(printf '%x' $((281 * 24)))" --dump-iodma --log --idle-blocks 20000000 --max-insns "$led_max" > "$out/emu-$app-led.txt"
    python3 - "$out/emu-$app-led.txt" "$led_frame" <<'PY' || { echo "LED check FAILED (see $out/emu-$app-led.txt)" >&2; exit 1; }
import re
import sys

text = open(sys.argv[1]).read()
frame_addr = int(sys.argv[2], 16)
writes = [(int(a, 16), int(v, 16)) for a, v in re.findall(r"^\s*\d+  pc 0x[0-9a-f]+  W (0x[0-9a-f]+) = (0x[0-9a-f]+)", text, re.M)]
iodma = {}
for a, v in writes:
    if 0xB0D00000 <= a < 0xB0D02000:
        iodma[a - 0xB0D00000] = v
want = {0x08: 8, 0x0C: 1, 0x10: 1, 0x14: 1686, 0x18: 3, 0x04: 1, 0x1004: 1, 0x1008: 0, 0x100C: 0x3F,
        0x1018: frame_addr & 0x0FFFFFFF, 0x101C: 1686, 0x1038: 0, 0x103C: 0x7FFF}
bad = {hex(k): (hex(iodma.get(k, -1)), hex(v)) for k, v in want.items() if iodma.get(k) != v}
high = [v for a, v in writes if a == 0xB0200018]
pins = all(any(v & 1 << p for v in high) for p in (4, 17))
m = re.search(r"^dump 0x[0-9a-f]+: (.*)$", text, re.M)
data = bytes.fromhex(m.group(1).replace(" ", "")) if m else b""

def led(rgb):
    r, g, b = rgb
    return bytes(0x0F if c & 0x80 >> i else 0x03 for c in (g, r, b) for i in range(8))

frames = {i: data[24 * i:24 * i + 24] for i in range(281)}
want_frame = {i: led((0, 0, 0)) for i in range(281)} | {5: led((0x10, 0x20, 0x30)), 280: led((1, 2, 3))}
wrong = [i for i in range(281) if frames.get(i) != want_frame[i]]
if bad or not pins or len(data) != 281 * 24 or wrong:
    sys.exit(f"LED: registers off from fw 1.13's start (got, want): {bad}; pins 4 and 17 high: {pins}; frame "
             f"{len(data)} bytes, LEDs with wrong bytes: {wrong[:10]}")
print("LED: IODMA start as fw 1.13 (1686 words from the frame; delay 3, as silicon needs), pins 4 and 17 high, frame G-R-B MSB first "
      "with 0x0F/0x03 per bit (LEDs 5 and 280 set, the rest dark)")
PY
    }
    emu_local_display_sel() {
      local sel="$1"
      "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
        --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
        --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
        --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
        --poke "0x$led_sym=$sel@$led_poke" --kscan "" --dump "$led_frame:$(printf '%x' $((281 * 24)))" --dump-iodma --log \
        --idle-blocks 20000000 --max-insns "$led_max" > "$out/emu-$app-display-$sel.txt"
    }
    emu_local_bankb_neg() {
      local case="$1"
      emu --flash "$out/emu-$app-bankb-$case.bin" > "$out/emu-$app-bankb-$case.txt" &&
        grep -q "log: assets: bank B unavailable" "$out/emu-$app-bankb-$case.txt" &&
        grep -q "log: lighting: no effect tables" "$out/emu-$app-bankb-$case.txt" ||
        { grep "assets:\|lighting:" "$out/emu-$app-bankb-$case.txt"; echo "bank B $case check FAILED" >&2; exit 1; }
    }
    emu_local_bankb_slotfallback() {
      emu --flash "$out/emu-$app-bankb-slotfallback.bin" > "$out/emu-$app-bankb-slotfallback.txt" &&
        grep -q "log: assets: bank B valid .*4 display slot(s)" "$out/emu-$app-bankb-slotfallback.txt" &&
        grep -q "log: lighting: effect tables loaded from bank B asset partition" "$out/emu-$app-bankb-slotfallback.txt" &&
        grep -q "log: display: off, slot 1 level 8 speed 2 colour rainbow, labels off (4 slot(s) in bank B)" "$out/emu-$app-bankb-slotfallback.txt" ||
        { grep "assets:\|lighting:\|display:" "$out/emu-$app-bankb-slotfallback.txt"; echo "bank B slot fallback check FAILED" >&2; exit 1; }
    }
    # Prepare the 5 negative/fallback Bank B images before launching all local emulator groups in parallel.
    python3 - "$out/emu-flash.bin" "$out/emu-$app-flash-srf.bin" "$out" "$app" <<'PY'
import struct, sys, zlib
base = bytearray(open(sys.argv[1], "rb").read())
srf = open(sys.argv[2], "rb").read()
base[0x78000:0xEE000] = srf[0x78000:0xEE000]
out, app = sys.argv[3], sys.argv[4]
# 1. Empty Bank B
f = bytearray(base); f[0x78000:0xED000] = b"\xff" * 0x75000
open(f"{out}/emu-{app}-bankb-empty.bin", "wb").write(f)
# 2. Payload CRC corrupted
f = bytearray(base); f[0x78040] ^= 0xFF
open(f"{out}/emu-{app}-bankb-badcrc.bin", "wb").write(f)
# 3. Truncated (length > 468 KiB)
f = bytearray(base)
f[0x78008:0x7800C] = struct.pack("<I", 0x75004)
f[0x7803C:0x78040] = struct.pack("<I", zlib.crc32(f[0x78000:0x7803C]) & 0xFFFFFFFF)
open(f"{out}/emu-{app}-bankb-badlen.bin", "wb").write(f)
# 4. Incompatible version (v2)
f = bytearray(base)
f[0x78004:0x78006] = struct.pack("<H", 2)
f[0x7803C:0x78040] = struct.pack("<I", zlib.crc32(f[0x78000:0x7803C]) & 0xFFFFFFFF)
open(f"{out}/emu-{app}-bankb-badver.bin", "wb").write(f)
# 5. Saved format-3 slot 50 with 4 valid slots -> fallback to slot 1
f = bytearray(base)
custom = b"\xff" * (3 * 84)
rec = b"C87L" + bytes([3, 0x0A, 3, 21, 1, 0, 3, 1, 3, 0, 0xAE, 0x82, 50, 0]) + custom
rec += struct.pack("<I", zlib.crc32(rec) & 0xFFFFFFFF)
f[0x6F000:0x6F000 + len(rec)] = rec
open(f"{out}/emu-{app}-bankb-slotfallback.bin", "wb").write(f)
PY
    for lg in "${local_groups[@]}"; do
      case "$lg" in
        radio) run_emu_group radio emu_local_radio ;;
        kscan)
          run_emu_group kscan emu_local_kscan
          run_emu_group kscan-bounce emu_local_kscan_bounce ;;
        flash-clock) run_emu_group flash-clock emu_local_flash_clock ;;
        fullspeed) run_emu_group fullspeed emu_local_fullspeed ;;
        led) run_emu_group led emu_local_led ;;
        display)
          run_local_display=1
          for sel in 3 5 7 9 11 13 15; do
            run_emu_group "display-$sel" emu_local_display_sel "$sel"
          done ;;
        bankb)
          run_local_bankb=1
          for case in empty badcrc badlen badver; do
            run_emu_group "bankb-$case" emu_local_bankb_neg "$case"
          done
          run_emu_group bankb-slotfallback emu_local_bankb_slotfallback ;;
      esac
    done
  fi
  if (( ${#emu_logs[@]} > 0 )); then
    wait_emu_groups || exit 1
  fi
  if (( run_local_display )); then
    python3 - "$out" "$app" "$root/work/fw/c87_keyboard_0113.bin" "$root/work/xloader/flash-1.bin" <<'PY' || { echo "display check FAILED (see $out/emu-$app-display-*.txt)" >&2; exit 1; }
import re
import sys

out, app, vendor, orig_flash_path = sys.argv[1:5]

def led(rgb):
    r, g, b = rgb
    return bytes(0x0F if c & 0x80 >> i else 0x03 for c in (g, r, b) for i in range(8))

# The 3 x 5 font drawn by hand: `M3` centred on rows 0-4, `0.20` on rows 6-10.
art = """
....#.#.###.....
....###...#.....
....###.###.....
....#.#...#.....
....#.#.###.....
................
###.....###.###.
#.#.......#.#.#.
#.#.....###.#.#.
#.#.....#...#.#.
###..#..###.###.
................
""".split()
text_rows = [sum(1 << c for c, ch in enumerate(row) if ch == "#") for row in art]
# The gauge drawn by hand: the antenna in columns 0-4, the battery in 6-15 with 6 columns filled, `85%` on rows 7-11.
art = """
#.#.#.#########.
.###..#######.##
..#...#######.##
..#...#######.##
..#...#########.
................
................
..###.###.#.#...
..#.#.#.....#...
..###.###..#....
..#.#...#.#.....
..###.###.#.#...
""".split()
gauge_rows = [sum(1 << c for c, ch in enumerate(row) if ch == "#") for row in art]
v = open(vendor, "rb").read()[0x4EBA8 + 17 * 24:0x4EBA8 + 18 * 24]
image_rows = [v[2 * r] | v[2 * r + 1] << 8 for r in range(12)]
for sel, rows, rgb, what in ((3, text_rows, (0x10, 0, 0), "text M3 / 0.20"), (5, image_rows, (0, 0x10, 0), "fw 1.13 image 17"),
                             (7, gauge_rows, (0, 0x10, 0), "battery gauge 85 %")):
    text = open(f"{out}/emu-{app}-display-{sel}.txt").read()
    m = re.search(r"^dump 0x[0-9a-f]+: (.*)$", text, re.M)
    data = bytes.fromhex(m.group(1).replace(" ", "")) if m else b""
    want = {i: led((0, 0, 0)) for i in range(281)}
    for r, bits in enumerate(rows):
        for c in range(16):
            if bits >> c & 1:
                want[89 + 16 * r + c] = led(rgb)
    wrong = [i for i in range(281) if data[24 * i:24 * i + 24] != want[i]]
    if len(data) != 281 * 24 or wrong or not any(rows):
        sys.exit(f"display: {what}: frame {len(data)} bytes, LEDs with wrong bytes: {wrong[:10]}")
    print(f"display: {what} on LEDs 89-280 as drawn, the rest dark")
import struct
def scaled(rgb):
    return led(tuple(min(((c * 80 * 256 + 127) // 255 + 128) >> 8, 0x50) for c in rgb))
def check_rgb(sel, frames, what):
    text = open(f"{out}/emu-{app}-display-{sel}.txt").read()
    m = re.search(r"^dump 0x[0-9a-f]+: (.*)$", text, re.M)
    data = bytes.fromhex(m.group(1).replace(" ", "")) if m else b""
    for n, px in enumerate(frames):
        want = [led((0, 0, 0))] * 89 + [scaled(p) for p in px]
        if len(data) == 281 * 24 and all(data[24 * i:24 * i + 24] == want[i] for i in range(281)) and any(map(any, px)):
            return print(f"display: {what} (frame {n}) on LEDs 89-280 at level 10, the rest dark")
    sys.exit(f"display: {what}: the frame matches none of the expected pictures")
fw = open(vendor, "rb").read()
ptrs = struct.unpack("<24I", fw[0x46EE4:0x46EE4 + 96])
dino = [[(fw[a + 3 * i + 2], fw[a + 3 * i + 1], fw[a + 3 * i]) for i in range(192)]
        for a in (p - 0x13002000 for p in ptrs)]
check_rgb(9, dino, "slot 2 (dinosaur Rgb888)")
orig_flash = open(orig_flash_path, "rb").read()
def rgb565(raw):
    vs = struct.unpack("<192H", raw)
    return [(v >> 8 & 0xF8, (v >> 5 << 2) & 0xFF, (v << 3) & 0xFF) for v in vs]
check_rgb(11, [rgb565(orig_flash[0xFC000:0xFC180])], "slot 4 (custom picture Rgb565 from Bank B Asset Partition)")
wheel = fw[0x46420:0x46420 + 768]
text13 = open(f"{out}/emu-{app}-display-13.txt").read()
m13 = re.search(r"^dump 0x[0-9a-f]+: (.*)$", text13, re.M)
data13 = bytes.fromhex(m13.group(1).replace(" ", "")) if m13 else b""
eyes_match = None
for f in range(7):
    eyes_raw = fw[0x46E3C + f * 24:0x46E3C + (f + 1) * 24]
    for phase in range(256):
        px = []
        for r in range(12):
            bits = eyes_raw[2 * r] | (eyes_raw[2 * r + 1] << 8)
            wi = (phase + r * 8) & 0xFF
            w = wheel[wi * 3:wi * 3 + 3]
            for c in range(16):
                px.append((w[0], w[1], w[2]) if (bits >> c) & 1 else (0, 0, 0))
        want = [led((0, 0, 0))] * 89 + [scaled(p) for p in px]
        if len(data13) == 281 * 24 and all(data13[24 * i:24 * i + 24] == want[i] for i in range(281)):
            eyes_match = (f, phase)
            break
    if eyes_match:
        break
if not eyes_match or eyes_match[0] == fw[0x432C4] or eyes_match[1] == 0:
    sys.exit(f"display: slot 1 (eyes Mono): unexpected match {eyes_match}")
print(f"display: slot 1 (eyes Mono + MONO_GRADIENT + order + 0ms delay fallback) (frame {eyes_match[0]}, phase {eyes_match[1]}) on LEDs 89-280 at level 4, the rest dark")
rain_ptrs = struct.unpack("<30I", fw[0x46F44:0x46F44 + 120])
rain = [[(fw[a + 3 * i + 2], fw[a + 3 * i + 1], fw[a + 3 * i]) for i in range(192)]
        for a in (p - 0x13002000 for p in rain_ptrs)]
check_rgb(15, rain, "slot 3 (code rain Rgb888, REACTIVE_SPEED)")
PY
  fi
  if (( run_local_bankb )); then
    echo "assets: empty, bad-CRC, bad-length, bad-version Bank B degrade gracefully; out-of-range slot 50 falls back to slot 1"
  fi
fi
sha256sum "$out/$name-abin.bin"
