#!/usr/bin/env bash
# Build the open firmware and wrap it into an ABIN image for bank A (docs/firmware-plan.md).
#   tools/build-firmware.sh            # -> work/fwbuild/ctrl87-fw-abin.bin
# Runs cargo and objcopy in the podman container of tools/rust-env.sh, then tools/abin.py on the host. If the flash
# backup work/xloader/flash-1.bin exists, it also checks that the bootloader would boot the image from bank A, and with
# a venv that has unicorn (work/venv), it runs tools/emu-firmware.py as a smoke test (trace in work/fwbuild/emu.txt).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/work/fwbuild"
mkdir -p "$out"
elf=target/riscv32imafc-unknown-none-elf/release/ctrl87-fw

"$root/tools/rust-env.sh" bash -ec "
  cargo build --release
  llvm-objcopy -O binary -j .text -j .rodata -j .data $elf /src/work/fwbuild/ctrl87-fw.bin
  llvm-nm $elf | awk '\$3 == \"_entry\" { print \$1 }' > /src/work/fwbuild/entry.txt
  llvm-nm $elf | awk '\$3 == \"_trap\" { print \$1 }' > /src/work/fwbuild/trap.txt
  llvm-objdump -d --no-show-raw-insn $elf > /src/work/fwbuild/ctrl87-fw.asm
"

# The code is linked for the 0x3000 view of SRAM; the bootloader enters through the 0x1000 view.
entry=$(printf '0x%08x' $((0x$(cat "$out/entry.txt") - 0x20000000)))
python3 "$root/tools/abin.py" wrap "$out/ctrl87-fw.bin" "$out/ctrl87-fw-abin.bin" --entry "$entry" --boot-ver 2
if [[ -f "$root/work/xloader/flash-1.bin" ]]; then
  python3 "$root/tools/abin.py" select "$root/work/xloader/flash-1.bin" --bank-a "$out/ctrl87-fw-abin.bin"
fi
if [[ -x "$root/work/venv/bin/python" ]] && "$root/work/venv/bin/python" -c 'import unicorn' 2>/dev/null; then
  "$root/work/venv/bin/python" "$root/tools/emu-firmware.py" "$out/ctrl87-fw-abin.bin" --trap "0x$(cat "$out/trap.txt")" \
    > "$out/emu.txt" || { cat "$out/emu.txt"; echo "emulator smoke test FAILED" >&2; exit 1; }
  tail -1 "$out/emu.txt"
fi
sha256sum "$out/ctrl87-fw-abin.bin"
