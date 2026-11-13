#!/usr/bin/env bash
# Build one of the open firmware applications and wrap it into an ABIN image for bank A (docs/firmware-plan.md).
#   tools/build-firmware.sh [m3|rmk]       # default m3 -> work/fwbuild/ctrl87-<app>-abin.bin
# Runs cargo and objcopy in the podman container of tools/rust-env.sh, then tools/abin.py on the host. If the flash
# backup work/xloader/flash-1.bin exists, it also checks that the bootloader would boot the image from bank A, and with
# a venv that has unicorn (work/venv), it runs tools/emu-firmware.py as a smoke test (trace in work/fwbuild/emu-<app>.txt).
set -euo pipefail

app="${1:-m3}"
case "$app" in
  m3) features=""; profile=release ;;
  rmk) features="--features rmk"; profile=release-rmk ;;
  *) echo "usage: $0 [m3|rmk]" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/work/fwbuild"
mkdir -p "$out"
name="ctrl87-$app"
elf=target/riscv32imafc-unknown-none-elf/$profile/$name

"$root/tools/rust-env.sh" bash -ec "
  cargo build --profile $profile --bin $name $features
  llvm-objcopy -O binary -j .text -j .rodata -j .data $elf /src/work/fwbuild/$name.bin
  llvm-nm $elf | awk '\$3 == \"_entry\" { print \$1 }' > /src/work/fwbuild/$name.entry
  llvm-nm $elf | awk '\$3 == \"_trap\" { print \$1 }' > /src/work/fwbuild/$name.trap
  llvm-nm $elf | awk '\$3 == \"__bss_end\" { print \$1 }' > /src/work/fwbuild/$name.bss_end
  llvm-size -A $elf | awk '\$1 ~ /^\\.(text|rodata|data|bss)\$/ { printf \"%s %d  \", \$1, \$2 } END { print \"\" }'
  llvm-objdump -d --no-show-raw-insn $elf > /src/work/fwbuild/$name.asm
"

# The code is linked for the 0x3000 view of SRAM; the bootloader enters through the 0x1000 view.
entry=$(printf '0x%08x' $((0x$(cat "$out/$name.entry") - 0x20000000)))
python3 "$root/tools/abin.py" wrap "$out/$name.bin" "$out/$name-abin.bin" --entry "$entry" --boot-ver 2
if [[ -f "$root/work/xloader/flash-1.bin" ]]; then
  python3 "$root/tools/abin.py" select "$root/work/xloader/flash-1.bin" --bank-a "$out/$name-abin.bin"
fi
if [[ -x "$root/work/venv/bin/python" ]] && "$root/work/venv/bin/python" -c 'import unicorn' 2>/dev/null; then
  "$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/$name-abin.bin" --trap "0x$(cat "$out/$name.trap")" \
    --bss-end "0x$(cat "$out/$name.bss_end")" > "$out/emu-$app.txt" || { tail -40 "$out/emu-$app.txt"; echo "emulator smoke test FAILED" >&2; exit 1; }
  tail -2 "$out/emu-$app.txt"
fi
sha256sum "$out/$name-abin.bin"
