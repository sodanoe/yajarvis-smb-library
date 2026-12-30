#!/bin/sh
# Пакет для Станций на Android (Яндекс Станция 1): dist/jarvis-plugin-android-arm64.zip.
# Берётся готовый jarvis-plugin-arm64.zip, программа в нём заменяется сборкой под
# Android (bionic), остальной состав пакета не меняется.
#
#   sh scripts/android.sh путь/к/jarvis-plugin-arm64.zip
#
# Нужен Android NDK r25 или новее (ANDROID_NDK_HOME).
set -eu
src=${1:?использование: sh scripts/android.sh jarvis-plugin-arm64.zip}
src=$(cd "$(dirname "$src")" && pwd)/$(basename "$src")
cd "$(dirname "$0")/.."
ndk=${ANDROID_NDK_HOME:-${ANDROID_NDK_LATEST_HOME:?нужен Android NDK r25 или новее: задайте ANDROID_NDK_HOME}}
bin=$(echo "$ndk"/toolchains/llvm/prebuilt/*/bin)
export ANDROID_NDK_HOME="$ndk" ANDROID_NDK_ROOT="$ndk" ANDROID_PLATFORM=android-23
export CC_aarch64_linux_android="$bin/aarch64-linux-android23-clang"
export CXX_aarch64_linux_android="$bin/aarch64-linux-android23-clang++"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android23-clang"
rustup target list --installed | grep -qx aarch64-linux-android || rustup target add aarch64-linux-android
cargo build --locked --release --target aarch64-linux-android
mkdir -p dist
# Require the expected same-version Linux package, but use the shared explicit
# packager to avoid inheriting arbitrary ZIP entries or outdated notices.
python3 - "$src" <<'ZIPCHECK'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    assert z.testzip() is None, "corrupt input package"
    old = json.loads(z.read("plugin.json"))
with open("plugin.json") as f:
    current = json.load(f)
assert old["id"] == current["id"] and old["main"] == current["main"]
assert old["version"] == current["version"] and old["arch"] == "arm64", "same-version Linux ARM64 package required"
ZIPCHECK
binary=${CARGO_TARGET_DIR:-target}/aarch64-linux-android/release/yajarvis-smb-library
# Dynamic Android executables use Bionic's loader, not a Linux interpreter.
if "$bin/llvm-readelf" --program-headers "$binary" | grep -q 'Requesting program interpreter'; then
    "$bin/llvm-readelf" --program-headers "$binary" | grep -q 'Requesting program interpreter: /system/bin/linker64'
fi
python3 scripts/package.py android-arm64 "$binary" dist/jarvis-plugin-android-arm64.zip
echo dist/jarvis-plugin-android-arm64.zip
