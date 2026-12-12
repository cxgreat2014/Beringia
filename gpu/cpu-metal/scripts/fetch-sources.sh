#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Fetch the upstream sources of the CPU Metal plugin at pinned revisions into $BERINGIA_WORK/gpu/src (never committed),
# then apply patches/<project>/*.patch (patches/mesa-lavapipe for mesa) idempotently. The pins follow xnulinux's gpu/xnu-cpu-metal
# (adapted from its scripts/fetch-sources.sh, GPL-2.0-or-later); AdrenoMetal's arm64e PAC trampolines are not needed
# on x86_64.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
src=$BERINGIA_WORK/gpu/src
mkdir -p "$src" "$BERINGIA_WORK/gpu/build"
cd "$src"

git_at() {   # git_at DIR URL REV
	if [ ! -d "$1/.git" ]; then
		mkdir -p "$1" && git -C "$1" init -q && git -C "$1" remote add origin "$2"
	fi
	if [ "$(git -C "$1" rev-parse -q --verify HEAD 2>/dev/null)" != "$3" ]; then
		local try
		for try in 1 2 3 4; do      # large packs over a flaky link: retry
			git -C "$1" fetch -q --depth 1 origin "$3" && break
			[ "$try" = 4 ] && return 1
			sleep $((try * 5))
		done
		git -C "$1" checkout -q "$3"
	fi
	echo "$1 at $3"
}
apply_patches() {   # apply_patches DIR PATCHES: PATCHES is a directory under patches/ (docs/adr/0015-rust-first-layout.md)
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

git_at metal2vulkan  https://github.com/steelbrain/metal2vulkan.git   d9236a8a11d3b90a1aa27b54e2d74d3891c4d2e5  # v0.2.0, GPL-2.0-or-later / LGPL-3.0-or-later
git_at Vulkan-Loader https://github.com/KhronosGroup/Vulkan-Loader.git fa218055ff4948b159f31d43f800c808a13d51df  # vulkan-sdk-1.4.363.0, Apache-2.0
fetch() {   # fetch URL FILE SHA256: resumable download, then checked against the pinned hash
	local try
	sha_ok() { echo "$3  $2" | sha256sum -c --quiet - > /dev/null 2>&1; }
	sha_ok "$@" && return 0
	for try in 1 2 3 4 5 6; do
		# resume a partial file first; a whole but corrupt one cannot be resumed, so the last tries start afresh
		[ "$try" -ge 4 ] && rm -f "$2"
		curl -fsSL -C - -o "$2" "$1" && sha_ok "$@" && return 0
		sleep $((try * 5))
	done
	rm -f "$2"
	die "$1: download failed or its checksum does not match (partial file removed)"
}
untar() {   # untar FILE DIR: extract into a temporary directory and move it into place only when complete
	rm -rf "$2.tmp"
	mkdir "$2.tmp" && tar -C "$2.tmp" --strip-components=1 -xf "$1" && mv "$2.tmp" "$2" || { rm -rf "$2.tmp"; die "extracting $1 failed"; }
}
# The tarball hashes were pinned from the first download (2026-11-28; Mesa publishes no checksum file).
# LLVM as the release tarball (llvmorg-22.1.8 = ca7933e47d3a), resumable; Apache-2.0 WITH LLVM-exception
llvm_tar=$BERINGIA_WORK/gpu/build/llvm-project-22.1.8.src.tar.xz
[ -d llvm-project ] || {
	fetch https://github.com/llvm/llvm-project/releases/download/llvmorg-22.1.8/llvm-project-22.1.8.src.tar.xz "$llvm_tar" \
		922f1817a0df7b1489272d18134ee0087a8b068828f87ac63b9861b1a9965888
	untar "$llvm_tar" llvm-project
}
echo "llvm-project 22.1.8"
tarball=$BERINGIA_WORK/gpu/build/mesa-26.3.1.tar.xz
[ -d mesa ] || {   # MIT (lavapipe)
	fetch https://archive.mesa3d.org/mesa-26.3.1.tar.xz "$tarball" \
		4e4e438eac7b840a9383988cbb7c08dad8041da544b9319fc26d319fa7348961
	untar "$tarball" mesa
}
apply_patches metal2vulkan  metal2vulkan
apply_patches mesa          mesa-lavapipe
echo "sources ready in $src"
