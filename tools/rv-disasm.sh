#!/usr/bin/env bash
# Disassemble a raw RISC-V (T-Head E9xx) binary with GNU objdump, including the XThead vendor extensions
# that stop Ghidra. Runs binutils in a podman container, because the host has no RISC-V toolchain.
#   tools/rv-disasm.sh <input.bin> <base-address> <output.asm>
#   tools/rv-disasm.sh work/xloader/bootloader.bin 0x20000000 work/out/bootloader.asm
set -euo pipefail

[[ $# -eq 3 ]] || { sed -n '2,5p' "$0" >&2; exit 2; }
in="$(realpath "$1")" base="$2" out="$(realpath -m "$3")"
image=localhost/ctrl87-rvbinutils
march=rv32imafc_zicsr_zifencei_xtheadba_xtheadbb_xtheadbs_xtheadcmo_xtheadcondmov_xtheadfmemidx_xtheadint_xtheadmac_xtheadmemidx_xtheadmempair_xtheadsync

if ! podman image exists "$image"; then
  printf 'FROM registry.fedoraproject.org/fedora-minimal\nRUN microdnf -y install binutils-riscv64-linux-gnu && microdnf clean all\n' |
    podman build -q -t "$image" -f - >/dev/null
fi

mkdir -p "$(dirname "$out")"
podman run --rm -v "$in:/in.bin:ro,z" -v "$(dirname "$out"):/out:z" "$image" bash -ec "
  cd /tmp
  printf '.section .text\n.incbin \"/in.bin\"\n' > in.s
  riscv64-linux-gnu-as -march=$march -mabi=ilp32 -o in.o in.s
  riscv64-linux-gnu-ld -m elf32lriscv -Ttext=$base -e $base -o in.elf in.o
  riscv64-linux-gnu-strip in.elf
  riscv64-linux-gnu-objdump -d in.elf > '/out/$(basename "$out")'
"
echo "$out"
