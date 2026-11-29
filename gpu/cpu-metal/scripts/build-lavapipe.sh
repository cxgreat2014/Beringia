#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Build Mesa's lavapipe (the Vulkan driver on llvmpipe) for x86_64 macOS on Linux, against the LLVM from
# build-llvm.sh. Meson >= 1.5 and Mesa's Python modules come from a venv in $BERINGIA_WORK/gpu/build/pyvenv.
# Options follow xnulinux's scripts/build-lavapipe.sh (GPL-2.0-or-later), adapted for a cross build. cpp_rtti=false:
# the host llvm-config (a native build) reports no RTTI; Mesa without RTTI links fine against our RTTI-enabled LLVM.
# Output: $BERINGIA_WORK/gpu/dist/lavapipe (lib/libvulkan_lvp.dylib, share/vulkan/icd.d/).
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")" && pwd)
gpu=$BERINGIA_WORK/gpu
src=$gpu/src/mesa
build=$gpu/build/mesa-lvp
prefix=$gpu/dist/lavapipe
llvm=$gpu/dist/llvm
venv=$gpu/build/pyvenv
jobs=${BERINGIA_JOBS:-4}
[ -d "$src" ] || die "run gpu/cpu-metal/scripts/fetch-sources.sh first"
[ -x "$llvm/bin/llvm-config" ] || die "run gpu/cpu-metal/scripts/build-llvm.sh first"

if [ ! -x "$venv/bin/meson" ]; then
	python3 -m venv "$venv"
	"$venv/bin/pip" install -q 'meson>=1.5' mako pyyaml packaging
fi
export PATH=$venv/bin:$PATH

# Tools meson looks up by their Darwin names
tools=$gpu/build/darwin-tools
mkdir -p "$tools"
ln -sf /usr/bin/llvm-install-name-tool-21 "$tools/install_name_tool"
ln -sf /usr/bin/llvm-otool-21 "$tools/otool" 2>/dev/null || true
export PATH=$tools:$PATH

# The compilers are the darwin-cc/darwin-c++ drivers (target, SDK and ld64.lld in one command): meson detects the
# linker by running the compiler alone with -Wl,--version, so link flags in the cross file's options come too late.
export BERINGIA_SDK
cross=$gpu/build/darwin-x86_64.cross
cat > "$cross" <<EOF
[binaries]
c = '$here/darwin-cc'
cpp = '$here/darwin-c++'
objc = '$here/darwin-cc'
objcpp = '$here/darwin-c++'
ar = '/usr/bin/llvm-ar-21'
strip = '/usr/bin/llvm-strip-21'
llvm-config = '$llvm/bin/llvm-config'
pkg-config = '/bin/false'

[properties]
needs_exe_wrapper = true

[host_machine]
system = 'darwin'
subsystem = 'macos'
kernel = 'xnu'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
EOF

if [ ! -f "$build/build.ninja" ]; then
	meson setup "$build" "$src" --cross-file "$cross" \
		--prefix="$prefix" --buildtype=release -Dcpp_rtti=false \
		-Dplatforms= \
		-Dgallium-drivers=llvmpipe \
		-Dvulkan-drivers=swrast \
		-Dglx=disabled -Degl=disabled -Dgbm=disabled -Dopengl=false -Dgles1=disabled -Dgles2=disabled \
		-Dllvm=enabled -Dshared-llvm=disabled \
		-Dzstd=disabled -Dxmlconfig=disabled -Dexpat=disabled \
		-Dshader-cache=enabled -Dshader-cache-max-size=256M \
		-Dvideo-codecs= -Dvalgrind=disabled -Dlibunwind=disabled -Dbuild-tests=false
fi
nice -n 15 ninja -C "$build" -j"$jobs"
ninja -C "$build" install > /dev/null
# meson's install rewrites the install name (invalidating the ad-hoc signature darwin-cc gave the link): keep the
# build tree's dylib, which is signed and named @rpath/libvulkan_lvp.dylib
cp -f "$build/src/gallium/targets/lavapipe/libvulkan_lvp.dylib" "$prefix/lib/libvulkan_lvp.dylib"
log "lavapipe for x86_64 macOS in $prefix"
