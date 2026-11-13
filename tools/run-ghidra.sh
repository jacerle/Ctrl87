#!/usr/bin/env bash
# Wrapper around Ghidra's analyzeHeadless for the CTRL87 project (Linux counterpart of run-ghidra.ps1).
#   tools/run-ghidra.sh --import
#   tools/run-ghidra.sh C87StringRefs.java work/out/refs.txt "ota is running"
# Ghidra and JDK 25 are looked up in $GHIDRA_TOOLS (default ~/.local/share/ghidra-tools).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tools="${GHIDRA_TOOLS:-$HOME/.local/share/ghidra-tools}"
ghidra="$(ls -d "$tools"/ghidra_*_PUBLIC 2>/dev/null | sort -V | tail -1)"
jdk="$(ls -d "$tools"/jdk-25* 2>/dev/null | sort -V | tail -1)"
[[ -n "$ghidra" ]] || { echo "Ghidra not found in $tools" >&2; exit 1; }
[[ -n "$jdk" ]] || { echo "JDK 25 not found in $tools" >&2; exit 1; }
export JAVA_HOME="$jdk" PATH="$jdk/bin:$PATH"
[[ -f "$ghidra/Ghidra/Processors/RISCV/data/languages/riscv.thead.sla" ]] ||
  { echo "Language RISCV:LE:32:thead missing; run tools/ghidra-thead/install.sh" >&2; exit 1; }

proj="$root/work/ghidra"
scripts="$root/tools/ghidra_scripts"
mkdir -p "$proj" "$root/work/out"

argv=("$proj" c87)
if [[ "${1:-}" == "--import" ]]; then
  shift
  argv+=(-import "$root/work/fw/c87_keyboard_0113.bin" -overwrite
    -loader BinaryLoader -loader-baseAddr 0x13002000
    -processor RISCV:LE:32:thead -cspec gcc
    -scriptPath "$scripts" -preScript C87Setup.java -postScript C87PostAnalysis.java)
else
  argv+=(-process -noanalysis -readOnly -scriptPath "$scripts")
fi
if [[ $# -gt 0 ]]; then
  argv+=(-postScript "$@")
fi

log="$root/work/out/ghidra-last.log"
status=0
"$ghidra/support/analyzeHeadless" "${argv[@]}" >"$log" 2>&1 || status=$?
grep -E 'ERROR|Exception|REPORT: (Analysis|Import|Post)|SCRIPT' "$log" || true
if [[ $status -ne 0 ]]; then
  echo "analyzeHeadless failed ($status); last lines of $log:" >&2
  tail -20 "$log" >&2
  exit "$status"
fi
