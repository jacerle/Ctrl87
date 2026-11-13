#!/usr/bin/env bash
# Run a command in a podman container with Rust for the CTRL87 firmware (target riscv32imafc-unknown-none-elf, plus
# llvm-tools for objcopy/objdump). The host and the GNOME SDK have no usable RISC-V toolchain.
#   tools/rust-env.sh cargo build --release            # runs in firmware/
#   tools/rust-env.sh bash                             # interactive shell
# The repo is mounted at /src; the cargo registry cache lives in work/cargo (git-ignored).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
image=localhost/ctrl87-rust
if ! podman image exists "$image"; then
  podman build -q -t "$image" -f - >/dev/null <<'EOF'
FROM docker.io/library/rust:1-slim
RUN rustup target add riscv32imafc-unknown-none-elf && rustup component add llvm-tools rust-src && \
    ln -s "$(ls -d /usr/local/rustup/toolchains/*/lib/rustlib/*/bin | head -1)"/llvm-* /usr/local/bin/
EOF
fi

mkdir -p "$root/work/cargo"
tty=()
[[ -t 0 && -t 1 ]] && tty=(-it)
exec podman run --rm "${tty[@]}" -v "$root:/src:z" -v "$root/work/cargo:/usr/local/cargo/registry:z" \
  -w /src/firmware "$image" "$@"
