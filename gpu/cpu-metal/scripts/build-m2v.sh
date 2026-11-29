#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Build libbrg_m2v.dylib (the C ABI bridge over metal2vulkan, src/m2v-bridge, from xnulinux's xnu-m2v-bridge) for
# x86_64 macOS on Linux. Needs fetch-sources.sh first and rustup with the x86_64-apple-darwin target.
# Output: $BERINGIA_WORK/gpu/dist/m2v/{lib/libxnu_m2v.dylib,include/xnu_m2v.h}.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
src=$BERINGIA_WORK/gpu/src
dist=$BERINGIA_WORK/gpu/dist/m2v
[ -d "$src/metal2vulkan" ] || die "run gpu/cpu-metal/scripts/fetch-sources.sh first"
# The bridge's manifest names metal2vulkan as ../metal2vulkan: stage it beside the fetched tree.
mkdir -p "$src/m2v-bridge" "$dist/lib" "$dist/include"
cp -r "$here/src/m2v-bridge/." "$src/m2v-bridge/"
ln -sf darwin-cc "$here/scripts/darwin-c++"
export BERINGIA_SDK SDKROOT=$BERINGIA_SDK
export PATH=$HOME/.cargo/bin:$PATH
export RUSTUP_TOOLCHAIN=${BERINGIA_RUST_TOOLCHAIN:-stable}      # not metal2vulkan's pinned nightly
export CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER=$here/scripts/darwin-cc
export CC_x86_64_apple_darwin=$here/scripts/darwin-cc CXX_x86_64_apple_darwin=$here/scripts/darwin-c++
export AR_x86_64_apple_darwin=${BERINGIA_HOST_AR:-llvm-ar-21}
export MACOSX_DEPLOYMENT_TARGET=26.0
cargo build --manifest-path "$src/m2v-bridge/Cargo.toml" --release --target x86_64-apple-darwin
out=$src/m2v-bridge/target/x86_64-apple-darwin/release
cp -f "$out/libxnu_m2v.dylib" "$dist/lib/"
cp -f "$here/src/m2v-bridge/include/xnu_m2v.h" "$dist/include/"
llvm-install-name-tool-21 -id "@rpath/libxnu_m2v.dylib" "$dist/lib/libxnu_m2v.dylib"
log "built $dist/lib/libxnu_m2v.dylib"
