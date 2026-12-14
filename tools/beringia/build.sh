#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build beringia-chand, macOS's end of the console channel (tools/beringia/README.md):
#
#   tools/beringia/build.sh            for the image: $BERINGIA_BUILD/tools/beringia/beringia-chand, x86_64 macOS 26,
#                                      ad-hoc signed (the host clang, the macOS SDK and ld64.lld, as tools/macos/build.sh)
#   tools/beringia/build.sh --linux    for this machine, for tests/chan: .../beringia-chand-linux
#
# BERINGIA_CHAND_OUT puts both somewhere else (a build of its own: local.env sets BERINGIA_BUILD outright, so that cannot
# be overridden); then point scripts/run/chrome-demo.sh at it with BERINGIA_CHAND.
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")" && pwd)
out=${BERINGIA_CHAND_OUT:-$BERINGIA_BUILD/tools/beringia}
mkdir -p "$out"
if [ "${1:-}" = --linux ]; then
	"${CC:-cc}" -O2 -Wall -Wextra -Werror -I "$here/../../native/include" -o "$out/beringia-chand-linux" "$here/chand.c" -lutil
	log "built $out/beringia-chand-linux"
	exit 0
fi
cc=${BERINGIA_HOST_CLANG:-clang-21}
ld=${BERINGIA_HOST_LD64:-/usr/bin/ld64.lld-21}
"$cc" -target x86_64-apple-macos26.0 -isysroot "$BERINGIA_SDK" -fuse-ld=lld --ld-path="$ld" -mlinker-version=900 \
	-Wl,-adhoc_codesign -O2 -Wall -Wextra -Werror -I "$here/../../native/include" -o "$out/beringia-chand" "$here/chand.c"
log "built $out/beringia-chand"
