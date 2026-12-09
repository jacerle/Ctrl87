#!/usr/bin/env bash
# Run a command in a podman container with Rust for the CTRL87 firmware (target riscv32imafc-unknown-none-elf, plus
# llvm-tools for objcopy/objdump). The host and the GNOME SDK have no usable RISC-V toolchain.
#   tools/rust-env.sh cargo build --release             # runs in firmware/
#   tools/rust-env.sh bash                              # interactive shell
#   CTRL87_USE_HOST_RUST=1 tools/rust-env.sh cargo ...  # use host rustup/llvm-tools instead of podman (CI)
# The repo is mounted at /src; the cargo registry cache lives in work/cargo (git-ignored).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ "${CTRL87_USE_HOST_RUST:-0}" == "1" ]]; then
  if ! command -v llvm-objcopy >/dev/null 2>&1; then
    sysroot="$(rustc --print sysroot)"
    host="$(rustc -vV | awk '/^host:/ { print $2 }')"
    llvm_bin="$sysroot/lib/rustlib/$host/bin"
    [[ -d "$llvm_bin" ]] || { echo "llvm-tools not found under $llvm_bin" >&2; exit 1; }
    export PATH="$llvm_bin:$PATH"
  fi
  cd "$root/firmware"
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
exec podman run --rm "${tty[@]}" -v "$root:/src:z" -v "$root/work/cargo:/usr/local/cargo/registry:z" \
  -w /src/firmware "$image" "$@"
