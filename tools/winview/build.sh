#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the native Windows experiment outside the source tree.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: tools/winview/build.sh OUT.exe [feed-server-output] [shm-server-output] [winfeed-output] [vail-relay2-output] [vail-map2-output] [presenter-output]}
feed_out=${2:-${out%.exe}-feed}
shm_out=${3:-${out%.exe}-shm-server}
relay_out=${4:-${out%.exe}-winfeed}
relay2_out=${5:-${out%.exe}-vail-relay2}
map2_out=${6:-${out%.exe}-vail-map2}
presenter_out=${7:-${out%.exe}-presenter}
cxx=${CXX:-x86_64-w64-mingw32-g++-win32}
cc=${CC:-cc}
mkdir -p "$(dirname "$out")" "$(dirname "$feed_out")" "$(dirname "$shm_out")" "$(dirname "$relay_out")" \
	"$(dirname "$relay2_out")" "$(dirname "$map2_out")" "$(dirname "$presenter_out")"
"$cxx" -std=c++17 -O2 -Wall -Wextra -DUNICODE -D_UNICODE \
	-static -static-libgcc -static-libstdc++ \
	-o "$out" "$here/winview.cpp" \
	-ld3d11 -ldxgi -ld3dcompiler -lws2_32 -lrpcrt4 -luser32 -lgdi32
"$cc" -std=gnu11 -O2 -Wall -Wextra -I"$here" -o "$feed_out" "$here/feed_server.c"
"$cc" -std=gnu11 -O2 -Wall -Wextra -I"$here" -o "$shm_out" "$here/shm_server.c"
"$cc" -std=gnu11 -O2 -Wall -Wextra -I"$here" -I"$here/../../native/linux/link" -I"$here/../../native/include" \
	-o "$relay_out" "$here/winfeed.c" "$here/../../native/linux/link/viewer_link.c"
"$cc" -std=gnu11 -O2 -Wall -Wextra -I"$here" -I"$here/../../native/linux/link" -I"$here/../../native/include" \
	-o "$relay2_out" "$here/vail_relay2.c" "$here/../../native/linux/link/viewer_link2.c"
"$cxx" -std=c++17 -O2 -Wall -Wextra -static -static-libgcc -static-libstdc++ \
	-o "$map2_out" "$here/vail_map2.cpp"
"$cxx" -std=c++17 -O2 -Wall -Wextra -DUNICODE -D_UNICODE \
	-static -static-libgcc -static-libstdc++ \
	-o "$presenter_out" "$here/presenter_v2.cpp" "$here/window_manager.cpp" \
	"$here/input_bridge.cpp" \
	-ld3d11 -ldxgi -ld3dcompiler -lws2_32 -lrpcrt4 -luser32 -lgdi32 -lwinmm
printf 'built %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\n' "$out" "$feed_out" "$shm_out" "$relay_out" "$relay2_out" "$map2_out" "$presenter_out"
