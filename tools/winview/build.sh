#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the native Windows experiment outside the source tree.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: tools/winview/build.sh /absolute/output/beringia-winview.exe [feed-server-output] [shm-server-output]}
feed_out=${2:-${out%.exe}-feed}
shm_out=${3:-${out%.exe}-shm-server}
cxx=${CXX:-x86_64-w64-mingw32-g++-win32}
cc=${CC:-cc}
mkdir -p "$(dirname "$out")" "$(dirname "$feed_out")" "$(dirname "$shm_out")"
"$cxx" -std=c++17 -O2 -Wall -Wextra -DUNICODE -D_UNICODE \
	-static -static-libgcc -static-libstdc++ \
	-o "$out" "$here/winview.cpp" \
	-ld3d11 -ldxgi -ld3dcompiler -lws2_32 -lrpcrt4 -luser32 -lgdi32
"$cc" -std=gnu11 -O2 -Wall -Wextra -I"$here" -o "$feed_out" "$here/feed_server.c"
"$cc" -std=gnu11 -O2 -Wall -Wextra -I"$here" -o "$shm_out" "$here/shm_server.c"
printf 'built %s\nbuilt %s\nbuilt %s\n' "$out" "$feed_out" "$shm_out"
