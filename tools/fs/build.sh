#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build BeringiaFS's programs (tools/fs/README.md) into $BERINGIA_BUILD/fs, or $BERINGIA_FSD_OUT: beringia-fsd-linux,
# the Linux server, with cc; beringia-mount, the macOS mount helper, x86_64 macOS 26, ad-hoc signed (the host clang,
# the macOS SDK and ld64.lld, as tools/macos/build.sh). $BERINGIA_BUILD/fs is a directory of its own in a work tree's
# build directory, not one of the links into the shared build.
#
#   tools/fs/build.sh [--linux]         --linux: the server only
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")" && pwd)
out=${BERINGIA_FSD_OUT:-$BERINGIA_BUILD/fs}
[ ! -L "$out" ] || die "$out is a link (into a shared build?): set BERINGIA_FSD_OUT"
mkdir -p "$out"
"${CC:-cc}" -O2 -g -Wall -Wextra -Werror -pthread -I"$BERINGIA_ROOT/native/include" -o "$out/beringia-fsd-linux" \
	"$here/beringia-fsd.c"
log "built $out/beringia-fsd-linux"
[ "${1:-}" != --linux ] || exit 0
cc=${BERINGIA_HOST_CLANG:-clang-21}
ld=${BERINGIA_HOST_LD64:-/usr/bin/ld64.lld-21}
"$cc" -target x86_64-apple-macos26.0 -isysroot "$BERINGIA_SDK" -fuse-ld=lld --ld-path="$ld" -mlinker-version=900 \
	-Wl,-adhoc_codesign -O2 -Wall -Wextra -Werror -o "$out/beringia-mount" "$here/beringia-mount.c"
log "built $out/beringia-mount"
