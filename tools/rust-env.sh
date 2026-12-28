#!/usr/bin/env bash
# Run a command in a podman container with Rust for the CTRL87 firmware (target riscv32imafc-unknown-none-elf, plus
# llvm-tools for objcopy/objdump). The host and the GNOME SDK have no usable RISC-V toolchain.
#   tools/rust-env.sh cargo build --release             # runs in firmware/
#   tools/rust-env.sh bash                              # interactive shell
#   CTRL87_USE_HOST_RUST=1 tools/rust-env.sh cargo ...  # use host rustup/llvm-tools instead of podman (CI)
# The repo is mounted at /src; the cargo registry cache lives in work/cargo (git-ignored).
# Locally, when /tmp is a tmpfs and CI is unset, CARGO_TARGET_DIR defaults to /tmp/ctrl87-firmware-target-$UID
# to avoid SSD wear (set CTRL87_TMPFS_TARGET=0 or an explicit CARGO_TARGET_DIR to override).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

tmpfs_target=""
if [[ -z "${CI:-}" && -z "${CARGO_TARGET_DIR:-}" && "${CTRL87_TMPFS_TARGET:-1}" != "0" ]] &&
   [[ "$(df -T /tmp 2>/dev/null | awk 'NR==2 { print $2 }')" == "tmpfs" ]]; then
  tmpfs_target="/tmp/ctrl87-firmware-target-${UID}"
  mkdir -p "$tmpfs_target"
fi

if [[ "${CTRL87_USE_HOST_RUST:-0}" == "1" ]]; then
  cd "$root/firmware"
  sysroot="$(rustc --print sysroot)"
  host="$(rustc -vV | awk '/^host:/ { print $2 }')"
  llvm_bin="$sysroot/lib/rustlib/$host/bin"
  [[ -x "$llvm_bin/llvm-objcopy" ]] || { echo "llvm-tools not found under $llvm_bin" >&2; exit 1; }
  export PATH="$llvm_bin:$PATH"
  if [[ -n "$tmpfs_target" ]]; then
    export CARGO_TARGET_DIR="$tmpfs_target"
  fi
  exec "$@"
fi

channel="$(sed -n 's/^channel = "\([^"]*\)"/\1/p' "$root/firmware/rust-toolchain.toml" | head -1)"
[[ -n "$channel" ]] || { echo "could not read channel from firmware/rust-toolchain.toml" >&2; exit 1; }

image="localhost/ctrl87-rust:$channel"
if ! podman image exists "$image"; then
  podman build -q -t "$image" -f - >/dev/null <<EOF
FROM docker.io/library/rust:${channel}-slim
RUN rustup target add riscv32imafc-unknown-none-elf && rustup component add llvm-tools rust-src && \\
    ln -s "\$(ls -d /usr/local/rustup/toolchains/*/lib/rustlib/*/bin | head -1)"/llvm-* /usr/local/bin/
EOF
fi

mkdir -p "$root/work/cargo"
tty=()
[[ -t 0 && -t 1 ]] && tty=(-it)
extra_args=()
if [[ -n "$tmpfs_target" ]]; then
  extra_args+=(-v "$tmpfs_target:/tmp/cargo-target:z" -e CARGO_TARGET_DIR=/tmp/cargo-target)
fi
exec podman run --rm "${tty[@]}" "${extra_args[@]}" -v "$root:/src:z" -v "$root/work/cargo:/usr/local/cargo/registry:z" \
  -w /src/firmware "$image" "$@"
