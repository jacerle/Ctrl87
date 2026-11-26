#!/usr/bin/env bash
# Build one of the open firmware applications and wrap it into an ABIN image for bank A (docs/firmware-plan.md).
#   tools/build-firmware.sh [m3|rmk] [--all-sram]   # default m3 -> work/fwbuild/ctrl87-<app>[-sram]-abin.bin
#   tools/build-firmware.sh probe                   # the RAM probe -> work/fwbuild/ctrl87-probe.bin (raw, for
#                                                   # tools/xloader.py run; never written to flash)
# --all-sram links without the app's XIP patterns (link/sram), to compare the polling loop rate with the XIP build.
# Runs cargo and objcopy in the podman container of tools/rust-env.sh, then tools/check-xip.py (the code that must stay
# in SRAM does not reach the XIP part) and tools/abin.py on the host. If the flash
# backup work/xloader/flash-1.bin exists, it also checks that the bootloader would boot the image from bank A, and with
# a venv that has unicorn (work/venv), it runs tools/emu-firmware.py as a smoke test (trace in work/fwbuild/emu-<app>.txt);
# for rmk it also checks RMK's storage in the emulated flash: set-up, reading back, and the migration of a keymap
# record of M4 0.2/0.3; for m3 it checks the battery reading against the emulator's SAR ADC model, runs the 2.4 GHz
# link (src/srf.rs) in tools/emu-vendor.py against the modelled dongle, and compares M3's two SmartRF starts with the
# keyboard's vendor firmware if work/emu-vendor/kbd-113-bankA.bin exists.
set -euo pipefail

app="${1:-m3}"
case "$app" in
  m3) features=""; profile=release ;;
  rmk) features="--features rmk"; profile=release-rmk ;;
  probe) features=""; profile=release ;;
  *) echo "usage: $0 [m3|rmk|probe] [--all-sram]" >&2; exit 2 ;;
esac
all_sram=0
case "${2:-}" in
  "") ;;
  --all-sram) [[ "$app" != probe ]] || { echo "the probe always runs from SRAM" >&2; exit 2; }; all_sram=1 ;;
  *) echo "usage: $0 [m3|rmk|probe] [--all-sram]" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/work/fwbuild"
mkdir -p "$out"

# RMK 0.9.0 with firmware/patches/rmk-0.9.0.patch (firmware/Cargo.toml [patch.crates-io]): the published crate, checked
# against Cargo.lock's checksum, unpacked into work/rmk-0.9.0 with the patch applied; redone when the patch changes.
# Every app needs it, because cargo resolves the patch even when RMK is not built. `tar -m` gives the files the current
# time, so cargo rebuilds RMK after a new patch.
rmk_crate_sha=b6e673c9d3f508dfed96a3eba93de67b7b5ad3de8b48068fdeb73334b4de06ec
rmk_dir="$root/work/rmk-0.9.0"
rmk_patch="$root/firmware/patches/rmk-0.9.0.patch"
rmk_stamp="$(sha256sum "$rmk_patch" | cut -d' ' -f1)"
if [[ "$(cat "$rmk_dir/.ctrl87-patch" 2>/dev/null)" != "$rmk_stamp" ]]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  crate="$(ls "$root"/work/cargo/cache/*/rmk-0.9.0.crate 2>/dev/null | head -1 || true)"
  if [[ -z "$crate" ]]; then
    crate="$tmp/rmk-0.9.0.crate"
    curl -sSfL -o "$crate" https://static.crates.io/crates/rmk/rmk-0.9.0.crate
  fi
  echo "$rmk_crate_sha  $crate" | sha256sum -c --quiet
  tar -m -xzf "$crate" -C "$tmp"
  (cd "$tmp/rmk-0.9.0" && git apply "$rmk_patch")
  rm -rf "$rmk_dir"
  mv "$tmp/rmk-0.9.0" "$rmk_dir"
  echo "$rmk_stamp" > "$rmk_dir/.ctrl87-patch"
  echo "work/rmk-0.9.0: RMK 0.9.0 with firmware/patches/rmk-0.9.0.patch"
fi
bin="ctrl87-$app"
name="$bin"
[[ $all_sram == 1 ]] && name="$bin-sram"
elf=target/riscv32imafc-unknown-none-elf/$profile/$bin

"$root/tools/rust-env.sh" bash -ec "
  CTRL87_ALL_SRAM=$all_sram cargo build --profile $profile --bin $bin $features
  llvm-objcopy -O binary -j .text -j .rodata -j .data -j .xip $elf /src/work/fwbuild/$name.bin
  llvm-nm $elf | awk '\$3 == \"_image_end_load\" { print \$1 }' > /src/work/fwbuild/$name.copy_end
  llvm-nm -S -C -n --defined-only $elf > /src/work/fwbuild/$name.nm
  llvm-nm $elf | awk '\$3 == \"_entry\" { print \$1 }' > /src/work/fwbuild/$name.entry
  llvm-nm $elf | awk '\$3 == \"_trap\" { print \$1 }' > /src/work/fwbuild/$name.trap
  llvm-nm $elf | awk '\$3 == \"__bss_end\" { print \$1 }' > /src/work/fwbuild/$name.bss_end
  llvm-size -A $elf | awk '\$1 ~ /^\\.(xip|text|rodata|data|bss)\$/ { printf \"%s %d  \", \$1, \$2 } END { print \"\" }'
  llvm-objdump -d --no-show-raw-insn $elf > /src/work/fwbuild/$name.asm
"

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
require=()
[[ "$app" == rmk ]] && require=(--require "<ctrl87_fw::xip::Hot<.*> as core::future::future::Future>::poll")
python3 "$root/tools/check-xip.py" "$out/$name.asm" "$out/$name.nm" "${require[@]}"
python3 "$root/tools/abin.py" wrap "$out/$name.bin" "$out/$name-abin.bin" --entry "$entry" --boot-ver 2 \
  --copy-end "0x$(cat "$out/$name.copy_end")"
if [[ -f "$root/work/xloader/flash-1.bin" ]]; then
  python3 "$root/tools/abin.py" select "$root/work/xloader/flash-1.bin" --bank-a "$out/$name-abin.bin"
fi
if [[ -x "$root/work/venv/bin/python" ]] && "$root/work/venv/bin/python" -c 'import unicorn' 2>/dev/null; then
  "$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name-abin.bin" --trap "0x$(cat "$out/$name.trap")" \
    --bss-end "0x$(cat "$out/$name.bss_end")" --max-insns 400000000 --log --flash-out "$out/emu-flash.bin" > "$out/emu-$app.txt" || { tail -40 "$out/emu-$app.txt"; echo "emulator smoke test FAILED" >&2; exit 1; }
  grep -E "^deepest|settled" "$out/emu-$app.txt"
  if [[ "$app" == m3 ]]; then
    # The battery history's first entry (src/bin/m3/battery.rs, at the first pass of the polling loop) against the SAR
    # model of emu-firmware.py (battery code 2230, calibration codes 3900 and 200; no eFuse model, so Vref = 1800 mV):
    # gain (3931 - 164) * 2048 / (3900 - 200) = 2085, offset round(164 * 2048 / 2085 - 200) = -39, battery code
    # (2230 - 39) * 2085 / 2048 = 2230, so (2230 + 2230) * 1800 >> 11 = 3919 mV. The model's first conversion of each
    # run reads 0x800 and the input number sits in bits 15:12, so the result also shows that the first sample is
    # dropped and only bits 11:0 are used.
    want="log: battery: 3919 mV (4 of 4 readings), history started; vref 1800 mV (eFuse read failed: trim 0), "
    want+="calibration gain 2085/2048 offset -39 (means 3900 and 200, expected 3931 and 164)"
    grep -E "^sar:|log: battery" "$out/emu-$app.txt"
    grep -qF "$want" "$out/emu-$app.txt" || { echo "battery reading check FAILED" >&2; exit 1; }
  fi
  if [[ "$app" == m3 ]]; then
    # The crash record (src/crash.rs) across emulated resets, the SRAM's `.noinit` carried from one run to the next:
    # run 1 (no record: power-on) traps on purpose (CRASH_SELFTEST = 1, the illegal instruction in crash::test_trap);
    # the trap handler must record it and request a reset. Run 2 must report the trap with its mepc inside
    # crash::test_trap, then panics on purpose (CRASH_SELFTEST = 2) and must request a reset too. Run 3 must report the
    # panic and an alert of 2, start the watchdog (the model's counter runs), and start an LED frame: the restart
    # picture (`RST` / `PANC`, M3 0.23's screen.rs) through the IODMA block.
    emu() { "$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name-abin.bin" \
      --trap "0x$(cat "$out/$name.trap")" --max-insns 400000000 --log "$@"; }
    sym=$(awk '$4 == "CRASH_SELFTEST" { print $1 }' "$out/$name.nm")
    emu --allow-trap --expect-reset --poke "0x$sym=1" --noinit-out "$out/emu-crash-1.bin" > "$out/emu-$app-crash-1.txt" ||
      { tail -20 "$out/emu-$app-crash-1.txt"; echo "crash check FAILED: no reset after the trap" >&2; exit 1; }
    emu --allow-trap --expect-reset --poke "0x$sym=2" --noinit-in "$out/emu-crash-1.bin" \
      --noinit-out "$out/emu-crash-2.bin" > "$out/emu-$app-crash-2.txt" ||
      { tail -20 "$out/emu-$app-crash-2.txt"; echo "crash check FAILED: no reset after the panic" >&2; exit 1; }
    emu --noinit-in "$out/emu-crash-2.bin" > "$out/emu-$app-crash-3.txt" ||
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
    # Low battery (M3 0.23's screen.rs): on battery (charger pin 2 reads low) with a battery code of 2050 (about 3600
    # mV, 6 %), the first history entry must switch the red low gauge on (its log line) and an LED frame must start;
    # with the default code (about 3920 mV, 76 %) and USB power neither.
    emu --gpio-low 2 --sar-battery 2050 > "$out/emu-$app-low.txt" ||
      { tail -20 "$out/emu-$app-low.txt"; echo "low battery check FAILED: the run did not settle" >&2; exit 1; }
    grep -q "log: battery low ([0-9]* %): the red gauge stays on the display" "$out/emu-$app-low.txt" &&
      grep -q "write 0xb0d00004 = 0x00000001" "$out/emu-$app-low.txt" &&
      ! grep -q "log: battery low" "$out/emu-$app.txt" ||
      { grep "log: battery" "$out/emu-$app-low.txt"; echo "low battery check FAILED" >&2; exit 1; }
    echo "low battery: the red gauge goes on at $(grep -o 'battery low ([0-9]* %)' "$out/emu-$app-low.txt") on battery"
    # The stored cell reading (M3 0.36's battery.rs): the smoke test above ran with USB power from an erased flash, so
    # nothing may be stored. On battery the first history entry must store its reading as record 1 at 0x6E000 (magic,
    # mV, zero, zlib's CRC-32; the rest of the sector erased), and a start with USB power from that flash must read
    # it back and store nothing.
    grep -q "log: battery: no stored cell reading (0 of 256 slots used, 0x6e000)" "$out/emu-$app.txt" &&
      ! grep -q "cell reading [0-9]* mV stored" "$out/emu-$app.txt" ||
      { grep "log: battery" "$out/emu-$app.txt"; echo "stored cell check FAILED: the first start" >&2; exit 1; }
    emu --gpio-low 2 --flash-out "$out/emu-flash-battery.bin" > "$out/emu-$app-battery-1.txt" &&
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
    # The lighting (M3 0.25's backlight.rs, format 2 since 0.27): the smoke test above started from an erased flash,
    # so the settings sector must be reported empty and nothing lit (no LED frame). BACKLIGHT_SELFTEST = 1 turns the
    # keys on in the custom mode at level 3 with LED 5 in 0xFF 0x80 0x00 and saves at once: the settings sector
    # (0x6F000) must then hold exactly one format-2 record (zlib's CRC-32), and a start from that flash must read it
    # back and light the chain. A record of 0.25/0.26 (format 1, level 5) must be read as the custom mode at level 5.
    grep -q "log: backlight: settings sector 0x6f000 empty: defaults (off)" "$out/emu-$app.txt" &&
      ! grep -q "write 0xb0d00004 = 0x00000001" "$out/emu-$app.txt" ||
      { grep "backlight\|b0d00004" "$out/emu-$app.txt"; echo "backlight check FAILED: not off at the first start" >&2; exit 1; }
    sym=$(awk '$4 == "BACKLIGHT_SELFTEST" { print $1 }' "$out/$name.nm")
    emu --poke "0x$sym=1" --flash-out "$out/emu-flash-backlight.bin" > "$out/emu-$app-backlight-1.txt" &&
      grep -q "log: backlight: saved (record 1 of 8, " "$out/emu-$app-backlight-1.txt" ||
      { grep "backlight" "$out/emu-$app-backlight-1.txt"; echo "backlight check FAILED: no save" >&2; exit 1; }
    emu --flash "$out/emu-flash-backlight.bin" > "$out/emu-$app-backlight-2.txt" &&
      grep -q "log: backlight: record 1 of 8 (format 2) in the settings sector 0x6f000: keys on, mode custom level 3" \
        "$out/emu-$app-backlight-2.txt" &&
      grep -q "write 0xb0d00004 = 0x00000001" "$out/emu-$app-backlight-2.txt" ||
      { grep "backlight" "$out/emu-$app-backlight-2.txt"; echo "backlight check FAILED: not read back" >&2; exit 1; }
    python3 - "$out/emu-flash-backlight.bin" "$out/emu-flash-backlight-v1.bin" <<'PY' || { echo "backlight check FAILED: the record" >&2; exit 1; }
import sys, zlib

f = open(sys.argv[1], "rb").read()
rec = f[0x6F000:0x6F000 + 16 + 3 * 84 + 4]
custom = [bytes([0xFF, 0x80, 0x00]) if i == 0 else b"\xff\xff\xff" for i in range(84)]
# Keys on and rainbow, logo off and rainbow; keys level 3, mode 21 (custom), speed 1, colour 0; logo 3, 1, 3, 0; the
# display's defaults (0.35, dotmatrix::packed: off, mode 1, level 2, rainbow, speed 2, colour 0, labels off) = 0x82A2.
want = b"C87L" + bytes([2, 0x0B, 3, 21, 1, 0, 3, 1, 3, 0, 0xA2, 0x82]) + b"".join(custom)
want += zlib.crc32(want).to_bytes(4, "little")
rest = f[0x6F000 + 0x200:0x70000]
if rec != want or rest != b"\xff" * len(rest):
    sys.exit(f"backlight: record {rec[:24].hex()}... differs, or more than one slot used")
# A format-1 record as 0.25/0.26 wrote it: level 5, LED 5 orange, the rest white.
old = bytearray(b"\xff" * 0x100000)
v1 = b"C87L" + bytes([1, 5, 0, 0]) + b"".join(bytes([0xFF, 0x80, 0x00]) if i == 5 else b"\xff\xff\xff" for i in range(89))
v1 += zlib.crc32(v1).to_bytes(4, "little")
old[0x6F000:0x6F000 + len(v1)] = v1
open(sys.argv[2], "wb").write(old)
print("backlight: off at the first start; the custom mode with LED 5's colour saved as a format-2 record at 0x6f000 "
      "(CRC-32 ok), read back at the next start and lit")
PY
    emu --flash "$out/emu-flash-backlight-v1.bin" > "$out/emu-$app-backlight-v1.txt" &&
      grep -q "log: backlight: record 1 of 8 (format 1) in the settings sector 0x6f000: keys on, mode custom level 5" \
        "$out/emu-$app-backlight-v1.txt" &&
      grep -q "write 0xb0d00004 = 0x00000001" "$out/emu-$app-backlight-v1.txt" ||
      { grep "backlight" "$out/emu-$app-backlight-v1.txt"; echo "backlight check FAILED: format 1 not read" >&2; exit 1; }
    echo "backlight: a format-1 record (0.25/0.26) is read as the custom mode at its level"
    # The tilt motor (M3 0.32's tilt.rs, ctrl87_fw::motor): the smoke test must never drive the motor's enables (pins 40
    # and 43: GPIO port 1 bits 8 and 11, drive-high register 0xB0201018), and must find no position kept from before
    # (the emulated SRAM starts zeroed). TILT_SELFTEST = 1 runs the motor up for 2 ms as its button would: both enables
    # high, then PWM channel 1 (0xB0102000) with fw 1.13's period and compare at a 24 MHz input (24, 21) and pin 41 on
    # its function (pinmux 0x19: extended code 0x11); the limit must stop it by itself: pin 41 low (bit 9 of the
    # drive-low register 0xB020101C) and back on GPIO (function 3), then both enables low, and the run logged.
    ! grep -qE "write 0xb0201018 = 0x00000(100|800)" "$out/emu-$app.txt" &&
      grep -qF "log: tilt: position 0-100 % (not known: no record from before)" "$out/emu-$app.txt" ||
      { grep "tilt" "$out/emu-$app.txt"; echo "tilt check FAILED: an enable driven high, or a position at the start" >&2; exit 1; }
    sym=$(awk '$4 == "TILT_SELFTEST" { print $1 }' "$out/$name.nm")
    emu --poke "0x$sym=1" > "$out/emu-$app-tilt.txt" ||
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
  fi
  if [[ "$app" == m3 && -f "$root/work/xloader/flash-1.bin" ]]; then
    # The SmartRF device role against the modelled dongle (emu-vendor.py --srf-host): M3 in bank A of a copy of the
    # keyboard's flash dump (the vendor's KV store there holds the pairing record), so M3 starts the radio as its key
    # output at start-up; the self-test poked on (SRF_SELFTEST = 1) adds test reports between connection events
    # (keyboard and consumer), and 3 at the end switches the output back to USB as Fn+5 does (releases, disconnect
    # request). The engine timer runs 0.05 us per instruction: the polling loop takes about 780 emulated instructions
    # per pass and about 36 us on silicon (28 000 passes/s at 160 MHz), so M3's own delays around the radio come out as
    # on the keyboard; the modelled dongle (dongle 1.05's link layer, --srf-host-fw 105) checks channel and timing and
    # drops the first packet after each of its events (1.05's aborted-reception flag), which M3's lead (src/srf.rs)
    # must take, so that each event's first try is answered. The dongle goes deaf from 1.5 s to 3.5 s, so the
    # link must be lost and connected again. After the reconnect the dongle passes the host's vendor requests on its
    # interface 1 (--srf-host-data, docs/hardware.md "Battery status to the host"): the battery query outside a session
    # (refused), then start, query, end; M3 must answer each like fw 1.13 (srf host vendor replies).
    # GINTSTS (0xB2000014) reads 0: the plain-memory model cannot clear its write-1-to-clear bits, so USB events would
    # repeat for ever and starve the polling loop. The GPIO inputs read high (no key pressed: Esc held would enter the
    # ROM loader; pin 2, USB power), except pin 25 (the charger reports full), so the battery query has an answer
    # without a battery reading (the ADC has no model here): 100 %, full.
    python3 - "$root/work/xloader/flash-1.bin" "$out/$name-abin.bin" "$out/emu-$app-flash-srf.bin" <<'PY'
import sys
dump = bytearray(open(sys.argv[1], "rb").read())
image = open(sys.argv[2], "rb").read()
dump[0x2000:0x2000 + len(image)] = image
open(sys.argv[3], "wb").write(dump)
PY
    sym=$(awk '$4 == "SRF_SELFTEST" { print $1 }' "$out/$name.nm")
    radio=b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0200200,a0208000-a0208020
    radio+=,b0700028-b070002c,b070002c-b0700030
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFDFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
      --no-answer b0200000-b0202000,b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0210000,b0700028-b0700030 \
      --read-seq b40400a0:9:0xda8 --read-seq b40400cc:3:0x8 --read-seq b4040264:5:0x3 --time-scale 1 \
      --srf-time-scale 0.05 --srf-host --srf-host-fw 105 --srf-host-off 1500000-3500000 --poke "0x$sym=1@1000000" \
      --srf-host-data 3800000:02aa30000020000000000000 --srf-host-data 4000000:02aa10000020000000000000 \
      --srf-host-data 4150000:02aa30000020000000000000 --srf-host-data 4300000:02aa11000020000000000000 \
      --poke "0x$sym=3@95000000" --kscan "" --trace "$radio" --log --max-insns 100000000 > "$out/emu-$app-srf.txt"
    # M3's own counters (console log ring): connected; before the dongle went deaf at least 8 events answered and at
    # least 4 test reports answered between events (the counters in the link-lost line); the link lost and connected
    # again; events answered after that; at least 2 consumer reports (`12 0E`, press and release) accepted by the
    # modelled dongle; the output switched back to USB with the disconnect request answered; the idle sleep (power.rs,
    # on in the self-test: USB is never configured there) slept in `wfi` until mtimecmp; the four vendor replies. The
    # lead: at least 8 packets dropped by the modelled dongle's flag, and the packets answered after one came on average
    # less than 150 us after it (the lead's first try; a retry after the 200 us receive window comes later).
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
want = ("aa 30 00 00 20 00 00 0f 00 00 | aa 10 00 00 20 00 00 55 00 00 | aa 30 00 00 20 00 00 55 64 02 | "
        "aa 11 00 00 20 00 00 55 00 00")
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
    # The key-scan block (src/kscan.rs; M3's scan mode after a reset since 0.18) against emu-vendor.py's model of it
    # (--kscan; the radio connected to the modelled dongle as above, so the idle sleep runs). M3 must switch to the
    # block at start-up by itself; SCAN_SELFTEST = 1 then turns the key event log on. After the block's first enable
    # (times in us of the engine timer, 20 instructions each; the enable comes at about 69 ms, the log at 100 ms), three
    # keys in kscan columns 2, 11 and 8 (key-index columns 2, 12 and 15: the vendor's column table), the second with a
    # 1 ms bounce on its release. M3's log must show each key down and up once, in order, and at least one idle sleep
    # must have been ended by interrupt 45. No column may be driven by GPIO while the block scans. SCAN_SELFTEST = 3
    # then asks for the GPIO scan (`scan gpio`): logged, the 23 pad registers back to their values before the block,
    # and the GPIO scan running again. SCAN_SELFTEST = 5 asks for the block again (`scan hw`): enabled again with the
    # same pads as the first time, no GPIO scan after it, and a fourth key (kscan column 3 in row 2) down and up. Then
    # the block's set-up at start-up is compared with fw 1.13's.
    sym=$(awk '$4 == "SCAN_SELFTEST" { print $1 }' "$out/$name.nm")
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
      --no-answer b0200000-b0202000,b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0210000,b0700028-b0700030 \
      --read-seq b40400a0:9:0xda8 --read-seq b40400cc:3:0x8 --read-seq b4040264:5:0x3 --time-scale 1 \
      --srf-time-scale 0.05 --srf-host --poke "0x$sym=1@2000000" --poke "0x$sym=3@10000000" --poke "0x$sym=5@11000000" \
      --kscan 120000:+0x12,180000:-0x12,220000:+0x1C,225000:-0x1C,226000:+0x1C,300000:-0x1C,350000:+0x1F,400000:-0x1F,560000:+0x23,600000:-0x23 \
      --trace b0800000-b0802000,b0730100-b07301b4,b0900000-b09000b4,b0910000-b09100b4,b0700010-b0700014,b06000e8-b06000ec,b020000c-b0200010 \
      --log --max-insns 14000000 > "$out/emu-$app-kscan.txt"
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
    # A bounce whose last edge gives no event byte (0.38; M3 0.37 dropped a held Shift so, docs/analysis-log.md
    # 2026-11-22): key 0x12 down, up 1 ms later, down again silently 1 ms after that (`!`), then key 0x1F down and up
    # while 0x12 is held, row words every 10 ms as on silicon. M3 must report 0x12 down once and up only at its release.
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
      --no-answer b0200000-b0202000,b4020000-b4070000,b06000c0-b06000c4,b0600104-b0600108,a0200000-a0210000,b0700028-b0700030 \
      --read-seq b40400a0:9:0xda8 --read-seq b40400cc:3:0x8 --read-seq b4040264:5:0x3 --time-scale 1 \
      --srf-time-scale 0.05 --srf-host --poke "0x$sym=1@2000000" --kscan-rows-period 10000 \
      --kscan 120000:+0x12,121000:-0x12,122000:+0x12!,200000:+0x1F,250000:-0x1F,300000:-0x12 \
      --log --max-insns 12000000 > "$out/emu-$app-kscan-bounce.txt"
    keys=$(grep -o "log: key ([0-9]*,[0-9]*) \(down\|up\)" "$out/emu-$app-kscan-bounce.txt" | tr '\n' ' ')
    want="log: key (1,2) down log: key (1,15) down log: key (1,15) up log: key (1,2) up "
    [[ "$keys" == "$want" ]] || { echo "kscan lost-edge check FAILED: $keys" >&2; exit 1; }
    echo "kscan: a held key whose bounce ends without an event byte stays down until its release"
    # The switch to 160 MHz, now including clock ID 6 (the flash controller) and its timing (src/clock.rs,
    # src/flash.rs set_input_clock): the clock and controller registers preset as the bootloader leaves them on the
    # keyboard (+0x80 0xA0000000, SSIENR 1, BAUDR 2, RX_SAMPLE_DLY 1), the clock-ready bit and the PLL lock answered.
    # The controller must be disabled while clock ID 6 changes, and end as fw 1.13 leaves it after `0x30003430`
    # (emulated 2026-11-15): clock ID 6 0x90C0C001 (PLL, divider 1, gated on), RX_SAMPLE_DLY 2, BAUDR 2, enabled.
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
    # The full-speed fallback (main.rs, `Request::FullSpeed`): with 160 MHz reached as above, the host resets the bus
    # at full speed (GINTSTS USBRST|ENUMDNE every 3001st read, DSTS enumeration speed 3). M3 must rebuild the session
    # for full speed once and keep running it through the later resets. M3 0.23 instead built the full-speed session a
    # second time on a used driver state and panicked in `endpoint_in` (2026-11-17, at a PC restart).
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB0600080=0xA0000000 --set 0xA1000008=1 --set 0xA1000014=2 --set 0xA10000F0=1 \
      --read-seq b0600008:0:0x7 --read-seq b0600014:0:0x80113014 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF \
      --read-seq b2000014:3000:0x3000 --set 0xB2000808=0x6 \
      --kscan "" --log --max-insns 40000000 > "$out/emu-$app-fullspeed.txt"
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
    # The LED chain (src/led.rs, docs/hardware.md "LED chain and IODMA"): LED_SELFTEST = 1 sets LED 5 to 0x10 0x20
    # 0x30 and LED 280 to 1 2 3 and sends the frame. The IODMA registers must end as fw 1.13's start (`0x13029A98`)
    # leaves them, with our frame's SRAM offset and 1686 words, after the block reset (`0x13026B30`); pins 4 and 17
    # driven high; and the frame must hold 24 bytes per LED, G R B, MSB first, 0x0F for 1 and 0x03 for 0.
    sym=$(awk '$4 == "LED_SELFTEST" { print $1 }' "$out/$name.nm")
    frame=$(awk '$4 == "LED_FRAME" { print $1 }' "$out/$name.nm")
    "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
      --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
      --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
      --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
      --poke "0x$sym=1@2000000" --trace b0d00000-b0d02000,b0200018-b020001c \
      --kscan "" --dump "$frame:$(printf '%x' $((281 * 24)))" --log --max-insns 4000000 > "$out/emu-$app-led.txt"
    python3 - "$out/emu-$app-led.txt" "$frame" <<'PY' || { echo "LED check FAILED (see $out/emu-$app-led.txt)" >&2; exit 1; }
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
    # The display's pictures (src/display.rs): LED_SELFTEST = 3 draws the text `M3` / `0.20` in 0x10 0 0, 5 fw 1.13's
    # image 17 in 0 0x10 0, read from bank B of the emulated flash (flash-1.bin's 1.13), 7 the battery gauge (M3's
    # gauge.rs) for a cell of 3990 mV on battery with the radio as the key output: 85 % by the Li-ion curve stretched
    # to 4115 mV and rescaled to 4090 mV = 100 %, 6 of 7 columns filled, green. Each frame must hold the picture on LEDs 89-280 (pixel (r, c)
    # = 89 + 16 r + c, bit c of the row word) and nothing else lit. 9 and 11 (0.35, dotmatrix.rs): display mode 2's
    # frame (fw 1.13's B, G, R frames behind 0x13048EE4) and mode 4's custom picture (RGB565 at flash 0xFC000, the
    # heart in flash-1.bin), at level 4: each channel c · 80 >> 8.
    for sel in 3 5 7 9 11; do
      "$root/work/venv/bin/python" -W ignore "$root/tools/emu-vendor.py" "$out/emu-$app-flash-srf.bin" --jedec 856014 \
        --efuse 128313d20d6ac2768f834672352ab2862e9f8eba847b716170808c0000090613 \
        --set 0xB2000044=0x02AA9554 --set 0xB2000048=0x228F7152 --set 0xB200004C=0x09C806E8 \
        --set 0xB2000050=0xDA10BA20 --set 0xB0200020=0xFFFFFFFF --set 0xB0201020=0xFFFFFFFF --read-seq b2000014:1:0 \
        --poke "0x$sym=$sel@2000000" --kscan "" --dump "$frame:$(printf '%x' $((281 * 24)))" --log \
        --max-insns 4000000 > "$out/emu-$app-display-$sel.txt"
    done
    python3 - "$out" "$app" "$root/work/fw/c87_keyboard_0113.bin" <<'PY' || { echo "display check FAILED (see $out/emu-$app-display-*.txt)" >&2; exit 1; }
import re
import sys

out, app, vendor = sys.argv[1:4]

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
    return led(tuple(min(c * 80 >> 8, 0x50) for c in rgb))
def check_rgb(sel, frames, what):
    text = open(f"{out}/emu-{app}-display-{sel}.txt").read()
    m = re.search(r"^dump 0x[0-9a-f]+: (.*)$", text, re.M)
    data = bytes.fromhex(m.group(1).replace(" ", "")) if m else b""
    for n, px in enumerate(frames):
        want = [led((0, 0, 0))] * 89 + [scaled(p) for p in px]
        if len(data) == 281 * 24 and all(data[24 * i:24 * i + 24] == want[i] for i in range(281)) and any(map(any, px)):
            return print(f"display: {what} (frame {n}) on LEDs 89-280 at level 4, the rest dark")
    sys.exit(f"display: {what}: the frame matches none of the expected pictures")
fw = open(vendor, "rb").read()
ptrs = struct.unpack("<24I", fw[0x46EE4:0x46EE4 + 96])
dino = [[(fw[a + 3 * i + 2], fw[a + 3 * i + 1], fw[a + 3 * i]) for i in range(192)]
        for a in (p - 0x13002000 for p in ptrs)]
check_rgb(9, dino, "mode 2 (dinosaur)")
flash = open(f"{out}/emu-{app}-flash-srf.bin", "rb").read()
def rgb565(raw):
    vs = struct.unpack("<192H", raw)
    return [(v >> 8 & 0xF8, (v >> 5 << 2) & 0xFF, (v << 3) & 0xFF) for v in vs]
check_rgb(11, [rgb565(flash[0xFC000:0xFC180])], "mode 4 (custom picture at 0xfc000)")
PY
  fi
  if [[ "$app" == rmk ]]; then
    emu=("$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name-abin.bin" --trap "0x$(cat "$out/$name.trap")"
      --log --max-insns 400000000)
    crc() { grep -o "storage: .*" "$1" | grep -o "keymap crc [0-9a-f]*" | cut -d' ' -f3; }
    fail() { tail -20 "$@"; echo "emulated storage test FAILED" >&2; exit 1; }
    # The smoke test above started from an erased flash: RMK set up its storage there.
    grep -q "log: storage: 8 sectors erased, [0-9]* writes, [0-9]* reads, 0 errors" "$out/emu-$app.txt" || fail "$out/emu-$app.txt"
    defaults=$(crc "$out/emu-$app.txt")
    # A second start reads the storage back: no erase, no write, the same keymap.
    "${emu[@]}" --flash "$out/emu-flash.bin" > "$out/emu-$app-load.txt" &&
      grep -q "log: storage: 0 sectors erased, 0 writes, [0-9]* reads, 0 errors.*keymap crc $defaults" "$out/emu-$app-load.txt" ||
      fail "$out/emu-$app-load.txt"
    # Migration: a keymap record of M4 0.2/0.3 (a test keymap, sequence 7), followed by a half-programmed header
    # (magic intact, length too large), which must be skipped. RMK's new storage must hold the record's keymap.
    legacy=$(python3 - "$out/emu-flash-legacy.bin" <<'PY'
import struct, sys, zlib
b = bytearray(b"\xff" * 0x100000)
payload = bytearray()
for layer in range(4):
    for key in range(6 * 16):
        payload += bytes([2, 1, 0, 0x04 + key % 0x60]) if layer == 0 else b"\x01"  # Single(Key(Hid)), Transparent
h = struct.pack("<4sI4BHH", b"C87K", 7, 4, 6, 16, 1, len(payload), 0)
rec = h + struct.pack("<I", zlib.crc32(h + payload)) + payload
b[0x70000:0x70000 + len(rec)] = rec
struct.pack_into("<4sI4BHH", b, 0x70000 + (len(rec) + 3) // 4 * 4, b"C87K", 8, 4, 6, 16, 1, 0xFE0, 0)
open(sys.argv[1], "wb").write(b)
print("%08x" % zlib.crc32(payload))
PY
)
    "${emu[@]}" --flash "$out/emu-flash-legacy.bin" --flash-out "$out/emu-flash-migrated.bin" > "$out/emu-$app-migrate.txt" &&
      grep -q "log: keymap: migrating record 7 " "$out/emu-$app-migrate.txt" &&
      grep -q "log: storage: 8 sectors erased, [0-9]* writes, [0-9]* reads, 0 errors.*keymap crc $legacy" "$out/emu-$app-migrate.txt" &&
      [[ "$legacy" != "$defaults" ]] || fail "$out/emu-$app-migrate.txt"
    "${emu[@]}" --flash "$out/emu-flash-migrated.bin" > "$out/emu-$app-migrated.txt" &&
      ! grep -q "migrating" "$out/emu-$app-migrated.txt" &&
      grep -q "log: storage: 0 sectors erased, 0 writes, [0-9]* reads, 0 errors.*keymap crc $legacy" "$out/emu-$app-migrated.txt" ||
      fail "$out/emu-$app-migrated.txt"
    echo "emulated storage: set up and read back (keymap crc $defaults); migrated a legacy record (crc $legacy), skipped a bad header"
  fi
fi
sha256sum "$out/$name-abin.bin"
