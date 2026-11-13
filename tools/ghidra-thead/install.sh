#!/usr/bin/env bash
# Installs the "RISCV:LE:32:thead" language into Ghidra's RISC-V module and compiles it.
# Adds files only (riscv.thead.*, riscv.xthead.sinc, riscv.rvp-subset.sinc); Ghidra's own files stay unchanged.
#   tools/ghidra-thead/install.sh            # install or update
#   tools/ghidra-thead/install.sh --remove   # remove again
# Ghidra and JDK 25 are looked up like tools/run-ghidra.sh does ($GHIDRA_TOOLS, default ~/.local/share/ghidra-tools).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tools="${GHIDRA_TOOLS:-$HOME/.local/share/ghidra-tools}"
ghidra="$(ls -d "$tools"/ghidra_*_PUBLIC 2>/dev/null | sort -V | tail -1)"
jdk="$(ls -d "$tools"/jdk-25* 2>/dev/null | sort -V | tail -1)"
[[ -n "$ghidra" && -n "$jdk" ]] || { echo "Ghidra or JDK 25 not found in $tools" >&2; exit 1; }
lang="$ghidra/Ghidra/Processors/RISCV/data/languages"
files=(riscv.thead.slaspec riscv.thead.ldefs riscv.xthead.sinc riscv.rvp-subset.sinc)

if [[ "${1:-}" == "--remove" ]]; then
  for f in "${files[@]}" riscv.thead.sla; do rm -f "$lang/$f"; done
  echo "removed from $lang"
  exit 0
fi

for f in "${files[@]}"; do install -m 644 "$here/$f" "$lang/$f"; done
export JAVA_HOME="$jdk" PATH="$jdk/bin:$PATH"
"$ghidra/support/sleigh" "$lang/riscv.thead.slaspec" "$lang/riscv.thead.sla"
echo "installed RISCV:LE:32:thead into $lang"
