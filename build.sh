#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
SYSROOT=$(rustc --print sysroot)
HOST=$(rustc -vV | sed -n 's/^host: //p')
LLD="$SYSROOT/lib/rustlib/$HOST/bin/rust-lld"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="$LLD"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-Clink-self-contained=yes"
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER="$LLD"
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_RUSTFLAGS="-Clink-self-contained=yes"
TARGET_DIR=${CARGO_TARGET_DIR:-target}
mkdir -p dist
stage=$(mktemp -d dist/.pack.XXXXXXXX)
trap 'rm -rf "$stage"' EXIT
for arch in arm64 armv7; do
  case "$arch" in
    arm64) target=aarch64-unknown-linux-musl;;
    armv7) target=armv7-unknown-linux-musleabihf;;
  esac
  cargo build --locked --release --target "$target"
  python3 scripts/package.py "$arch" "$TARGET_DIR/$target/release/yajarvis-smb-library" "$stage/jarvis-plugin-$arch.zip"
done
(cd "$stage" && sha256sum jarvis-plugin-arm64.zip jarvis-plugin-armv7.zip > SHA256SUMS)
for name in jarvis-plugin-arm64.zip jarvis-plugin-armv7.zip SHA256SUMS; do mv "$stage/$name" "dist/$name"; done
(cd dist && sha256sum -c SHA256SUMS)
