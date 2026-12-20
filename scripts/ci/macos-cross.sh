#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# CI: the CPU Metal plugin (gpu/cpu-metal) and the remote client (gpu/dxg) cross-compiled for x86_64 macOS on Linux by
# the repository's own scripts and toolchain path: the host's clang-21 and ld64.lld-21 through
# gpu/cpu-metal/scripts/darwin-cc, the macOS SDK (BERINGIA_SDK), rustup's x86_64-apple-darwin target. Then the
# programs that run inside macOS (cargo xtask macos: crates/guest-* and crates/displays-agent), with the same driver.
#
#   scripts/ci/macos-cross.sh
#
# - The macOS SDK is Apple's and may not be redistributed: it is never in the repository, a CI cache or an artifact.
#   Without one at BERINGIA_SDK (its SDKSettings.json) the script says so and exits 0: CI skips the job cleanly. CI
#   gets it only from the repository's secret BERINGIA_MACOS_SDK_URL (a private tarball), so forks and pull requests
#   from them skip.
# - What CI may cache is open source only: the fetched sources (gpu/build's tarballs, the metal2vulkan and
#   Vulkan-Loader checkouts) and the LLVM libraries built for macOS ($BERINGIA_WORK/gpu/dist/llvm, LLVM's own code).
#   With that cache, build-llvm.sh (about 40 minutes) is skipped.
# - build-remote-client.sh checks the libraries with x86_64-apple-darwin-otool from BERINGIA_TOOLCHAIN (DroidVM's
#   cctools, whose setup also fetches the SDK); without that toolchain, LLVM's llvm-otool-21 takes its place there, as
#   build-lavapipe.sh already uses it for meson.
# Output in $BERINGIA_WORK as the scripts make it: gpu/dist/XnuCpuMetal.bundle, gpu/dzn/remote-client, and
# $BERINGIA_WORK/ci/macos (cargo xtask macos).
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
root=$BERINGIA_ROOT
if [ ! -f "${BERINGIA_SDK:-/nonexistent}/SDKSettings.json" ]; then
	msg="no macOS SDK at ${BERINGIA_SDK:-BERINGIA_SDK (unset)}: the macOS cross builds are skipped. The SDK is Apple's"
	msg+=" and is not redistributable, so it is in neither the repository nor a CI cache; CI takes it from the"
	msg+=" BERINGIA_MACOS_SDK_URL secret (a private tarball of MacOSX26.1.sdk)."
	if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::notice title=macos-cross skipped::$msg"; else echo "SKIP $msg"; fi
	exit 0
fi
export BERINGIA_SDK
export PATH=$HOME/.cargo/bin:$PATH    # rustup's, as build-m2v.sh has it
missing=
for t in clang-21 clang++-21 ld64.lld-21 llvm-ar-21 llvm-nm-21 llvm-otool-21 llvm-install-name-tool-21 cmake ninja \
	glslangValidator python3 cargo rustup; do
	command -v "$t" > /dev/null || missing+=" $t"
done
[ -z "$missing" ] || die "missing:$missing"
rustup target list --installed | grep -qx x86_64-apple-darwin || die "rustup target add x86_64-apple-darwin"
otool=$BERINGIA_TOOLCHAIN/toolchain/bin/x86_64-apple-darwin-otool
if [ ! -x "$otool" ]; then
	export BERINGIA_TOOLCHAIN=$BERINGIA_WORK/ci/toolchain
	mkdir -p "$BERINGIA_TOOLCHAIN/toolchain/bin"
	ln -sf "$(command -v llvm-otool-21)" "$BERINGIA_TOOLCHAIN/toolchain/bin/x86_64-apple-darwin-otool"
	log "x86_64-apple-darwin-otool: llvm-otool-21 (no DroidVM toolchain)"
fi
step() { log "$*"; local t0=$SECONDS; "$@"; log "$1: $((SECONDS - t0)) s"; }
cm=$root/gpu/cpu-metal/scripts
step "$cm/fetch-sources.sh"
if [ -x "$BERINGIA_WORK/gpu/dist/llvm/bin/llvm-config" ]; then
	log "LLVM for macOS already in $BERINGIA_WORK/gpu/dist/llvm (cached)"
else
	step "$cm/build-llvm.sh"
fi
step "$cm/build-m2v.sh"
step "$cm/build-vkloader.sh"
step "$cm/build-lavapipe.sh"
step "$cm/build-bundle.sh"
step "$root/gpu/dxg/scripts/build-remote-client.sh"
mo=$BERINGIA_WORK/ci/macos
step env BERINGIA_MACOS_OUT="$mo" BERINGIA_CHAND_OUT="$mo" BERINGIA_FSD_OUT="$mo" BERINGIA_AUDIO_OUT="$mo" \
	cargo xtask macos
# what came out: Mach-O x86_64, signed
for f in "$BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal" \
	"$BERINGIA_WORK/gpu/dzn/remote-client/libxnu_m2v.dylib" "$BERINGIA_WORK/gpu/dzn/remote-client/macos/metaltest" \
	"$mo/BeringiaAudio.driver/Contents/MacOS/BeringiaAudio" "$BERINGIA_BUILD/macos/beringia-displays-agent" "$mo"/*; do
	[ -f "$f" ] || continue
	file -b "$f" | grep -q 'Mach-O 64-bit x86_64' || die "$f: not an x86_64 Mach-O ($(file -b "$f"))"
	llvm-otool-21 -l "$f" | grep -q LC_CODE_SIGNATURE || die "$f: not signed"
	echo "ok $(basename "$f"): $(file -b "$f" | cut -c1-60), $(stat -c %s "$f") bytes"
done
log "macOS cross builds done"
