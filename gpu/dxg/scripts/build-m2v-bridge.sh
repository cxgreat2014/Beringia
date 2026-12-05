#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build libxnu_m2v.so, the Linux C ABI bridge over metal2vulkan that
# beringia-gpud loads, from the pinned tree with our patches applied.
#
#   bash gpu/dxg/scripts/build-m2v-bridge.sh
#
# The fetched tree is $BERINGIA_WORK/gpu/src/metal2vulkan (fetch-sources.sh).
# This applies gpu/cpu-metal/patches/metal2vulkan in order (idempotently),
# refreshes the build copy in $BERINGIA_WORK/gpu/dzn/metal2vulkan, and builds
# $BERINGIA_WORK/gpu/dzn/m2v-bridge/target/release/libxnu_m2v.so.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
dxg=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$dxg/../.." && pwd)
dzn=$BERINGIA_WORK/gpu/dzn
src=$BERINGIA_WORK/gpu/src/metal2vulkan
tree=$dzn/metal2vulkan
[ -d "$src" ] || die "no $src: run gpu/cpu-metal/scripts/fetch-sources.sh first"
[ -f "$src/rust-toolchain.toml" ] ||
	die "no rust-toolchain.toml in $src: run gpu/dxg/scripts/test-m2v.sh setup first"

for patch in "$root"/gpu/cpu-metal/patches/metal2vulkan/*.patch; do
	if git -C "$src" apply --reverse --check "$patch" 2> /dev/null; then
		continue
	fi
	git -C "$src" apply --check "$patch" || die "the patch does not apply: $patch"
	git -C "$src" apply "$patch"
done

mkdir -p "$tree"
rsync -a --delete --exclude /target --exclude /Cargo.lock "$src/" "$tree/"
cp "$dxg/metal2vulkan.Cargo.lock" "$tree/Cargo.lock"

mkdir -p "$dzn/m2v-bridge"
rsync -a "$root/gpu/cpu-metal/src/m2v-bridge/" "$dzn/m2v-bridge/"
cp "$dxg/m2v-bridge.Cargo.lock" "$dzn/m2v-bridge/Cargo.lock"
(cd "$dzn/m2v-bridge" && cargo build --release --locked)
