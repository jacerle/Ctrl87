#!/usr/bin/env bash
# Build one of the open firmware applications and wrap it into an ABIN image for bank A (docs/firmware-plan.md).
#   tools/build-firmware.sh [m3|rmk] [--all-sram]   # default m3 -> work/fwbuild/ctrl87-<app>[-sram]-abin.bin
# --all-sram links without the app's XIP patterns (link/sram), to compare the polling loop rate with the XIP build.
# Runs cargo and objcopy in the podman container of tools/rust-env.sh, then tools/check-xip.py (the code that must stay
# in SRAM does not reach the XIP part) and tools/abin.py on the host. If the flash
# backup work/xloader/flash-1.bin exists, it also checks that the bootloader would boot the image from bank A, and with
# a venv that has unicorn (work/venv), it runs tools/emu-firmware.py as a smoke test (trace in work/fwbuild/emu-<app>.txt);
# for rmk it also saves the keymap once through the emulated flash and checks that a second start loads it.
set -euo pipefail

app="${1:-m3}"
case "$app" in
  m3) features=""; profile=release ;;
  rmk) features="--features rmk"; profile=release-rmk ;;
  *) echo "usage: $0 [m3|rmk] [--all-sram]" >&2; exit 2 ;;
esac
all_sram=0
case "${2:-}" in
  "") ;;
  --all-sram) all_sram=1 ;;
  *) echo "usage: $0 [m3|rmk] [--all-sram]" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/work/fwbuild"
mkdir -p "$out"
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
  llvm-nm -C $elf | awk '\$3 == \"ctrl87_rmk::store::REQUEST\" { print \$1 }' > /src/work/fwbuild/$name.request
  llvm-size -A $elf | awk '\$1 ~ /^\\.(xip|text|rodata|data|bss)\$/ { printf \"%s %d  \", \$1, \$2 } END { print \"\" }'
  llvm-objdump -d --no-show-raw-insn $elf > /src/work/fwbuild/$name.asm
"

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
    --bss-end "0x$(cat "$out/$name.bss_end")" > "$out/emu-$app.txt" || { tail -40 "$out/emu-$app.txt"; echo "emulator smoke test FAILED" >&2; exit 1; }
  tail -2 "$out/emu-$app.txt"
  if [[ "$app" == rmk ]]; then
    emu=("$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name-abin.bin" --trap "0x$(cat "$out/$name.trap")" --log)
    # store::REQUEST = 1 (save); the answer 3 means done.
    "${emu[@]}" --poke "0x$(cat "$out/$name.request")=1" --flash-out "$out/emu-flash.bin" --max-insns 100000000 \
      > "$out/emu-$app-save.txt" && grep -q "answers \[3\]" "$out/emu-$app-save.txt" &&
      "${emu[@]}" --flash "$out/emu-flash.bin" > "$out/emu-$app-load.txt" &&
      grep -q "log: keymap: stored record 1" "$out/emu-$app-load.txt" ||
      { tail -20 "$out/emu-$app-save.txt" "$out/emu-$app-load.txt"; echo "emulated keymap store test FAILED" >&2; exit 1; }
    # A half-programmed header after record 1 (magic intact, length too large) must be skipped, not hang the start-up.
    python3 -c "import struct, sys; b = bytearray(open(sys.argv[1], 'rb').read()); \
n = struct.unpack_from('<H', b, 0x7000C)[0]; struct.pack_into('<4sI4BHH', b, 0x70000 + (20 + n + 3) // 4 * 4, b'C87K', 2, 4, 6, 16, 1, 0xFE0, 0); \
open(sys.argv[2], 'wb').write(b)" "$out/emu-flash.bin" "$out/emu-flash-bad.bin"
    "${emu[@]}" --flash "$out/emu-flash-bad.bin" > "$out/emu-$app-bad.txt" &&
      grep -q "log: keymap: stored record 1" "$out/emu-$app-bad.txt" ||
      { tail -20 "$out/emu-$app-bad.txt"; echo "emulated keymap store test (bad header) FAILED" >&2; exit 1; }
    echo "emulated keymap store: saved and loaded record 1, skipped a bad header"
  fi
fi
sha256sum "$out/$name-abin.bin"
