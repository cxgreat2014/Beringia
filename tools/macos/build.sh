#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the small macOS-side probes in tools/macos/ with the host clang, the macOS SDK and LLVM's Mach-O linker
# (ld64.lld reads the SDK's .tbd stubs; the cctools ld64 used for kexts is built without TAPI and cannot).
# Output, ad-hoc signed: $BERINGIA_BUILD/tools/macos/<name>, or $BERINGIA_MACOS_OUT/<name> (a build of its own, e.g.
# gpu/dxg/scripts/build-remote-client.sh's; local.env sets BERINGIA_BUILD outright, so that cannot be overridden).
#
#   tools/macos/build.sh [name...]      (default: every *.c and *.m here; .m is Objective-C with ARC and AppKit)
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")" && pwd)
out=${BERINGIA_MACOS_OUT:-$BERINGIA_BUILD/tools/macos}
mkdir -p "$out"
cc=${BERINGIA_HOST_CLANG:-clang-21}
ld=${BERINGIA_HOST_LD64:-/usr/bin/ld64.lld-21}
names=("$@")
[ ${#names[@]} -gt 0 ] || for f in "$here"/*.c "$here"/*.m; do [ -e "$f" ] && names+=("$(basename "${f%.*}")") || true; done
for n in "${names[@]}"; do
	if [ -f "$here/$n.m" ]; then
		srcf=$here/$n.m; extra=(-fobjc-arc -framework AppKit -framework Foundation -framework Metal)
	else
		srcf=$here/$n.c; extra=()
	fi
	extra_link=()
	if [ "$n" = capture-probe ]; then
		extra_link=(-framework ScreenCaptureKit -framework CoreMedia -framework CoreVideo -framework IOSurface)
	fi
	"$cc" -target x86_64-apple-macos26.0 -isysroot "$BERINGIA_SDK" -fuse-ld=lld --ld-path="$ld" -mlinker-version=900 \
		-Wl,-adhoc_codesign -O2 -Wall -Wextra -Werror "${extra[@]}" \
		-I"$here/../../xnu/include" -I"$here/../../kexts/BeringiaFramebuffer" \
		-o "$out/$n" "$srcf" -framework IOKit -framework CoreFoundation -framework CoreGraphics -framework ImageIO "${extra_link[@]}"
	log "built $out/$n"
done
