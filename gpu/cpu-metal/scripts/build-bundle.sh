#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Assemble XnuCpuMetal.bundle for x86_64 macOS on Linux: the CPU Metal plugin (native/macos/metal-plugin, from xnulinux's
# gpu/xnu-cpu-metal, GPL-2.0-or-later; its shim BSD-2-Clause-Patent) with its libraries in Contents/Frameworks:
# libxnu_m2v (build-m2v.sh), the Vulkan loader (build-vkloader.sh) and lavapipe (build-lavapipe.sh).
# Adapted from xnulinux's scripts/build-bundle-universal.sh (x86_64 only, no Venus driver).
#
# The plugin subclasses IOGPUMetalDevice from the private IOGPU.framework, which the public SDK does not describe; a
# two-symbol .tbd stub (generated here) lets the linker bind it. Install: /Library/GPUBundles/XnuCpuMetal.bundle on the
# system disk; the accelerator names it (MetalPluginName = XnuCpuMetal, MetalPluginClassName = XnuCpuMetalDevice).
# Output: $BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
gpu=$BERINGIA_WORK/gpu
dist=$gpu/dist
bundle=$dist/XnuCpuMetal.bundle
tmp=$gpu/build/bundle
export BERINGIA_SDK
perf_flags=()
[ -z "${BERINGIA_XCM_PERF_DEFAULT:-}" ] || perf_flags=(-DXCM_PERF_DEFAULT=1)
[ -z "${BERINGIA_XCM_FLUSH_TRACE_DEFAULT:-}" ] || perf_flags+=(-DXCM_FLUSH_TRACE_DEFAULT=1)
# The bridge is this tree's own source: a library and header older than it would link the plugin against the last
# tree's interface (a function added to xnu_m2v.h is then "undeclared" here).
m2v=$dist/m2v/lib/libxnu_m2v.dylib
if [ -f "$m2v" ] && [ -n "$(find "$here/src/m2v-bridge" -type f -newer "$m2v" -print -quit)" ]; then
	log "src/m2v-bridge is newer than $m2v: building it first"
	bash "$here/scripts/build-m2v.sh"
fi
for f in "$dist/m2v/lib/libxnu_m2v.dylib" "$dist/vulkan-loader/lib/libvulkan.1.dylib" \
	"$dist/lavapipe/lib/libvulkan_lvp.dylib"; do
	[ -f "$f" ] || die "missing $f (run the build-*.sh scripts first)"
done
rm -rf "$bundle" "$tmp"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Frameworks" "$bundle/Contents/Resources/vulkan/icd.d" \
	"$tmp/stubs/IOGPU.framework"
cp "$BERINGIA_ROOT/native/macos/metal-plugin/Info.plist" "$bundle/Contents/Info.plist"

# 1. the libraries, as built: @rpath install names set and ad-hoc signed at link time. Rewriting an install name here
# would invalidate the signature, and WindowServer (library validation) refuses unsigned code, so check, do not fix.
otool=$BERINGIA_TOOLCHAIN/toolchain/bin/x86_64-apple-darwin-otool
cp -L "$dist/m2v/lib/libxnu_m2v.dylib" "$dist/vulkan-loader/lib/libvulkan.1.dylib" \
	"$dist/lavapipe/lib/libvulkan_lvp.dylib" "$bundle/Contents/Frameworks/"
for lib in libxnu_m2v.dylib libvulkan.1.dylib libvulkan_lvp.dylib; do
	f=$bundle/Contents/Frameworks/$lib
	[ "$("$otool" -D "$f" | tail -1)" = "@rpath/$lib" ] || die "$lib: install name is not @rpath/$lib (rebuild it)"
	"$otool" -l "$f" | grep -q LC_CODE_SIGNATURE || die "$lib: not signed (rebuild it with darwin-cc / darwin.cmake)"
done

# 2. relocatable ICD manifests (top level for explicit selection, vulkan/icd.d for the loader's search)
icd() {
	printf '{\n    "ICD": {\n        "api_version": "1.4.363",\n        "library_arch": "64",\n'
	printf '        "library_path": "%s"\n    },\n    "file_format_version": "1.0.1"\n}\n' "$1"
}
icd ../Frameworks/libvulkan_lvp.dylib > "$bundle/Contents/Resources/lvp_icd.x86_64.json"
icd ../../../Frameworks/libvulkan_lvp.dylib > "$bundle/Contents/Resources/vulkan/icd.d/lvp_icd.x86_64.json"

# 3. the IOGPU stub and the plugin
cat > "$tmp/stubs/IOGPU.framework/IOGPU.tbd" <<'EOF'
--- !tapi-tbd
tbd-version:     4
targets:         [ x86_64-macos ]
install-name:    '/System/Library/PrivateFrameworks/IOGPU.framework/Versions/A/IOGPU'
exports:
  - targets:         [ x86_64-macos ]
    objc-classes:    [ IOGPUMetalDevice ]
...
EOF
"$here/scripts/darwin-c++" -bundle -O2 -std=c++20 -fobjc-arc -x objective-c++ \
	-Wno-deprecated-declarations "${perf_flags[@]}" \
	-I"$dist/m2v/include" -I"$BERINGIA_ROOT/native/macos/metal-plugin" \
	"$BERINGIA_ROOT/native/macos/metal-plugin/XnuCpuMetalPlugin.mm" \
	-L"$bundle/Contents/Frameworks" -lxnu_m2v \
	-Wl,-rpath,@loader_path/../Frameworks -Wl,-adhoc_codesign \
	-F"$tmp/stubs" -framework IOGPU \
	-framework Foundation -framework Metal -framework IOKit -framework IOSurface \
	-o "$bundle/Contents/MacOS/XnuCpuMetal"
log "built $bundle"
