#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Build Mesa's dozen (dzn: Vulkan on Direct3D 12) for Linux on WSL2, where D3D12 reaches the host GPU through /dev/dxg
# (the D3D12 and DXCore libraries in /usr/lib/wsl/lib, which WSL provides). Ubuntu's Mesa ships no dzn. The source is
# the Mesa 26.3.1 tarball gpu/cpu-metal/scripts/fetch-sources.sh pins (fetched here if it is missing, checked against
# the same sha256), extracted again here (lavapipe's tree in
# $BERINGIA_WORK/gpu/src/mesa carries the CPU Metal patches and is not written to), with patches/mesa-dzn/*.patch
# applied; DirectX-Headers is pinned by tag and commit and placed as Mesa's subproject, so meson downloads
# nothing. Meson >= 1.5 and Mesa's Python modules come from the venv build-lavapipe.sh uses
# ($BERINGIA_WORK/gpu/build/pyvenv), made here if it is missing.
# Output under $BERINGIA_WORK/gpu/dzn: install/lib/libvulkan_dzn.so, dzn_icd.json (for VK_DRIVER_FILES),
# vulkaninfo-summary.txt.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
gpu=$BERINGIA_WORK/gpu
dzn=$gpu/dzn
tarball=$gpu/build/mesa-26.3.1.tar.xz      # fetch-sources.sh's pin
tarball_sha256=4e4e438eac7b840a9383988cbb7c08dad8041da544b9319fc26d319fa7348961
src=$dzn/src/mesa
build=$dzn/build/mesa
prefix=$dzn/install
venv=$gpu/build/pyvenv
jobs=${BERINGIA_JOBS:-4}
dxh_tag=v1.619.1                                   # the version Mesa 26.3.1's subprojects/DirectX-Headers.wrap names
dxh_commit=9e393d6d8a3b30dcc6f2806ef604ec16a27b0d7e
mkdir -p "$dzn/src" "$dzn/build" "$gpu/build"
if [ ! -f "$tarball" ]; then
	curl -fL --retry 5 -o "$tarball.part" https://archive.mesa3d.org/mesa-26.3.1.tar.xz
	mv "$tarball.part" "$tarball"
fi
echo "$tarball_sha256  $tarball" | sha256sum -c --quiet - || die "$tarball does not match its pinned sha256"

apply_patches() {   # apply_patches DIR PATCHES (idempotent, as fetch-sources.sh): PATCHES is a directory under patches/
	local dir=$1 pdir=$BERINGIA_ROOT/patches/$2 p
	[ -d "$pdir" ] || die "no $pdir"
	for p in "$pdir"/*.patch; do
		[ -e "$p" ] || continue
		if patch -d "$dir" -p1 --dry-run -R -s -f < "$p" > /dev/null 2>&1; then
			echo "patch already applied: $(basename "$p")"
		else
			echo "applying $(basename "$p") to $dir"
			patch -d "$dir" -p1 -s -f < "$p"
		fi
	done
}

if [ ! -d "$src" ]; then   # extract into a temporary directory, move into place only when complete
	rm -rf "$src.tmp"
	mkdir "$src.tmp" && tar -C "$src.tmp" --strip-components=1 -xf "$tarball" && mv "$src.tmp" "$src" ||
		{ rm -rf "$src.tmp"; die "extracting $tarball failed"; }
fi
echo "mesa 26.3.1 in $src"
apply_patches "$src" mesa-dzn

# DirectX-Headers where the wrap file puts it (directory = DirectX-Headers-1.0), at the pinned commit
dxh=$src/subprojects/DirectX-Headers-1.0
if [ "$(git -C "$dxh" rev-parse -q --verify HEAD 2>/dev/null)" != "$dxh_commit" ]; then
	rm -rf "$dxh"
	git init -q "$dxh"
	for try in 1 2 3 4; do
		git -C "$dxh" fetch -q --depth 1 https://github.com/microsoft/DirectX-Headers.git "refs/tags/$dxh_tag" && break
		[ "$try" = 4 ] && die "fetching DirectX-Headers $dxh_tag failed"
		sleep $((try * 5))
	done
	git -C "$dxh" checkout -q FETCH_HEAD
	[ "$(git -C "$dxh" rev-parse HEAD)" = "$dxh_commit" ] || die "DirectX-Headers $dxh_tag is not $dxh_commit"
fi
echo "DirectX-Headers $dxh_tag at $dxh_commit"

if [ ! -x "$venv/bin/meson" ]; then
	python3 -m venv "$venv"
	"$venv/bin/pip" install -q 'meson>=1.5' mako pyyaml packaging
fi
export PATH=$venv/bin:$PATH

# Vulkan only, no window system (the renderer draws offscreen), no LLVM (dzn compiles NIR to DXIL itself). An existing
# build directory is reconfigured, so a changed option takes effect.
reconfigure=()
if [ -f "$build/build.ninja" ]; then reconfigure=(--reconfigure); fi
meson setup "${reconfigure[@]}" "$build" "$src" --wrap-mode=nodownload \
	--prefix="$prefix" --libdir=lib --buildtype=release \
	-Dplatforms= \
	-Dvulkan-drivers=microsoft-experimental \
	-Dgallium-drivers= \
	-Dglx=disabled -Degl=disabled -Dgbm=disabled -Dopengl=false -Dgles1=disabled -Dgles2=disabled \
	-Dllvm=disabled -Dmicrosoft-clc=disabled \
	-Dzstd=disabled -Dxmlconfig=disabled -Dexpat=disabled \
	-Dshader-cache=enabled \
	-Dvideo-codecs= -Dvalgrind=disabled -Dlibunwind=disabled -Dbuild-tests=false
nice -n 15 ninja -C "$build" -j"$jobs"
ninja -C "$build" install > /dev/null
lib=$prefix/lib/libvulkan_dzn.so
[ -f "$lib" ] || die "$lib was not installed"

# The ICD manifest meson wrote (its library_path is $lib, absolute), at a path that does not depend on the install
# layout: VK_DRIVER_FILES=$dzn/dzn_icd.json
manifest=$prefix/share/vulkan/icd.d/dzn_icd.x86_64.json
grep -q "\"$lib\"" "$manifest" || die "$manifest does not name $lib"
cp -f "$manifest" "$dzn/dzn_icd.json"
log "dzn in $prefix, ICD manifest $dzn/dzn_icd.json"

# The check: the loader, given dzn alone, finds a D3D12 device
if [ ! -e /dev/dxg ]; then
	log "no /dev/dxg (not WSL2, or no GPU paravirtualization): the device check is skipped"
	exit 0
fi
command -v vulkaninfo > /dev/null || die "vulkaninfo is missing (Debian/Ubuntu: vulkan-tools)"
VK_DRIVER_FILES=$dzn/dzn_icd.json vulkaninfo --summary > "$dzn/vulkaninfo-summary.txt" 2>&1 ||
	{ cat "$dzn/vulkaninfo-summary.txt"; die "vulkaninfo failed on dzn"; }
sed -n '/^Devices:/,$p' "$dzn/vulkaninfo-summary.txt"
grep -q 'driverID *= DRIVER_ID_MESA_DOZEN' "$dzn/vulkaninfo-summary.txt" || die "the loader found no dzn device"
log "dzn answers: $(sed -n 's/^[[:space:]]*deviceName *= *//p' "$dzn/vulkaninfo-summary.txt" | head -1)"
