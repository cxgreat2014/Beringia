#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Build the Khronos Vulkan loader (libvulkan.1.dylib, vulkan-sdk-1.4.363.0) for x86_64 macOS on Linux. Its
# update_deps step fetches the matching Vulkan-Headers. metal2vulkan opens the loader at run time and hands it
# lavapipe directly (VK_LUNARG_direct_driver_loading).
# Output: $BERINGIA_WORK/gpu/dist/vulkan-loader (lib/libvulkan.1.dylib).
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")" && pwd)
gpu=$BERINGIA_WORK/gpu
src=$gpu/src/Vulkan-Loader
build=$gpu/build/vkloader-darwin
prefix=$gpu/dist/vulkan-loader
jobs=${BERINGIA_JOBS:-4}
[ -d "$src" ] || die "run gpu/cpu-metal/scripts/fetch-sources.sh first"
export BERINGIA_SDK
if [ ! -f "$build/build.ninja" ]; then
	cmake -G Ninja -S "$src" -B "$build" \
		-DCMAKE_TOOLCHAIN_FILE="$here/darwin.cmake" \
		-DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$prefix" \
		-DUPDATE_DEPS=ON -DBUILD_TESTS=OFF -DBUILD_WERROR=OFF \
		-DCMAKE_INSTALL_NAME_DIR=@rpath -DCMAKE_BUILD_WITH_INSTALL_NAME_DIR=ON
fi
nice -n 15 ninja -C "$build" -j"$jobs"
ninja -C "$build" install > /dev/null
log "Vulkan loader for x86_64 macOS in $prefix"
