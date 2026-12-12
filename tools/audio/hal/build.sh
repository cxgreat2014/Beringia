#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build BeringiaAudio.driver, macOS's sound card (README.md): $BERINGIA_BUILD/tools/audio/BeringiaAudio.driver, an
# x86_64 macOS 26 bundle, ad-hoc signed (gpu/cpu-metal/scripts/darwin-cc: the host clang, the SDK and ld64.lld).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../scripts/lib/env.sh"
export BERINGIA_SDK
out=${BERINGIA_AUDIO_OUT:-$BERINGIA_BUILD/tools/audio}/BeringiaAudio.driver
rm -rf "$out"
mkdir -p "$out/Contents/MacOS"
"$BERINGIA_ROOT/gpu/cpu-metal/scripts/darwin-cc" -bundle -O2 -Wall -Wextra -Werror -std=gnu11 \
	-I"$BERINGIA_ROOT/native/include" -I"$here" \
	-framework CoreFoundation -framework IOKit -o "$out/Contents/MacOS/BeringiaAudio" "$here/BeringiaAudioPlugIn.c"
cp "$here/Info.plist" "$out/Contents/Info.plist"
python3 -I -c 'import plistlib, sys; plistlib.load(open(sys.argv[1], "rb"))' "$out/Contents/Info.plist"
log "built $out"
