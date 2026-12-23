#!/usr/bin/env bash
# Builds the Rust core for Android and generates the Kotlin bindings. Run it on Linux or WSL.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/clearito-target}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$HOME/android-ndk}"
jobs="${JOBS:-4}"
libs="$root/app/src/main/jniLibs"
readelf="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf"

cd "$root/kern"

# The metadata is read from an unstripped host build.
cargo build -j "$jobs" --locked -p clearito-ffi
cargo run -j "$jobs" --locked -q -p clearito-bindgen -- generate \
    "$CARGO_TARGET_DIR/debug/libclearito_ffi.so" \
    --language kotlin --no-format --out-dir "$root/app/src/main/java"

# aws-lc generates its bindings for x86_64 during the build and needs the API level in the target.
# cargo-ndk overwrites the variable spelled with underscores, bindgen prefers the one with hyphens.
sysroot="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/sysroot"
bindgen_args="--sysroot=$sysroot -I$sysroot/usr/include/x86_64-linux-android --target=x86_64-linux-android29"

# Its CMake build does not work with cargo-ndk, the build through the cc crate does.
export AWS_LC_SYS_CMAKE_BUILDER=0

rm -rf "$libs"
env "BINDGEN_EXTRA_CLANG_ARGS_x86_64-linux-android=$bindgen_args" \
    cargo ndk --platform 29 -t arm64-v8a -t x86_64 -o "$libs" \
        build -j "$jobs" --locked --release -p clearito-ffi

# Devices with 16 KB pages refuse libraries with smaller alignment.
count=0
while IFS= read -r so; do
    while read -r align; do
        if (( align < 0x4000 )); then
            echo "error: $so has a LOAD segment aligned to $align, expected 0x4000 or more" >&2
            exit 1
        fi
        count=$((count + 1))
    done < <("$readelf" -lW "$so" | awk '$1 == "LOAD" { print $NF }')
done < <(find "$libs" -name '*.so')
(( count > 0 )) || { echo "error: no LOAD segments found" >&2; exit 1; }
ls -l "$libs"/*/*.so
echo "ok: $count LOAD segments aligned to 16 KB"
